//! Writing the output raster.
//!
//! GeoTIFF inputs are copied byte for byte and then only their georeferencing
//! tags are rewritten, so pixels (and their compression) are untouched. Other
//! formats are converted to GeoTIFF with `CreateCopy`. For DEMs the height
//! change is then added to every valid pixel in place.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use gdal::raster::{Buffer, GdalDataType, RasterCreationOptions};
use gdal::spatial_ref::SpatialRef;
use gdal::{Dataset, DatasetOptions, DriverManager, GdalOpenFlags, Metadata};

use crate::ties::{NorthUp, TieGrid, axis_weights};

/// Sidecar files GDAL may keep next to a raster.
const SIDECARS: [&str; 3] = [".ovr", ".msk", ".aux.xml"];

/// Everything needed to write the output.
pub struct Output<'a> {
    pub path: &'a Path,
    pub geo_transform: NorthUp,
    pub srs: &'a SpatialRef,
    /// Height-change surface to add to every band (DEMs only).
    pub dz: Option<&'a TieGrid>,
    pub cog: bool,
    /// Dataset metadata items (default domain).
    pub metadata: Vec<(String, String)>,
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s: OsString = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn remove_with_sidecars(path: &Path) -> Result<()> {
    for p in
        std::iter::once(path.to_path_buf()).chain(SIDECARS.iter().map(|s| with_suffix(path, s)))
    {
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("removing {}", p.display())),
        }
    }
    Ok(())
}

/// Check that every band can hold the height change.
///
/// # Errors
/// Fails for integer bands.
pub fn check_dem_bands(ds: &Dataset) -> Result<()> {
    for (i, band) in ds.rasterbands().enumerate() {
        let t = band?.band_type();
        if !t.is_floating() {
            bail!(
                "--dem needs floating-point bands, but band {} is {}. Convert it first, \
                 e.g. `gdal_translate -ot Float32 in.tif dem_f32.tif`",
                i + 1,
                t.name()
            );
        }
    }
    Ok(())
}

/// Write `src` (opened from `input`) to `out`.
///
/// # Errors
/// Fails on any I/O or GDAL error.
pub fn write(src: &Dataset, input: &Path, out: &Output<'_>) -> Result<()> {
    if fs::canonicalize(input).ok() == fs::canonicalize(out.path).ok() {
        bail!("output must differ from input");
    }
    let gtiff_path = if out.cog {
        with_suffix(out.path, ".tmp.tif")
    } else {
        out.path.to_path_buf()
    };
    remove_with_sidecars(&gtiff_path)?;

    copy_as_gtiff(src, input, &gtiff_path, out.dz.is_none())?;
    let result = update_in_place(&gtiff_path, out).and_then(|()| {
        if out.cog {
            remove_with_sidecars(out.path)?;
            write_cog(&gtiff_path, out.path, out.dz.is_some())
        } else {
            Ok(())
        }
    });
    if out.cog {
        remove_with_sidecars(&gtiff_path)?;
    }
    result
}

/// Copy `src` to a GeoTIFF at `dst`, byte for byte when it already is one.
fn copy_as_gtiff(src: &Dataset, input: &Path, dst: &Path, keep_overviews: bool) -> Result<()> {
    if src.driver().short_name() == "GTiff" {
        fs::copy(input, dst)
            .with_context(|| format!("copying {} to {}", input.display(), dst.display()))?;
        make_writable(dst)?;
        // Overviews are only valid if the pixels don't change; the .aux.xml can
        // carry a stale CRS, so it is never copied.
        let sidecars: &[&str] = if keep_overviews {
            &[".msk", ".ovr"]
        } else {
            &[".msk"]
        };
        for s in sidecars {
            let from = with_suffix(input, s);
            if from.exists() {
                let to = with_suffix(dst, s);
                fs::copy(&from, &to).with_context(|| format!("copying {}", from.display()))?;
                make_writable(&to)?;
            }
        }
    } else {
        let mut opts = RasterCreationOptions::new();
        opts.add_name_value("TILED", "YES")?;
        opts.add_name_value("COMPRESS", "DEFLATE")?;
        opts.add_name_value("BIGTIFF", "IF_SAFER")?;
        if keep_overviews {
            opts.add_name_value("COPY_SRC_OVERVIEWS", "YES")?;
        }
        let driver = DriverManager::get_driver_by_name("GTiff")?;
        src.create_copy(&driver, dst, &opts)
            .with_context(|| format!("converting {} to GeoTIFF", input.display()))?
            .close()?;
    }
    Ok(())
}

fn make_writable(path: &Path) -> Result<()> {
    let mut perms = fs::metadata(path)?.permissions();
    if perms.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(path, perms)?;
    }
    Ok(())
}

fn update_in_place(path: &Path, out: &Output<'_>) -> Result<()> {
    let mut ds = Dataset::open_ex(
        path,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_UPDATE | GdalOpenFlags::GDAL_OF_RASTER,
            ..Default::default()
        },
    )
    .with_context(|| format!("opening {} for update", path.display()))?;
    ds.set_geo_transform(&out.geo_transform.to_gdal())?;
    ds.set_spatial_ref(out.srs)?;
    for (k, v) in &out.metadata {
        ds.set_metadata_item(k, v, "")?;
    }
    if let Some(grid) = out.dz {
        apply_dz(&ds, grid)?;
        rebuild_overviews(&mut ds)?;
    }
    ds.close()?;
    Ok(())
}

/// Add the interpolated height change to every valid pixel of every band.
fn apply_dz(ds: &Dataset, grid: &TieGrid) -> Result<()> {
    let (w, h) = ds.raster_size();
    let cw = axis_weights(&grid.cols, w);
    let rw = axis_weights(&grid.rows, h);
    for band in ds.rasterbands() {
        let mut band = band?;
        let nodata = band.no_data_value();
        // Nodata is a sentinel: compare exactly.
        #[allow(clippy::float_cmp)]
        let is_nodata = |v: f64| v.is_nan() || nodata.is_some_and(|nd| v == nd);
        let (bw, bh) = band.block_size();
        // Strip-organized files have 1-row blocks; work in bigger chunks.
        let bh = if bw >= w {
            bh * 256usize.div_ceil(bh)
        } else {
            bh
        };
        for y0 in (0..h).step_by(bh) {
            let ch = bh.min(h - y0);
            for x0 in (0..w).step_by(bw) {
                let cwid = bw.min(w - x0);
                let win = (isize::try_from(x0)?, isize::try_from(y0)?);
                let mut buf: Buffer<f64> = band.read_as(win, (cwid, ch), (cwid, ch), None)?;
                for (k, v) in buf.data_mut().iter_mut().enumerate() {
                    if !is_nodata(*v) {
                        let (c, r) = (x0 + k % cwid, y0 + k / cwid);
                        *v += grid.dz_at(cw[c], rw[r]);
                    }
                }
                band.write(win, (cwid, ch), &mut buf)?;
            }
        }
    }
    Ok(())
}

/// Regenerate existing internal overviews from the changed pixels.
fn rebuild_overviews(ds: &mut Dataset) -> Result<()> {
    let mut levels = Vec::new();
    {
        let band = ds.rasterband(1)?;
        let w = band.x_size();
        for i in 0..usize::try_from(band.overview_count()?)? {
            let ov_w = band.overview(i)?.x_size().max(1);
            levels.push(i32::try_from(w.div_ceil(ov_w))?);
        }
    }
    if !levels.is_empty() {
        ds.build_overviews("AVERAGE", &levels, &[])?;
    }
    Ok(())
}

fn write_cog(src_path: &Path, dst: &Path, dem: bool) -> Result<()> {
    let src = Dataset::open(src_path)?;
    let compression = src
        .metadata_item("COMPRESSION", "IMAGE_STRUCTURE")
        .unwrap_or_default()
        .to_ascii_uppercase();
    let first_type = src.rasterband(1)?.band_type();
    let mut opts = RasterCreationOptions::new();
    // Keep the source codec; GDAL reports YCbCr-encoded JPEG as "YCbCr JPEG".
    let compress = ["JPEG", "WEBP", "LZW", "ZSTD", "LERC", "DEFLATE"]
        .into_iter()
        .find(|c| compression.split_whitespace().any(|w| w == *c))
        .unwrap_or("DEFLATE");
    opts.add_name_value("COMPRESS", compress)?;
    if matches!(compress, "DEFLATE" | "LZW" | "ZSTD") {
        opts.add_name_value("PREDICTOR", "YES")?;
    }
    if dem || matches!(first_type, GdalDataType::Float32 | GdalDataType::Float64) {
        opts.add_name_value("RESAMPLING", "AVERAGE")?;
    }
    opts.add_name_value("BIGTIFF", "IF_SAFER")?;
    let driver = DriverManager::get_driver_by_name("COG")?;
    src.create_copy(&driver, dst, &opts)
        .with_context(|| format!("writing COG {}", dst.display()))?
        .close()?;
    Ok(())
}
