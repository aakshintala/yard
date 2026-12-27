//! The zone the times on cards are written in (`[console] time_zone`). The
//! zone is the process's, so the test runs in a process of its own.

use crate::own_process;
use yard::store::cards::{clock_words, host_card, set_process_zone, token_cap_card};
use yard::types::Timestamp;

const HOUR: i64 = 3_600_000;

fn utc(y: i64, m: i64, d: i64, h: i64, min: i64) -> Timestamp {
    // Days since 1970-01-01 (Howard Hinnant's `days_from_civil`).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Timestamp(((days * 24 + h) * 60 + min) * 60_000)
}

#[test]
fn cards_write_their_times_in_the_configured_zone_across_a_daylight_saving_change() {
    if !own_process::is_child(
        module_path!(),
        "cards_write_their_times_in_the_configured_zone_across_a_daylight_saving_change",
        &[],
    ) {
        return;
    }
    // The system's zone database lacks this one: refused, and nothing is set.
    for bad in ["Nowhere/Land", "", "/etc/passwd", "../x", "America//Denver"] {
        let error = set_process_zone(Some(bad)).unwrap_err();
        assert!(error.contains("time_zone"), "{error}");
    }
    set_process_zone(Some("America/Los_Angeles")).unwrap();

    // 2026-03-08 is the day Los Angeles turns its clocks forward (02:00 to
    // 03:00, UTC-8 to UTC-7). 2026-03-08 02:30 UTC is still the 7th there.
    let before = utc(2026, 3, 7, 12, 0);
    let after = utc(2026, 3, 9, 12, 0);
    let now = utc(2026, 3, 9, 13, 0);
    // Winter: 12:00 UTC is 04:00, on the same day.
    assert_eq!(clock_words(before, Timestamp(before.0 + HOUR)), "04:00");
    // Summer time: 12:00 UTC is 05:00, not 04:00.
    assert_eq!(clock_words(after, now), "05:00");
    // The day differs from UTC's: 02:30 UTC on the 9th is 19:30 on the 8th.
    let late = utc(2026, 3, 9, 2, 30);
    assert_eq!(clock_words(late, now), "8 Mar 19:30");
    // And in winter, 02:30 UTC on the 8th is 18:30 on the 7th (UTC-8).
    let winter = utc(2026, 3, 8, 2, 30);
    assert_eq!(clock_words(winter, utc(2026, 3, 8, 12, 0)), "7 Mar 18:30");

    // The cards that carry a time.
    let now = utc(2026, 3, 9, 13, 0);
    let since = utc(2026, 3, 9, 2, 30);
    let host = host_card(
        "box",
        false,
        since,
        now,
        2,
        Some("flywheel"),
        &Default::default(),
    );
    assert_eq!(host.first, "Box has been unreachable since 8 Mar 19:30");
    assert!(
        host.evidence[0].starts_with("Down since 8 Mar 19:30, "),
        "{:?}",
        host.evidence
    );
    let review = host_card(
        "box",
        true,
        since,
        now,
        0,
        Some("flywheel"),
        &Default::default(),
    );
    assert_eq!(
        review.first,
        "The review worker has been unreachable since 8 Mar 19:30"
    );
    let turns = utc(2026, 3, 10, 0, 0);
    let cap = token_cap_card(
        "builder",
        12_400_000,
        12_000_000,
        turns,
        now,
        &Default::default(),
    );
    assert_eq!(cap.means, "Its work waits until 17:00.");
    assert_eq!(
        cap.evidence[1],
        "The cap is [max_tokens_per_day](#settings)"
    );
}
