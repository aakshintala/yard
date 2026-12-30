//! The thread's rail (console-api.md, Screens, "The thread's rail" and "The thread's bar";
//! D-795-1): Waiting on you, Decisions, On the shelf, Tickets this thread made, Also mentioned,
//! and Continues and Continued in. Summary is not drawn. The questions come from the thread's
//! posts, the tickets from `refs[]`, and On the shelf from `shelf[]`: the items of the channel's
//! shelf that came from this thread, each opening its file, link or ticket.
//!
//! From 900 points the rail is a 360 point panel that drops under the thread's bar from its own
//! glyph there, and closes on the glyph, Escape or a press outside it (app.md, On the Mac). Under
//! 900 it is the first line of the thread's ⋯ menu, which opens the rail as a sheet.

use rune::{Cx, El, Icon, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{
    IconButton, IconButtonVariant, Kit, MenuItem, Popover, Sheet, SheetDetent, SheetState,
};

use super::{Read, Thread};
use crate::client::thread::{self as client, Ref};
use crate::ui::{Screen, State, WIDE, cards, icons};

/// The rail's glyph in the bar: a panel with its right column.
static PANEL: Icon = Icon::svg(
    "thread-panel",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><path d="M15 4v16"/></svg>"#,
);

/// A thread row's chevron.
static CHEVRON: Icon = Icon::svg(
    "rail-chevron",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 6 6 6-6 6"/></svg>"#,
);

/// A done ticket's tick.
static TICK: Icon = Icon::svg(
    "rail-tick",
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="m5 12 5 5 9-10"/></svg>"#,
);

/// The panel's width, and the most of the window's height it takes.
const WIDTH: f32 = 360.0;
const TALLEST: f32 = 0.72;
/// A row's glyph is this wide.
const GLYPH: f32 = 7.0;

/// Whether the rail is open, and for which thread; kept on [`State`].
#[derive(Default)]
pub(crate) struct Open {
    /// The thread whose panel is dropped under its bar, from 900 points.
    panel: Option<u64>,
    /// The thread's ⋯ sheet under 900 points, and whether it shows the rail.
    sheet: SheetState,
    details: bool,
    /// The "<n> done" row was opened in place.
    done: bool,
}

/// What a row shows, and what pressing it opens.
#[derive(Debug, Clone, PartialEq)]
enum Mark {
    Waiting,
    Open,
    Done,
    Thread,
    /// A shelf item, by its kind.
    File,
    Link,
    Ticket,
}

#[derive(Debug, Clone, PartialEq)]
enum Go {
    /// Scrolls the thread to its post.
    Post(u64),
    Ticket(String),
    Thread(u64, String),
    /// "<n> done": opens the done tickets in place.
    Fold,
    /// A file on the shelf, by its id: opens in the console's viewer.
    File(Box<crate::client::shelf::Item>),
    /// A link on the shelf: opens at its address.
    Link(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Line {
    mark: Mark,
    title: String,
    /// Bold under the title: a decision's option chosen.
    chosen: Option<String>,
    shown: Option<String>,
    go: Go,
}

/// The rail's sections, each named, in order; a section with nothing in it is left out.
pub(super) struct Rail {
    sections: Vec<(&'static str, Vec<Line>)>,
    /// How many items wait on the owner.
    pub(super) waiting: usize,
}

fn first_line(s: &str) -> String {
    s.trim().lines().next().unwrap_or("").trim().to_owned()
}

fn ticket(r: &Ref, mark: Mark) -> Line {
    Line {
        mark,
        title: r.title.clone(),
        chosen: None,
        shown: Some(r.shown.clone()),
        go: Go::Ticket(r.id.clone()),
    }
}

fn of_ref(r: &Ref) -> Line {
    let mark = match () {
        () if r.done() => Mark::Done,
        () if r.waits_on_owner => Mark::Waiting,
        () => Mark::Open,
    };
    ticket(r, mark)
}

/// A shelf item from this thread: "Pinned" at the right when pinned, and a ticket's id.
fn shelved(item: &crate::client::shelf::Item) -> Line {
    let (mark, go) = match item.kind.as_str() {
        "file" => (Mark::File, Go::File(Box::new(item.clone()))),
        "ticket" => (Mark::Ticket, Go::Ticket(item.reference.clone())),
        _ => (Mark::Link, Go::Link(item.reference.clone())),
    };
    let shown = match (item.pinned_by.is_some(), item.kind == "ticket") {
        (true, true) => Some(format!("Pinned · {}", item.reference)),
        (true, false) => Some("Pinned".to_owned()),
        (false, true) => Some(item.reference.clone()),
        (false, false) => None,
    };
    Line {
        mark,
        title: item.title(),
        chosen: None,
        shown,
        go,
    }
}

fn linked(l: &client::Linked) -> Line {
    Line {
        mark: Mark::Thread,
        title: l.title.clone(),
        chosen: None,
        shown: None,
        go: Go::Thread(l.id, l.title.clone()),
    }
}

impl Rail {
    /// The rail of `thread`; `done` when its "<n> done" row was opened.
    pub(super) fn of(thread: &client::Thread, done: bool) -> Rail {
        let posts = &thread.posts;
        let mut waiting = Vec::new();
        let mut decisions = Vec::new();
        for p in posts {
            let Some(q) = &p.question else { continue };
            match cards::answer_of(p, q, posts) {
                None if cards::waits_on_owner(thread, p) => waiting.push(Line {
                    mark: Mark::Waiting,
                    title: first_line(&p.text),
                    chosen: None,
                    shown: None,
                    go: Go::Post(p.id),
                }),
                None => {}
                Some(a) => decisions.push(Line {
                    mark: Mark::Thread,
                    title: first_line(&p.text),
                    chosen: Some(
                        a.opt
                            .map_or_else(|| first_line(&a.post.text), |o| o.label.clone()),
                    ),
                    shown: None,
                    go: Go::Post(p.id),
                }),
            }
        }
        let refs = &thread.refs;
        waiting.extend(
            refs.iter()
                .filter(|r| r.waits_on_owner)
                .map(|r| ticket(r, Mark::Waiting)),
        );
        let made: Vec<&Ref> = refs.iter().filter(|r| r.made_here).collect();
        let mut made_lines: Vec<Line> = made
            .iter()
            .filter(|r| !r.done())
            .map(|r| of_ref(r))
            .collect();
        let finished: Vec<&&Ref> = made.iter().filter(|r| r.done()).collect();
        if finished.len() >= 3 && !done {
            made_lines.push(Line {
                mark: Mark::Done,
                title: format!("{} done", finished.len()),
                chosen: None,
                shown: None,
                go: Go::Fold,
            });
        } else {
            made_lines.extend(finished.iter().map(|r| of_ref(r)));
        }
        let mentioned = refs.iter().filter(|r| !r.made_here).map(of_ref).collect();
        let mut continues: Vec<Line> = thread.continues.iter().map(linked).collect();
        continues.extend(thread.continued_in.iter().map(linked));
        let count = waiting.len();
        let sections = [
            ("Waiting on you", waiting),
            ("Decisions", decisions),
            ("On the shelf", thread.shelf.iter().map(shelved).collect()),
            ("Tickets this thread made", made_lines),
            ("Also mentioned", mentioned),
            ("Continues, Continued in", continues),
        ];
        Rail {
            sections: sections
                .into_iter()
                .filter(|(_, l)| !l.is_empty())
                .collect(),
            waiting: count,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }
}

/// "Thread details", stating how many items wait on the owner.
fn name(waiting: usize) -> String {
    match waiting {
        0 => "Thread details".to_owned(),
        n => format!("Thread details, {n} waiting on you"),
    }
}

/// The amber count beside the control, when anything waits on the owner.
fn count(waiting: usize, k: &Kit) -> Option<El> {
    (waiting > 0).then(|| {
        text(waiting.to_string())
            .font(k.ty.small_medium)
            .color(k.c.warning.fg)
            .a11y_hidden()
    })
}

/// The control in the thread's bar, from 900 points: the rail's glyph, before the ⋯. Nothing
/// when the rail would be empty, and under 900, where [`details_item`] is the ⋯'s first line.
pub(super) fn control(t: &Thread, thread: &client::Thread, wide: bool, k: &Kit) -> Option<El> {
    let rail = Rail::of(thread, false);
    if rail.is_empty() || !wide {
        return None;
    }
    let id = t.id;
    let open = t.rail_open;
    let button = IconButton::new(&PANEL)
        .variant(IconButtonVariant::Ghost)
        .side(44.0)
        .help("Thread details")
        .expanded(open)
        .on_press(move |st: &mut State| {
            // This screen's own state, not the id kept in `st.rail.panel`: Back leaves that behind.
            let shut = open;
            close(st);
            if !shut {
                st.rail.panel = Some(id);
                set_open(st, id, true);
            }
        })
        .build(k)
        .key("thread-rail")
        .label(name(rail.waiting));
    let trigger = row()
        .center_y()
        .gap(2.0)
        .child(button)
        .children(count(rail.waiting, k));
    Some(
        Popover::new("thread-rail-panel")
            .trigger(trigger)
            .open(open)
            .build_trigger(k),
    )
}

/// Whether `thread`'s rail holds anything for "Thread details" to show.
pub(super) fn has_details(thread: &client::Thread) -> bool {
    !Rail::of(thread, false).is_empty()
}

/// The first line of thread `id`'s ⋯ under 900 points, "Thread details" with the count of
/// "Waiting on you": nothing from 900, or when the rail would be empty.
pub(super) fn details_label(st: &State, id: u64) -> Option<String> {
    if st.width.get() >= WIDE {
        return None;
    }
    let open = st.nav.entries();
    let thread = st
        .conversation_screens()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id => match &t.read {
                Read::Ready(th) => Some(&**th),
                _ => None,
            },
            _ => None,
        })?;
    let rail = Rail::of(thread, false);
    (!rail.is_empty()).then(|| name(rail.waiting))
}

/// Opens thread `id`'s rail as a sheet, from the ⋯.
pub(super) fn open_details(st: &mut State, id: u64) {
    st.acts.thread.close();
    st.rail.details = true;
    st.rail.panel = Some(id);
    drop(st.rail.sheet.open_at(SheetDetent::Large));
}

/// Under 900 points, the first line of thread `id`'s ⋯ menu: "Thread details", which opens the
/// rail as a sheet. Nothing from 900, or when the rail would be empty.
pub(super) fn details_item(st: &State, id: u64) -> Option<MenuItem> {
    let label = details_label(st, id)?;
    Some(
        MenuItem::new(label)
            .key("thread-details")
            .on_select(move |st: &mut State| open_details(st, id)),
    )
}

/// Marks the thread screen `id` as showing its panel, so its glyph reads as expanded.
fn set_open(st: &mut State, id: u64, open: bool) {
    for (_, s) in st.conversation_screens_mut() {
        if let Screen::Thread(t) = s
            && t.id == id
        {
            t.rail_open = open;
        }
    }
}

/// Closes the panel and the sheet.
fn close(st: &mut State) {
    if let Some(id) = st.rail.panel.take() {
        set_open(st, id, false);
    }
    if st.rail.sheet.is_open() {
        drop(st.rail.sheet.close());
    }
    st.rail.details = false;
    st.rail.done = false;
}

/// Escape closes the panel; false when none is open.
pub(crate) fn escape(st: &mut State) -> bool {
    if st.rail.panel.is_none() || st.rail.sheet.is_open() {
        return false;
    }
    close(st);
    true
}

/// What a row does when pressed.
fn press(st: &mut State, id: u64, go: &Go, tx: &mut Tx) {
    if *go == Go::Fold {
        st.rail.done = true;
        return;
    }
    if matches!(go, Go::File(item) if item.file.as_ref().is_some_and(|f| f.removed || f.missing)) {
        return;
    }
    close(st);
    match go {
        Go::Post(post) => {
            if let Some(t) = super::find(st, id) {
                super::show(t, *post);
                tx.scroll_into_view(format!("post-{post}"));
            }
        }
        Go::Ticket(ticket) => crate::ui::ticket::open(st, ticket.clone()),
        Go::Thread(to, title) => {
            let origin = super::find(st, id).map(|t| t.origin.clone());
            if let Some(origin) = origin {
                super::open(st, origin, *to, title.clone());
            }
        }
        Go::File(file) => {
            if let Some(origin) = super::find(st, id).map(|t| t.origin.clone()) {
                crate::ui::shelf::open(st, &origin, file, tx);
            }
        }
        Go::Link(url) => crate::ui::links::press(st, url, tx),
        Go::Fold => {}
    }
}

/// A row: the glyph, the title that wraps, and the reference at the right.
fn line(id: u64, at: usize, l: &Line, k: &Kit) -> El {
    let glyph = match l.mark {
        Mark::Waiting => el()
            .w(GLYPH)
            .h(GLYPH)
            .radius(GLYPH / 2.0)
            .fill(k.c.warning.fg),
        Mark::Open => el()
            .w(GLYPH)
            .h(GLYPH)
            .radius(GLYPH / 2.0)
            .border(1.0, k.c.text_muted),
        Mark::Done => icon(&TICK, GLYPH + 3.0).color(k.c.success.fg),
        Mark::Thread => icon(&CHEVRON, GLYPH + 3.0).color(k.c.text_muted),
        Mark::File => icon(&icons::FILE, GLYPH + 3.0).color(k.c.text_muted),
        Mark::Link => icon(&icons::LINK, GLYPH + 3.0).color(k.c.text_muted),
        Mark::Ticket => icon(&icons::TICKETS, GLYPH + 3.0).color(k.c.text_muted),
    };
    let mut words = col().grow(1.0).min_w(0.0).child(
        text(l.title.clone())
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap(),
    );
    if let Some(c) = &l.chosen {
        words = words.child(
            text(c.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_strong)
                .wrap(),
        );
    }
    let mut out = row()
        .key(format!("rail-row-{at}"))
        .w_full()
        .min_h(32.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .role("button")
        .label(match &l.chosen {
            Some(c) => format!("{}, {c}", l.title),
            None => l.title.clone(),
        })
        .child(el().w(GLYPH + 3.0).center().child(glyph.a11y_hidden()))
        .child(words);
    if let Some(r) = &l.shown {
        out = out.child(text(r.clone()).font(k.ty.small).color(k.c.text_muted));
    }
    let go = l.go.clone();
    out.on_press(move |st: &mut State, tx: &mut Tx| press(st, id, &go, tx))
}

/// The rail's sections, as the panel and the sheet show them.
fn body(id: u64, rail: &Rail, k: &Kit) -> El {
    let mut out = col().key("rail-body").w_full().gap(12.0);
    let mut at = 0;
    for (head, lines) in &rail.sections {
        let mut section = col().w_full().child(
            text(*head)
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .wrap()
                .role("heading")
                .pb(2.0),
        );
        for l in lines {
            section = section.child(line(id, at, l, k));
            at += 1;
        }
        out = out.child(section);
    }
    out
}

/// The thread whose rail is open, and its read.
fn shown(st: &State) -> Option<(&Thread, &client::Thread)> {
    let id = st.rail.panel?;
    let open = st.nav.entries();
    st.conversation_screens()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id => match &t.read {
                Read::Ready(th) => Some((t, &**th)),
                _ => None,
            },
            _ => None,
        })
}

/// The panel under the bar from 900 points, or the ⋯ sheet under it.
pub(crate) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Some((t, thread)) = shown(st) else {
        return;
    };
    let rail = Rail::of(thread, st.rail.done);
    if st.width.get() >= WIDE {
        if !t.rail_open || rail.is_empty() {
            return;
        }
        let tallest = cx.window_size().1 * TALLEST;
        Popover::new("thread-rail-panel")
            .label(name(rail.waiting))
            .width(WIDTH)
            .open(true)
            .on_close(close)
            .child(
                col()
                    .key("rail-panel")
                    .w_full()
                    .max_h(tallest)
                    .scroll(ScrollSpec::default())
                    .child(body(t.id, &rail, k)),
            )
            .build_overlay(k, layer);
        return;
    }
    let id = t.id;
    let mut sheet = Sheet::new("thread-sheet", &st.rail.sheet)
        .label(if st.rail.details {
            "Thread details"
        } else {
            "Thread actions"
        })
        .bind(|st: &mut State| &mut st.rail.sheet)
        .on_close(close);
    sheet = if st.rail.details {
        sheet.title("Thread details").child(
            col()
                .w_full()
                .px(16.0)
                .scroll(ScrollSpec::default())
                .child(body(id, &rail, k)),
        )
    } else {
        let mut first = row()
            .key("thread-details")
            .w_full()
            .min_h(44.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .role("button")
            .label(name(rail.waiting))
            .on_press(|st: &mut State| {
                st.rail.details = true;
                drop(st.rail.sheet.set_detent(SheetDetent::Large));
            })
            .child(
                text("Thread details")
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .grow(1.0),
            );
        if let Some(c) = count(rail.waiting, k) {
            first = first.child(c);
        }
        sheet.child(first)
    };
    sheet.build(k, cx, layer);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::thread::tests::opened;
    use crate::ui_tests::{PHONE, WIDE, has, press, read, texts};

    /// Thread 30 as served, with a question to the owner still open, the thread it continues
    /// and the one it continues in, and a ticket of each kind in `refs[]`: parked on the
    /// owner, made here and open, three made here and done, and one named.
    fn served(fake: &Fake) {
        served_with(fake, 0);
    }

    /// `served`, with `filler` long posts ahead of the rest.
    fn served_with(fake: &Fake, filler: u64) {
        fake.serve("/api/topics/500", thread_500(filler).to_string());
    }

    fn thread_500(filler: u64) -> serde_json::Value {
        let mut thread: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/30").unwrap())
                .unwrap();
        thread["id"] = 500.into();
        thread["owes"] = serde_json::json!(["owner"]);
        let posts = thread["posts"].as_array_mut().unwrap();
        let mut ask = posts.iter().find(|p| p["id"] == 34).unwrap().clone();
        ask["id"] = 39.into();
        ask["to"] = "owner".into();
        ask["answered"] = serde_json::Value::Null;
        ask["text"] = "Keep the Mac's queue as a spare?\nIt costs one lane.".into();
        posts.push(ask);
        let mut long = posts
            .iter()
            .find(|p| p["question"].is_null())
            .unwrap()
            .clone();
        long["text"] = "Filler. ".repeat(60).into();
        for i in 0..filler {
            long["id"] = (1000 + i).into();
            posts.push(long.clone());
        }
        thread["continues"] = serde_json::json!({"id": 80, "title": "The box's first week"});
        thread["continued_in"] = serde_json::json!([{"id": 85, "title": "The third worker"}]);
        let r = |id: &str, title: &str, state: &str, made: bool, waits: bool, shown: &str| {
            serde_json::json!({"id": id, "title": title, "state": state, "made_here": made,
                "waits_on_owner": waits, "ref": shown})
        };
        thread["refs"] = serde_json::json!([
            r("t-9", "Pick the box's disk", "parked", true, true, "t-9"),
            r("t-11", "Move the socket", "done", true, false, "t-11"),
            r("t-10", "Add a box worker", "open", true, false, "t-10"),
            r("t-12", "Shorten the run path", "done", true, false, "t-12"),
            r("t-13", "Hold fiber merges", "done", true, false, "t-13"),
            r("t-14", "The socket test", "done", false, false, "#40"),
        ]);
        thread["shelf"] = serde_json::json!([
            {"id": 7, "kind": "link", "ref": "https://example.com/disks", "title": "Disk prices",
                "by": "owner", "at": 1796200000000_i64, "topic": 500,
                "pinned_by": "owner", "pinned_at": 1796200060000_i64},
            {"id": 4, "kind": "file", "ref": "2", "title": "queue.log", "by": "coder",
                "at": 1796210460000_i64, "topic": 500},
        ]);
        thread
    }

    /// The rows' labels, in order.
    fn rows(rt: &Runtime<State>) -> Vec<String> {
        let mut out = Vec::new();
        for at in 0.. {
            let key = format!("rail-row-{at}");
            let Some(l) = crate::ui_tests::on_screen(rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some(&key))
            else {
                break;
            };
            out.push(l.label.unwrap_or_default());
        }
        out
    }

    const HEADS: [&str; 6] = [
        "Waiting on you",
        "Decisions",
        "On the shelf",
        "Tickets this thread made",
        "Also mentioned",
        "Continues, Continued in",
    ];

    fn rows_shown(rt: &Runtime<State>) {
        let shown = texts(rt);
        for head in HEADS {
            assert!(shown.contains(&head.to_owned()), "{head}: {shown:?}");
        }
        assert!(
            !shown.contains(&"Summary".to_owned()),
            "Summary is not drawn"
        );
        assert!(
            shown.contains(&"Pinned".to_owned()),
            "a pinned item says so: {shown:?}"
        );
        assert!(
            shown.contains(&"#40".to_owned()),
            "a ref shows as sent: {shown:?}"
        );
        assert_eq!(
            rows(rt),
            [
                "Keep the Mac's queue as a spare?",
                "Pick the box's disk",
                "Move the queue now, or after the third box worker?, Move now with 2 workers",
                "Disk prices",
                "queue.log",
                // A parked ticket shows in Waiting on you and in its own section too.
                "Pick the box's disk",
                "Add a box worker",
                "3 done",
                "The socket test",
                "The box's first week",
                "The third worker",
            ]
        );
    }

    #[test]
    fn from_900_the_glyph_drops_the_rail_and_escape_a_press_outside_or_the_glyph_close_it() {
        let fake = Arc::new(Fake::console());
        served(&fake);
        let mut rt = opened(&fake, WIDE, 500);
        assert!(!has(&rt, "thread-actions"), "no ⋯ from 900");
        let glyph = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("thread-rail"));
        assert_eq!(
            glyph.and_then(|e| e.label).as_deref(),
            Some("Thread details, 2 waiting on you")
        );
        assert!(texts(&rt).contains(&"2".to_owned()), "the amber count");
        assert!(!has(&rt, "rail-panel"));

        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "rail-panel"));
        let [x, y, w, h] = crate::ui_tests::rect(&rt, "rail-panel");
        let bar = crate::ui_tests::rect(&rt, "thread-bar");
        assert!(
            w <= WIDTH && y >= bar[1] + bar[3] - 1.0,
            "under the bar, 360 wide: {:?}",
            [x, y, w, h]
        );
        assert!(h <= WIDE.1 * TALLEST + 0.5, "{h}");
        rows_shown(&rt);
        crate::ui_tests::compare(&mut rt, "thread-rail-mac");

        // "3 done" opens the done tickets in place.
        crate::ui_tests::tap(&mut rt, "rail-row-7");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "rail-panel"), "the fold opens in place");
        let made: Vec<String> = rows(&rt)[5..10].to_vec();
        assert_eq!(
            made,
            [
                "Pick the box's disk",
                "Add a box worker",
                "Move the socket",
                "Shorten the run path",
                "Hold fiber merges"
            ]
        );

        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "rail-panel"), "Escape closes it");
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))),
            "and leaves the thread"
        );

        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        assert!(
            rows(&rt).contains(&"3 done".to_owned()),
            "the fold is shut again"
        );
        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "rail-panel"), "the glyph closes it");

        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        rt.pointer_down(x - 40.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x - 40.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "rail-panel"), "a press outside closes it");

        // A ticket row opens the ticket, and closes the panel.
        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "rail-row-1");
        rt.frame(1.0 / 60.0);
        let ticket = read(&mut rt, |st| {
            st.open()
                .any(|s| matches!(s, Screen::Ticket(t) if t.id == "t-9"))
        });
        assert!(ticket, "t-9 opens");
        assert!(!has(&rt, "rail-panel"));
    }

    fn item(kind: &str, reference: &str, pinned: bool) -> crate::client::shelf::Item {
        crate::client::shelf::Item {
            id: 1,
            kind: kind.into(),
            reference: reference.into(),
            title: "T".into(),
            by: "owner".into(),
            at: 0,
            topic: Some(500),
            pinned_by: pinned.then(|| "owner".to_owned()),
            pinned_at: None,
            state: None,
            lane: None,
            file: None,
        }
    }

    #[test]
    fn shelf_rows_go_to_their_item_and_a_pinned_ticket_keeps_its_id() {
        assert_eq!(
            shelved(&item("file", "4", false)).go,
            Go::File(Box::new(item("file", "4", false)))
        );
        assert_eq!(
            shelved(&item("link", "https://e.test/", false)).go,
            Go::Link("https://e.test/".into())
        );
        assert_eq!(
            shelved(&item("ticket", "t-9", false)).go,
            Go::Ticket("t-9".into())
        );
        assert_eq!(
            shelved(&item("ticket", "t-9", false)).shown.as_deref(),
            Some("t-9")
        );
        assert_eq!(
            shelved(&item("ticket", "t-9", true)).shown.as_deref(),
            Some("Pinned · t-9")
        );
        assert_eq!(
            shelved(&item("file", "4", true)).shown.as_deref(),
            Some("Pinned")
        );
        assert_eq!(shelved(&item("file", "4", false)).shown, None);
    }

    #[test]
    fn pressing_a_shelf_file_row_or_link_row_opens_its_address() {
        for (title, address) in [
            ("Disk prices", "https://example.com/disks".to_owned()),
            (
                "queue.log",
                crate::client::files::viewer(crate::ui_tests::KEPT, 2),
            ),
        ] {
            let fake = Arc::new(Fake::console());
            served(&fake);
            let mut rt = opened(&fake, WIDE, 500);
            rt.click("thread-rail");
            rt.frame(1.0 / 60.0);
            let at = rows(&rt).iter().position(|l| l == title).expect(title);
            rt.click(&format!("rail-row-{at}"));
            assert_eq!(rt.take_url_requests(), [address], "{title}");
        }
    }

    /// Thread 500, long enough to scroll, with one file on its shelf.
    fn served_file(fake: &Fake, removed: bool, missing: bool) {
        let mut thread: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/30").unwrap())
                .unwrap();
        thread["id"] = 500.into();
        let posts = thread["posts"].as_array_mut().unwrap();
        let mut long = posts
            .iter()
            .find(|p| p["question"].is_null())
            .unwrap()
            .clone();
        long["text"] = "Filler. ".repeat(60).into();
        for i in 0..30 {
            long["id"] = (1000 + i).into();
            posts.push(long.clone());
        }
        thread["shelf"] = serde_json::json!([{"id": 4, "kind": "file", "ref": "7", "title": "wide.png",
            "by": "owner", "at": 0, "topic": 500, "file": {"name": "wide.png", "kind": "png",
            "size": 3000, "width": 1600, "height": 800, "removed": removed, "missing": missing}}]);
        fake.serve("/api/topics/500", thread.to_string());
    }

    #[test]
    fn a_shelf_image_opens_and_back_returns_to_the_thread_where_it_was_scrolled() {
        let fake = Arc::new(Fake::console());
        served_file(&fake, false, false);
        let mut rt = opened(&fake, WIDE, 500);
        let settle = |rt: &mut Runtime<State>| {
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
        };
        let offset = |rt: &Runtime<State>| {
            rt.scroll_offset_f64("thread-posts")
                .expect("the thread scrolls")
                .1
        };
        settle(&mut rt);
        let foot = offset(&rt);
        let [x, y, w, h] = crate::ui_tests::rect(&rt, "thread-posts");
        rt.wheel(x + w / 2.0, y + h / 2.0, 400.0);
        settle(&mut rt);
        rt.click("thread-rail");
        rt.frame(1.0 / 60.0);
        let at = offset(&rt);
        assert!(
            at > 100.0 && at < foot - 100.0,
            "away from both ends: {at} of {foot}"
        );
        let row = rows(&rt).iter().position(|l| l == "wide.png").unwrap();
        rt.click(&format!("rail-row-{row}"));
        crate::ui_tests::until(&mut rt, |st| matches!(st.top(), Screen::Image(_)));
        assert!(rt.take_url_requests().is_empty());
        settle(&mut rt);
        rt.update(|st, _| crate::ui::back(st));
        crate::ui_tests::until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
        settle(&mut rt);
        let now = offset(&rt);
        assert!((now - at).abs() < 1.0, "where it was: {now}, not {at}");
    }

    #[test]
    fn a_removed_or_missing_shelf_file_says_so_and_a_press_leaves_the_rail_open() {
        for (removed, says) in [
            (true, "wide.png was removed"),
            (false, "wide.png is missing"),
        ] {
            let fake = Arc::new(Fake::console());
            served_file(&fake, removed, !removed);
            let mut rt = opened(&fake, WIDE, 500);
            rt.click("thread-rail");
            rt.frame(1.0 / 60.0);
            assert!(
                texts(&rt).contains(&says.to_owned()),
                "{says}: {:?}",
                texts(&rt)
            );
            let row = rows(&rt).iter().position(|l| l == says).expect(says);
            rt.click(&format!("rail-row-{row}"));
            rt.frame(1.0 / 60.0);
            assert!(has(&rt, "rail-panel"), "{says}: the rail stays open");
            assert!(
                read(&mut rt, |st| matches!(st.top(), Screen::Thread(_))),
                "{says}"
            );
            assert!(rt.take_url_requests().is_empty(), "{says}");
        }
    }

    #[test]
    fn pressing_a_shelf_ticket_row_opens_the_ticket() {
        let fake = Arc::new(Fake::console());
        let mut thread: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/30").unwrap())
                .unwrap();
        thread["id"] = 500.into();
        thread["shelf"] = serde_json::json!([
            {"id": 9, "kind": "ticket", "ref": "t-44", "title": "Shelved ticket", "by": "owner",
                "at": 1796200000000_i64, "topic": 500, "state": "open"},
        ]);
        fake.serve("/api/topics/500", thread.to_string());
        let mut rt = opened(&fake, WIDE, 500);
        rt.click("thread-rail");
        rt.frame(1.0 / 60.0);
        let at = rows(&rt)
            .iter()
            .position(|l| l == "Shelved ticket")
            .expect("the shelf row");
        rt.click(&format!("rail-row-{at}"));
        crate::ui_tests::until(&mut rt, |st| {
            st.open()
                .any(|s| matches!(s, Screen::Ticket(t) if t.id == "t-44"))
        });
    }

    #[test]
    fn under_900_the_first_line_of_the_actions_sheet_opens_the_rail() {
        let fake = Arc::new(Fake::console());
        served(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        assert!(!has(&rt, "thread-rail"), "no panel glyph under 900");
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        let line = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("thread-details"));
        assert_eq!(
            line.and_then(|e| e.label).as_deref(),
            Some("Thread details, 2 waiting on you")
        );
        assert!(!has(&rt, "rail-body"), "the rail waits for its line");

        crate::ui_tests::tap(&mut rt, "thread-details");
        rt.frame(1.0 / 60.0);
        rows_shown(&rt);
        crate::ui_tests::compare(&mut rt, "thread-rail-iphone");

        // A thread row opens that thread, and the sheet closes.
        crate::ui_tests::tap(&mut rt, "rail-row-10");
        crate::ui_tests::until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 85),
        );
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "rail-body"), "the sheet closed");
        assert!(!read(&mut rt, |st| st.rail.sheet.is_open()));
    }

    #[test]
    fn a_question_row_scrolls_to_its_post() {
        let fake = Arc::new(Fake::console());
        // Long posts after the question push it above the window: the thread opens at its end.
        served_with(&fake, 30);
        let mut rt = opened(&fake, WIDE, 500);
        let [_, y, _, h] = crate::ui_tests::rect(&rt, "post-34");
        assert!(
            y < 0.0 || y + h > WIDE.1,
            "the question starts out of view: y {y}, h {h}"
        );
        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "rail-row-2");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "rail-panel"));
        assert!(has(&rt, "post-34"), "the question is drawn");
        let [_, y, _, h] = crate::ui_tests::rect(&rt, "post-34");
        assert!(
            y >= 0.0 && y + h <= WIDE.1,
            "the question is in view: y {y}, h {h}"
        );
    }

    #[test]
    fn after_back_the_same_thread_opens_its_rail_on_the_first_press() {
        let fake = Arc::new(Fake::console());
        served(&fake);
        let mut rt = opened(&fake, WIDE, 500);
        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "rail-panel"));
        rt.update(|st, _| crate::ui::back(st));
        rt.frame(1.0 / 60.0);
        rt.update(|st, _| {
            super::super::open(st, crate::ui_tests::KEPT.into(), 500, "Opened".into())
        });
        // Wait for the reopened thread's read too: the rail's control is drawn only once it lands.
        crate::ui_tests::until(&mut rt, |st| {
            matches!(st.top(), Screen::Thread(t)
                if t.id == 500 && matches!(t.read, Read::Ready(_)) && t.idle())
        });
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "thread-rail");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "rail-panel"), "one press opens it");
    }

    #[test]
    fn a_question_closed_with_a_note_does_not_wait_on_the_owner() {
        let mut thread: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/30").unwrap())
                .unwrap();
        thread["id"] = 500.into();
        thread["state"] = "closed".into();
        thread["owes"] = serde_json::json!([]);
        thread["resolution"] = "Closed by the owner with a note".into();
        thread["refs"] = serde_json::json!([]);
        let posts = thread["posts"].as_array_mut().unwrap();
        let ask = posts.iter_mut().find(|p| p["id"] == 34).unwrap();
        ask["to"] = "owner".into();
        ask["answered"] = serde_json::Value::Null;
        let thread: client::Thread = serde_json::from_value(thread).unwrap();
        assert_eq!(Rail::of(&thread, false).waiting, 0);
    }

    /// Thread 500 with nothing for its rail but `asks` unanswered questions to the owner, each
    /// with later posts after it.
    fn asked(state: &str, resolution: Option<&str>, asks: u64) -> serde_json::Value {
        let mut thread: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/30").unwrap())
                .unwrap();
        thread["id"] = 500.into();
        thread["state"] = state.into();
        thread["owes"] = serde_json::json!(if state == "open" {
            vec!["owner"]
        } else {
            vec![]
        });
        thread["resolution"] = resolution.into();
        for none in ["refs", "shelf", "continues", "continued_in"] {
            thread.as_object_mut().unwrap().remove(none);
        }
        let posts = thread["posts"].as_array_mut().unwrap();
        let ask = posts.iter_mut().find(|p| p["id"] == 34).unwrap();
        ask["to"] = "owner".into();
        ask["answered"] = serde_json::Value::Null;
        let ask = ask.clone();
        for i in 1..asks {
            let mut more = ask.clone();
            more["id"] = (1000 + i).into();
            posts.push(more);
        }
        thread
    }

    #[test]
    fn a_question_settled_without_an_answer_shows_no_count_and_no_control() {
        for resolution in [
            "Closed by the owner with a note",
            "Dismissed by the owner",
            "Withdrawn by surveyor: no longer needed",
        ] {
            for size in [WIDE, PHONE] {
                let fake = Arc::new(Fake::console());
                fake.serve(
                    "/api/topics/500",
                    asked("closed", Some(resolution), 1).to_string(),
                );
                let mut rt = opened(&fake, size, 500);
                assert!(!has(&rt, "thread-rail"), "{resolution} {size:?}");
                if size == PHONE {
                    crate::ui_tests::tap(&mut rt, "thread-more");
                    rt.frame(1.0 / 60.0);
                    assert!(!has(&rt, "thread-details"), "{resolution}");
                }
            }
        }
    }

    #[test]
    fn every_unanswered_question_in_a_thread_that_owes_the_owner_is_listed() {
        let thread: client::Thread = serde_json::from_value(asked("open", None, 2)).unwrap();
        assert_eq!(Rail::of(&thread, false).waiting, 2);
    }

    #[test]
    fn close_with_note_updates_the_open_thread_s_count_and_list_on_its_next_read() {
        const QUESTION: &str = "Keep the Mac's queue as a spare?";
        let label = |rt: &Runtime<State>, key: &str| {
            let found = crate::ui_tests::on_screen(rt)
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key));
            found.and_then(|e| e.label).unwrap_or_default()
        };
        for size in [WIDE, PHONE] {
            let fake = Arc::new(Fake::console());
            served(&fake);
            let mut closed = thread_500(0);
            closed["state"] = "resolved".into();
            closed["owes"] = serde_json::json!([]);
            closed["resolution"] = "Closed by the owner with a note".into();
            fake.after_write(
                "POST /api/questions/39/close",
                "/api/topics/500",
                closed.to_string(),
            );
            let mut rt = opened(&fake, size, 500);
            crate::ui_tests::click(&mut rt, "add-note-39");
            rt.frame(1.0 / 60.0);
            crate::ui_tests::click(&mut rt, "note-39");
            press(&mut rt, Key::Text("No".into()));
            // The read after the close waits, so the count and list are up when it lands.
            fake.hold_reads("/api/topics/500");
            crate::ui_tests::click(&mut rt, "close-note-39");
            crate::ui_tests::until(&mut rt, |_| fake.blocked() > 0);

            let (control, open) = if size == WIDE {
                ("thread-rail", "thread-rail")
            } else {
                ("thread-details", "thread-more")
            };
            crate::ui_tests::tap(&mut rt, open);
            rt.frame(1.0 / 60.0);
            assert_eq!(
                label(&rt, control),
                "Thread details, 2 waiting on you",
                "{size:?}"
            );
            if size == WIDE {
                assert!(rows(&rt).contains(&QUESTION.to_owned()), "{:?}", rows(&rt));
            }

            fake.release_reads();
            crate::ui_tests::until(
                &mut rt,
                |st| matches!(st.top(), Screen::Thread(t) if t.id == 500 && !t.reading && t.idle()),
            );
            rt.frame(1.0 / 60.0);
            assert_eq!(
                label(&rt, control),
                "Thread details, 1 waiting on you",
                "{size:?}"
            );
            if size == WIDE {
                assert!(texts(&rt).contains(&"1".to_owned()), "the amber count");
            } else {
                crate::ui_tests::tap(&mut rt, "thread-details");
                rt.frame(1.0 / 60.0);
            }
            let listed = rows(&rt);
            assert!(
                !listed.contains(&QUESTION.to_owned()),
                "{size:?}: {listed:?}"
            );
            assert_eq!(listed[0], "Pick the box's disk", "{size:?}");
        }
    }

    #[test]
    fn a_thread_with_nothing_for_its_rail_has_no_control_at_either_width() {
        let fake = Arc::new(Fake::console());
        let bare = serde_json::json!({"id": 501, "title": "T", "state": "open", "posts": []});
        fake.serve("/api/topics/501", bare.to_string());
        for size in [WIDE, PHONE] {
            let rt = opened(&fake, size, 501);
            assert!(
                !has(&rt, "thread-rail") && !has(&rt, "thread-actions"),
                "{size:?}"
            );
        }
    }
}
