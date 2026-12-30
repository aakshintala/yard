//! Move on a thread inside a Direct conversation (console-api.md, Direct; app.md, Direct;
//! D-998-1): the thread's bar has Move, whose menu lists General and each channel in the
//! sidebar. A pick sends `POST /api/topics/{id}/place`, which splits the thread out of the
//! conversation into a topic of its own and places it, as `yard topic place` does. Until ⋯'s
//! actions are built (app.md, Thread and post controls), this is the thread's one Move.

use rune::{El, Tx};
use rune_kit::{Button, ButtonVariant, Kit, Menu, MenuItem};
use serde_json::{Value, json};

use crate::client::Method;
use crate::client::picture::{self, WriteError};
use crate::client::thread as client;
use crate::ui::thread::{Read, Thread, find, refresh};
use crate::ui::{Screen, State, home};

const MENU: &str = "thread-move-menu";

/// Move in the bar, on a thread inside a Direct conversation; nothing on any other.
pub(super) fn control(t: &Thread, thread: &client::Thread, k: &Kit) -> Option<El> {
    thread.direct_in?;
    let id = t.id;
    let button = Button::new("Move")
        .variant(ButtonVariant::Ghost)
        .on_press(move |st: &mut State| {
            st.thread_move = if st.thread_move == Some(id) {
                None
            } else {
                Some(id)
            };
        })
        .build(k)
        .key("thread-move");
    Some(Menu::new(MENU).trigger(button).open(false).build_trigger(k))
}

/// The places Move offers: General, then each channel the sidebar lists, as `(label, body)`.
fn places(t: &Thread) -> Vec<(String, Value)> {
    let mut out = vec![("General".to_owned(), json!({ "general": true }))];
    if let Some(nav) = &t.nav {
        out.extend(
            nav.works
                .iter()
                .filter(|w| !w.hidden)
                .map(|w| (format!("#{}", w.slug), json!({ "work": w.slug }))),
        );
    }
    out
}

/// Move's menu, over the thread it was opened on.
pub(crate) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(id) = st.thread_move else {
        return;
    };
    let Some(t) = st.open_conversations().find_map(|s| match s {
        Screen::Thread(t) if t.id == id && matches!(t.read, Read::Ready(_)) => Some(t),
        _ => None,
    }) else {
        return;
    };
    let mut menu = Menu::new(MENU)
        .open(true)
        .on_close(|st: &mut State| st.thread_move = None);
    for (at, (label, body)) in places(t).into_iter().enumerate() {
        menu = menu.item(
            MenuItem::new(label)
                .key(format!("thread-move-{at}"))
                .on_select(move |st: &mut State| {
                    st.thread_move = None;
                    place(st, id, body.clone());
                }),
        );
    }
    menu.build_overlay(k, layer);
}

/// Sends the place write for thread `id`; once it is taken the thread is read again, and shows
/// its new place in its bar.
fn place(st: &mut State, id: u64, body: Value) {
    let Some(origin) = st.kept() else { return };
    let url = format!("{origin}/api/topics/{id}/place");
    let work = move |fetch: &dyn crate::client::Fetch| {
        picture::write(fetch, Method::Json, &url, body.to_string().as_bytes()).map(|_| ())
    };
    let started = crate::ui::run(st, work, move |st, answer, _: &mut Tx| done(st, id, answer));
    if !started {
        done(st, id, Err(WriteError::NoAnswer));
    }
}

fn done(st: &mut State, id: u64, answer: Result<(), WriteError>) {
    if let Some(t) = find(st, id) {
        t.error = answer
            .as_ref()
            .err()
            .map(|e| format!("Not moved: {}", e.line()));
    }
    if answer.is_ok() {
        refresh(st, id);
        home::refresh(st);
    }
}
