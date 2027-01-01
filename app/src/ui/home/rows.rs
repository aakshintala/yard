//! The rows Home shares with other screens: the pressable list row, a section's heading, a
//! count, and the rows of what the owner owes (a thread or a park).

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{channel, find, name, open_direct};
use crate::client::nav::Nav;
use crate::client::needs_you::Owed;
use crate::ui::thread::menu::RowThread;
use crate::ui::{Fit as _, State, about, mark, places, thread, ticket};

/// A row that opens what it names.
pub(in crate::ui) fn press_row(
    key: String,
    label: String,
    open: impl Fn(&mut State) + 'static,
) -> El {
    list_row(key, label).on_press(open)
}

/// A list row's thread menu: a long press opens the thread's ⋯, and a right click on the Mac too
/// (app.md, A row in a list). `of` is the row's own data of its thread.
pub(in crate::ui) fn with_thread_menu(row: El, id: u64, title: String, of: RowThread) -> El {
    let right = title.clone();
    row.on_long_press(
        move |st: &mut State, e: rune::PointerEvent, _tx: &mut rune::Tx| {
            thread::menu::open_row_at(st, id, title.clone(), [e.window_x, e.window_y], of)
        },
    )
    .on_secondary_press(
        move |st: &mut State, p: rune::PointerPress, _tx: &mut rune::Tx| {
            thread::menu::open_row_at(st, id, right.clone(), [p.x, p.y], of)
        },
    )
}

/// The shared full-width list row, with its action attached by the caller.
pub(in crate::ui) fn list_row(key: String, label: String) -> El {
    row()
        .key(key)
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .role("button")
        .label(label)
}

pub(super) fn count(n: u32, k: &Kit) -> El {
    text(n.to_string())
        .font(k.ty.small_medium)
        .color(k.c.text_base)
}

pub(in crate::ui) fn heading(words: &str, k: &Kit) -> El {
    text(words.to_owned())
        .font(k.ty.small_medium)
        .color(k.c.text_faint)
        .px(16.0)
        .pt(16.0)
        .pb(4.0)
}

/// One owed thread as Inbox draws it: the asker's mark, the title in full, wrapped and never
/// cut, "<Role> in <channel>" and the time. `line` goes under the title. Opens the thread, at the
/// question when it is one inside it.
pub(in crate::ui) fn owed_entry(t: &Owed, nav: &Nav, line: Option<El>, k: &Kit, now: i64) -> El {
    owed(t, nav, line, true, k, now)
}

fn owed(t: &Owed, nav: &Nav, line: Option<El>, full: bool, k: &Kit, now: i64) -> El {
    if t.park() {
        return park_row(t, k, now);
    }
    let id = t.id;
    let title = t.thread_name().to_owned();
    let question = t.question;
    let open: Box<dyn Fn(&mut State)> = match t.direct() {
        Some(role) if question.is_none() => {
            open_direct(role.to_owned(), t.direct_thread.clone(), t.last_id)
        }
        _ => Box::new(move |st: &mut State| {
            let Some(origin) = find(st).map(|h| h.origin.clone()) else {
                return;
            };
            places::route(st, id, |st| match question {
                Some(post) => thread::open_at(st, origin, id, title.clone(), post),
                None => thread::open(st, origin, id, title.clone()),
            })
        }),
    };
    let shown = shown_title(t);
    let row = press_row(format!("owed-{}", t.item()), shown, open).center_y();
    // The thread's ⋯ on a long press or a right click; rows in lists have no swipe (console-api.md,
    // app.md). A conversation's own row has none (D-1480-1, D-1517-1).
    let row = match owed_menu(t) {
        Some((tid, title, inside)) => {
            let unread = t.last_id.filter(|_| t.unread);
            with_thread_menu(row, tid, title, RowThread { inside, unread })
        }
        None => row,
    };
    row.children(owed_parts(t, nav, false, full, line, k, now))
}

/// What an owed row is headed with: the thread's title, or its role in a Direct conversation; a
/// question inside a thread, its own.
fn shown_title(t: &Owed) -> String {
    match (t.question, t.direct()) {
        (None, Some(role)) => t
            .direct_thread
            .as_ref()
            .map_or_else(|| name(role), |d| d.title.clone()),
        _ => t.title.clone(),
    }
}

/// The thread an owed row's ⋯ acts on, its title and whether it is inside a Direct conversation.
/// A Direct conversation's own row (a role and no thread) has none: its actions would act on the
/// whole conversation. Decided from `direct()` and `direct_thread`, the fields the row opens by.
fn owed_menu(t: &Owed) -> Option<(u64, String, bool)> {
    match (t.direct(), t.direct_thread.as_ref()) {
        (Some(_), Some(d)) => Some((d.id, d.title.clone(), true)),
        (Some(_), None) => None,
        (None, _) => Some((t.id, t.thread_name().to_owned(), false)),
    }
}

/// An owed row's parts: the mark, the title over "<Role> in <channel>" (or "in Direct") and `line` under them,
/// and the time. A `dim` row draws its title in the secondary colour.
pub(in crate::ui) fn owed_parts(
    t: &Owed,
    nav: &Nav,
    dim: bool,
    full: bool,
    line: Option<El>,
    k: &Kit,
    now: i64,
) -> [El; 3] {
    let title = if dim { k.c.text_muted } else { k.c.text_base };
    let shown = shown_title(t);
    let title_text = text(shown).font(k.ty.ui).color(title);
    let title_text = if full {
        title_text.wrap()
    } else {
        title_text.fit(k)
    };
    [
        mark::view(
            nav.mark(&t.asked_by),
            nav.drawn(&t.asked_by),
            &t.asked_by,
            24.0,
            false,
            k,
        ),
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(title_text)
            .child(
                text(format!(
                    "{} in {}",
                    name(&t.asked_by),
                    if t.in_direct() {
                        "Direct".to_owned()
                    } else {
                        channel(nav, t.work.as_deref())
                    }
                ))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .fit(k),
            )
            .children(
                // Inbox names the ticket; Home's card stays short.
                about::words(t.ticket.as_deref(), t.ticket_title.as_deref())
                    .filter(|_| full)
                    .map(|words| about::quiet(format!("owed-about-{}", t.item()), words, k)),
            )
            .children(line),
        text(crate::time::row(t.last_at, now, crate::ui::local))
            .font(k.ty.small)
            .color(k.c.text_faint),
    ]
}

/// A park the owner takes: no asker, no thread. The title, why it stopped and
/// when; it opens the ticket's page.
fn park_row(t: &Owed, k: &Kit, now: i64) -> El {
    let ticket = t.ticket.clone().unwrap_or_default();
    let key = format!("owed-park-{ticket}");
    let open_ticket = ticket.clone();
    let open = move |st: &mut State| ticket::open(st, open_ticket.clone());
    let reason = t.reason.clone().unwrap_or_default();
    press_row(key, t.title.clone(), open)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(t.title.clone())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .fit(k),
                )
                .child(
                    text(format!("{ticket} parked: {reason}"))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .fit(k),
                ),
        )
        .child(
            text(crate::time::row(
                t.since.unwrap_or(0),
                now,
                crate::ui::local,
            ))
            .font(k.ty.small)
            .color(k.c.text_faint),
        )
}
