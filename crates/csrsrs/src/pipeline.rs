//! Builds a single PROJ pipeline for a source → target transformation.
//!
//! Every transformation is put into the same shape, with NAD83(CSRS) as the hub:
//!
//! ```text
//! input coords      → geodetic (radians)   unitconvert | inv utm | inv cart
//! source geoid      → ellipsoidal height   vgridshift                (if source vd is a geoid)
//!                   → ECEF                 cart
//! source frame      → NAD83(CSRS)          helmert                   (unless source is NAD83)
//! source epoch      → target epoch         set v_4, deformation      (if epochs differ)
//! NAD83(CSRS)       → target frame         inv helmert               (unless target is NAD83)
//!                   → geodetic (radians)   inv cart
//! ellipsoidal height → target geoid        inv vgridshift            (if target vd is a geoid)
//!                   → output coords        unitconvert | utm | cart
//! ```
//!
//! Adjacent steps that cancel out (e.g. `cart` followed by `inv cart`) are removed.
//!
//! The 4th coordinate component (time) is set to the source epoch on input. The
//! time-dependent Helmert uses it. For an epoch shift, `set +v_4` first moves
//! it to the target epoch, then a *forward* `deformation` step anchored at the
//! source epoch applies `x + (t_epoch - s_epoch) * v(x)`. That is the NRCan
//! linear velocity model, evaluated in a single step.
//!
//! PROJ's `+inv +proj=deformation` is avoided because it solves the same model
//! iteratively and does not fully converge over long epoch spans (about 0.1 mm
//! off over 13 years, growing with the span), and forward/backward shifts would
//! then not round-trip.

use std::fmt::{self, Write as _};

use crate::frame::Helmert;
use crate::{CoordType, CrsSpec, VerticalDatum};

/// Epochs closer than this are treated as equal (no deformation step).
const EPOCH_EPS: f64 = 1e-8;

/// Default NRCan velocity grid used to shift NAD83(CSRS) coordinates between epochs.
pub const DEFAULT_EPOCH_SHIFT_GRID: &str = "ca_nrc_NAD83v70VG.tif";

/// One step in a PROJ pipeline.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Degrees ↔ radians for horizontal components. `inv` = radians → degrees.
    DegToRad { inv: bool },
    /// UTM projection. `inv` = projected → geodetic. Uses the WGS84 ellipsoid when
    /// the coordinates are referenced to WGS84 ellipsoidal heights, GRS80 otherwise.
    Utm { zone: u8, wgs84: bool, inv: bool },
    /// Geodetic ↔ ECEF on GRS80. `inv` = ECEF → geodetic.
    Cart { inv: bool },
    /// Geoid model. Forward = orthometric → ellipsoidal; `inv` = ellipsoidal → orthometric.
    VGridShift { grid: &'static str, inv: bool },
    /// Frame → NAD83(CSRS). `inv` = NAD83(CSRS) → frame.
    Helmert { params: &'static Helmert, inv: bool },
    /// Shift NAD83(CSRS) ECEF coordinates from `s_epoch` to the observation epoch (`t`),
    /// which a preceding [`Step::SetEpoch`] has set to the target epoch.
    EpochShift { s_epoch: f64, grid: String },
    /// Set the time component to `epoch` (forward direction only).
    SetEpoch { epoch: f64 },
}

impl Step {
    /// Whether PROJ reads a grid file for this step.
    pub(crate) fn reads_grid(&self) -> bool {
        matches!(self, Self::VGridShift { .. } | Self::EpochShift { .. })
    }

    fn cancels(&self, next: &Step) -> bool {
        match (self, next) {
            (Self::DegToRad { inv: a }, Self::DegToRad { inv: b })
            | (Self::Cart { inv: a }, Self::Cart { inv: b }) => a != b,
            (
                Self::Utm {
                    zone: z1,
                    wgs84: e1,
                    inv: a,
                },
                Self::Utm {
                    zone: z2,
                    wgs84: e2,
                    inv: b,
                },
            ) => z1 == z2 && e1 == e2 && a != b,
            // Adjacent, so both are evaluated at the same horizontal position.
            (Self::VGridShift { grid: g1, inv: a }, Self::VGridShift { grid: g2, inv: b }) => {
                g1 == g2 && a != b
            }
            _ => false,
        }
    }
}

fn inv(flag: bool) -> &'static str {
    if flag { "+inv " } else { "" }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DegToRad { inv: false } => {
                f.write_str("+proj=unitconvert +xy_in=deg +xy_out=rad")
            }
            Self::DegToRad { inv: true } => f.write_str("+proj=unitconvert +xy_in=rad +xy_out=deg"),
            Self::Utm {
                zone,
                wgs84,
                inv: i,
            } => {
                let ellps = if *wgs84 { "WGS84" } else { "GRS80" };
                write!(f, "{}+proj=utm +zone={zone} +ellps={ellps}", inv(*i))
            }
            Self::Cart { inv: i } => write!(f, "{}+proj=cart +ellps=GRS80", inv(*i)),
            Self::VGridShift { grid, inv: i } => {
                write!(f, "{}+proj=vgridshift +grids={grid} +multiplier=1", inv(*i))
            }
            Self::Helmert { params, inv: i } => write!(f, "{}{}", inv(*i), params.to_proj()),
            Self::EpochShift { s_epoch, grid } => {
                write!(f, "+proj=deformation +t_epoch={s_epoch:.5} +grids={grid}")
            }
            Self::SetEpoch { epoch } => write!(f, "+proj=set +v_4={epoch:.5} +omit_inv"),
        }
    }
}

/// The step that takes `spec` coordinates to geodetic radians.
///
/// Geographic and ECEF coordinates are the same whichever ellipsoid they're
/// read on (to well under 0.1 mm), so only UTM depends on WGS84 vs GRS80.
fn to_geodetic(spec: &CrsSpec) -> Step {
    match spec.coords {
        CoordType::Geog => Step::DegToRad { inv: false },
        CoordType::Cart => Step::Cart { inv: true },
        CoordType::Utm(zone) => Step::Utm {
            zone,
            wgs84: spec.vd == VerticalDatum::Wgs84,
            inv: true,
        },
    }
}

fn from_geodetic(spec: &CrsSpec) -> Step {
    match to_geodetic(spec) {
        Step::DegToRad { .. } => Step::DegToRad { inv: true },
        Step::Cart { .. } => Step::Cart { inv: false },
        Step::Utm { zone, wgs84, .. } => Step::Utm {
            zone,
            wgs84,
            inv: false,
        },
        _ => unreachable!(),
    }
}

/// Build the ordered steps that take coordinates from `source` to `target`.
#[must_use]
pub fn build_steps(source: &CrsSpec, target: &CrsSpec, epoch_shift_grid: &str) -> Vec<Step> {
    let mut steps = Vec::with_capacity(12);

    steps.push(to_geodetic(source));
    if let Some(grid) = source.vd.geoid_grid() {
        steps.push(Step::VGridShift { grid, inv: false });
    }
    steps.push(Step::Cart { inv: false });

    if let Some(params) = source.frame.helmert_to_nad83() {
        steps.push(Step::Helmert { params, inv: false });
    }
    if (target.epoch - source.epoch).abs() > EPOCH_EPS {
        steps.push(Step::SetEpoch {
            epoch: target.epoch,
        });
        steps.push(Step::EpochShift {
            s_epoch: source.epoch,
            grid: epoch_shift_grid.to_owned(),
        });
    }
    if let Some(params) = target.frame.helmert_to_nad83() {
        steps.push(Step::Helmert { params, inv: true });
    }

    steps.push(Step::Cart { inv: true });
    if let Some(grid) = target.vd.geoid_grid() {
        steps.push(Step::VGridShift { grid, inv: true });
    }
    steps.push(from_geodetic(target));

    simplify(steps)
}

/// Remove adjacent pairs of steps that cancel out. Repeats until nothing changes.
fn simplify(steps: Vec<Step>) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::with_capacity(steps.len());
    for step in steps {
        if out.last().is_some_and(|prev| prev.cancels(&step)) {
            out.pop();
        } else {
            out.push(step);
        }
    }
    out
}

/// Render steps as a PROJ pipeline definition (one step per line).
#[must_use]
pub fn to_proj_string(steps: &[Step]) -> String {
    if steps.is_empty() {
        return "+proj=noop".to_owned();
    }
    let mut s = String::from("+proj=pipeline");
    for step in steps {
        let _ = write!(s, "\n  +step {step}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Reference as R, VerticalDatum as V};
    use CoordType::{Cart, Geog, Utm};

    fn pipe(s: CrsSpec, t: CrsSpec) -> String {
        to_proj_string(&build_steps(&s, &t, DEFAULT_EPOCH_SHIFT_GRID))
    }

    #[test]
    fn identity_is_noop() {
        let s = CrsSpec::new(R::Nad83Csrs, Geog, 2010.0);
        assert_eq!(pipe(s, s), "+proj=noop");
        let s = CrsSpec::new(R::Nad83Csrs, Utm(10), 2010.0);
        assert_eq!(pipe(s, s), "+proj=noop");
        let s = s.vd(V::Cgg2013a);
        assert_eq!(pipe(s, s), "+proj=noop");
    }

    #[test]
    fn cart_to_cart_cancels_geodetic_roundtrip() {
        let s = CrsSpec::new(R::Itrf14, Cart, 2010.0);
        let t = CrsSpec::new(R::Nad83Csrs, Cart, 2010.0);
        let p = pipe(s, t);
        assert!(!p.contains("proj=cart"), "{p}");
        assert!(p.contains("proj=helmert"), "{p}");
    }

    #[test]
    fn same_epoch_has_no_deformation() {
        let s = CrsSpec::new(R::Itrf14, Geog, 2010.0);
        let t = CrsSpec::new(R::Nad83Csrs, Geog, 2010.0);
        assert!(!pipe(s, t).contains("deformation"));
        let t = CrsSpec::new(R::Nad83Csrs, Geog, 2002.0);
        assert!(pipe(s, t).contains("+t_epoch=2010.00000"));
    }

    #[test]
    fn epoch_shift_is_forward_deformation_after_set() {
        let s = CrsSpec::new(R::Nad83Csrs, Cart, 2010.0);
        let t = CrsSpec::new(R::Nad83Csrs, Cart, 2023.5);
        insta::assert_snapshot!(pipe(s, t), @r"
        +proj=pipeline
          +step +proj=set +v_4=2023.50000 +omit_inv
          +step +proj=deformation +t_epoch=2010.00000 +grids=ca_nrc_NAD83v70VG.tif
        ");
    }

    #[test]
    fn geoids_on_both_sides() {
        let s = CrsSpec::new(R::Nad83Csrs, Utm(10), 2002.0).vd(V::Cgg2013a);
        let t = CrsSpec::new(R::Nad83Csrs, Utm(10), 2002.0).vd(V::Ht2_2010v70);
        insta::assert_snapshot!(pipe(s, t), @r"
        +proj=pipeline
          +step +inv +proj=utm +zone=10 +ellps=GRS80
          +step +proj=vgridshift +grids=ca_nrc_CGG2013an83.tif +multiplier=1
          +step +inv +proj=vgridshift +grids=ca_nrc_HT2_2010v70.tif +multiplier=1
          +step +proj=utm +zone=10 +ellps=GRS80
        ");
    }
}
