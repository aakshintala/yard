use super::*;
use crate::store::testing::{store, ticket};
use crate::store::{NewTicket, TicketKind};
use crate::values::ids::{TicketId, Tier};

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
fn the_config_list_seeds_the_order_once_then_first_use_follows() {
    let (store, _) = store();
    in_repo(&store, W, "a", "v3");
    in_repo(&store, W, "b", "v1");
    in_repo(&store, W, "c", "v2");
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
    use crate::values::clock::SystemClock;
    use std::sync::Arc;
    let dir = crate::store::testing::TempDir::new("milestones", "seed");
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
