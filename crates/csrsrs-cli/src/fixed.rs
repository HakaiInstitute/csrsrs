//! Fast fixed-precision float formatting, byte-identical to `format!("{v:.prec$}")`.
//!
//! std formats a fixed number of decimals by exact (big-number) arithmetic,
//! which dominates the CLI's run time. For typical coordinates, `|v| * 10^prec`
//! is computed with an error far below 0.5, so rounding it to an integer gives
//! the same digits, unless it lands near a rounding tie. Those cases, and any
//! value out of range, fall back to std.

use std::fmt::Write;

/// Largest scaled magnitude handled by the fast path. Below 2^40, the scaled
/// value is off by at most 2^40 * 2^-53 = 2^-13 from the exact product.
const MAX_SCALED: f64 = 1_099_511_627_776.0; // 2^40
/// Scaled values whose fractional part is within this of 0.5 fall back to std.
const TIE_MARGIN: f64 = 1.0 / 1024.0;

const POW10: [u64; 16] = {
    let mut p = [1u64; 16];
    let mut i = 1;
    while i < 16 {
        p[i] = p[i - 1] * 10;
        i += 1;
    }
    p
};

/// Append `v` with `prec` decimal places to `out`, exactly as `{v:.prec$}` would.
pub fn push_fixed(out: &mut String, v: f64, prec: usize) {
    if let Some(&p) = POW10.get(prec) {
        #[allow(clippy::cast_precision_loss)] // p <= 10^15 < 2^53: exact
        let scaled = v.abs() * p as f64;
        if scaled < MAX_SCALED {
            let floor = scaled.floor();
            let frac = scaled - floor; // exact
            if (frac - 0.5).abs() > TIE_MARGIN {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = floor as u64 + u64::from(frac > 0.5);
                if v.is_sign_negative() {
                    out.push('-');
                }
                let _ = write!(out, "{}", n / p);
                if prec > 0 {
                    let _ = write!(out, ".{:0prec$}", n % p);
                }
                return;
            }
        }
    }
    let _ = write!(out, "{v:.prec$}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(v: f64, prec: usize) {
        let mut s = String::new();
        push_fixed(&mut s, v, prec);
        assert_eq!(s, format!("{v:.prec$}"), "v = {v:e}, prec = {prec}");
    }

    #[test]
    fn edge_cases_match_std() {
        let vals = [
            0.0,
            -0.0,
            -1e-12,
            0.5,
            1.5,
            2.5,
            -2.5,
            0.125,
            0.000_5,
            9.999_999_999_5,
            1e300,
            f64::MIN_POSITIVE,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            -123.365_646_123_456_7,
            6_378_137.123_45,
            MAX_SCALED,
        ];
        for v in vals {
            for prec in 0..=17 {
                check(v, prec);
            }
        }
    }

    #[test]
    fn random_values_match_std() {
        // xorshift64*: deterministic, no dependencies.
        let mut s = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            s.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        for _ in 0..200_000 {
            let r = next();
            #[allow(clippy::cast_precision_loss)]
            let unit = (r >> 11) as f64 / (1u64 << 53) as f64;
            // Magnitudes from 1e-6 to 1e8, both signs.
            let exp = f64::from((r % 15) as u32) - 6.0;
            let v = (unit - 0.5) * 2.0 * 10f64.powf(exp);
            #[allow(clippy::cast_possible_truncation)]
            check(v, (r >> 4) as usize % 13);
            // Values on a decimal grid, which sit near rounding ties.
            #[allow(clippy::cast_precision_loss)]
            let grid = (r % 2_000_000) as f64 / 1000.0 - 1000.0;
            check(grid, 2);
            check(grid + 0.0005, 3);
        }
    }
}
