//! Times as the device's clock reads them.

use rune::LocalTime;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `at` (milliseconds since 1970 UTC) in the device's time zone: "2 Dec 12:10".
pub fn stamp(at: i64) -> String {
    format_local(LocalTime::at(at))
}

/// One reading of a clock: "2 Dec 12:10".
pub fn format_local(t: LocalTime) -> String {
    format!(
        "{} {} {:02}:{:02}",
        t.day,
        MONTHS[(t.month - 1) as usize],
        t.hour,
        t.minute
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-12-02 12:10:00 UTC.
    const AT: i64 = 1_796_213_400_000;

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
