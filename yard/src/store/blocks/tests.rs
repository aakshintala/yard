use std::time::Duration;

use super::*;
use crate::store::testing::{store, ticket};

fn mins(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

/// `(ticket, blocked_by, open)` of every row, oldest first.
fn rows(store: &Store) -> Vec<(TicketId, TicketId, bool)> {
    store
        .block_rows()
        .unwrap()
        .into_iter()
        .map(|(ticket, by, _, ended)| (ticket, by, ended.is_none()))
        .collect()
}

fn line(report: &BlockedReport, by: TicketId) -> &BlockedStat {
    report.blocked.iter().find(|l| l.ticket == by).unwrap()
}

#[test]
fn an_edge_opens_a_row_at_ticket_new_and_at_block_and_twice_makes_one() {
    let (store, _) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[a]).id;
    assert_eq!(rows(&store), [(b, a, true)]);
    let c = ticket(&store, "c", &[]).id;
    store.block(c, a).unwrap();
    store.block(c, a).unwrap();
    assert_eq!(rows(&store), [(b, a, true), (c, a, true)]);
}

#[test]
fn a_row_ends_at_the_blockers_close_at_unblock_and_at_the_blocked_tickets_close() {
    let (store, clock) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[a]).id;
    let c = ticket(&store, "c", &[]).id;
    store.block(c, a).unwrap();
    let d = ticket(&store, "d", &[]).id;
    let e = ticket(&store, "e", &[d]).id;
    clock.advance(mins(5));
    store.unblock(c, a).unwrap();
    assert_eq!(rows(&store), [(b, a, true), (c, a, false), (e, d, true)]);
    store.close_ticket(a).unwrap();
    assert_eq!(rows(&store), [(b, a, false), (c, a, false), (e, d, true)]);
    store.close_ticket(e).unwrap();
    assert!(rows(&store).iter().all(|(_, _, open)| !open));
    let ended = store.block_rows().unwrap()[0].3.unwrap();
    assert_eq!(ended, Timestamp(1_000 + 5 * 60_000));
}

#[test]
fn an_edge_added_with_either_ticket_closed_is_refused_and_opens_no_row() {
    let (store, _) = store();
    let closed = ticket(&store, "closed", &[]).id;
    store.close_ticket(closed).unwrap();
    let open = ticket(&store, "open", &[closed]).id;
    let other = ticket(&store, "other", &[]).id;
    let refused = store.block(other, closed).unwrap_err();
    assert!(refused.to_string().contains("is closed"), "{refused}");
    let done = ticket(&store, "done", &[]).id;
    store.close_ticket(done).unwrap();
    let refused = store.block(done, open).unwrap_err();
    assert!(refused.to_string().contains("is closed"), "{refused}");
    assert_eq!(rows(&store), []);
    // The refused blocks left no edge: `deps` holds only the one `ticket` made.
    let edges: i64 = store
        .conn
        .query_row("SELECT COUNT(*) FROM deps", [], |row| row.get(0))
        .unwrap();
    assert_eq!(edges, 1);
}

#[test]
fn the_migration_opens_a_row_for_each_edge_with_both_tickets_open_from_its_time() {
    let (store, clock) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[a]).id;
    let c = ticket(&store, "c", &[]).id;
    ticket(&store, "d", &[c]);
    // As the store was before the migration: edges, no table.
    store
        .conn
        .execute_batch(&format!(
            "DROP TABLE ticket_blocks; DROP TABLE ticket_blocks_from;
             DELETE FROM migrations WHERE name = '{MIGRATION}';
             UPDATE tickets SET state = 'closed' WHERE id = {};",
            c.0
        ))
        .unwrap();
    clock.advance(mins(10));
    store.migrate().unwrap();
    let at = Timestamp(1_000 + 10 * 60_000);
    assert_eq!(store.block_rows().unwrap(), [(b, a, at, None)]);
    clock.advance(mins(10));
    let report = store.blocked_report(Timestamp(0)).unwrap();
    assert_eq!(report.blocked_from, at);
    assert_eq!(line(&report, a).total_secs, 10 * 60);
}

#[test]
fn sole_time_leaves_out_time_with_a_second_open_blocker() {
    let (store, clock) = store();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    ticket(&store, "blocked", &[first, second]);
    clock.advance(mins(10));
    store.close_ticket(first).unwrap();
    clock.advance(mins(30));
    let report = store.blocked_report(Timestamp(0)).unwrap();
    assert_eq!(report.blocked.len(), 2);
    // Most sole time first: the second held it alone from the first's close.
    assert_eq!(report.blocked[0].ticket, second);
    assert_eq!(report.blocked[0].tickets, 1);
    assert_eq!(report.blocked[0].total_secs, 40 * 60);
    assert_eq!(report.blocked[0].sole_secs, 30 * 60);
    assert_eq!(report.blocked[0].state, "open");
    assert_eq!(report.blocked[0].title, "second");
    assert_eq!(report.blocked[1].ticket, first);
    assert_eq!(report.blocked[1].total_secs, 10 * 60);
    assert_eq!(report.blocked[1].sole_secs, 0);
    assert_eq!(report.blocked[1].state, "closed");
}

#[test]
fn rows_are_cut_to_the_window() {
    let (store, clock) = store();
    let a = ticket(&store, "a", &[]).id;
    ticket(&store, "b", &[a]);
    clock.advance(mins(60));
    let since = Timestamp(store.now().0 - 20 * 60_000);
    let report = store.blocked_report(since).unwrap();
    assert_eq!(report.blocked_from, since);
    assert_eq!(line(&report, a).total_secs, 20 * 60);
    assert_eq!(line(&report, a).sole_secs, 20 * 60);
}

#[test]
fn blocked_from_does_not_move_back_for_an_old_open_row_an_empty_table_or_a_raised_keep() {
    let (store, clock) = store();
    let start = store.now();
    // An empty table: the record starts when the store was made.
    assert_eq!(
        store.blocked_report(Timestamp(0)).unwrap().blocked_from,
        start
    );
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[a]).id;
    // An open row older than the cut does not move it back.
    store
        .conn
        .execute(
            "UPDATE ticket_blocks SET started_at = 0 WHERE ticket = ?1",
            [b.0],
        )
        .unwrap();
    clock.advance(mins(60));
    let cut = Timestamp(start.0 + 30 * 60_000);
    store.prune_blocks(cut).unwrap();
    assert_eq!(
        store.blocked_report(Timestamp(0)).unwrap().blocked_from,
        cut
    );
    // A longer keep after rows were deleted: the cut stays.
    store.prune_blocks(start).unwrap();
    assert_eq!(
        store.blocked_report(Timestamp(0)).unwrap().blocked_from,
        cut
    );
    let report = store.blocked_report(Timestamp(0)).unwrap();
    assert_eq!(line(&report, a).total_secs, 30 * 60);
}

#[test]
fn pruning_deletes_ended_rows_and_no_sole_time_is_counted_before_the_cut() {
    let (store, clock) = store();
    let old = ticket(&store, "old", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    let blocked = ticket(&store, "blocked", &[old, second]).id;
    clock.advance(mins(10));
    store.close_ticket(second).unwrap();
    clock.advance(mins(10));
    // The second blocker's row ended 10 minutes ago; keep 5 minutes.
    let cut = Timestamp(store.now().0 - 5 * 60_000);
    assert_eq!(store.prune_blocks(cut).unwrap(), 1);
    assert_eq!(rows(&store), [(blocked, old, true)]);
    let report = store.blocked_report(Timestamp(0)).unwrap();
    assert_eq!(report.blocked_from, cut);
    // Without the cut the old row would count 20 minutes alone, 10 of them
    // while the deleted second blocker was open.
    assert_eq!(line(&report, old).total_secs, 5 * 60);
    assert_eq!(line(&report, old).sole_secs, 5 * 60);
}

#[test]
fn a_reopened_ticket_opens_its_edges_again() {
    let (store, _) = store();
    let a = ticket(&store, "a", &[]).id;
    let b = ticket(&store, "b", &[a]).id;
    store.close_ticket(b).unwrap();
    // Closed for another reason: it stays closed and nothing opens.
    assert!(!store.reopen_quiet(b, "test").unwrap());
    assert_eq!(rows(&store), [(b, a, false)]);
    // Closed quiet: it opens again, and so do its edges.
    store
        .append_event(
            b,
            "close.requested",
            &serde_json::json!({ "reason": "quiet" }),
        )
        .unwrap();
    assert!(store.reopen_quiet(b, "test").unwrap());
    assert_eq!(rows(&store), [(b, a, false), (b, a, true)]);
}

#[test]
fn a_prune_committed_between_the_reads_of_a_report_changes_nothing_in_it() {
    let dir = crate::testing::TempDir::new("blocks", "snapshot");
    let path = dir.join("yard.db");
    let clock = std::sync::Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&path, clock.clone()).unwrap();
    let other = Store::open(&path, clock.clone()).unwrap();
    let old = ticket(&store, "old", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    ticket(&store, "blocked", &[old, second]);
    clock.advance(mins(10));
    store.close_ticket(second).unwrap();
    clock.advance(mins(10));
    let cut = Timestamp(store.now().0 - 5 * 60_000);
    // The reader has the old record start; the prune commits, deleting the
    // second blocker's row, before the reader reads the rows.
    let report = store
        .blocked_report_between(Timestamp(0), || {
            assert_eq!(other.prune_blocks(cut).unwrap(), 1);
        })
        .unwrap();
    // Without one snapshot this was the old start with the row missing:
    // 20 minutes sole. The snapshot keeps the 10 minutes of the second
    // blocker, so sole time is 10 minutes, from the old start.
    assert_eq!(line(&report, old).total_secs, 20 * 60);
    assert_eq!(line(&report, old).sole_secs, 10 * 60);
    // A report after the prune counts only from the cut.
    let after = store.blocked_report(Timestamp(0)).unwrap();
    assert_eq!(after.blocked_from, cut);
    assert_eq!(line(&after, old).sole_secs, 5 * 60);
}
