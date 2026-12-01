//! Calendar date → decimal year conversion.

/// Convert a calendar date to a decimal year, e.g. 2010-07-02 → 2010.5.
///
/// Counts whole days elapsed since 1 January, so `(2020, 1, 1)` is exactly `2020.0`.
///
/// # Panics
/// Panics if `month` is not 1..=12 or `day` is not valid for the month.
#[must_use]
pub fn date_to_decimal_year(year: i32, month: u32, day: u32) -> f64 {
    assert!((1..=12).contains(&month), "invalid month {month}");
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    assert!(
        (1..=month_days[month as usize - 1]).contains(&day),
        "invalid day {day} for month {month}"
    );
    let day_of_year: u32 = month_days[..month as usize - 1].iter().sum::<u32>() + day - 1;
    let year_len = if leap { 366.0 } else { 365.0 };
    f64::from(year) + f64::from(day_of_year) / year_len
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_years() {
        assert!((date_to_decimal_year(2020, 1, 1) - 2020.0).abs() < 1e-12);
        assert!((date_to_decimal_year(2021, 7, 2) - (2021.0 + 182.0 / 365.0)).abs() < 1e-12);
        assert!((date_to_decimal_year(2020, 12, 31) - (2020.0 + 365.0 / 366.0)).abs() < 1e-12);
    }

    #[test]
    #[should_panic(expected = "invalid day")]
    fn rejects_bad_day() {
        let _ = date_to_decimal_year(2021, 2, 29);
    }
}
