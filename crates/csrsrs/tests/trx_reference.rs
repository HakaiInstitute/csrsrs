//! Reference cases from NRCan TRX / GPS-H, shared with the Python test suite via
//! `tests/fixtures/trx_cases.toml` at the repository root.
//!
//! Grid files must be installed (see `scripts/fetch-grids.sh`). If they live
//! somewhere PROJ doesn't search, set `CSRSRS_GRID_DIR`.

use std::path::Path;

use csrsrs::{CrsSpec, CsrsTransformer, TransformerBuilder};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    case: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    source: Spec,
    target: Spec,
    input: [f64; 3],
    expected: [f64; 3],
    xy_tol: f64,
    h_tol: f64,
}

#[derive(Deserialize)]
struct Spec {
    frame: String,
    coords: String,
    epoch: f64,
    vd: String,
}

impl Spec {
    fn to_crs(&self) -> CrsSpec {
        CrsSpec::new(
            self.frame.parse().unwrap(),
            self.coords.parse().unwrap(),
            self.epoch,
        )
        .vd(self.vd.parse().unwrap())
    }
}

fn cases() -> Vec<Case> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/trx_cases.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    toml::from_str::<Fixture>(&text).unwrap().case
}

fn builder(s: CrsSpec, t: CrsSpec) -> TransformerBuilder {
    let b = CsrsTransformer::builder(s, t);
    match std::env::var_os("CSRSRS_GRID_DIR") {
        Some(dir) => b.search_path(dir),
        None => b,
    }
}

fn build(s: CrsSpec, t: CrsSpec) -> CsrsTransformer {
    builder(s, t).build().unwrap_or_else(|e| panic!("{e}"))
}

/// Tolerance for geographic output is in degrees; for ECEF/UTM it's metres.
fn check(name: &str, got: [f64; 3], want: [f64; 3], xy_tol: f64, h_tol: f64) -> Option<String> {
    let tols = [xy_tol, xy_tol, h_tol];
    let bad: Vec<_> = (0..3)
        .filter(|&i| (got[i] - want[i]).abs() > tols[i])
        .collect();
    (!bad.is_empty()).then(|| {
        format!(
            "{name}: got {got:?}, expected {want:?} (tol xy={xy_tol}, h={h_tol}), bad axes {bad:?}"
        )
    })
}

#[test]
fn trx_reference_cases() {
    let cases = cases();
    assert!(cases.len() >= 60, "fixture looks truncated");
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|c| {
            let t = build(c.source.to_crs(), c.target.to_crs());
            let mut pts = [c.input];
            t.transform(&mut pts)
                .unwrap_or_else(|e| panic!("{}: {e}", c.name));
            check(&c.name, pts[0], c.expected, c.xy_tol, c.h_tol)
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Transforming forward and then back again should return the input.
#[test]
fn roundtrip_cases() {
    let failures: Vec<String> = cases()
        .iter()
        .filter_map(|c| {
            let (s, t) = (c.source.to_crs(), c.target.to_crs());
            let mut pts = [c.input];
            build(s, t).transform(&mut pts).unwrap();
            build(t, s).transform(&mut pts).unwrap();
            // Much tighter than the 1 mm reference tolerance: going there and back must
            // undo itself, which catches approximate inverses (e.g. `+inv deformation`).
            let xy_tol = if s.coords == csrsrs::CoordType::Geog {
                1e-10
            } else {
                1e-5
            };
            check(
                &format!("{} (roundtrip)", c.name),
                pts[0],
                c.input,
                xy_tol,
                1e-5,
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Snapshot every generated pipeline so changes show up clearly in review.
/// This needs no grid files.
#[test]
fn pipeline_snapshots() {
    for c in cases() {
        let p = CsrsTransformer::builder(c.source.to_crs(), c.target.to_crs())
            .pipeline()
            .unwrap();
        insta::assert_snapshot!(c.name.clone(), p);
    }
}

#[test]
fn batch_matches_single_point() {
    let c = &cases()[0];
    let t = build(c.source.to_crs(), c.target.to_crs());
    let mut single = [c.input];
    t.transform(&mut single).unwrap();

    let mut many = vec![c.input; 1000];
    t.transform(&mut many).unwrap();
    assert!(many.iter().all(|p| {
        p.iter()
            .zip(single[0])
            .all(|(a, b)| a.to_bits() == b.to_bits())
    }));

    let (mut x, mut y, mut z): (Vec<_>, Vec<_>, Vec<_>) = (
        vec![c.input[0]; 10],
        vec![c.input[1]; 10],
        vec![c.input[2]; 10],
    );
    t.transform_columns(&mut x, &mut y, &mut z).unwrap();
    assert_eq!([x[9], y[9], z[9]], single[0]);
}

#[test]
fn out_of_grid_point_reports_error() {
    use csrsrs::{CoordType::Geog, Reference as R, VerticalDatum as V};
    let t = build(
        CrsSpec::new(R::Nad83Csrs, Geog, 2010.0),
        CrsSpec::new(R::Nad83Csrs, Geog, 2010.0).vd(V::Cgg2013a),
    );
    // Second point is in the middle of the Pacific, outside the Canadian geoid grid.
    let mut pts = [[-123.36, 48.43, 0.0], [-160.0, 10.0, 0.0]];
    let err = t.transform(&mut pts).unwrap_err();
    assert!(
        matches!(err, csrsrs::Error::Transform { index: 1, .. }),
        "{err}"
    );
    assert!(pts[0][2].is_finite());
    assert!(pts[1][0].is_infinite());
}

#[test]
fn missing_grid_gives_helpful_error() {
    use csrsrs::{CoordType::Geog, Reference as R};
    let err = CsrsTransformer::builder(
        CrsSpec::new(R::Nad83Csrs, Geog, 2010.0),
        CrsSpec::new(R::Nad83Csrs, Geog, 2002.0),
    )
    .epoch_shift_grid("does_not_exist.tif")
    .build()
    .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("fetch-grids"), "{msg}");
}
