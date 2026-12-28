//! Times as the device's clock reads them.

use rune::LocalTime;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `at` (milliseconds since 1970 UTC) in the device's time zone: "2 Dec 12:10".
#[cfg(test)]
pub(crate) fn stamp(at: i64) -> String {
    format_local(LocalTime::at(at))
}

/// How long before `now` (both milliseconds since 1970 UTC) `at` was: "just now" under a
/// minute or when `at` is ahead of `now`, then whole minutes, hours and days: "2 hours ago".
pub(crate) fn ago(at: i64, now: i64) -> String {
    let minutes = (now - at).max(0) / 60_000;
    let (n, unit) = match minutes {
        0 => return "just now".to_owned(),
        1..=59 => (minutes, "minute"),
        60..=1439 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// How long from `at` to `now`, rounded down, in one unit, as ("4 min", "4 minutes"): the
/// words shown and the words read aloud (D-1425-1).
pub(crate) fn span(at: i64, now: i64) -> (String, String) {
    let minutes = (now - at).max(0) / 60_000;
    let (n, short, unit) = match minutes {
        0 => return ("under a minute".to_owned(), "under a minute".to_owned()),
        1..=59 => (minutes, "min", "minute"),
        60..=1439 => (minutes / 60, "h", "hour"),
        _ => (minutes / 1440, "d", "day"),
    };
    let s = if n == 1 { "" } else { "s" };
    (format!("{n} {short}"), format!("{n} {unit}{s}"))
}

/// One reading of a clock: "2 Dec 12:10".
pub(crate) fn format_local(t: LocalTime) -> String {
    format!(
        "{} {} {:02}:{:02}",
        t.day,
        MONTHS[(t.month - 1) as usize],
        t.hour,
        t.minute
    )
}

/// The day of a clock reading: "2 Dec".
pub(crate) fn date(t: LocalTime) -> String {
    format!("{} {}", t.day, MONTHS[(t.month - 1) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-02 12:10:00 UTC.
    const AT: i64 = 1_796_213_400_000;

    #[test]
    fn ago_counts_whole_minutes_hours_and_days() {
        let min = 60_000;
        let at = |ms: i64| ago(AT, AT + ms);
        assert_eq!(at(-5 * min), "just now");
        assert_eq!(at(59_999), "just now");
        assert_eq!(at(min), "1 minute ago");
        assert_eq!(at(59 * min), "59 minutes ago");
        assert_eq!(at(60 * min), "1 hour ago");
        assert_eq!(at(120 * min + 59_999), "2 hours ago");
        assert_eq!(at(1439 * min), "23 hours ago");
        assert_eq!(at(1440 * min), "1 day ago");
        assert_eq!(at(3 * 1440 * min), "3 days ago");
    }

    #[test]
    fn span_rounds_down_to_one_unit_and_reads_it_in_full() {
        let min = 60_000;
        let at = |ms: i64| span(AT, AT + ms);
        let is = |short: &str, full: &str| (short.to_owned(), full.to_owned());
        assert_eq!(at(59_999), is("under a minute", "under a minute"));
        assert_eq!(at(min), is("1 min", "1 minute"));
        assert_eq!(at(59 * min), is("59 min", "59 minutes"));
        assert_eq!(at(119 * min), is("1 h", "1 hour"));
        assert_eq!(at(1439 * min), is("23 h", "23 hours"));
        assert_eq!(at(3 * 1440 * min + min), is("3 d", "3 days"));
    }

    #[test]
    fn utc() {
        assert_eq!(format_local(LocalTime::at_offset(AT, 0)), "2 Dec 12:10");
    }

    #[test]
    fn a_zone_east_moves_the_clock_and_the_day() {
        // Sydney in summer, UTC+11.
        assert_eq!(
            format_local(LocalTime::at_offset(AT, 11 * 3600)),
            "2 Dec 23:10"
        );
        assert_eq!(
            format_local(LocalTime::at_offset(AT, 12 * 3600)),
            "3 Dec 00:10"
        );
    }

    #[test]
    fn a_zone_west_with_half_hours() {
        // Newfoundland, UTC-3:30.
        assert_eq!(
            format_local(LocalTime::at_offset(AT, -(3 * 3600 + 1800))),
            "2 Dec 08:40"
        );
    }

    #[test]
    fn stamp_reads_the_device_zone() {
        assert_eq!(stamp(AT), format_local(LocalTime::at(AT)));
    }
}
