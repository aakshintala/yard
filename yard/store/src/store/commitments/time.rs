//! Commitment and store date and time utilities. Edit for parsing and formatting times.

use super::{DAY_MS, MINUTE_MS};
use crate::values::ids::Timestamp;

/// `YYYY-MM-DDTHH:MMZ`, UTC, to ms. None when malformed or not a real date.
pub fn parse_at(text: &str) -> Option<Timestamp> {
    let b = text.as_bytes();
    let shape = b.len() == 17
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b'Z';
    if !shape {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = &text[range];
        digits
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute) = (number(11..13)?, number(14..16)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    // A day past the month's end lands in the next month.
    if civil_from_days(days) != (year, month, day) {
        return None;
    }
    Some(Timestamp(days * DAY_MS + (hour * 60 + minute) * MINUTE_MS))
}

/// `YYYY-MM-DD` to 00:00 UTC of that day, in ms. None when malformed or
/// not a real date.
pub fn parse_day(text: &str) -> Option<Timestamp> {
    (text.len() == 10)
        .then(|| parse_at(&format!("{text}T00:00Z")))
        .flatten()
}

/// `at` as `YYYY-MM-DDTHH:MMZ`, UTC, seconds dropped.
pub fn format_at(at: Timestamp) -> String {
    let days = at.0.div_euclid(DAY_MS);
    let minutes = at.0.rem_euclid(DAY_MS) / MINUTE_MS;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}Z",
        minutes / 60,
        minutes % 60
    )
}

/// A GitHub timestamp (`YYYY-MM-DDTHH:MM:SSZ`) `seconds` earlier, in the
/// same form; `None` for text that is not one.
pub fn stamp_before(text: &str, seconds: i64) -> Option<String> {
    let b = text.as_bytes();
    let shape = b.len() == 20
        && [
            (4, b'-'),
            (7, b'-'),
            (10, b'T'),
            (13, b':'),
            (16, b':'),
            (19, b'Z'),
        ]
        .iter()
        .all(|(at, byte)| b[*at] == *byte);
    let field = |from: usize, to: usize| -> Option<i64> {
        let digits = &text[from..to];
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    };
    if !shape {
        return None;
    }
    let days = days_from_civil(field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let second_of_day = field(11, 13)? * 3_600 + field(14, 16)? * 60 + field(17, 19)?;
    let at = days * 86_400 + second_of_day - seconds;
    let (year, month, day) = civil_from_days(at.div_euclid(86_400));
    let of_day = at.rem_euclid(86_400);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        of_day / 3_600,
        of_day / 60 % 60,
        of_day % 60
    ))
}

/// A GitHub timestamp (`YYYY-MM-DDTHH:MM:SSZ`) as a time, or `None` for text
/// that is not one.
pub fn parse_stamp(text: &str) -> Option<Timestamp> {
    let minute = text.get(..16)?;
    let (seconds, tail) = (text.get(17..19)?, text.get(19..)?);
    if tail != "Z" || text.as_bytes().get(16) != Some(&b':') {
        return None;
    }
    let seconds: i64 = seconds
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| seconds.parse().ok())
        .flatten()
        .filter(|seconds| *seconds < 60)?;
    let at = parse_at(&format!("{minute}Z"))?;
    Some(Timestamp(at.0 + seconds * 1_000))
}

/// `at` as GitHub's `YYYY-MM-DDTHH:MM:SSZ`, UTC, milliseconds dropped.
pub fn format_stamp(at: Timestamp) -> String {
    let seconds = at.0.rem_euclid(DAY_MS) / 1_000 % 60;
    let minute = format_at(at);
    format!("{}:{seconds:02}Z", minute.trim_end_matches('Z'))
}

/// `at` as `YYYYMMDDTHHMMSSZ`, UTC: a timestamp for a file name, which
/// sorts by time.
pub(in crate::store) fn file_stamp(at: Timestamp) -> String {
    let days = at.0.div_euclid(DAY_MS);
    let seconds = at.0.rem_euclid(DAY_MS) / 1_000;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The time a [`file_stamp`] names, or `None` for text that is not one.
pub(in crate::store) fn parse_file_stamp(text: &str) -> Option<Timestamp> {
    let bytes = text.as_bytes();
    let shape = bytes.len() == 16
        && bytes[8] == b'T'
        && bytes[15] == b'Z'
        && bytes[..8]
            .iter()
            .chain(&bytes[9..15])
            .all(u8::is_ascii_digit);
    if !shape {
        return None;
    }
    let field = |from: usize, to: usize| text[from..to].parse::<i64>().ok();
    let days = days_from_civil(field(0, 4)?, field(4, 6)?, field(6, 8)?);
    let seconds = field(9, 11)? * 3_600 + field(11, 13)? * 60 + field(13, 15)?;
    Some(Timestamp(days * DAY_MS + seconds * 1_000))
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's
/// algorithm).
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date `days` after 1970-01-01, the inverse of [`days_from_civil`].
pub(in crate::store) fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// An age in words, as the console prints one: "1 minute", "2 hours",
/// "3 days", in the largest whole unit.
pub fn age_words(ms: i64) -> String {
    let minutes = (ms / 60_000).max(1);
    let (n, unit) = match minutes {
        m if m < 60 => (m, "minute"),
        m if m < 24 * 60 => (m / 60, "hour"),
        m => (m / (24 * 60), "day"),
    };
    match n {
        1 => format!("1 {unit}"),
        n => format!("{n} {unit}s"),
    }
}
