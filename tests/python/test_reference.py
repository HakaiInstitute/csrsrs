"""NRCan TRX / GPS-H reference cases, shared with the Rust tests."""

import tomllib
from pathlib import Path

import pytest
from csrsrs import CSRSTransformer

FIXTURE = Path(__file__).parents[1] / "fixtures" / "trx_cases.toml"
CASES = tomllib.loads(FIXTURE.read_text())["case"]


def make(case):
    s, t = case["source"], case["target"]
    return CSRSTransformer(
        s_ref_frame=s["frame"],
        s_coords=s["coords"],
        s_epoch=s["epoch"],
        s_vd=s["vd"],
        t_ref_frame=t["frame"],
        t_coords=t["coords"],
        t_epoch=t["epoch"],
        t_vd=t["vd"],
    )


@pytest.mark.parametrize("case", CASES, ids=[c["name"] for c in CASES])
def test_reference_case(case):
    (x, y, z) = make(case)([tuple(case["input"])])[0]
    ex, ey, ez = case["expected"]
    assert x == pytest.approx(ex, abs=case["xy_tol"])
    assert y == pytest.approx(ey, abs=case["xy_tol"])
    assert z == pytest.approx(ez, abs=case["h_tol"])
