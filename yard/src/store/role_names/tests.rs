use std::sync::Arc;

use super::*;
use crate::store::testing::TempDir;
use crate::values::clock::SystemClock;

#[test]
fn retired_role_read_ignores_historical_lane_senders() {
    let measure = |count: i64| {
        let (mut store, _) = crate::store::testing::store();
        store
            .conn
            .execute(
                "WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x < ?1)
             INSERT INTO posts (at, sender, addressee, kind, body)
             SELECT 1, 'lane-t-' || x, 'owner', 'post', 'old' FROM n",
                [count],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO posts (at, sender, addressee, kind, body) VALUES
             (1, 'lane-t-0001', 'owner', 'post', 'old'),
             (1, 'lane-t-0', 'owner', 'post', 'old'),
             (1, 'lane-t-9223372036854775808', 'owner', 'post', 'old'),
             (1, 'lane-t-2x', 'owner', 'post', 'old')",
                [],
            )
            .unwrap();
        let work = crate::store::testing::count_work(&mut store);
        assert_eq!(
            store.retired_roles(&[]).unwrap(),
            ["lane-t-0", "lane-t-2x", "lane-t-9223372036854775808"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        );
        work.taken()
    };
    let (small, big) = (measure(1000), measure(10000));
    assert!(big.1 * 5 <= small.1.max(1) * 6, "{small:?} vs {big:?}");
}

const ROLES: [&str; 3] = ["flywheel", "surveyor", "switchyard"];

fn store() -> (Store, TempDir) {
    let dir = TempDir::new("role-names", "rules");
    let store = Store::open(&dir.join("yard.db"), Arc::new(SystemClock)).unwrap();
    (store, dir)
}

fn refused(store: &Store, role: &str, name: &str) -> String {
    store
        .set_role_name(role, name, &ROLES)
        .unwrap_err()
        .to_string()
}

#[test]
fn a_name_keeps_its_form_and_takes_no_reserved_word_or_other_roles_name() {
    let (store, _dir) = store();
    for (name, why) in [
        ("", "1 to 24"),
        (&"a".repeat(25), "1 to 24"),
        ("Lan_tern", "ASCII letters"),
        ("Lantérn", "ASCII letters"),
        ("Lan\ntern", "ASCII letters"),
        (" Lantern", "either end"),
        ("Lantern ", "either end"),
    ] {
        let reason = refused(&store, "flywheel", name);
        assert!(reason.contains(why), "{name:?}: {reason}");
    }
    for word in ["owner", "Admin", "YARD", "yardd", "You", "all"] {
        let reason = refused(&store, "flywheel", word);
        assert!(reason.contains("reserved"), "{word}: {reason}");
    }
    let reason = refused(&store, "flywheel", "Surveyor");
    assert!(reason.contains("id of the role surveyor"), "{reason}");
    assert!(store.role_names().unwrap().is_empty());

    store
        .set_role_name("surveyor", "Old Lantern-2", &ROLES)
        .unwrap();
    let reason = refused(&store, "flywheel", "old lantern-2");
    assert!(reason.contains("name of the role surveyor"), "{reason}");
    // A role's own id and its own name, in any case, are its to take.
    store.set_role_name("flywheel", "Flywheel", &ROLES).unwrap();
    store
        .set_role_name("surveyor", "OLD LANTERN-2", &ROLES)
        .unwrap();
    store
        .set_role_name("switchyard", &"a".repeat(24), &ROLES)
        .unwrap();
}

#[test]
fn a_label_is_the_name_else_the_id_and_clearing_gives_the_id_back() {
    let (store, _dir) = store();
    store.set_role_name("flywheel", "lantern", &ROLES).unwrap();
    let labels = store.labels().unwrap();
    assert_eq!(labels.label("flywheel"), "lantern");
    // A name starts a sentence as written; an id is capitalised.
    assert_eq!(labels.start("flywheel"), "lantern");
    assert_eq!(labels.label("surveyor"), "surveyor");
    assert_eq!(labels.start("surveyor"), "Surveyor");
    assert!(store.clear_role_name("flywheel").unwrap());
    assert!(!store.clear_role_name("flywheel").unwrap());
    assert_eq!(store.labels().unwrap().label("flywheel"), "flywheel");
}

#[test]
fn a_marked_text_is_worded_with_the_labels_it_is_given() {
    let (store, _dir) = store();
    store.set_role_name("flywheel", "Lantern", &ROLES).unwrap();
    let marks = Labels::marks();
    let text = format!(
        "{} waits on {}, says {}.",
        marks.start("surveyor"),
        marks.label("surveyor"),
        marks.label("flywheel")
    );
    let named = store.labels().unwrap().word(&text);
    assert_eq!(named, "Surveyor waits on surveyor, says Lantern.");
    let ids = Labels::default().word(&text);
    assert_eq!(ids, "Surveyor waits on surveyor, says flywheel.");
}

/// A role removed keeps its name for when it is added again, until another
/// role takes it.
#[test]
fn a_name_kept_for_a_removed_role_goes_to_the_role_that_takes_it() {
    let (store, _dir) = store();
    store.set_role_name("flywheel", "Lantern", &ROLES).unwrap();
    let left = ["surveyor", "switchyard"];
    store.set_role_name("surveyor", "lantern", &left).unwrap();
    // Flywheel is added again.
    store.free_role_ids(&ROLES).unwrap();
    let names = store.role_names().unwrap();
    assert_eq!(names.len(), 1, "{names:?}");
    assert_eq!(names["surveyor"], "lantern");
}

#[test]
fn a_role_added_under_an_id_another_role_shows_takes_it() {
    let (store, _dir) = store();
    store.set_role_name("flywheel", "Lantern", &ROLES).unwrap();
    store.set_role_name("surveyor", "Surveyor", &ROLES).unwrap();
    store.free_role_ids(&ROLES).unwrap();
    assert_eq!(store.role_names().unwrap().len(), 2);
    store
        .free_role_ids(&["flywheel", "surveyor", "lantern"])
        .unwrap();
    let names = store.role_names().unwrap();
    assert_eq!(names.len(), 1, "{names:?}");
    // Its own id is a role's to keep.
    assert_eq!(names["surveyor"], "Surveyor");
}

/// A request that read the config before a reload does not take the id of
/// the role the reload added.
#[test]
fn a_name_is_checked_against_the_roles_of_the_latest_reload() {
    let (store, _dir) = store();
    let reloaded = ["flywheel", "surveyor", "switchyard", "lantern"];
    store
        .record_config_reloaded("admin", &[], &reloaded, &[])
        .unwrap();
    let reason = refused(&store, "flywheel", "Lantern");
    assert!(reason.contains("id of the role lantern"), "{reason}");
}
