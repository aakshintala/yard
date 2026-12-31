//! Daily speed figures, the app's own and the system's reports on it: typed inputs, completed-day
//! summaries and silent delivery.
//! This module has no timer; callers choose when to record, persist and attempt delivery.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::client::{Fetch, Method};

/// The only ordinary-app timings accepted by the collector.
#[derive(Clone, Copy)]
pub(crate) enum Timing {
    Start,
    Content,
    Home,
    Channel,
    Thread,
    Direct,
    System,
}

impl Timing {
    fn name(self) -> &'static str {
        match self {
            Self::Start => "start_ms",
            Self::Content => "content_ms",
            Self::Home => "home_ms",
            Self::Channel => "channel_ms",
            Self::Thread => "thread_ms",
            Self::Direct => "direct_ms",
            Self::System => "system_ms",
        }
    }
}

/// One of the system's daily reports on the app, only as far as it gives a figure exactly
/// (`platform/metrickit.rs` reads it).
#[derive(Clone, Default, Serialize)]
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", test)),
    allow(dead_code)
)]
pub(crate) struct Report {
    /// The period it covers, in milliseconds since 1970.
    pub(crate) begin: i64,
    pub(crate) end: i64,
    /// CPU time over the whole period.
    pub(crate) cpu_ms: Option<f64>,
    /// The most memory held at once in the period.
    pub(crate) peak_bytes: Option<f64>,
    /// Time hitching over time animating, in the animations the system tracks.
    pub(crate) hitch_ratio: Option<f64>,
    /// Histogram buckets: where each starts, in milliseconds, and how many fell in it.
    pub(crate) launches: Vec<(f64, u64)>,
    pub(crate) hangs: Vec<(f64, u64)>,
}

/// The bands launches and hangs are counted in, by where the system's bucket starts, in
/// milliseconds: a band runs to the next one's start, and the last has no end. The system's own
/// buckets are too many to be a fixed set of names.
const BANDS: [u32; 7] = [0, 250, 500, 1000, 2000, 5000, 9000];

/// The most reports remembered, to tell one delivered again.
const SEEN: usize = 32;

/// What the reports that arrived on one day add up to.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct System {
    cpu_ms: Reading,
    peak_bytes: Reading,
    hitch_ratio: Reading,
    /// Counts by band.
    launches: BTreeMap<u32, u64>,
    hangs: BTreeMap<u32, u64>,
}

/// One number and how many reports it comes from.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Reading {
    value: f64,
    reports: u32,
}

impl Reading {
    fn add(&mut self, new: Option<f64>, both: fn(f64, f64) -> f64) -> bool {
        let Some(new) = new.filter(|v| v.is_finite() && *v >= 0.0) else {
            return false;
        };
        self.value = both(self.value, new);
        self.reports = self.reports.saturating_add(1);
        true
    }
}

fn count(bands: &mut BTreeMap<u32, u64>, buckets: &[(f64, u64)]) -> bool {
    let mut any = false;
    for (start, n) in buckets {
        let band = BANDS.iter().rev().find(|b| f64::from(**b) <= *start);
        if let (Some(band), 1..) = (band, *n) {
            let kept = bands.entry(*band).or_default();
            *kept = kept.saturating_add(*n);
            any = true;
        }
    }
    any
}

impl System {
    /// Adds what `report` gives; false when that is nothing.
    fn add(&mut self, report: &Report) -> bool {
        // Not short-circuited: each is added.
        self.cpu_ms.add(report.cpu_ms, |a, b| a + b)
            | self.peak_bytes.add(report.peak_bytes, f64::max)
            | self.hitch_ratio.add(report.hitch_ratio, |_, b| b)
            | count(&mut self.launches, &report.launches)
            | count(&mut self.hangs, &report.hangs)
    }

    fn figures(&self, figures: &mut BTreeMap<String, Figure>) {
        let mut put = |name: String, value: f64, samples: u64| {
            if samples > 0 && value.is_finite() && value >= 0.0 {
                let samples = u32::try_from(samples).unwrap_or(u32::MAX);
                figures.insert(name, Figure { value, samples });
            }
        };
        for (name, r) in [
            ("app.cpu_ms.total", self.cpu_ms),
            ("app.memory_bytes.peak", self.peak_bytes),
        ] {
            put(name.into(), r.value, r.reports.into());
        }
        // Two ratios make no third without the time each was over.
        if self.hitch_ratio.reports == 1 {
            put(
                "app.animation_hitch.ratio".into(),
                self.hitch_ratio.value,
                1,
            );
        }
        for (name, bands) in [("launch_ms", &self.launches), ("hang_ms", &self.hangs)] {
            let of = |band: &u32| bands.get(band).copied().unwrap_or(0);
            let all = BANDS.iter().map(of).fold(0, u64::saturating_add);
            put(format!("app.{name}.count"), all as f64, all);
            for band in &BANDS {
                put(format!("app.{name}.from_{band}"), of(band) as f64, all);
            }
        }
    }
}

/// The most samples kept of one timing in one day. Past it, evenly spaced ones stay.
const SAMPLES: usize = 128;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Day {
    timings: BTreeMap<String, Vec<f64>>,
    /// What the samples alone cannot say once some are dropped.
    #[serde(default)]
    tallies: BTreeMap<String, Tally>,
    frames: u64,
    over: u64,
    /// The app and system versions the day was last measured on.
    #[serde(default)]
    versions: Option<(String, String)>,
    #[serde(default)]
    system: System,
}

/// Every reading of one timing: how many, the slowest, and one in how many is kept.
#[derive(Clone, Serialize, Deserialize)]
struct Tally {
    count: u64,
    max: f64,
    every: u64,
}

/// Persist this value after changes; keys are ISO local calendar days.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Days {
    days: BTreeMap<String, Day>,
    /// The latest day the service took. No figure for it or an earlier day is recorded again: a
    /// clock or time zone moved back would otherwise send part of a day over the whole one.
    #[serde(default)]
    sent: Option<String>,
    /// The system's latest reports, each as its own JSON, oldest first. They outlive their day.
    #[serde(default)]
    seen: Vec<String>,
}

#[derive(Serialize)]
struct Figure {
    value: f64,
    samples: u32,
}

#[derive(Serialize)]
struct Summary<'a> {
    day: &'a str,
    device: &'a str,
    app_version: &'a str,
    system_version: &'a str,
    figures: BTreeMap<String, Figure>,
}

fn valid_day(day: &str) -> bool {
    let b = day.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return false;
    }
    let year: u32 = day[..4].parse().unwrap_or(0);
    let month: u32 = day[5..7].parse().unwrap_or(0);
    let date: u32 = day[8..].parse().unwrap_or(0);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let max = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    year > 0 && date > 0 && date <= max
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 32
        && version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

impl Days {
    /// Load the unsent summaries without changing other app preferences.
    pub(crate) fn load(prefs: &rune::prefs::Prefs) -> Self {
        let mut days: Self = crate::prefs::get(prefs, "app-speed-days").unwrap_or_default();
        days.retain();
        days
    }

    /// Keep the current snapshot so a refused or interrupted send can be retried after restart.
    pub(crate) fn save(
        &self,
        prefs: &mut rune::prefs::Prefs,
    ) -> Result<(), rune::prefs::PrefsError> {
        crate::prefs::set(prefs, "app-speed-days", self)
    }

    /// The day to record in, unless `day` is not one or the service already has it.
    fn day(&mut self, day: &str) -> Option<&mut Day> {
        let taken = self.sent.as_deref().is_some_and(|sent| day <= sent);
        (valid_day(day) && !taken).then(|| self.days.entry(day.to_owned()).or_default())
    }

    /// Notes the versions `day` is measured on, so a later update does not claim its figures.
    pub(crate) fn versions(&mut self, day: &str, app: &str, system: &str) {
        if let Some(day) = self.days.get_mut(day)
            && day
                .versions
                .as_ref()
                .is_none_or(|(a, s)| a != app || s != system)
        {
            day.versions = Some((app.into(), system.into()));
        }
    }

    pub(crate) fn timing(&mut self, day: &str, kind: Timing, ms: f64) {
        if !ms.is_finite() || ms < 0.0 {
            return;
        }
        let Some(day) = self.day(day) else { return };
        let kept = day.timings.entry(kind.name().into()).or_default();
        let tally = day.tallies.entry(kind.name().into()).or_insert(Tally {
            count: 0,
            max: 0.0,
            every: 1,
        });
        if tally.count.is_multiple_of(tally.every.max(1)) {
            if kept.len() >= SAMPLES {
                let mut n = 0;
                kept.retain(|_| {
                    n += 1;
                    n % 2 == 1
                });
                tally.every = tally.every.max(1).saturating_mul(2);
            }
            kept.push(ms);
        }
        tally.count = tally.count.saturating_add(1);
        tally.max = tally.max.max(ms);
        self.retain();
    }

    pub(crate) fn scroll_frame(&mut self, day: &str, interval_ms: f64) {
        if !interval_ms.is_finite() || interval_ms < 0.0 {
            return;
        }
        let Some(day) = self.day(day) else { return };
        day.frames = day.frames.saturating_add(1);
        if interval_ms > 16.7 {
            day.over = day.over.saturating_add(1);
        }
        self.retain();
    }

    /// Counts one of the system's reports on `day`, the day it arrived. False when it changed
    /// nothing: a report counted before, an empty one, or a day the service already has.
    pub(crate) fn report(&mut self, day: &str, report: &Report) -> bool {
        let Ok(key) = serde_json::to_string(report) else {
            return false;
        };
        if self.seen.contains(&key) {
            return false;
        }
        if !System::default().add(report) {
            return false;
        }
        let Some(day) = self.day(day) else {
            return false;
        };
        day.system.add(report);
        self.seen.push(key);
        let extra = self.seen.len().saturating_sub(SEEN);
        self.seen.drain(..extra);
        self.retain();
        true
    }

    /// Whether a day before `today` waits to be sent.
    pub(crate) fn waiting(&self, today: &str) -> bool {
        self.days
            .first_key_value()
            .is_some_and(|(day, _)| day.as_str() < today)
    }

    /// Forgets the days the service took, as `send` on a copy gave them.
    pub(crate) fn accepted(&mut self, days: &[String]) {
        for day in days {
            self.days.remove(day);
            if self.sent.as_ref().is_none_or(|sent| sent < day) {
                self.sent = Some(day.clone());
            }
        }
    }

    /// Keeps the newest 14 unsent days, including the current day.
    pub(crate) fn retain(&mut self) {
        while self.days.len() > 14 {
            self.days.pop_first();
        }
    }

    /// Send only completed days. A refusal or lost reply keeps the same day for a later retry.
    /// The service replaces the entire day, so a lost successful reply is safe to resend.
    /// Gives the days taken. No answer at all ends the attempt: the rest would wait it out too.
    pub(crate) fn send(
        &mut self,
        fetch: &dyn Fetch,
        origin: &str,
        today: &str,
        device: &str,
        app_version: &str,
        system_version: &str,
    ) -> Vec<String> {
        let mut taken = Vec::new();
        self.retain();
        if !valid_day(today) || !matches!(device, "iphone" | "mac") {
            return taken;
        }
        let completed: Vec<_> = self
            .days
            .keys()
            .filter(|day| valid_day(day) && day.as_str() < today)
            .cloned()
            .collect();
        for date in completed {
            let day = &self.days[&date];
            let (app_version, system_version) = day
                .versions
                .as_ref()
                .map_or((app_version, system_version), |(a, s)| (a, s));
            if !valid_version(app_version) || !valid_version(system_version) {
                continue;
            }
            let mut figures = BTreeMap::new();
            for (name, values) in &day.timings {
                if ![
                    "start_ms",
                    "content_ms",
                    "home_ms",
                    "channel_ms",
                    "thread_ms",
                    "direct_ms",
                    "system_ms",
                ]
                .contains(&name.as_str())
                {
                    continue;
                }
                if values.is_empty() {
                    continue;
                }
                let mut sorted: Vec<_> = values
                    .iter()
                    .copied()
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .collect();
                if sorted.is_empty() {
                    continue;
                }
                sorted.sort_by(f64::total_cmp);
                let n = sorted.len();
                let (count, max) = day
                    .tallies
                    .get(name)
                    .map_or((n as u64, sorted[n - 1]), |t| (t.count, t.max));
                let samples = u32::try_from(count).unwrap_or(u32::MAX);
                let median = if n % 2 == 0 {
                    (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
                } else {
                    sorted[n / 2]
                };
                for (suffix, value) in [
                    ("count", count as f64),
                    ("median", median),
                    ("p95", sorted[(n * 95).div_ceil(100) - 1]),
                    ("max", max),
                ] {
                    figures.insert(format!("app.{name}.{suffix}"), Figure { value, samples });
                }
            }
            if day.frames > 0 {
                let samples = u32::try_from(day.frames).unwrap_or(u32::MAX);
                for (name, value) in [
                    ("app.scroll.frames", day.frames),
                    ("app.scroll.over_16_7", day.over),
                ] {
                    figures.insert(
                        name.into(),
                        Figure {
                            value: value as f64,
                            samples,
                        },
                    );
                }
            }
            day.system.figures(&mut figures);
            if figures.is_empty() {
                continue;
            }
            let summary = Summary {
                day: &date,
                device,
                app_version,
                system_version,
                figures,
            };
            let Ok(body) = serde_json::to_vec(&summary) else {
                continue;
            };
            let url = format!("{origin}/api/app-speed");
            match fetch.send(Method::Json, &url, &body) {
                Ok(answer) if (200..300).contains(&answer.status) => taken.push(date),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        self.accepted(&taken);
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{Answer, NoAnswer};
    use std::sync::Mutex;

    struct Service {
        status: u16,
        sent: Mutex<Vec<serde_json::Value>>,
    }
    impl Fetch for Service {
        fn get(&self, _: &str) -> Result<Answer, NoAnswer> {
            Err(NoAnswer)
        }
        fn send(&self, _: Method, _: &str, body: &[u8]) -> Result<Answer, NoAnswer> {
            self.sent
                .lock()
                .unwrap()
                .push(serde_json::from_slice(body).unwrap());
            Ok(Answer {
                status: self.status,
                body: String::new(),
            })
        }
    }
    fn service(status: u16) -> Service {
        Service {
            status,
            sent: Mutex::new(Vec::new()),
        }
    }

    #[test]
    fn completed_day_contains_only_named_figures_and_statistics() {
        let mut days = Days::default();
        for value in [10.0, 20.0, 30.0, 40.0] {
            days.timing("2026-12-30", Timing::Start, value);
        }
        days.scroll_frame("2026-12-30", 16.7);
        days.scroll_frame("2026-12-30", 17.0);
        days.timing("2026-12-31", Timing::Home, 7.0);
        let s = service(200);
        days.send(
            &s,
            "https://example.test",
            "2026-12-31",
            "iphone",
            "1.2",
            "18.0",
        );
        let sent = s.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0],
            serde_json::json!({"day":"2026-12-30","device":"iphone","app_version":"1.2","system_version":"18.0","figures":{
                "app.start_ms.count":{"value":4.0,"samples":4}, "app.start_ms.median":{"value":25.0,"samples":4},
                "app.start_ms.p95":{"value":40.0,"samples":4}, "app.start_ms.max":{"value":40.0,"samples":4},
                "app.scroll.frames":{"value":2.0,"samples":2}, "app.scroll.over_16_7":{"value":1.0,"samples":2}
            }})
        );
    }

    #[test]
    fn refused_days_retry_unchanged_and_success_forgets_them() {
        let mut days = Days::default();
        days.timing("2026-12-30", Timing::Home, 42.0);
        let old = service(404);
        days.send(
            &old,
            "https://example.test",
            "2026-12-31",
            "mac",
            "1.0",
            "15.0",
        );
        let future = service(400);
        days.send(
            &future,
            "https://example.test",
            "2026-12-31",
            "mac",
            "1.0",
            "15.0",
        );
        let current = service(200);
        days.send(
            &current,
            "https://example.test",
            "2027-01-01",
            "mac",
            "1.0",
            "15.0",
        );
        days.send(
            &current,
            "https://example.test",
            "2027-01-01",
            "mac",
            "1.0",
            "15.0",
        );
        assert_eq!(old.sent.lock().unwrap()[0], future.sent.lock().unwrap()[0]);
        assert_eq!(old.sent.lock().unwrap()[0], current.sent.lock().unwrap()[0]);
        assert_eq!(current.sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn invalid_metadata_and_persisted_content_are_not_sent() {
        let mut days: Days = serde_json::from_value(serde_json::json!({"days": {
            "2026-12-30": {"timings": {"private title": [1.0], "start_ms": [12.0, -1.0]}, "frames": 0, "over": 0},
            "private address": {"timings": {"start_ms": [1.0]}, "frames": 0, "over": 0}
        }})).unwrap();
        let s = service(200);
        days.send(
            &s,
            "https://example.test",
            "2026-12-31",
            "mac",
            "private name",
            "15.0",
        );
        assert!(s.sent.lock().unwrap().is_empty());
        days.send(
            &s,
            "https://example.test",
            "2026-12-31",
            "mac",
            "1.0",
            "15.0",
        );
        let sent = s.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["day"], "2026-12-30");
        assert_eq!(sent[0]["figures"]["app.start_ms.count"]["value"], 1.0);
        assert_eq!(sent[0]["figures"].as_object().unwrap().len(), 4);
    }

    #[test]
    fn lost_connection_retains_completed_day() {
        struct Offline;
        impl Fetch for Offline {
            fn get(&self, _: &str) -> Result<Answer, NoAnswer> {
                Err(NoAnswer)
            }
            fn send(&self, _: Method, _: &str, _: &[u8]) -> Result<Answer, NoAnswer> {
                Err(NoAnswer)
            }
        }
        let mut days = Days::default();
        days.timing("2026-12-30", Timing::Home, 42.0);
        days.send(
            &Offline,
            "https://example.test",
            "2026-12-31",
            "mac",
            "1.0",
            "15.0",
        );
        let online = service(200);
        days.send(
            &online,
            "https://example.test",
            "2026-12-31",
            "mac",
            "1.0",
            "15.0",
        );
        assert_eq!(online.sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn future_day_refusal_survives_restart_and_retries_whole_summary() {
        let dir = std::env::temp_dir().join(format!("yard-speed-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("prefs.json");
        let _ = std::fs::remove_file(&path);
        let mut prefs = rune::prefs::Prefs::at(&path);
        let mut days = Days::load(&prefs);
        days.timing("2026-12-31", Timing::Home, 42.0);
        days.save(&mut prefs).unwrap();

        // The device is already on January 1, but the service is still on December 30.
        let future = service(400);
        days.send(
            &future,
            "https://example.test",
            "2027-01-01",
            "mac",
            "1.0",
            "15.0",
        );
        days.save(&mut prefs).unwrap();
        drop(prefs);
        let mut prefs = rune::prefs::Prefs::at(&path);
        let mut days = Days::load(&prefs);
        let accepted = service(200);
        days.send(
            &accepted,
            "https://example.test",
            "2027-01-02",
            "mac",
            "1.0",
            "15.0",
        );
        assert_eq!(
            future.sent.lock().unwrap()[0],
            accepted.sent.lock().unwrap()[0]
        );
        days.save(&mut prefs).unwrap();
        drop(prefs);
        let prefs = rune::prefs::Prefs::at(&path);
        let mut days = Days::load(&prefs);
        days.send(
            &accepted,
            "https://example.test",
            "2027-01-02",
            "mac",
            "1.0",
            "15.0",
        );
        assert_eq!(accepted.sent.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn retention_keeps_only_latest_fourteen_days() {
        let mut days = Days::default();
        for n in 1..=16 {
            days.timing(&format!("2026-12-{n:02}"), Timing::Start, 1.0);
        }
        assert_eq!(days.days.len(), 14);
        let old = service(404);
        days.send(
            &old,
            "https://example.test",
            "2026-12-31",
            "mac",
            "1.0",
            "15.0",
        );
        let sent = old.sent.lock().unwrap();
        assert_eq!(sent.len(), 14);
        assert_eq!(sent[0]["day"], "2026-12-03");
        assert_eq!(sent[13]["day"], "2026-12-16");
    }

    /// A clock moved back over midnight must not replace a whole day with the part after it.
    #[test]
    fn a_day_the_service_has_is_never_recorded_again() {
        let mut days = Days::default();
        days.timing("2026-12-30", Timing::Home, 42.0);
        let s = service(200);
        let args = ("https://example.test", "2026-12-31", "mac", "1.0", "15.0");
        days.send(&s, args.0, args.1, args.2, args.3, args.4);
        days.timing("2026-12-30", Timing::Home, 1.0);
        days.scroll_frame("2026-12-30", 1.0);
        days.send(&s, args.0, args.1, args.2, args.3, args.4);
        assert_eq!(s.sent.lock().unwrap().len(), 1);
    }

    /// The system's reports count once each, on the day they arrive, with only figures they give.
    #[test]
    fn system_reports_count_once_on_the_day_they_arrive() {
        let first = Report {
            begin: 1,
            end: 2,
            cpu_ms: Some(1500.5),
            peak_bytes: Some(300e6),
            hitch_ratio: Some(2.5),
            launches: vec![(240.0, 2), (250.0, 1), (12_000.0, 1)],
            hangs: vec![(400.0, 3)],
        };
        // Another period, then one with nothing usable in it.
        let second = Report {
            begin: 2,
            end: 3,
            cpu_ms: Some(500.0),
            peak_bytes: Some(200e6),
            hitch_ratio: Some(1.0),
            ..Report::default()
        };
        let empty = Report {
            cpu_ms: Some(f64::NAN),
            launches: vec![(10.0, 0)],
            ..Report::default()
        };
        let s = service(200);
        let mut days = Days::default();
        assert!(days.report("2026-12-29", &first));
        assert!(!days.report("2026-12-29", &empty));
        let send = |days: &mut Days, today: &str| {
            days.send(&s, "https://example.test", today, "mac", "1.0", "26.0")
        };
        send(&mut days, "2026-12-30");

        // Saved and read back, the report is still known, though its day is gone.
        let kept = serde_json::to_string(&days).unwrap();
        let mut days: Days = serde_json::from_str(&kept).unwrap();
        assert!(!days.report("2026-12-30", &first));
        // The clock moved back to the day the service has: not counted, so not remembered.
        assert!(!days.report("2026-12-29", &second));
        assert!(days.report("2026-12-30", &second));
        let third = Report {
            begin: 3,
            ..second.clone()
        };
        assert!(days.report("2026-12-30", &third));
        send(&mut days, "2026-12-31");

        let sent = s.sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(
            sent[0]["figures"],
            serde_json::json!({
                "app.cpu_ms.total": {"value": 1500.5, "samples": 1},
                "app.memory_bytes.peak": {"value": 300e6, "samples": 1},
                "app.animation_hitch.ratio": {"value": 2.5, "samples": 1},
                "app.launch_ms.count": {"value": 4.0, "samples": 4},
                "app.launch_ms.from_0": {"value": 2.0, "samples": 4},
                "app.launch_ms.from_250": {"value": 1.0, "samples": 4},
                "app.launch_ms.from_500": {"value": 0.0, "samples": 4},
                "app.launch_ms.from_1000": {"value": 0.0, "samples": 4},
                "app.launch_ms.from_2000": {"value": 0.0, "samples": 4},
                "app.launch_ms.from_5000": {"value": 0.0, "samples": 4},
                "app.launch_ms.from_9000": {"value": 1.0, "samples": 4},
                "app.hang_ms.count": {"value": 3.0, "samples": 3},
                "app.hang_ms.from_0": {"value": 0.0, "samples": 3},
                "app.hang_ms.from_250": {"value": 3.0, "samples": 3},
                "app.hang_ms.from_500": {"value": 0.0, "samples": 3},
                "app.hang_ms.from_1000": {"value": 0.0, "samples": 3},
                "app.hang_ms.from_2000": {"value": 0.0, "samples": 3},
                "app.hang_ms.from_5000": {"value": 0.0, "samples": 3},
                "app.hang_ms.from_9000": {"value": 0.0, "samples": 3},
            })
        );
        // Two reports on one day: time adds up, the peak is the higher, and a ratio is left out.
        assert_eq!(
            (&sent[1]["day"], &sent[1]["figures"]),
            (
                &"2026-12-30".into(),
                &serde_json::json!({
                    "app.cpu_ms.total": {"value": 1000.0, "samples": 2},
                    "app.memory_bytes.peak": {"value": 200e6, "samples": 2},
                })
            )
        );
    }

    #[test]
    fn a_busy_day_keeps_few_samples_and_still_sends_the_whole_count_and_slowest() {
        let mut days = Days::default();
        for n in 0..10_000 {
            // The slowest is one that thinning drops; the rest run evenly from 0 to 99.
            let ms = if n == 9_999 {
                500.0
            } else {
                f64::from(n % 100)
            };
            days.timing("2026-12-30", Timing::Home, ms);
        }
        assert!(days.days["2026-12-30"].timings["home_ms"].len() <= 128);
        days.versions("2026-12-30", "1.0", "15.0");
        let s = service(200);
        days.send(
            &s,
            "https://example.test",
            "2026-12-31",
            "mac",
            "2.0",
            "16.0",
        );
        let sent = s.sent.lock().unwrap();
        let figure = |stat: &str| {
            sent[0]["figures"][format!("app.home_ms.{stat}")]["value"]
                .as_f64()
                .unwrap()
        };
        assert_eq!(figure("count"), 10_000.0);
        assert_eq!(figure("max"), 500.0);
        assert!((40.0..60.0).contains(&figure("median")));
        assert!((85.0..100.0).contains(&figure("p95")));
        // Measured before an update: the versions are that day's, not the sender's.
        assert_eq!(sent[0]["app_version"], "1.0");
        assert_eq!(sent[0]["system_version"], "15.0");
    }
}
