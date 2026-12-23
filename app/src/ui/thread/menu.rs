//! A thread's ⋯ (console-api.md, Screens, The thread's bar, row "⋯"): Rename, Move, Summarise
//! and Unsubscribe, from the thread's bar or a long press or right click on a thread's row in a
//! list. A menu on the Mac and a sheet on iPhone (app.md). Threads never close: there is no Mark
//! done, Reopen, Mute or Close.

use std::cell::RefCell;
use std::collections::HashSet;

use rune::{Cx, El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, Sheet, SheetDetent, SheetState, TextField};
use serde_json::{Value, json};

use crate::client::picture::WriteError;
use crate::client::thread as client;
use crate::ui::post_actions::sheet_row;
use crate::ui::{Screen, State, attach, home, icons};

/// The longest title, in bytes.
const TITLE_MAX: usize = 120;

/// What the ⋯ menu holds open.
#[derive(Default)]
pub struct ThreadMenu {
    /// The thread the menu is open for, its title, and where a long press opened it.
    open: Option<(u64, String, Option<[f32; 2]>)>,
    /// The iPhone's sheet for it.
    sheet: SheetState,
    /// The thread being renamed, and the field.
    renaming: Option<u64>,
    title: TextEdit,
    /// The thread being moved.
    moving: Option<u64>,
    /// Set when a list row opened the menu: whether the row's thread is inside a Direct
    /// conversation, decided from the row's data, so the menu holds no Thread details and does not
    /// change when the thread is read (D-1517-1).
    row: Option<bool>,
    /// The threads whose summary is shown under the bar.
    summary: HashSet<u64>,
}

impl ThreadMenu {
    /// Closes the menu.
    pub(super) fn close(&mut self) {
        self.open = None;
        if self.sheet.is_open() {
            drop(self.sheet.close());
        }
    }
}

thread_local! {
    /// The threads whose summary is shown, for the bar's view, which gets no state.
    static SUMMARIES: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

/// Keeps what the views draw of the summaries for this frame.
pub(in crate::ui) fn show(st: &State) {
    SUMMARIES.with(|s| s.borrow_mut().clone_from(&st.acts.thread.summary));
}

/// Opens the menu, as a sheet on iPhone.
fn open(st: &mut State, id: u64, title: String, point: Option<[f32; 2]>) {
    st.acts.thread.open = Some((id, title, point));
    st.acts.thread.row = None;
    if st.device.phone {
        drop(st.acts.thread.sheet.open_at(SheetDetent::Medium));
    }
}

/// The ⋯ button for the thread's bar.
pub(in crate::ui) fn trigger(id: u64, title: String, k: &Kit) -> El {
    let button = icons::glyph(&icons::MORE, "Thread actions")
        .on_press(move |st: &mut State| open(st, id, title.clone(), None))
        .build(k)
        .key("thread-more");
    Menu::new("thread-menu")
        .trigger(button)
        .open(false)
        .build_trigger(k)
}

/// Opens the menu for thread `id` at `point`: a long press or a right click on its row in a list.
/// `in_conversation` is the row's own data: a thread inside a Direct conversation offers Move alone.
pub(in crate::ui) fn open_row_at(
    st: &mut State,
    id: u64,
    title: String,
    point: [f32; 2],
    in_conversation: bool,
) {
    open(st, id, title, Some(point));
    st.acts.thread.row = Some(in_conversation);
}

/// The thread `id`'s read, when it is open and read.
fn ready(st: &State, id: u64) -> Option<&client::Thread> {
    let open = st.nav.entries();
    st.screens.iter().filter(|(i, _)| open.contains(i)).find_map(|(_, s)| match s {
        Screen::Thread(t) if t.id == id => match &t.read {
            super::Read::Ready(th) => Some(&**th),
            _ => None,
        },
        _ => None,
    })
}

/// Whether thread `id` is a message's thread inside a Direct conversation. Its title, summary and
/// subscription are the conversation's, so its menu offers none of them (D-998-1).
fn in_conversation(st: &State, id: u64) -> bool {
    ready(st, id).is_some_and(|th| th.direct_in.is_some())
}

/// What Summarise reads: "Hide summary" while the summary is shown.
fn summary_label(st: &State, id: u64) -> &'static str {
    if st.acts.thread.summary.contains(&id) { "Hide summary" } else { "Summarise" }
}

fn start_rename(st: &mut State, tx: &mut Tx, id: u64, title: &str) {
    let t = &mut st.acts.thread;
    t.close();
    t.renaming = Some(id);
    t.title = TextEdit::default();
    t.title.text = title.to_owned();
    t.title.anchor = t.title.text.len();
    t.title.focus = t.title.text.len();
    tx.focus("thread-title", true);
}

fn start_move(st: &mut State, id: u64) {
    st.acts.thread.close();
    st.acts.thread.moving = Some(id);
}

/// Summarise: with the summary shown it hides it. Else the summary is shown, and asked for first
/// when none covers the thread's newest post (console-api.md, "The thread's bar").
fn summarise(st: &mut State, id: u64) {
    st.acts.thread.close();
    if st.acts.thread.summary.remove(&id) {
        return;
    }
    match ready(st, id) {
        Some(th) if th.summary_current() => {
            st.acts.thread.summary.insert(id);
        }
        _ => send(st, id, "summary", json!({}), "Summary asked for", After::Summary),
    }
}

fn unsubscribe(st: &mut State, id: u64) {
    st.acts.thread.close();
    send(st, id, "unsubscribe", json!({}), "Unsubscribed", After::Nothing);
}

/// The menu and its dialogs, over the window.
pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let m = &st.acts.thread;
    if let Some((id, title, point)) = &m.open {
        let (id, title) = (*id, title.clone());
        if st.device.phone {
            actions_sheet(st, id, title, k, cx, layer);
        } else {
            let mut menu = Menu::new("thread-menu")
                .open(true)
                .min_width(180.0)
                .on_close(|st: &mut State| st.acts.thread.open = None);
            if let Some([x, y]) = point {
                menu = menu.at(*x, *y);
            }
            if let Some(details) = super::rail::details_item(st, id).filter(|_| m.row.is_none()) {
                menu = menu.item(details);
            }
            let whole = !m.row.unwrap_or_else(|| in_conversation(st, id));
            if whole {
                menu = menu.item(MenuItem::new("Rename").key("thread-rename").on_select_tx(
                    move |st: &mut State, tx: &mut Tx| start_rename(st, tx, id, &title),
                ));
            }
            menu = menu.item(
                MenuItem::new("Move")
                    .key("thread-move")
                    .on_select(move |st: &mut State| start_move(st, id)),
            );
            if whole {
                menu = menu
                    .item(
                        MenuItem::new(summary_label(st, id))
                            .key("thread-summarise")
                            .on_select(move |st: &mut State| summarise(st, id)),
                    )
                    .item(
                        MenuItem::new("Unsubscribe")
                            .key("thread-unsubscribe")
                            .on_select(move |st: &mut State| unsubscribe(st, id)),
                    );
            }
            menu.build_overlay(k, layer);
        }
    }
    if let Some(id) = m.renaming {
        rename(st, id, k, layer);
    }
    if let Some(id) = m.moving {
        move_to(st, id, k, layer);
    }
}

/// The iPhone's sheet: "Thread details" when the rail holds something, then the four actions.
fn actions_sheet(st: &State, id: u64, title: String, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let mut rows = col().w_full();
    if let Some(label) = super::rail::details_label(st, id).filter(|_| st.acts.thread.row.is_none()) {
        rows = rows.child(sheet_row("thread-details", &label, k, move |st, _| {
            super::rail::open_details(st, id)
        }));
    }
    let whole = !st.acts.thread.row.unwrap_or_else(|| in_conversation(st, id));
    if whole {
        rows = rows.child(sheet_row("thread-rename", "Rename", k, move |st, tx| {
            start_rename(st, tx, id, &title)
        }));
    }
    rows = rows.child(sheet_row("thread-move", "Move", k, move |st, _| start_move(st, id)));
    if whole {
        rows = rows
            .child(sheet_row("thread-summarise", summary_label(st, id), k, move |st, _| {
                summarise(st, id)
            }))
            .child(sheet_row("thread-unsubscribe", "Unsubscribe", k, move |st, _| {
                unsubscribe(st, id)
            }));
    }
    Sheet::new("thread-actions-sheet", &st.acts.thread.sheet)
        .label("Thread actions")
        .bind(|st: &mut State| &mut st.acts.thread.sheet)
        .on_close(|st: &mut State| st.acts.thread.close())
        .child(rows)
        .build(k, cx, layer);
}

/// The summary under the bar while it is shown: its text and when it was made, "Summarising…"
/// until a job has made one, or why it failed.
pub(super) fn summary_block(id: u64, thread: &client::Thread, k: &Kit) -> Option<El> {
    if !SUMMARIES.with(|s| s.borrow().contains(&id)) {
        return None;
    }
    let sum = &thread.summary;
    let (line, note) = match (&sum.text, &sum.error) {
        (Some(words), _) => (
            words.clone(),
            sum.at.map(|at| format!("Summary as of {}", crate::ui::when(at))),
        ),
        (None, Some(why)) => (why.clone(), None),
        (None, None) => ("Summarising…".to_owned(), None),
    };
    let mut block = col()
        .key("thread-summary")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .child(text(line).font(k.ty.ui).color(k.c.text_base));
    if let Some(note) = note {
        block = block.child(text(note).font(k.ty.small).color(k.c.text_muted));
    }
    Some(block)
}

/// Whether `title` can be a thread's: not empty, one line, at most 120 bytes.
pub fn fits(title: &str) -> bool {
    let title = title.trim();
    !title.is_empty() && title.len() <= TITLE_MAX && !title.contains('\n')
}

fn rename(st: &State, id: u64, k: &Kit, layer: &mut Vec<El>) {
    let ok = fits(&st.acts.thread.title.text);
    let body = col()
        .w_full()
        .gap(12.0)
        .child(
            TextField::new("Title", &st.acts.thread.title)
                .selection_color(crate::ui::theme::selection(k))
                .on_edit(|st: &mut State| &mut st.acts.thread.title)
                .build(k)
                .key("thread-title"),
        )
        .child(
            row().gap(8.0).child(
                Button::new("Rename")
                    .disabled(!ok)
                    .on_press(move |st: &mut State| {
                        let title = st.acts.thread.title.text.trim().to_owned();
                        st.acts.thread.renaming = None;
                        let after = After::Title(title.clone());
                        send(st, id, "title", json!({ "title": title }), "Renamed", after);
                    })
                    .build(k)
                    .key("thread-rename-save"),
            ),
        );
    Dialog::new("thread-rename-dialog", "Rename thread")
        .open(true)
        .width(360.0)
        .fit()
        .child(body)
        .on_close(|st: &mut State| st.acts.thread.renaming = None)
        .build(k, layer);
}

/// Every open screen of thread `id` shows `title`.
fn retitle(st: &mut State, id: u64, title: &str) {
    for (_, s) in &mut st.screens {
        if let Screen::Thread(t) = s
            && t.id == id
        {
            t.title = title.to_owned();
        }
    }
}

fn move_to(st: &State, id: u64, k: &Kit, layer: &mut Vec<El>) {
    let mut places = vec![("General".to_owned(), json!({ "general": true }))];
    if let Some(nav) = home::nav_now(st) {
        for w in &nav.works {
            places.push((format!("#{}", w.slug), json!({ "work": w.slug })));
        }
    }
    let mut list = col().key("thread-move-list").w_full().gap(2.0);
    for (i, (shown, body)) in places.into_iter().enumerate() {
        list = list.child(
            Button::new(shown)
                .variant(ButtonVariant::Ghost)
                .on_press(move |st: &mut State| {
                    st.acts.thread.moving = None;
                    send(st, id, "place", body.clone(), "Moved", After::Nothing);
                })
                .build(k)
                .key(format!("thread-move-{i}"))
                .w_full(),
        );
    }
    Dialog::new("thread-move-dialog", "Move thread")
        .open(true)
        .width(320.0)
        .fit()
        .child(col().child(list).scroll(rune::ScrollSpec::default()).w_full().max_h(360.0))
        .on_close(|st: &mut State| st.acts.thread.moving = None)
        .build(k, layer);
}

/// What a write changes once the console has taken it: nothing is drawn before then, so a write
/// that fails or is cancelled at sign-in leaves everything as it was.
#[derive(Clone)]
enum After {
    Nothing,
    /// The thread's title, shown on every screen of it.
    Title(String),
    /// The summary is shown, and the thread read again for it.
    Summary,
}

/// Sends `POST /api/topics/{id}/{what}` with `body`; `done` is the line shown once it lands.
fn send(st: &mut State, id: u64, what: &'static str, body: Value, done: &'static str, after: After) {
    let Some(origin) = st.kept() else { return };
    // With no handle (a `--snap` run) nothing is sent and nothing changes.
    let _ = crate::ui::run(
        st,
        {
            let body = body.clone();
            move |fetch| client::act(fetch, &origin, id, what, &body)
        },
        move |st, answer, tx| match answer {
            Ok(_) => {
                match &after {
                    After::Nothing => {}
                    After::Title(title) => retitle(st, id, title),
                    After::Summary => {
                        st.acts.thread.summary.insert(id);
                        super::refresh(st, id);
                    }
                }
                attach::notice(st, done.to_owned(), tx);
                crate::ui::home::refresh(st);
            }
            Err(WriteError::SignIn) => crate::ui::signin::refused(
                st,
                Box::new(move |st, ok| {
                    if ok {
                        send(st, id, what, body, done, after);
                    }
                }),
            ),
            Err(e) => attach::notice(st, e.line(), tx),
        },
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::{Value, json};

    use super::fits;
    use crate::fixtures::Fake;
    use crate::ui::thread::tests::opened;
    use crate::ui::{Screen, State};
    use crate::ui_tests::{PHONE, WIDE, has, read, rect, texts};

    #[test]
    fn a_title_is_one_line_not_empty_and_at_most_120_bytes() {
        assert!(fits("A new name"));
        assert!(!fits("  "));
        assert!(!fits("two\nlines"));
        assert!(fits(&"a".repeat(120)));
        assert!(!fits(&"a".repeat(121)));
    }

    /// The body of the write to `/api/topics/90/{what}`, once it is out.
    fn wrote(rt: &mut Runtime<State>, fake: &Fake, what: &str) -> Value {
        let tail = format!("/api/topics/90/{what}");
        for _ in 0..600 {
            if let Some((_, _, body)) = fake.written().into_iter().find(|(_, u, _)| u.ends_with(&tail)) {
                return serde_json::from_slice(&body).unwrap();
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("no write to {tail}: {:?}", fake.written());
    }

    fn pick(rt: &mut Runtime<State>, item: &str) {
        crate::ui_tests::tap(rt, "thread-more");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(rt, item);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn the_threads_menu_holds_rename_move_summarise_and_unsubscribe_and_never_closes() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for item in ["Rename", "Move", "Summarise", "Unsubscribe"] {
            assert!(shown.iter().any(|t| t == item), "no {item}: {shown:?}");
        }
        // The finder's own Close is not the thread's: only the bar, the menu and the posts count.
        for gone in ["Mark done", "Reopen", "Mute", "Unmute", "Done"] {
            assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
        }
        let named: Vec<String> = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("thread-")))
            .filter_map(|e| e.accessible_name)
            .collect();
        assert!(!named.iter().any(|n| n == "Close" || n == "Mark done"), "{named:?}");
    }

    #[test]
    fn rename_writes_the_title_and_shows_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-rename");
        assert!(has(&rt, "thread-title"));
        rt.update(|st, _| st.acts.thread.title.text = "Touch ID prompt".into());
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "thread-rename-save");
        assert_eq!(wrote(&mut rt, &fake, "title"), json!({"title": "Touch ID prompt"}));
    }

    #[test]
    fn rename_refuses_an_empty_title() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-rename");
        rt.update(|st, _| st.acts.thread.title.text = " ".into());
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "thread-rename-save");
        rt.frame(1.0 / 60.0);
        let titles: Vec<_> = fake.written().into_iter().filter(|(_, url, _)| url.ends_with("/title")).collect();
        assert!(titles.is_empty(), "{titles:?}");
    }

    #[test]
    fn move_writes_the_place() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-move");
        crate::ui_tests::tap(&mut rt, "thread-move-0");
        assert_eq!(wrote(&mut rt, &fake, "place"), json!({"general": true}));
    }

    #[test]
    fn summarise_and_unsubscribe_write() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-summarise");
        assert_eq!(wrote(&mut rt, &fake, "summary"), json!({}));
        pick(&mut rt, "thread-unsubscribe");
        assert_eq!(wrote(&mut rt, &fake, "unsubscribe"), json!({}));
    }

    /// Thread 90 as a message's thread in a Direct conversation, the conversation's topic 80.
    fn in_a_conversation(fake: &Fake) {
        let mut body: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
        body["direct_in"] = json!(80);
        fake.serve("/api/topics/90", body.to_string());
    }

    #[test]
    fn a_message_thread_in_a_direct_conversation_offers_move_and_not_the_conversations_own_actions() {
        for device in [WIDE, PHONE] {
            let fake = Arc::new(Fake::console());
            in_a_conversation(&fake);
            let mut rt = opened(&fake, device, 90);
            crate::ui_tests::tap(&mut rt, "thread-more");
            rt.frame(1.0 / 60.0);
            let shown = texts(&rt);
            assert!(shown.iter().any(|t| t == "Move"), "no Move: {shown:?}");
            for gone in ["Rename", "Summarise", "Unsubscribe"] {
                assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
            }
            for key in ["thread-rename", "thread-summarise", "thread-unsubscribe"] {
                assert!(!has(&rt, key), "{key}");
            }
        }
    }

    /// Thread 90 with a summary made up to post `upto` (its newest post is 91).
    fn summarised(fake: &Fake, upto: u64) {
        let mut body: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
        body["summary"] = json!({"text": "Short summary", "upto": upto, "at": 1_796_209_900_000_i64,
            "pending": false, "error": null});
        fake.serve("/api/topics/90", body.to_string());
    }

    fn summaries(fake: &Fake) -> usize {
        fake.written().into_iter().filter(|(_, u, _)| u.ends_with("/summary")).count()
    }

    fn title(rt: &mut Runtime<State>) -> String {
        read(rt, |st| {
            st.screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Thread(t) => Some(t.title.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        })
    }

    #[test]
    fn summarise_with_a_summary_that_covers_the_newest_post_shows_it_without_asking_and_hides_it() {
        let fake = Arc::new(Fake::console());
        summarised(&fake, 91);
        let mut rt = opened(&fake, WIDE, 90);
        assert!(!has(&rt, "thread-summary"));
        pick(&mut rt, "thread-summarise");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(summaries(&fake), 0, "{:?}", fake.written());
        assert!(has(&rt, "thread-summary"));
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "Short summary"), "{shown:?}");
        assert!(shown.iter().any(|t| t.starts_with("Summary as of ")), "{shown:?}");
        // The item now hides it.
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).iter().any(|t| t == "Hide summary"));
        crate::ui_tests::tap(&mut rt, "thread-summarise");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-summary"));
        assert_eq!(summaries(&fake), 0);
    }

    /// console-api.md, "A card": the header's line is under the 52-point header, so a summary
    /// shown under the bar sits below the line and not between the header and it.
    #[test]
    fn a_shown_summary_sits_under_the_headers_line_not_above_it() {
        let fake = Arc::new(Fake::console());
        summarised(&fake, 91);
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-summarise");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "thread-summary"));
        let (card, bar) = (rect(&rt, "side-card"), rect(&rt, "thread-bar"));
        let (rule, summary) = (rect(&rt, "side-rule"), rect(&rt, "thread-summary"));
        assert_eq!(rule[1], bar[1] + bar[3], "the line is right under the header: {rule:?} {bar:?}");
        assert_eq!(rule[1] - card[1], 52.0, "the header is 52 tall");
        assert!(summary[1] >= rule[1] + rule[3], "the summary is under the line: {summary:?} {rule:?}");
    }

    #[test]
    fn summarise_with_a_summary_behind_the_newest_post_asks_for_a_new_one() {
        let fake = Arc::new(Fake::console());
        summarised(&fake, 90);
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-summarise");
        assert_eq!(wrote(&mut rt, &fake, "summary"), json!({}));
    }

    #[test]
    fn a_rename_the_console_refuses_leaves_the_title_as_it_was() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(500, r#"{"error":"no"}"#);
        let mut rt = opened(&fake, WIDE, 90);
        let before = title(&mut rt);
        pick(&mut rt, "thread-rename");
        rt.update(|st, _| st.acts.thread.title.text = "Touch ID prompt".into());
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "thread-rename-save");
        wrote(&mut rt, &fake, "title");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(title(&mut rt), before);
    }

    #[test]
    fn a_rename_the_console_takes_shows_the_title() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-rename");
        rt.update(|st, _| st.acts.thread.title.text = "Touch ID prompt".into());
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "thread-rename-save");
        for _ in 0..600 {
            if title(&mut rt) == "Touch ID prompt" {
                return;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("title: {}", title(&mut rt));
    }

    #[test]
    fn on_the_iphone_the_threads_menu_is_a_sheet_of_rows() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 90);
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        let keys: Vec<String> = crate::ui_tests::on_screen(&rt).into_iter().filter_map(|e| e.key).collect();
        assert!(keys.iter().any(|k| k.contains("sheet")), "{keys:?}");
        for k in ["thread-rename", "thread-move", "thread-summarise", "thread-unsubscribe"] {
            assert!(has(&rt, k), "no {k}");
        }
        crate::ui_tests::tap(&mut rt, "thread-unsubscribe");
        assert_eq!(wrote(&mut rt, &fake, "unsubscribe"), json!({}));
    }
}
