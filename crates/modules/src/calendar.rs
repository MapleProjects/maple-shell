//! Calendar arithmetic for the clock popover.
//!
//! Kept in its own module because two surfaces need it (the bar's clock
//! popover and, before it was removed, the right sidebar) and because the
//! conversions are pure functions that are worth testing on their own.

/// Today as (year, month, day), in the local timezone.
///
/// The civil-from-days algorithm is Howard Hinnant's: it converts a day count
/// since the Unix epoch into a calendar date without any table, which keeps
/// this dependency-free.
pub fn today_ymd() -> (i64, i64, i64) {
    // LOCAL date, not the UTC day count: between 19:00 and 23:59 local time the
    // UTC day is already tomorrow, so the calendar highlighted the wrong day.
    if let Some(t) = maple_providers::localtime::now() {
        return (t.year as i64, t.month as i64, t.day as i64);
    }
    // Fallback: civil-from-days on the UTC count.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86400) as i64;
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i64;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as i64;
    (y, m, d)
}

/// Weekday of the 1st of the month, 0 = Monday.
pub fn weekday_of_first(year: i64, month: i64) -> i64 {
    // Zeller's congruence: h is 0=Saturday, 1=Sunday, 2=Monday…
    let (y, m) = if month <= 2 {
        (year - 1, month + 12)
    } else {
        (year, month)
    };
    let k = y % 100;
    let j = y / 100;
    let h = (1 + (13 * (m + 1)) / 5 + k + k / 4 + j / 4 + 5 * j) % 7;
    // Shift so 0 = Monday.
    (h + 5) % 7
}

/// Number of days in a month, leap years included.
pub fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Step one month forward or back, rolling the year over.
pub fn shift_month(year: i64, month: i64, delta: i64) -> (i64, i64) {
    let total = year * 12 + (month - 1) + delta;
    let y = total.div_euclid(12);
    let m = total.rem_euclid(12) + 1;
    (y, m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_years_are_handled() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
    }

    #[test]
    fn month_lengths_are_right() {
        assert_eq!(days_in_month(2026, 1), 31);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn shifting_months_rolls_the_year() {
        assert_eq!(shift_month(2026, 12, 1), (2027, 1));
        assert_eq!(shift_month(2026, 1, -1), (2025, 12));
        assert_eq!(shift_month(2026, 6, 0), (2026, 6));
        assert_eq!(shift_month(2026, 1, -13), (2024, 12));
    }

    #[test]
    fn weekday_of_first_is_zero_for_monday() {
        // 2026-12-01 is a Tuesday, so the 1st sits in the second column.
        assert_eq!(weekday_of_first(2026, 12), 1);
        // 2026-06-01 is a Monday.
        assert_eq!(weekday_of_first(2026, 6), 0);
    }

    #[test]
    fn today_is_a_plausible_date() {
        let (y, m, d) = today_ymd();
        assert!((2020..2100).contains(&y), "year out of range: {y}");
        assert!((1..=12).contains(&m), "month out of range: {m}");
        assert!((1..=31).contains(&d), "day out of range: {d}");
    }
}
