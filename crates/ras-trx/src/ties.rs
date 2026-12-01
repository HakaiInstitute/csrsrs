//! Tie-point grid: transform a sparse grid of pixel centres, then describe the
//! horizontal shift as a single translation and the vertical shift as a
//! bilinearly interpolated surface.
//!
//! Everything here works in *source* pixel space and uses no GDAL, so it can be
//! unit tested on its own.

// Pixel indices and counts are far below 2^52, so usize → f64 is exact.
#![allow(clippy::cast_precision_loss)]

use anyhow::{Result, bail};
use csrsrs::CsrsTransformer;

/// Nodes closer together than this in ground units are never needed: the NRCan
/// geoid and velocity grids are much coarser (1′ ≈ 1.2–1.8 km).
pub const MAX_NODE_SPACING_M: f64 = 250.0;
/// Every axis gets at least this many cells, so the fit is checked across the
/// whole raster even when it is small.
const MIN_CELLS_PER_AXIS: usize = 16;

/// A north-up affine geotransform (no rotation terms).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NorthUp {
    pub x0: f64,
    pub px: f64,
    pub y0: f64,
    /// Negative for the usual north-up raster.
    pub py: f64,
}

impl NorthUp {
    /// # Errors
    /// Fails for rotated or sheared geotransforms.
    pub fn from_gdal(gt: [f64; 6]) -> Result<Self> {
        if gt[2] != 0.0 || gt[4] != 0.0 {
            bail!("rotated or sheared geotransforms are not supported ({gt:?})");
        }
        Ok(Self {
            x0: gt[0],
            px: gt[1],
            y0: gt[3],
            py: gt[5],
        })
    }

    #[must_use]
    pub fn to_gdal(self) -> [f64; 6] {
        [self.x0, self.px, 0.0, self.y0, 0.0, self.py]
    }

    /// Ground coordinate of fractional pixel position `(col, row)`.
    #[must_use]
    pub fn ground(&self, col: f64, row: f64) -> (f64, f64) {
        (self.x0 + col * self.px, self.y0 + row * self.py)
    }

    #[must_use]
    pub fn translated(self, dx: f64, dy: f64) -> Self {
        Self {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            ..self
        }
    }
}

/// Node positions (pixel-centre coordinates) along one axis of `n` pixels.
/// Always includes the first and last pixel centres.
#[must_use]
pub fn axis_nodes(n: usize, step: usize) -> Vec<f64> {
    assert!(n > 0 && step > 0);
    let mut nodes: Vec<f64> = (0..n).step_by(step).map(|i| i as f64 + 0.5).collect();
    let last = n as f64 - 0.5;
    if *nodes.last().unwrap() < last {
        nodes.push(last);
    }
    nodes
}

/// Node step in pixels: about [`MAX_NODE_SPACING_M`] on the ground, but with at
/// least [`MIN_CELLS_PER_AXIS`] cells along the axis.
#[must_use]
pub fn node_step(n: usize, pixel_size: f64, max_spacing: f64) -> usize {
    // Positive and small (spacing / pixel size), so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let by_ground = (max_spacing / pixel_size.abs()).floor() as usize;
    let by_count = n.div_ceil(MIN_CELLS_PER_AXIS);
    by_ground.min(by_count).max(1)
}

/// Bilinear lookup along one axis: the index of the left node and the weight of
/// the right one.
#[derive(Debug, Clone, Copy)]
pub struct AxisWeight {
    pub i: usize,
    pub t: f64,
}

/// Precompute [`AxisWeight`]s for every pixel centre `0.5..n-0.5`.
#[must_use]
pub fn axis_weights(nodes: &[f64], n: usize) -> Vec<AxisWeight> {
    if nodes.len() == 1 {
        return vec![AxisWeight { i: 0, t: 0.0 }; n];
    }
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    for p in 0..n {
        let c = p as f64 + 0.5;
        while i + 2 < nodes.len() && c > nodes[i + 1] {
            i += 1;
        }
        let t = ((c - nodes[i]) / (nodes[i + 1] - nodes[i])).clamp(0.0, 1.0);
        out.push(AxisWeight { i, t });
    }
    out
}

/// Transformed tie grid. Values are stored row-major (`rows` outer).
#[derive(Debug, Clone)]
pub struct TieGrid {
    pub cols: Vec<f64>,
    pub rows: Vec<f64>,
    pub dx: Vec<f64>,
    pub dy: Vec<f64>,
    pub dz: Vec<f64>,
}

/// Transform the ground positions of the pixel-centre nodes `cols × rows`.
///
/// Heights are 0: the shifts between these frames depend on height only at
/// the parts-per-billion level (µm for terrain heights).
///
/// # Errors
/// Fails if any node is outside the grids PROJ needs.
pub fn transform_nodes(
    gt: &NorthUp,
    cols: Vec<f64>,
    rows: Vec<f64>,
    transformer: &CsrsTransformer,
) -> Result<TieGrid> {
    let n = cols.len() * rows.len();
    let (mut x, mut y) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for &r in &rows {
        for &c in &cols {
            let (gx, gy) = gt.ground(c, r);
            x.push(gx);
            y.push(gy);
        }
    }
    let (x0, y0) = (x.clone(), y.clone());
    let mut z = vec![0.0; n];
    if let Err(e) = transformer.transform_columns(&mut x, &mut y, &mut z) {
        let bad = x.iter().filter(|v| !v.is_finite()).count();
        bail!(
            "{bad} of {n} tie points could not be transformed. Is the raster inside \
             Canada and are the NRCan grids installed? ({e})"
        );
    }
    let dx = x.iter().zip(&x0).map(|(a, b)| a - b).collect();
    let dy = y.iter().zip(&y0).map(|(a, b)| a - b).collect();
    Ok(TieGrid {
        cols,
        rows,
        dx,
        dy,
        dz: z,
    })
}

impl TieGrid {
    /// Least-squares translation: the mean shift.
    #[must_use]
    pub fn mean_shift(&self) -> (f64, f64) {
        let n = self.dx.len() as f64;
        (
            self.dx.iter().sum::<f64>() / n,
            self.dy.iter().sum::<f64>() / n,
        )
    }

    /// Largest distance between any node's shift and `(dx, dy)`.
    #[must_use]
    pub fn max_residual(&self, dx: f64, dy: f64) -> f64 {
        self.dx
            .iter()
            .zip(&self.dy)
            .map(|(a, b)| (a - dx).hypot(b - dy))
            .fold(0.0, f64::max)
    }

    #[must_use]
    pub fn dz_range(&self) -> (f64, f64) {
        self.dz
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
                (lo.min(v), hi.max(v))
            })
    }

    /// Bilinearly interpolated dz from precomputed column and row weights.
    #[must_use]
    pub fn dz_at(&self, c: AxisWeight, r: AxisWeight) -> f64 {
        self.interp(&self.dz, c, r)
    }

    /// Bilinearly interpolate any per-node field (same layout as `dz`).
    #[must_use]
    pub fn interp(&self, field: &[f64], c: AxisWeight, r: AxisWeight) -> f64 {
        let nc = self.cols.len();
        let at = |ri: usize, ci: usize| field[ri * nc + ci];
        let c1 = (c.i + 1).min(nc - 1);
        let r1 = (r.i + 1).min(self.rows.len() - 1);
        let top = at(r.i, c.i) * (1.0 - c.t) + at(r.i, c1) * c.t;
        let bot = at(r1, c.i) * (1.0 - c.t) + at(r1, c1) * c.t;
        top * (1.0 - r.t) + bot * r.t
    }

    /// dz at an arbitrary pixel-centre coordinate (slow path, for checks).
    #[must_use]
    pub fn dz_at_pixel(&self, col: f64, row: f64) -> f64 {
        self.interp_at_pixel(&self.dz, col, row)
    }

    /// Any per-node field at an arbitrary pixel-centre coordinate.
    #[must_use]
    pub fn interp_at_pixel(&self, field: &[f64], col: f64, row: f64) -> f64 {
        self.interp(
            field,
            weight_at(&self.cols, col),
            weight_at(&self.rows, row),
        )
    }
}

fn weight_at(nodes: &[f64], c: f64) -> AxisWeight {
    if nodes.len() == 1 {
        return AxisWeight { i: 0, t: 0.0 };
    }
    let i = nodes
        .partition_point(|&v| v <= c)
        .saturating_sub(1)
        .min(nodes.len() - 2);
    let t = ((c - nodes[i]) / (nodes[i + 1] - nodes[i])).clamp(0.0, 1.0);
    AxisWeight { i, t }
}

/// Midpoints between consecutive nodes (for checking interpolation error).
#[must_use]
pub fn midpoints(nodes: &[f64]) -> Vec<f64> {
    if nodes.len() == 1 {
        return nodes.to_vec();
    }
    nodes
        .windows(2)
        .map(|w| f64::midpoint(w[0], w[1]))
        .collect()
}

/// Summary of how well the tie grid describes the transformation.
#[derive(Debug, Clone)]
pub struct Fit {
    /// Translation applied to the geotransform (ground units).
    pub dx: f64,
    pub dy: f64,
    /// Largest horizontal departure from the translation, at nodes and cell
    /// midpoints (ground units).
    pub max_residual: f64,
    /// Largest error of the bilinear dz surface at the cell midpoints (m).
    pub max_dz_interp_error: f64,
    pub dz_range: (f64, f64),
    pub nodes: (usize, usize),
}

/// Transform the tie grid and the cell midpoints and summarize the fit.
///
/// # Errors
/// Fails if PROJ can't transform the points.
pub fn fit(
    gt: &NorthUp,
    width: usize,
    height: usize,
    transformer: &CsrsTransformer,
) -> Result<(TieGrid, Fit)> {
    let max_spacing = MAX_NODE_SPACING_M;
    let cols = axis_nodes(width, node_step(width, gt.px, max_spacing));
    let rows = axis_nodes(height, node_step(height, gt.py, max_spacing));
    let (mc, mr) = (midpoints(&cols), midpoints(&rows));
    let grid = transform_nodes(gt, cols, rows, transformer)?;
    let check = transform_nodes(gt, mc, mr, transformer)?;

    let (dx, dy) = grid.mean_shift();
    let max_residual = grid.max_residual(dx, dy).max(check.max_residual(dx, dy));
    let nc = check.cols.len();
    let max_dz_interp_error = check
        .dz
        .iter()
        .enumerate()
        .map(|(k, &dz)| {
            let (c, r) = (check.cols[k % nc], check.rows[k / nc]);
            (grid.dz_at_pixel(c, r) - dz).abs()
        })
        .fold(0.0, f64::max);
    let summary = Fit {
        dx,
        dy,
        max_residual,
        max_dz_interp_error,
        dz_range: grid.dz_range(),
        nodes: (grid.cols.len(), grid.rows.len()),
    };
    Ok((grid, summary))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_include_edges() {
        assert_eq!(axis_nodes(10, 4), vec![0.5, 4.5, 8.5, 9.5]);
        assert_eq!(axis_nodes(9, 4), vec![0.5, 4.5, 8.5]);
        assert_eq!(axis_nodes(1, 4), vec![0.5]);
    }

    #[test]
    fn step_respects_spacing_and_count() {
        // 0.05 m pixels: 250 m would be 5000 px; 16 cells over 2000 px wins.
        assert_eq!(node_step(2000, 0.05, 250.0), 125);
        // 1 m pixels over 100 km: the 250 m spacing wins.
        assert_eq!(node_step(100_000, 1.0, 250.0), 250);
        assert_eq!(node_step(3, 1.0, 250.0), 1);
    }

    #[test]
    fn weights_match_slow_path_and_interpolate_planes() {
        let cols = axis_nodes(37, 5);
        let rows = axis_nodes(23, 4);
        let nc = cols.len();
        // dz = a plane, which bilinear interpolation must reproduce exactly.
        let dz: Vec<f64> = rows
            .iter()
            .flat_map(|&r| cols.iter().map(move |&c| 0.3 + 0.01 * c - 0.02 * r))
            .collect();
        let grid = TieGrid {
            cols: cols.clone(),
            rows: rows.clone(),
            dx: vec![0.0; dz.len()],
            dy: vec![0.0; dz.len()],
            dz,
        };
        assert_eq!(grid.dz.len(), nc * rows.len());
        let cw = axis_weights(&cols, 37);
        let rw = axis_weights(&rows, 23);
        for (r, &rwt) in rw.iter().enumerate() {
            for (c, &cwt) in cw.iter().enumerate() {
                let (cc, rr) = (c as f64 + 0.5, r as f64 + 0.5);
                let want = 0.3 + 0.01 * cc - 0.02 * rr;
                assert!((grid.dz_at(cwt, rwt) - want).abs() < 1e-12);
                assert!((grid.dz_at_pixel(cc, rr) - want).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn single_node_axis() {
        let w = axis_weights(&[0.5], 1);
        assert_eq!((w[0].i, w[0].t), (0, 0.0));
        let grid = TieGrid {
            cols: vec![0.5],
            rows: vec![0.5],
            dx: vec![1.0],
            dy: vec![2.0],
            dz: vec![3.0],
        };
        assert_eq!(grid.dz_at_pixel(0.5, 0.5), 3.0);
        assert_eq!(grid.mean_shift(), (1.0, 2.0));
    }
}
