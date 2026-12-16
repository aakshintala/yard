//! A thread's ⋯ (console-api.md, Screens, The thread's bar, row "⋯"): Rename, Move, Summarise
//! and Unsubscribe, from the thread's bar or a long press on a thread's row in a list. Threads
//! never close: there is no Mark done, Reopen, Mute or Close.

use rune::{El, TextEdit, Tx, col, row};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, TextField};
use serde_json::{Value, json};

use crate::client::picture::WriteError;
use crate::client::thread as client;
use crate::ui::{Screen, State, attach, home};

/// The longest title, in bytes.
const TITLE_MAX: usize = 120;

/// What the ⋯ menu holds open.
#[derive(Default)]
pub struct ThreadMenu {
    /// The thread the menu is open for, its title, and where a long press opened it.
    open: Option<(u64, String, Option<[f32; 2]>)>,
    /// The thread being renamed, and the field.
    renaming: Option<u64>,
    title: TextEdit,
    /// The thread being moved.
    moving: Option<u64>,
}

impl ThreadMenu {
    /// Closes the menu.
    pub(super) fn close(&mut self) {
        self.open = None;
    }
}

/// The ⋯ button for the thread's bar.
pub(in crate::ui) fn trigger(id: u64, title: String, k: &Kit) -> El {
    let button = Button::new("⋯")
        .variant(ButtonVariant::Ghost)
        .help("Thread actions")
        .on_press(move |st: &mut State| st.acts.thread.open = Some((id, title.clone(), None)))
        .build(k)
        .key("thread-more")
        .label("Thread actions");
    Menu::new("thread-menu")
        .trigger(button)
        .open(false)
        .build_trigger(k)
}

/// Opens the menu for thread `id` at `point`: a long press on its row in a list.
pub(in crate::ui) fn open_at(st: &mut State, id: u64, title: String, point: [f32; 2]) {
    st.acts.thread.open = Some((id, title, Some(point)));
}

/// The menu and its dialogs, over the window.
pub(in crate::ui) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let m = &st.acts.thread;
    if let Some((id, title, point)) = &m.open {
        let (id, title) = (*id, title.clone());
        let mut menu = Menu::new("thread-menu")
            .open(true)
            .min_width(180.0)
            .on_close(|st: &mut State| st.acts.thread.open = None);
        if let Some([x, y]) = point {
            menu = menu.at(*x, *y);
        }
        if let Some(details) = super::rail::details_item(st, id) {
            menu = menu.item(details);
        }
        menu.item(
            MenuItem::new("Rename")
                .key("thread-rename")
                .on_select_tx(move |st: &mut State, tx: &mut Tx| {
                    let t = &mut st.acts.thread;
                    t.open = None;
                    t.renaming = Some(id);
                    t.title = TextEdit::default();
                    t.title.text = title.clone();
                    t.title.anchor = t.title.text.len();
                    t.title.focus = t.title.text.len();
                    tx.focus("thread-title", true);
                }),
        )
        .item(
            MenuItem::new("Move")
                .key("thread-move")
                .on_select(move |st: &mut State| {
                    st.acts.thread.open = None;
                    st.acts.thread.moving = Some(id);
                }),
        )
        .item(
            MenuItem::new("Summarise")
                .key("thread-summarise")
                .on_select(move |st: &mut State| {
                    st.acts.thread.open = None;
                    send(st, id, "summary", json!({}), "Summary asked for");
                }),
        )
        .item(
            MenuItem::new("Unsubscribe")
                .key("thread-unsubscribe")
                .on_select(move |st: &mut State| {
                    st.acts.thread.open = None;
                    send(st, id, "unsubscribe", json!({}), "Unsubscribed");
                }),
        )
        .build_overlay(k, layer);
    }
    if let Some(id) = m.renaming {
        rename(st, id, k, layer);
    }
    if let Some(id) = m.moving {
        move_to(st, id, k, layer);
    }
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
                        retitle(st, id, &title);
                        send(st, id, "title", json!({ "title": title }), "Renamed");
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
                    send(st, id, "place", body.clone(), "Moved");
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

/// Sends `POST /api/topics/{id}/{what}` with `body`; `done` is the line shown once it lands.
fn send(st: &mut State, id: u64, what: &'static str, body: Value, done: &'static str) {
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
                attach::notice(st, done.to_owned(), tx);
                crate::ui::home::refresh(st);
            }
            Err(WriteError::SignIn) => crate::ui::signin::refused(
                st,
                Box::new(move |st, ok| {
                    if ok {
                        send(st, id, what, body, done);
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
    use crate::ui::State;
    use crate::ui::thread::tests::opened;
    use crate::ui_tests::{WIDE, has, texts};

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
        rt.click("thread-more");
        rt.frame(1.0 / 60.0);
        rt.click(item);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn the_threads_menu_holds_rename_move_summarise_and_unsubscribe_and_never_closes() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        rt.click("thread-more");
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        for item in ["Rename", "Move", "Summarise", "Unsubscribe"] {
            assert!(shown.iter().any(|t| t == item), "no {item}: {shown:?}");
        }
        // The finder's own Close is not the thread's: only the bar, the menu and the posts count.
        for gone in ["Mark done", "Reopen", "Mute", "Unmute", "Done"] {
            assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
        }
        let named: Vec<String> = rt
            .elements()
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
        rt.click("thread-rename-save");
        assert_eq!(wrote(&mut rt, &fake, "title"), json!({"title": "Touch ID prompt"}));
    }

    #[test]
    fn rename_refuses_an_empty_title() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-rename");
        rt.update(|st, _| st.acts.thread.title.text = " ".into());
        rt.frame(1.0 / 60.0);
        rt.click("thread-rename-save");
        rt.frame(1.0 / 60.0);
        let titles: Vec<_> = fake.written().into_iter().filter(|(_, url, _)| url.ends_with("/title")).collect();
        assert!(titles.is_empty(), "{titles:?}");
    }

    #[test]
    fn move_writes_the_place() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        pick(&mut rt, "thread-move");
        rt.click("thread-move-0");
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
}
