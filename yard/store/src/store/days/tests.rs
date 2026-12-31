use std::sync::Arc;

use super::*;
use crate::store::commitments::parse_at;
use crate::values::clock::SystemClock;
use crate::values::clock::fake::FakeClock;

/// Set in the child process that
/// [`the_system_clock_gives_the_same_days_in_los_angeles`] starts.
const CHILD: &str = "YARD_TEST_DAYS_CHILD";

fn at(text: &str) -> Timestamp {
    parse_at(text).unwrap()
}

fn los_angeles() -> FakeClock {
    let clock = FakeClock::new(at("2026-12-24T12:00Z"));
    clock.set_los_angeles();
    clock
}

/// Every day from 2026-10-30 to 2027-03-16, across the 25 hour day and the
/// 23 hour one.
fn across_both_changes<C: Clock + ?Sized>(clock: &C) {
    let first = Day::named(clock, "2026-10-30").unwrap();
    let last = Day::named(clock, "2027-03-16").unwrap();
    let days: Vec<Day> = (first.number..=last.number)
        .map(|number| Day::numbered(clock, number))
        .collect();
    for pair in days.windows(2) {
        assert_eq!(pair[0].next, pair[1].start);
        assert!(pair[0].date() < pair[1].date());
    }
    for day in &days {
        // Its first and last instants are in it, and in no other.
        assert_eq!(Day::of(clock, day.start), *day);
        assert_eq!(Day::of(clock, Timestamp(day.next.0 - 1)), *day);
        let hours = match day.date().as_str() {
            "2026-11-01" => 25,
            "2027-03-14" => 23,
            _ => 24,
        };
        assert_eq!(
            day.next.0 - day.start.0,
            hours * 3_600_000,
            "{}",
            day.date()
        );
    }
    for (date, start, next) in [
        ("2026-11-01", "2026-11-01T07:00Z", "2026-11-02T08:00Z"),
        ("2027-03-14", "2027-03-14T08:00Z", "2027-03-15T07:00Z"),
    ] {
        let day = Day::named(clock, date).unwrap();
        assert_eq!((day.start, day.next), (at(start), at(next)), "{date}");
        assert_eq!(day.date(), date);
    }
}

#[test]
fn a_range_over_both_changes_gives_each_day_once_with_its_start() {
    across_both_changes(&los_angeles());
}

/// Run only by the test below, in its own process: `TZ` is never changed in
/// this one.
#[test]
fn child_with_the_system_clock() {
    // hermetic: the test below sets it for this child.
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let clock = SystemClock;
    across_both_changes(&clock);
    assert_eq!(
        hold_end(&clock, at("2026-12-26T00:00Z")),
        "2026-12-25 4:00 pm PST"
    );
}

#[test]
fn the_system_clock_gives_the_same_days_in_los_angeles() {
    let out = crate::store::testing::command(std::env::current_exe().unwrap())
        .args(["--exact", "store::days::tests::child_with_the_system_clock"])
        .env("TZ", "America/Los_Angeles")
        .env(CHILD, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_day_starts_at_midnight_by_the_offset_in_force() {
    let clock = FakeClock::new(Timestamp(0));
    let now = Timestamp(2 * DAY_MS + 3 * 3_600_000);
    // UTC, as before.
    assert_eq!(Day::of(&clock, now).start, Timestamp(2 * DAY_MS));
    assert_eq!(Day::of(&clock, now).date(), "1970-01-03");
    // Five hours west it is still the day before.
    clock.set_utc_offset(-5 * 3_600_000);
    let day = Day::of(&clock, now);
    assert_eq!(day.start, Timestamp(DAY_MS + 5 * 3_600_000));
    assert_eq!(day.date(), "1970-01-02");
    clock.set_utc_offset(5 * 3_600_000 + 30 * 60_000);
    let late = Timestamp(2 * DAY_MS + 23 * 3_600_000);
    assert_eq!(
        Day::of(&clock, late).start,
        Timestamp(2 * DAY_MS + 18 * 3_600_000 + 30 * 60_000)
    );
}

#[test]
fn a_hold_ending_at_midnight_is_its_date_and_any_other_has_its_time() {
    let clock = los_angeles();
    let day = Day::named(&clock, "2026-12-26").unwrap();
    assert_eq!(day.start, at("2026-12-26T08:00Z"));
    assert_eq!(hold_end(&clock, day.start), "2026-12-26");
    assert_eq!(
        hold_end(&clock, at("2026-12-26T00:00Z")),
        "2026-12-25 4:00 pm PST"
    );
    assert_eq!(
        hold_end(&clock, at("2027-06-01T19:05Z")),
        "2027-06-01 12:05 pm PDT"
    );
    // Its seconds and milliseconds too, when it has them.
    assert_eq!(
        hold_end(&clock, Timestamp(at("2026-12-26T00:00Z").0 + 59_000)),
        "2026-12-25 4:00:59 pm PST"
    );
    assert_eq!(
        hold_end(&clock, Timestamp(day.start.0 + 5)),
        "2026-12-26 12:00:00.005 am PST"
    );
    let utc = FakeClock::new(Timestamp(0));
    assert_eq!(hold_end(&utc, at("2026-12-26T00:00Z")), "2026-12-26");
}

#[test]
fn a_date_that_is_not_real_names_no_day() {
    let clock = los_angeles();
    assert_eq!(Day::named(&clock, "2027-02-29"), None);
    assert_eq!(Day::named(&clock, "tomorrow"), None);
}

#[test]
fn sql_names_a_day_in_the_zone() {
    let clock = Arc::new(los_angeles());
    let conn = Connection::open_in_memory().unwrap();
    add_zone_date(&conn, clock).unwrap();
    let date = |ms: Option<i64>| -> Option<String> {
        conn.query_row("SELECT zone_date(?1)", [ms], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(
        date(Some(at("2026-12-25T07:59Z").0)).as_deref(),
        Some("2026-12-24")
    );
    assert_eq!(
        date(Some(at("2026-12-25T08:00Z").0)).as_deref(),
        Some("2026-12-25")
    );
    assert_eq!(date(None), None);
}
