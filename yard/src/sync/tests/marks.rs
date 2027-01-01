//! A publish reads only the tickets marked as changed (t-3478), on a store
//! as large and as closed as the live one.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

use super::*;
use crate::store::testing::{connection, connection_mut, execute};

const OPEN: i64 = 20;
const LINKED: i64 = 3_020;

/// A store of [`LINKED`] tickets, t-n linked to issue n and published, all
/// but the first [`OPEN`] closed, and synced until nothing is left to do.
fn busy(github: &FakeCodeHost) -> Store {
    let (store, _clock) = store();
    execute(
        &store,
        "CREATE TEMP TABLE n AS WITH RECURSIVE n(x) AS
             (VALUES (1) UNION ALL SELECT x + 1 FROM n WHERE x < ?1) SELECT x FROM n",
        [LINKED],
    );
    let first = made_in_yard(&store, "Ticket 1");
    assert_eq!(first, TicketId(1));
    let columns: Vec<String> = connection(&store)
        .prepare("SELECT name FROM pragma_table_info('tickets')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let values: Vec<String> = columns
        .iter()
        .map(|column| match column.as_str() {
            "id" => "n.x".to_string(),
            "title" => "'Ticket ' || n.x".to_string(),
            other => format!("t.{other}"),
        })
        .collect();
    execute(
        &store,
        &format!(
            "INSERT INTO tickets ({}) SELECT {} FROM n CROSS JOIN tickets t ON t.id = 1
             WHERE n.x > 1",
            columns.join(", "),
            values.join(", ")
        ),
        [],
    );
    execute(&store, "UPDATE tickets SET github_issue = id", []);
    execute(
        &store,
        "UPDATE tickets SET state = 'closed' WHERE id > ?1",
        [OPEN],
    );
    for n in 1..=LINKED {
        let ticket = store.ticket(TicketId(n)).unwrap();
        let mut issue = issue(n, "member", &["yard"]);
        issue.title = ticket.title;
        issue.body = ticket.body;
        github.add_issue(issue);
    }
    publish(&store, &config(), github, REPO, &same).unwrap();
    assert!(store.issue_marks(REPO).unwrap().is_empty());
    assert!(github.issue_writes().is_empty());
    store
}

#[test]
fn a_busy_store_publishes_each_change_and_reads_no_body_for_any_other_commit() {
    let github = FakeCodeHost::new();
    let mut store = busy(&github);
    let closed = TicketId(LINKED);

    store
        .append_event(closed, "placed", &json!({"host": "box"}))
        .unwrap();
    store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Post,
            ticket: Some(closed),
            reply_to: None,
            body: "Unrelated".into(),
        })
        .unwrap();
    store
        .log_append(
            "t-3020/1/build/1",
            0,
            &[json!({"kind": "text", "text": "x"})],
        )
        .unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    connection_mut(&mut store)
        .authorizer(Some(move |context: AuthContext<'_>| {
            if let AuthAction::Read {
                table_name: "tickets",
                column_name: "body",
            } = context.action
            {
                counted.fetch_add(1, Ordering::Relaxed);
            }
            Authorization::Allow
        }))
        .unwrap();
    let written = connection(&store).total_changes();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 0, "a ticket body was read");
    assert_eq!(connection(&store).total_changes(), written);
    assert!(github.issue_writes().is_empty());

    // One change each, all seen by the one next sync.
    rename(&store, TicketId(1), "New title");
    let at = store.ticket(TicketId(2)).unwrap().revision;
    store
        .edit_ticket(
            TicketId(2),
            &TicketEdit {
                at: Some(at),
                title: None,
                body: Some("New body"),
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    store.label(TicketId(3), "bug", false).unwrap();
    store.set_milestone(TicketId(4), Some("v2")).unwrap();
    // A command's close: the state changes, and the note is owed with it.
    store
        .close_or_request(
            TicketId(5),
            None,
            "close.requested",
            &json!({"reason": "dup", "by": "surveyor"}),
            || Ok(()),
        )
        .unwrap();
    // A note owed by a ticket whose state does not change.
    store
        .append_event(closed, "after_merge.done", &json!({"note_owed": true}))
        .unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let on_github = |n| github.issue(IssueNumber(n)).unwrap();
    assert_eq!(on_github(1).title, "New title");
    assert_eq!(on_github(2).body, "New body");
    assert!(on_github(3).labels.contains(&"bug".to_string()));
    assert_eq!(on_github(4).milestone.as_deref(), Some("v2"));
    let noted: Vec<IssueNumber> = github.closed_issues().iter().map(|c| c.0).collect();
    assert_eq!(noted, [IssueNumber(5), IssueNumber(LINKED)]);
    assert_eq!(github.issue_writes().len(), 4);
    assert!(store.issue_marks(REPO).unwrap().is_empty());
}

#[test]
fn a_failed_publish_is_retried() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    publish(&store, &config(), &github, REPO, &same).unwrap();
    store
        .close_or_request(
            id,
            None,
            "close.requested",
            &json!({"reason": "dup", "by": "surveyor"}),
            || Ok(()),
        )
        .unwrap();
    github.fail_next_close_issue();
    assert!(publish(&store, &config(), &github, REPO, &same).is_err());
    assert!(github.closed_issues().is_empty());
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(
        github.closed_issues(),
        [(IssueNumber(1), IssueClose::NotPlanned)]
    );
}

#[test]
fn a_write_made_during_a_publish_is_published_by_the_next() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    publish(&store, &config(), &github, REPO, &same).unwrap();
    rename(&store, id, "First");
    // Someone edited the issue, so the publish cleans the text it compares,
    // after it read the ticket.
    github.edit_issue(IssueNumber(1), |issue| issue.title = "Theirs".into());
    let renamed = Cell::new(false);
    let clean = |text: &str| {
        if !renamed.replace(true) {
            rename(&store, id, "Second");
        }
        same(text)
    };
    publish(&store, &config(), &github, REPO, &clean).unwrap();
    assert!(renamed.get());
    assert_eq!(github.issue(IssueNumber(1)).unwrap().title, "First");
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(github.issue(IssueNumber(1)).unwrap().title, "Second");
}
