//! `ras-trx`: transform GeoTIFF rasters (orthomosaics and DEMs) between ITRF /
//! WGS84 and NAD83(CSRS), including epoch shifts and, for DEMs, geoid changes.
//!
//! Within one UTM zone the horizontal change across a raster is a translation
//! to well under a millimetre, so by default only the georeferencing is
//! rewritten and pixels are left untouched. For DEMs the height change is
//! added to every valid pixel.

mod crs;
mod raster;
mod ties;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Parser;
use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Reference, VerticalDatum};
use gdal::Dataset;

use crate::ties::NorthUp;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
#[allow(clippy::struct_excessive_bools)]
struct Args {
    /// Input raster
    input: PathBuf,
    /// Output GeoTIFF
    output: Option<PathBuf>,

    /// Source reference frame (e.g. nad83csrs, wgs84, itrf14, itrf20)
    #[arg(long)]
    s_ref: Reference,
    /// Source coordinate type: utm<zone> or geog [default: read from the raster's CRS]
    #[arg(long)]
    s_coords: Option<CoordType>,
    /// Source epoch as a decimal year (e.g. 2010.5)
    #[arg(long)]
    s_epoch: f64,
    /// Source vertical datum (DEMs): grs80, wgs84, cgg2013a, cgg2013, ht2_2010v70
    #[arg(long, default_value = "grs80")]
    s_vd: VerticalDatum,

    /// Target reference frame
    #[arg(long)]
    t_ref: Reference,
    /// Target coordinate type [default: same as the source]
    #[arg(long)]
    t_coords: Option<CoordType>,
    /// Target epoch [default: same as --s-epoch]
    #[arg(long)]
    t_epoch: Option<f64>,
    /// Target vertical datum (DEMs)
    #[arg(long, default_value = "grs80")]
    t_vd: VerticalDatum,

    /// The raster is a DEM: also transform its pixel values (heights)
    #[arg(long)]
    dem: bool,
    /// Largest allowed departure from a pure translation, in pixels
    #[arg(long, default_value_t = 0.1)]
    max_error: f64,
    /// Write a Cloud Optimized GeoTIFF
    #[arg(long)]
    cog: bool,

    /// PROJ grid used for NAD83(CSRS) epoch shifts
    #[arg(long, default_value = csrsrs::pipeline::DEFAULT_EPOCH_SHIFT_GRID)]
    epoch_shift_grid: String,
    /// Extra directory to search for PROJ grid files (repeatable)
    #[arg(long = "grid-dir")]
    grid_dirs: Vec<PathBuf>,
    /// Let PROJ download missing grid data from cdn.proj.org
    #[arg(long)]
    network: bool,

    /// Report what would be done without writing anything
    #[arg(long)]
    dry_run: bool,
    /// Don't print the report
    #[arg(short, long)]
    quiet: bool,
}

fn main() -> ExitCode {
    match run(&Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ras-trx: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn spec_line(s: &CrsSpec) -> String {
    format!(
        "frame={} coords={} epoch={} vd={}",
        s.frame, s.coords, s.epoch, s.vd
    )
}

/// Resolve the source coordinate type from the flag and the file's CRS.
fn source_coords(args: &Args, ds: &Dataset) -> Result<CoordType> {
    let detected = ds.spatial_ref().ok().map(|s| crs::detect(&s)).transpose()?;
    if let Some(hint) = detected.and_then(|d| d.frame_hint) {
        let compatible = match hint {
            Reference::Nad83Csrs => args.s_ref.is_nad83(),
            _ => !args.s_ref.is_nad83(),
        };
        if !compatible {
            eprintln!(
                "ras-trx: warning: the raster's CRS looks like {hint}, but --s-ref is {}",
                args.s_ref
            );
        }
    }
    let from_file = detected.and_then(|d| d.coords);
    match (args.s_coords, from_file) {
        (Some(flag), Some(file)) if flag != file => {
            eprintln!(
                "ras-trx: warning: --s-coords {flag} differs from the raster's CRS ({file}); \
                 using {flag}"
            );
            Ok(flag)
        }
        (Some(c), _) | (None, Some(c)) => Ok(c),
        (None, None) => bail!(
            "can't tell the coordinate type from the raster's CRS; pass --s-coords (e.g. utm10)"
        ),
    }
}

fn report(
    args: &Args,
    transformer: &CsrsTransformer,
    fit: &ties::Fit,
    (width, height): (usize, usize),
    pixel: f64,
    coords: CoordType,
) {
    let unit = if coords == CoordType::Geog {
        "°"
    } else {
        " m"
    };
    eprintln!(
        "ras-trx: {width} x {height} px, pixel {pixel}{unit}, {} x {} tie points",
        fit.nodes.0, fit.nodes.1
    );
    eprintln!("  pipeline: {}", transformer.pipeline());
    eprintln!(
        "  shift:    dx = {:.4}{unit}, dy = {:.4}{unit}",
        fit.dx, fit.dy
    );
    eprintln!(
        "  residual: {:.3e}{unit} ({:.2e} px), limit {} px",
        fit.max_residual,
        fit.max_residual / pixel,
        args.max_error
    );
    if args.dem {
        eprintln!(
            "  dz:       {:.4} .. {:.4} m (interpolation error {:.1e} m)",
            fit.dz_range.0, fit.dz_range.1, fit.max_dz_interp_error
        );
    }
}

fn run(args: &Args) -> Result<()> {
    if args.output.is_none() && !args.dry_run {
        bail!("an output path is required (or pass --dry-run)");
    }
    if args.max_error.is_nan() || args.max_error <= 0.0 {
        bail!("--max-error must be positive");
    }
    let src =
        Dataset::open(&args.input).with_context(|| format!("opening {}", args.input.display()))?;
    let gt = NorthUp::from_gdal(src.geo_transform().context("reading geotransform")?)?;
    let (width, height) = src.raster_size();

    let s_coords = source_coords(args, &src)?;
    let t_coords = args.t_coords.unwrap_or(s_coords);
    if matches!(s_coords, CoordType::Cart) || matches!(t_coords, CoordType::Cart) {
        bail!("rasters must be in geog or utm coordinates");
    }
    if t_coords != s_coords {
        bail!(
            "changing coordinate type ({s_coords} → {t_coords}) needs resampling, which \
             ras-trx doesn't do yet; use the same zone and reproject afterwards with gdalwarp"
        );
    }
    let source = CrsSpec::new(args.s_ref, s_coords, args.s_epoch).vd(args.s_vd);
    let target =
        CrsSpec::new(args.t_ref, t_coords, args.t_epoch.unwrap_or(args.s_epoch)).vd(args.t_vd);
    if !args.dem && (args.s_vd.geoid_grid().is_some() || args.t_vd.geoid_grid().is_some()) {
        bail!("--s-vd/--t-vd geoid models only apply to DEMs; add --dem");
    }
    if args.dem {
        raster::check_dem_bands(&src)?;
    }

    let mut builder = CsrsTransformer::builder(source, target)
        .epoch_shift_grid(&args.epoch_shift_grid)
        .network(args.network);
    for dir in &args.grid_dirs {
        builder = builder.search_path(dir);
    }
    let transformer = builder.build()?;
    let (grid, fit) = ties::fit(&gt, width, height, &transformer)?;

    let pixel = gt.px.abs().min(gt.py.abs());
    let residual_px = fit.max_residual / pixel;
    if !args.quiet || args.dry_run {
        report(args, &transformer, &fit, (width, height), pixel, s_coords);
    }
    if residual_px > args.max_error {
        bail!(
            "the transformation departs from a pure translation by {residual_px:.3} px \
             (limit {} px). Resampling isn't supported yet; split the raster or raise \
             --max-error",
            args.max_error
        );
    }
    if args.dry_run {
        eprintln!("  dry run: nothing written");
        return Ok(());
    }

    let srs = crs::build(&target, args.dem)?;
    let metadata = vec![
        ("CSRSRS_SOURCE".to_string(), spec_line(&source)),
        ("CSRSRS_TARGET".to_string(), spec_line(&target)),
        (
            "CSRSRS_PIPELINE".to_string(),
            transformer.pipeline().to_string(),
        ),
        (
            "CSRSRS_VERSION".to_string(),
            format!("ras-trx {}", env!("CARGO_PKG_VERSION")),
        ),
    ];
    let output = args.output.as_deref().expect("checked above");
    raster::write(
        &src,
        &args.input,
        &raster::Output {
            path: output,
            geo_transform: gt.translated(fit.dx, fit.dy),
            srs: &srs,
            dz: args.dem.then_some(&grid),
            cog: args.cog,
            metadata,
        },
    )?;
    if !args.quiet {
        eprintln!("  wrote {}", output.display());
    }
    Ok(())
}
