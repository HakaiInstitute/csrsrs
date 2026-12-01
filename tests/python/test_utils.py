from datetime import date

import pytest
from csrsrs.utils import date_to_decimal_year


@pytest.mark.parametrize(
    ("d", "expected"),
    [
        (date(2020, 1, 1), 2020.0),
        (date(2021, 7, 2), 2021 + 182 / 365),
        (date(2020, 12, 31), 2020 + 365 / 366),
    ],
)
def test_date_to_decimal_year(d, expected):
    assert date_to_decimal_year(d) == pytest.approx(expected)
