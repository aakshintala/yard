//! A session's run page (console-api.md, Sessions, `GET /api/sessions/{run}/events`): its header,
//! the line of what ran it, and its events in order, each as plain text. It opens from a ticket's
//! Sessions card, a failed step's Log, and a session hit in search, which opens it at the hit's
//! event, scrolled to it and marked. While the run has not ended each refresh asks for the
//! events after the last it holds and appends them; the list follows its end while the run goes.
//!
//! The session rows of search (console-api.md, Search, "A session's row") are drawn here too, with
//! the read that adds them to search's results.

use rune::{El, ScrollSpec, Span, Tx, col, row, text};
use rune_kit::{Button, Kit};
use serde_json::Value;

use super::settings::note;
use super::{Device, Screen, State, home};
use crate::client::search::{self, Found, Page, Query};
use super::search::Sessions;
use crate::client::sessions::{self as client, Event, Failed, Hit, Log};
use crate::client::{Fetch, ReadError};

pub struct Session {
    pub run: i64,
    /// Its id on the stack, which its presses carry.
    at: u64,
    origin: String,
    pub read: Read,
    /// The event a search hit opened the page at, until the first read lands.
    goto: Option<i64>,
    /// The event that hit is, marked.
    mark: Option<i64>,
    /// A read after the page was drawn failed: said above the events, which stay.
    notice: Option<Failed>,
}

pub enum Read {
    Loading,
    Failed(Failed),
    Ready(Box<Log>),
}

/// Opens run `run`'s page over what is drawn, at event `at` when a search hit asks, and reads it.
pub fn open(st: &mut State, run: i64, at: Option<i64>) {
    let Some(origin) = st.kept() else { return };
    let page = Session { run, at: 0, origin, read: Read::Loading, goto: at, mark: at, notice: None };
    super::push(st, Screen::Session(page));
    let id = *st.nav.top();
    if let Screen::Session(s) = st.top_mut() {
        s.at = id;
    }
    refresh(st, id);
}

/// The page on the stack at `at`.
fn find(st: &mut State, at: u64) -> Option<&mut Session> {
    match st.screens.iter_mut().find(|(i, _)| *i == at) {
        Some((_, Screen::Session(s))) => Some(s),
        _ => None,
    }
}

/// Reads the run for the page at `at`: whole the first time, then the events after the last it
/// holds while the run has not ended. An ended run is not asked again.
fn refresh(st: &mut State, at: u64) {
    let Some(s) = find(st, at) else { return };
    let after = match &s.read {
        Read::Ready(log) if log.run.ended_at.is_some() => {
            s.notice = None;
            return;
        }
        Read::Ready(log) => Some(log.events.last().map_or(-1, |e| e.n)),
        _ => None,
    };
    let (origin, run) = (s.origin.clone(), s.run);
    let work = move |f: &dyn Fetch| client::events(f, &origin, run, after);
    let started = super::run(st, work, move |st, log, tx| landed(st, at, log, tx));
    if !started {
        landed(st, at, Err(Failed::Read(ReadError::NoAnswer)), &mut Tx::default());
    }
}

/// Reads the page on top again on the page's schedule, as the ticket page does.
pub(super) fn tick(st: &mut State) -> bool {
    match st.screens.last() {
        Some((at, Screen::Session(s))) if !matches!(&s.read, Read::Ready(l) if l.run.ended_at.is_some()) => {
            let at = *at;
            refresh(st, at);
            true
        }
        _ => false,
    }
}

fn landed(st: &mut State, at: u64, answer: Result<Log, Failed>, tx: &mut Tx) {
    let Some(s) = find(st, at) else { return };
    match (answer, &mut s.read) {
        (Ok(new), Read::Ready(log)) => {
            let last = log.events.last().map_or(-1, |e| e.n);
            log.events.extend(new.events.into_iter().filter(|e| e.n > last));
            // A late answer from before the run ended does not take that back.
            if log.run.ended_at.is_none() || new.run.ended_at.is_some() {
                log.run = new.run;
            }
            s.notice = None;
        }
        (Ok(log), _) => {
            if let Some(n) = s.goto.take().filter(|n| log.events.iter().any(|e| e.n == *n)) {
                tx.scroll_into_view(format!("event-{n}"));
            }
            s.read = Read::Ready(Box::new(log));
            s.notice = None;
        }
        // A read that fails after the run has ended has nothing left to fetch.
        (Err(_), Read::Ready(log)) if log.run.ended_at.is_some() => s.notice = None,
        (Err(e), Read::Ready(_)) => s.notice = Some(e),
        (Err(e), _) => s.read = Read::Failed(e),
    }
}

/// Sign in, offered in place of a read that wanted it; the page reads again after it.
fn sign_in(at: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        super::signin::refused(
            st,
            Box::new(move |st, signed| {
                if signed {
                    refresh(st, at);
                }
            }),
        )
    }
}

/// What a failed read says, and whether it offers Sign in.
fn failed(f: Failed, run: i64) -> (String, bool) {
    match f {
        Failed::SignIn => ("Sign in to read this session".into(), true),
        Failed::Missing => (format!("No session {run}"), false),
        Failed::Refused => (format!("You may not read session {run}"), false),
        Failed::Read(ReadError::NoAnswer) => ("Could not reach yardd".into(), false),
        Failed::Read(_) => ("Could not read the session".into(), false),
    }
}

fn notice(f: Failed, s: &Session, key: &str, k: &Kit) -> El {
    let (words, signs) = failed(f, s.run);
    let mut out = col().key(key.to_owned()).w_full().gap(8.0).child(note(words, k));
    if signs {
        out = out.child(
            row().px(16.0).child(Button::new("Sign in").on_press(sign_in(s.at)).build(k).key("session-sign-in")),
        );
    }
    out
}

pub fn view(s: &Session, k: &Kit, back: bool, _: &Device) -> El {
    let page = col()
        .key("session")
        .w_full()
        .h_full()
        .child(super::settings::head(&format!("Session {}", s.run), back, k));
    let log = match &s.read {
        Read::Ready(log) => log,
        Read::Loading => return page.child(note("Reading", k)),
        Read::Failed(f) => return page.child(notice(*f, s, "session-error", k)),
    };
    let mut body = col().w_full().px(16.0).pb(24.0).gap(12.0).child(facts(log, k));
    if let Some(f) = s.notice {
        body = body.child(notice(f, s, "session-notice", k));
    }
    if let Some(at) = log.run.pruned_at {
        let words = format!("Its events were deleted by age, {}.", super::when(at));
        body = body.child(text(words).font(k.ty.ui).color(k.c.text_muted).wrap().key("session-pruned"));
    } else {
        for e in &log.events {
            body = body.child(event(e, s.mark == Some(e.n), k));
        }
    }
    // While it runs the list follows its end, as a thread's does; an ended run opens at its top.
    let scroll = if log.run.ended_at.is_none() { ScrollSpec::stick_bottom() } else { ScrollSpec::default() };
    page.child(
        row().w_full().grow(1.0).min_h(0.0).justify_center().child(
            col()
                .key("session-events")
                .w_full()
                .max_w(720.0)
                .h_full()
                .scroll(scroll)
                .child(body),
        ),
    )
}

/// The line under the header: the ticket as a link or the role, the kind, the model and harness,
/// when it started and ended, how many events it holds, and the secrets removed.
fn facts(log: &Log, k: &Kit) -> El {
    let r = &log.run;
    let mut out = row().key("session-facts").w_full().flex_wrap().gap(6.0).pt(4.0);
    if let Some(t) = &r.ticket {
        let id = t.clone();
        out = out.child(
            text(t.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .role("link")
                .label(format!("Ticket {t}"))
                .on_press(move |st: &mut State| super::ticket::open_runs(st, id.clone()))
                .key("session-ticket"),
        );
    } else if let Some(role) = &r.role {
        out = out.child(text(home::name(role)).font(k.ty.ui_medium).color(k.c.text_base));
    }
    let mut words = Vec::new();
    let mut kind = r.kind.clone();
    if r.side.as_deref() == Some("review") && kind != "review" {
        kind.push_str(" review");
    }
    words.push(kind);
    let ran: Vec<String> = [&r.model, &r.harness].into_iter().flatten().cloned().collect();
    if !ran.is_empty() {
        words.push(ran.join(" on "));
    }
    if let Some(at) = r.started_at {
        words.push(format!("started {}", super::when(at)));
    }
    words.push(r.ended_at.map_or("running".into(), |at| format!("ended {}", super::when(at))));
    words.push(format!("{} event{}", r.events, if r.events == 1 { "" } else { "s" }));
    if r.removed > 0 {
        let plural = if r.removed == 1 { "" } else { "s" };
        words.push(format!("{} secret{plural} removed", r.removed));
    }
    out.child(
        text(words.join(" · "))
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap()
            .grow(1.0)
            .min_w(0.0),
    )
}

fn number(meta: &Value, name: &str) -> Option<u64> {
    meta.get(name).and_then(Value::as_u64)
}

/// One event, with its time: its name, then its text whole, never as Markdown or a link.
fn event(e: &Event, marked: bool, k: &Kit) -> El {
    let meta = &e.meta;
    let mut head = row().w_full().flex_wrap().gap(8.0);
    if let Some(at) = e.at {
        head = head.child(text(super::when(at)).font(k.ty.small).color(k.c.text_faint));
    }
    let name = |words: String| text(words).font(k.ty.ui_medium).color(k.c.text_base);
    let quiet = |words: String| text(words).font(k.ty.small).color(k.c.text_muted).wrap();
    let plain = |words: String| text(words).font(k.ty.ui).color(k.c.text_base).wrap_anywhere();
    let mut out = col().key(format!("event-{}", e.n)).w_full().gap(4.0);
    match e.kind.as_str() {
        "told" | "said" => {
            out = out.child(head.child(name(capital(&e.kind))));
            out = out.child(plain(e.text.clone()));
        }
        "tool" => {
            let tool = meta.get("name").and_then(Value::as_str).unwrap_or("Tool");
            head = head.child(name(tool.to_owned()));
            if meta.get("failed").and_then(Value::as_bool) == Some(true) {
                head = head.child(text("failed").font(k.ty.ui).color(k.c.danger.fg));
            }
            out = out.child(head);
            if !e.text.is_empty() {
                let input = text(e.text.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere();
                out = out.child(input);
            }
            if let Some(result) = meta.get("result").and_then(Value::as_str).filter(|r| !r.is_empty()) {
                let result = text(result.to_owned()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere();
                out = out.child(result.pl(12.0));
            }
            if let Some(n) = number(meta, "left_out").filter(|n| *n > 0) {
                out = out.child(quiet(format!("{n} bytes left out")));
            }
        }
        "compacted" => {
            out = out.child(head.child(name("Context compacted".into())));
            if let (Some(before), Some(after)) = (number(meta, "before"), number(meta, "after")) {
                out = out.child(quiet(format!("{before} tokens before, {after} after")));
            }
        }
        "usage" => {
            let counts = [("input", "input"), ("output", "output"), ("cache_read", "cache read"), ("cache_write", "cache write")]
                .into_iter()
                .map(|(field, words)| format!("{} {words}", number(meta, field).unwrap_or(0)))
                .collect::<Vec<_>>()
                .join(" · ");
            out = out.child(head.child(quiet(format!("Tokens: {counts}")).grow(1.0).min_w(0.0)));
        }
        "end" => {
            let mut words = Vec::new();
            if let Some(status) = meta.get("status").and_then(Value::as_str) {
                words.push(status.to_owned());
            }
            match meta.get("limit") {
                Some(Value::String(limit)) if !limit.is_empty() => words.push(format!("stopped by {limit}")),
                Some(Value::Bool(true)) => words.push("stopped by a limit".into()),
                _ => {}
            }
            if let Some(n) = number(meta, "retries").filter(|n| *n > 0) {
                words.push(format!("{n} {}", if n == 1 { "retry" } else { "retries" }));
            }
            head = head.child(name("Ended".into()));
            if !words.is_empty() {
                head = head.child(text(words.join(" · ")).font(k.ty.ui).color(k.c.text_muted).wrap().min_w(0.0));
            }
            out = out.child(head);
            if !e.text.is_empty() {
                out = out.child(plain(e.text.clone()));
            }
        }
        other => {
            out = out.child(head.child(name(capital(other))));
            if !e.text.is_empty() {
                out = out.child(plain(e.text.clone()));
            }
        }
    }
    if marked {
        out = out.fill(k.c.bg_deep).radius(6.0).padding(8.0);
    }
    out
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Search's first page for `query`, and the session hits to add after its last page. Sessions
/// alone ask only the sessions' search; all kinds ask both (In and From narrow posts only), and a
/// sessions' search that fails leaves the threads and tickets as they are.
pub(super) fn found(f: &dyn Fetch, origin: &str, query: &Query) -> Result<(Page, Vec<Found>, Sessions), search::Failed> {
    match query.kind.as_deref() {
        Some("session") => {
            let results = hits(f, origin, &query.words).map_err(|e| match e {
                Failed::SignIn => search::Failed::SignIn,
                Failed::Read(r) => search::Failed::Read(r),
                Failed::Missing | Failed::Refused => search::Failed::Read(ReadError::NotYard),
            })?;
            Ok((Page { results, next_before: None }, Vec::new(), Sessions::Ok))
        }
        None => {
            let page = search::get(f, origin, query, None)?;
            // Sessions need the owner's token. Either failure keeps the threads and tickets and
            // leaves a line in the sessions' place.
            let (held, state) = match hits(f, origin, &query.words) {
                Ok(h) => (h, Sessions::Ok),
                Err(e) => (Vec::new(), unread(&e)),
            };
            Ok((page, held, state))
        }
        _ => search::get(f, origin, query, None).map(|p| (p, Vec::new(), Sessions::Ok)),
    }
}

/// The session hits for `words`.
pub(super) fn hits(f: &dyn Fetch, origin: &str, words: &str) -> Result<Vec<Found>, Failed> {
    client::search(f, origin, words).map(|h| h.into_iter().map(Found::Session).collect())
}

/// What a failed sessions' read leaves beside the other results.
pub(super) fn unread(e: &Failed) -> Sessions {
    if *e == Failed::SignIn { Sessions::SignIn } else { Sessions::Failed }
}

/// A session hit's row key.
pub(super) fn hit_key(h: &Hit) -> String {
    format!("result-s{}-{}", h.run, h.n)
}

/// A session hit's row (console-api.md, Search, "A session's row"): the ticket's id and title or
/// the role's name, the event's kind, when, and the snippet with the found words bold. A press
/// opens the run's page at the event.
pub(super) fn hit(h: &Hit, query: &[&str], selected: bool, k: &Kit) -> El {
    let top = match (&h.ticket, &h.role) {
        (Some(t), _) => [Some(t.clone()), h.title.clone()].into_iter().flatten().collect::<Vec<_>>().join(" "),
        (None, Some(role)) => home::name(role),
        (None, None) => format!("Session {}", h.run),
    };
    let (snippet, words) = h.marked(query);
    let spans: Vec<Span> = words.into_iter().map(|r| Span { weight: Some(700.0), ..Span::new(r.start, r.end) }).collect();
    let (run, n) = (h.run, h.n);
    let mut out = col()
        .key(hit_key(h))
        .w_full()
        .px(16.0)
        .py(10.0)
        .gap(2.0)
        .role("button")
        .label(top.clone())
        .focusable(true)
        .on_press(move |st: &mut State| open(st, run, Some(n)))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(text(top).font(k.ty.ui).color(k.c.text_base).grow(1.0).min_w(0.0).truncate())
                .child(text(super::when(h.at)).font(k.ty.small).color(k.c.text_muted)),
        )
        .child(text(format!("Session · {}", capital(&h.kind))).font(k.ty.small).color(k.c.text_muted).wrap())
        .child(text(snippet).font(k.ty.ui).color(k.c.text_muted).spans(spans).wrap_anywhere());
    if selected {
        out = out.fill(k.c.bg_deep);
    }
    out
}

/// Sessions' half of an All search failed: one line where its hits would be, and Retry.
pub(super) fn search_failed(k: &Kit, again: fn(&mut State)) -> El {
    col()
        .key("search-sessions-failed")
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .child(text("Sessions could not be searched").font(k.ty.ui).color(k.c.text_base).wrap())
        .child(row().child(Button::new("Retry").on_press(again).build(k).key("search-sessions-retry")))
}

/// Sessions' search wanted a reader: Sign in, then search again.
pub(super) fn search_sign_in(k: &Kit, again: fn(&mut State)) -> El {
    col()
        .key("search-sign-in")
        .px(16.0)
        .gap(8.0)
        .child(text("Sign in to search sessions").font(k.ty.ui).color(k.c.text_base).wrap())
        .child(row().child(
            Button::new("Sign in")
                .on_press(move |st: &mut State| {
                    super::signin::refused(
                        st,
                        Box::new(move |st, signed| {
                            if signed {
                                again(st);
                            }
                        }),
                    )
                })
                .build(k)
                .key("search-sign-in-button"),
        ))
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
