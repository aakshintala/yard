//! In-memory processor time and counts for completed requests.
//!
//! Holds: The console totals `yard status --history` prints, and the tallies
//! of every request, console and Unix socket, not yet written to the store.
//!
//! Edit it for: What is measured of a request.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::work_log::{CpuSpan, Span, WorkLog};
use crate::ports::clock::Clock;
use crate::store::RequestTallies;

/// Unsaved requests are kept apart by the quarter hour they completed in:
/// every zone's midnight starts one.
const SLOT_MS: i64 = 900_000;

pub(super) struct Requests {
    since: i64,
    totals: Mutex<BTreeMap<String, Total>>,
    /// What the dispatcher has not written to the store yet.
    unsaved: Mutex<RequestTallies>,
    work: Arc<WorkLog>,
}

#[derive(Clone, Default)]
struct Total {
    count: u64,
    cpu: Option<Duration>,
    max: Option<Duration>,
}

impl Default for Requests {
    fn default() -> Self {
        Self {
            since: crate::ports::clock::SystemClock.now().0,
            totals: Mutex::default(),
            unsaved: Mutex::default(),
            work: Arc::default(),
        }
    }
}

impl Requests {
    /// Totals whose requests are also noted in `work`.
    pub(super) fn noting(work: Arc<WorkLog>) -> Self {
        Self {
            work,
            ..Self::default()
        }
    }

    /// Measure a request; `time` says when it completed.
    pub(super) fn guard<'a>(&'a self, time: &'a dyn Clock) -> Guard<'a> {
        self.measure(time, true, self.work.request_cpu())
    }

    fn measure<'a>(&'a self, time: &'a dyn Clock, in_history: bool, cpu: CpuSpan<'a>) -> Guard<'a> {
        Guard {
            time,
            totals: self,
            start: crate::cpu_time::thread(),
            clock: crate::cpu_time::thread,
            kind: "other".into(),
            began: Instant::now(),
            in_history,
            span: self.work.unnamed(time, "other"),
            _cpu: cpu,
        }
    }

    /// A guard for a Unix socket command: kept in the daily figures, not in
    /// the console request totals of `yard status --history`; its CPU is
    /// under one kind there, whatever the command.
    pub(super) fn socket_guard<'a>(&'a self, time: &'a dyn Clock) -> Guard<'a> {
        self.measure(time, false, self.work.cpu_span("socket command"))
    }

    /// The tallies since the last take.
    pub(super) fn take_unsaved(&self) -> RequestTallies {
        std::mem::take(&mut *lock(&self.unsaved))
    }

    /// Give back tallies that could not be written.
    pub(super) fn keep_unsaved(&self, tallies: RequestTallies) {
        let mut unsaved = lock(&self.unsaved);
        for (when, tally) in tallies {
            unsaved.entry(when).or_default().merge(&tally);
        }
    }

    pub(super) fn snapshot(&self) -> (Value, String) {
        let totals = lock(&self.totals).clone();
        let mut kinds: Vec<_> = totals.iter().collect();
        kinds.sort_by(|a, b| b.1.cpu.cmp(&a.1.cpu).then_with(|| a.0.cmp(b.0)));
        let ms = |d: Option<Duration>| d.map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        let rows: Vec<_> = kinds.iter().map(|(kind, total)| json!({"kind": kind, "count": total.count, "cpu_ms": ms(total.cpu), "max_cpu_ms": ms(total.max)})).collect();
        let mut text = format!(
            "requests since {} (open requests are not included)",
            crate::store::format_at(crate::types::Timestamp(self.since))
        );
        for (kind, total) in kinds {
            let cpu = ms(total.cpu).map_or("-".into(), |n| n.to_string());
            let max = ms(total.max).map_or("-".into(), |n| n.to_string());
            text.push_str(&format!(
                "\n{kind}: {} requests, {cpu} ms CPU, {max} ms max",
                total.count
            ));
        }
        (json!({"since": self.since, "kinds": rows}), text)
    }
}

pub(super) struct Guard<'a> {
    totals: &'a Requests,
    start: Option<Duration>,
    clock: fn() -> Option<Duration>,
    kind: String,
    began: Instant,
    in_history: bool,
    time: &'a dyn Clock,
    span: Span<'a>,
    /// Last, so it drops after the rest of the guard's own work.
    _cpu: CpuSpan<'a>,
}

impl Guard<'_> {
    pub(super) fn kind(&mut self, kind: String) {
        self.span.rename(kind.clone());
        self.kind = kind;
    }

    /// The kind unless [`Guard::kind`] says another later.
    pub(super) fn kind_for_now(&mut self, kind: String) {
        self.span.rename_for_now(kind.clone());
        self.kind = kind;
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let elapsed = self
            .start
            .zip((self.clock)())
            .and_then(|(start, end)| end.checked_sub(start));
        let kind = std::mem::take(&mut self.kind);
        // By when it completed, so a flush after midnight keeps the days apart.
        let slot = self.time.now().0.div_euclid(SLOT_MS) * SLOT_MS;
        lock(&self.totals.unsaved)
            .entry((slot, kind.clone()))
            .or_default()
            .add(self.began.elapsed(), elapsed);
        if !self.in_history {
            return;
        }
        let mut totals = lock(&self.totals.totals);
        let total = totals.entry(kind).or_default();
        total.count += 1;
        if total.count == 1 {
            total.cpu = elapsed;
            total.max = elapsed;
        } else {
            total.cpu = total.cpu.zip(elapsed).map(|(a, b)| a.saturating_add(b));
            total.max = total.max.zip(elapsed).map(|(a, b)| a.max(b));
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::clock::SystemClock;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;

    #[test]
    fn history_sorts_known_cpu_and_keeps_unavailable_time_null() {
        let requests = Requests::default();
        {
            let mut totals = requests.totals.lock().unwrap();
            totals.insert(
                "GET /api/a".into(),
                Total {
                    count: 2,
                    cpu: Some(Duration::from_millis(12)),
                    max: Some(Duration::from_millis(8)),
                },
            );
            totals.insert(
                "GET /api/b".into(),
                Total {
                    count: 1,
                    cpu: Some(Duration::from_millis(40)),
                    max: Some(Duration::from_millis(40)),
                },
            );
            totals.insert(
                "other".into(),
                Total {
                    count: 1,
                    cpu: None,
                    max: None,
                },
            );
        }
        let (value, text) = requests.snapshot();
        assert_eq!(
            value["kinds"],
            json!([
                {"kind":"GET /api/b","count":1,"cpu_ms":40,"max_cpu_ms":40},
                {"kind":"GET /api/a","count":2,"cpu_ms":12,"max_cpu_ms":8},
                {"kind":"other","count":1,"cpu_ms":null,"max_cpu_ms":null}
            ])
        );
        assert!(text.contains("GET /api/a: 2 requests, 12 ms CPU, 8 ms max"));
        assert!(text.contains("other: 1 requests, - ms CPU, - ms max"));
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn real_thread_clock_accounts_for_a_request() {
        let system_thread_time = || {
            let mut ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: the clock call fills the valid timespec pointer.
            assert_eq!(
                unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut ts) },
                0
            );
            Duration::new(
                u64::try_from(ts.tv_sec).unwrap(),
                u32::try_from(ts.tv_nsec).unwrap(),
            )
        };
        let before = system_thread_time();
        let actual = crate::cpu_time::thread().expect("thread clock");
        let after = system_thread_time();
        assert!(before > Duration::ZERO);
        assert!(
            before <= actual && actual <= after,
            "must read the calling thread's clock"
        );

        let requests = Requests::default();
        {
            let mut guard = requests.guard(&SystemClock);
            guard.kind("command status".into());
            let request: Value =
                serde_json::from_str(r#"{"command":"status","stdin":""}"#).unwrap();
            assert_eq!(request["command"], "status");
        }
        let totals = requests.totals.lock().unwrap();
        let total = &totals["command status"];
        assert_eq!(total.count, 1);
        assert!(total.cpu.unwrap() > Duration::ZERO);
        assert_eq!(total.cpu, total.max);
    }

    #[test]
    fn completed_request_adds_its_processor_time() {
        let requests = Requests::default();
        {
            let mut guard = requests.guard(&SystemClock);
            guard.kind("GET /api/tickets/{id}".into());
            guard.start = Some(Duration::from_millis(10));
            guard.clock = || Some(Duration::from_millis(13));
        }
        let (value, text) = requests.snapshot();
        assert_eq!(
            value["kinds"][0],
            json!({
                "kind": "GET /api/tickets/{id}", "count": 1, "cpu_ms": 3, "max_cpu_ms": 3
            })
        );
        assert!(text.contains("GET /api/tickets/{id}: 1 requests, 3 ms CPU, 3 ms max"));
    }

    #[test]
    fn a_panicking_request_is_counted_only_after_it_ends() {
        let requests = Requests::default();
        let result = std::panic::catch_unwind(|| {
            let mut guard = requests.guard(&SystemClock);
            guard.kind("GET /api/tickets/{id}".into());
            assert_eq!(requests.snapshot().0["kinds"], json!([]));
            panic!("request failed");
        });
        assert!(result.is_err());
        let snapshot = requests.snapshot().0;
        assert_eq!(snapshot["kinds"][0]["count"], 1);
        assert_eq!(snapshot["kinds"][0]["kind"], "GET /api/tickets/{id}");
    }

    #[test]
    fn a_request_is_noted_under_its_kind() {
        let dir = crate::testing::TempDir::new("requests", "work");
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
        let store = crate::store::Store::open(&dir.path().join("yard.db"), clock.clone()).unwrap();
        let requests = Requests::default();
        // A tick saves while the request is not yet named.
        let mut request = requests.guard(&*clock);
        requests.work.save(&store, &*clock, 0).unwrap();
        request.kind_for_now("command refused".into());
        requests.work.save(&store, &*clock, 0).unwrap();
        request.kind("command status".into());
        drop(request);
        requests.work.save(&store, &*clock, 0).unwrap();
        let kept = store.yardd_work(Timestamp(0)).unwrap();
        assert_eq!(kept[0].kinds.keys().collect::<Vec<_>>(), ["command status"]);
    }

    #[test]
    fn a_tally_keeps_when_its_request_completed() {
        let clock = FakeClock::new(Timestamp(86_399_000));
        let requests = Requests::default();
        requests.guard(&clock).kind("command status".into());
        clock.advance(Duration::from_secs(5));
        let times: Vec<_> = requests.take_unsaved().into_keys().map(|k| k.0).collect();
        // The last quarter hour of the first day.
        assert_eq!(times, [85_500_000]);
    }

    #[test]
    fn a_socket_command_is_tallied_but_not_in_history() {
        let requests = Requests::default();
        requests
            .socket_guard(&SystemClock)
            .kind("command status".into());
        assert_eq!(requests.snapshot().0["kinds"], json!([]));
        let (cpu, text) = requests.work.cpu_snapshot(|| None);
        assert_eq!(cpu["kinds"][0]["kind"], "socket command");
        assert_eq!(cpu["kinds"][0]["count"], 1);
        assert!(text.contains("socket command: 1 runs"));
        assert_eq!(
            requests
                .take_unsaved()
                .into_keys()
                .map(|(_, kind)| kind)
                .collect::<Vec<_>>(),
            ["command status"]
        );
        assert!(requests.take_unsaved().is_empty());
    }
}
