//! Calendar days in the owner's time zone, which is the clock's: the process
//! zone `[console] time_zone` sets (`set_process_zone`, `cards.rs`).
//!
//! Holds: The one rule for where a day starts and ends and what it is called,
//! and the words for the end of a date hold.
//!
//! Edit it for: Anything yard counts or names by the day.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use super::{Store, format_at, parse_day};
use crate::values::clock::Clock;
use crate::values::ids::Timestamp;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// One calendar day: from `start` to just before `next`, which is 23 or 25
/// hours later on a day the zone changes its offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Day {
    /// The date, as days since 1970-01-01.
    pub number: i64,
    pub start: Timestamp,
    /// The next day's start.
    pub next: Timestamp,
}

impl Day {
    /// The day `at` is in.
    pub fn of<C: Clock + ?Sized>(clock: &C, at: Timestamp) -> Day {
        Day::numbered(clock, (at.0 + clock.utc_offset_ms(at)).div_euclid(DAY_MS))
    }

    /// The day `number` days after 1970-01-01.
    pub fn numbered<C: Clock + ?Sized>(clock: &C, number: i64) -> Day {
        Day {
            number,
            start: midnight(clock, number),
            next: midnight(clock, number + 1),
        }
    }

    /// The day `YYYY-MM-DD` names; `None` when that is not a real date.
    pub fn named<C: Clock + ?Sized>(clock: &C, date: &str) -> Option<Day> {
        parse_day(date).map(|utc| Day::numbered(clock, utc.0.div_euclid(DAY_MS)))
    }

    /// The day as `YYYY-MM-DD`.
    pub fn date(&self) -> String {
        date_of_number(self.number)
    }
}

fn date_of_number(number: i64) -> String {
    format_at(Timestamp(number * DAY_MS))[..10].to_string()
}

/// The first instant of day `number`, by the offset in force then: 00:00 on
/// the wall clock, the earlier one where it comes twice, and the instant the
/// clock jumps where it is skipped.
fn midnight<C: Clock + ?Sized>(clock: &C, number: i64) -> Timestamp {
    let utc = number * DAY_MS;
    let under = |near: i64| utc - clock.utc_offset_ms(Timestamp(near));
    [under(utc - DAY_MS), under(utc + DAY_MS)]
        .into_iter()
        .filter(|at| (at + clock.utc_offset_ms(Timestamp(*at))).div_euclid(DAY_MS) == number)
        .min()
        .map_or_else(|| Timestamp(under(utc)), Timestamp)
}

/// When a date hold ends, as printed after "until": the date, `2026-12-26`,
/// for an end at midnight in the zone; otherwise the date and time there,
/// `2026-12-25 4:00 pm PST`. Seconds and milliseconds are written when the
/// end has them, `4:00:59 pm`, so the time shown is never before the end.
pub fn hold_end<C: Clock + ?Sized>(clock: &C, until: Timestamp) -> String {
    let day = Day::of(clock, until);
    if day.start == until {
        return day.date();
    }
    full_end(clock, until)
}

/// [`hold_end`] with the time written even at midnight: `2027-01-07 12:00 am
/// PST`, the full time a date hold ends at, as the reply to setting one prints.
pub fn full_end<C: Clock + ?Sized>(clock: &C, until: Timestamp) -> String {
    let local = until.0 + clock.utc_offset_ms(until);
    let of_day = local.rem_euclid(DAY_MS);
    let minutes = of_day / 60_000;
    let seconds = match (of_day / 1000 % 60, of_day % 1000) {
        (0, 0) => String::new(),
        (second, 0) => format!(":{second:02}"),
        (second, ms) => format!(":{second:02}.{ms:03}"),
    };
    let (hour, half) = (minutes / 60, if minutes < 720 { "am" } else { "pm" });
    format!(
        "{} {}:{:02}{seconds} {half} {}",
        date_of_number(local.div_euclid(DAY_MS)),
        (hour + 11) % 12 + 1,
        minutes % 60,
        clock.zone_abbreviation(until)
    )
}

/// Add the SQL function `zone_date(ms)` to `conn`: the date of an instant in
/// the clock's zone, `YYYY-MM-DD`, and null for null. SQL names a day with it,
/// never with `date(.., 'unixepoch')`.
pub(super) fn add_zone_date(conn: &Connection, clock: Arc<dyn Clock>) -> rusqlite::Result<()> {
    let clock = AssertUnwindSafe(clock);
    conn.create_scalar_function("zone_date", 1, FunctionFlags::SQLITE_UTF8, move |context| {
        let clock = &clock;
        let at: Option<i64> = context.get(0)?;
        Ok(at.map(|at| Day::of(&*clock.0, Timestamp(at)).date()))
    })
}

impl Store {
    /// The day `at` is in, in the owner's time zone.
    pub fn day_of(&self, at: Timestamp) -> Day {
        Day::of(&*self.clock, at)
    }

    /// The day it is now.
    pub fn today(&self) -> Day {
        self.day_of(self.now())
    }

    /// The day `number` days after 1970-01-01.
    pub fn day_numbered(&self, number: i64) -> Day {
        Day::numbered(&*self.clock, number)
    }

    /// The day `YYYY-MM-DD` names; `None` when that is not a real date.
    pub fn day_named(&self, date: &str) -> Option<Day> {
        Day::named(&*self.clock, date)
    }

    /// The date of `at` in the owner's time zone, `YYYY-MM-DD`.
    pub fn date_of(&self, at: Timestamp) -> String {
        self.day_of(at).date()
    }

    /// [`hold_end`] on the store's clock.
    pub fn hold_end(&self, until: Timestamp) -> String {
        hold_end(&*self.clock, until)
    }

    /// [`full_end`] on the store's clock.
    pub fn full_end(&self, until: Timestamp) -> String {
        full_end(&*self.clock, until)
    }
}

#[cfg(test)]
#[path = "days/tests.rs"]
mod tests;
