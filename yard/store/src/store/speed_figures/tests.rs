//! The daily speed figures and the slowdown post (contracts.md, Service).

use std::sync::Arc;

use super::*;
use crate::store::testing::TempDir;
use crate::store::{Post, YarddSample};
use crate::values::authority::RoleList;
use crate::values::clock::fake::FakeClock;
use crate::values::ids::Timestamp;

const DAY_MS: i64 = 86_400_000;
/// The first instant of the day the tests start on.
const START: i64 = 20_000 * DAY_MS;

struct Rig {
    path: std::path::PathBuf,
    clock: Arc<FakeClock>,
    store: Store,
    _dir: TempDir,
}

impl Rig {
    fn new() -> Rig {
        let dir = TempDir::new("speed-figures", "store");
        let path = dir.path().join("yard.db");
        let clock = Arc::new(FakeClock::new(Timestamp(START)));
        let store = Self::open(&path, clock.clone());
        Rig {
            path,
            clock,
            store,
            _dir: dir,
        }
    }

    fn open(path: &std::path::Path, clock: Arc<FakeClock>) -> Store {
        let mut routing = crate::store::testing::routing();
        routing.alerts.yardd = Some(RoleList::of(&["flywheel"]));
        Store::open_shared(path, clock, path.parent().unwrap(), routing.roles.clone())
            .unwrap()
            .with_routing(routing)
    }

    fn restart(&mut self) {
        self.store = Self::open(&self.path, self.clock.clone());
    }

    fn pass(&self, ms: i64) {
        self.clock.advance(Duration::from_millis(ms as u64));
    }

    fn requests(&self, kind: &str, n: u64, ms: u64, cpu_ms: u64) {
        self.requests_done(self.store.now().0, kind, n, ms, cpu_ms);
    }

    /// Requests that completed at `at`, written now.
    fn requests_done(&self, at: i64, kind: &str, n: u64, ms: u64, cpu_ms: u64) {
        let mut tally = RequestTally::default();
        for _ in 0..n {
            tally.add(
                Duration::from_millis(ms),
                Some(Duration::from_millis(cpu_ms)),
            );
        }
        self.store
            .add_request_tallies(&BTreeMap::from([((at, kind.to_string()), tally)]))
            .unwrap();
    }

    /// `n` samples of `cpu` percent, one a minute from now.
    fn samples(&self, n: i64, cpu: f64) {
        for i in 0..n {
            self.store
                .note_yardd_sample(&YarddSample {
                    at: Timestamp(self.store.now().0 + i * 60_000),
                    run_started: Timestamp(START),
                    now_bytes: None,
                    peak_bytes: None,
                    cpu_percent: Some(cpu),
                    allocator: None,
                })
                .unwrap();
        }
    }

    /// The latest day's figure `name`: value, readings and whether too few.
    fn figure(&self, name: &str) -> Option<(Option<f64>, u64, bool)> {
        let trends = self.store.speed_trends().unwrap();
        let trend = trends.into_iter().find(|t| t.name == name)?;
        let day = trend.days.last()?;
        Some((day.value, day.samples, day.few))
    }

    fn posts(&self) -> Vec<Post> {
        let posts = self.store.posts_since(Timestamp(0)).unwrap();
        posts
            .into_iter()
            .filter(|p| p.body.contains("Yard is slower"))
            .collect()
    }

    /// A night's reading of `name`, `days_ago` days before today.
    fn night(&self, days_ago: i64, name: &str, value: f64, samples: i64) {
        let day = self
            .store
            .day_numbered(self.store.today().number - days_ago);
        self.store
            .conn
            .execute(
                "INSERT INTO speed_figures (day, source, name, value, samples, few)
                 VALUES (?1, 'service', ?2, ?3, ?4, 0)",
                params![day.date(), name, value, samples],
            )
            .unwrap();
    }
}

#[test]
fn a_days_requests_survive_a_restart() {
    let mut rig = Rig::new();
    rig.requests("command status", 18, 10, 2);
    rig.restart();
    // Completed before midnight, written after it: still that day's.
    rig.pass(DAY_MS);
    rig.requests_done(START + DAY_MS - 1, "command status", 2, 1000, 2);
    rig.store.save_speed_figures().unwrap();

    let value = |name: &str| rig.figure(name).unwrap().0.unwrap();
    assert_eq!(value("request.command status.count"), 20.0);
    assert_eq!(value("request.command status.cpu_ms"), 40.0);
    assert_eq!(value("request.command status.ms_max"), 1000.0);
    let median = value("request.command status.ms_median");
    assert!((10.0..=10.5).contains(&median), "{median}");
    // The 18th of 20 is the last quick one.
    let p90 = value("request.command status.ms_p90");
    assert!((10.0..=10.5).contains(&p90), "{p90}");
}

#[test]
fn a_missed_night_is_taken_once_at_the_next_start() {
    let mut rig = Rig::new();
    rig.samples(3, 7.0);
    // Down over midnight, started the next afternoon.
    rig.pass(DAY_MS + DAY_MS / 2);
    rig.restart();
    rig.store.save_speed_figures().unwrap();
    rig.store.save_speed_figures().unwrap();
    assert_eq!(rig.store.speed_days().unwrap().len(), 1);
    assert_eq!(
        rig.figure("service.cpu_percent.median"),
        Some((Some(7.0), 3, true))
    );
    // Unread all day: null, and marked.
    assert_eq!(
        rig.figure("service.memory_bytes.median"),
        Some((None, 0, true))
    );
}

#[test]
fn every_day_missed_while_down_is_taken() {
    let mut rig = Rig::new();
    rig.samples(3, 7.0);
    rig.pass(DAY_MS);
    rig.samples(3, 9.0);
    rig.requests("command status", 20, 10, 2);
    // The first day is saved; then down across two midnights.
    rig.store.save_speed_figures().unwrap();
    rig.pass(2 * DAY_MS);
    rig.restart();
    rig.store.save_speed_figures().unwrap();

    let trends = rig.store.speed_trends().unwrap();
    let days = |name: &str| -> Vec<Option<f64>> {
        let trend = trends.iter().find(|t| t.name == name).unwrap();
        trend.days.iter().map(|d| d.value).collect()
    };
    assert_eq!(
        days("service.cpu_percent.median"),
        [Some(7.0), Some(9.0), None]
    );
    assert_eq!(days("request.command status.count"), [Some(20.0)]);
}

#[test]
fn the_first_save_reaches_back_to_the_oldest_sample_or_job() {
    let rig = Rig::new();
    rig.store
        .conn
        .execute(
            "INSERT INTO jobs (kind, key, started_at, ended_at, caller)
             VALUES ('build', 'b', ?1, ?2, 'flywheel')",
            params![START, START + 60_000],
        )
        .unwrap();
    rig.pass(DAY_MS);
    rig.samples(3, 7.0);
    // Never saved and no requests; down across two midnights.
    rig.pass(2 * DAY_MS);
    rig.store.save_speed_figures().unwrap();

    let trends = rig.store.speed_trends().unwrap();
    let days = |name: &str| -> Vec<Option<f64>> {
        let trend = trends.iter().find(|t| t.name == name).unwrap();
        trend.days.iter().map(|d| d.value).collect()
    };
    assert_eq!(days("service.cpu_percent.median"), [None, Some(7.0), None]);
    assert_eq!(days("job.build.count"), [Some(1.0)]);
}

#[test]
fn jobs_are_counted_and_timed_by_kind_on_the_day_they_ended() {
    let rig = Rig::new();
    let job = |key: &str, kind: &str, ended: i64, secs: i64| {
        rig.store
            .conn
            .execute(
                "INSERT INTO jobs (kind, key, started_at, ended_at, caller)
                 VALUES (?1, ?2, ?3, ?4, 'flywheel')",
                params![kind, key, ended - secs * 1000, ended],
            )
            .unwrap();
    };
    for (i, secs) in [10, 20, 30, 40, 500].into_iter().enumerate() {
        job(&format!("c{i}"), "check", START + 3_600_000, secs);
    }
    job("b", "build", START + 3_600_000, 60);
    // Started the day before, ended this one; the next ends the day after.
    job("over", "build", START + 1000, 120);
    job("later", "build", START + DAY_MS, 9000);
    rig.pass(DAY_MS);
    rig.store.save_speed_figures().unwrap();

    let figure = |name: &str| rig.figure(name).unwrap();
    assert_eq!(figure("job.check.count"), (Some(5.0), 5, false));
    assert_eq!(figure("job.check.secs_median"), (Some(30.0), 5, false));
    assert_eq!(figure("job.check.secs_p90"), (Some(500.0), 5, false));
    assert_eq!(figure("job.build.count"), (Some(2.0), 2, true));
    assert_eq!(figure("job.build.secs_median"), (Some(90.0), 2, true));
}

#[test]
fn a_day_with_too_few_readings_is_marked() {
    let rig = Rig::new();
    rig.samples(143, 7.0);
    rig.requests("command status", 19, 10, 2);
    rig.pass(DAY_MS);
    rig.samples(144, 7.0);
    rig.requests("command status", 20, 10, 2);
    rig.store.save_speed_figures().unwrap();
    assert!(rig.figure("service.cpu_percent.p90").unwrap().2);
    assert!(rig.figure("request.command status.ms_p90").unwrap().2);
    rig.pass(DAY_MS);
    rig.store.save_speed_figures().unwrap();
    assert!(!rig.figure("service.cpu_percent.p90").unwrap().2);
    assert!(!rig.figure("request.command status.ms_p90").unwrap().2);
}

/// The posts after tonight's save, with 16 nights kept before today,
/// the last 2 of them worse; `read` gives today a reading, the 17th night.
fn posts_after(read: bool) -> Vec<Post> {
    let rig = Rig::new();
    for ago in 1..=16 {
        let pick = |before: f64, after: f64| if ago <= 2 { after } else { before };
        rig.night(ago, "job.build.secs_median", pick(100.0, 126.0), 9);
        // Exactly 25% worse is not over it.
        rig.night(ago, "job.check.secs_median", pick(100.0, 125.0), 9);
        // Tripled, under the floor of 50 ms.
        rig.night(ago, "request.command status.ms_p90", pick(10.0, 30.0), 40);
        // A command that waits is compared like any other; counts are not.
        rig.night(ago, "request.command wait.ms_p90", pick(100.0, 900.0), 40);
        rig.night(ago, "job.build.count", pick(10.0, 90.0), 9);
        // Twice the requests at twice the CPU is the same CPU per request.
        let n = pick(40.0, 80.0);
        rig.night(ago, "request.GET board.cpu_ms", n * 20.0, n as i64);
    }
    if read {
        rig.samples(1, 1.0);
    }
    rig.pass(DAY_MS);
    rig.store.save_speed_figures().unwrap();
    rig.store.save_speed_figures().unwrap();
    rig.posts()
}

#[test]
fn app_slowdowns_are_compared_per_device() {
    let rig = Rig::new();
    for ago in 0..17 {
        let day = rig
            .store
            .day_numbered(rig.store.today().number - ago)
            .date();
        for (device, recent) in [("iphone", 126.0), ("mac", 150.0)] {
            let value = if ago < 3 { recent } else { 100.0 };
            rig.store
                .conn
                .execute(
                    "INSERT INTO speed_figures (day, source, device, name, value, samples, few)
                 VALUES (?1, 'app', ?2, 'app.start_ms.median', ?3, 10, 0)",
                    params![day, device, value],
                )
                .unwrap();
            // Even a large increase at the 50 ms floor, and counts, are not slowdowns.
            for (name, value) in [
                ("app.screen_ms.median", if ago < 3 { 50.0 } else { 10.0 }),
                ("app.start_ms.count", if ago < 3 { 200.0 } else { 10.0 }),
                ("app.cpu_ms.total", if ago < 3 { 9e5 } else { 10.0 }),
                ("app.hang_ms.from_250", if ago < 3 { 200.0 } else { 10.0 }),
                ("app.memory_bytes.peak", if ago < 3 { 400e6 } else { 200e6 }),
            ] {
                rig.store
                    .conn
                    .execute(
                        "INSERT INTO speed_figures (day, source, device, name, value, samples, few)
                     VALUES (?1, 'app', ?2, ?3, ?4, 10, 0)",
                        params![day, device, name, value],
                    )
                    .unwrap();
            }
        }
    }
    rig.pass(DAY_MS);
    rig.store.save_speed_figures().unwrap();
    let posts = rig.posts();
    assert_eq!(posts.len(), 1);
    let text = format!(
        "{}\n{}",
        posts[0].body,
        posts[0].detail.as_deref().unwrap_or_default()
    );
    assert!(
        text.contains("app iphone app.start_ms.median: 100 to 126"),
        "{text}"
    );
    assert!(
        text.contains("app mac app.start_ms.median: 100 to 150"),
        "{text}"
    );
    assert!(!text.contains("app.screen_ms"), "{text}");
    assert!(!text.contains("app.start_ms.count"), "{text}");
    assert!(!text.contains("app.cpu_ms.total"), "{text}");
    assert!(!text.contains("app.hang_ms.from_250"), "{text}");
    assert!(text.contains("app.memory_bytes.peak"), "{text}");
}

#[test]
fn a_slowdown_past_its_floor_is_posted_once_after_17_nights() {
    assert_eq!(posts_after(false).len(), 0);

    let posts = posts_after(true);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].addressee, "flywheel");
    let text = format!(
        "{}\n{}",
        posts[0].body,
        posts[0].detail.as_deref().unwrap_or_default()
    );
    assert!(text.contains("job.build.secs_median: 100 to 126"), "{text}");
    assert!(
        text.contains("request.command wait.ms_p90: 100 to 900"),
        "{text}"
    );
    for quiet in ["job.check", "command status", "count", "board"] {
        assert!(!text.contains(quiet), "{quiet}: {text}");
    }
}
