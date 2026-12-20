//! Where a slow console read spends its time (t-1178): each connection's
//! thread marks the parts of its request as they end, and a read of `/api/`
//! that takes longer than [`SLOW`] logs one line naming each part and how
//! long it took. Holds the timer only; the parts are marked where they run.

use std::cell::RefCell;
use std::time::{Duration, Instant};

/// A read slower than this is logged with its parts.
pub const SLOW: Duration = Duration::from_secs(1);

struct Timer {
    start: Instant,
    last: Instant,
    parts: Vec<(&'static str, Duration)>,
}

thread_local! {
    static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

/// Starts timing this thread's request, dropping any earlier one.
pub fn start() {
    let now = Instant::now();
    TIMER.with(|timer| {
        *timer.borrow_mut() = Some(Timer {
            start: now,
            last: now,
            parts: Vec::new(),
        });
    });
}

/// The part named `part` ended now: it ran since the last mark. Does nothing
/// on a thread that is timing no request.
pub fn mark(part: &'static str) {
    let now = Instant::now();
    TIMER.with(|timer| {
        if let Some(timer) = timer.borrow_mut().as_mut() {
            timer.parts.push((part, now - timer.last));
            timer.last = now;
        }
    });
}

/// Ends the request: the line to log, when it took longer than `slow`, as
/// `console GET /api/system took 2.41 s: request 0.00 s, store open 0.10 s,
/// ...`, the time since the last mark as `rest`.
pub fn finish(what: &str, slow: Duration) -> Option<String> {
    let timer = TIMER.with(|timer| timer.borrow_mut().take())?;
    let now = Instant::now();
    let total = now - timer.start;
    if total <= slow {
        return None;
    }
    let mut parts = timer.parts;
    parts.push(("rest", now - timer.last));
    let parts: Vec<String> = parts
        .iter()
        .map(|(part, took)| format!("{part} {:.2} s", took.as_secs_f64()))
        .collect();
    Some(format!(
        "console {what} took {:.2} s: {}",
        total.as_secs_f64(),
        parts.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_request_names_each_part_and_the_rest() {
        start();
        mark("store open");
        mark("hosts");
        let line = finish("GET /api/system", Duration::ZERO).unwrap();
        assert!(line.starts_with("console GET /api/system took "), "{line}");
        let parts = line.split_once(": ").unwrap().1;
        let names: Vec<&str> = parts
            .split(", ")
            .map(|part| part.rsplitn(3, ' ').nth(2).unwrap())
            .collect();
        assert_eq!(names, ["store open", "hosts", "rest"]);
    }

    #[test]
    fn a_quick_request_or_none_started_logs_nothing() {
        start();
        mark("store open");
        assert_eq!(finish("GET /api/inbox", SLOW), None);
        // Finished once: the timer is gone.
        assert_eq!(finish("GET /api/inbox", Duration::ZERO), None);
        mark("store open");
        assert_eq!(finish("GET /api/inbox", Duration::ZERO), None);
    }
}
