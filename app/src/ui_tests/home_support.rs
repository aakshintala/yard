//! Home setup and fixture-backed consoles shared by screen tests.

use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::profile::Profile;
use crate::ui::{self, State};
use crate::ui_tests::*;
use rune::Runtime;
use std::sync::{Arc, Mutex};

/// Home, read from the fixtures, at the bottom of the stack.
pub(crate) fn home_ready(size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), size);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}

/// Settings, opened from home's gear, with its reads landed.
pub(crate) fn settings_open(rt: &mut Runtime<State>) {
    tap(rt, "home-settings");
    rt.frame(1.0 / 60.0);
    until(
        rt,
        |st| matches!(st.top(), ui::Screen::Settings(s) if s.read.is_some()),
    );
}

/// A console that owes `n` threads, ids 1 to `n`, and serves the fixtures for the rest.
struct Owing(usize);

impl Fetch for Owing {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if url.ends_with("/api/nav") {
            // `n` owed and nothing else: no recorded answer waits either.
            let mut answer = Fake::console().get(url)?;
            let mut nav: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
            nav["pending_answers"] = 0.into();
            answer.body = nav.to_string();
            return Ok(answer);
        }
        if !url.ends_with("/api/needs-you") {
            return Fake::console().get(url);
        }
        let mut body: serde_json::Value =
            serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
        let first = body["topics"][0].clone();
        body["recorded_answers"] = serde_json::json!([]);
        body["topics"] = (1..=self.0)
            .map(|i| {
                let mut t = first.clone();
                t["id"] = i.into();
                t["title"] = format!("Owed thread {i}").into();
                t
            })
            .collect();
        Ok(Answer {
            status: 200,
            body: body.to_string(),
        })
    }
}

pub(crate) fn home_owing(n: usize, size: (f32, f32)) -> Runtime<State> {
    let mut rt = headless(
        ui::app(
            Arc::new(Owing(n)) as _,
            kept(KEPT),
            device(size, Profile::None),
        ),
        size,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Opens Recent on Needs you over a settled Home, and waits for its list.
pub(crate) fn inbox(rt: &mut Runtime<State>) {
    rt.update(|st, _| ui::recent::open_needs(st));
    until(rt, |st| matches!(st.top(), ui::Screen::Recent(_)));
    rt.frame(1.0 / 60.0);
}

/// Opens Recent on Unread over a settled Home.
pub(crate) fn unread_filter(rt: &mut Runtime<State>) {
    rt.update(|st, _| ui::recent::open(st));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::click(rt, "recent-filter-unread");
    rt.frame(1.0 / 60.0);
}

pub(crate) const WIDE: (f32, f32) = (1200.0, 800.0);

/// A console that serves the fixtures, each edited by `edit(path, body)` first, and answers 500
/// to the paths in `failing`.
pub(crate) struct Console {
    edit: fn(&str, &mut serde_json::Value),
    failing: Mutex<Vec<&'static str>>,
    delay_needs: std::sync::atomic::AtomicBool,
}

impl Console {
    pub(crate) fn new(edit: fn(&str, &mut serde_json::Value)) -> Arc<Console> {
        Arc::new(Console {
            edit,
            failing: Mutex::default(),
            delay_needs: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub(crate) fn delay_needs(&self, delay: bool) {
        self.delay_needs.store(delay, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn fail(&self, paths: &[&'static str]) {
        *self.failing.lock().unwrap() = paths.to_vec();
    }
}

impl Fetch for Console {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if url.ends_with("/api/needs-you") && self.delay_needs.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if self
            .failing
            .lock()
            .unwrap()
            .iter()
            .any(|p| url.ends_with(p))
        {
            return Ok(Answer {
                status: 500,
                body: String::new(),
            });
        }
        let mut answer = Fake::console().get(url)?;
        if let Ok(mut body) = serde_json::from_str(&answer.body) {
            (self.edit)(url, &mut body);
            answer.body = body.to_string();
        }
        Ok(answer)
    }
}

pub(crate) fn unedited(_: &str, _: &mut serde_json::Value) {}

/// Home over `fetch`, read once.
pub(crate) fn home_over(fetch: &Arc<Console>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = headless(
        ui::app(
            Arc::clone(fetch) as _,
            kept(KEPT),
            device(size, Profile::None),
        ),
        size,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    // The Mac opens General once Home's read lands; wait for General's own read too.
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}
