//! Resampling fallback, for when a translation can't describe the
//! transformation (a UTM zone or coordinate type change, or a fit outside
//! `--max-error`).
//!
//! The output grid is the transformed source outline, snapped to whole pixels.
//! A tie grid in *output* pixel space is transformed back to the source with an
//! inverse [`CsrsTransformer`]. Its source pixel positions (and, for DEMs,
//! height changes) are interpolated bilinearly to every output pixel, and the
//! source is resampled there.

// Pixel indices and counts are far below 2^52, so usize ↔ f64 is exact.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

use anyhow::{Result, bail};
use csrsrs::CsrsTransformer;
use gdal::Dataset;
use gdal::raster::{Buffer, ColorInterpretation, RasterBand};
use rayon::prelude::*;

use crate::ties::{self, NorthUp, TieGrid, axis_nodes, axis_weights, midpoints, node_step};

/// Output window size in pixels (and the output tile size).
pub const WINDOW: usize = 512;
/// Refuse to create absurdly large outputs (usually a sign of a bad CRS).
const MAX_DIM: usize = 2_000_000;

/// Resampling kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Resample {
    Nearest,
    Bilinear,
    Cubic,
}

/// Output pixel → source pixel mapping.
pub struct Map {
    pub gt: NorthUp,
    pub width: usize,
    pub height: usize,
    grid: TieGrid,
    /// Continuous source pixel coordinates at the nodes (pixel `i` spans `[i, i+1)`).
    src_col: Vec<f64>,
    src_row: Vec<f64>,
    /// Forward height change at the nodes.
    dz: Vec<f64>,
    /// Largest interpolation error of the mapping at node-cell midpoints, in
    /// source pixels.
    pub max_interp_error_px: f64,
    /// Largest interpolation error of dz at the midpoints (m).
    pub max_dz_interp_error: f64,
    pub dz_range: (f64, f64),
}

/// The output grid: the forward-transformed source outline, snapped to
/// multiples of the output pixel size.
///
/// The pixel size is the source's when the units don't change (`same_units`),
/// `resolution` if given, and otherwise the size of a source pixel at the
/// raster centre after transformation.
///
/// # Errors
/// Fails if the outline can't be transformed or the output would be huge.
pub fn output_grid(
    src: &NorthUp,
    (w, h): (usize, usize),
    forward: &CsrsTransformer,
    same_units: bool,
    resolution: Option<f64>,
) -> Result<(NorthUp, usize, usize)> {
    // Pixel-edge positions along each edge (0..=w, 0..=h).
    let edge = |n: usize, px: f64| {
        let step = node_step(n, px, ties::MAX_NODE_SPACING_M);
        let mut v: Vec<f64> = (0..=n).step_by(step).map(|i| i as f64).collect();
        if *v.last().unwrap() < n as f64 {
            v.push(n as f64);
        }
        v
    };
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for c in edge(w, src.px) {
        pts.push((c, 0.0));
        pts.push((c, h as f64));
    }
    for r in edge(h, src.py) {
        pts.push((0.0, r));
        pts.push((w as f64, r));
    }
    // The centre and its neighbours, for the pixel size.
    let (cc, cr) = (w as f64 / 2.0, h as f64 / 2.0);
    pts.extend([(cc, cr), (cc + 1.0, cr), (cc, cr + 1.0)]);

    let (mut x, mut y): (Vec<f64>, Vec<f64>) = pts.iter().map(|&(c, r)| src.ground(c, r)).unzip();
    let mut z = vec![0.0; x.len()];
    if let Err(e) = forward.transform_columns(&mut x, &mut y, &mut z) {
        bail!("the raster outline could not be transformed ({e})");
    }
    let n = x.len();
    let (px, py) = if let Some(r) = resolution {
        (r, -r)
    } else if same_units {
        (src.px, src.py)
    } else {
        let (c0, c1, c2) = (
            (x[n - 3], y[n - 3]),
            (x[n - 2], y[n - 2]),
            (x[n - 1], y[n - 1]),
        );
        let px = (c1.0 - c0.0).hypot(c1.1 - c0.1);
        let py = (c2.0 - c0.0).hypot(c2.1 - c0.1);
        (px, -py)
    };
    let (mut lo_x, mut hi_x, mut lo_y, mut hi_y) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for (&gx, &gy) in x[..n - 3].iter().zip(&y[..n - 3]) {
        lo_x = lo_x.min(gx);
        hi_x = hi_x.max(gx);
        lo_y = lo_y.min(gy);
        hi_y = hi_y.max(gy);
    }
    let ay = py.abs();
    let x0 = (lo_x / px).floor() * px;
    let y0 = (hi_y / ay).ceil() * ay;
    let width = ((hi_x - x0) / px).ceil() as usize;
    let height = ((y0 - lo_y) / ay).ceil() as usize;
    if width == 0 || height == 0 || width > MAX_DIM || height > MAX_DIM {
        bail!("output grid would be {width} x {height} px; check the CRS and --resolution");
    }
    Ok((
        NorthUp {
            x0,
            px,
            y0,
            py: -ay,
        },
        width,
        height,
    ))
}

/// Source pixel coordinates (and forward dz) at the nodes of an inverse-transformed grid.
fn source_fields(grid: &TieGrid, out: &NorthUp, src: &NorthUp) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let nc = grid.cols.len();
    let mut col = Vec::with_capacity(grid.dx.len());
    let mut row = Vec::with_capacity(grid.dx.len());
    for k in 0..grid.dx.len() {
        let (gx, gy) = out.ground(grid.cols[k % nc], grid.rows[k / nc]);
        col.push((gx + grid.dx[k] - src.x0) / src.px);
        row.push((gy + grid.dy[k] - src.y0) / src.py);
    }
    // The inverse transform maps target height 0 to source height -dz.
    let dz = grid.dz.iter().map(|v| -v).collect();
    (col, row, dz)
}

/// Build the output → source mapping.
///
/// # Errors
/// Fails if PROJ can't transform the nodes.
pub fn build_map(
    out: NorthUp,
    (width, height): (usize, usize),
    src: &NorthUp,
    inverse: &CsrsTransformer,
) -> Result<Map> {
    let cols = axis_nodes(width, node_step(width, out.px, ties::MAX_NODE_SPACING_M));
    let rows = axis_nodes(height, node_step(height, out.py, ties::MAX_NODE_SPACING_M));
    let (mc, mr) = (midpoints(&cols), midpoints(&rows));
    let grid = ties::transform_nodes(&out, cols, rows, inverse)?;
    let check = ties::transform_nodes(&out, mc, mr, inverse)?;
    let (src_col, src_row, dz) = source_fields(&grid, &out, src);
    let (ccol, crow, cdz) = source_fields(&check, &out, src);

    let nc = check.cols.len();
    let (mut err_px, mut err_dz) = (0.0f64, 0.0f64);
    for k in 0..ccol.len() {
        let (c, r) = (check.cols[k % nc], check.rows[k / nc]);
        let ic = grid.interp_at_pixel(&src_col, c, r);
        let ir = grid.interp_at_pixel(&src_row, c, r);
        err_px = err_px.max((ic - ccol[k]).hypot(ir - crow[k]));
        err_dz = err_dz.max((grid.interp_at_pixel(&dz, c, r) - cdz[k]).abs());
    }
    let dz_range = dz
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    Ok(Map {
        gt: out,
        width,
        height,
        grid,
        src_col,
        src_row,
        dz,
        max_interp_error_px: err_px,
        max_dz_interp_error: err_dz,
        dz_range,
    })
}

/// A window of source pixels and their validity.
struct Window {
    x0: isize,
    y0: isize,
    w: usize,
    h: usize,
    data: Vec<f64>,
    valid: Vec<bool>,
}

impl Window {
    fn at(&self, i: isize, j: isize) -> (f64, bool) {
        let i = (i - self.x0).clamp(0, self.w as isize - 1) as usize;
        let j = (j - self.y0).clamp(0, self.h as isize - 1) as usize;
        let k = j * self.w + i;
        (self.data[k], self.valid[k])
    }

    fn nearest(&self, col: f64, row: f64) -> Option<f64> {
        let (v, ok) = self.at(col.floor() as isize, row.floor() as isize);
        ok.then_some(v)
    }

    /// Bilinear, renormalized over valid neighbours.
    fn bilinear(&self, col: f64, row: f64) -> Option<f64> {
        let (x, y) = (col - 0.5, row - 0.5);
        let (i0, j0) = (x.floor(), y.floor());
        let (fx, fy) = (x - i0, y - j0);
        let (i0, j0) = (i0 as isize, j0 as isize);
        let (mut acc, mut wsum) = (0.0, 0.0);
        for (dj, wy) in [(0, 1.0 - fy), (1, fy)] {
            for (di, wx) in [(0, 1.0 - fx), (1, fx)] {
                let (v, ok) = self.at(i0 + di, j0 + dj);
                let w = wx * wy;
                if ok && w > 0.0 {
                    acc += w * v;
                    wsum += w;
                }
            }
        }
        // Nothing valid nearby: use the containing pixel (if valid).
        if wsum < 1e-9 {
            return self.nearest(col, row);
        }
        Some(acc / wsum)
    }

    /// Keys cubic convolution (a = -0.5). `None` if any of the 4x4 neighbours
    /// is invalid.
    fn cubic(&self, col: f64, row: f64) -> Option<f64> {
        fn k(t: f64) -> f64 {
            let a = -0.5;
            let t = t.abs();
            if t <= 1.0 {
                ((a + 2.0) * t - (a + 3.0)) * t * t + 1.0
            } else if t < 2.0 {
                ((a * t - 5.0 * a) * t + 8.0 * a) * t - 4.0 * a
            } else {
                0.0
            }
        }
        let (x, y) = (col - 0.5, row - 0.5);
        let (i0, j0) = (x.floor(), y.floor());
        let (fx, fy) = (x - i0, y - j0);
        let (i0, j0) = (i0 as isize, j0 as isize);
        let wx = [k(fx + 1.0), k(fx), k(fx - 1.0), k(fx - 2.0)];
        let wy = [k(fy + 1.0), k(fy), k(fy - 1.0), k(fy - 2.0)];
        let mut acc = 0.0;
        for (dj, wy) in (-1..=2isize).zip(wy) {
            let mut row_acc = 0.0;
            for (di, wx) in (-1..=2isize).zip(wx) {
                let (v, ok) = self.at(i0 + di, j0 + dj);
                if !ok {
                    return None;
                }
                row_acc += wx * v;
            }
            acc += wy * row_acc;
        }
        Some(acc)
    }

    fn sample(&self, alg: Resample, col: f64, row: f64) -> Option<f64> {
        match alg {
            Resample::Nearest => self.nearest(col, row),
            Resample::Bilinear => self.bilinear(col, row),
            Resample::Cubic => self.cubic(col, row).or_else(|| self.bilinear(col, row)),
        }
    }
}

/// Validity of a window of `band`'s pixels from its GDAL mask (nodata, alpha,
/// or an explicit mask band).
fn read_valid(
    band: &RasterBand<'_>,
    x0: isize,
    y0: isize,
    w: usize,
    h: usize,
) -> Result<Vec<bool>> {
    if band.mask_flags()?.is_all_valid() {
        return Ok(vec![true; w * h]);
    }
    let mask = band.open_mask_band()?;
    let buf: Buffer<u8> = mask.read_as((x0, y0), (w, h), (w, h), None)?;
    Ok(buf.data().iter().map(|&m| m > 0).collect())
}

/// How invalid output pixels are marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// Every band has a nodata value; invalid pixels get it.
    Nodata,
    /// An alpha band (resampled with 0 outside the source) marks validity.
    Alpha,
    /// Neither: write a per-dataset mask band.
    Mask,
}

/// Choose how to mark invalid output pixels for this source.
///
/// # Errors
/// Fails if a band can't be read.
pub fn fill_mode(src: &Dataset) -> Result<Fill> {
    let mut all_nodata = true;
    for band in src.rasterbands() {
        let band = band?;
        if band.color_interpretation() == ColorInterpretation::AlphaBand {
            return Ok(Fill::Alpha);
        }
        all_nodata &= band.no_data_value().is_some();
    }
    Ok(if all_nodata { Fill::Nodata } else { Fill::Mask })
}

/// Resample every band of `src` into `dst` (already created with the output
/// grid, band types, nodata values and, for [`Fill::Mask`], a mask band).
///
/// # Errors
/// Fails on GDAL I/O errors.
pub fn run(
    src: &Dataset,
    dst: &Dataset,
    map: &Map,
    alg: Resample,
    dem: bool,
    fill: Fill,
) -> Result<()> {
    let (sw, sh) = src.raster_size();
    let cw = axis_weights(&map.grid.cols, map.width);
    let rw = axis_weights(&map.grid.rows, map.height);
    let bands = src.raster_count();
    let int_type: Vec<bool> = src
        .rasterbands()
        .map(|b| b.map(|b| b.band_type().is_integer()))
        .collect::<Result<_, _>>()?;

    for oy in (0..map.height).step_by(WINDOW) {
        let oh = WINDOW.min(map.height - oy);
        for ox in (0..map.width).step_by(WINDOW) {
            let ow = WINDOW.min(map.width - ox);
            let n = ow * oh;
            // Source positions for every output pixel in this window.
            let mut scol = Vec::with_capacity(n);
            let mut srow = Vec::with_capacity(n);
            let mut dz = Vec::with_capacity(if dem { n } else { 0 });
            for &rwt in &rw[oy..oy + oh] {
                for &cwt in &cw[ox..ox + ow] {
                    scol.push(map.grid.interp(&map.src_col, cwt, rwt));
                    srow.push(map.grid.interp(&map.src_row, cwt, rwt));
                    if dem {
                        dz.push(map.grid.interp(&map.dz, cwt, rwt));
                    }
                }
            }
            let inside: Vec<bool> = scol
                .iter()
                .zip(&srow)
                .map(|(&c, &r)| c >= 0.0 && r >= 0.0 && c < sw as f64 && r < sh as f64)
                .collect();
            let window = source_window(&scol, &srow, &inside, (sw, sh));

            let mut out_valid = vec![false; n];
            for b in 1..=bands {
                let sband = src.rasterband(b)?;
                let mut dband = dst.rasterband(b)?;
                let fill_value = match fill {
                    Fill::Nodata => sband.no_data_value().unwrap_or(0.0),
                    Fill::Alpha | Fill::Mask => 0.0,
                };
                let mut out = vec![fill_value; n];
                if let Some((x0, y0, w, h)) = window {
                    let buf: Buffer<f64> = sband.read_as((x0, y0), (w, h), (w, h), None)?;
                    let win = Window {
                        x0,
                        y0,
                        w,
                        h,
                        data: buf.into_shape_and_vec().1,
                        valid: read_valid(&sband, x0, y0, w, h)?,
                    };
                    // Sampling is pure; GDAL I/O stays on this thread.
                    let samples: Vec<Option<f64>> = (0..n)
                        .into_par_iter()
                        .with_min_len(ow)
                        .map(|k| {
                            inside[k]
                                .then(|| win.sample(alg, scol[k], srow[k]))
                                .flatten()
                        })
                        .collect();
                    for (k, s) in samples.into_iter().enumerate() {
                        if let Some(mut v) = s {
                            if dem {
                                v += dz[k];
                            }
                            out[k] = if int_type[b - 1] { v.round() } else { v };
                            if b == 1 {
                                out_valid[k] = true;
                            }
                        }
                    }
                }
                let mut buf = Buffer::new((ow, oh), out);
                dband.write((ox as isize, oy as isize), (ow, oh), &mut buf)?;
            }
            if fill == Fill::Mask {
                let band = dst.rasterband(1)?;
                let mut mask = band.open_mask_band()?;
                let m: Vec<u8> = out_valid.iter().map(|&v| if v { 255 } else { 0 }).collect();
                mask.write(
                    (ox as isize, oy as isize),
                    (ow, oh),
                    &mut Buffer::new((ow, oh), m),
                )?;
            }
        }
    }
    Ok(())
}

/// The source window covering every inside position plus a 2-pixel kernel
/// margin, clamped to the raster. `None` if no position is inside.
fn source_window(
    scol: &[f64],
    srow: &[f64],
    inside: &[bool],
    (sw, sh): (usize, usize),
) -> Option<(isize, isize, usize, usize)> {
    let (mut c0, mut c1, mut r0, mut r1) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for k in 0..scol.len() {
        if inside[k] {
            c0 = c0.min(scol[k]);
            c1 = c1.max(scol[k]);
            r0 = r0.min(srow[k]);
            r1 = r1.max(srow[k]);
        }
    }
    if !c0.is_finite() {
        return None;
    }
    let x0 = (c0.floor() as isize - 2).max(0);
    let y0 = (r0.floor() as isize - 2).max(0);
    let x1 = (c1.floor() as isize + 3).min(sw as isize);
    let y1 = (r1.floor() as isize + 3).min(sh as isize);
    Some((x0, y0, (x1 - x0) as usize, (y1 - y0) as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(w: usize, h: usize, f: impl Fn(usize, usize) -> f64) -> Window {
        let data = (0..h)
            .flat_map(|r| (0..w).map(move |c| (c, r)))
            .map(|(c, r)| f(c, r))
            .collect();
        Window {
            x0: 0,
            y0: 0,
            w,
            h,
            data,
            valid: vec![true; w * h],
        }
    }

    #[test]
    fn kernels_reproduce_linear_fields() {
        // v = 2c + 3r at pixel centres (c + 0.5, r + 0.5).
        let win = window(8, 8, |c, r| 2.0 * c as f64 + 3.0 * r as f64);
        let expect = |col: f64, row: f64| 2.0 * (col - 0.5) + 3.0 * (row - 0.5);
        for (col, row) in [(3.5, 4.5), (3.7, 4.2), (2.01, 5.99)] {
            assert!((win.bilinear(col, row).unwrap() - expect(col, row)).abs() < 1e-12);
            assert!((win.cubic(col, row).unwrap() - expect(col, row)).abs() < 1e-12);
        }
        assert_eq!(win.nearest(3.7, 4.2), Some(2.0 * 3.0 + 3.0 * 4.0));
    }

    #[test]
    fn invalid_neighbours() {
        let mut win = window(4, 4, |_, _| 10.0);
        win.data[5] = 1000.0; // (1, 1)
        win.valid[5] = false;
        // Bilinear renormalizes over the valid neighbours.
        assert_eq!(win.bilinear(1.9, 1.9), Some(10.0));
        // Cubic falls back to bilinear via `sample`.
        assert!(win.cubic(1.9, 1.9).is_none());
        assert_eq!(win.sample(Resample::Cubic, 1.9, 1.9), Some(10.0));
        // Nearest on the invalid pixel itself.
        assert_eq!(win.nearest(1.5, 1.5), None);
        // Bilinear exactly at the invalid pixel centre: only it has weight.
        assert_eq!(win.bilinear(1.5, 1.5), None);
    }

    #[test]
    fn window_bounds() {
        let w = source_window(&[1.2, 7.9], &[0.1, 3.3], &[true, true], (10, 5)).unwrap();
        assert_eq!(w, (0, 0, 10, 5));
        let w = source_window(&[5.5], &[2.5], &[true], (100, 100)).unwrap();
        assert_eq!(w, (3, 0, 5, 5));
        assert!(source_window(&[5.5], &[2.5], &[false], (100, 100)).is_none());
    }
}
