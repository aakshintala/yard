//! The names roles are shown by (console-api.md, Display names): a role's display name, else its
//! id. What is sent and stored is always the id. Here are the names the frame is drawn with, and
//! the match that reads a name typed after `@` (app.md, Role names).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use super::compose::ALL;
use crate::client::nav::Nav;

/// Each role that has a display name: its id and the name.
pub(crate) type Display = BTreeMap<String, String>;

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

/// Whether `text` is "all", whatever its case. It names every role, so a role shown by that name
/// is never written by it, only by its id (Role names).
fn is_all(text: &str) -> bool {
    text.eq_ignore_ascii_case(ALL)
}

/// A mention of `role` as a box writes it: `@` and its display name, else its id.
pub(super) fn mention(role: &str, names: &Display) -> String {
    let name = names.get(role).filter(|n| !is_all(n));
    format!("@{}", name.map_or(role, String::as_str))
}

/// Whether `text` starts `of`, whatever the case.
fn starts(of: &str, text: &str) -> bool {
    of.to_lowercase().starts_with(&text.to_lowercase())
}

/// Whether the `@` list lists `role` for the letters `q`: they start its id, its display name, or
/// any later word of its display name (Role names).
pub(super) fn listed(role: &str, names: &Display, q: &str) -> bool {
    starts(role, q)
        || names
            .get(role)
            .is_some_and(|n| word_starts(n).any(|at| starts(&n[at..], q)))
}

/// The places a word of a name starts at: its start, and each place after a space or a hyphen.
fn word_starts(name: &str) -> impl Iterator<Item = usize> + '_ {
    std::iter::once(0).chain(name.match_indices([' ', '-']).map(|(at, _)| at + 1))
}

/// Every run of whole words of a name: from a word's start to a word's end, with the separators
/// the name has between them.
fn runs(name: &str) -> Vec<&str> {
    let ends: Vec<usize> = name
        .match_indices([' ', '-'])
        .map(|(at, _)| at)
        .chain([name.len()])
        .collect();
    word_starts(name)
        .flat_map(|from| {
            ends.iter()
                .filter(move |&&to| to > from)
                .map(move |&to| &name[from..to])
        })
        .collect()
}

/// Each run of words that exactly one role's display name holds, lower-cased, with that role.
/// A run two or more roles hold names nobody (Role names).
fn unique<'a>(ids: &'a [String], names: &Display) -> Vec<(String, &'a str, bool)> {
    let mut holders: BTreeMap<String, Vec<&'a str>> = BTreeMap::new();
    for id in ids {
        let Some(name) = names.get(id) else {
            continue;
        };
        let own: BTreeSet<String> = runs(name).into_iter().map(str::to_lowercase).collect();
        for run in own {
            holders.entry(run).or_default().push(id.as_str());
        }
    }
    holders
        .into_iter()
        .filter(|(run, by)| by.len() == 1 && !is_all(run))
        .map(|(run, by)| (run, by[0], true))
        .collect()
}

/// Each way to write a role: the text, the id, and whether the text is its display name.
fn keys<'a>(ids: &'a [String], names: &Display) -> Vec<(String, &'a str, bool)> {
    ids.iter()
        .flat_map(|id| {
            let name = names
                .get(id)
                .filter(|n| !is_all(n))
                .map(|n| (n.clone(), id.as_str(), true));
            name.into_iter().chain([(id.clone(), id.as_str(), false)])
        })
        .collect()
}

/// Every way to write a role that `@` can take: its names and ids, and the unique runs of words.
fn every<'a>(ids: &'a [String], names: &Display) -> Vec<(String, &'a str, bool)> {
    let mut all = keys(ids, names);
    all.extend(unique(ids, names));
    all
}

/// A role's name or id written at the start of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Match<'a> {
    pub(crate) id: &'a str,
    /// The bytes of the text it takes.
    pub(crate) len: usize,
    /// It is the display name that is written, not the id.
    pub(crate) named: bool,
}

/// Whether `c`, right after a name or an id, runs it on into another word. A hyphen and an
/// underscore are punctuation after a display name (`named`), and part of an id's word.
pub(super) fn runs_on(c: char, named: bool) -> bool {
    c.is_alphanumeric() || (!named && (c == '-' || c == '_'))
}

/// The longest of `ways` that `text` starts with and that ends there: nothing follows, or a space
/// or punctuation does ([`runs_on`]). A name is read whatever its case, and so is an id unless
/// `exact_ids`; "all" is read whatever its case even then.
fn best<'a>(ways: &[(String, &'a str, bool)], text: &str, exact_ids: bool) -> Option<Match<'a>> {
    let mut best: Option<Match<'a>> = None;
    for (key, id, named) in ways {
        // The bytes of `text` the way takes: its own length, which differs from the key's when
        // a letter changes length in lower case.
        let len = match exact_ids && !named && !is_all(key) {
            true => text.starts_with(key.as_str()).then_some(key.len()),
            false => folded_len(text, key),
        };
        let Some(len) = len else {
            continue;
        };
        let ends = !text[len..]
            .chars()
            .next()
            .is_some_and(|c| runs_on(c, *named));
        // A role's name may be its own id: the name is taken.
        if ends && best.is_none_or(|b| len > b.len) {
            best = Some(Match {
                id,
                len,
                named: *named,
            });
        }
    }
    best
}

/// The end, in bytes of `text`, of the text that is `key` whatever its case, if `text` starts
/// with it. Each prefix is lower-cased whole, so a letter that changes length in lower case
/// is matched as the letter it is.
fn folded_len(text: &str, key: &str) -> Option<usize> {
    let want = key.to_lowercase();
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        let got = text[..end].to_lowercase();
        if got == want {
            return Some(end);
        }
        if !want.starts_with(&got) {
            return None;
        }
    }
    None
}

/// The longest display name or id that `text` starts with and that ends there, else the longest
/// run of words one role holds ([`unique`]). A full name or an id always wins over a run.
pub(super) fn longest<'a>(
    text: &str,
    ids: &'a [String],
    names: &Display,
    exact_ids: bool,
) -> Option<Match<'a>> {
    best(&keys(ids, names), text, exact_ids).or_else(|| best(&unique(ids, names), text, exact_ids))
}

/// Whether `text`, whole, is a display name or a run of words the matcher reads as one: not an id.
pub(super) fn is_named(text: &str, ids: &[String], names: &Display) -> bool {
    longest(text, ids, names, false).is_some_and(|m| m.named && m.len == text.len())
}

/// Whether `text` could still grow into a longer name, id or run of words.
pub(super) fn waiting(text: &str, ids: &[String], names: &Display) -> bool {
    every(ids, names)
        .iter()
        .any(|(key, _, _)| key.len() > text.len() && starts(key, text))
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
/// space or the end, and at other punctuation only when it was held for a longer name.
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
        every(ids, names)
            .iter()
            .any(|(k, _, _)| k.len() > m.len && starts(k, written))
    };
    match m.named || rest.starts_with(' ') || (ended && rest.is_empty()) || held() {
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
        // An id settles on a space or when the name ends, but not on punctuation alone.
        assert_eq!(read("design ", false), role("design", 6));
        assert_eq!(read("design,", false), Some(None));
        assert_eq!(read("design", true), role("design", 6));
    }

    /// Reads `text` against the roles `ids` and `names`, as [`typed`] does.
    fn read_in(
        ids: &[String],
        names: &Display,
        text: &str,
        ended: bool,
    ) -> Option<Option<(String, usize)>> {
        match typed(text, ids, names, false, ended) {
            Typed::Wait => None,
            Typed::Role(m) => Some(Some((m.id.to_owned(), m.len))),
            Typed::Nothing => Some(None),
        }
    }

    /// Three roles, with `chief` shown as `name` and the other two with no display name. No id is
    /// a word of a name, so a word is read as a run and not as an id.
    fn one(name: &str) -> (Vec<String>, Display) {
        let ids = vec![
            "sunrise".to_owned(),
            "chief".to_owned(),
            "design".to_owned(),
        ];
        let names = [("chief".to_owned(), name.to_owned())].into();
        (ids, names)
    }

    fn role(id: &str, len: usize) -> Option<Option<(String, usize)>> {
        Some(Some((id.to_owned(), len)))
    }

    #[test]
    fn a_last_word_names_its_role_whatever_its_case() {
        let (ids, names) = one("Chief Night Owl");
        assert_eq!(read_in(&ids, &names, "owl ", false), role("chief", 3));
        assert_eq!(read_in(&ids, &names, "OWL,", false), role("chief", 3));
        assert_eq!(read_in(&ids, &names, "owl", true), role("chief", 3));
        assert_eq!(read_in(&ids, &names, "Night Owl ", false), role("chief", 9));
        assert_eq!(read_in(&ids, &names, "night owl-", false), role("chief", 9));
        assert_eq!(read_in(&ids, &names, "chief night owl", false), None);
        assert_eq!(
            read_in(&ids, &names, "chief night owl", true),
            role("chief", 15)
        );
    }

    #[test]
    fn a_word_two_roles_hold_names_nobody_and_both_are_listed() {
        let ids = vec!["chief".to_owned(), "design".to_owned()];
        let names: Display = [
            ("chief".to_owned(), "Night Owl".to_owned()),
            ("design".to_owned(), "Keeper Owl".to_owned()),
        ]
        .into();
        assert_eq!(read_in(&ids, &names, "owl ", false), Some(None));
        assert_eq!(read_in(&ids, &names, "owl", true), Some(None));
        assert_eq!(read_in(&ids, &names, "keeper x", false), role("design", 6));
        assert!(listed("chief", &names, "owl"));
        assert!(listed("design", &names, "owl"));
    }

    #[test]
    fn an_id_beats_another_roles_word() {
        let ids = vec!["night".to_owned(), "chief".to_owned()];
        let names: Display = [("chief".to_owned(), "Chief Night Owl".to_owned())].into();
        assert_eq!(read_in(&ids, &names, "night", true), role("night", 5));
        assert_eq!(read_in(&ids, &names, "night x", false), role("night", 5));
    }

    #[test]
    fn a_full_name_still_wins_over_a_run() {
        let (ids, names) = one("Night Owl");
        assert_eq!(read_in(&ids, &names, "Night Owl ", false), role("chief", 9));
        assert_eq!(read_in(&ids, &names, "Owl ", false), role("chief", 3));
    }

    #[test]
    fn a_run_waits_for_its_next_word_and_settles_when_ruled_out() {
        let (ids, names) = one("Chief Night Owl");
        assert_eq!(read_in(&ids, &names, "Night ", false), None);
        assert_eq!(read_in(&ids, &names, "Night x", false), role("chief", 5));
        assert_eq!(read_in(&ids, &names, "Night", true), role("chief", 5));
    }

    #[test]
    fn a_word_followed_by_punctuation_counts_and_one_inside_a_word_does_not() {
        let (ids, names) = one("Chief Night Owl");
        assert_eq!(read_in(&ids, &names, "Owl,", false), role("chief", 3));
        assert_eq!(read_in(&ids, &names, "Owlet ", false), Some(None));
        assert_eq!(read_in(&ids, &names, "Owlet", true), Some(None));
        assert_eq!(read_in(&ids, &names, "wl ", false), Some(None));
    }

    #[test]
    fn a_word_matches_whatever_the_case_of_non_ascii_letters() {
        // "ÉLODIE " is no start of the full name, so the box does not wait for more of it.
        let (ids, names) = one("Park Élodie");
        assert_eq!(read_in(&ids, &names, "ÉLODIE ", false), role("chief", 7));
        assert_eq!(read_in(&ids, &names, "élodie ", false), role("chief", 7));
        assert_eq!(
            read_in(&ids, &names, "PARK ÉLODIE ", false),
            role("chief", 12)
        );
        assert_eq!(read_in(&ids, &names, "ÉLODI ", false), Some(None));
    }

    #[test]
    fn a_word_of_a_name_is_listed_from_its_start_and_not_mid_word() {
        let (_, names) = one("Chief Night Owl");
        assert!(listed("chief", &names, "ow"));
        assert!(listed("chief", &names, "night o"));
        assert!(!listed("chief", &names, "hief n"));
        assert!(!listed("chief", &names, "wl"));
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
