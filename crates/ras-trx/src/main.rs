//! `ras-trx`: transform GeoTIFF rasters (orthomosaics and DEMs) between ITRF /
//! WGS84 and NAD83(CSRS), including epoch shifts and, for DEMs, geoid changes.
//!
//! Within one UTM zone the horizontal change across a raster is a translation
//! to well under a millimetre, so by default only the georeferencing is
//! rewritten and pixels are left untouched. For DEMs the height change is
//! added to every valid pixel.
//!
//! When a translation isn't enough (a UTM zone or coordinate type change, a
//! fit outside `--max-error`, or `--force-warp`), the raster is resampled onto
//! a new grid; see [`warp`].

mod crs;
mod raster;
mod ties;
mod warp;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::Parser;
use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Reference, TargetSpec, VerticalDatum};
use gdal::Dataset;

use crate::raster::Pixels;
use crate::ties::{Field, NorthUp, TieGrid, Translation};
use crate::warp::Resample;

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
    /// Target vertical datum (DEMs) [default: same as --s-vd]
    #[arg(long)]
    t_vd: Option<VerticalDatum>,

    /// The raster is a DEM: also transform its pixel values (heights)
    #[arg(long)]
    dem: bool,
    /// Largest allowed departure from a pure translation, in pixels. Beyond it the
    /// raster is resampled
    #[arg(long, default_value_t = 0.1)]
    max_error: f64,
    /// Always resample onto a new grid snapped to whole pixels
    #[arg(long)]
    force_warp: bool,
    /// Resampling kernel, when resampling
    #[arg(long, value_enum, default_value_t = Resample::Bilinear)]
    resample: Resample,
    /// Output pixel size when resampling [default: the source pixel size]
    #[arg(long)]
    resolution: Option<f64>,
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
    grid: &TieGrid,
    (shift, dz): (&Translation, &Field),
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
        grid.shape().0,
        grid.shape().1
    );
    eprintln!("  pipeline: {}", transformer.pipeline());
    eprintln!(
        "  shift:    dx = {:.4}{unit}, dy = {:.4}{unit}",
        shift.dx, shift.dy
    );
    eprintln!(
        "  residual: {:.3e}{unit} ({:.2e} px), limit {} px",
        shift.max_residual,
        shift.max_residual / pixel,
        args.max_error
    );
    if args.dem {
        eprintln!(
            "  dz:       {:.4} .. {:.4} m (interpolation error {:.1e} m)",
            dz.range.0, dz.range.1, dz.max_interp_error
        );
    }
}

fn report_warp(args: &Args, map: &warp::Map) {
    eprintln!(
        "  method:   resample ({:?}) onto {} x {} px, pixel {} x {}, origin ({}, {})",
        args.resample, map.width, map.height, map.gt.px, -map.gt.py, map.gt.x0, map.gt.y0
    );
    eprintln!(
        "  mapping:  interpolation error {:.1e} px",
        map.max_interp_error_px()
    );
    if args.dem {
        eprintln!(
            "  dz:       {:.4} .. {:.4} m (interpolation error {:.1e} m)",
            map.dz.range.0, map.dz.range.1, map.dz.max_interp_error
        );
    }
}

fn build_transformer(args: &Args, source: CrsSpec, target: CrsSpec) -> Result<CsrsTransformer> {
    let mut builder = CsrsTransformer::builder(source, target)
        .epoch_shift_grid(&args.epoch_shift_grid)
        .network(args.network);
    for dir in &args.grid_dirs {
        builder = builder.search_path(dir);
    }
    Ok(builder.build()?)
}

/// How the output will be produced.
enum Plan {
    /// Translate the geotransform (pixels unchanged, apart from DEM heights).
    Shift { shift: Translation, dz: Field },
    /// Resample onto a new grid.
    Warp(Box<warp::Map>),
}

/// Try a pure translation (within one coordinate type); fall back to
/// resampling when it doesn't fit or isn't wanted. Prints the report.
fn plan(
    args: &Args,
    gt: &NorthUp,
    (width, height): (usize, usize),
    source: CrsSpec,
    target: CrsSpec,
    transformer: &CsrsTransformer,
) -> Result<Plan> {
    let (s_coords, t_coords) = (source.coords, target.coords);
    let quiet = args.quiet && !args.dry_run;
    let pixel = gt.px.abs().min(gt.py.abs());
    let wants_warp = args.force_warp || args.resolution.is_some();

    if t_coords == s_coords {
        let grid = TieGrid::sample(gt, (width, height), transformer)?;
        let shift = grid.translation();
        let dz = grid.field(|s| s.dz);
        if !quiet {
            let summary = (&shift, &dz);
            report(
                args,
                transformer,
                &grid,
                summary,
                (width, height),
                pixel,
                s_coords,
            );
        }
        let residual_px = shift.max_residual / pixel;
        if residual_px <= args.max_error && !wants_warp {
            if !quiet {
                eprintln!("  method:   georeference only (pixels unchanged)");
            }
            return Ok(Plan::Shift { shift, dz });
        }
        if !quiet && !wants_warp {
            eprintln!(
                "  the fit departs from a translation by {residual_px:.3} px (limit {} px); \
                 resampling",
                args.max_error
            );
        }
    } else if !quiet {
        eprintln!("ras-trx: {width} x {height} px, {s_coords} → {t_coords}");
        eprintln!("  pipeline: {}", transformer.pipeline());
    }

    let (out_gt, ow, oh) = warp::output_grid(
        gt,
        (width, height),
        transformer,
        // UTM → UTM keeps the source pixel size (both in metres).
        matches!((s_coords, t_coords), (CoordType::Utm(_), CoordType::Utm(_)))
            || s_coords == t_coords,
        args.resolution,
    )?;
    let inverse = build_transformer(args, target, source)?;
    let map = warp::build_map(out_gt, (ow, oh), gt, &inverse)?;
    if !quiet {
        report_warp(args, &map);
    }
    Ok(Plan::Warp(Box::new(map)))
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

    let source = CrsSpec::new(args.s_ref, source_coords(args, &src)?, args.s_epoch).vd(args.s_vd);
    let target = TargetSpec {
        frame: args.t_ref,
        coords: args.t_coords,
        epoch: args.t_epoch,
        vd: args.t_vd,
    }
    .resolve(&source);
    if matches!(source.coords, CoordType::Cart) || matches!(target.coords, CoordType::Cart) {
        bail!("rasters must be in geog or utm coordinates");
    }
    if !args.dem && (source.vd.geoid_grid().is_some() || target.vd.geoid_grid().is_some()) {
        bail!("--s-vd/--t-vd geoid models only apply to DEMs; add --dem");
    }
    if args.dem {
        raster::check_dem_bands(&src)?;
    }
    if args.resolution.is_some_and(|r| r.is_nan() || r <= 0.0) {
        bail!("--resolution must be positive");
    }

    let transformer = build_transformer(args, source, target)?;
    let plan = plan(args, &gt, (width, height), source, target, &transformer)?;
    if args.dry_run {
        eprintln!("  dry run: nothing written");
        return Ok(());
    }

    let (geo_transform, pixels) = match &plan {
        Plan::Shift { shift, dz } => (
            gt.translated(shift.dx, shift.dy),
            Pixels::Shift {
                dz: args.dem.then_some(dz),
            },
        ),
        Plan::Warp(map) => (
            map.gt,
            Pixels::Warp {
                map,
                resample: args.resample,
                dem: args.dem,
            },
        ),
    };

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
            geo_transform,
            srs: &srs,
            pixels,
            cog: args.cog,
            metadata,
        },
    )?;
    if !args.quiet {
        eprintln!("  wrote {}", output.display());
    }
    Ok(())
}
