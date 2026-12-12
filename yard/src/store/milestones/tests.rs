use super::*;
use crate::store::testing::{store, ticket};
use crate::store::{NewTicket, TicketKind};
use crate::types::{TicketId, Tier};

const MIGRATION: &str = "202612112000_milestones";

/// A store migrated up to this ticket's migration, holding `rows` as
/// (repo, title, milestone), then migrated the rest of the way.
fn migrated_from(rows: &[(&str, &str, Option<&str>)]) -> Store {
    migrated_with(rows, |_| {})
}

/// As [`migrated_from`], with `before` run on the store just before the
/// migration, to put in rows the old schema allowed.
fn migrated_with(rows: &[(&str, &str, Option<&str>)], before: impl FnOnce(&Store)) -> Store {
    let (store, _clock) = store();
    let old = Store {
        conn: rusqlite::Connection::open_in_memory().unwrap(),
        clock: store.clock.clone(),
        ending: Default::default(),
        runner_up: std::cell::Cell::new(true),
        routing: Default::default(),
        hints: Default::default(),
        redactor: None,
        held: None,
        only_marked: Default::default(),
        branch_heads: None,
        tools_repo: None,
        activation: None,
        caller: None,
        caller_job: None,
        once_days: 7,
        keep_hosts: Default::default(),
        last_settings: Default::default(),
        forms: Default::default(),
        instance: crate::store::next_instance(),
    };
    let all = crate::store::MIGRATIONS;
    let upto = all.iter().position(|(name, _)| *name == MIGRATION).unwrap();
    old.migrate_with(&all[..upto]).unwrap();
    for (repo, title, milestone) in rows {
        old.conn
            .execute(
                "INSERT INTO tickets (repo, title, body, state, kind, internal, created_at,
                     tier, filed_by, milestone)
                 VALUES (?1, ?2, '', 'open', 'task', 0, 1, 'normal', 'surveyor', ?3)",
                params![repo, title, milestone],
            )
            .unwrap();
    }
    before(&old);
    old.migrate().unwrap();
    old
}

fn ranks(store: &Store) -> Vec<(String, String, i64)> {
    store
        .milestone_list(None)
        .unwrap()
        .into_iter()
        .map(|row| (row.repo, row.name, row.rank))
        .collect()
}

fn owned(rows: &[(&str, &str, i64)]) -> Vec<(String, String, i64)> {
    rows.iter()
        .map(|(repo, name, rank)| (repo.to_string(), name.to_string(), *rank))
        .collect()
}

fn in_repo(store: &Store, repo: &str, title: &str, milestone: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: repo.to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let id = store.new_ticket(&new).unwrap().id;
    store.set_milestone(id, Some(milestone)).unwrap();
    id
}

const W: &str = "example/widgets";

#[test]
fn a_series_word_gives_its_area_label() {
    let cases = [
        ("Console 62: a page", Some("area:console")),
        ("Worker W9: a fix", Some("area:worker")),
        ("Review rounds 3: a cap", Some("area:review-rounds")),
        ("RR11: a diagnosis", Some("area:rr")),
        ("docs: a typo", None),
        ("Host fails test: on the Mac", None),
        ("No colon 4 here", None),
        ("12: only a number", None),
    ];
    for (title, label) in cases {
        assert_eq!(series_label(title).as_deref(), label, "{title}");
    }
}

#[test]
fn the_migration_labels_series_words_and_ranks_milestones_by_first_use() {
    let store = migrated_from(&[
        (W, "Console 62: a page", Some("v3")),
        (W, "docs: a typo", Some("v1")),
        (W, "Review rounds 3: a cap", None),
        (W, "Worker W9: a fix", Some("v2")),
        (W, "RR11: again", Some("v1")),
    ]);
    let tickets = store.list_tickets().unwrap();
    let got: Vec<(&str, Vec<String>)> = tickets
        .iter()
        .map(|t| (t.title.as_str(), t.labels.clone()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("Console 62: a page", vec!["area:console".to_string()]),
            ("docs: a typo", vec![]),
            (
                "Review rounds 3: a cap",
                vec!["area:review-rounds".to_string()]
            ),
            ("Worker W9: a fix", vec!["area:worker".to_string()]),
            ("RR11: again", vec!["area:rr".to_string()]),
        ]
    );
    // Used out of name order: v3 first, then v1, then v2.
    assert_eq!(
        ranks(&store),
        owned(&[(W, "v3", 1), (W, "v1", 2), (W, "v2", 3)])
    );
}

#[test]
fn the_config_list_seeds_the_order_once_then_first_use_follows() {
    let store = migrated_from(&[
        (W, "a", Some("v3")),
        (W, "b", Some("v1")),
        (W, "c", Some("v2")),
    ]);
    let config = Milestones::from([(W.to_string(), vec!["v2".to_string(), "v9".to_string()])]);
    store.seed_milestones(&config).unwrap();
    assert_eq!(
        ranks(&store),
        owned(&[(W, "v2", 1), (W, "v9", 2), (W, "v3", 3), (W, "v1", 4)])
    );
    // Read once: a later list changes nothing.
    let later = Milestones::from([(W.to_string(), vec!["v1".to_string()])]);
    store.seed_milestones(&later).unwrap();
    assert_eq!(ranks(&store)[0], (W.to_string(), "v2".to_string(), 1));
}

/// Two opens both see the mark; the first seeds, and a rank command lands
/// before the second takes the lock. The second must not seed again.
#[test]
fn an_open_that_waited_for_the_lock_does_not_seed_again() {
    use crate::ports::clock::SystemClock;
    use std::sync::Arc;
    let dir = crate::testing::TempDir::new("milestones", "seed");
    let path = dir.path().join("yard.db");
    let first = Store::open(&path, Arc::new(SystemClock)).unwrap();
    in_repo(&first, W, "a", "v1");
    in_repo(&first, W, "b", "v2");
    let second = Store::open(&path, Arc::new(SystemClock)).unwrap();
    // The second has read the mark; the first then seeds and commits before
    // the second takes the lock.
    assert!(second.milestones_pending().unwrap());
    first.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    first
        .conn
        .execute("DELETE FROM milestones_config_pending", [])
        .unwrap();
    first.conn.execute_batch("COMMIT").unwrap();
    let config = Milestones::from([(W.to_string(), vec!["v2".to_string(), "v1".to_string()])]);
    second.seed_milestones_locked(&config).unwrap();
    assert_eq!(ranks(&second), owned(&[(W, "v1", 1), (W, "v2", 2)]));
}

#[test]
fn a_milestone_named_later_is_ranked_last() {
    let (store, _) = store();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    store.set_milestone(first, Some("v2")).unwrap();
    store.set_milestone(second, Some("v1")).unwrap();
    store.set_milestone(first, Some("v2")).unwrap();
    assert_eq!(ranks(&store), owned(&[(W, "v2", 1), (W, "v1", 2)]));
}

#[test]
fn ranking_moves_a_milestone_and_shifts_those_between() {
    let (store, _) = store();
    for name in ["a", "b", "c", "d"] {
        in_repo(&store, W, name, name);
    }
    // Up: d to 2.
    let up = store
        .rank_milestone(None, "d", 2, "surveyor", "d unblocks b")
        .unwrap();
    assert_eq!((up.from, up.to), (4, 2));
    assert_eq!(
        ranks(&store),
        owned(&[(W, "a", 1), (W, "d", 2), (W, "b", 3), (W, "c", 4)])
    );
    // Down, past the end: a to the end.
    let down = store
        .rank_milestone(None, "a", 9, "admin", "a can wait")
        .unwrap();
    assert_eq!((down.from, down.to), (1, 4));
    assert_eq!(
        ranks(&store),
        owned(&[(W, "d", 1), (W, "b", 2), (W, "c", 3), (W, "a", 4)])
    );
    assert_eq!(
        store.milestone_events().unwrap(),
        vec![
            serde_json::json!({"repo": W, "name": "d", "from": 4, "to": 2,
                "by": "surveyor", "why": "d unblocks b"}),
            serde_json::json!({"repo": W, "name": "a", "from": 1, "to": 4,
                "by": "admin", "why": "a can wait"}),
        ]
    );
}

#[test]
fn a_lane_an_unknown_name_and_a_missing_why_are_refused() {
    let (store, _) = store();
    in_repo(&store, W, "a", "v1");
    in_repo(&store, W, "b", "v2");
    let refused = |by: &str, name: &str, to: i64, why: &str| {
        store
            .rank_milestone(None, name, to, by, why)
            .unwrap_err()
            .to_string()
    };
    assert!(refused("lane:t-1", "v2", 1, "w").contains("may not rank"));
    assert!(refused("surveyor", "v7", 1, "w").contains("no milestone \"v7\""));
    assert!(refused("surveyor", "v2", 1, " ").contains("--why"));
    assert!(refused("surveyor", "v2", 0, "w").contains("count from 1"));
    assert_eq!(ranks(&store), owned(&[(W, "v1", 1), (W, "v2", 2)]));
    assert!(store.milestone_events().unwrap().is_empty());
}

#[test]
fn two_repos_sharing_a_name_keep_their_own_ranks_and_need_the_repo() {
    let (store, _) = store();
    const G: &str = "example/gadgets";
    in_repo(&store, W, "a", "v1");
    in_repo(&store, W, "b", "v2");
    in_repo(&store, G, "c", "v2");
    in_repo(&store, G, "d", "v1");
    let refused = store
        .rank_milestone(None, "v2", 1, "surveyor", "w")
        .unwrap_err()
        .to_string();
    assert!(refused.contains("--repo"), "{refused}");
    store
        .rank_milestone(Some(W), "v2", 1, "surveyor", "w")
        .unwrap();
    assert_eq!(
        ranks(&store),
        owned(&[(G, "v2", 1), (G, "v1", 2), (W, "v2", 1), (W, "v1", 2)])
    );
    assert_eq!(store.milestone_events().unwrap()[0]["repo"], W);
}

#[test]
fn the_list_counts_open_and_done_and_takes_a_repo() {
    let (store, _) = store();
    const G: &str = "example/gadgets";
    let done = in_repo(&store, W, "a", "v1");
    in_repo(&store, W, "b", "v1");
    in_repo(&store, W, "c", "v2");
    in_repo(&store, G, "d", "v1");
    store.close_ticket(done).unwrap();
    let row = |repo: &str, name: &str, rank, open, done| MilestoneRow {
        repo: repo.to_string(),
        name: name.to_string(),
        rank,
        open,
        done,
    };
    assert_eq!(
        store.milestone_list(None).unwrap(),
        vec![
            row(G, "v1", 1, 1, 0),
            row(W, "v1", 1, 1, 1),
            row(W, "v2", 2, 1, 0)
        ]
    );
    assert_eq!(
        store.milestone_list(Some(G)).unwrap(),
        vec![row(G, "v1", 1, 1, 0)]
    );
}

#[test]
fn a_channel_of_kind_design_is_refused() {
    let (store, _) = store();
    let design = store.conn.execute(
        "INSERT INTO works (slug, name, kind, scope, opened_by, at, last_at)
         VALUES ('d', 'D', 'design', 's', 'surveyor', 1, 1)",
        [],
    );
    assert!(design.is_err());
}

/// A row of the retired kind `design` becomes a plain channel. The old
/// schema's CHECK refuses the kind, so the row is put in with checks off, as
/// a store written before that CHECK could hold it.
#[test]
fn a_channel_of_kind_design_becomes_a_plain_channel() {
    let store = migrated_with(&[], |old| {
        old.conn
            .execute_batch("PRAGMA ignore_check_constraints = ON")
            .unwrap();
        old.conn
            .execute(
                "INSERT INTO works (slug, name, kind, scope, opened_by, at, last_at)
                 VALUES ('d', 'D', 'design', 's', 'surveyor', 1, 1)",
                [],
            )
            .unwrap();
        old.conn
            .execute_batch("PRAGMA ignore_check_constraints = OFF")
            .unwrap();
    });
    let (kind, keeper): (String, Option<String>) = store
        .conn
        .query_row(
            "SELECT kind, keeper FROM works WHERE slug = 'd'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((kind.as_str(), keeper), ("work", None));
}

/// Every file under `dir`, recursively.
fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            // Third-party files: fonts, vendored code.
            if path.file_name().is_some_and(|name| {
                ["node_modules", "fonts", "vendor"].contains(&name.to_str().unwrap_or(""))
            }) {
                continue;
            }
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// The files under `dirs` (relative to the crate) whose text holds `word`
/// as a whole word, any case.
fn naming(dirs: &[&str], word: &str) -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let word = word.to_lowercase();
    dirs.iter()
        .flat_map(|dir| files(&root.join(dir)))
        .filter(|path| {
            let Ok(text) = std::fs::read_to_string(path) else {
                return false;
            };
            text.to_lowercase()
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|token| token == word)
        })
        .collect()
}

#[test]
fn no_code_or_page_names_a_goal() {
    // Spelt in two halves so this file does not name it.
    let word = ["go", "al"].concat();
    assert_eq!(
        naming(&["src", "console"], &word),
        Vec::<std::path::PathBuf>::new()
    );
    let plural = ["go", "als"].concat();
    assert_eq!(
        naming(&["src", "console"], &plural),
        Vec::<std::path::PathBuf>::new()
    );
}

#[test]
fn no_dispatcher_path_reads_a_label() {
    let found = naming(&["src/dispatcher"], "labels");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(root.join("src/dispatcher.rs")).unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert!(!text.contains("labels"));
}
