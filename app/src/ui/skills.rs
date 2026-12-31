//! The skills a message box offers after `/` (console-api.md, The box): the pack as last read,
//! when it is read, and where a `/` or a `/<name>` in a box counts as a skill. The boxes'
//! list, keys and picks are those of `@`, in `compose.rs` and `thread/mention.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use rune::TextEdit;

use super::{State, links, rich};
use crate::client::skills::{self, Pack, Skill};

/// The pack the app holds: the last one read, and the console it is of.
#[derive(Default)]
pub(crate) struct Kept {
    origin: String,
    pack: Option<Rc<Pack>>,
    reading: bool,
}

thread_local! {
    /// The pack the boxes are drawn and edited with, as `display_names` keeps the names.
    static SHOWN: RefCell<Option<Rc<Pack>>> = const { RefCell::new(None) };
}

/// Takes the pack `st` holds for what is drawn and typed from now on.
pub(super) fn set(st: &State) {
    show(st.skills.pack.clone());
}

fn show(pack: Option<Rc<Pack>>) {
    SHOWN.with(|s| *s.borrow_mut() = pack);
}

/// The app is connected to `origin`: its pack is read, unless it has been.
pub(super) fn connected(st: &mut State, origin: &str) {
    if st.skills.origin != origin || st.skills.pack.is_none() {
        read(st, origin.to_owned());
    }
}

/// `/` opened the list: the pack is read again, and the last one shows meanwhile.
pub(super) fn opened(st: &mut State) {
    if let Some(origin) = st.kept() {
        read(st, origin);
    }
}

fn read(st: &mut State, origin: String) {
    if st.skills.origin != origin {
        st.skills = Kept {
            origin: origin.clone(),
            ..Kept::default()
        };
        set(st);
    }
    if st.skills.reading {
        return;
    }
    let of = origin.clone();
    st.skills.reading = super::run(
        st,
        move |fetch| skills::get(fetch, &origin),
        move |st, answer, _| {
            // The app has moved to another console since: its own read is on its way.
            if st.skills.origin != of {
                return;
            }
            st.skills.reading = false;
            match answer {
                Ok(pack) => st.skills.pack = Some(Rc::new(pack)),
                // The last pack stays, and the next connection or `/` reads again.
                Err(e) => eprintln!("yard-app: the skills failed to read: {e:?}"),
            }
            set(st);
        },
    );
}

/// The pack once `yardd` has read it: `None` while the app or `yardd` has yet to.
fn loaded() -> Option<Rc<Pack>> {
    SHOWN.with(|s| {
        s.borrow()
            .clone()
            .filter(|p| !p.configured || p.read_at.is_some())
    })
}

/// Whether no pack has been read yet, so the list says "Loading skills".
pub(super) fn loading() -> bool {
    loaded().is_none()
}

/// The skills `query` narrows the list to.
pub(super) fn choices(query: &str) -> Vec<Skill> {
    loaded().map_or_else(Vec::new, |p| {
        p.choices(query).into_iter().cloned().collect()
    })
}

/// Whether the list stays open on `query`, the text after its `/`.
pub(super) fn open(query: &str) -> bool {
    !query.contains(char::is_whitespace) && (loading() || !choices(query).is_empty())
}

/// Whether a `/` typed at `at` of `edit` opens the list.
pub(super) fn opens(edit: &TextEdit, at: usize) -> bool {
    loaded().is_none_or(|p| p.configured) && counts(edit, at)
}

/// Whether the `/` at `at` of `edit` can start a skill: first in the text or after a space or
/// line break, and in no code or link.
pub(super) fn counts(edit: &TextEdit, at: usize) -> bool {
    let before = &edit.text[..at];
    let line = &before[before.rfind('\n').map_or(0, |i| i + 1)..];
    starts(before)
        // A code mark still open on the line: what is typed after it is meant as code.
        && line.matches('`').count().is_multiple_of(2)
        && match edit.is_rich() {
            true => rich::name_counts(edit, at),
            false => links::skills(&edit.text).contains(&at),
        }
}

/// Whether a `/` after `before` is at the start of a word.
pub(super) fn starts(before: &str) -> bool {
    before.chars().next_back().is_none_or(char::is_whitespace)
}

/// Whether a skill's name ends where `rest` follows it: not in a longer word, a path or a file
/// name.
pub(super) fn ends(rest: &str) -> bool {
    let mut next = rest.chars();
    match next.next() {
        Some('.') => !next.next().is_some_and(char::is_alphanumeric),
        Some(c) => c != '/' && !rich::name_char(c),
        None => true,
    }
}

/// The name among `names` that `text`, what follows a `/`, starts with whole, whatever its case.
pub(super) fn longest<'a>(
    text: &str,
    names: impl IntoIterator<Item = &'a String>,
) -> Option<&'a String> {
    names
        .into_iter()
        .filter(|n| {
            text.get(..n.len())
                .is_some_and(|t| t.eq_ignore_ascii_case(n))
                && ends(&text[n.len()..])
        })
        .max_by_key(|n| n.len())
}

/// The pack's skill that `text`, what follows a `/`, names.
pub(super) fn named(text: &str) -> Option<String> {
    let pack = loaded().filter(|p| p.configured)?;
    longest(text, pack.skills.iter().map(|s| &s.name)).cloned()
}

/// Shows `pack` as the one read, for the tests of the boxes.
#[cfg(test)]
pub(crate) fn show_for_tests(pack: Option<Pack>) {
    show(pack.map(Rc::new));
}
