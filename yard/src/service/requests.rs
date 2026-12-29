//! In-memory processor time and counts for completed console connections.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};

pub(super) struct Requests {
    since: i64,
    totals: Mutex<BTreeMap<String, Total>>,
}

#[derive(Clone, Default)]
struct Total {
    count: u64,
    cpu: Option<Duration>,
    max: Option<Duration>,
}

impl Default for Requests {
    fn default() -> Self {
        use crate::ports::clock::Clock;
        Self {
            since: crate::ports::clock::SystemClock.now().0,
            totals: Mutex::default(),
        }
    }
}

impl Requests {
    pub(super) fn guard(&self) -> Guard<'_> {
        Guard {
            totals: self,
            start: crate::cpu_time::thread(),
            clock: crate::cpu_time::thread,
            kind: "other".into(),
        }
    }

    pub(super) fn snapshot(&self) -> (Value, String) {
        let totals = self
            .totals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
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
}

impl Guard<'_> {
    pub(super) fn kind(&mut self, kind: String) {
        self.kind = kind;
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let elapsed = self
            .start
            .zip((self.clock)())
            .and_then(|(start, end)| end.checked_sub(start));
        let mut totals = self
            .totals
            .totals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let total = totals.entry(std::mem::take(&mut self.kind)).or_default();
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

#[cfg(test)]
mod tests {
    use super::*;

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
            let mut guard = requests.guard();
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
            let mut guard = requests.guard();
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
            let mut guard = requests.guard();
            guard.kind("GET /api/tickets/{id}".into());
            assert_eq!(requests.snapshot().0["kinds"], json!([]));
            panic!("request failed");
        });
        assert!(result.is_err());
        let snapshot = requests.snapshot().0;
        assert_eq!(snapshot["kinds"][0]["count"], 1);
        assert_eq!(snapshot["kinds"][0]["kind"], "GET /api/tickets/{id}");
    }
}
