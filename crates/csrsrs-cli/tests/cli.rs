use assert_cmd::Command;

fn csrsrs() -> Command {
    let mut cmd = Command::cargo_bin("csrsrs").unwrap();
    if let Some(dir) = std::env::var_os("CSRSRS_GRID_DIR") {
        cmd.arg("--grid-dir").arg(dir);
    }
    cmd
}

const ITRF14_TO_UTM10: [&str; 12] = [
    "--s-ref",
    "itrf14",
    "--s-coords",
    "geog",
    "--s-epoch",
    "2010",
    "--t-ref",
    "nad83csrs",
    "--t-coords",
    "utm10",
    "--t-epoch",
    "2010",
];

#[test]
fn transforms_stdin_and_keeps_extra_columns() {
    let out = csrsrs()
        .args(ITRF14_TO_UTM10)
        .write_stdin("lon,lat,h,id\n-123.365646,48.428421,0,pt1\n")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let out = String::from_utf8(out).unwrap();
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("lon,lat,h,id"));
    let fields: Vec<&str> = lines.next().unwrap().split(',').collect();
    assert_eq!(fields.len(), 4);
    assert!((fields[0].parse::<f64>().unwrap() - 472_952.399).abs() < 1e-3);
    assert!((fields[1].parse::<f64>().unwrap() - 5_363_983.346).abs() < 1e-3);
    assert!((fields[2].parse::<f64>().unwrap() - 0.291).abs() < 1e-3);
    assert_eq!(fields[3], "pt1");
}

#[test]
fn print_pipeline() {
    csrsrs()
        .args(ITRF14_TO_UTM10)
        .arg("--print-pipeline")
        .assert()
        .success()
        .stdout(predicates::str::starts_with("+proj=pipeline"));
}

#[test]
fn invalid_combination_is_an_error() {
    csrsrs()
        .args([
            "--s-ref",
            "itrf14",
            "--s-coords",
            "geog",
            "--s-epoch",
            "2010",
        ])
        .args(["--s-vd", "cgg2013a", "--t-ref", "nad83csrs"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("ITRF frames must use GRS80"));
}

#[test]
fn out_of_grid_points_fail_with_inf() {
    csrsrs()
        .args([
            "--s-ref",
            "nad83csrs",
            "--s-coords",
            "geog",
            "--s-epoch",
            "2010",
        ])
        .args(["--t-ref", "nad83csrs", "--t-vd", "cgg2013a"])
        .write_stdin("-123.36 48.43 0\n-160 10 0\n")
        .assert()
        .code(1)
        .stdout(predicates::str::contains("inf"));
}

#[test]
fn target_vertical_datum_defaults_to_source() {
    csrsrs()
        .args([
            "--s-ref",
            "nad83csrs",
            "--s-coords",
            "utm10",
            "--s-epoch",
            "2010",
            "--s-vd",
            "cgg2013a",
            "--t-ref",
            "nad83csrs",
            "--print-pipeline",
        ])
        .assert()
        .success()
        .stdout("+proj=noop\n");
}
