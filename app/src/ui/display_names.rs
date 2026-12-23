//! The names roles are shown by (console-api.md, Display names): a role's display name, else its
//! id. What is sent and stored is always the id. Here are the names the frame is drawn with, and
//! the match that reads a name typed after `@` (app.md, Role names).

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::client::nav::Nav;

/// Each role that has a display name: its id and the name.
pub type Display = BTreeMap<String, String>;

thread_local! {
    /// The names of the nav the frame is drawn with, so every label reads them the same way.
    static SHOWN: RefCell<Display> = RefCell::default();
}

/// Takes the names of `nav` for what is drawn from now on.
pub(super) fn set(nav: Option<&Nav>) {
    let names = nav.map(Nav::display_names).unwrap_or_default();
    SHOWN.with(|s| *s.borrow_mut() = names);
}

/// The display name of `role`, when it has one.
pub(super) fn shown(role: &str) -> Option<String> {
    SHOWN.with(|s| s.borrow().get(role).cloned())
}

/// Every display name the frame is drawn with.
pub(super) fn all() -> Display {
    SHOWN.with(|s| s.borrow().clone())
}

/// A mention of `role` as a box writes it: `@` and its display name, else its id.
pub(super) fn mention(role: &str, names: &Display) -> String {
    format!("@{}", names.get(role).map_or(role, String::as_str))
}

/// Whether `text` starts `of`, whatever the case.
fn starts(of: &str, text: &str) -> bool {
    of.to_lowercase().starts_with(&text.to_lowercase())
}

/// Whether a picker lists `role` for the letters `q`: they start its id or its display name.
pub(super) fn listed(role: &str, names: &Display, q: &str) -> bool {
    starts(role, q) || names.get(role).is_some_and(|n| starts(n, q))
}

/// Each way to write a role: the text, the id, and whether the text is its display name.
fn keys<'a>(
    ids: &'a [String],
    names: &'a Display,
) -> impl Iterator<Item = (&'a str, &'a str, bool)> {
    ids.iter().flat_map(move |id| {
        let name = names.get(id).map(|n| (n.as_str(), id.as_str(), true));
        name.into_iter().chain([(id.as_str(), id.as_str(), false)])
    })
}

/// A role's name or id written at the start of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Match<'a> {
    pub id: &'a str,
    /// The bytes of the text it takes.
    pub len: usize,
    /// It is the display name that is written, not the id.
    pub named: bool,
}

/// Whether `c`, right after a name or an id, runs it on into another word. A hyphen and an
/// underscore are punctuation after a display name (`named`), and part of an id's word.
pub(super) fn runs_on(c: char, named: bool) -> bool {
    c.is_alphanumeric() || (!named && (c == '-' || c == '_'))
}

/// The longest display name or id that `text` starts with and that ends there: nothing follows,
/// or a space or punctuation does ([`runs_on`]). A name is read whatever its case, and so is an
/// id unless `exact_ids`.
pub(super) fn longest<'a>(
    text: &str,
    ids: &'a [String],
    names: &'a Display,
    exact_ids: bool,
) -> Option<Match<'a>> {
    let mut best: Option<Match<'a>> = None;
    for (key, id, named) in keys(ids, names) {
        let Some(head) = text.get(..key.len()) else {
            continue;
        };
        let same = match exact_ids && !named {
            true => head == key,
            false => head.eq_ignore_ascii_case(key),
        };
        let ends = !text[key.len()..]
            .chars()
            .next()
            .is_some_and(|c| runs_on(c, named));
        // A role's name may be its own id: the name is taken.
        if same && ends && best.is_none_or(|b| key.len() > b.len) {
            best = Some(Match {
                id,
                len: key.len(),
                named,
            });
        }
    }
    best
}

/// Whether `text` could still grow into a longer name or id.
pub(super) fn waiting(text: &str, ids: &[String], names: &Display) -> bool {
    keys(ids, names).any(|(key, _, _)| key.len() > text.len() && starts(key, text))
}

/// Whether a picker stays open on the text typed after its `@`: while it may still become a
/// longer name or id, else one word, or a name or an id that nothing follows. Punctuation after a
/// whole one ends it (D-1448-1).
pub(super) fn open(text: &str, ids: &[String], names: &Display) -> bool {
    !text.contains('\n')
        && (waiting(text, ids, names)
            || match longest(text, ids, names, false) {
                Some(m) => m.len == text.len(),
                None => !text.contains(char::is_whitespace),
            })
}

/// What to make of the text typed after an `@`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Typed<'a> {
    /// It may still become a longer name, or its end has not come.
    Wait,
    /// It names a role: the first `len` bytes become the pill, and the rest stays text.
    Role(Match<'a>),
    /// It names nobody.
    Nothing,
}

/// Reads `text`, typed after an `@`. `ended` when no more of it is coming: the caret left, or it
/// is being sent. A display name becomes a role at a space, punctuation or the end; an id at a
/// space, and at the others only when it was held for a longer name.
pub(super) fn typed<'a>(
    text: &str,
    ids: &'a [String],
    names: &'a Display,
    exact_ids: bool,
    ended: bool,
) -> Typed<'a> {
    if !ended && waiting(text, ids, names) {
        return Typed::Wait;
    }
    let Some(m) = longest(text, ids, names, exact_ids) else {
        return Typed::Nothing;
    };
    let rest = &text[m.len..];
    if rest.is_empty() && !ended {
        return Typed::Wait;
    }
    let held = || {
        let written = &text[..m.len];
        keys(ids, names).any(|(k, _, _)| k.len() > m.len && starts(k, written))
    };
    match m.named || rest.starts_with(' ') || held() {
        true => Typed::Role(m),
        false => Typed::Nothing,
    }
}

/// A place as `yardd` writes it, with a role's name where it writes its id: "Direct · <role>",
/// or the role of a split.
pub(super) fn place(place: &str) -> String {
    if let Some(role) = place.strip_prefix("Direct · ") {
        return format!(
            "Direct · {}",
            shown(role).unwrap_or_else(|| role.to_owned())
        );
    }
    shown(place).unwrap_or_else(|| place.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles() -> (Vec<String>, Display) {
        let ids = vec!["night".to_owned(), "chief".to_owned(), "design".to_owned()];
        let names = [("chief".to_owned(), "Night Owl".to_owned())].into();
        (ids, names)
    }

    fn read(text: &str, ended: bool) -> Option<Option<(String, usize)>> {
        let (ids, names) = roles();
        match typed(text, &ids, &names, false, ended) {
            Typed::Wait => None,
            Typed::Role(m) => Some(Some((m.id.to_owned(), m.len))),
            Typed::Nothing => Some(None),
        }
    }

    #[test]
    fn the_longest_name_wins_and_a_partial_one_is_nobody() {
        let role = |id: &str, len| Some(Some((id.to_owned(), len)));
        assert_eq!(read("Night ", false), None);
        assert_eq!(read("night owl", false), None);
        assert_eq!(read("Night Owl ", false), role("chief", 9));
        assert_eq!(read("NIGHT OWL,", false), role("chief", 9));
        assert_eq!(read("Night o", false), None);
        assert_eq!(read("Night ok", false), role("night", 5));
        assert_eq!(read("Night,", false), role("night", 5));
        // Punctuation after a whole name or id ends the picker's query with it.
        let (ids, names) = roles();
        assert!(open("Night", &ids, &names));
        assert!(!open("Night,", &ids, &names));
        assert!(!open("design.", &ids, &names));
        assert_eq!(read("Night Owl-", false), role("chief", 9));
        assert_eq!(read("Night Owl_", true), role("chief", 9));
        // An id is not ended by either.
        assert_eq!(read("design-", true), Some(None));
        assert_eq!(read("design_", true), Some(None));
        assert_eq!(read("Night", true), role("night", 5));
        assert_eq!(read("Night Ow", true), role("night", 5));
        assert_eq!(read("Night Owls ", false), role("night", 5));
        assert_eq!(read("Nigh ", false), Some(None));
        // An id with nothing longer waiting is a pill at a space, as before, and only there.
        assert_eq!(read("design ", false), role("design", 6));
        assert_eq!(read("design,", false), Some(None));
        assert_eq!(read("design", true), Some(None));
    }

    #[test]
    fn a_place_reads_with_the_name() {
        SHOWN.with(|s| *s.borrow_mut() = roles().1);
        assert_eq!(place("Direct · chief"), "Direct · Night Owl");
        assert_eq!(place("chief"), "Night Owl");
        assert_eq!(place("#eval"), "#eval");
        SHOWN.with(|s| s.borrow_mut().clear());
        assert_eq!(place("Direct · chief"), "Direct · chief");
    }
}
