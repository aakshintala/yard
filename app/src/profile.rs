//! The development profile the app was installed with, read from its own bundle at run time:
//! the day it ends, for the About sheet and Home's warning (yard/docs/design/app.md, Install).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rune::LocalTime;

/// Home warns from this many days before the profile ends.
pub const WARN_DAYS: i64 = 14;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// No profile in the bundle: the simulator, `run-mac.sh`, a test.
    None,
    /// A profile that could not be read; no warning is shown for it.
    Unreadable,
    /// The profile ends at this instant, in milliseconds since 1970 UTC.
    Ends(i64),
}

/// Where the profile sits in this app's bundle; `None` on a platform that has none.
fn embedded_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "ios") {
        // Yard.app/yard-app
        Some(exe.parent()?.join("embedded.mobileprovision"))
    } else if cfg!(target_os = "macos") {
        // Yard.app/Contents/MacOS/yard-app
        Some(exe.parent()?.parent()?.join("embedded.provisionprofile"))
    } else {
        None
    }
}

/// The profile in this app's bundle.
pub fn embedded() -> Profile {
    let Some(path) = embedded_path() else {
        return Profile::None;
    };
    match std::fs::read(&path) {
        Ok(bytes) => read(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Profile::None,
        Err(e) => {
            eprintln!("yard: {}: {e}", path.display());
            Profile::Unreadable
        }
    }
}

/// A profile's end. The profile is a signed message whose content, a property list, is stored
/// in it as plain XML; its `ExpirationDate` is a `<date>` in UTC.
pub fn read(bytes: &[u8]) -> Profile {
    let text = String::from_utf8_lossy(bytes);
    let date = text
        .split_once("<key>ExpirationDate</key>")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix("<date>"))
        .and_then(|rest| rest.split_once("</date>"))
        .and_then(|(date, _)| parse_date(date.trim()));
    date.map_or(Profile::Unreadable, Profile::Ends)
}

/// `2027-12-06T10:00:00Z` as milliseconds since 1970 UTC.
fn parse_date(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.splitn(3, '-').map(str::parse::<i64>);
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.splitn(3, ':').map(str::parse::<i64>);
    let (hh, mm, ss) = (t.next()?.ok()?, t.next()?.ok()?, t.next()?.ok()?);
    if !(1..=12).contains(&m)
        || !(1..=days_in_month(y, m)).contains(&day)
        || hh > 23
        || mm > 59
        || ss > 59
    {
        return None;
    }
    Some(((days_from_civil(y, m, day) * 24 + hh) * 60 + mm) * 60_000 + ss * 1000)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date, from Howard Hinnant's
/// `days_from_civil`.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// An instant as a clock reads it: the device's time zone, or a fixed one in a test.
pub type Zone = fn(i64) -> LocalTime;

/// The device's own time zone.
pub fn local(ms: i64) -> LocalTime {
    LocalTime::at(ms)
}

/// The local day of a clock reading, as days since 1970-01-01.
fn day(t: LocalTime) -> i64 {
    days_from_civil(i64::from(t.year), i64::from(t.month), i64::from(t.day))
}

/// A day as the device's clock reads it: "6 Dec 2027".
fn format_day(t: LocalTime) -> String {
    format!("{} {} {}", t.day, MONTHS[(t.month - 1) as usize], t.year)
}

/// Now, in milliseconds since 1970 UTC.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The About sheet's line for the profile; `None` when there is none.
pub fn about_line(profile: Profile, now: i64, zone: Zone) -> Option<String> {
    match profile {
        Profile::None => None,
        Profile::Unreadable => Some("Profile: could not be read".into()),
        Profile::Ends(end) if end <= now => {
            Some(format!("Profile ended on {}", format_day(zone(end))))
        }
        Profile::Ends(end) => Some(format!("Profile ends on {}", format_day(zone(end)))),
    }
}

/// Home's warning, from `WARN_DAYS` days before the profile ends; `None` before that and when
/// there is no profile that could be read.
pub fn warning(profile: Profile, now: i64, zone: Zone) -> Option<String> {
    let Profile::Ends(end) = profile else {
        return None;
    };
    let end_local = zone(end);
    if end <= now {
        return Some(format!("Profile ended on {}", format_day(end_local)));
    }
    match day(end_local) - day(zone(now)) {
        0 => Some("Profile ends today".into()),
        1 => Some("Profile ends tomorrow".into()),
        n if n <= WARN_DAYS => Some(format!("Profile ends in {n} days")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    // 2026-12-02 12:00:00 UTC, read on a UTC clock whatever the host's time zone is.
    const NOW: i64 = 1_796_212_800_000;

    fn utc(ms: i64) -> LocalTime {
        LocalTime::at_offset(ms, 0)
    }

    fn wrapped(plist: &str) -> Vec<u8> {
        let mut bytes = vec![0x30, 0x82, 0x2a, 0x1b, 0xff, 0xfe];
        bytes.extend_from_slice(plist.as_bytes());
        bytes.extend_from_slice(&[0xa0, 0x82, 0x0f, 0x00]);
        bytes
    }

    #[test]
    fn reads_the_end_from_a_signed_profile() {
        let bytes = wrapped(
            "<plist><dict><key>Name</key><string>Yard</string>\
             <key>ExpirationDate</key>\n\t<date>2026-12-02T12:00:00Z</date></dict></plist>",
        );
        assert_eq!(read(&bytes), Profile::Ends(NOW));
    }

    #[test]
    fn a_profile_with_no_end_or_a_bad_one_cannot_be_read() {
        assert_eq!(read(b"not a profile"), Profile::Unreadable);
        assert_eq!(
            read(&wrapped(
                "<key>ExpirationDate</key><date>2026-13-02T12:00:00Z</date>"
            )),
            Profile::Unreadable
        );
        assert_eq!(
            read(&wrapped(
                "<key>ExpirationDate</key><date>2026-02-31T12:00:00Z</date>"
            )),
            Profile::Unreadable
        );
        assert_eq!(
            read(&wrapped("<key>ExpirationDate</key><string>soon</string>")),
            Profile::Unreadable
        );
    }

    #[test]
    fn dates_match_the_clock() {
        assert_eq!(parse_date("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_date("2026-12-02T12:00:00Z"), Some(NOW));
        assert_eq!(parse_date("2000-02-29T00:00:01Z"), Some(951_782_401_000));
    }

    #[test]
    fn a_date_that_does_not_exist_is_not_read() {
        for d in [
            "2026-02-31T12:00:00Z",
            "2026-02-29T12:00:00Z",
            "1900-02-29T12:00:00Z",
            "2026-04-31T12:00:00Z",
            "2026-12-02T12:00:60Z",
        ] {
            assert_eq!(parse_date(d), None, "{d}");
        }
        assert!(parse_date("2024-02-29T12:00:00Z").is_some());
    }

    #[test]
    fn no_warning_before_fourteen_days() {
        assert_eq!(warning(Profile::Ends(NOW + 15 * DAY), NOW, utc), None);
        assert_eq!(warning(Profile::Ends(NOW + 300 * DAY), NOW, utc), None);
        assert_eq!(warning(Profile::None, NOW, utc), None);
        assert_eq!(warning(Profile::Unreadable, NOW, utc), None);
    }

    #[test]
    fn the_warning_counts_down_by_the_day() {
        let w = |days: i64| warning(Profile::Ends(NOW + days * DAY), NOW, utc);
        assert_eq!(w(14).as_deref(), Some("Profile ends in 14 days"));
        assert_eq!(w(2).as_deref(), Some("Profile ends in 2 days"));
        assert_eq!(w(1).as_deref(), Some("Profile ends tomorrow"));
        assert_eq!(
            warning(Profile::Ends(NOW + 1000), NOW, utc).as_deref(),
            Some("Profile ends today")
        );
        assert_eq!(w(-3).as_deref(), Some("Profile ended on 29 Nov 2026"));
    }

    #[test]
    fn about_names_the_day_or_says_it_could_not_be_read() {
        assert_eq!(about_line(Profile::None, NOW, utc), None);
        assert_eq!(
            about_line(Profile::Unreadable, NOW, utc).as_deref(),
            Some("Profile: could not be read")
        );
        assert_eq!(
            about_line(Profile::Ends(NOW + 365 * DAY), NOW, utc).as_deref(),
            Some("Profile ends on 2 Dec 2027")
        );
        assert_eq!(
            about_line(Profile::Ends(NOW - DAY), NOW, utc).as_deref(),
            Some("Profile ended on 1 Dec 2026")
        );
    }
}
