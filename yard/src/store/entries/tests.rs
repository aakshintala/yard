//! Tests of entries: versions, ending and reviving, the write rule, size,
//! names and scopes, list and history (t-1204).

use std::time::Duration;

use super::*;
use crate::store::testing::store;

fn all() -> EntryScope {
    EntryScope::All
}

fn repo() -> EntryScope {
    EntryScope::Repo("acme/widgets".to_string())
}

#[test]
fn each_set_writes_the_next_version_and_show_reads_any() {
    let (store, clock) = store();
    let first = store
        .set_entry(&all(), "conventions", "design", "one", None, None)
        .unwrap();
    assert_eq!(first.version, Some(1));
    clock.advance(Duration::from_secs(5));
    let second = store
        .set_entry(
            &all(),
            "conventions",
            "coordinator",
            "two",
            Some("clearer"),
            None,
        )
        .unwrap();
    assert_eq!(second.version, Some(2));

    let newest = store.entry(&all(), "conventions", None).unwrap();
    assert_eq!((newest.version, newest.text.as_str()), (2, "two"));
    assert_eq!(newest.by, "coordinator");
    assert_eq!(newest.why.as_deref(), Some("clearer"));
    assert!(newest.ended.is_none());
    let old = store.entry(&all(), "conventions", Some(1)).unwrap();
    assert_eq!(
        (old.version, old.text.as_str(), old.by.as_str()),
        (1, "one", "design")
    );
    assert!(matches!(
        store.entry(&all(), "conventions", Some(3)),
        Err(StoreError::Entry(_))
    ));
    assert!(matches!(
        store.entry(&all(), "missing", None),
        Err(StoreError::NoEntry(_))
    ));
}

#[test]
fn versions_count_per_scope_and_name() {
    let (store, _) = store();
    store
        .set_entry(&all(), "a", "design", "x", None, None)
        .unwrap();
    let b = store
        .set_entry(&all(), "b", "design", "x", None, None)
        .unwrap();
    let role = EntryScope::Role("design".to_string());
    let a_role = store
        .set_entry(&role, "a", "design", "x", None, None)
        .unwrap();
    assert_eq!((b.version, a_role.version), (Some(1), Some(1)));
}

#[test]
fn end_retires_an_entry_and_keeps_its_history() {
    let (store, clock) = store();
    store
        .set_entry(&all(), "state", "design", "v1", None, None)
        .unwrap();
    clock.advance(Duration::from_secs(60));
    let end = store
        .end_entry(&all(), "state", "coordinator", "done with it", None)
        .unwrap();
    assert_eq!(end.kind, EntryRowKind::End);
    assert_eq!((end.version, end.text), (None, None));

    let shown = store.entry(&all(), "state", None).unwrap();
    assert_eq!(shown.text, "v1");
    let ended = shown.ended.unwrap();
    assert_eq!(ended.by, "coordinator");
    assert_eq!(ended.why.as_deref(), Some("done with it"));
    assert_eq!(ended.at, Timestamp(61_000));

    assert!(store.entries(None, false).unwrap().is_empty());
    let every = store.entries(None, true).unwrap();
    assert_eq!(every.len(), 1);
    assert!(every[0].ended.is_some());

    // Ending twice, ending what never was, or with a blank why is refused.
    assert!(matches!(
        store.end_entry(&all(), "state", "design", "again", None),
        Err(StoreError::Entry(_))
    ));
    assert!(matches!(
        store.end_entry(&all(), "never", "design", "why", None),
        Err(StoreError::NoEntry(_))
    ));
    store
        .set_entry(&all(), "live", "design", "x", None, None)
        .unwrap();
    assert!(matches!(
        store.end_entry(&all(), "live", "design", "  ", None),
        Err(StoreError::Entry(_))
    ));
}

#[test]
fn set_on_an_ended_entry_revives_it_with_the_end_between_versions() {
    let (store, _) = store();
    store
        .set_entry(&all(), "state", "design", "v1", None, None)
        .unwrap();
    store
        .end_entry(&all(), "state", "design", "stale", None)
        .unwrap();
    let revived = store
        .set_entry(&all(), "state", "design", "v2", Some("back"), None)
        .unwrap();
    assert_eq!(revived.version, Some(2));
    assert!(store.entry(&all(), "state", None).unwrap().ended.is_none());
    assert_eq!(store.entries(None, false).unwrap().len(), 1);

    let history = store.entry_history(&all(), "state").unwrap();
    let kinds: Vec<_> = history.iter().map(|row| (row.kind, row.version)).collect();
    assert_eq!(
        kinds,
        vec![
            (EntryRowKind::Set, Some(1)),
            (EntryRowKind::End, None),
            (EntryRowKind::Set, Some(2)),
        ]
    );
    assert_eq!(history[1].why.as_deref(), Some("stale"));
}

#[test]
fn the_write_rule_holds_for_each_scope() {
    let scope_role = EntryScope::Role("design".to_string());
    // all: any role.
    assert!(may_write_entry(&all(), "tester", None));
    // A repo: its role only.
    assert!(may_write_entry(&repo(), "widgets", Some("widgets")));
    assert!(!may_write_entry(&repo(), "design", Some("widgets")));
    assert!(!may_write_entry(&repo(), "design", None));
    // A role: itself only.
    assert!(may_write_entry(&scope_role, "design", None));
    assert!(!may_write_entry(&scope_role, "coordinator", None));
    // The owner, admin and a --direct caller: anywhere.
    for by in [OWNER, "admin", "direct:1000"] {
        assert!(may_write_entry(&repo(), by, Some("widgets")));
        assert!(may_write_entry(&scope_role, by, None));
    }

    let (store, _) = store();
    let refused = store.set_entry(&scope_role, "notes", "coordinator", "x", None, None);
    assert!(matches!(refused, Err(StoreError::Entry(_))), "{refused:?}");
    let refused = store.set_entry(&repo(), "notes", "design", "x", None, Some("widgets"));
    assert!(matches!(refused, Err(StoreError::Entry(_))), "{refused:?}");
    store
        .set_entry(&repo(), "notes", "widgets", "x", None, Some("widgets"))
        .unwrap();
    store
        .set_entry(&scope_role, "notes", OWNER, "x", None, None)
        .unwrap();
    // Ending holds to the same rule.
    let refused = store.end_entry(&repo(), "notes", "design", "why", Some("widgets"));
    assert!(matches!(refused, Err(StoreError::Entry(_))), "{refused:?}");
    store
        .end_entry(&repo(), "notes", "widgets", "why", Some("widgets"))
        .unwrap();
    assert_eq!(store.entry_history(&repo(), "notes").unwrap().len(), 2);
}

#[test]
fn a_version_holds_at_most_16_kb_and_some_text() {
    let (store, _) = store();
    let most = "a".repeat(ENTRY_TEXT_MAX);
    store
        .set_entry(&all(), "big", "design", &most, None, None)
        .unwrap();
    let over = "a".repeat(ENTRY_TEXT_MAX + 1);
    assert!(matches!(
        store.set_entry(&all(), "big", "design", &over, None, None),
        Err(StoreError::Entry(_))
    ));
    assert!(matches!(
        store.set_entry(&all(), "blank", "design", " \n", None, None),
        Err(StoreError::Entry(_))
    ));
    assert!(matches!(
        store.set_entry(&all(), "blank", "design", "x", Some(""), None),
        Err(StoreError::Entry(_))
    ));
    assert_eq!(store.entry_history(&all(), "big").unwrap().len(), 1);
}

#[test]
fn names_are_lowercase_letters_digits_and_dashes() {
    for good in ["a", "run-state-2", &"a".repeat(ENTRY_NAME_MAX)] {
        assert!(check_entry_name(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "Caps",
        "under_score",
        "dot.ted",
        "sp ace",
        &"a".repeat(ENTRY_NAME_MAX + 1),
    ] {
        assert!(check_entry_name(bad).is_err(), "{bad}");
    }
    let (store, _) = store();
    assert!(matches!(
        store.set_entry(&all(), "Bad", "design", "x", None, None),
        Err(StoreError::Entry(_))
    ));
}

#[test]
fn scopes_parse_as_all_a_repo_or_a_role() {
    assert_eq!(EntryScope::parse("all"), Ok(EntryScope::All));
    assert_eq!(
        EntryScope::parse("acme/widgets"),
        Ok(EntryScope::Repo("acme/widgets".to_string()))
    );
    assert_eq!(
        EntryScope::parse("design"),
        Ok(EntryScope::Role("design".to_string()))
    );
    for bad in ["", "a/b/c", "/b", "a/", "two words"] {
        assert!(EntryScope::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn list_reads_one_scope_or_every_one() {
    let (store, _) = store();
    store
        .set_entry(&repo(), "b", "widgets", "x", None, Some("widgets"))
        .unwrap();
    store
        .set_entry(&all(), "z", "design", "x", None, None)
        .unwrap();
    store
        .set_entry(&all(), "a", "design", "x", None, None)
        .unwrap();
    store
        .set_entry(&all(), "a", "design", "y", None, None)
        .unwrap();
    let every: Vec<_> = store
        .entries(None, false)
        .unwrap()
        .into_iter()
        .map(|entry| (entry.scope, entry.name, entry.version))
        .collect();
    assert_eq!(
        every,
        vec![
            ("acme/widgets".to_string(), "b".to_string(), 1),
            ("all".to_string(), "a".to_string(), 2),
            ("all".to_string(), "z".to_string(), 1),
        ]
    );
    assert_eq!(store.entries(Some(&all()), false).unwrap().len(), 2);
    assert_eq!(store.entries(Some(&repo()), false).unwrap().len(), 1);
}
