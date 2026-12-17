//! Runs points through PROJ in spatial order.
//!
//! PROJ reads grids (geoids, the velocity grid) from tiled, deflate-compressed
//! GeoTIFFs and caches only a few decompressed tiles per grid. Points in
//! arbitrary order make it inflate a tile for nearly every point, which costs
//! ~100× the transformation itself. Each block of points is therefore sorted
//! along a Z-order curve, transformed, and scattered back into place.
//!
//! PROJ transforms every point independently, so the results are bit-for-bit
//! the same as transforming in the original order.

use crate::CoordType;
use crate::proj::Operation;

/// Points per sorted block. Bounds the extra memory (32 bytes per point) and
/// lets the block index share a `u64` sort key with the curve position.
const BLOCK_BITS: u32 = 20;
const BLOCK: usize = 1 << BLOCK_BITS;
/// Bits per axis of the curve position: `2 * AXIS_BITS + BLOCK_BITS <= 64`.
const AXIS_BITS: u32 = 22;
/// Below this many points, sorting can't save a meaningful number of tile reads.
const MIN_SORTED: usize = 64;

/// Transform `pts` in place. Returns PROJ's error message if any point failed.
pub(crate) fn trans_xyz(
    op: &Operation,
    pts: &mut [[f64; 3]],
    t: f64,
    coords: CoordType,
) -> Option<String> {
    if pts.len() < MIN_SORTED {
        return op.trans_xyz(pts, t);
    }
    let mut err = None;
    let mut buf = Vec::with_capacity(pts.len().min(BLOCK));
    for block in pts.chunks_mut(BLOCK) {
        let order = curve_order(block.iter().map(|p| plane(*p, coords)));
        buf.clear();
        buf.extend(order.iter().map(|&i| block[i as usize]));
        let e = op.trans_xyz(&mut buf, t);
        err = err.or(e);
        for (&i, p) in order.iter().zip(&buf) {
            block[i as usize] = *p;
        }
    }
    err
}

/// Transform separate x, y, z columns (of equal length) in place.
pub(crate) fn trans_columns(
    op: &Operation,
    x: &mut [f64],
    y: &mut [f64],
    z: &mut [f64],
    t: f64,
    coords: CoordType,
) -> Option<String> {
    if x.len() < MIN_SORTED {
        return op.trans_columns(x, y, z, t);
    }
    let mut err = None;
    let mut buf = Vec::with_capacity(x.len().min(BLOCK));
    for ((x, y), z) in x
        .chunks_mut(BLOCK)
        .zip(y.chunks_mut(BLOCK))
        .zip(z.chunks_mut(BLOCK))
    {
        let order = curve_order((0..x.len()).map(|i| plane([x[i], y[i], z[i]], coords)));
        buf.clear();
        buf.extend(order.iter().map(|&i| {
            let i = i as usize;
            [x[i], y[i], z[i]]
        }));
        let e = op.trans_xyz(&mut buf, t);
        err = err.or(e);
        for (&i, p) in order.iter().zip(&buf) {
            let i = i as usize;
            [x[i], y[i], z[i]] = *p;
        }
    }
    err
}

/// A 2D position that varies continuously over the Earth's surface, used only
/// to order points.
fn plane([x, y, z]: [f64; 3], coords: CoordType) -> [f64; 2] {
    match coords {
        CoordType::Geog | CoordType::Utm(_) => [x, y],
        // Geocentric longitude and latitude.
        CoordType::Cart => [y.atan2(x), z.atan2(x.hypot(y))],
    }
}

/// Indices of a block (at most [`BLOCK`] points) sorted along a Z-order curve
/// over the block's bounding box. Non-finite positions sort first.
fn curve_order(pos: impl Iterator<Item = [f64; 2]> + Clone) -> Vec<u32> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in pos.clone() {
        for k in 0..2 {
            if p[k].is_finite() {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    let max_cell = f64::from((1u32 << AXIS_BITS) - 1);
    let scale = [0, 1].map(|k| {
        let span = hi[k] - lo[k];
        if span > 0.0 { max_cell / span } else { 0.0 }
    });
    let cell = |k: usize, v: f64| -> u64 {
        // `as` saturates, and maps NaN to 0.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let c = ((v - lo[k]) * scale[k]) as u32;
        u64::from(c.min((1 << AXIS_BITS) - 1))
    };

    let mut keys: Vec<u64> = pos
        .enumerate()
        .map(|(i, p)| {
            let z = if p[0].is_finite() && p[1].is_finite() {
                spread(cell(0, p[0])) | (spread(cell(1, p[1])) << 1)
            } else {
                0
            };
            (z << BLOCK_BITS) | i as u64
        })
        .collect();
    keys.sort_unstable();
    let mask = (1u64 << BLOCK_BITS) - 1;
    #[allow(clippy::cast_possible_truncation)]
    keys.into_iter().map(|k| (k & mask) as u32).collect()
}

/// Spread the low 32 bits of `v` to the even bit positions.
fn spread(mut v: u64) -> u64 {
    v &= 0xFFFF_FFFF;
    v = (v | (v << 16)) & 0x0000_FFFF_0000_FFFF;
    v = (v | (v << 8)) & 0x00FF_00FF_00FF_00FF;
    v = (v | (v << 4)) & 0x0F0F_0F0F_0F0F_0F0F;
    v = (v | (v << 2)) & 0x3333_3333_3333_3333;
    (v | (v << 1)) & 0x5555_5555_5555_5555
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_interleaves() {
        assert_eq!(spread(0b1011), 0b100_0101);
        assert_eq!(spread(u64::from(u32::MAX)), 0x5555_5555_5555_5555);
    }

    #[test]
    fn order_is_a_permutation_in_z_order() {
        // A 4×4 grid given in reverse row-major order.
        let pts: Vec<[f64; 2]> = (0..16)
            .rev()
            .map(|i| [f64::from(i % 4), f64::from(i / 4)])
            .collect();
        let order = curve_order(pts.iter().copied());
        let visited: Vec<[f64; 2]> = order.iter().map(|&i| pts[i as usize]).collect();
        assert_eq!(
            &visited[..4],
            &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
        );
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..16).collect::<Vec<u32>>());
    }

    #[test]
    fn non_finite_and_degenerate_positions() {
        let pts = [
            [f64::NAN, 1.0],
            [5.0, 5.0],
            [f64::INFINITY, 0.0],
            [5.0, 5.0],
        ];
        let mut order = curve_order(pts.iter().copied());
        order.sort_unstable();
        assert_eq!(order, [0, 1, 2, 3]);
    }
}
