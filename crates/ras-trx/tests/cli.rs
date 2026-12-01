#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    clippy::naive_bytecount
)]

use std::path::{Path, PathBuf};

use assert_cmd::Command;
use csrsrs::{CoordType, CrsSpec, CsrsTransformer, Reference, VerticalDatum};
use gdal::raster::{Buffer, RasterCreationOptions};
use gdal::spatial_ref::SpatialRef;
use gdal::{Dataset, DriverManager, Metadata};

/// Near the Victoria TRX reference point (see tests/fixtures/trx_cases.toml).
const ORIGIN: (f64, f64) = (472_700.0, 5_364_200.0);
const NODATA: f64 = -9999.0;

fn ras_trx() -> Command {
    let mut cmd = Command::cargo_bin("ras-trx").unwrap();
    if let Some(dir) = std::env::var_os("CSRSRS_GRID_DIR") {
        cmd.arg("--grid-dir").arg(dir);
    }
    cmd
}

fn transformer(source: CrsSpec, target: CrsSpec) -> CsrsTransformer {
    let mut b = CsrsTransformer::builder(source, target);
    if let Some(dir) = std::env::var_os("CSRSRS_GRID_DIR") {
        b = b.search_path(PathBuf::from(dir));
    }
    b.build().unwrap()
}

/// A tiled, compressed NAD83(CSRS) UTM 10N GeoTIFF filled by `f(col, row)`.
fn make_raster<T: gdal::raster::GdalType + Copy>(
    path: &Path,
    size: (usize, usize),
    pixel: f64,
    bands: usize,
    nodata: Option<f64>,
    f: impl Fn(usize, usize) -> T,
) {
    let driver = DriverManager::get_driver_by_name("GTiff").unwrap();
    let mut opts = RasterCreationOptions::new();
    opts.add_name_value("TILED", "YES").unwrap();
    opts.add_name_value("COMPRESS", "DEFLATE").unwrap();
    let mut ds = driver
        .create_with_band_type_with_options::<T, _>(path, size.0, size.1, bands, &opts)
        .unwrap();
    ds.set_geo_transform(&[ORIGIN.0, pixel, 0.0, ORIGIN.1, 0.0, -pixel])
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(3157).unwrap())
        .unwrap();
    let data: Vec<T> = (0..size.1)
        .flat_map(|r| (0..size.0).map(move |c| (c, r)))
        .map(|(c, r)| f(c, r))
        .collect();
    for b in 1..=bands {
        let mut band = ds.rasterband(b).unwrap();
        band.set_no_data_value(nodata).unwrap();
        band.write((0, 0), size, &mut Buffer::new(size, data.clone()))
            .unwrap();
    }
}

fn read_band(path: &Path, band: usize) -> Vec<f64> {
    let ds = Dataset::open(path).unwrap();
    let b = ds.rasterband(band).unwrap();
    b.read_as::<f64>((0, 0), b.size(), b.size(), None)
        .unwrap()
        .data()
        .to_vec()
}

const NAD_TO_WGS: [&str; 10] = [
    "--s-ref",
    "nad83csrs",
    "--s-epoch",
    "2010",
    "--t-ref",
    "wgs84",
    "--t-epoch",
    "2024.5",
    "-q",
    "--max-error",
];

#[test]
fn dem_heights_and_georef_match_point_transform() {
    let dir = tempfile::tempdir().unwrap();
    let (input, output) = (dir.path().join("dem.tif"), dir.path().join("out.tif"));
    let (w, h, px) = (300, 200, 0.5);
    // Heights vary across the raster; one corner pixel is nodata.
    let height = |c: usize, r: usize| {
        if (c, r) == (0, 0) {
            NODATA as f32
        } else {
            (50.0 + 0.1 * c as f64 - 0.05 * r as f64) as f32
        }
    };
    make_raster::<f32>(&input, (w, h), px, 1, Some(NODATA), height);

    ras_trx()
        .arg(&input)
        .arg(&output)
        .args(NAD_TO_WGS)
        .args(["0.1", "--dem", "--s-vd", "cgg2013a", "--t-vd", "wgs84"])
        .assert()
        .success();

    let source =
        CrsSpec::new(Reference::Nad83Csrs, CoordType::Utm(10), 2010.0).vd(VerticalDatum::Cgg2013a);
    let target =
        CrsSpec::new(Reference::Wgs84, CoordType::Utm(10), 2024.5).vd(VerticalDatum::Wgs84);
    let t = transformer(source, target);

    let out = Dataset::open(&output).unwrap();
    let gt = out.geo_transform().unwrap();
    assert_eq!(out.spatial_ref().unwrap().auth_code().unwrap(), 32610);
    assert_eq!(
        out.metadata_item("CSRSRS_TARGET", "").unwrap(),
        "frame=wgs84 coords=utm10 epoch=2024.5 vd=wgs84"
    );
    let values = read_band(&output, 1);
    assert_eq!(values[0], NODATA);

    for (c, r) in [(1, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (137, 91)] {
        let (cc, rr) = (c as f64 + 0.5, r as f64 + 0.5);
        let mut p = [[
            ORIGIN.0 + cc * px,
            ORIGIN.1 - rr * px,
            f64::from(height(c, r)),
        ]];
        t.transform(&mut p).unwrap();
        let [x, y, z] = p[0];
        // Where the output raster puts this pixel's centre.
        let (ox, oy) = (gt[0] + cc * gt[1], gt[3] + rr * gt[5]);
        assert!((ox - x).abs() < 1e-3, "x at ({c},{r}): {ox} vs {x}");
        assert!((oy - y).abs() < 1e-3, "y at ({c},{r}): {oy} vs {y}");
        // Float32 storage: ~4e-6 m resolution at these heights.
        let got = values[r * w + c];
        assert!((got - z).abs() < 1e-3, "z at ({c},{r}): {got} vs {z}");
    }
}

#[test]
fn ortho_pixels_are_untouched_and_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("ortho.tif");
    let (fwd, back) = (dir.path().join("fwd.tif"), dir.path().join("back.tif"));
    make_raster::<u8>(&input, (256, 192), 0.25, 3, None, |c, r| {
        ((c * 7 + r * 13) % 256) as u8
    });

    ras_trx()
        .arg(&input)
        .arg(&fwd)
        .args(NAD_TO_WGS)
        .arg("0.1")
        .assert()
        .success();
    ras_trx()
        .arg(&fwd)
        .arg(&back)
        .args([
            "--s-ref",
            "wgs84",
            "--s-epoch",
            "2024.5",
            "--t-ref",
            "nad83csrs",
            "--t-epoch",
            "2010",
            "-q",
            "--cog",
        ])
        .assert()
        .success();

    for b in 1..=3 {
        assert_eq!(read_band(&input, b), read_band(&fwd, b));
        assert_eq!(read_band(&input, b), read_band(&back, b));
    }
    let (g0, g1, g2) = (
        Dataset::open(&input).unwrap().geo_transform().unwrap(),
        Dataset::open(&fwd).unwrap().geo_transform().unwrap(),
        Dataset::open(&back).unwrap().geo_transform().unwrap(),
    );
    // NAD83(CSRS) → WGS84 moves Victoria by roughly (-1.4, +0.3) m.
    assert!((g1[0] - g0[0] + 1.44).abs() < 0.05, "{g1:?}");
    assert!((g1[3] - g0[3] - 0.33).abs() < 0.05, "{g1:?}");
    assert!((g2[0] - g0[0]).abs() < 1e-3 && (g2[3] - g0[3]).abs() < 1e-3);
    assert_eq!(g2[1], g0[1]);
    assert_eq!(g2[5], g0[5]);
    let cog = Dataset::open(&back).unwrap();
    assert_eq!(
        cog.metadata_item("LAYOUT", "IMAGE_STRUCTURE").as_deref(),
        Some("COG")
    );
}

#[test]
fn rejects_integer_dem_and_geoid_without_dem() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("int.tif");
    let output = dir.path().join("out.tif");
    make_raster::<i16>(&input, (16, 16), 1.0, 1, None, |_, _| 5);

    let err = ras_trx()
        .arg(&input)
        .arg(&output)
        .args(NAD_TO_WGS)
        .args(["0.1", "--dem"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8_lossy(&err).contains("floating-point"));

    let err = ras_trx()
        .arg(&input)
        .arg(&output)
        .args(NAD_TO_WGS)
        .args(["0.1", "--s-vd", "cgg2013a"])
        .assert()
        .failure()
        .get_output()
        .stderr
        .clone();
    assert!(String::from_utf8_lossy(&err).contains("add --dem"));
    assert!(!output.exists());
}

#[test]
fn dry_run_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("in.tif");
    make_raster::<u8>(&input, (64, 64), 1.0, 1, None, |_, _| 1);
    let out = ras_trx()
        .arg(&input)
        .args(NAD_TO_WGS)
        .args(["0.1", "--dry-run"])
        .assert()
        .success()
        .get_output()
        .stderr
        .clone();
    let out = String::from_utf8_lossy(&out);
    assert!(out.contains("shift:") && out.contains("dry run"), "{out}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// Continuous source pixel coordinates of a ground position.
fn to_pixel(gt: &[f64; 6], x: f64, y: f64) -> (f64, f64) {
    ((x - gt[0]) / gt[1], (y - gt[3]) / gt[5])
}

#[test]
fn zone_change_resamples_sloped_dem() {
    let dir = tempfile::tempdir().unwrap();
    let (input, output) = (dir.path().join("dem.tif"), dir.path().join("z9.tif"));
    let (w, h, px) = (300, 200, 0.5);
    // A plane in pixel space: bilinear resampling reproduces it exactly.
    let plane = |c: f64, r: f64| 50.0 + 0.1 * c - 0.05 * r;
    make_raster::<f32>(&input, (w, h), px, 1, Some(NODATA), |c, r| {
        plane(c as f64, r as f64) as f32
    });

    ras_trx()
        .arg(&input)
        .arg(&output)
        .args(NAD_TO_WGS)
        .args(["0.1", "--dem", "--s-vd", "cgg2013a", "--t-vd", "wgs84"])
        .args(["--t-coords", "utm9"])
        .assert()
        .success();

    let out = Dataset::open(&output).unwrap();
    assert_eq!(out.spatial_ref().unwrap().auth_code().unwrap(), 32609);
    let gt = out.geo_transform().unwrap();
    assert_eq!((gt[1], gt[5]), (px, -px), "UTM → UTM keeps the pixel size");
    let (ow, _) = out.raster_size();
    let values = read_band(&output, 1);

    let source =
        CrsSpec::new(Reference::Nad83Csrs, CoordType::Utm(10), 2010.0).vd(VerticalDatum::Cgg2013a);
    let target = CrsSpec::new(Reference::Wgs84, CoordType::Utm(9), 2024.5).vd(VerticalDatum::Wgs84);
    let inverse = transformer(target, source);
    let src_gt = [ORIGIN.0, px, 0.0, ORIGIN.1, 0.0, -px];

    let mut checked = 0;
    for (c, r) in [(40, 30), (150, 100), (250, 170), (100, 160)] {
        let (cc, rr) = (c as f64 + 0.5, r as f64 + 0.5);
        let mut p = [[gt[0] + cc * gt[1], gt[3] + rr * gt[5], 0.0]];
        inverse.transform(&mut p).unwrap();
        let (sc, sr) = to_pixel(&src_gt, p[0][0], p[0][1]);
        if sc < 1.0 || sr < 1.0 || sc > w as f64 - 1.0 || sr > h as f64 - 1.0 {
            continue;
        }
        // Source height at that point, minus the inverse height change.
        let want = plane(sc - 0.5, sr - 0.5) - p[0][2];
        let got = values[r * ow + c];
        assert!((got - want).abs() < 1e-3, "({c},{r}): {got} vs {want}");
        checked += 1;
    }
    assert!(checked >= 3, "only {checked} pixels checked");
    // The rotated outline leaves nodata in the corners of the output grid.
    assert_eq!(values[0], NODATA);
}

#[test]
fn falls_back_to_resampling_and_masks_images_without_nodata() {
    let dir = tempfile::tempdir().unwrap();
    let (input, output) = (dir.path().join("img.tif"), dir.path().join("out.tif"));
    make_raster::<u8>(&input, (100, 80), 1.0, 3, None, |c, r| {
        ((c + r) % 200 + 20) as u8
    });
    ras_trx()
        .arg(&input)
        .arg(&output)
        .args(NAD_TO_WGS)
        // An impossible fit limit forces the resampling fallback.
        .args(["1e-12", "--resample", "nearest"])
        .assert()
        .success();

    let ds = Dataset::open(&output).unwrap();
    let gt = ds.geo_transform().unwrap();
    // Snapped to whole pixels.
    assert_eq!(gt[0], gt[0].round());
    assert_eq!(gt[3], gt[3].round());
    let band = ds.rasterband(1).unwrap();
    assert!(band.mask_flags().unwrap().is_per_dataset());
    let mask: Vec<u8> = band
        .open_mask_band()
        .unwrap()
        .read_as::<u8>((0, 0), band.size(), band.size(), None)
        .unwrap()
        .data()
        .to_vec();
    let valid = mask.iter().filter(|&&m| m == 255).count();
    let invalid = mask.iter().filter(|&&m| m == 0).count();
    assert_eq!(valid + invalid, mask.len());
    // ~1.4 m shift on a 1 m grid: one extra column, all of it outside.
    assert!(
        invalid > 0 && valid >= 100 * 80 - 200,
        "{valid} valid, {invalid} invalid"
    );
    // Nearest resampling only produces source values.
    let values = read_band(&output, 1);
    assert!(
        values
            .iter()
            .zip(&mask)
            .all(|(&v, &m)| m == 0 || (20.0..220.0).contains(&v))
    );
}
