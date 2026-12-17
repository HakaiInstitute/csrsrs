//! Tie-point grid: transform a sparse grid of pixel centres, then describe the
//! transformation over the whole raster from those samples: as a single
//! translation, or as bilinearly interpolated fields (height change, source
//! pixel position).
//!
//! Every grid is checked against the transformation at its cell midpoints, so
//! callers get the interpolation error along with each field.
//!
//! Nothing here uses GDAL or needs PROJ: the transformation comes in through
//! [`Transform`], so tests can use an analytic stand-in.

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

/// Transforms ground coordinates in place, as separate x, y, z columns.
///
/// Points that can't be transformed must be set to a non-finite value and the
/// call must return an error.
pub trait Transform {
    /// # Errors
    /// Fails if any point can't be transformed.
    fn transform(&self, x: &mut [f64], y: &mut [f64], z: &mut [f64]) -> Result<()>;
}

impl Transform for CsrsTransformer {
    fn transform(&self, x: &mut [f64], y: &mut [f64], z: &mut [f64]) -> Result<()> {
        Ok(self.transform_columns(x, y, z)?)
    }
}

impl<F> Transform for F
where
    F: Fn(&mut [f64], &mut [f64], &mut [f64]) -> Result<()>,
{
    fn transform(&self, x: &mut [f64], y: &mut [f64], z: &mut [f64]) -> Result<()> {
        self(x, y, z)
    }
}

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

/// Node step in pixels: about [`MAX_NODE_SPACING_M`] on the ground, but with at
/// least [`MIN_CELLS_PER_AXIS`] cells along the axis.
#[must_use]
pub fn node_step(n: usize, pixel_size: f64) -> usize {
    // Positive and small (spacing / pixel size), so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let by_ground = (MAX_NODE_SPACING_M / pixel_size.abs()).floor() as usize;
    let by_count = n.div_ceil(MIN_CELLS_PER_AXIS);
    by_ground.min(by_count).max(1)
}

/// Node positions (pixel-centre coordinates) along one axis of `n` pixels.
/// Always includes the first and last pixel centres.
fn axis_nodes(n: usize, step: usize) -> Vec<f64> {
    assert!(n > 0 && step > 0);
    let mut nodes: Vec<f64> = (0..n).step_by(step).map(|i| i as f64 + 0.5).collect();
    let last = n as f64 - 0.5;
    if *nodes.last().unwrap() < last {
        nodes.push(last);
    }
    nodes
}

/// Midpoints between consecutive nodes.
fn midpoints(nodes: &[f64]) -> Vec<f64> {
    if nodes.len() == 1 {
        return nodes.to_vec();
    }
    nodes
        .windows(2)
        .map(|w| f64::midpoint(w[0], w[1]))
        .collect()
}

/// Bilinear lookup along one axis: the index of the left node and the weight of
/// the right one.
#[derive(Debug, Clone, Copy)]
struct AxisWeight {
    i: usize,
    t: f64,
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

/// [`AxisWeight`]s for every pixel centre `0.5..n-0.5`, in one pass.
fn axis_weights(nodes: &[f64], n: usize) -> Vec<AxisWeight> {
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

/// Bilinear interpolation of row-major `values` on a `cols × rows` node grid.
fn interp(values: &[f64], ncols: usize, nrows: usize, c: AxisWeight, r: AxisWeight) -> f64 {
    let at = |ri: usize, ci: usize| values[ri * ncols + ci];
    let c1 = (c.i + 1).min(ncols - 1);
    let r1 = (r.i + 1).min(nrows - 1);
    let top = at(r.i, c.i) * (1.0 - c.t) + at(r.i, c1) * c.t;
    let bot = at(r1, c.i) * (1.0 - c.t) + at(r1, c1) * c.t;
    top * (1.0 - r.t) + bot * r.t
}

/// One transformed point: its ground position and the shift the transformation
/// applied to it (heights start at 0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
    pub dz: f64,
}

/// Transform points at `cols × rows` (row-major) pixel positions.
///
/// Heights are 0: the shifts between these frames depend on height only at
/// the parts-per-billion level (µm for terrain heights).
fn transform_points(
    gt: &NorthUp,
    cols: &[f64],
    rows: &[f64],
    transform: &impl Transform,
) -> Result<Vec<Sample>> {
    let n = cols.len() * rows.len();
    let (mut x, mut y) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for &r in rows {
        for &c in cols {
            let (gx, gy) = gt.ground(c, r);
            x.push(gx);
            y.push(gy);
        }
    }
    let (x0, y0) = (x.clone(), y.clone());
    let mut z = vec![0.0; n];
    if let Err(e) = transform.transform(&mut x, &mut y, &mut z) {
        let bad = x.iter().filter(|v| !v.is_finite()).count();
        bail!(
            "{bad} of {n} tie points could not be transformed. Is the raster inside \
             Canada and are the NRCan grids installed? ({e})"
        );
    }
    Ok((0..n)
        .map(|k| Sample {
            x: x0[k],
            y: y0[k],
            dx: x[k] - x0[k],
            dy: y[k] - y0[k],
            dz: z[k],
        })
        .collect())
}

/// The transformation sampled on a sparse grid of pixel centres, plus a check
/// sample at every cell midpoint.
#[derive(Debug, Clone)]
pub struct TieGrid {
    cols: Vec<f64>,
    rows: Vec<f64>,
    nodes: Vec<Sample>,
    check_cols: Vec<f64>,
    check_rows: Vec<f64>,
    checks: Vec<Sample>,
}

/// The best single translation and how far the transformation departs from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Translation {
    /// Least-squares (mean) shift in ground units.
    pub dx: f64,
    pub dy: f64,
    /// Largest horizontal departure from the shift, at the nodes and cell
    /// midpoints (ground units).
    pub max_residual: f64,
}

impl TieGrid {
    /// Sample `transform` over a `width × height` raster with geotransform `gt`.
    ///
    /// Nodes are about [`MAX_NODE_SPACING_M`] apart and always include the
    /// edge pixel centres.
    ///
    /// # Errors
    /// Fails if any point can't be transformed.
    pub fn sample(
        gt: &NorthUp,
        (width, height): (usize, usize),
        transform: &impl Transform,
    ) -> Result<Self> {
        let cols = axis_nodes(width, node_step(width, gt.px));
        let rows = axis_nodes(height, node_step(height, gt.py));
        let (check_cols, check_rows) = (midpoints(&cols), midpoints(&rows));
        let nodes = transform_points(gt, &cols, &rows, transform)?;
        let checks = transform_points(gt, &check_cols, &check_rows, transform)?;
        Ok(Self {
            cols,
            rows,
            nodes,
            check_cols,
            check_rows,
            checks,
        })
    }

    /// Number of nodes along each axis (columns, rows).
    #[must_use]
    pub fn shape(&self) -> (usize, usize) {
        (self.cols.len(), self.rows.len())
    }

    #[must_use]
    pub fn translation(&self) -> Translation {
        let n = self.nodes.len() as f64;
        let dx = self.nodes.iter().map(|s| s.dx).sum::<f64>() / n;
        let dy = self.nodes.iter().map(|s| s.dy).sum::<f64>() / n;
        let max_residual = self
            .nodes
            .iter()
            .chain(&self.checks)
            .map(|s| (s.dx - dx).hypot(s.dy - dy))
            .fold(0.0, f64::max);
        Translation {
            dx,
            dy,
            max_residual,
        }
    }

    /// A per-point quantity, interpolated bilinearly between the nodes.
    #[must_use]
    pub fn field(&self, f: impl Fn(&Sample) -> f64) -> Field {
        let values: Vec<f64> = self.nodes.iter().map(&f).collect();
        let (nc, nr) = self.shape();
        let ncheck = self.check_cols.len();
        let max_interp_error = self
            .checks
            .iter()
            .enumerate()
            .map(|(k, s)| {
                let c = weight_at(&self.cols, self.check_cols[k % ncheck]);
                let r = weight_at(&self.rows, self.check_rows[k / ncheck]);
                (interp(&values, nc, nr, c, r) - f(s)).abs()
            })
            .fold(0.0, f64::max);
        let range = values
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
                (lo.min(v), hi.max(v))
            });
        Field {
            cols: self.cols.clone(),
            rows: self.rows.clone(),
            values,
            max_interp_error,
            range,
        }
    }
}

/// A quantity known at the [`TieGrid`] nodes and interpolated bilinearly
/// between them.
#[derive(Debug, Clone)]
pub struct Field {
    cols: Vec<f64>,
    rows: Vec<f64>,
    values: Vec<f64>,
    /// Largest interpolation error at the cell midpoints.
    pub max_interp_error: f64,
    /// Smallest and largest value at the nodes.
    pub range: (f64, f64),
}

impl Field {
    /// Prepare to evaluate the field at every pixel of a `width × height`
    /// raster (the one the [`TieGrid`] was sampled on).
    #[must_use]
    pub fn on_pixels(&self, width: usize, height: usize) -> PixelField<'_> {
        PixelField {
            field: self,
            cw: axis_weights(&self.cols, width),
            rw: axis_weights(&self.rows, height),
        }
    }
}

/// A [`Field`] with precomputed weights for every pixel of its raster.
pub struct PixelField<'a> {
    field: &'a Field,
    cw: Vec<AxisWeight>,
    rw: Vec<AxisWeight>,
}

impl PixelField<'_> {
    /// The field at the centre of pixel `(col, row)`.
    #[must_use]
    pub fn at(&self, col: usize, row: usize) -> f64 {
        let f = self.field;
        interp(
            &f.values,
            f.cols.len(),
            f.rows.len(),
            self.cw[col],
            self.rw[row],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 m pixels, origin (1000, 2000).
    const GT: NorthUp = NorthUp {
        x0: 1000.0,
        px: 1.0,
        y0: 2000.0,
        py: -1.0,
    };

    fn shift(dx: f64, dy: f64, dz: impl Fn(f64, f64) -> f64) -> impl Transform {
        move |x: &mut [f64], y: &mut [f64], z: &mut [f64]| {
            for k in 0..x.len() {
                z[k] += dz(x[k], y[k]);
                x[k] += dx;
                y[k] += dy;
            }
            Ok(())
        }
    }

    #[test]
    fn nodes_include_edges() {
        assert_eq!(axis_nodes(10, 4), vec![0.5, 4.5, 8.5, 9.5]);
        assert_eq!(axis_nodes(9, 4), vec![0.5, 4.5, 8.5]);
        assert_eq!(axis_nodes(1, 4), vec![0.5]);
    }

    #[test]
    fn step_respects_spacing_and_count() {
        // 0.05 m pixels: 250 m would be 5000 px; 16 cells over 2000 px wins.
        assert_eq!(node_step(2000, 0.05), 125);
        // 1 m pixels over 100 km: the 250 m spacing wins.
        assert_eq!(node_step(100_000, 1.0), 250);
        assert_eq!(node_step(3, 1.0), 1);
    }

    #[test]
    fn pure_translation_fits_exactly() {
        let grid = TieGrid::sample(&GT, (300, 200), &shift(3.0, -2.0, |_, _| 0.0)).unwrap();
        let t = grid.translation();
        assert!(
            (t.dx - 3.0).abs() < 1e-9 && (t.dy + 2.0).abs() < 1e-9,
            "{t:?}"
        );
        assert!(t.max_residual < 1e-9, "{t:?}");
        assert_eq!(grid.shape(), (17, 17));
    }

    #[test]
    fn rotation_shows_up_as_residual() {
        // Rotate by 1e-4 rad about the raster centre: the corners move by
        // about θ · half-diagonal relative to the mean (not exactly, as the
        // nodes aren't symmetric about the centre).
        let (cx, cy) = GT.ground(50.0, 50.0);
        let theta: f64 = 1e-4;
        let rotate = move |x: &mut [f64], y: &mut [f64], _: &mut [f64]| {
            for k in 0..x.len() {
                let (ex, ey) = (x[k] - cx, y[k] - cy);
                x[k] = cx + ex * theta.cos() - ey * theta.sin();
                y[k] = cy + ex * theta.sin() + ey * theta.cos();
            }
            Ok(())
        };
        let t = TieGrid::sample(&GT, (100, 100), &rotate)
            .unwrap()
            .translation();
        let corner = theta * 49.5 * 2f64.sqrt();
        assert!(
            (t.max_residual / corner - 1.0).abs() < 0.1,
            "{t:?} vs {corner}"
        );
    }

    #[test]
    fn planar_field_has_no_interpolation_error() {
        let plane = |x: f64, y: f64| 0.3 + 0.01 * x - 0.02 * y;
        let (w, h) = (37, 23);
        let grid = TieGrid::sample(&GT, (w, h), &shift(0.0, 0.0, plane)).unwrap();
        let dz = grid.field(|s| s.dz);
        assert!(dz.max_interp_error < 1e-12);
        let px = dz.on_pixels(w, h);
        for r in 0..h {
            for c in 0..w {
                let (x, y) = GT.ground(c as f64 + 0.5, r as f64 + 0.5);
                assert!((px.at(c, r) - plane(x, y)).abs() < 1e-12);
            }
        }
        let (lo, hi) = dz.range;
        assert!((lo - plane(1000.5, 2000.0 - 0.5)).abs() < 1e-12);
        assert!((hi - plane(1036.5, 2000.0 - 22.5)).abs() < 1e-12);
    }

    #[test]
    fn curved_field_reports_interpolation_error() {
        let bowl = |x: f64, _: f64| (x - 1000.0).powi(2) * 1e-3;
        let grid = TieGrid::sample(&GT, (300, 10), &shift(0.0, 0.0, bowl)).unwrap();
        // Bilinear between nodes 19 px apart overestimates x² by (19/2)² at the
        // midpoint.
        let err = grid.field(|s| s.dz).max_interp_error;
        assert!((err - 9.5f64.powi(2) * 1e-3).abs() < 1e-9, "{err}");
    }

    #[test]
    fn single_pixel_raster() {
        let grid = TieGrid::sample(&GT, (1, 1), &shift(1.0, 2.0, |_, _| 3.0)).unwrap();
        assert_eq!(grid.shape(), (1, 1));
        let t = grid.translation();
        assert_eq!((t.dx, t.dy, t.max_residual), (1.0, 2.0, 0.0));
        assert_eq!(grid.field(|s| s.dz).on_pixels(1, 1).at(0, 0), 3.0);
    }

    #[test]
    fn failed_points_are_counted() {
        let fail_east = |x: &mut [f64], _: &mut [f64], _: &mut [f64]| {
            for v in x.iter_mut().filter(|v| **v > 1050.0) {
                *v = f64::INFINITY;
            }
            bail!("outside the grid")
        };
        let err = TieGrid::sample(&GT, (100, 2), &fail_east).unwrap_err();
        assert!(
            err.to_string()
                .contains("tie points could not be transformed"),
            "{err}"
        );
    }
}
