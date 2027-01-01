//! `[repos.<name>] close_issue` in the sync (repos.md section 2; move.md
//! section 5): an issue the key leaves open stays open, and its ticket stays
//! closed.

use std::path::Path;

use super::*;
use crate::config::CloseIssue;
use crate::ports::github::fake::FakeCodeHost;
use crate::store::testing::TicketEvents;
use crate::store::testing::store;
use crate::store::{NewTicket, TicketKind};
use crate::types::{CommitSha, PrNumber, Tier};

const REPO: &str = "example/widgets";

fn config(close_issue: &str) -> Config {
    let text = crate::config::testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        &format!("[repos.\"example/widgets\"]\nclose_issue = \"{close_issue}\"\nsighting_logins = [\"tester\"]\n"),
        1,
    );
    Config::parse(&text, Path::new("etc")).unwrap()
}

fn same(text: &str) -> Result<String, crate::ports::PortError> {
    Ok(text.to_string())
}

fn made_in_yard(store: &Store) -> TicketId {
    let id = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Public".to_string(),
            body: "Made in yard.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::default(),
        })
        .unwrap()
        .id;
    store.want_issue(id).unwrap();
    id
}

fn merge(store: &Store, id: TicketId) {
    let merged = Event::Merged {
        pr: PrNumber(1),
        commit: CommitSha("merge-c1".to_string()),
    };
    let (name, payload) = merged.to_row().unwrap();
    store.append_event(id, &name, &payload).unwrap();
}

/// One sync: write yard's side, then read GitHub's.
fn sync(store: &Store, config: &Config, github: &FakeCodeHost) {
    publish(store, config, github, REPO, &same).unwrap();
    poll(store, config, github, REPO, &same, &|| true).unwrap();
}

#[test]
fn the_key_loads_and_defaults_to_always() {
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, Path::new("etc")).unwrap();
    assert_eq!(config.repos[REPO].close_issue, CloseIssue::Always);
    for (value, want) in [
        ("always", CloseIssue::Always),
        ("merged", CloseIssue::Merged),
        ("never", CloseIssue::Never),
    ] {
        assert_eq!(self::config(value).repos[REPO].close_issue, want);
    }
    let text = text.replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nclose_issue = \"sometimes\"\n",
        1,
    );
    assert!(Config::parse(&text, Path::new("etc")).is_err());
}

/// The first publish of a ticket that closed before its issue was filed
/// closes the issue as the key says, on a merge and without one.
#[test]
fn a_closed_tickets_first_publish_closes_its_issue_as_the_key_says() {
    let cases = [
        ("always", true, Some(IssueClose::Completed)),
        ("always", false, Some(IssueClose::NotPlanned)),
        ("merged", true, Some(IssueClose::Completed)),
        ("merged", false, None),
        ("never", true, None),
        ("never", false, None),
    ];
    for (key, merged, want) in cases {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        let id = made_in_yard(&store);
        if merged {
            merge(&store, id);
        }
        store.close_ticket(id).unwrap();
        let config = config(key);
        sync(&store, &config, &github);
        let number = store.ticket(id).unwrap().github_issue.unwrap();
        let closed: Vec<_> = want.into_iter().map(|how| (number, how)).collect();
        assert_eq!(github.closed_issues(), closed, "{key}, merged {merged}");
        let state = github.issue_state(REPO, number).unwrap();
        let open = closed.is_empty();
        assert_eq!(state == IssueState::Open, open, "{key}, merged {merged}");
        let note = match merged {
            true => "Resolved by #1, merged as merge-c1.",
            false => "Closed without a merge.",
        };
        let comments = github.comments();
        assert_eq!(comments.len(), 1, "{key}, merged {merged}");
        assert!(comments[0].1.ends_with(note), "{key}: {}", comments[0].1);
    }
}

#[test]
fn a_sighting_on_an_issue_left_open_after_merge_does_not_reopen_its_ticket() {
    let config = config("never");
    for filed_first in [false, true] {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        let id = made_in_yard(&store);
        if filed_first {
            sync(&store, &config, &github);
        }
        merge(&store, id);
        store.close_ticket(id).unwrap();
        sync(&store, &config, &github);
        let number = store.ticket(id).unwrap().github_issue.unwrap();
        assert!(
            store
                .events(id)
                .unwrap()
                .iter()
                .all(|event| event.name != "after_merge.issue_closed")
        );
        github.add_comment(
            number,
            IssueComment {
                author: "tester".to_string(),
                body: "Failed on a head without the fix.".to_string(),
                url: format!("https://github.com/{REPO}/issues/{number}#issuecomment-1"),
                created_at: Timestamp(i64::MAX / 2),
            },
        );
        sync(&store, &config, &github);
        assert_eq!(github.issue_state(REPO, number).unwrap(), IssueState::Open);
        assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
        assert!(
            store
                .events(id)
                .unwrap()
                .iter()
                .all(|event| event.name != "ticket.reopened")
        );
    }
}

/// D-654-1: under `never` a closed ticket's issue stays open across two
/// syncs, whether the ticket closed before its issue was filed or after,
/// and the open issue does not reopen the ticket.
#[test]
fn a_closed_ticket_under_never_keeps_its_issue_open_across_two_syncs_and_stays_closed() {
    let config = config("never");
    for filed_first in [false, true] {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        let id = made_in_yard(&store);
        if filed_first {
            sync(&store, &config, &github);
        }
        store.close_ticket(id).unwrap();
        for _ in 0..2 {
            sync(&store, &config, &github);
        }
        let number = store.ticket(id).unwrap().github_issue.unwrap();
        assert!(
            github.closed_issues().is_empty(),
            "filed first {filed_first}"
        );
        assert_eq!(github.issue_state(REPO, number).unwrap(), IssueState::Open);
        assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
        assert!(store.close_requested().unwrap().is_empty());
    }
}
