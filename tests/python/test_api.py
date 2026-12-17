"""Python API behaviour: compatible with the old `csrspy` package, plus extras."""

import math

import numpy as np
import pytest
from csrsrs import CSRSTransformer, ProjError
from csrsrs.enums import CoordType, Reference, VerticalDatum

POINT = (-123.365646, 48.428421, 0.0)


def itrf14_to_utm10(**kw):
    return CSRSTransformer(
        s_ref_frame=Reference.ITRF14,
        s_coords=CoordType.GEOG,
        s_epoch=2010,
        t_ref_frame=Reference.NAD83CSRS,
        t_coords=CoordType.UTM10,
        **kw,
    )


def test_enums_and_strings_are_equivalent():
    a = itrf14_to_utm10()([POINT])
    b = CSRSTransformer(
        s_ref_frame="itrf14",
        s_coords="geog",
        s_epoch=2010,
        t_ref_frame="nad83csrs",
        t_coords="utm10",
    )([POINT])
    assert a == b


def test_defaults_follow_source():
    t = CSRSTransformer(
        s_ref_frame="nad83csrs", s_coords="utm10", s_epoch=2002, t_ref_frame="itrf14"
    )
    assert (t.t_coords, t.t_epoch, t.s_vd, t.t_vd) == ("utm10", 2002, "grs80", "grs80")


def test_call_accepts_any_iterable_and_returns_list():
    out = itrf14_to_utm10()(p for p in [POINT, POINT])
    assert isinstance(out, list)
    assert len(out) == 2
    assert out[0] == pytest.approx((472952.399, 5363983.346, 0.291), abs=1e-3)
    # Old usage pattern still works.
    assert next(iter(itrf14_to_utm10()([POINT]))) == out[0]


def test_call_accepts_numpy_and_sequences_like_csrspy():
    t = itrf14_to_utm10()
    expected = t([POINT])[0]
    arr = np.array([POINT, POINT])
    assert t(arr) == [expected, expected]  # (N, 3) array
    assert t(list(arr)) == [expected] * 2  # iterable of NumPy rows
    assert t([list(POINT)]) == [expected]  # lists
    assert t(np.array([POINT], dtype=np.float32))[0] == pytest.approx(expected, abs=1)


def test_call_rejects_wrong_point_length():
    with pytest.raises(ValueError, match="3 components"):
        itrf14_to_utm10()([(1.0, 2.0)])
    with pytest.raises(ValueError, match=r"shape \(N, 3\)"):
        itrf14_to_utm10()(np.zeros((4, 2)))


def test_epoch_shift_round_trips():
    fwd = CSRSTransformer(
        s_ref_frame="nad83csrs",
        s_coords="cart",
        s_epoch=1997.0,
        t_ref_frame="nad83csrs",
        t_epoch=2025.0,
    )
    back = CSRSTransformer(
        s_ref_frame="nad83csrs",
        s_coords="cart",
        s_epoch=2025.0,
        t_ref_frame="nad83csrs",
        t_epoch=1997.0,
    )
    x = np.array([[-2332023.027, -3541319.459, 4748619.68]])
    np.testing.assert_allclose(
        back.transform_array(fwd.transform_array(x)), x, rtol=0, atol=1e-6
    )


def test_transform_array_matches_call():
    t = itrf14_to_utm10()
    arr = np.array([POINT] * 1000)
    out = t.transform_array(arr)
    assert out.shape == (1000, 3)
    np.testing.assert_array_equal(out[0], t([POINT])[0])
    np.testing.assert_array_equal(arr[0], POINT)  # input untouched


def test_transform_array_rejects_bad_shape():
    with pytest.raises(ValueError, match=r"shape \(N, 3\)"):
        itrf14_to_utm10().transform_array(np.zeros((4, 2)))


@pytest.mark.parametrize(
    ("frame", "vd"),
    [
        (Reference.ITRF14, VerticalDatum.CGG2013A),
        (Reference.ITRF20, VerticalDatum.WGS84),
        (Reference.WGS84, VerticalDatum.HT2_2010v70),
        (Reference.NAD83CSRS, VerticalDatum.WGS84),
    ],
)
def test_incompatible_vertical_datum(frame, vd):
    with pytest.raises(ValueError, match="cannot be used with vertical datum"):
        CSRSTransformer(
            s_ref_frame=frame, s_coords="geog", s_epoch=2010, s_vd=vd, t_ref_frame=frame
        )


def test_unknown_names():
    with pytest.raises(KeyError):
        CSRSTransformer(
            s_ref_frame="itrf2099", s_coords="geog", s_epoch=2010, t_ref_frame="itrf14"
        )
    with pytest.raises(ValueError, match="UTM zone"):
        CSRSTransformer(
            s_ref_frame="itrf14", s_coords="utm30", s_epoch=2010, t_ref_frame="itrf14"
        )


def test_out_of_grid_points_are_inf():
    t = CSRSTransformer(
        s_ref_frame="nad83csrs",
        s_coords="geog",
        s_epoch=2010,
        t_ref_frame="nad83csrs",
        t_vd="cgg2013a",
    )
    good, bad = t([(-123.36, 48.43, 0), (-160, 10, 0)])
    assert all(map(math.isfinite, good))
    assert math.isinf(bad[0])


def test_missing_grid_raises_proj_error():
    with pytest.raises(ProjError, match="fetch-grids"):
        itrf14_to_utm10(t_epoch=2002, epoch_shift_grid="nope.tif")


def test_pipeline_is_exposed():
    p = itrf14_to_utm10(t_epoch=2002).pipeline
    assert p.startswith("+proj=pipeline")
    assert "+proj=deformation" in p
