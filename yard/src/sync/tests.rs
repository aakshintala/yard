use std::path::Path;

use serde_json::json;

use super::*;
use crate::brief::build;
use crate::config::Role;
use crate::ports::github::fake::FakeGitHub;
use crate::store::testing::store;
use crate::store::{NewTicket, Subject, TicketKind};
use crate::types::{IssueNumber, Tier};

const REPO: &str = "example/widgets";
const SECRET: &str = "the widget leaks when the lid is open";

fn config() -> Config {
    let text = crate::config::testing::text("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nlabels = [\"bug\", \"area:*\"]\nonly_label = \"yard\"\n\
         team_logins = [\"member\"]\nsighting_logins = [\"tester\"]\n",
        1,
    ) + "\n[repos.\"example/widgets\".import]\nkind = { \"bug\" = \"bug\" }\n";
    Config::parse(&text, Path::new("etc")).unwrap()
}

fn issue(number: i64, author: &str, labels: &[&str]) -> Issue {
    Issue {
        number: IssueNumber(number),
        title: format!("Issue {number}"),
        body: format!("The body of #{number}."),
        labels: labels.iter().map(|label| label.to_string()).collect(),
        milestone: None,
        author: author.to_string(),
    }
}

fn comment(n: i64, author: &str, body: &str) -> IssueComment {
    IssueComment {
        author: author.to_string(),
        body: body.to_string(),
        url: format!("https://github.com/{REPO}/issues/1#issuecomment-{n}"),
    }
}

fn same(text: &str) -> String {
    text.to_string()
}

fn run_poll(store: &Store, github: &FakeGitHub) -> Polled {
    poll(store, &config(), github, REPO, &same).unwrap()
}

/// End the ticket's `imported` park, as triage does.
fn triage(store: &Store, id: TicketId) {
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    assert!(!store.untriaged(id).unwrap());
}

#[test]
fn under_only_label_an_unlabelled_issue_makes_a_ticket_once_labelled() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["bug"]));
    assert!(run_poll(&store, &github).made.is_empty());
    assert!(store.list_tickets().unwrap().is_empty());

    github.edit_issue(IssueNumber(1), |issue| issue.labels.push("yard".into()));
    let made = run_poll(&store, &github).made;
    assert_eq!(made.len(), 1);
    let ticket = store.ticket(made[0]).unwrap();
    assert_eq!(ticket.github_issue, Some(IssueNumber(1)));
    assert_eq!(ticket.kind, TicketKind::Bug);
    assert_eq!(ticket.labels, vec!["bug".to_string()]);
    assert!(ticket.outside);
    assert!(store.untriaged(ticket.id).unwrap());
    let park = store
        .parks()
        .unwrap()
        .into_iter()
        .find(|park| park.ticket == ticket.id)
        .unwrap();
    assert_eq!(park.reason, "imported");
    assert_eq!(park.taker, "surveyor");
}

#[test]
fn an_outside_issue_becomes_one_ticket_across_two_polls() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    assert_eq!(run_poll(&store, &github).made.len(), 1);
    // The cursor reads the last issue again, and a new comment changes it.
    github.add_comment(IssueNumber(1), comment(1, "member", "Seen."));
    assert!(run_poll(&store, &github).made.is_empty());
    assert_eq!(store.list_tickets().unwrap().len(), 1);
    assert!(github.issue_writes().is_empty());
}

#[test]
fn an_outside_comment_is_archived_and_topiced_and_in_no_brief() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    github.add_comment(IssueNumber(1), comment(1, "stranger", SECRET));
    github.add_comment(IssueNumber(1), comment(2, "member", "A team comment."));
    let topics = run_poll(&store, &github).topics;
    assert_eq!(topics.len(), 1);

    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(archived.iter().any(|row| row.body == SECRET));
    let post = store.post(topics[0]).unwrap();
    assert_eq!(post.ticket, Some(id));
    assert_eq!(post.addressee, "surveyor");
    assert!(post.body.contains(SECRET));
    assert!(!post.body.contains("A team comment."));

    // A second poll posts nothing again.
    assert!(run_poll(&store, &github).topics.is_empty());

    let role = Role::default();
    for subject in [format!("topic:{}", post.id), format!("post:{}", post.id)] {
        let brief = build(
            &store,
            "surveyor",
            &role,
            Subject::parse(&subject).unwrap(),
            "",
            "",
        )
        .unwrap();
        let text: String = brief.parts.iter().map(|part| part.text.as_str()).collect();
        assert!(!text.contains(SECRET), "{subject} brief: {text}");
        assert!(
            text.contains("Outside comments on #1"),
            "{subject} brief: {text}"
        );
    }
}

#[test]
fn an_outsiders_edit_after_triage_is_written_over_and_archived() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| issue.body = "Rewritten.".into());
    run_poll(&store, &github);

    assert_eq!(store.ticket(id).unwrap().body, "The body of #1.");
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().body,
        "The body of #1."
    );
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    let kept = archived
        .iter()
        .find(|row| row.url.contains("#yard-replaced-"))
        .unwrap();
    assert!(kept.comment);
    assert!(kept.body.contains("Rewritten."));
}

#[test]
fn an_authors_edit_before_triage_becomes_the_body() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    github.edit_issue(IssueNumber(1), |issue| {
        issue.title = "A better title".into();
        issue.body = "More detail.".into();
    });
    run_poll(&store, &github);
    let ticket = store.ticket(id).unwrap();
    assert_eq!(ticket.title, "A better title");
    assert_eq!(ticket.body, "More detail.");
    assert!(github.issue_writes().is_empty());
}

#[test]
fn a_comment_by_a_sighting_login_ends_the_sighting_hold() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    store.hold(id, &Hold::Sighting).unwrap();
    github.add_comment(IssueNumber(1), comment(1, "stranger", "Me too."));
    run_poll(&store, &github);
    assert_eq!(store.holds(id).unwrap(), vec![Hold::Sighting]);
    github.add_comment(IssueNumber(1), comment(2, "tester", "Seen it again."));
    run_poll(&store, &github);
    assert!(store.holds(id).unwrap().is_empty());
}

#[test]
fn a_carried_label_changed_on_github_is_put_back_and_others_stay() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard", "bug"]));
    let id = run_poll(&store, &github).made[0];
    github.edit_issue(IssueNumber(1), |issue| {
        issue.labels.retain(|label| label != "bug");
        issue.labels.push("area:tui".into());
        issue.labels.push("needs-love".into());
        issue.milestone = Some("v9".into());
    });
    run_poll(&store, &github);
    let mut labels = github.issue(IssueNumber(1)).unwrap().labels;
    labels.sort();
    assert_eq!(labels, vec!["bug", "needs-love", "yard"]);
    assert_eq!(github.issue(IssueNumber(1)).unwrap().milestone, None);
    assert_eq!(store.ticket(id).unwrap().labels, vec!["bug".to_string()]);
}

#[test]
fn a_change_in_yard_is_written_to_the_issue() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: Some("Renamed"),
                body: None,
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    store.label(id, "area:core", false).unwrap();
    store.set_milestone(id, Some("v2")).unwrap();
    publish(&store, &config(), &github, REPO).unwrap();
    let issue = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(issue.title, "Renamed");
    assert!(issue.labels.contains(&"area:core".to_string()));
    assert!(issue.labels.contains(&"yard".to_string()));
    assert_eq!(issue.milestone.as_deref(), Some("v2"));
    // Written once: a second publish and a poll find nothing to write.
    let writes = github.issue_writes().len();
    publish(&store, &config(), &github, REPO).unwrap();
    run_poll(&store, &github);
    assert_eq!(github.issue_writes().len(), writes);
}

#[test]
fn a_ticket_made_in_yard_gets_an_issue_unless_internal() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let new = |title: &str, internal: bool| NewTicket {
        github_issue: None,
        repo: REPO.to_string(),
        title: title.to_string(),
        body: "Made in yard.".to_string(),
        kind: TicketKind::Task,
        internal,
        blocked_by: Vec::new(),
        tier: Tier::default(),
    };
    let public = store.new_ticket(&new("Public", false)).unwrap().id;
    let internal = store.new_ticket(&new("Internal", true)).unwrap().id;
    store.want_issue(public).unwrap();
    store.want_issue(internal).unwrap();
    publish(&store, &config(), &github, REPO).unwrap();
    let number = store.ticket(public).unwrap().github_issue.unwrap();
    let issue = github.issue(number).unwrap();
    assert_eq!(issue.title, "Public");
    assert_eq!(issue.labels, vec!["yard".to_string()]);
    assert_eq!(store.ticket(internal).unwrap().github_issue, None);
    // The poll reads it back as the ticket's own: no second ticket.
    assert!(run_poll(&store, &github).made.is_empty());
    publish(&store, &config(), &github, REPO).unwrap();
    assert_eq!(store.list_tickets().unwrap().len(), 2);
}

#[test]
fn the_poll_ends_an_issue_hold_whose_issue_closed() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard"]));
    github.add_issue(issue(2, "member", &[]));
    let id = run_poll(&store, &github).made[0];
    store
        .hold(
            id,
            &Hold::Issue {
                issue: IssueNumber(2),
            },
        )
        .unwrap();
    run_poll(&store, &github);
    assert_eq!(store.holds(id).unwrap().len(), 1);
    github.set_issue_state(IssueNumber(2), IssueState::Closed);
    run_poll(&store, &github);
    assert!(store.holds(id).unwrap().is_empty());
}
