//! Where a slow console read spends its time (t-1178): each connection's
//! thread marks the parts of its request as they end, and a read of `/api/`
//! that takes longer than [`SLOW`] logs one line naming each part and how
//! long it took. Holds the timer only; the parts are marked where they run.

use std::cell::RefCell;
use std::time::{Duration, Instant};

/// A read slower than this is logged with its parts.
pub(crate) const SLOW: Duration = Duration::from_secs(1);

struct Timer {
    start: Instant,
    last: Instant,
    parts: Vec<(&'static str, Duration)>,
}

thread_local! {
    static TIMER: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

/// Starts timing this thread's request, dropping any earlier one.
pub(crate) fn start() {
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
pub(crate) fn mark(part: &'static str) {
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
pub(crate) fn finish(what: &str, slow: Duration) -> Option<String> {
    let timer = TIMER.with(|timer| timer.borrow_mut().take())?;
    line(timer, Instant::now(), what, slow)
}

/// [`finish`] for a timer that ended at `now`, so a test sets both.
fn line(timer: Timer, now: Instant, what: &str, slow: Duration) -> Option<String> {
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

/// The names of the parts marked on this thread so far, for a test.
#[cfg(test)]
pub(crate) fn marked() -> Vec<&'static str> {
    TIMER.with(|timer| {
        timer
            .borrow()
            .as_ref()
            .map(|timer| timer.parts.iter().map(|(part, _)| *part).collect())
            .unwrap_or_default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A timer begun at `base` whose marks ended `marks` after it each.
    fn timer(base: Instant, parts: &[(&'static str, Duration)]) -> Timer {
        let took: Duration = parts.iter().map(|(_, took)| *took).sum();
        Timer {
            start: base,
            last: base + took,
            parts: parts.to_vec(),
        }
    }

    /// The names of the parts a logged line lists.
    fn names(line: &str) -> Vec<&str> {
        line.split_once(": ")
            .unwrap()
            .1
            .split(", ")
            .map(|part| part.rsplitn(3, ' ').nth(2).unwrap())
            .collect()
    }

    #[test]
    fn a_slow_request_names_each_part_and_the_rest_with_what_each_took() {
        let base = Instant::now();
        let ms = Duration::from_millis;
        let timer = timer(base, &[("store open", ms(100)), ("hosts", ms(2000))]);
        let line = line(timer, base + ms(2410), "GET /api/system", SLOW).unwrap();
        assert_eq!(
            line,
            "console GET /api/system took 2.41 s: store open 0.10 s, hosts 2.00 s, rest 0.31 s"
        );
    }

    #[test]
    fn a_request_is_slow_only_past_the_limit() {
        let base = Instant::now();
        let at = |after| line(timer(base, &[]), base + after, "GET /api/inbox", SLOW);
        assert_eq!(at(Duration::ZERO), None);
        assert_eq!(at(SLOW), None);
        assert!(at(SLOW + Duration::from_millis(1)).is_some());
    }

    #[test]
    fn finish_ends_the_timer_and_a_thread_timing_nothing_logs_nothing() {
        start();
        mark("store open");
        assert_eq!(marked(), ["store open"]);
        // No limit can be passed in the time between two statements.
        assert_eq!(finish("GET /api/inbox", Duration::MAX), None);
        // Finished once: the timer is gone.
        assert_eq!(marked(), Vec::<&str>::new());
        assert_eq!(finish("GET /api/inbox", Duration::ZERO), None);
        mark("store open");
        assert_eq!(marked(), Vec::<&str>::new());
        assert_eq!(finish("GET /api/inbox", Duration::ZERO), None);
    }

    #[test]
    fn the_parts_marked_on_a_thread_come_out_in_order_with_the_rest_last() {
        start();
        mark("store open");
        mark("hosts");
        let line = finish("GET /api/system", Duration::ZERO).unwrap();
        assert_eq!(names(&line), ["store open", "hosts", "rest"]);
    }
}
