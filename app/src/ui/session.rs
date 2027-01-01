//! A session's run page (console-api.md, Sessions, `GET /api/sessions/{run}/events`): its header,
//! its totals (`totals`), the line of what ran it, and its events in order. Messages and opened
//! instructions are drawn as a post's text is, by `links`; a command's input and output and the
//! harness's own words are plain text. Instructions and commands (`command`) are each folded to one
//! line, a button that opens them, and the commands between two other events to one line together
//! (`group`). It opens from a ticket's Runs tab, a failed step's Log, and a session hit in search,
//! which opens it at the hit's event, scrolled to it, unfolded and marked. While the run has not ended each refresh asks
//! for the events after the last it holds and appends them; what was opened stays open, and the
//! list follows its end while the end is in view.
//!
//! The session rows of search (console-api.md, Search, "A session's row") are drawn here too, with
//! the read that adds them to search's results.

use std::collections::{HashMap, HashSet};

use rune::{El, ScrollSpec, Span, Tx, col, el, row, text};
use rune_kit::{Button, Kit};
use serde_json::Value;

use super::search::Sessions;
use super::settings::note;
use super::{Device, Fit, Screen, State, home, links};
use crate::client::nav::Nav;
use crate::client::search::{self, Found, Page, Query};
use crate::client::sessions::{self as client, Event, Failed, Hit, Log};
use crate::client::{Fetch, ReadError};

mod command;
mod group;
mod totals;

use group::Item;

pub(crate) struct Session {
    pub(crate) run: i64,
    /// Its id on the stack, which its presses carry.
    at: u64,
    origin: String,
    pub(crate) read: Read,
    /// The event a search hit opened the page at, until the first read lands.
    goto: Option<i64>,
    /// The event that hit is, marked.
    mark: Option<i64>,
    /// The instructions and commands that are open, by event.
    opened: HashSet<i64>,
    /// The groups of commands that are open, by their first command.
    groups: HashSet<i64>,
    /// The text of each message and instructions with its references linked, by event: made once
    /// as it lands, since a run can hold thousands.
    linked: HashMap<i64, String>,
    /// The words each command's row draws at its width, by event: its name for VoiceOver.
    drawn: HashMap<i64, command::Drawn>,
    /// The run had not ended when the page first read it, so its list follows its end.
    live: bool,
    /// A read after the page was drawn failed: said above the events, which stay.
    notice: Option<Failed>,
}

pub(crate) enum Read {
    Loading,
    Failed(Failed),
    Ready(Box<Log>),
}

/// Opens run `run`'s page over what is drawn, at event `at` when a search hit asks, and reads it.
pub(crate) fn open(st: &mut State, run: i64, at: Option<i64>) {
    let Some(origin) = st.kept() else { return };
    let page = Session {
        run,
        at: 0,
        origin,
        read: Read::Loading,
        goto: at,
        mark: at,
        opened: at.into_iter().collect(),
        groups: HashSet::new(),
        linked: HashMap::new(),
        drawn: HashMap::new(),
        live: false,
        notice: None,
    };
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
        landed(
            st,
            at,
            Err(Failed::Read(ReadError::NoAnswer)),
            &mut Tx::default(),
        );
    }
}

/// Reads the page on top again on the page's schedule, as the ticket page does.
pub(super) fn tick(st: &mut State) -> bool {
    match st.screens.last() {
        Some((at, Screen::Session(s))) if !matches!(&s.read, Read::Ready(l) if l.run.ended_at.is_some()) =>
        {
            let at = *at;
            refresh(st, at);
            true
        }
        _ => false,
    }
}

fn landed(st: &mut State, at: u64, answer: Result<Log, Failed>, tx: &mut Tx) {
    let linked = answer
        .as_ref()
        .map(|new| link(new, home::nav_now(st)))
        .unwrap_or_default();
    let Some(s) = find(st, at) else { return };
    match (answer, &mut s.read) {
        (Ok(new), Read::Ready(log)) => {
            let last = log.events.last().map_or(-1, |e| e.n);
            let reading = group::lone(log).filter(|n| s.opened.contains(n));
            log.events
                .extend(new.events.into_iter().filter(|e| e.n > last));
            // An open command that others joined stays in view, so their group is open.
            if let Some(id) = reading.and_then(|n| group::holding(log, n)) {
                s.groups.insert(id);
                group::hold(id, tx);
            }
            // A late answer from before the run ended does not take that back.
            if log.run.ended_at.is_none() || new.run.ended_at.is_some() {
                log.run = new.run;
            }
            s.linked.extend(linked);
            s.notice = None;
        }
        (Ok(log), _) => {
            if let Some(e) = s
                .goto
                .take()
                .and_then(|n| log.events.iter().find(|e| e.n == n))
            {
                tx.scroll_into_view(format!("event-{}", e.n));
                // One taller than the page shows from its line, not from its end.
                match e.kind.as_str() {
                    "told" => tx.scroll_into_view(format!("told-{}", e.n)),
                    "tool" => {
                        s.groups.extend(group::holding(&log, e.n));
                        tx.scroll_into_view(format!("command-{}", e.n));
                    }
                    _ => {}
                }
            }
            s.live = log.run.ended_at.is_none();
            s.linked = linked;
            s.read = Read::Ready(Box::new(log));
            s.notice = None;
        }
        // A read that fails after the run has ended has nothing left to fetch.
        (Err(_), Read::Ready(log)) if log.run.ended_at.is_some() => s.notice = None,
        (Err(e), Read::Ready(_)) => s.notice = Some(e),
        (Err(e), _) => s.read = Read::Failed(e),
    }
}

/// The messages and instructions of `log` with their references linked, as a post of the run's
/// ticket has them.
fn link(log: &Log, nav: Option<&Nav>) -> HashMap<i64, String> {
    let known = links::Known::of(nav, log.run.repo.as_deref(), None);
    let written = log
        .events
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "told" | "said"));
    written
        .map(|e| (e.n, links::link(&e.text, &known)))
        .collect()
}

/// Opens or folds the instructions or the command of event `n`, whose line stays where it is.
fn toggle(at: u64, n: i64) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |st: &mut State, tx: &mut Tx| {
        let Some(s) = find(st, at) else { return };
        if !s.opened.remove(&n) {
            s.opened.insert(n);
        }
        tx.keep_on_screen(format!("event-{n}"));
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
    let mut out = col()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .child(note(words, k));
    if signs {
        out = out.child(
            row().px(16.0).child(
                Button::new("Sign in")
                    .on_press(sign_in(s.at))
                    .build(k)
                    .key("session-sign-in"),
            ),
        );
    }
    out
}

pub(crate) fn view(s: &Session, k: &Kit, back: bool, device: &Device) -> El {
    let page = col()
        .key("session")
        .w_full()
        .h_full()
        .child(super::settings::head(
            &format!("Session {}", s.run),
            back,
            k,
        ));
    let log = match &s.read {
        Read::Ready(log) => log,
        Read::Loading => return page.child(note("Reading", k)),
        Read::Failed(f) => return page.child(notice(*f, s, "session-error", k)),
    };
    let mut body = col().w_full().px(16.0).pb(24.0).gap(12.0);
    if let Some(totals) = totals::line(log, (device.now)(), k) {
        body = body.child(totals);
    }
    body = body.child(facts(log, k));
    if let Some(f) = s.notice {
        body = body.child(notice(f, s, "session-notice", k));
    }
    if let Some(at) = log.run.pruned_at {
        let words = format!("Its events were deleted by age, {}.", super::when(at));
        body = body.child(
            text(words)
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap()
                .key("session-pruned"),
        );
    } else {
        // The last message so far, which the end's text often is again.
        let mut last = "";
        for item in group::items(&log.events) {
            match item {
                Item::One(e) => {
                    if e.kind == "said" {
                        last = e.text.trim();
                    }
                    body = body.child(event(s, e, last, k));
                }
                Item::Commands(g) => {
                    let open = match g.line(s, &log.run, (device.now)(), k) {
                        Some((line, open)) => {
                            body = body.child(line);
                            open
                        }
                        None => true,
                    };
                    if open {
                        body = body.children(g.commands.iter().map(|e| event(s, e, last, k)));
                    }
                }
            }
        }
    }
    // While it runs the list follows its end, as a thread's does, and its last events are followed
    // too; a run that had ended opens at its top.
    let scroll = if s.live {
        ScrollSpec::stick_bottom()
    } else {
        ScrollSpec::default()
    };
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
/// when it started and ended, how many events it holds, and the secrets removed; then its
/// selected and actual machines, when recorded.
fn facts(log: &Log, k: &Kit) -> El {
    let r = &log.run;
    let mut out = row()
        .key("session-facts")
        .w_full()
        .flex_wrap()
        .gap(6.0)
        .pt(4.0);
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
        out = out.child(
            text(home::name(role))
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        );
    }
    let mut words = Vec::new();
    let mut kind = r.kind.clone();
    if r.side.as_deref() == Some("review") && kind != "review" {
        kind.push_str(" review");
    }
    words.push(kind);
    let ran: Vec<String> = [&r.model, &r.harness]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    if !ran.is_empty() {
        words.push(ran.join(" on "));
    }
    if let Some(at) = r.started_at {
        words.push(format!("started {}", super::when(at)));
    }
    words.push(
        r.ended_at
            .map(|at| format!("ended {}", super::when(at)))
            // A run that waits to stop, or cannot be reached, is not said to be running.
            .unwrap_or_else(|| r.machines.state_word().unwrap_or("running").to_owned()),
    );
    words.push(format!(
        "{} event{}",
        r.events,
        if r.events == 1 { "" } else { "s" }
    ));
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
    .children(r.machines.recorded().then(|| {
        text(r.machines.full())
            .key("session-machines")
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .w_full()
    }))
}

fn number(meta: &Value, name: &str) -> Option<u64> {
    meta.get(name).and_then(Value::as_u64)
}

/// Text as a post draws it: `shown` is already linked.
fn drawn(shown: &str, id: String, k: &Kit) -> El {
    el().w_full().min_w(0.0).child(super::theme::select_tree(
        super::tables::build(links::drawn(shown), shown, super::code::Doc::new(id), k),
        k,
    ))
}

/// The first line of instructions that has words, without a heading's marks.
fn first_words(told: &str) -> &str {
    told.lines()
        .map(|l| l.trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

/// The line an event folds to, holding its time.
fn line(key: String, e: &Event, k: &Kit) -> El {
    let line = row().key(key).w_full().min_h(32.0).gap(8.0).center_y();
    match e.at {
        Some(at) => line.child(text(super::when(at)).font(k.ty.small).color(k.c.text_faint)),
        None => line,
    }
}

/// `line` as the button that opens and folds event `e`.
fn folds(line: El, label: String, s: &Session, e: &Event, open: bool) -> El {
    line.role("button")
        .label(label)
        .expanded(open)
        .focusable(true)
        .on_press(toggle(s.at, e.n))
}

fn arrow(open: bool, k: &Kit) -> El {
    crate::ui::icons::fold(open, k.ty.ui.size, k.c.text_faint)
}

/// The line instructions fold to: "Instructions" and their first words, a button that opens them.
fn fold(s: &Session, e: &Event, open: bool, k: &Kit) -> El {
    const NAME: &str = "Instructions";
    let first = first_words(&e.text);
    let label = if first.is_empty() {
        NAME.to_owned()
    } else {
        format!("{NAME}: {first}")
    };
    folds(line(format!("told-{}", e.n), e, k), label, s, e, open)
        .child(text(NAME).font(k.ty.ui_medium).color(k.c.text_base))
        .child(
            text(first.to_owned())
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .fit(k)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(arrow(open, k))
}

/// One event, with its time. `last` is the last message up to it.
fn event(s: &Session, e: &Event, last: &str, k: &Kit) -> El {
    let meta = &e.meta;
    let mut head = row().w_full().flex_wrap().gap(8.0);
    if let Some(at) = e.at {
        head = head.child(text(super::when(at)).font(k.ty.small).color(k.c.text_faint));
    }
    let name = |words: String| text(words).font(k.ty.ui_medium).color(k.c.text_base);
    let quiet = |words: String| text(words).font(k.ty.small).color(k.c.text_muted).wrap();
    let plain = |words: String| {
        text(words)
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap_anywhere()
    };
    let shown = s.linked.get(&e.n).map_or(e.text.as_str(), String::as_str);
    let mut out = col().key(format!("event-{}", e.n)).w_full().gap(4.0);
    match e.kind.as_str() {
        "told" => {
            let open = s.opened.contains(&e.n);
            out = out.child(fold(s, e, open, k));
            if open {
                out = out.child(drawn(shown, format!("run-{}-{}", s.run, e.n), k));
            }
        }
        "said" => {
            out = out
                .child(head)
                .child(drawn(shown, format!("run-{}-{}", s.run, e.n), k))
        }
        "tool" => out = out.child(command::view(s, e, s.opened.contains(&e.n), k)),
        "compacted" => {
            let mut words = "Context compacted".to_owned();
            if let (Some(before), Some(after)) = (number(meta, "before"), number(meta, "after")) {
                let (before, after) = (totals::grouped(before), totals::grouped(after));
                words += &format!(" · {before} tokens before, {after} after");
            }
            out = out.child(head.child(quiet(words).min_w(0.0)));
        }
        "end" => {
            let mut words = Vec::new();
            if let Some(status) = meta.get("status").and_then(Value::as_str) {
                words.push(status.to_owned());
            }
            match meta.get("limit") {
                Some(Value::String(limit)) if !limit.is_empty() => {
                    words.push(format!("stopped by {limit}"))
                }
                Some(Value::Bool(true)) => words.push("stopped by a limit".into()),
                _ => {}
            }
            if let Some(n) = number(meta, "retries").filter(|n| *n > 0) {
                words.push(format!("{n} {}", if n == 1 { "retry" } else { "retries" }));
            }
            head = head.child(name("Ended".into()));
            if !words.is_empty() {
                head = head.child(
                    text(words.join(" · "))
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .wrap()
                        .min_w(0.0),
                );
            }
            out = out.child(head);
            if !e.text.is_empty() && e.text.trim() != last {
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
    if s.mark == Some(e.n) {
        out = out.fill(k.c.bg_deep).radius(6.0).padding(8.0);
    }
    out
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Search's first page for `query`, and the session hits to add after its last page. Sessions
/// alone ask only the sessions' search; all kinds ask both (In and From narrow posts only), and a
/// sessions' search that fails leaves the threads and tickets as they are.
pub(super) fn found(
    f: &dyn Fetch,
    origin: &str,
    query: &Query,
) -> Result<(Page, Vec<Found>, Sessions), search::Failed> {
    match query.kind.as_deref() {
        Some("session") => {
            let results = hits(f, origin, &query.words).map_err(|e| match e {
                Failed::SignIn => search::Failed::SignIn,
                Failed::Read(r) => search::Failed::Read(r),
                Failed::Missing | Failed::Refused => search::Failed::Read(ReadError::NotYard),
            })?;
            Ok((
                Page {
                    results,
                    next_before: None,
                },
                Vec::new(),
                Sessions::Ok,
            ))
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
    if *e == Failed::SignIn {
        Sessions::SignIn
    } else {
        Sessions::Failed
    }
}

/// A session hit's row key.
pub(super) fn hit_key(h: &Hit) -> String {
    format!("result-s{}-{}", h.run, h.n)
}

/// A session hit's row (console-api.md, Search, "A session's row"): the ticket's id and title or
/// the role's name, the event's kind, when, and the snippet with the found words bold. A press
/// opens the run's page at the event.
pub(super) fn hit(h: &Hit, query: &[&str], selected: bool, k: &Kit, now: i64) -> El {
    let top = match (&h.ticket, &h.role) {
        (Some(t), _) => [Some(t.clone()), h.title.clone()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" "),
        (None, Some(role)) => home::name(role),
        (None, None) => format!("Session {}", h.run),
    };
    let (snippet, words) = h.marked(query);
    let spans: Vec<Span> = words
        .into_iter()
        .map(|r| Span {
            weight: Some(700.0),
            ..Span::new(r.start, r.end)
        })
        .collect();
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
                .child(
                    text(top)
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(crate::time::row(h.at, now, super::local))
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                ),
        )
        .child(
            text(format!("Session · {}", capital(&h.kind)))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        )
        .child(
            text(snippet)
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .spans(spans)
                .wrap_anywhere(),
        );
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
        .child(
            text("Sessions could not be searched")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap(),
        )
        .child(
            row().child(
                Button::new("Retry")
                    .on_press(again)
                    .build(k)
                    .key("search-sessions-retry"),
            ),
        )
}

/// Sessions' search wanted a reader: Sign in, then search again.
pub(super) fn search_sign_in(k: &Kit, again: fn(&mut State)) -> El {
    col()
        .key("search-sign-in")
        .px(16.0)
        .gap(8.0)
        .child(
            text("Sign in to search sessions")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap(),
        )
        .child(
            row().child(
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
            ),
        )
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
