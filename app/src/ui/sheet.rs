//! A role's sheet (console-api.md, "A role's sheet"), opened and shut by the name atop its Direct
//! page, and opened over a thread by the role's row among its subscribers: a head with its
//! picture, name and state in words; what it is doing now and waits on;
//! its machines (`sheet/machines.rs`); and four tabs, Today, Threads, To do and Lessons. On a wide window it opens in the rail under
//! an "About" bar. Read-only: the owner changes a lesson or a commitment by a note to the role,
//! written in the conversation.

use std::collections::HashSet;

use crate::ui::Fit as _;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::channel::Place;
use super::icons::{self, CLOSE};
use super::settings::{heading, note};
use super::thread::menu::RowThread;
use super::{Device, Screen, State, card, home, mark, text_size};
use crate::client::nav::Mark;
use crate::client::roles::{self, Role};
use crate::client::topics::{Page, Row};

mod machines;

pub(crate) struct Sheet {
    pub(crate) role: String,
    /// The address it was read from, which a thread opens on.
    origin: String,
    mark: Option<Mark>,
    picture: Option<String>,
    read: Read,
    /// The current refresh, so a slow answer cannot overwrite a newer one.
    reading: Option<u64>,
    tab: Tab,
    /// The keys of the rows a press has opened.
    opened: HashSet<String>,
    older: Older,
    older_loaded: usize,
    /// The machines it offers (`placement.rs`).
    pub(super) choices: super::placement::Choices,
}

enum Read {
    Loading,
    /// The sheet, and the threads with the owner unless that read failed.
    Ready(Box<Role>, Option<Page>),
    Failed,
}

/// The read "Show older" asks for.
#[derive(Clone, Copy, PartialEq)]
enum Older {
    Idle,
    Reading,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Today,
    Threads,
    ToDo,
    Lessons,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Today, Tab::Threads, Tab::ToDo, Tab::Lessons];

    fn name(self) -> &'static str {
        match self {
            Tab::Today => "Today",
            Tab::Threads => "Threads",
            Tab::ToDo => "To do",
            Tab::Lessons => "Lessons",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Tab::Today => "sheet-tab-today",
            Tab::Threads => "sheet-tab-threads",
            Tab::ToDo => "sheet-tab-todo",
            Tab::Lessons => "sheet-tab-lessons",
        }
    }

    /// How many the tab holds; none for threads that could not be read or were not counted.
    fn count(self, role: &Role, threads: Option<&Page>) -> Option<u64> {
        Some(match self {
            Tab::Today => today(role).count() as u64,
            Tab::Threads => return threads.and_then(|p| p.total),
            Tab::ToDo => (role.commitments.len() + role.repo_decisions.len()) as u64,
            Tab::Lessons => role.lessons.len() as u64,
        })
    }
}

impl Sheet {
    /// Whether its read carries machine fields; an older server's does not.
    pub(super) fn has_machines(&self) -> bool {
        matches!(&self.read, Read::Ready(role, _) if role.machines.is_some())
    }
}

#[cfg(test)]
pub(super) fn loaded(s: &Sheet) -> bool {
    matches!(s.read, Read::Ready(..))
}

/// Reads `role`'s sheet again.
pub(super) fn refresh(st: &mut State, role: &str) {
    if let Some(origin) = sheets(st, role).last().map(|s| s.origin.clone()) {
        read(st, origin, role.to_owned());
    }
}

/// The sheet of `role`, wherever it is in the stack.
fn sheets<'a>(st: &'a mut State, role: &'a str) -> impl Iterator<Item = &'a mut Sheet> {
    st.screens.iter_mut().filter_map(move |(_, s)| match s {
        Screen::Sheet(s) if s.role == role => Some(s),
        _ => None,
    })
}

/// The name atop `role`'s Direct page: opens its sheet, or shuts it when it is on top. With a
/// thread opened over it, the sheet comes back, as the shelf does.
pub(super) fn toggle(st: &mut State, role: &str) {
    let ours = |s: &Screen| matches!(s, Screen::Sheet(s) if s.role == role);
    // Another role's sheet, opened from the thread beside this page, closes first.
    if !ours(st.top()) {
        super::places::drop_sheet(st);
    }
    let open: Vec<&Screen> = st.open().collect();
    if open.iter().rev().take(2).any(|s| ours(s)) {
        return super::back(st);
    }
    self::open(st, role);
}

/// Escape shuts a sheet on top. Returns whether it did.
pub(super) fn escape(st: &mut State) -> bool {
    let on = matches!(st.top(), Screen::Sheet(_));
    if on {
        super::back(st);
    }
    on
}

/// Marks each open Direct page whose sheet is on top, so its name shows pressed.
pub(super) fn sync(st: &mut State) -> bool {
    let top = match st.top() {
        Screen::Sheet(s) => Some(s.role.clone()),
        _ => None,
    };
    let mut changed = false;
    for (_, s) in &mut st.screens {
        if let Screen::Channel(c) = s {
            let on = matches!((&top, &c.place), (Some(t), Place::Role(r)) if t == r);
            changed |= c.about_open != on;
            c.about_open = on;
        }
    }
    changed
}

/// A sheet the Direct page kept is on the stack again: a read that ended while it was kept
/// found no screen, so it is asked for again.
pub(super) fn revive(st: &mut State, role: &str) {
    let Some(s) = sheets(st, role).last() else {
        return;
    };
    if s.older == Older::Reading {
        s.older = Older::Idle;
    }
    if matches!(s.read, Read::Loading) || s.reading.is_some() {
        let origin = s.origin.clone();
        read(st, origin, role.to_owned());
    }
}

/// Opens `role`'s sheet and reads it and its threads with the owner.
pub(crate) fn open(st: &mut State, role: &str) {
    let Some((origin, sheet)) = build(st, role) else {
        return;
    };
    super::open_thread(st, sheet);
    read(st, origin, role.to_owned());
}

/// Opens `role`'s sheet over the thread on top, which Back shows again as it was. On a wide window
/// it stands in the thread's place (`nav::sheet_over_thread`).
pub(super) fn open_from_thread(st: &mut State, role: &str) {
    let ours = |s: &Screen| matches!(s, Screen::Sheet(s) if s.role == role);
    let there = st
        .nav
        .entries()
        .iter()
        .rev()
        .copied()
        .find(|id| ours(st.screen(*id)));
    super::places::conceal(st);
    if let Some(id) = there {
        // The sheet is under the thread: it is on the stack a second time, so it is the one
        // screen, on the tab it was left on.
        drop(st.nav.push_at(id, st.clock));
    } else if let Some((origin, sheet)) = build(st, role) {
        super::push(st, sheet);
        read(st, origin, role.to_owned());
    }
}

/// A new sheet of `role`, not read yet, and the address to read it from.
fn build(st: &mut State, role: &str) -> Option<(String, Screen)> {
    let origin = st.kept()?;
    let (mark, picture) = home::nav(st).map_or((None, None), |n| {
        (n.mark(role).cloned(), n.drawn(role).map(str::to_owned))
    });
    let sheet = Screen::Sheet(Sheet {
        role: role.to_owned(),
        origin: origin.clone(),
        mark,
        picture,
        read: Read::Loading,
        reading: None,
        tab: Tab::Today,
        opened: HashSet::new(),
        older: Older::Idle,
        older_loaded: 0,
        choices: Default::default(),
    });
    Some((origin, sheet))
}

/// Whether `row` of a role's list is its standing topic with the owner: rooted by `yardd`, with
/// no text, its note being hidden (console-api.md, `topics[].root_text`). The list says so by
/// itself, whether or not the Direct page's read has landed.
fn is_standing(row: &Row) -> bool {
    row.from.as_deref() == Some("yardd") && row.root_text.is_empty()
}

/// The standing topic's row is the role's own conversation, so it shows the role's Direct page
/// (app.md, Recent rows). From 900 points the press changes nothing with that page beside the
/// sheet; else it is a move to that place. Under 900 the page opens over the sheet, and Back
/// returns to the sheet: the page under the sheet if one is, still loading or not read as it may
/// be, else a new one.
fn open_direct_page(st: &mut State, role: &str) {
    let ours = |s: &Screen| matches!(s, Screen::Channel(c) if matches!(&c.place, Place::Role(r) if r == role));
    let place = Place::Role(role.to_owned());
    if st.width.get() >= super::WIDE {
        if ours(super::layout::main_screen(st)) {
            // A thread's sheet drawn over the page closes with its thread, so the page shows.
            super::uncover_main(st);
        } else {
            super::channel::open(st, place);
        }
        return;
    }
    let page = st
        .nav
        .entries()
        .iter()
        .copied()
        .find(|e| ours(st.screen(*e)));
    if let Some(page) = page {
        // The page is on the stack a second time, over the sheet, so it is the one screen with
        // its draft and its place in the list.
        drop(st.nav.push_at(page, st.clock));
    } else {
        super::channel::open_over(st, place.clone());
    }
    super::places::over(st, place);
}

/// Reads `name`'s sheet and its threads with the owner, for each sheet of it on the stack.
fn read(st: &mut State, origin: String, name: String) {
    let seq = super::report::week::fresh();
    let loaded = sheets(st, &name).last().map_or(0, |s| s.older_loaded);
    for s in sheets(st, &name) {
        s.reading = Some(seq);
    }
    super::run(
        st,
        move |f| {
            let sheet = roles::get(f, &origin, &name);
            let threads = (|| {
                let mut page = roles::threads(f, &origin, &name, None)?;
                for _ in 0..loaded {
                    let Some(before) = page.next_before else {
                        break;
                    };
                    let older = roles::threads(f, &origin, &name, Some(before))?;
                    for row in older.topics {
                        if !page.topics.iter().any(|held| held.id == row.id) {
                            page.topics.push(row);
                        }
                    }
                    page.next_before = older.next_before;
                }
                Ok::<_, crate::client::ReadError>(page)
            })()
            .ok();
            (name, sheet, threads)
        },
        move |st, (name, sheet, threads), _| {
            for s in sheets(st, &name) {
                if s.reading != Some(seq) {
                    continue;
                }
                s.reading = None;
                match &sheet {
                    Ok(role) => {
                        let next = if s.older == Older::Reading || s.older_loaded != loaded {
                            // Let an explicit older-page read finish against its current cursor.
                            match &s.read {
                                Read::Ready(_, old) => old.clone(),
                                _ => None,
                            }
                        } else {
                            threads.clone().or_else(|| match &s.read {
                                Read::Ready(_, old) => old.clone(),
                                _ => None,
                            })
                        };
                        s.read = Read::Ready(Box::new(role.clone()), next);
                    }
                    Err(_) if matches!(s.read, Read::Ready(_, _)) => {}
                    Err(_) => s.read = Read::Failed,
                }
            }
        },
    );
}

/// Refresh only the sheet actually drawn, without starting overlapping reads.
pub(super) fn tick(st: &mut State) -> bool {
    let next = match st.top() {
        Screen::Sheet(s) if s.reading.is_none() && s.older != Older::Reading => {
            Some((s.origin.clone(), s.role.clone()))
        }
        _ => None,
    };
    if let Some((origin, role)) = next {
        read(st, origin, role);
        true
    } else {
        false
    }
}

/// Reads the page of threads below those `role`'s sheet holds, and adds it to them.
fn older(st: &mut State, role: &str) {
    let Some(s) = sheets(st, role).last() else {
        return;
    };
    let Read::Ready(_, Some(page)) = &s.read else {
        return;
    };
    let (Some(before), false) = (page.next_before, s.older == Older::Reading) else {
        return;
    };
    s.older = Older::Reading;
    let (origin, name) = (s.origin.clone(), s.role.clone());
    super::run(
        st,
        move |f| {
            let page = roles::threads(f, &origin, &name, Some(before));
            (name, page)
        },
        move |st, (name, page), _| {
            for s in sheets(st, &name) {
                let Read::Ready(_, Some(held)) = &mut s.read else {
                    continue;
                };
                // A sheet opened again while the read was out holds another page.
                if held.next_before != Some(before) {
                    continue;
                }
                match &page {
                    Ok(page) => {
                        for t in &page.topics {
                            if !held.topics.iter().any(|h| h.id == t.id) {
                                held.topics.push(t.clone());
                            }
                        }
                        held.next_before = page.next_before;
                        held.total = page.total;
                        s.older_loaded += 1;
                        s.older = Older::Idle;
                    }
                    Err(_) => s.older = Older::Failed,
                }
            }
        },
    );
}

/// The state in words, as shown and as read aloud; none for a role with no state.
fn state_words(role: &Role, now: i64) -> Option<(String, String)> {
    let same = |w: String| Some((w.clone(), w));
    match role.state.as_deref()? {
        "working" => match role.running.iter().map(|r| r.started_at).min() {
            Some(at) => {
                let (short, full) = crate::time::span(at, now);
                Some((
                    format!("Working for {short}"),
                    format!("Working for {full}"),
                ))
            }
            None => same("Working".into()),
        },
        "idle" => same(match role.idle_since {
            Some(at) => format!("Idle since {}", since(at, now)),
            None => "Idle".into(),
        }),
        "stuck" => same(
            match role.cause.as_deref() {
                Some("failed") => "Stuck: its last job failed",
                Some("timeout") => "Stuck: its last job ran out of time",
                Some("waited") => "Stuck: a job has waited over 10 minutes",
                _ => "Stuck",
            }
            .into(),
        ),
        _ => None,
    }
}

/// `at` as the time alone when it is today, else with its day.
fn since(at: i64, now: i64) -> String {
    let (then, today) = (super::local(at), super::local(now));
    if (then.year, then.month, then.day) == (today.year, today.month, today.day) {
        format!("{:02}:{:02}", then.hour, then.minute)
    } else {
        super::when(at)
    }
}

/// A line under Now or Waiting on: its words, and what is said of it under them.
fn item(words: String, detail: Option<String>, k: &Kit) -> El {
    let mut out = col()
        .w_full()
        .px(16.0)
        .py(6.0)
        .gap(2.0)
        .child(text(words).font(k.ty.ui).color(k.c.text_base).wrap());
    if let Some(d) = detail {
        out = out.child(text(d).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    out
}

/// What the role is doing now: its running jobs, the earliest first, or with none the line it
/// set and when; then how many jobs are queued.
fn current(out: El, role: &Role, now: i64, k: &Kit) -> El {
    let mut out = out.child(heading("Now", k));
    let mut running: Vec<_> = role.running.iter().collect();
    running.sort_by_key(|r| r.started_at);
    if running.is_empty() {
        out = out.child(match &role.doing {
            Some(doing) => item(
                doing.clone(),
                role.since
                    .map(|at| format!("since {}", crate::time::ago(at, now))),
                k,
            ),
            None => note("Nothing running", k),
        });
    }
    out = out.children(
        running
            .into_iter()
            .map(|r| item(r.subject.clone(), None, k)),
    );
    if role.queued > 0 {
        out = out.child(
            text(format!("{} queued", role.queued))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .px(16.0)
                .py(4.0),
        );
    }
    out
}

/// A row of a tab: closed, the first line of its words and its one mark; a press opens the
/// rest.
struct Entry {
    key: String,
    words: String,
    mark: Option<String>,
    /// What opening adds under the words.
    detail: Vec<String>,
}

fn entry(s: &Sheet, e: Entry, k: &Kit) -> El {
    let open = s.opened.contains(&e.key);
    let first = e.words.lines().next().unwrap_or_default().to_owned();
    let label = match &e.mark {
        Some(mark) => format!("{first}, {mark}"),
        None => first.clone(),
    };
    let mark = e
        .mark
        .map(|m| text(m).font(k.ty.small).color(k.c.text_muted).wrap());
    let words = text(if open { e.words } else { first })
        .font(k.ty.ui)
        .color(k.c.text_base)
        .min_w(0.0);
    let (role, key) = (s.role.clone(), e.key.clone());
    let pressed = home::press_row(e.key, label, move |st: &mut State| {
        for s in sheets(st, &role) {
            if !s.opened.remove(&key) {
                s.opened.insert(key.clone());
            }
        }
    });
    // At a larger text size the mark goes under the words, which would lose their room to it.
    let stacked = text_size::larger_than_plain(k);
    let top = if stacked {
        col().w_full().gap(2.0).child(words.wrap()).children(mark)
    } else {
        let words = if open { words.wrap() } else { words.truncate() };
        let top = row()
            .w_full()
            .gap(10.0)
            .child(words.grow(1.0))
            .children(mark.map(|m| m.shrink_by(0.0)));
        // A closed row is one line, so its mark sits level with the words.
        if open { top } else { top.center_y() }
    };
    let mut inside = col().grow(1.0).min_w(0.0).gap(2.0).child(top);
    if open {
        inside = inside.children(
            e.detail
                .into_iter()
                .map(|d| text(d).font(k.ty.small).color(k.c.text_muted).wrap()),
        );
    }
    pressed.child(inside)
}

/// Today's decisions and alerts.
fn today(role: &Role) -> impl Iterator<Item = &roles::Post> {
    role.posts
        .iter()
        .filter(|p| p.kind == "decision" || p.kind == "alert")
}

fn today_entries(role: &Role, now: i64) -> Vec<Entry> {
    let mut posts: Vec<_> = today(role).collect();
    posts.sort_by_key(|p| std::cmp::Reverse(p.at));
    posts
        .into_iter()
        .map(|p| {
            let mut detail = Vec::new();
            let d = p.decision.as_ref();
            let mut who = Vec::new();
            if let Some(id) = d.and_then(|d| d.id.clone()) {
                who.push(id);
            }
            if let Some(by) = d.and_then(|d| d.ratified_by.as_deref()) {
                who.push(format!("ratified by {}", home::name(by)));
            }
            if !who.is_empty() {
                detail.push(who.join(" · "));
            }
            let kind = if p.kind == "alert" {
                "Alert"
            } else {
                "Decision"
            };
            Entry {
                key: format!("sheet-post-{}", p.id),
                words: p.lines.join("\n"),
                mark: Some(format!("{} · {kind}", since(p.at, now))),
                detail,
            }
        })
        .collect()
}

/// The commitments, then the repo decisions.
fn todo_entries(role: &Role, now: i64) -> Vec<Entry> {
    let commitments = role.commitments.iter().map(|c| {
        let mut detail = Vec::new();
        if c.repeat {
            let fires = if c.fires == 1 { "fire" } else { "fires" };
            detail.push(format!("{} {fires}, {} tokens", c.fires, c.tokens));
        }
        Entry {
            key: format!("sheet-commitment-{}", c.id),
            words: format!("{}: {}", c.trigger, c.text),
            mark: c
                .fired_at
                .map(|at| format!("fired {}", crate::time::ago(at, now))),
            detail,
        }
    });
    let decisions = role.repo_decisions.iter().map(|d| Entry {
        key: format!("sheet-decision-{}", d.id),
        words: d.text.clone(),
        mark: (d.state == "lapsed").then(|| "lapsed".to_owned()),
        detail: vec![format!("{} · {}", d.repo, d.doc)],
    });
    commitments.chain(decisions).collect()
}

/// The lessons, newest first.
fn lesson_entries(role: &Role) -> Vec<Entry> {
    let mut lessons: Vec<_> = role.lessons.iter().collect();
    lessons.sort_by_key(|l| std::cmp::Reverse(l.created_at));
    lessons
        .into_iter()
        .map(|l| Entry {
            key: format!("sheet-lesson-{}", l.id),
            words: l.text.clone(),
            mark: Some(l.kind.clone()),
            detail: vec![l.scope.join(", ")],
        })
        .collect()
}

/// The tabs with their counts, on one line that scrolls sideways when it does not fit.
fn tabs(s: &Sheet, role: &Role, threads: Option<&Page>, k: &Kit) -> El {
    let mut bar = row()
        .key("sheet-tabs")
        .w_full()
        .px(12.0)
        .pt(12.0)
        .pb(4.0)
        .gap(4.0)
        .scroll_x();
    for tab in Tab::ALL {
        let on = s.tab == tab;
        let count = tab.count(role, threads).map(|n| n.to_string());
        let label = match &count {
            Some(n) => format!("{} {n}", tab.name()),
            None => tab.name().to_owned(),
        };
        let name = s.role.clone();
        let mut pill = row()
            .key(tab.key())
            .shrink_by(0.0)
            .min_h(32.0)
            .px(10.0)
            .gap(6.0)
            .radius(16.0)
            .center_y()
            .fill(if on { k.c.bg_deep } else { k.c.bg_base })
            .role("tab")
            .label(label)
            .a11y_selected(on)
            .on_press(move |st: &mut State| {
                for s in sheets(st, &name) {
                    s.tab = tab;
                }
            })
            .child(
                text(tab.name())
                    .font(if on { k.ty.small_medium } else { k.ty.small })
                    .color(k.c.text_base),
            );
        if let Some(n) = count {
            pill = pill.child(text(n).font(k.ty.small).color(k.c.text_muted));
        }
        bar = bar.child(pill);
    }
    bar
}

/// The threads with the owner, newest last post first, and "Show older" while there are more.
fn threads_tab(out: El, s: &Sheet, threads: Option<&Page>, k: &Kit) -> El {
    let Some(page) = threads else {
        return out.child(note("Could not read it", k));
    };
    if page.topics.is_empty() {
        return out.child(note("No threads with you", k));
    }
    let stacked = text_size::larger_than_plain(k);
    let mut out = out.children(page.topics.iter().map(|t| {
        let (origin, id, title) = (s.origin.clone(), t.id, t.title.clone());
        let (role, standing) = (s.role.clone(), is_standing(t));
        let open = move |st: &mut State| {
            if standing {
                return open_direct_page(st, &role);
            }
            super::places::route(st, id, |st| {
                super::thread::open(st, origin.clone(), id, title.clone());
            });
        };
        let title = text(t.title.clone())
            .font(k.ty.ui)
            .color(k.c.text_base)
            .min_w(0.0);
        let at = text(super::when(t.last_at))
            .font(k.ty.small)
            .color(k.c.text_muted);
        let row = home::press_row(format!("sheet-thread-{}", t.id), t.title.clone(), open);
        // A row's menu as the Inbox's (app.md, A row in a list): none for a Direct conversation
        // itself, less for a thread inside one, the full menu otherwise (t-1517). `place` says
        // which: a thread split out of a conversation has the role's name there, and is its own.
        let row = match t.place.as_deref() {
            Some("Direct") => row,
            place => {
                let inside = place.is_some_and(|p| p.starts_with("Direct · "));
                let unread = t.last_id.filter(|_| t.unread);
                home::with_thread_menu(row, t.id, t.title.clone(), RowThread { inside, unread })
            }
        };
        if stacked {
            row.child(col().w_full().gap(2.0).child(title.wrap()).child(at.wrap()))
        } else {
            row.child(title.grow(1.0).truncate()).child(at)
        }
    }));
    if s.older == Older::Failed {
        out = out.child(note("Could not read older threads", k));
    }
    if page.next_before.is_some() {
        let role = s.role.clone();
        out = out.child(
            row().w_full().px(16.0).py(8.0).child(
                Button::new("Show older")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State| older(st, &role))
                    .build(k)
                    .key("sheet-older"),
            ),
        );
    }
    out
}

fn body(s: &Sheet, role: &Role, threads: Option<&Page>, now: i64, k: &Kit) -> El {
    let mut out = current(col().w_full().pb(16.0), role, now, k);
    if !role.waiting.is_empty() {
        out = out
            .child(heading("Waiting on", k))
            .children(role.waiting.iter().map(|w| item(w.clone(), None, k)));
    }
    out = machines::section(out, role, &s.choices, k);
    out = out.child(tabs(s, role, threads, k));
    let (entries, empty) = match s.tab {
        Tab::Threads => return threads_tab(out, s, threads, k),
        Tab::Today => (today_entries(role, now), "No decisions or alerts today"),
        Tab::ToDo => (todo_entries(role, now), "Nothing to do"),
        Tab::Lessons => {
            out = out.child(note(
                format!("{} changed this week", role.lessons_changed_7d),
                k,
            ));
            (lesson_entries(role), "No lessons yet")
        }
    };
    if entries.is_empty() {
        return out.child(note(empty, k));
    }
    out.children(entries.into_iter().map(|e| entry(s, e, k)))
}

/// The bar of the sheet in the rail: "About" and the close button.
fn about(device: &Device, k: &Kit) -> El {
    card::bar(device)
        .child(card::title("About", device, k).grow(1.0).min_w(0.0).fit(k))
        .child(
            icons::glyph(&CLOSE, "Close")
                .on_press(super::back)
                .build(k)
                .key("sheet-close"),
        )
}

/// The head: Back, the picture, then the name with the state under it.
fn head(s: &Sheet, back: bool, now: i64, k: &Kit) -> El {
    let mut bar = row()
        .w_full()
        .min_h(56.0)
        .px(16.0)
        .py(6.0)
        .gap(10.0)
        .center_y();
    if back {
        bar = bar.child(icons::back(k));
    }
    let mut who = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(home::name(&s.role))
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .fit(k),
    );
    // Under a display name, the id the role is addressed by (app.md, Role names).
    if super::display_names::shown(&s.role).is_some() {
        who = who.child(
            text(s.role.clone())
                .key("sheet-id")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    if let Read::Ready(role, _) = &s.read
        && let Some((shown, read)) = state_words(role, now)
    {
        who = who.child(
            text(shown)
                .key("sheet-state")
                .label(read)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    let picture = s.picture.as_deref();
    let drawn = mark::view(s.mark.as_ref(), picture, &s.role, 36.0, false, k);
    bar.child(crate::ui::image::face::button(
        drawn, &s.role, picture, 36.0,
    ))
    .child(who)
}

pub(crate) fn view(s: &Sheet, k: &Kit, back: bool, device: &Device) -> El {
    let now = (device.now)();
    let content = match &s.read {
        Read::Loading => col().w_full(),
        Read::Failed => note("Could not read it", k),
        Read::Ready(role, threads) => body(s, role, threads.as_ref(), now, k),
    };
    let list = col()
        .key("sheet-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(content);
    let out = col().key("sheet").w_full().h_full();
    if !card::on(device) {
        return out.child(head(s, back, now, k)).child(list);
    }
    out.child(about(device, k))
        .child(card::rule(device, k))
        .child(head(s, false, now, k))
        .child(card::follow(list, device))
}

/// What the tests wait on: the sheet on top has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::Sheet(s) if !matches!(s.read, Read::Loading))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod from_thread_tests;
