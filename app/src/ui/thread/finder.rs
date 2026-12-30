//! Find in thread (app.md, On the Mac; D-307-1, point 4): the find bar above the reply box, with
//! its field, "2 of 4", Previous, Next and Close. The words match as search's do
//! (console-api.md, What is searched and how), over the thread's posts and title. A thread
//! opened from search opens it with the search's words in the field.

use crate::ui::icons::{CLOSE, DOWN, UP, glyph};
use rune::{El, LiveRegion, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, Kit, TextInput};

use super::{Thread, find, refresh, show, title_hit};
use crate::client::search::LONGEST;
use crate::ui::{Screen, State};

/// The find bar's words: the posts that hold them, oldest first, and the one stepped to. Close
/// drops it, and so does leaving the thread.
pub(crate) struct Find {
    pub(super) words: String,
    pub(super) matches: Vec<u64>,
    pub(super) at: usize,
    /// Whether the first match has been scrolled to: once, when the first read lands.
    pub(super) placed: bool,
    /// A search for `words` is on its way: the bar says "Finding" and no result, not even "No
    /// matches" or the error, until its answer lands.
    pub(super) pending: bool,
    /// The last search for `words` failed: the bar says "Couldn't search" and offers Try again.
    /// The posts stay on the screen, and no mark is left from an earlier search.
    pub(super) failed: bool,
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
            pending: !words.is_empty(),
            words,
            matches: Vec::new(),
            at: 0,
            placed: false,
            failed: false,
            too_long: false,
        }
    }
}

/// Whether the field still holds the bar's words, the ones the last search was sent for. An answer
/// that lands while it does not is for words no longer in the field, and is dropped (D-1516-1):
/// its marks and its state both.
pub(super) fn asks_field(f: &Find) -> bool {
    f.field.text.trim() == f.words
}

/// A search answer for the bar's words has landed (`ok`: it found the thread). Its answer, or
/// its failure, is the bar's now: a failure clears the marks and the bar says why. Words the
/// field no longer holds never reach here, since their answer is stale (see `landed`).
pub(super) fn answered(f: &mut Find, ok: bool) {
    if f.words.is_empty() {
        return;
    }
    f.pending = false;
    f.failed = !ok;
    if !ok {
        f.matches.clear();
        f.at = 0;
        f.placed = false;
    }
}

/// Command-F: opens the find bar of the thread drawn and focuses its field; with the bar open,
/// focuses the field and selects what it holds.
pub(in crate::ui) fn open(st: &mut State, tx: &mut Tx) {
    let Screen::Thread(t) = st.conversation_top_mut() else {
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
/// and how) and the bar goes to their first match; the same words go to the next match. The
/// same words after a failed search are sent again (Return, or the keyboard's search key).
fn submit(st: &mut State, id: u64, tx: &mut Tx) {
    let Some(f) = find(st, id).and_then(|t| t.find.as_mut()) else {
        return;
    };
    let words = f.field.text.trim().to_owned();
    f.too_long = words.len() > LONGEST;
    if f.too_long {
        return;
    }
    if words == f.words && !f.failed {
        return step(st, id, 1, tx);
    }
    if words != f.words {
        f.words = words;
        f.matches.clear();
        f.at = 0;
        f.placed = false;
    }
    search(st, id);
}

/// Sends the bar's words: the bar waits ("Finding") until the answer lands, with no error and
/// no "No matches" meanwhile, and any earlier error goes.
fn search(st: &mut State, id: u64) {
    if let Some(f) = find(st, id).and_then(|t| t.find.as_mut()) {
        f.pending = !f.words.is_empty();
        f.failed = false;
    }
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
    let count = if f.too_long {
        "Find is limited to 200 bytes".to_owned()
    } else if f.words.is_empty() {
        String::new()
    } else if f.pending {
        "Finding".to_owned()
    } else if f.failed {
        "Couldn't search".to_owned()
    } else if f.matches.is_empty() {
        // A hit on the title alone: no post to step to (D-317-3).
        if title_hit(t) {
            "Matched the title".to_owned()
        } else {
            "No matches".to_owned()
        }
    } else {
        format!("{} of {}", f.at + 1, f.matches.len())
    };
    // Previous and Next wait for a search that found posts: none while one is on its way or
    // after one failed.
    let none = f.matches.is_empty();
    let button = |svg: &'static rune::Icon, label: &str, key: &str, by: isize| {
        glyph(svg, label)
            .disabled(none)
            .on_press(move |st: &mut State, tx: &mut Tx| step(st, id, by, tx))
            .build(k)
            .key(key.to_owned())
    };
    let input = TextInput::new(&f.field)
        .selection_color(crate::ui::theme::selection(k))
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
                    // At a large text size the count, Try again and the buttons do not fit a
                    // line: they wrap by fit, not by a size threshold.
                    .flex_wrap()
                    .child(
                        text(count)
                            .font(k.ty.small_medium)
                            .color(k.c.text_base)
                            .grow(1.0)
                            .live_region(LiveRegion::Polite)
                            .key("find-count"),
                    )
                    .children(f.failed.then(|| {
                        Button::new("Try again")
                            .on_press(move |st: &mut State| search(st, id))
                            .build(k)
                            .key("find-retry")
                    }))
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
    use crate::ui::thread::Read;
    use crate::ui::{home, thread};
    use crate::ui_tests::{
        KEPT, PHONE, has, home_settled, kept, press, read, rect, runtime, until,
    };

    /// Home, then thread 30 opened over it by `open`, and read.
    fn opened(open: impl FnOnce(&mut State) + 'static) -> Runtime<State> {
        opened_on(&Arc::new(Fake::console()), open)
    }

    fn opened_on(fake: &Arc<Fake>, open: impl FnOnce(&mut State) + 'static) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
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
        let path = crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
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
        for (key, name) in [
            ("find-previous", "Previous"),
            ("find-next", "Next"),
            ("find-close", "Close"),
        ] {
            crate::ui::icons::assert_glyph(&rt, key, name);
        }
        assert!(focused_in(&rt, "find-field"));
        assert_eq!(count(&rt), "", "no words, no count");
        for c in "the box".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        press(&mut rt, Key::Enter);
        until(&mut rt, |st| {
            settled(st)
                && matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| !f.matches.is_empty()))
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
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if !t.reading)
        ));
    }

    #[test]
    fn a_thread_opened_from_search_holds_its_words_in_the_field() {
        let mut rt =
            opened(|st| thread::open_found(st, KEPT.into(), 30, "Title".into(), "the box"));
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

    fn open_thread(st: &mut State) {
        thread::open(st, KEPT.into(), 30, "Title".into());
    }

    /// Opens the bar, then types `words` over what its field holds, and Returns.
    fn search(rt: &mut Runtime<State>, words: &str) {
        command_f(rt);
        for c in words.chars() {
            press(rt, Key::Text(c.to_string()));
        }
        press(rt, Key::Enter);
    }

    /// The bar's search has answered: its words' posts are found, or it failed.
    fn answered(st: &State) -> bool {
        settled(st)
            && matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| !f.pending))
    }

    fn draft_text(rt: &mut Runtime<State>) -> String {
        read(rt, |st| match st.top() {
            Screen::Thread(t) => Some(t.draft.text.clone()),
            _ => None,
        })
        .unwrap_or_default()
    }

    #[test]
    fn the_threads_menu_row_opens_the_bar_focused_and_close_brings_back_the_reply() {
        let mut rt = opened(open_thread);
        crate::ui_tests::tap(&mut rt, "reply");
        for c in "half a reply".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(&mut rt, "thread-more");
        crate::ui_tests::tap(&mut rt, "thread-find");
        assert!(has(&rt, "find-bar"));
        assert!(focused_in(&rt, "find-field"));
        for c in "the box".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        press(&mut rt, Key::Enter);
        until(&mut rt, |st| {
            answered(st)
                && matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| !f.matches.is_empty()))
        });
        assert_eq!(count(&rt), "1 of 4");
        press(&mut rt, Key::Enter);
        assert_eq!(count(&rt), "2 of 4");
        crate::ui_tests::tap(&mut rt, "find-close");
        assert!(!has(&rt, "find-bar"));
        assert!(has(&rt, "reply"), "the reply is back after Close");
        assert_eq!(
            draft_text(&mut rt),
            "half a reply",
            "the unsent reply is kept"
        );
    }

    #[test]
    fn on_the_iphone_the_bar_stays_above_the_keyboard() {
        let mut rt = opened(open_thread);
        rt.set_keyboard_inset(300.0);
        command_f(&mut rt);
        let [_, y, _, h] = rect(&rt, "find-bar");
        assert!(
            y + h <= PHONE.1 - 300.0,
            "the bar ends at {} with the keyboard up at {}",
            y + h,
            PHONE.1 - 300.0
        );
    }

    #[test]
    fn a_failed_search_says_so_and_try_again_finds_the_words() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_on(&fake, open_thread);
        fake.fail_reads("/api/topics/30?q=", Some(500));
        search(&mut rt, "the box");
        until(&mut rt, answered);
        assert_eq!(count(&rt), "Couldn't search");
        assert!(has(&rt, "find-retry"));
        assert!(has(&rt, "find-previous"), "the bar stays");
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, Read::Ready(_)))
        ));
        fake.fail_reads("/api/topics/30?q=", None);
        crate::ui_tests::tap(&mut rt, "find-retry");
        until(&mut rt, |st| {
            answered(st)
                && matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| !f.matches.is_empty()))
        });
        assert_eq!(count(&rt), "1 of 4");
        assert!(!has(&rt, "find-retry"));
    }

    #[test]
    fn a_late_failure_for_words_no_longer_in_the_field_is_ignored() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_on(&fake, open_thread);
        fake.hold_reads("/api/topics/30?q=the");
        fake.fail_reads("/api/topics/30?q=the", Some(500));
        search(&mut rt, "the");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            count(&rt),
            "Finding",
            "neither an error nor No matches while it is on its way"
        );
        search(&mut rt, "box");
        until(&mut rt, answered);
        let before = count(&rt);
        assert!(
            !before.is_empty() && before != "Couldn't search",
            "box finds: {before}"
        );
        let landed_before = read(&mut rt, |st| st.ran);
        fake.release_reads();
        // The held read goes on to fail, and its answer lands: it is dropped by its sequence.
        until(&mut rt, |st| st.ran > landed_before);
        assert_eq!(fake.blocked(), 0);
        assert_eq!(
            count(&rt),
            before,
            "the late failure for the old words changes nothing"
        );
        assert!(!has(&rt, "find-retry"));
    }

    /// Holds a search for "the", edits the field to "box" without sending it, and lets the held
    /// answer land: `st.ran` counts the landed reads, so it moves once that answer has.
    fn edit_while_the_search_is_held(fake: &Fake, rt: &mut Runtime<State>) {
        fake.hold_reads("/api/topics/30?q=the");
        search(rt, "the");
        rt.frame(1.0 / 60.0);
        for _ in 0..3 {
            press(rt, Key::Backspace);
        }
        for c in "box".chars() {
            press(rt, Key::Text(c.to_string()));
        }
        let landed_before = read(rt, |st| st.ran);
        fake.release_reads();
        until(rt, |st| st.ran > landed_before);
    }

    #[test]
    fn an_answer_for_words_the_field_no_longer_holds_sets_no_marks() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_on(&fake, open_thread);
        edit_while_the_search_is_held(&fake, &mut rt);
        assert_eq!(fake.blocked(), 0);
        assert!(
            read(
                &mut rt,
                |st| matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| f.matches.is_empty()))
            ),
            "the answer for the old words must not mark the posts"
        );
        assert!(!has(&rt, "find-retry"));
        press(&mut rt, Key::Enter);
        until(&mut rt, |st| {
            answered(st)
                && matches!(st.top(), Screen::Thread(t) if t.find.as_ref().is_some_and(|f| !f.matches.is_empty()))
        });
        assert!(
            count(&rt).starts_with("1 of "),
            "box finds its posts: {}",
            count(&rt)
        );
    }

    #[test]
    fn a_failure_for_words_the_field_no_longer_holds_shows_no_error() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_on(&fake, open_thread);
        fake.fail_reads("/api/topics/30?q=the", Some(500));
        edit_while_the_search_is_held(&fake, &mut rt);
        assert_eq!(fake.blocked(), 0);
        assert_ne!(
            count(&rt),
            "Couldn't search",
            "the failure for the old words is not the bar's"
        );
        assert!(!has(&rt, "find-retry"));
    }

    #[test]
    fn the_find_bar_at_390_is_drawn() {
        let mut rt = opened(open_thread);
        search(&mut rt, "the box");
        until(&mut rt, answered);
        crate::ui_tests::compare(&mut rt, "thread-find-390");
    }

    #[test]
    fn the_find_bar_after_a_failed_search_at_390_is_drawn() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_on(&fake, open_thread);
        fake.fail_reads("/api/topics/30?q=", Some(500));
        search(&mut rt, "the box");
        until(&mut rt, answered);
        crate::ui_tests::compare(&mut rt, "thread-find-failed-390");
    }

    #[test]
    fn a_search_with_no_matches_still_says_no_matches() {
        let mut rt = opened(open_thread);
        search(&mut rt, "zzzz");
        until(&mut rt, answered);
        assert_eq!(count(&rt), "No matches");
        assert!(!has(&rt, "find-retry"));
    }
}
