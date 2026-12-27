//! A thread's ⋯ (console-api.md, Screens, The thread's bar, row "⋯"): Mark unread or Mark read,
//! Rename, Move, Summarise and Subscribe or Unsubscribe (whichever the owner's follow of the thread
//! is), from the thread's bar or a long press or right click on a thread's row in a list. A menu on the Mac and a sheet
//! on iPhone (app.md). Threads never close: there is no Mark done, Reopen, Mute or Close.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use rune::{Cx, El, TextEdit, Tx, col, el, row, text};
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
pub(crate) struct ThreadMenu {
    /// The thread the menu is open for, its title, and where a long press opened it.
    open: Option<(u64, String, Option<[f32; 2]>)>,
    /// The iPhone's sheet for it.
    sheet: SheetState,
    /// The thread being renamed, and the field.
    renaming: Option<u64>,
    title: TextEdit,
    /// The thread being moved.
    moving: Option<u64>,
    /// Set when a list row opened the menu: what the row's data says of its thread.
    row: Option<RowThread>,
    /// The threads whose summary is shown under the bar.
    summary: HashSet<u64>,
    /// The owner's follow of each thread the menu read itself, for a menu opened where no thread
    /// screen holds its read (a row in a list). Absent until that read lands.
    follow: HashMap<u64, Follow>,
    /// The token of the menu's latest read of each thread that is still in flight. A read whose
    /// token is no longer here is stale and does not land (see [`read_follow`]).
    asked: HashMap<u64, u64>,
    /// How many follow writes the console has taken for each thread, and the state the last one
    /// set (see [`written`] and [`as_written`]).
    written: HashMap<u64, (u64, bool)>,
}

/// What a list row's own data says of its thread, which its menu goes by before any read.
#[derive(Clone, Copy)]
pub(in crate::ui) struct RowThread {
    /// It is inside a Direct conversation, so the menu holds no Thread details and offers
    /// neither Rename, Summarise nor Subscribe (D-1517-1).
    pub(crate) inside: bool,
    /// When the row is unread, its newest post: the menu says Mark read, which sends it.
    pub(crate) unread: Option<u64>,
}

/// Hands each read of the menu its own token, so the newest read of a thread is the one that lands.
static READS: AtomicU64 = AtomicU64::new(0);

/// What the menu knows of a thread from its read: whether the owner follows it (`owner` is among
/// its subscribers), whether it is a message's thread inside a Direct conversation and, when it
/// holds the owner's unread mark, its newest post.
#[derive(Clone, Copy)]
struct Follow {
    subscribed: bool,
    direct: bool,
    marked: Option<u64>,
}

impl Follow {
    fn of(th: &client::Thread) -> Follow {
        Follow {
            subscribed: th.members.iter().any(|m| m == "owner"),
            direct: th.direct_in.is_some(),
            marked: th.posts.last().filter(|_| th.marked).map(|p| p.id),
        }
    }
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
    /// Whether the window, not the thread's own column, is 900 points or wider, likewise.
    static WIDE_WINDOW: Cell<bool> = const { Cell::new(false) };
}

/// Keeps what the views draw of the summaries for this frame.
pub(in crate::ui) fn show(st: &State) {
    SUMMARIES.with(|s| s.borrow_mut().clone_from(&st.acts.thread.summary));
}

/// Keeps the window's width for the bar's ⋯, as this frame's layout reads it.
pub(in crate::ui) fn window(width: f32) {
    WIDE_WINDOW.set(width >= crate::ui::WIDE);
}

/// Opens the menu, as a sheet on iPhone. With no thread screen holding its read, the thread is
/// read for the menu's Subscribe or Unsubscribe.
fn open(st: &mut State, id: u64, title: String, point: Option<[f32; 2]>) {
    st.acts.thread.open = Some((id, title, point));
    st.acts.thread.row = None;
    if st.device.phone {
        drop(st.acts.thread.sheet.open_at(SheetDetent::Medium));
    }
    if ready(st, id).is_none() {
        read_follow(st, id);
    }
}

/// Reads thread `id` for the menu. A read that fails leaves the follow unknown. Each read takes a
/// token, and only the latest one for the thread may land: an older read answered after a later
/// open, or after an accepted follow write (`set_followed`), would undo what the menu now knows.
fn read_follow(st: &mut State, id: u64) {
    st.acts.thread.follow.remove(&id);
    let Some(origin) = st.kept() else { return };
    let token = READS.fetch_add(1, Ordering::Relaxed);
    st.acts.thread.asked.insert(id, token);
    let _ = crate::ui::run(
        st,
        move |fetch| client::get(fetch, &origin, id),
        move |st, answer, _tx| {
            if st.acts.thread.asked.get(&id) != Some(&token) {
                return;
            }
            st.acts.thread.asked.remove(&id);
            if let Ok(th) = answer {
                st.acts.thread.follow.insert(id, Follow::of(&th));
            }
        },
    );
}

/// The ⋯ button for the thread's bar. None until the thread is read, since only the read says
/// whether it is a standing topic, and none when its menu would be empty: a standing topic's
/// holds, in a window under 900 points only, the subscribers and Details when the rail holds
/// something.
pub(in crate::ui) fn trigger(
    id: u64,
    title: String,
    thread: Option<&client::Thread>,
    k: &Kit,
) -> Option<El> {
    let th = thread?;
    let empty = th.members.is_empty() && !super::rail::has_details(th);
    if standing(th) && (WIDE_WINDOW.get() || empty) {
        return None;
    }
    let button = icons::glyph(&icons::MORE, "Thread actions")
        .on_press(move |st: &mut State| open(st, id, title.clone(), None))
        .build(k)
        .key("thread-more");
    Some(Menu::new("thread-menu").trigger(button).open(false).build_trigger(k))
}

/// Opens the menu for thread `id` at `point`: a long press or a right click on its row in a list.
pub(in crate::ui) fn open_row_at(
    st: &mut State,
    id: u64,
    title: String,
    point: [f32; 2],
    row: RowThread,
) {
    open(st, id, title, Some(point));
    st.acts.thread.row = Some(row);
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

/// What the menu knows of thread `id`: its open read when one is ready, else the menu's own read.
/// `None` while neither has landed.
fn known(st: &State, id: u64) -> Option<Follow> {
    match ready(st, id) {
        Some(th) => Some(Follow::of(th)),
        None => st.acts.thread.follow.get(&id).copied(),
    }
}

/// Whether thread `id` is a message's thread inside a Direct conversation. Its title, summary and
/// subscription are the conversation's, so its menu offers none of them (D-998-1). Until a read
/// says so, it is not known to be one, and the menu offers them.
fn in_conversation(st: &State, id: u64) -> bool {
    known(st, id).is_some_and(|f| f.direct)
}

/// Whether the open menu's thread `id` is inside a Direct conversation: a row's own data says so
/// before anything loads (D-1517-1), and a read says so where the row did not.
fn inside(st: &State, id: u64) -> bool {
    st.acts.thread.row.is_some_and(|r| r.inside) || in_conversation(st, id)
}

/// The post Mark read sends when the menu's thread is unread, or `None`, where it offers Mark
/// unread. A row that is unread says by its own data. A row can be older than a mark made on
/// another device, so otherwise the thread's read says: the open screen's, else the menu's own.
/// The thread was read by opening it, so on an open screen only a mark made since is unread.
fn unread(st: &State, id: u64) -> Option<u64> {
    let row = st.acts.thread.row;
    if let Some(post) = row.and_then(|r| r.unread) {
        return Some(post);
    }
    let open = st.nav.entries();
    let screen = st.screens.iter().filter(|(i, _)| open.contains(i)).find_map(|(_, s)| match s {
        Screen::Thread(t) if t.id == id => match &t.read {
            super::Read::Ready(th) => Some((t.opening_mark, th)),
            _ => None,
        },
        _ => None,
    });
    match screen {
        Some((opening, th)) if th.marked && th.mark > opening => th.posts.last().map(|p| p.id),
        Some(_) => None,
        None => row.and_then(|_| st.acts.thread.follow.get(&id)?.marked),
    }
}

/// Mark unread. The thread's own screen, when it is on top, is being left: it tells no read from
/// here on, and closes once the console takes the mark (`After::Unread`).
pub(in crate::ui) fn mark_unread(st: &mut State, id: u64) {
    st.acts.thread.close();
    if let Screen::Thread(t) = st.top_mut()
        && t.id == id
    {
        t.left = true;
    }
    send(st, id, "unread", json!({}), "Marked unread", After::Unread);
}

/// Mark read: the thread's newest post is seen, with no `mark`, which clears the owner's.
fn mark_read(st: &mut State, id: u64, post: u64) {
    st.acts.thread.close();
    send(st, id, "seen", json!({ "post": post }), "Marked read", After::Read);
}

/// Mark read from a channel's row or a Direct message, which may not know the thread's newest
/// post (a Direct fold): the thread is then read for it.
pub(in crate::ui) fn mark_read_listed(st: &mut State, id: u64, post: Option<u64>) {
    if let Some(post) = post {
        return mark_read(st, id, post);
    }
    let Some(origin) = st.kept() else { return };
    let _ = crate::ui::run(
        st,
        move |fetch| client::get(fetch, &origin, id),
        move |st, answer, tx| match answer.ok().and_then(|th| th.posts.last().map(|p| p.id)) {
            Some(post) => mark_read(st, id, post),
            None => attach::notice(st, "Could not read the thread", tx),
        },
    );
}

/// A Mark unread that was not taken: the screen reads as before.
fn stayed(st: &mut State, id: u64) {
    for (_, s) in &mut st.screens {
        if let Screen::Thread(t) = s
            && t.id == id
        {
            t.left = false;
        }
    }
}

/// Whether `th` is a role's standing topic itself, the Direct conversation. `yardd`
/// refuses to move it, and the rest would act on the whole conversation, so Details is the only
/// action in its menu (D-1480-1).
fn standing(th: &client::Thread) -> bool {
    th.direct_role.is_some() && th.direct_in.is_none() && !th.direct_split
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

/// Subscribes the owner to thread `id`, or unsubscribes. The label changes once the console takes
/// the write (`After::Follow`).
fn set_follow(st: &mut State, id: u64, on: bool) {
    st.acts.thread.close();
    if on {
        send(st, id, "subscribe", json!({}), "Subscribed", After::Follow(true));
    } else {
        send(st, id, "unsubscribe", json!({}), "Unsubscribed", After::Follow(false));
    }
}

/// The menu's row for the owner's follow: Unsubscribe when the owner follows the thread, Subscribe
/// when not. Until the thread's read says which, it reads Unsubscribe and is disabled.
fn follow_item(known: Option<Follow>, id: u64) -> MenuItem {
    match known {
        Some(f) if f.subscribed => MenuItem::new("Unsubscribe")
            .key("thread-unsubscribe")
            .on_select(move |st: &mut State| set_follow(st, id, false)),
        Some(_) => MenuItem::new("Subscribe")
            .key("thread-subscribe")
            .on_select(move |st: &mut State| set_follow(st, id, true)),
        None => MenuItem::new("Unsubscribe").key("thread-unsubscribe").aria_disabled(true),
    }
}

/// The iPhone sheet's row for the owner's follow, as [`follow_item`]; disabled rows take no press.
fn follow_row(known: Option<Follow>, id: u64, k: &Kit) -> El {
    match known {
        Some(f) if f.subscribed => sheet_row("thread-unsubscribe", "Unsubscribe", k, move |st, _| {
            set_follow(st, id, false)
        }),
        Some(_) => sheet_row("thread-subscribe", "Subscribe", k, move |st, _| set_follow(st, id, true)),
        None => row()
            .key("thread-unsubscribe")
            .w_full()
            .min_h(44.0)
            .px(16.0)
            .center_y()
            .role("button")
            .label("Unsubscribe")
            .disabled(true)
            .child(text("Unsubscribe").font(k.ty.ui).color(k.c.text_muted)),
    }
}

/// The menu and its dialogs, over the window.
pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let m = &st.acts.thread;
    if let Some((id, title, point)) = &m.open {
        let (id, title) = (*id, title.clone());
        if st.device.phone {
            actions_sheet(st, id, title, point.is_none(), k, cx, layer);
        } else {
            let mut menu = Menu::new("thread-menu")
                .open(true)
                .min_width(180.0)
                .on_close(|st: &mut State| st.acts.thread.open = None);
            if let Some([x, y]) = point {
                menu = menu.at(*x, *y);
            } else {
                // A Mac window under 900 points: the ⋯ starts with the subscribers there too.
                let lines = super::subscribers::lines(st, id, k);
                let ruled = !lines.is_empty() && has_actions(st, id);
                for line in lines {
                    menu = menu.custom(line);
                }
                if ruled {
                    menu = menu.separator();
                }
            }
            if let Some(details) = super::rail::details_item(st, id).filter(|_| m.row.is_none()) {
                menu = menu.item(details);
            }
            let movable = !ready(st, id).is_some_and(standing);
            // The thread's own ⋯ only: a list row's menu opens with no thread open to search.
            if point.is_none() && movable {
                menu = menu.item(
                    MenuItem::new("Find in thread")
                        .key("thread-find")
                        .shortcut("⌘F")
                        .on_select_tx(|st: &mut State, tx: &mut Tx| find_in_thread(st, tx)),
                );
            }
            if movable {
                menu = menu.item(match unread(st, id) {
                    Some(post) => MenuItem::new("Mark read")
                        .key("thread-read")
                        .on_select(move |st: &mut State| mark_read(st, id, post)),
                    None => MenuItem::new("Mark unread")
                        .key("thread-unread")
                        .on_select(move |st: &mut State| mark_unread(st, id)),
                });
            }
            let whole = movable && !inside(st, id);
            if whole {
                menu = menu.item(MenuItem::new("Rename").key("thread-rename").on_select_tx(
                    move |st: &mut State, tx: &mut Tx| start_rename(st, tx, id, &title),
                ));
            }
            if movable {
                menu = menu.item(
                    MenuItem::new("Move")
                        .key("thread-move")
                        .on_select(move |st: &mut State| start_move(st, id)),
                );
            }
            if whole {
                menu = menu
                    .item(
                        MenuItem::new(summary_label(st, id))
                            .key("thread-summarise")
                            .on_select(move |st: &mut State| summarise(st, id)),
                    )
                    .item(follow_item(known(st, id), id));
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

/// Whether anything follows the subscribers in thread `id`'s own ⋯: a standing topic's menu has
/// Details at most.
fn has_actions(st: &State, id: u64) -> bool {
    !ready(st, id).is_some_and(standing) || super::rail::details_label(st, id).is_some()
}

/// Closes the menu and opens the find bar of the thread it was opened on.
fn find_in_thread(st: &mut State, tx: &mut Tx) {
    st.acts.thread.close();
    super::find_in(st, tx);
}

/// The iPhone's sheet: "Thread details" when the rail holds something, then the actions. `from_bar`
/// is whether it opened from the thread's own ⋯, which alone starts with the subscribers and
/// offers Find in thread.
fn actions_sheet(
    st: &State,
    id: u64,
    title: String,
    from_bar: bool,
    k: &Kit,
    cx: &Cx<State>,
    layer: &mut Vec<El>,
) {
    let mut rows = col().w_full();
    let lines = if from_bar { super::subscribers::lines(st, id, k) } else { Vec::new() };
    let ruled = !lines.is_empty() && has_actions(st, id);
    rows = rows.children(lines);
    if ruled {
        rows = rows.child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden());
    }
    if let Some(label) = super::rail::details_label(st, id).filter(|_| st.acts.thread.row.is_none()) {
        rows = rows.child(sheet_row("thread-details", &label, k, move |st, _| {
            super::rail::open_details(st, id)
        }));
    }
    let movable = !ready(st, id).is_some_and(standing);
    if from_bar && movable {
        rows = rows.child(sheet_row("thread-find", "Find in thread", k, |st, tx| {
            find_in_thread(st, tx)
        }));
    }
    if movable {
        rows = rows.child(match unread(st, id) {
            Some(post) => sheet_row("thread-read", "Mark read", k, move |st, _| {
                mark_read(st, id, post)
            }),
            None => sheet_row("thread-unread", "Mark unread", k, move |st, _| mark_unread(st, id)),
        });
    }
    let whole = movable && !inside(st, id);
    if whole {
        rows = rows.child(sheet_row("thread-rename", "Rename", k, move |st, tx| {
            start_rename(st, tx, id, &title)
        }));
    }
    if movable {
        rows = rows.child(sheet_row("thread-move", "Move", k, move |st, _| start_move(st, id)));
    }
    if whole {
        rows = rows
            .child(sheet_row("thread-summarise", summary_label(st, id), k, move |st, _| {
                summarise(st, id)
            }))
            .child(follow_row(known(st, id), id, k));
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
pub(crate) fn fits(title: &str) -> bool {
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
    /// The owner follows the thread (`true`) or not: the menu's row and the open reads agree.
    Follow(bool),
    /// The thread holds the owner's mark: its screen, if on top, closes as by the bar's Close.
    Unread,
    /// The mark is gone from every open read.
    Read,
}

/// The owner's follow of thread `id` is now `on`: every open read of it says so, and so does the
/// menu's own read of it.
fn set_followed(st: &mut State, id: u64, on: bool) {
    let was = known(st, id);
    let (direct, marked) = (was.is_some_and(|f| f.direct), was.and_then(|f| f.marked));
    for (_, s) in &mut st.screens {
        if let Screen::Thread(t) = s
            && t.id == id
            && let super::Read::Ready(th) = &mut t.read
        {
            th.members.retain(|m| m != "owner");
            if on {
                th.members.push("owner".to_owned());
            }
        }
    }
    // A read still in flight was asked before this write and would say the old follow.
    st.acts.thread.asked.remove(&id);
    st.acts.thread.follow.insert(id, Follow { subscribed: on, direct, marked });
    let n = written(st, id) + 1;
    st.acts.thread.written.insert(id, (n, on));
}

/// How many follow writes the console has taken for thread `id`. A thread read asked when this
/// was another number may say the old follow, and [`as_written`] puts the written one back.
pub(in crate::ui) fn written(st: &State, id: u64) -> u64 {
    st.acts.thread.written.get(&id).map_or(0, |w| w.0)
}

/// Sets `th`'s subscribers to the follow the owner last wrote for thread `id`, so a read asked
/// before that write does not undo it when it lands.
pub(in crate::ui) fn as_written(st: &State, id: u64, th: &mut client::Thread) {
    let Some(&(_, on)) = st.acts.thread.written.get(&id) else {
        return;
    };
    th.members.retain(|m| m != "owner");
    if on {
        th.members.push("owner".to_owned());
    }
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
                    After::Follow(on) => set_followed(st, id, *on),
                    After::Unread => {
                        if matches!(st.top(), Screen::Thread(t) if t.id == id) {
                            crate::ui::places::close_thread(st);
                        }
                    }
                    After::Read => {
                        for (_, s) in &mut st.screens {
                            if let Screen::Thread(t) = s
                                && t.id == id
                                && let super::Read::Ready(th) = &mut t.read
                            {
                                th.marked = false;
                            }
                        }
                    }
                }
                attach::notice(st, done.to_owned(), tx);
                crate::ui::home::refresh(st);
                if matches!(after, After::Unread | After::Read) {
                    // The channel's row says so at once, not at its next poll.
                    crate::ui::channel::tick(st);
                }
            }
            Err(WriteError::SignIn) => crate::ui::signin::refused(
                st,
                Box::new(move |st, ok| {
                    if ok {
                        send(st, id, what, body, done, after);
                    } else {
                        stayed(st, id);
                    }
                }),
            ),
            Err(e) => {
                stayed(st, id);
                attach::notice(st, e.line(), tx);
            }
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
    use crate::ui::{Screen, State, home};
    use crate::ui_tests::{
        KEPT, PHONE, WIDE, compare, element, has, home_settled, kept, read, rect, runtime, texts, until,
    };

    /// The console's fixtures, with thread 90 an ordinary thread: the fixture's is a role's
    /// standing topic, whose menu holds none of these actions.
    fn ordinary() -> Arc<Fake> {
        let fake = Arc::new(Fake::console());
        let mut body: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap())
                .unwrap();
        body["direct_role"] = Value::Null;
        fake.serve("/api/topics/90", body.to_string());
        fake
    }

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
        let fake = ordinary();
        let mut rt = opened(&fake, WIDE, 90);
        // What reads "Close" on screen, under any key. From 900 points the bar has its own
        // (bar.rs), so opening the menu must add none.
        let closes = |rt: &Runtime<State>| {
            let reads_close = |s: &Option<String>| s.as_deref() == Some("Close");
            crate::ui_tests::on_screen(rt)
                .into_iter()
                .filter(|e| reads_close(&e.accessible_name) || reads_close(&e.text))
                .count()
        };
        let before = closes(&rt);
        assert!(before > 0, "the bar's Close is counted");
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for item in ["Rename", "Move", "Summarise", "Unsubscribe"] {
            assert!(shown.iter().any(|t| t == item), "no {item}: {shown:?}");
        }
        for gone in ["Mark done", "Reopen", "Mute", "Unmute", "Done"] {
            assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
        }
        assert_eq!(closes(&rt), before, "the menu offers Close: {shown:?}");
        let named: Vec<String> = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("thread-")))
            .filter_map(|e| e.accessible_name)
            .collect();
        assert!(!named.iter().any(|n| n == "Mark done"), "{named:?}");
    }

    #[test]
    fn rename_writes_the_title_and_shows_it() {
        let fake = ordinary();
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
        let fake = ordinary();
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
        let fake = ordinary();
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-move");
        crate::ui_tests::tap(&mut rt, "thread-move-0");
        assert_eq!(wrote(&mut rt, &fake, "place"), json!({"general": true}));
    }

    #[test]
    fn summarise_and_unsubscribe_write() {
        let fake = ordinary();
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
            for gone in ["Rename", "Summarise", "Unsubscribe", "Subscribe"] {
                assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
            }
            for key in ["thread-rename", "thread-summarise", "thread-unsubscribe", "thread-subscribe"] {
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
        body["direct_role"] = Value::Null;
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
        let fake = ordinary();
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
        let fake = ordinary();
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
        let fake = ordinary();
        summarised(&fake, 90);
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-summarise");
        assert_eq!(wrote(&mut rt, &fake, "summary"), json!({}));
    }

    #[test]
    fn a_rename_the_console_refuses_leaves_the_title_as_it_was() {
        let fake = ordinary();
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
        let fake = ordinary();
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
        let fake = ordinary();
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

    #[test]
    fn a_thread_the_owner_does_not_follow_offers_subscribe() {
        let fake = ordinary();
        unfollowed(&fake);
        let mut rt = opened(&fake, WIDE, 90);
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "Subscribe"), "no Subscribe: {shown:?}");
    }

    /// Thread 90 with the owner not among its subscribers, as a thread the owner unsubscribed from.
    fn unfollowed(fake: &Fake) {
        let mut body: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
        body["subscribers"] = json!(["flywheel"]);
        body["direct_role"] = Value::Null;
        body.as_object_mut().unwrap().remove("members");
        fake.serve("/api/topics/90", body.to_string());
    }

    /// Opens thread 90's menu and reads what it holds, closing it first when it was open.
    fn menu_texts(rt: &mut Runtime<State>) -> Vec<String> {
        rt.update(|st, _| st.acts.thread.close());
        crate::ui_tests::tap(rt, "thread-more");
        rt.frame(1.0 / 60.0);
        texts(rt)
    }

    /// Reads the menu until `want` shows, as the console's answer lands: a condition, not a clock.
    fn menu_showing(rt: &mut Runtime<State>, want: &str) -> Vec<String> {
        for _ in 0..600 {
            let shown = menu_texts(rt);
            if shown.iter().any(|t| t == want) {
                return shown;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("no {want}: {:?}", texts(rt));
    }

    #[test]
    fn a_followed_thread_offers_unsubscribe_and_after_it_subscribe_and_back_again() {
        let fake = ordinary();
        let mut rt = opened(&fake, WIDE, 90);
        let shown = menu_texts(&mut rt);
        assert!(shown.iter().any(|t| t == "Unsubscribe") && !shown.iter().any(|t| t == "Subscribe"), "{shown:?}");
        crate::ui_tests::tap(&mut rt, "thread-unsubscribe");
        assert_eq!(wrote(&mut rt, &fake, "unsubscribe"), json!({}));
        let shown = menu_showing(&mut rt, "Subscribe");
        assert!(!shown.iter().any(|t| t == "Unsubscribe"), "{shown:?}");
        crate::ui_tests::tap(&mut rt, "thread-subscribe");
        assert_eq!(wrote(&mut rt, &fake, "subscribe"), json!({}));
        let shown = menu_showing(&mut rt, "Unsubscribe");
        assert!(!shown.iter().any(|t| t == "Subscribe"), "{shown:?}");
    }

    #[test]
    fn a_thread_the_owner_does_not_follow_is_subscribed_by_a_write_the_console_takes() {
        let fake = ordinary();
        unfollowed(&fake);
        let mut rt = opened(&fake, WIDE, 90);
        assert!(menu_texts(&mut rt).iter().any(|t| t == "Subscribe"));
        crate::ui_tests::tap(&mut rt, "thread-subscribe");
        assert_eq!(wrote(&mut rt, &fake, "subscribe"), json!({}));
        until(&mut rt, |st| toast_is(st, "Subscribed"));
        assert!(menu_showing(&mut rt, "Unsubscribe").iter().any(|t| t == "Unsubscribe"));
    }

    /// Whether the toast shows `line`.
    fn toast_is(st: &State, line: &str) -> bool {
        st.notice.as_ref().is_some_and(|(shown, _)| shown == line)
    }

    #[test]
    fn a_subscribe_the_console_refuses_leaves_the_label_as_it_was() {
        let fake = ordinary();
        unfollowed(&fake);
        fake.answer_writes(500, r#"{"error":"no"}"#);
        let mut rt = opened(&fake, WIDE, 90);
        assert!(menu_texts(&mut rt).iter().any(|t| t == "Subscribe"));
        crate::ui_tests::tap(&mut rt, "thread-subscribe");
        wrote(&mut rt, &fake, "subscribe");
        until(&mut rt, |st| toast_is(st, "Not sent: no"));
        let shown = menu_texts(&mut rt);
        assert!(shown.iter().any(|t| t == "Subscribe") && !shown.iter().any(|t| t == "Unsubscribe"), "{shown:?}");
    }

    /// Home at `size` with no thread open: a menu opened from one of its rows reads the thread itself.
    fn home_only(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn open_from_a_row(rt: &mut Runtime<State>) {
        let row = super::RowThread { inside: false, unread: None };
        rt.update(move |st, _| super::open_row_at(st, 90, "Opened".into(), [200.0, 200.0], row));
    }

    /// A list row's menu has the actions a thread's own ⋯ has, but no Find in thread: no thread
    /// is open for it to search.
    #[test]
    fn a_list_rows_menu_has_no_find_in_thread_row() {
        for size in [PHONE, WIDE] {
            let fake = ordinary();
            let mut rt = home_only(&fake, size);
            open_from_a_row(&mut rt);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            assert!(has(&rt, "thread-rename"), "the row's menu is open at {size:?}");
            assert!(!has(&rt, "thread-find"), "no Find in thread on a list row at {size:?}");
        }
    }

    /// console-api.md, The thread's bar: below 900 points the subscribers are the first lines of
    /// the ⋯ sheet, and from 900 the bar holds their pictures and their count.
    #[test]
    fn a_threads_subscribers_are_in_the_phones_sheet_and_the_macs_bar() {
        let fake = ordinary();
        let inside = |e: [f32; 4], o: [f32; 4]| e[1] >= o[1] && e[1] + e[3] <= o[1] + o[3] && e[0] >= o[0];
        let within = |rt: &Runtime<State>, o: [f32; 4]| -> Vec<String> {
            crate::ui_tests::on_screen(rt)
                .into_iter()
                .filter(|e| !e.exiting && inside(e.rect, o))
                .filter_map(|e| e.text)
                .collect()
        };

        let mut rt = opened(&fake, PHONE, 10);
        crate::ui_tests::tap(&mut rt, "thread-more");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let sheet = crate::ui_tests::rect(&rt, "thread-actions-sheet-sheet");
        let find = crate::ui_tests::rect(&rt, "thread-find");
        let first = within(&rt, [sheet[0], sheet[1], sheet[2], find[1] - sheet[1]]);

        let rt = opened(&fake, WIDE, 10);
        let bar = within(&rt, crate::ui_tests::rect(&rt, "thread-bar"));

        let name = crate::ui::home::name("surveyor");
        assert!(
            first.iter().any(|t| t.contains(&name)) && bar.iter().any(|t| t == "6"),
            "no subscribers: the sheet above Find in thread draws {first:?}, the Mac's bar {bar:?}"
        );
    }

    /// The Mac's ⋯ holds Find in thread, and it opens the bar with the field focused.
    #[test]
    fn the_macs_thread_menu_offers_find_in_thread_and_it_opens_the_bar() {
        let fake = ordinary();
        let mut rt = opened(&fake, WIDE, 90);
        crate::ui_tests::tap(&mut rt, "thread-more");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "thread-find"));
        crate::ui_tests::tap(&mut rt, "thread-find");
        assert!(has(&rt, "find-bar"));
        assert!(!has(&rt, "thread-find"), "the menu closes");
    }

    #[test]
    fn a_menu_opened_from_a_row_is_disabled_until_its_read_lands_then_offers_the_follow_it_shows() {
        for (followed, want) in [(true, "Unsubscribe"), (false, "Subscribe")] {
            let fake = ordinary();
            if !followed {
                unfollowed(&fake);
            }
            fake.hold_reads("/api/topics/90");
            let mut rt = home_only(&fake, WIDE);
            open_from_a_row(&mut rt);
            until(&mut rt, |_| fake.blocked() == 1);
            let row = element(&rt, "thread-unsubscribe").expect("the disabled row is shown while the read is pending");
            assert!(row.disabled, "enabled while the read is pending: {row:?}");
            assert!(!has(&rt, "thread-subscribe"), "Subscribe while the read is pending");
            fake.release_reads();
            until(&mut rt, |st| st.acts.thread.follow.contains_key(&90));
            rt.frame(1.0 / 60.0);
            let shown = texts(&rt);
            assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
            assert!(shown.iter().any(|t| t == "Rename") && shown.iter().any(|t| t == "Move"), "{shown:?}");
            assert!(!element(&rt, "thread-unsubscribe").is_some_and(|e| e.disabled), "read and enabled");
        }
    }

    #[test]
    fn a_menu_opened_from_a_row_on_a_thread_inside_a_conversation_offers_neither_follow_row() {
        let fake = ordinary();
        let mut body: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/90").unwrap()).unwrap();
        body["direct_in"] = json!(80);
        fake.serve("/api/topics/90", body.to_string());
        fake.hold_reads("/api/topics/90");
        let mut rt = home_only(&fake, WIDE);
        open_from_a_row(&mut rt);
        until(&mut rt, |_| fake.blocked() == 1);
        assert!(has(&rt, "thread-unsubscribe"), "the disabled row is shown while the read is pending");
        fake.release_reads();
        until(&mut rt, |st| st.acts.thread.follow.contains_key(&90));
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(!shown.iter().any(|t| t == "Subscribe" || t == "Unsubscribe"), "{shown:?}");
        assert!(!has(&rt, "thread-subscribe") && !has(&rt, "thread-unsubscribe"), "a row remains");
    }

    #[test]
    fn a_menu_opened_from_a_row_whose_read_fails_disables_unsubscribe_and_keeps_the_rest() {
        for size in [WIDE, PHONE] {
            let fake = ordinary();
            fake.fail_reads("/api/topics/90", Some(500));
            let mut rt = home_only(&fake, size);
            open_from_a_row(&mut rt);
            until(&mut rt, |st| !st.acts.thread.asked.contains_key(&90));
            for key in ["thread-rename", "thread-move", "thread-summarise", "thread-unsubscribe"] {
                assert!(has(&rt, key), "no {key} at {size:?}");
            }
            assert!(!has(&rt, "thread-subscribe"), "Subscribe after a failed read at {size:?}");
            let row = element(&rt, "thread-unsubscribe").expect("the row is shown");
            assert!(row.disabled, "the row is not disabled at {size:?}: {row:?}");
        }
    }

    #[test]
    fn a_read_asked_before_an_accepted_follow_write_does_not_undo_it() {
        let fake = ordinary();
        unfollowed(&fake);
        fake.hold_reads("/api/topics/90");
        let mut rt = home_only(&fake, WIDE);
        open_from_a_row(&mut rt);
        until(&mut rt, |_| fake.blocked() == 1);
        // The owner's Subscribe is accepted while that read is still in flight.
        rt.update(|st, _| super::set_followed(st, 90, true));
        let landed = read(&mut rt, |st| st.ran);
        fake.release_reads();
        until(&mut rt, move |st| st.ran > landed);
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "Unsubscribe") && !shown.iter().any(|t| t == "Subscribe"), "{shown:?}");
        assert!(!element(&rt, "thread-unsubscribe").is_some_and(|e| e.disabled), "disabled after the write");
    }

    #[test]
    fn a_thread_refresh_asked_before_an_accepted_follow_write_does_not_undo_it() {
        let fake = ordinary();
        unfollowed(&fake);
        let mut rt = opened(&fake, WIDE, 90);
        fake.hold_reads("/api/topics/90");
        rt.update(|st, _| crate::ui::thread::refresh(st, 90));
        until(&mut rt, |_| fake.blocked() == 1);
        // The owner's Subscribe is accepted while the thread's own refresh is still in flight.
        rt.update(|st, _| super::set_followed(st, 90, true));
        let landed = read(&mut rt, |st| st.ran);
        fake.release_reads();
        until(&mut rt, move |st| st.ran > landed);
        let shown = menu_texts(&mut rt);
        assert!(shown.iter().any(|t| t == "Unsubscribe") && !shown.iter().any(|t| t == "Subscribe"), "{shown:?}");
    }

    #[test]
    fn the_menu_and_the_sheet_offer_subscribe_to_a_thread_the_owner_does_not_follow() {
        for (size, name) in [(WIDE, "thread-menu-1200"), (PHONE, "thread-sheet-390")] {
            let fake = ordinary();
            unfollowed(&fake);
            let mut rt = opened(&fake, size, 90);
            crate::ui_tests::tap(&mut rt, "thread-more");
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            let shown = texts(&rt);
            assert!(shown.iter().any(|t| t == "Subscribe") && !shown.iter().any(|t| t == "Unsubscribe"), "{shown:?}");
            compare(&mut rt, name);
        }
    }

    #[test]
    fn no_menu_button_is_drawn_until_the_thread_is_read() {
        for device in [PHONE, WIDE] {
            for failed in [false, true] {
                let fake = ordinary();
                if failed {
                    fake.fail_reads("/api/topics/90", Some(500));
                } else {
                    fake.hold_reads("/api/topics/90");
                }
                let mut rt = runtime(&fake, kept(KEPT), device);
                rt.update(|st, _| crate::ui::thread::open(st, KEPT.into(), 90, "A thread".into()));
                until(&mut rt, |st| {
                    let Screen::Thread(t) = st.top() else { return false };
                    match failed {
                        true => matches!(t.read, crate::ui::thread::Read::Failed),
                        false => matches!(t.read, crate::ui::thread::Read::Loading),
                    }
                });
                rt.frame(1.0 / 60.0);
                assert!(has(&rt, "thread-bar"), "the bar is drawn");
                assert!(!has(&rt, "thread-more"), "{device:?}, read failed: {failed}");
                fake.release_reads();
            }
        }
    }

    #[test]
    fn a_standing_topics_menu_holds_subscribers_and_details_alone_and_is_not_drawn_empty() {
        let narrow = (800.0, 720.0);
        for (device, details, subscribed, menu) in [
            (WIDE, false, true, false),
            (WIDE, true, true, false),
            (PHONE, false, false, false),
            (PHONE, true, false, true),
            (PHONE, false, true, true),
            (PHONE, true, true, true),
            (narrow, false, true, true),
        ] {
            let fake = Arc::new(Fake::console());
            let mut body: Value = serde_json::from_str(
                crate::fixtures::thread::serve("/api/topics/90").unwrap(),
            )
            .unwrap();
            body["direct_role"] = json!("coordinator");
            body["refs"] = json!([]);
            body["subscribers"] = if subscribed { json!(["owner", "coordinator"]) } else { json!([]) };
            for post in body["posts"].as_array_mut().unwrap() {
                post.as_object_mut().unwrap().remove("question");
            }
            if details {
                body["refs"] = json!([{"id": "t-1", "ref": "t-1", "title": "A ticket",
                    "state": "open", "made_here": true, "waits_on_owner": true}]);
            }
            fake.serve("/api/topics/90", body.to_string());
            let mut rt = opened(&fake, device, 90);
            let case = format!("{device:?}, details {details}, subscribed {subscribed}");
            assert_eq!(has(&rt, "thread-more"), menu, "{case}");
            if menu {
                crate::ui_tests::tap(&mut rt, "thread-more");
                rt.frame(1.0 / 60.0);
                rt.frame(1.0 / 60.0);
                assert_eq!(has(&rt, "thread-details"), details, "{case}");
                assert_eq!(has(&rt, "thread-subscriber-1"), subscribed, "{case}");
                for key in
                    ["thread-rename", "thread-move", "thread-summarise", "thread-unsubscribe"]
                {
                    assert!(!has(&rt, key), "{key}");
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "menu_unread_tests.rs"]
mod unread_tests;
