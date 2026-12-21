//! Find in thread (app.md, On the Mac; D-307-1, point 4): the find bar above the reply box, with
//! its field, "2 of 4", Previous, Next and Close. The words match as search's do
//! (console-api.md, What is searched and how), over the thread's posts and title. A thread
//! opened from search opens it with the search's words in the field.

use rune::{El, LiveRegion, TextEdit, Tx, col, el, row, text};
use crate::ui::icons::{CLOSE, DOWN, UP, glyph};
use rune_kit::{Kit, TextInput};

use super::{Read, Thread, find, refresh, show, title_hit};
use crate::client::search::LONGEST;
use crate::ui::{Screen, State};

/// The find bar's words: the posts that hold them, oldest first, and the one stepped to. Close
/// drops it, and so does leaving the thread.
pub struct Find {
    pub(super) words: String,
    pub(super) matches: Vec<u64>,
    pub(super) at: usize,
    /// Whether the first match has been scrolled to: once, when the first read lands.
    pub(super) placed: bool,
    /// The field, as typed: `words` is what it holds, trimmed.
    field: TextEdit,
    /// The field holds more than search takes: nothing was asked (console-api.md, What is
    /// searched and how: over 200 bytes is a 400).
    too_long: bool,
}

impl Find {
    pub(super) fn new(words: &str) -> Find {
        let words = words.trim().to_owned();
        Find {
            field: TextEdit::new(words.clone()),
            words,
            matches: Vec::new(),
            at: 0,
            placed: false,
            too_long: false,
        }
    }
}

/// Command-F: opens the find bar of the thread drawn and focuses its field; with the bar open,
/// focuses the field and selects what it holds.
pub(in crate::ui) fn open(st: &mut State, tx: &mut Tx) {
    let Screen::Thread(t) = st.top_mut() else {
        return;
    };
    match t.find.as_mut() {
        Some(f) => {
            let end = f.field.text.len();
            f.field.set_selection(0, end);
            tx.focus("find-field", true);
        }
        None => {
            t.find = Some(Find::new(""));
            tx.focus_when_shown("find-field", true);
        }
    }
}

/// Return in the field: new words are found, each read once (console-api.md, What is searched
/// and how) and the bar goes to their first match; the same words go to the next match.
fn submit(st: &mut State, id: u64, tx: &mut Tx) {
    let Some(f) = find(st, id).and_then(|t| t.find.as_mut()) else {
        return;
    };
    let words = f.field.text.trim().to_owned();
    f.too_long = words.len() > LONGEST;
    if f.too_long {
        return;
    }
    if words == f.words {
        return step(st, id, 1, tx);
    }
    f.words = words;
    f.matches.clear();
    f.at = 0;
    f.placed = false;
    refresh(st, id);
}

/// Steps the find bar by `by` matches, round from the last to the first, and goes to the post.
fn step(st: &mut State, id: u64, by: isize, tx: &mut Tx) {
    let Some(t) = find(st, id) else {
        return;
    };
    let Some(f) = t.find.as_mut().filter(|f| !f.matches.is_empty()) else {
        return;
    };
    let n = f.matches.len() as isize;
    f.at = (f.at as isize + by).rem_euclid(n) as usize;
    let post = f.matches[f.at];
    show(t, post);
    tx.scroll_into_view(format!("post-{post}"));
}

/// Close on the find bar: the bar and the marks go.
fn close(st: &mut State, id: u64) {
    if let Some(t) = find(st, id) {
        t.find = None;
    }
}

/// The field's text, wherever the thread is; `None` once the bar or the thread has gone.
fn field(st: &mut State, id: u64) -> Option<&mut TextEdit> {
    Some(&mut find(st, id)?.find.as_mut()?.field)
}

/// The find bar: the field, the count, Previous, Next and Close, pinned above the reply box.
/// The count is a live region, so a screen reader says it when it changes. Return in the field
/// finds what it holds ([`submit`]).
pub(super) fn bar(t: &Thread, k: &Kit) -> Option<El> {
    let f = t.find.as_ref()?;
    let id = t.id;
    let count = match f.matches.len() {
        _ if f.too_long => "Find is limited to 200 bytes".to_owned(),
        _ if f.words.is_empty() => String::new(),
        0 if !f.placed && matches!(t.read, Read::Loading) => "Finding".to_owned(),
        // A hit on the title alone: no post to step to (D-317-3).
        0 if title_hit(t) => "Matched the title".to_owned(),
        0 => "No matches".to_owned(),
        n => format!("{} of {n}", f.at + 1),
    };
    let none = f.matches.is_empty();
    let button = |svg: &'static rune::Icon, label: &str, key: &str, by: isize| {
        glyph(svg, label)
            .disabled(none)
            .on_press(move |st: &mut State, tx: &mut Tx| step(st, id, by, tx))
            .build(k)
            .key(key.to_owned())
    };
    let input = TextInput::new(&f.field).selection_color(crate::ui::theme::selection(k))
        .label("Find in thread")
        .placeholder("Find in thread")
        .width(None)
        .on_edit_opt(move |st: &mut State| field(st, id))
        .on_submit(move |st: &mut State, tx: &mut Tx| submit(st, id, tx))
        .build(k)
        .key("find-field");
    Some(
        col()
            .key("find-bar")
            .w_full()
            .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden())
            // The field on a line of its own: with the count and buttons beside it, it would
            // run off a phone's screen.
            .child(row().w_full().px(16.0).pt(4.0).child(input))
            .child(
                row()
                    .w_full()
                    .px(16.0)
                    .py(4.0)
                    .gap(4.0)
                    .center_y()
                    .child(
                        text(count)
                            .font(k.ty.small_medium)
                            .color(k.c.text_base)
                            .grow(1.0)
                            .live_region(LiveRegion::Polite)
                            .key("find-count"),
                    )
                    .child(button(&UP, "Previous", "find-previous", -1))
                    .child(button(&DOWN, "Next", "find-next", 1))
                    .child(
                        glyph(&CLOSE, "Close")
                            .on_press(move |st: &mut State| close(st, id))
                            .build(k)
                            .key("find-close"),
                    ),
            ),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::{home, thread};
    use crate::ui_tests::{
        KEPT, PHONE, has, home_settled, kept, press, read, rect, runtime, until,
    };

    /// Home, then thread 30 opened over it by `open`, and read.
    fn opened(open: impl FnOnce(&mut State) + 'static) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(move |st, _| open(st));
        until(&mut rt, settled);
        rt
    }

    fn settled(st: &State) -> bool {
        matches!(st.top(), Screen::Thread(t) if matches!(t.read, Read::Ready(_)) && !t.reading)
    }

    /// Whether the focused element is inside the one keyed `key`.
    fn focused_in(rt: &Runtime<State>, key: &str) -> bool {
        let path = crate::ui_tests::on_screen(rt).into_iter().find(|e| e.focused).map(|e| e.path);
        path.is_some_and(|p| p.contains(key))
    }

    fn count(rt: &Runtime<State>) -> String {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("find-count"))
            .and_then(|e| e.text)
            .unwrap_or_default()
    }

    fn field_text(rt: &mut Runtime<State>) -> String {
        read(rt, |st| match st.top() {
            Screen::Thread(t) => t.find.as_ref().map(|f| f.field.text.clone()),
            _ => None,
        })
        .expect("the find bar is open")
    }

    fn command_f(rt: &mut Runtime<State>) {
        rt.update(open);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn command_f_opens_the_bar_with_its_field_focused_and_return_finds() {
        let mut rt = opened(|st| thread::open(st, KEPT.into(), 30, "Title".into()));
        assert!(!has(&rt, "find-bar"));
        command_f(&mut rt);
        assert!(has(&rt, "find-bar"));
        for key in ["find-field", "find-close"] {
            let [x, _, w, _] = rect(&rt, key);
            assert!(w > 40.0 && x + w <= PHONE.0, "{key} is on screen");
        }
        for (key, name) in [("find-previous", "Previous"), ("find-next", "Next"), ("find-close", "Close")] {
            crate::ui::icons::assert_glyph(&rt, key, name);
        }
        assert!(focused_in(&rt, "find-field"));
        assert_eq!(count(&rt), "", "no words, no count");
        for c in "the box".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        press(&mut rt, Key::Enter);
        until(&mut rt, |st| {
            settled(st) && matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| !f.matches.is_empty()))
        });
        assert_eq!(count(&rt), "1 of 4");
        press(&mut rt, Key::Enter);
        assert_eq!(count(&rt), "2 of 4", "Return again goes to the next match");
        // With the bar open, Command-F selects the field's words: typing replaces them.
        command_f(&mut rt);
        assert!(focused_in(&rt, "find-field"));
        press(&mut rt, Key::Text("x".into()));
        assert_eq!(field_text(&mut rt), "x");
    }

    #[test]
    fn a_query_over_200_bytes_is_not_sent_and_the_bar_says_why() {
        let mut rt = opened(|st| thread::open(st, KEPT.into(), 30, "Title".into()));
        command_f(&mut rt);
        for _ in 0..201 {
            press(&mut rt, Key::Text("a".into()));
        }
        assert_eq!(field_text(&mut rt).len(), 201);
        let before = read(&mut rt, |st| st.attempt);
        press(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        assert_eq!(count(&rt), "Find is limited to 200 bytes");
        assert_eq!(read(&mut rt, |st| st.attempt), before);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Thread(t) if !t.reading)));
    }

    #[test]
    fn a_thread_opened_from_search_holds_its_words_in_the_field() {
        let mut rt = opened(|st| thread::open_found(st, KEPT.into(), 30, "Title".into(), "the box"));
        assert_eq!(field_text(&mut rt), "the box");
        assert_eq!(count(&rt), "1 of 4");
    }

    /// t-1255: the find field's hook gives nothing, and does not panic, with no thread open, or
    /// with the thread open and its bar closed.
    #[test]
    fn the_field_hook_is_none_with_no_thread_or_no_bar() {
        let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
        assert!(field(&mut rt.state, 30).is_none());
        let mut rt = opened(|st| thread::open(st, KEPT.into(), 30, "Title".into()));
        assert!(field(&mut rt.state, 30).is_none());
    }
}
