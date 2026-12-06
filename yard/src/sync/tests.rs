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
    config_with("[\"bug\", \"area:*\"]", Some("yard"), "surveyor")
}

/// The repo's config with the carried `labels` (a TOML array), its
/// `only_label` and its triage role.
fn config_with(labels: &str, only_label: Option<&str>, triage: &str) -> Config {
    let only = only_label.map_or(String::new(), |label| format!("only_label = \"{label}\"\n"));
    let text = crate::config::testing::text("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        &format!(
            "[repos.\"example/widgets\"]\nlabels = {labels}\n{only}\
             team_logins = [\"member\"]\nsighting_logins = [\"tester\"]\n"
        ),
        1,
    ) + &format!(
        "\n[repos.\"example/widgets\".import]\nkind = {{ \"bug\" = \"bug\" }}\ntriage = \"{triage}\"\n"
    );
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
    assert!(!store.is_untriaged(id).unwrap());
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
    assert!(store.is_untriaged(ticket.id).unwrap());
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
            &crate::brief::Triage::default(),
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
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let issue = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(issue.title, "Renamed");
    assert!(issue.labels.contains(&"area:core".to_string()));
    assert!(issue.labels.contains(&"yard".to_string()));
    assert_eq!(issue.milestone.as_deref(), Some("v2"));
    // Written once: a second publish and a poll find nothing to write.
    let writes = github.issue_writes().len();
    publish(&store, &config(), &github, REPO, &same).unwrap();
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
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let number = store.ticket(public).unwrap().github_issue.unwrap();
    let issue = github.issue(number).unwrap();
    assert_eq!(issue.title, "Public");
    assert_eq!(issue.labels, vec!["yard".to_string()]);
    assert_eq!(store.ticket(internal).unwrap().github_issue, None);
    // The poll reads it back as the ticket's own: no second ticket.
    assert!(run_poll(&store, &github).made.is_empty());
    publish(&store, &config(), &github, REPO, &same).unwrap();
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

fn made_in_yard(store: &Store, title: &str) -> TicketId {
    let id = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: title.to_string(),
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

#[test]
fn the_fence_label_stays_when_the_carried_globs_match_it() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let config = config_with("[\"*\"]", Some("yard"), "surveyor");
    let id = made_in_yard(&store, "Public");
    publish(&store, &config, &github, REPO, &same).unwrap();
    let number = store.ticket(id).unwrap().github_issue.unwrap();
    assert!(store.ticket(id).unwrap().labels.is_empty());
    // The first poll must not take the trial label off.
    poll(&store, &config, &github, REPO, &same).unwrap();
    assert!(
        github
            .issue(number)
            .unwrap()
            .labels
            .contains(&"yard".to_string())
    );

    // Nor does a change of the ticket's own labels.
    store.label(id, "yard", false).unwrap();
    store.label(id, "yard", true).unwrap();
    store.label(id, "bug", false).unwrap();
    publish(&store, &config, &github, REPO, &same).unwrap();
    poll(&store, &config, &github, REPO, &same).unwrap();
    let mut labels = github.issue(number).unwrap().labels;
    labels.sort();
    assert_eq!(labels, vec!["bug", "yard"]);
}

#[test]
fn a_publish_keeps_text_edited_on_github_since_triage() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| issue.body = "Outside edit.".into());
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: None,
                body: Some("Yard's new body."),
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    // No poll between the edit on GitHub and yard's.
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().body,
        "Yard's new body."
    );
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(
        archived
            .iter()
            .any(|row| row.comment && row.body.contains("Outside edit."))
    );
    // Written once: neither side finds more to keep.
    let rows = archived.len();
    run_poll(&store, &github);
    assert_eq!(
        store.archived_issue(REPO, IssueNumber(1)).unwrap().len(),
        rows
    );
}

#[test]
fn a_publish_leaves_an_edit_before_triage_to_the_poll() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    github.edit_issue(IssueNumber(1), |issue| issue.title = "Correction".into());
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: Some("Yard's title"),
                body: None,
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert!(github.issue_writes().is_empty());
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().title, "Correction");
}

#[test]
fn an_issue_closed_on_github_is_a_close_request_by_its_closer() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    github.close_by(IssueNumber(1), "maintainer");
    run_poll(&store, &github);
    let events = store.events(id).unwrap();
    let request = events
        .iter()
        .find(|event| event.name == "close.requested")
        .unwrap();
    assert_eq!(request.payload["by"], "github:maintainer");
    assert_eq!(store.close_requested().unwrap(), vec![id]);
    // One request, however often the issue is read.
    github.add_comment(IssueNumber(1), comment(1, "stranger", "Thanks."));
    run_poll(&store, &github);
    let requests = store
        .events(id)
        .unwrap()
        .iter()
        .filter(|event| event.name == "close.requested")
        .count();
    assert_eq!(requests, 1);
}

#[test]
fn an_issue_closed_by_the_merge_is_no_close_request() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    store.append_event(id, "merge.done", &json!({})).unwrap();
    github.close_by(IssueNumber(1), "github-actions[bot]");
    run_poll(&store, &github);
    assert!(store.close_requested().unwrap().is_empty());
}

#[test]
fn an_issue_that_lost_the_fence_label_is_no_longer_yards() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| {
        issue.labels.clear();
        issue.body = "Edited by the old tools.".into();
    });
    github.add_comment(IssueNumber(1), comment(1, "stranger", SECRET));
    let topics = run_poll(&store, &github).topics;
    assert!(topics.is_empty());
    assert!(github.issue_writes().is_empty());
    assert_eq!(store.ticket(id).unwrap().body, "The body of #1.");
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(!archived.iter().any(|row| row.body == SECRET));
    // And a publish leaves it alone too.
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
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert!(github.issue_writes().is_empty());
}

#[test]
fn a_failed_topic_leaves_the_comments_and_the_sighting_hold_to_the_retry() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    store.hold(id, &Hold::Sighting).unwrap();
    github.add_comment(IssueNumber(1), comment(1, "stranger", SECRET));
    github.add_comment(IssueNumber(1), comment(2, "tester", "Seen it again."));
    // A triage role the board refuses makes the topic fail.
    let broken = config_with("[\"bug\"]", Some("yard"), "No Such Role!");
    assert!(poll(&store, &broken, &github, REPO, &same).is_err());
    assert_eq!(store.holds(id).unwrap(), vec![Hold::Sighting]);
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(!archived.iter().any(|row| row.body == SECRET));

    let topics = run_poll(&store, &github).topics;
    assert_eq!(topics.len(), 1);
    assert!(store.holds(id).unwrap().is_empty());
}

#[test]
fn an_issue_the_fence_passed_over_is_read_once_the_fence_goes() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "stranger", &["bug"]));
    github.add_issue(issue(2, "stranger", &["yard"]));
    assert_eq!(run_poll(&store, &github).made.len(), 1);
    let open = config_with("[\"bug\"]", None, "surveyor");
    let made = poll(&store, &open, &github, REPO, &same).unwrap().made;
    assert_eq!(made.len(), 1);
    let ticket = store.ticket(made[0]).unwrap();
    assert_eq!(ticket.github_issue, Some(IssueNumber(1)));
}

/// A publish that dies after GitHub filed the issue, before the number is
/// recorded.
fn filed_and_lost(store: &Store, github: &FakeGitHub) -> TicketId {
    let id = made_in_yard(store, "Public");
    github.die_after_next_create_issue();
    assert!(publish(store, &config(), github, REPO, &same).is_err());
    assert_eq!(store.ticket(id).unwrap().github_issue, None);
    assert_eq!(github.issue(IssueNumber(1)).unwrap().title, "Public");
    id
}

#[test]
fn an_issue_yard_filed_and_did_not_record_is_linked_not_imported() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let id = filed_and_lost(&store, &github);
    assert!(run_poll(&store, &github).made.is_empty());
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(store.list_tickets().unwrap().len(), 1);
    assert_eq!(github.issue_writes().len(), 0);
    // The filing line is not part of the ticket's text.
    assert_eq!(store.ticket(id).unwrap().body, "Made in yard.");
}

#[test]
fn a_retry_after_a_lost_filing_finds_the_issue_and_files_no_second() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let id = filed_and_lost(&store, &github);
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert!(github.issue(IssueNumber(2)).is_none());
}

#[test]
fn an_issue_with_a_tickets_title_and_body_is_not_linked_to_it() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let id = made_in_yard(&store, "Public");
    github.add_issue(Issue {
        number: IssueNumber(7),
        title: "Public".into(),
        body: "Made in yard.".into(),
        labels: vec!["yard".into()],
        milestone: None,
        author: "stranger".into(),
    });
    assert_eq!(run_poll(&store, &github).made.len(), 1);
    assert_eq!(store.ticket(id).unwrap().github_issue, None);
    // Nor with a filing line whose word is not the ticket's.
    github.add_issue(Issue {
        number: IssueNumber(8),
        title: "Public".into(),
        body: "Made in yard.\n\n<!-- yard-filing:00ff -->".into(),
        labels: vec!["yard".into()],
        milestone: None,
        author: "stranger".into(),
    });
    assert_eq!(run_poll(&store, &github).made.len(), 1);
    assert_eq!(store.ticket(id).unwrap().github_issue, None);
}

#[test]
fn a_copied_filing_line_by_another_author_is_outside_and_not_linked() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let id = made_in_yard(&store, "Public");
    // The word is public once yard has filed: a stranger copies it.
    let word = "00ff00ff";
    store.set_filing(id, word).unwrap();
    github.add_issue(Issue {
        number: IssueNumber(9),
        title: "Copied".into(),
        body: format!("Hello\n\n{MARK}{word} -->"),
        labels: vec!["yard".into()],
        milestone: None,
        author: "stranger".into(),
    });
    let polled = run_poll(&store, &github);
    assert_eq!(polled.made.len(), 1);
    assert_ne!(polled.made[0], id);
    assert_eq!(store.ticket(id).unwrap().github_issue, None);
    let made = store.ticket(polled.made[0]).unwrap();
    assert_eq!(made.github_issue, Some(IssueNumber(9)));
    assert!(made.outside);
    // The retry does not take the copy for its issue either: it files its own.
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let filed = store.ticket(id).unwrap().github_issue.unwrap();
    assert_ne!(filed, IssueNumber(9));
    assert_eq!(github.issue(filed).unwrap().author, "yard-agents[bot]");
}

#[test]
fn a_ticket_closed_before_its_issue_was_filed_gets_it_filed_and_closed() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    let id = made_in_yard(&store, "Public");
    store.close_ticket(id).unwrap();
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let number = store.ticket(id).unwrap().github_issue.unwrap();
    assert_eq!(
        github.closed_issues(),
        vec![(number, IssueClose::NotPlanned)]
    );
}

#[test]
fn text_taken_from_an_edit_of_a_team_members_issue_is_outside_text() {
    let (store, _clock) = store();
    let github = FakeGitHub::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    assert!(!store.ticket(id).unwrap().outside);
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "From a stranger.".into()
    });
    run_poll(&store, &github);
    let ticket = store.ticket(id).unwrap();
    assert_eq!(ticket.body, "From a stranger.");
    assert!(ticket.outside);
}
