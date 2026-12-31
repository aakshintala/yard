use std::path::Path;

use serde_json::json;

use super::*;
use crate::brief::build;
use crate::config::Role;
use crate::ports::github::fake::FakeCodeHost;
use crate::store::testing::store;
use crate::store::{NewTicket, Subject, TicketKind};
use crate::types::{IssueNumber, Tier};

mod after_import;

const REPO: &str = "example/widgets";
/// A time after any a test's clock reaches: a comment made then is newer
/// than every hold.
const LATER: crate::types::Timestamp = crate::types::Timestamp(i64::MAX / 2);
const SECRET: &str = "the widget leaks when the lid is open";

fn config() -> Config {
    config_with("[\"bug\", \"area:*\"]", Some("yard"), "surveyor")
}

/// The repo's config with the carried `labels` (a TOML array), its
/// `only_label` and its triage role.
fn config_with(labels: &str, only_label: Option<&str>, triage: &str) -> Config {
    config_import(labels, only_label, triage, "")
}

/// [`config_with`], and `import` lines (TOML) added to the repo's import
/// table.
fn config_import(labels: &str, only_label: Option<&str>, triage: &str, import: &str) -> Config {
    let only = only_label.map_or(String::new(), |label| format!("only_label = \"{label}\"\n"));
    let text = crate::config::testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        &format!(
            "[repos.\"example/widgets\"]\nlabels = {labels}\n{only}\
             team_logins = [\"member\"]\nsighting_logins = [\"tester\"]\n"
        ),
        1,
    ) + &format!(
        "\n[repos.\"example/widgets\".import]\nkind = {{ \"bug\" = \"bug\" }}\ntriage = \"{triage}\"\n{import}"
    );
    Config::parse(&text, Path::new("etc")).unwrap()
}

/// The repo's config with no `import.triage` and `[console] triage` set to
/// `switchyard`, so the repo's triage role is the console's (D-741-1).
/// A repo whose role is switchyard, with no `import.triage`, under a
/// `[console] triage` naming another role.
fn config_repo_role() -> Config {
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "[repos.\"example/widgets\"]\n",
            "[repos.\"example/widgets\"]\nlabels = [\"bug\"]\nonly_label = \"yard\"\n\
             team_logins = [\"member\"]\n",
            1,
        )
        .replacen("role = \"flywheel\"", "role = \"switchyard\"", 1)
        + "\n[repos.\"example/widgets\".import]\nkind = { \"bug\" = \"bug\" }\n\
         \n[console]\nlisten = \"127.0.0.1:7878\"\ntriage = \"surveyor\"\n";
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
        created_at: LATER,
    }
}

/// [`comment`], posted at `at`.
fn comment_at(n: i64, author: &str, body: &str, at: crate::types::Timestamp) -> IssueComment {
    IssueComment {
        created_at: at,
        ..comment(n, author, body)
    }
}

fn same(text: &str) -> Result<String, crate::ports::PortError> {
    Ok(text.to_string())
}

/// A poll nothing pauses.
fn poll(
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    repo: &str,
    clean: Clean<'_>,
) -> Result<Polled, SyncError> {
    super::poll(store, config, github, repo, clean, &|| true)
}

fn run_poll(store: &Store, github: &FakeCodeHost) -> Polled {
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
    let github = FakeCodeHost::new();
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
fn changes_during_a_listing_are_revisited_on_the_next_poll() {
    use crate::types::Timestamp;
    use std::cell::Cell;

    // Both a formerly ineligible issue and an already listed stale issue
    // must be read again when another listed issue has a later timestamp.
    for was_eligible in [false, true] {
        let (store, clock) = store();
        let github = FakeCodeHost::new();
        let start = Timestamp(1_800_000_000_000);
        clock.step(start);
        github.set_time(Timestamp(start.0 - 20_000));
        github.add_issue(issue(1, "member", &["yard"]));
        if !was_eligible {
            store
                .set_poll_since(
                    REPO,
                    &github_time(Timestamp(start.0 - 10_000)),
                    Some("yard"),
                )
                .unwrap();
        }
        github.set_time(Timestamp(start.0 + 25_000));
        github.add_issue(issue(2, "member", &["yard"]));
        let calls = Cell::new(0);
        super::poll(&store, &config(), &github, REPO, &same, &|| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                github.set_time(Timestamp(start.0 + 20_000));
                github.edit_issue(IssueNumber(1), |issue| {
                    issue.title = "Changed during listing".into()
                });
            }
            true
        })
        .unwrap();
        run_poll(&store, &github);
        let id = store
            .ticket_for_issue(REPO, IssueNumber(1))
            .unwrap()
            .unwrap();
        assert_eq!(
            store.ticket(id).unwrap().title,
            "Changed during listing",
            "was_eligible={was_eligible}"
        );
    }
}

#[test]
fn an_outside_issue_becomes_one_ticket_across_two_polls() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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

    // The triage post is a notice in no thread (t-697).
    assert!(store.topic(post.id).is_err());
    let subject = format!("post:{}", post.id);
    let brief = build(
        &store,
        "surveyor",
        &Role::default(),
        Subject::parse(&subject).unwrap(),
        "",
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

#[test]
fn an_outsiders_edit_after_triage_is_written_over_and_archived() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
fn a_github_actions_sighting_needs_its_login_configured() {
    for configured in [false, true] {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        let mut config = config();
        config.repos.get_mut(REPO).unwrap().sighting_logins = if configured {
            vec!["github-actions[bot]".to_string()]
        } else {
            vec![]
        };
        github.add_issue(issue(1, "member", &["yard"]));
        let id = poll(&store, &config, &github, REPO, &same).unwrap().made[0];
        store.hold(id, &Hold::Sighting).unwrap();
        github.add_comment(IssueNumber(1), comment(1, "github-actions[bot]", "The test `x` passed after a retry on ubuntu-24.04: https://github.com/example/widgets/actions/runs/123"));
        poll(&store, &config, &github, REPO, &same).unwrap();
        assert_eq!(store.holds(id).unwrap().is_empty(), configured);
    }
}

#[test]
fn a_carried_label_changed_on_github_is_put_back_and_others_stay() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
fn filed_and_lost(store: &Store, github: &FakeCodeHost) -> TicketId {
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
    let id = filed_and_lost(&store, &github);
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert!(github.issue(IssueNumber(2)).is_none());
}

/// identities.md section 5, "Config": a move to one App changes the login
/// yard files under, and `earlier_logins` keeps its older issues its own.
#[test]
fn an_issue_filed_under_an_earlier_login_is_still_yards_own() {
    for (earlier, own) in [(vec![], false), (vec!["yard-old[bot]".to_string()], true)] {
        let (store, _clock) = store();
        let github = FakeCodeHost::new();
        let mut config = config();
        config.github.as_mut().unwrap().earlier_logins = earlier;
        let id = made_in_yard(&store, "Public");
        store.set_filing(id, "00ff00ff").unwrap();
        github.add_issue(Issue {
            number: IssueNumber(9),
            title: "Public".into(),
            body: format!("Made in yard.\n\n{MARK}00ff00ff -->"),
            labels: vec!["yard".into()],
            milestone: None,
            author: "yard-old[bot]".into(),
        });
        let made = (poll(&store, &config, &github, REPO, &same).unwrap()).made;
        assert_eq!(made.is_empty(), own);
        let linked = store.ticket(id).unwrap().github_issue;
        assert_eq!(linked, own.then_some(IssueNumber(9)));
    }
}

#[test]
fn an_issue_with_a_tickets_title_and_body_is_not_linked_to_it() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
    let github = FakeCodeHost::new();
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
fn a_ticket_closed_at_once_with_an_issue_gets_its_issue_noted_and_closed() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = made_in_yard(&store, "Public");
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let number = store.ticket(id).unwrap().github_issue.unwrap();
    let payload = serde_json::json!({"reason": "dup", "by": "surveyor"});
    let done = store
        .close_or_request(id, None, "close.requested", &payload, || Ok(()))
        .unwrap();
    assert!(matches!(done, crate::store::CloseDone::Closed { .. }));
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
    assert!(github.closed_issues().is_empty());

    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(
        github.closed_issues(),
        vec![(number, IssueClose::NotPlanned)]
    );
    assert_eq!(named(&store, id, "after_merge.noted").len(), 1);
    // Done once: the next sync posts and closes nothing more.
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(github.closed_issues().len(), 1);
    assert_eq!(named(&store, id, "after_merge.noted").len(), 1);
}

#[test]
fn text_taken_from_an_edit_of_a_team_members_issue_is_outside_text() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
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

fn priority_config() -> Config {
    config_import(
        "[\"bug\", \"area:*\"]",
        Some("yard"),
        "surveyor",
        "low_labels = [\"later\"]\nfixes_main_labels = [\"red-main\"]\n",
    )
}

fn named(store: &Store, id: TicketId, name: &str) -> Vec<serde_json::Value> {
    store
        .events(id)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == name)
        .map(|event| event.payload)
        .collect()
}

#[test]
fn the_poll_maps_low_and_fixes_main_labels_at_creation_only() {
    use crate::types::Priority;
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let config = priority_config();
    github.add_issue(issue(1, "stranger", &["yard", "later"]));
    github.add_issue(issue(2, "stranger", &["yard", "red-main"]));
    github.add_issue(issue(3, "stranger", &["yard"]));
    let made = poll(&store, &config, &github, REPO, &same).unwrap().made;
    assert_eq!(made.len(), 3);
    let [low, fix, plain] = [0, 1, 2].map(|n| store.ticket(made[n]).unwrap());
    assert_eq!(low.priority, Priority::Low);
    assert_eq!(low.priority_by.as_deref(), Some("import"));
    assert_eq!(low.priority_why.as_deref(), Some("label later"));
    assert_eq!(
        named(&store, low.id, "ticket.priority"),
        vec![json!({"level": "low", "by": "import", "why": "label later"})]
    );
    assert!(fix.fixes_main);
    assert_eq!(fix.fixes_main_by.as_deref(), Some("import"));
    assert_eq!(fix.fixes_main_why.as_deref(), Some("label red-main"));
    assert_eq!(
        named(&store, fix.id, "ticket.fixes_main"),
        vec![json!({"by": "import", "set": true, "why": "label red-main"})]
    );
    assert_eq!(plain.priority, Priority::Normal);
    assert!(!plain.fixes_main);

    // A later label change on GitHub moves no ticket.
    github.edit_issue(IssueNumber(1), |issue| {
        issue.labels.retain(|l| l != "later")
    });
    github.edit_issue(IssueNumber(2), |issue| {
        issue.labels.retain(|l| l != "red-main")
    });
    github.edit_issue(IssueNumber(3), |issue| {
        issue.labels.push("later".into());
        issue.labels.push("red-main".into());
    });
    assert!(
        poll(&store, &config, &github, REPO, &same)
            .unwrap()
            .made
            .is_empty()
    );
    assert_eq!(store.ticket(low.id).unwrap().priority, Priority::Low);
    assert!(store.ticket(fix.id).unwrap().fixes_main);
    let plain = store.ticket(plain.id).unwrap();
    assert_eq!(plain.priority, Priority::Normal);
    assert!(!plain.fixes_main);
    assert!(named(&store, plain.id, "ticket.priority").is_empty());
    assert!(named(&store, plain.id, "ticket.fixes_main").is_empty());
}

fn redacted<R>(github: &FakeCodeHost, run: impl FnOnce(&dyn GitHub) -> R) -> R {
    let redactor = crate::ports::github::redact::Redactor::new(
        Vec::new(),
        Box::new(|_| false),
        None,
        Vec::new(),
    );
    run(&crate::ports::github::redact::Redacting {
        code_host: github,
        redactor: &redactor,
        failed: &|| {},
    })
}

#[test]
fn a_filing_lost_before_its_number_was_recorded_is_recovered_through_the_redactor() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = filed_and_lost(&store, &github);
    redacted(&github, |github| {
        publish(&store, &config(), github, REPO, &same).unwrap()
    });
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert!(github.issue(IssueNumber(2)).is_none());

    // An unlinked issue with a filing line does not stop the poll either.
    let (other, _clock) = crate::store::testing::store();
    let github = FakeCodeHost::new();
    let id = filed_and_lost(&other, &github);
    let store = other;
    redacted(&github, |github| {
        assert!(
            poll(&store, &config(), github, REPO, &same)
                .unwrap()
                .made
                .is_empty()
        )
    });
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
}

fn skip_config() -> Config {
    config_import(
        "[\"bug\", \"area:*\"]",
        Some("yard"),
        "surveyor",
        "skip_labels = [\"security\"]\n",
    )
}

fn rename(store: &Store, id: TicketId, title: &str) {
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: Some(title),
                body: None,
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
}

#[test]
fn a_publish_leaves_an_issue_with_a_skip_label_alone() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let config = skip_config();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = poll(&store, &config, &github, REPO, &same).unwrap().made[0];
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| {
        issue.labels.push("security".into());
        issue.body = "A sensitive replacement.".into();
    });
    rename(&store, id, "Renamed");
    publish(&store, &config, &github, REPO, &same).unwrap();
    assert!(github.issue_writes().is_empty());
    assert_eq!(github.issue(IssueNumber(1)).unwrap().title, "Issue 1");
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(
        !archived
            .iter()
            .any(|row| row.body.contains("A sensitive replacement."))
    );
}

#[test]
fn a_claimed_filing_is_left_to_its_claimant_until_the_claim_runs_out() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = made_in_yard(&store, "Public");
    assert!(store.claim_filing(id, FILING_LEASE).unwrap());
    // A second sync, whose connection read the ticket as wanting its issue.
    assert!(!store.claim_filing(id, FILING_LEASE).unwrap());
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert!(github.issue(IssueNumber(1)).is_none());
    clock.advance(FILING_LEASE + std::time::Duration::from_secs(1));
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert!(github.issue(IssueNumber(2)).is_none());
}

#[test]
fn a_failed_filing_gives_up_its_claim_for_the_next_sync() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = filed_and_lost(&store, &github);
    assert!(store.claim_filing(id, FILING_LEASE).unwrap());
}

#[test]
fn a_ticket_closed_before_filing_is_linked_only_once_its_issue_is_closed() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = made_in_yard(&store, "Public");
    store.close_ticket(id).unwrap();
    github.fail_next_close_issue();
    assert!(publish(&store, &config(), &github, REPO, &same).is_err());
    assert_eq!(store.ticket(id).unwrap().github_issue, None);
    // The retry finds the issue by its word, closes it and links it.
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert_eq!(
        github.closed_issues(),
        vec![(IssueNumber(1), IssueClose::NotPlanned)]
    );
    assert!(github.issue(IssueNumber(2)).is_none());
}

#[test]
fn an_issue_filed_for_a_closed_ticket_is_closed_when_the_poll_links_it() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = filed_and_lost(&store, &github);
    store.close_ticket(id).unwrap();
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert_eq!(
        github.closed_issues(),
        vec![(IssueNumber(1), IssueClose::NotPlanned)]
    );
}

#[test]
fn a_change_made_before_a_ticket_closed_is_still_written() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    rename(&store, id, "Renamed before the close");
    store.close_ticket(id).unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().title,
        "Renamed before the close"
    );
    // A closed ticket with nothing to write costs no write.
    let writes = github.issue_writes().len();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(github.issue_writes().len(), writes);
}

#[test]
fn a_ticket_made_without_yard_ticket_new_still_gets_its_issue() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Made by a path that never asked".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::default(),
        })
        .unwrap()
        .id;
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert!(store.ticket(id).unwrap().github_issue.is_some());
}

#[test]
fn labels_the_repo_does_not_carry_stay_off_the_issue_and_on_it() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard", "bug"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    // A label the repo does not carry is not added.
    store.label(id, "wontfix", false).unwrap();
    store.label(id, "area:core", false).unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let mut labels = github.issue(IssueNumber(1)).unwrap().labels;
    labels.sort();
    assert_eq!(labels, vec!["area:core", "bug", "yard"]);
    // Nor is one taken off that someone added there.
    github.edit_issue(IssueNumber(1), |issue| issue.labels.push("wontfix".into()));
    store.label(id, "wontfix", true).unwrap();
    store.label(id, "area:core", true).unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let mut labels = github.issue(IssueNumber(1)).unwrap().labels;
    labels.sort();
    assert_eq!(labels, vec!["bug", "wontfix", "yard"]);
}

#[test]
fn a_new_issue_is_filed_with_only_carried_labels() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = made_in_yard(&store, "Public");
    store.label(id, "wontfix", false).unwrap();
    store.label(id, "bug", false).unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let mut labels = github.issue(IssueNumber(1)).unwrap().labels;
    labels.sort();
    assert_eq!(labels, vec!["bug", "yard"]);
}

#[test]
fn a_close_that_parked_and_was_unparked_is_asked_again_by_a_close_on_github() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    store
        .request_close(
            id,
            "close.requested",
            &json!({"by": "surveyor", "reason": "x"}),
        )
        .unwrap();
    store
        .append_event(id, "parked", &json!({"step": "after_merge", "reason": "x"}))
        .unwrap();
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    assert!(store.close_requested().unwrap().is_empty());
    github.close_by(IssueNumber(1), "maintainer");
    run_poll(&store, &github);
    assert_eq!(store.close_requested().unwrap(), vec![id]);
}

#[test]
fn a_comment_by_a_login_outside_the_team_reaches_triage_bot_or_not() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    run_poll(&store, &github);
    github.add_comment(IssueNumber(1), comment(1, "some-app[bot]", "From an App."));
    github.add_comment(IssueNumber(1), comment(2, "member", "A team comment."));
    let topics = run_poll(&store, &github).topics;
    assert_eq!(topics.len(), 1);
    let body = store.post(topics[0]).unwrap().body;
    assert!(body.contains("From an App."));
    assert!(!body.contains("A team comment."));
}

#[test]
fn a_comment_yard_wrote_itself_is_not_relayed_as_outside() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    run_poll(&store, &github);
    github.add_comment(
        IssueNumber(1),
        comment(
            1,
            "yard-app[bot]",
            "<!-- yard:resolution t-1 -->\n\nClosed: not planned.",
        ),
    );
    assert!(run_poll(&store, &github).topics.is_empty());
    // The marker counts anywhere in the body, not only at its start.
    github.add_comment(
        IssueNumber(1),
        comment(3, "yard-app[bot]", "Note.\n<!-- yard:resolution t-1 -->"),
    );
    assert!(run_poll(&store, &github).topics.is_empty());
    // A comment by anyone else on the same issue is still relayed.
    github.add_comment(IssueNumber(1), comment(2, "stranger", "Why closed?"));
    let topics = run_poll(&store, &github).topics;
    assert_eq!(topics.len(), 1);
    let body = store.post(topics[0]).unwrap().body;
    assert!(body.contains("Why closed?"));
    assert!(!body.contains("Closed: not planned."));
}

#[test]
fn text_written_over_after_triage_is_shown_to_triage_and_out_of_briefs() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| issue.body = "Rewritten.".into());
    run_poll(&store, &github);
    let replaced = |store: &Store| -> Vec<crate::store::Post> {
        store
            .posts_since(crate::types::Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.headline().starts_with("Outside text replaced on #1"))
            .collect()
    };
    let posts = replaced(&store);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].addressee, "surveyor");
    assert_eq!(posts[0].ticket, Some(id));
    assert!(posts[0].body.contains("Rewritten."));
    assert!(!posts[0].brief_body().contains("Rewritten."));
    // The same edit read again tells nobody twice.
    run_poll(&store, &github);
    assert_eq!(replaced(&store).len(), 1);
}

#[test]
fn a_copied_filing_line_stays_in_the_text_of_the_outsiders_issue() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let body = format!("Hello\n\n{MARK}00ff00ff -->");
    github.add_issue(Issue {
        number: IssueNumber(9),
        title: "Copied".into(),
        body: body.clone(),
        labels: vec!["yard".into()],
        milestone: None,
        author: "stranger".into(),
    });
    let id = run_poll(&store, &github).made[0];
    assert_eq!(store.ticket(id).unwrap().body, body);
}

#[test]
fn two_outside_comments_found_by_one_poll_share_one_new_topic() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    github.add_comment(IssueNumber(1), comment(1, "stranger", "First outside."));
    github.add_comment(IssueNumber(1), comment(2, "member", "A team comment."));
    github.add_comment(IssueNumber(1), comment(3, "passer-by", "Second outside."));
    let topics = run_poll(&store, &github).topics;
    assert_eq!(topics.len(), 1);
    let post = store.post(topics[0]).unwrap();
    assert_eq!(post.ticket, Some(id));
    assert!(post.body.contains("First outside."));
    assert!(post.body.contains("Second outside."));
    assert!(!post.body.contains("A team comment."));
    // Both are archived, and a second poll opens nothing.
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(archived.iter().any(|row| row.body == "First outside."));
    assert!(archived.iter().any(|row| row.body == "Second outside."));
    assert!(run_poll(&store, &github).topics.is_empty());
}

#[test]
fn an_internal_ticket_with_an_issue_number_is_never_written_to_github() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = store
        .new_ticket(&NewTicket {
            github_issue: Some(IssueNumber(1)),
            repo: REPO.to_string(),
            title: "Internal only".to_string(),
            body: "Not for GitHub.".to_string(),
            kind: TicketKind::Task,
            internal: true,
            blocked_by: Vec::new(),
            tier: Tier::default(),
        })
        .unwrap()
        .id;
    run_poll(&store, &github);
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert!(github.issue_writes().is_empty());
    let on_github = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(on_github.title, "Issue 1");
    assert_eq!(on_github.body, "The body of #1.");
    assert_eq!(store.ticket(id).unwrap().title, "Internal only");
}

#[test]
fn an_edit_of_a_closed_ticket_issue_is_written_over_and_kept() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard", "bug"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    store.close_ticket(id).unwrap();
    github.set_issue_state(IssueNumber(1), IssueState::Closed);
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "Edited after the close.".into();
        issue.labels.retain(|label| label != "bug");
        issue.milestone = Some("v9".into());
    });
    run_poll(&store, &github);
    let on_github = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(on_github.body, "The body of #1.");
    assert!(on_github.labels.contains(&"bug".to_string()));
    assert_eq!(on_github.milestone, None);
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(archived.iter().any(|row| {
        row.url.contains("#yard-replaced-") && row.body.contains("Edited after the close.")
    }));
}

#[test]
fn an_edit_of_a_returned_tickets_issue_is_left_alone() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    store.close_ticket(id).unwrap();
    store
        .append_event(id, crate::store::TICKET_RETURNED, &json!({}))
        .unwrap();
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "Old tools' text.".into()
    });
    run_poll(&store, &github);
    assert!(github.issue_writes().is_empty());
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().body,
        "Old tools' text."
    );
}

#[test]
fn a_held_token_in_a_ticket_is_not_taken_for_an_edit_on_github() {
    use crate::ports::github::redact::{Redacting, Redactor};
    const TOKEN: &str = "ghs_held0123456789token";
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.hold_tokens(&[TOKEN]);
    let id = made_in_yard(&store, "Public");
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: None,
                body: Some(&format!("It leaks {TOKEN}.")),
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
    let redacting = Redacting {
        code_host: &github,
        redactor: &redactor,
        failed: &|| {},
    };
    let clean = |text: &str| redacting.clean(text);
    publish(&store, &config(), &redacting, REPO, &clean).unwrap();
    let body = github.issue(IssueNumber(1)).unwrap().body;
    assert!(
        body.contains("[secret removed]") && !body.contains(TOKEN),
        "{body}"
    );
    poll(&store, &config(), &redacting, REPO, &clean).unwrap();
    publish(&store, &config(), &redacting, REPO, &clean).unwrap();
    assert!(github.issue_writes().is_empty());
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(
        !archived
            .iter()
            .any(|row| row.url.contains("#yard-replaced-"))
    );
    assert_eq!(store.ticket(id).unwrap().body, format!("It leaks {TOKEN}."));
}

#[test]
fn github_tokens_are_removed_by_shape_as_well_as_by_value_in_synced_issues() {
    use crate::ports::github::redact::{Redacting, Redactor};
    let token = format!("ghs_{}", "a1B2".repeat(9));
    let (store, _clock) = store();
    let code_host = FakeCodeHost::new();
    code_host.hold_tokens(&[&token]);
    let id = made_in_yard(&store, "Public");
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: None,
                body: Some(&format!("It holds {token}.")),
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
    let redacting = Redacting {
        code_host: &code_host,
        redactor: &redactor,
        failed: &|| {},
    };
    let clean = |text: &str| redacting.clean(text);
    publish(&store, &config(), &redacting, REPO, &clean).unwrap();
    poll(&store, &config(), &redacting, REPO, &clean).unwrap();
    code_host.hold_tokens(&[]);
    poll(&store, &config(), &redacting, REPO, &clean).unwrap();
    let body = code_host.issue(IssueNumber(1)).unwrap().body;
    assert!(
        body.contains("[secret removed]") && !body.contains(&token),
        "{body}"
    );
    assert!(code_host.issue_writes().is_empty());
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(
        !archived
            .iter()
            .any(|row| row.url.contains("#yard-replaced-"))
    );
    assert_eq!(replaced_notices(&store), 0);
}

#[test]
fn an_edit_of_one_field_before_triage_keeps_yards_edit_of_the_other() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    rename(&store, id, "Yard's title");
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "The author's body.".into()
    });
    run_poll(&store, &github);
    let ticket = store.ticket(id).unwrap();
    assert_eq!(ticket.title, "Yard's title");
    assert_eq!(ticket.body, "The author's body.");
    let on_github = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(on_github.title, "Yard's title");
    assert_eq!(on_github.body, "The author's body.");
}

#[test]
fn a_ticket_changed_after_a_lost_filing_is_written_to_the_recovered_issue() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = filed_and_lost(&store, &github);
    rename(&store, id, "Renamed since");
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert_eq!(store.ticket(id).unwrap().github_issue, Some(IssueNumber(1)));
    assert_eq!(github.issue(IssueNumber(1)).unwrap().title, "Renamed since");
}

#[test]
fn a_ticket_closed_before_its_issue_was_filed_keeps_the_issue_closed() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = made_in_yard(&store, "Public");
    store.close_ticket(id).unwrap();
    publish(&store, &config(), &github, REPO, &same).unwrap();
    let number = store.ticket(id).unwrap().github_issue.unwrap();
    assert_eq!(github.closed_issues().len(), 1);
    github.set_issue_state(number, IssueState::Open);
    run_poll(&store, &github);
    assert_eq!(
        github.closed_issues(),
        vec![(number, IssueClose::NotPlanned)]
    );
    assert_eq!(
        github.issue_state(REPO, number).unwrap(),
        IssueState::Closed
    );
}

#[test]
fn a_lost_filing_whose_issue_gained_a_skip_label_or_lost_the_trial_label_is_not_recovered() {
    for label_change in ["skip", "fence"] {
        let (store, clock) = store();
        let github = FakeCodeHost::new();
        let config = skip_config();
        let id = made_in_yard(&store, "Public");
        github.die_after_next_create_issue();
        assert!(publish(&store, &config, &github, REPO, &same).is_err());
        store.close_ticket(id).unwrap();
        github.edit_issue(IssueNumber(1), |issue| match label_change {
            "skip" => issue.labels.push("security".into()),
            _ => issue.labels.retain(|label| label != "yard"),
        });
        let before = github.issue(IssueNumber(1)).unwrap();
        // The claim of the failed publish runs out, as it does in a minute.
        clock.advance(std::time::Duration::from_secs(11 * 60));
        publish(&store, &config, &github, REPO, &same).unwrap();
        assert_eq!(
            store.ticket(id).unwrap().github_issue,
            None,
            "{label_change}"
        );
        assert_eq!(
            github.issue(IssueNumber(1)).unwrap(),
            before,
            "{label_change}"
        );
        assert!(github.issue(IssueNumber(2)).is_none(), "{label_change}");
        assert!(github.issue_writes().is_empty(), "{label_change}");
    }
}

#[test]
fn a_local_edit_of_an_imported_ticket_is_written_not_taken_for_an_outside_edit() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let issue = issue(1, "stranger", &["yard"]);
    let imported = crate::import::polled_ticket(&config().repos[REPO], REPO, "surveyor", &issue);
    let id = store
        .import_ticket(&imported, "surveyor")
        .unwrap()
        .unwrap()
        .id;
    github.add_issue(issue);
    rename(&store, id, "Edited in yard");
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().title, "Edited in yard");
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().title,
        "Edited in yard"
    );
    assert!(
        !store
            .archived_issue(REPO, IssueNumber(1))
            .unwrap()
            .iter()
            .any(|row| row.url.contains("#yard-replaced-"))
    );
}

#[test]
fn a_returned_ticket_with_a_pending_change_is_not_published_over_the_old_tools_edit() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    rename(&store, id, "Pending in yard");
    store.close_ticket(id).unwrap();
    store
        .append_event(id, crate::store::TICKET_RETURNED, &json!({}))
        .unwrap();
    github.edit_issue(IssueNumber(1), |issue| {
        issue.title = "The old tools' title".into()
    });
    publish(&store, &config(), &github, REPO, &same).unwrap();
    assert!(github.issue_writes().is_empty());
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().title,
        "The old tools' title"
    );
}

#[test]
fn an_edit_made_before_the_issue_closed_is_kept_or_taken_by_the_poll_that_sees_the_close() {
    // After triage: the replaced text is archived and shown to triage.
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "Edited, then closed.".into()
    });
    github.close_by(IssueNumber(1), "maintainer");
    run_poll(&store, &github);
    assert_eq!(store.close_requested().unwrap(), vec![id]);
    assert!(
        store
            .archived_issue(REPO, IssueNumber(1))
            .unwrap()
            .iter()
            .any(|row| row.url.contains("#yard-replaced-")
                && row.body.contains("Edited, then closed."))
    );
}

#[test]
fn an_edit_before_triage_made_before_the_issue_closed_becomes_the_body() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "Edited, then closed.".into()
    });
    github.close_by(IssueNumber(1), "maintainer");
    run_poll(&store, &github);
    assert_eq!(store.close_requested().unwrap(), vec![id]);
    assert_eq!(store.ticket(id).unwrap().body, "Edited, then closed.");
}

const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// [`config`] with the repo's `quiet_close` set to `rule` (TOML).
fn quiet_config(rule: &str) -> Config {
    config_with(
        &format!("[\"bug\", \"area:*\"]\nquiet_close = {rule}"),
        Some("yard"),
        "surveyor",
    )
}

/// A ticket for issue 1 under its `sighting` hold.
fn sighting_held(store: &Store, github: &FakeCodeHost) -> TicketId {
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(store, github).made[0];
    store.hold(id, &Hold::Sighting).unwrap();
    id
}

fn quiet_poll(store: &Store, github: &FakeCodeHost, rule: &str) -> Result<Polled, SyncError> {
    poll(store, &quiet_config(rule), github, REPO, &same)
}

fn close_reasons(store: &Store, id: TicketId) -> Vec<String> {
    named(store, id, "close.requested")
        .iter()
        .map(|payload| payload["reason"].as_str().unwrap().to_string())
        .collect()
}

/// Finish the close of `id` as the after-merge job does with no merge: the
/// issue closed on GitHub, the ticket closed.
fn finish_close(store: &Store, github: &FakeCodeHost, id: TicketId) {
    github.close_by(IssueNumber(1), "yard-bot");
    store
        .append_event(id, "after_merge.issue_closed", &json!({}))
        .unwrap();
    store
        .append_event(id, "after_merge.done", &json!({}))
        .unwrap();
    store.close_ticket(id).unwrap();
}

#[test]
fn a_sighting_hold_closes_quiet_once_its_days_and_base_runs_are_met() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    let rule = "{ days = 2, base_runs = 3 }";
    github.set_base_runs(Some(3));
    clock.advance(DAY);
    let polled = quiet_poll(&store, &github, rule).unwrap();
    assert!(polled.quiet.is_empty());
    // Not asked before the days are met.
    assert!(github.base_runs_asked().is_empty());
    clock.advance(DAY);
    let polled = quiet_poll(&store, &github, rule).unwrap();
    assert_eq!(polled.quiet, vec![id]);
    assert_eq!(
        github.base_runs_asked(),
        vec![crate::types::Timestamp(1_000)]
    );
    assert_eq!(close_reasons(&store, id), vec![crate::store::QUIET]);
    assert_eq!(store.close_requested().unwrap(), vec![id]);
    // One request.
    quiet_poll(&store, &github, rule).unwrap();
    assert_eq!(close_reasons(&store, id).len(), 1);
}

#[test]
fn base_runs_are_asked_at_most_once_a_day_and_both_conditions_must_hold() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    let rule = "{ days = 1, base_runs = 3 }";
    github.set_base_runs(Some(2));
    clock.advance(DAY);
    assert!(quiet_poll(&store, &github, rule).unwrap().quiet.is_empty());
    github.set_base_runs(Some(3));
    clock.advance(DAY / 2);
    assert!(quiet_poll(&store, &github, rule).unwrap().quiet.is_empty());
    assert_eq!(github.base_runs_asked().len(), 1);
    clock.advance(DAY / 2);
    assert_eq!(quiet_poll(&store, &github, rule).unwrap().quiet, vec![id]);
    assert_eq!(github.base_runs_asked().len(), 2);
}

#[test]
fn a_failed_ask_for_base_runs_closes_nothing() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    github.set_base_runs(None);
    clock.advance(2 * DAY);
    assert!(quiet_poll(&store, &github, "{ days = 1, base_runs = 1 }").is_err());
    assert!(close_reasons(&store, id).is_empty());
}

#[test]
fn days_alone_close_quiet_when_base_runs_is_absent_and_no_rule_closes_nothing() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    clock.advance(3 * DAY);
    assert!(run_poll(&store, &github).quiet.is_empty());
    let polled = quiet_poll(&store, &github, "{ days = 3 }").unwrap();
    assert_eq!(polled.quiet, vec![id]);
    assert!(github.base_runs_asked().is_empty());
}

#[test]
fn a_hold_set_again_starts_the_quiet_clock_over() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    let rule = "{ days = 2 }";
    clock.advance(DAY);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Seen it again."));
    quiet_poll(&store, &github, rule).unwrap();
    store.hold(id, &Hold::Sighting).unwrap();
    clock.advance(DAY);
    assert!(quiet_poll(&store, &github, rule).unwrap().quiet.is_empty());
    clock.advance(DAY);
    assert_eq!(quiet_poll(&store, &github, rule).unwrap().quiet, vec![id]);
}

#[test]
fn a_new_sighting_on_a_github_reopened_merged_issue_reopens_its_ticket() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    store
        .append_event(id, "merge.done", &json!({"commit": "fixed-head"}))
        .unwrap();
    finish_close(&store, &github, id);
    github.set_issue_state(IssueNumber(1), IssueState::Open);
    github.add_comment(
        IssueNumber(1),
        comment(
            1,
            "tester",
            "Failed again on fixed-head, which contains the fix.",
        ),
    );

    run_poll(&store, &github);

    assert_eq!(
        github.issue_state(REPO, IssueNumber(1)).unwrap(),
        IssueState::Open,
        "yard must not close the issue again after a new authorized sighting"
    );
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);
    assert_eq!(named(&store, id, "ticket.reopened").len(), 1);
}

#[test]
fn merged_issue_reopen_without_new_authorized_sighting_is_undone() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    store
        .append_event(id, "merge.done", &json!({"commit": "fixed-head"}))
        .unwrap();
    finish_close(&store, &github, id);
    github.set_issue_state(IssueNumber(1), IssueState::Open);
    github.add_comment(IssueNumber(1), comment(1, "member", "Please reopen."));
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
    assert_eq!(
        github.issue_state(REPO, IssueNumber(1)).unwrap(),
        IssueState::Closed
    );
    assert!(named(&store, id, "ticket.reopened").is_empty());
}

#[test]
fn sighting_on_head_without_fix_leaves_merged_issue_closed() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    store
        .append_event(id, "merge.done", &json!({"commit": "fixed-head"}))
        .unwrap();
    finish_close(&store, &github, id);
    // The sighting producer leaves the issue closed for a head without the fix.
    github.add_comment(
        IssueNumber(1),
        comment(1, "tester", "Failed on an older head."),
    );
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
    assert_eq!(
        github.issue_state(REPO, IssueNumber(1)).unwrap(),
        IssueState::Closed
    );
    assert!(named(&store, id, "ticket.reopened").is_empty());
}

#[test]
fn a_sighting_reopens_a_ticket_closed_quiet_and_its_issue() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    clock.advance(DAY);
    quiet_poll(&store, &github, "{ days = 1 }").unwrap();
    finish_close(&store, &github, id);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Back again."));
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);
    assert_eq!(named(&store, id, "ticket.reopened").len(), 1);
    assert_eq!(github.reopened(), vec![IssueNumber(1)]);
    assert_eq!(named(&store, id, "issue.reopened").len(), 1);
    // The reopened issue is no close request, and is reopened once.
    run_poll(&store, &github);
    assert_eq!(close_reasons(&store, id), vec![crate::store::QUIET]);
    assert_eq!(github.reopened(), vec![IssueNumber(1)]);
    assert!(store.holds(id).unwrap().is_empty());
}

#[test]
fn a_sighting_does_not_reopen_a_ticket_closed_another_way() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    store
        .append_event(
            id,
            "close.requested",
            &json!({"reason": "done", "by": "surveyor"}),
        )
        .unwrap();
    finish_close(&store, &github, id);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Back again."));
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
    assert!(named(&store, id, "ticket.reopened").is_empty());
    assert!(github.reopened().is_empty());
}

#[test]
fn quiet_close_requires_days() {
    let text = crate::config::testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nquiet_close = { base_runs = 2 }\n",
        1,
    );
    assert!(Config::parse(&text, Path::new("etc")).is_err());
}

/// A ticket closed `quiet` and opened again by a sighting.
fn reopened_by_a_sighting(
    store: &Store,
    clock: &crate::ports::clock::fake::FakeClock,
    github: &FakeCodeHost,
) -> TicketId {
    let id = sighting_held(store, github);
    clock.advance(DAY);
    quiet_poll(store, github, "{ days = 1 }").unwrap();
    finish_close(store, github, id);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Back again."));
    run_poll(store, github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);
    id
}

#[test]
fn saved_work_of_a_ticket_closed_again_keeps_its_days_from_the_latest_close() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = reopened_by_a_sighting(&store, &clock, &github);
    // The first close saved work; the second saved more, a month later.
    clock.advance(31 * DAY);
    store
        .append_event(
            id,
            "close.requested",
            &json!({"reason": "done", "by": "surveyor"}),
        )
        .unwrap();
    store.append_event(id, "close.saved", &json!({})).unwrap();
    finish_close(&store, &github, id);
    let month_ago =
        |store: &Store| crate::types::Timestamp(store.now().0 - 30 * DAY.as_millis() as i64);
    assert!(
        store
            .closed_saves_before(month_ago(&store))
            .unwrap()
            .is_empty()
    );
    clock.advance(31 * DAY);
    assert_eq!(
        store.closed_saves_before(month_ago(&store)).unwrap(),
        vec![id]
    );
}

#[test]
fn a_ticket_whose_issue_left_the_fence_or_was_skipped_is_not_closed_quiet() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    clock.advance(DAY);
    github.edit_issue(IssueNumber(1), |issue| issue.labels.clear());
    assert!(
        quiet_poll(&store, &github, "{ days = 1 }")
            .unwrap()
            .quiet
            .is_empty()
    );
    assert!(close_reasons(&store, id).is_empty());
    // Back in the fence but skipped.
    github.edit_issue(IssueNumber(1), |issue| {
        issue.labels = vec!["yard".into(), "wontfix".into()];
    });
    let skipping = config_import(
        "[\"bug\"]\nquiet_close = { days = 1 }",
        Some("yard"),
        "surveyor",
        "skip_labels = [\"wontfix\"]\n",
    );
    let polled = poll(&store, &skipping, &github, REPO, &same).unwrap();
    assert!(polled.quiet.is_empty() && close_reasons(&store, id).is_empty());
    // Unskipped, it closes.
    github.edit_issue(IssueNumber(1), |issue| issue.labels = vec!["yard".into()]);
    assert_eq!(
        quiet_poll(&store, &github, "{ days = 1 }").unwrap().quiet,
        vec![id]
    );
}

#[test]
fn a_quiet_close_leaves_a_close_already_asked_for_alone() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    store
        .append_event(
            id,
            "close.requested",
            &json!({"reason": "abandoned", "by": "surveyor"}),
        )
        .unwrap();
    clock.advance(DAY);
    assert!(
        quiet_poll(&store, &github, "{ days = 1 }")
            .unwrap()
            .quiet
            .is_empty()
    );
    assert_eq!(close_reasons(&store, id), vec!["abandoned"]);
    finish_close(&store, &github, id);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Back again."));
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Closed);
    assert!(named(&store, id, "ticket.reopened").is_empty());
}

#[test]
fn days_alone_ask_for_the_quiet_close_once_a_ticket() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    clock.advance(DAY);
    assert_eq!(
        quiet_poll(&store, &github, "{ days = 1 }").unwrap().quiet,
        vec![id]
    );
    clock.advance(DAY);
    assert!(
        quiet_poll(&store, &github, "{ days = 1 }")
            .unwrap()
            .quiet
            .is_empty()
    );
    assert_eq!(close_reasons(&store, id), vec![crate::store::QUIET]);
}

#[test]
fn a_hold_set_again_while_the_runs_were_asked_is_not_closed_on_the_old_ones() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    let judged = store.sighting_set_at(id).unwrap().unwrap();
    clock.advance(2 * DAY);
    store.clear_hold(id, Some(&Hold::Sighting)).unwrap();
    store.hold(id, &Hold::Sighting).unwrap();
    assert!(!store.close_quiet(id, judged).unwrap());
    assert!(close_reasons(&store, id).is_empty());
    let current = store.sighting_set_at(id).unwrap().unwrap();
    assert!(store.close_quiet(id, current).unwrap());
}

#[test]
fn a_reopened_ticket_has_no_hold_left() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    store
        .hold(
            id,
            &Hold::Date {
                until: crate::types::Timestamp(i64::MAX / 2),
            },
        )
        .unwrap();
    clock.advance(DAY);
    quiet_poll(&store, &github, "{ days = 1 }").unwrap();
    finish_close(&store, &github, id);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Back again."));
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);
    assert!(store.holds(id).unwrap().is_empty());
}

#[test]
fn an_issue_closed_by_hand_after_a_reopening_is_a_close_request() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = reopened_by_a_sighting(&store, &clock, &github);
    assert!(store.close_requested().unwrap().is_empty());
    github.close_by(IssueNumber(1), "maintainer");
    run_poll(&store, &github);
    assert_eq!(store.close_requested().unwrap(), vec![id]);
}

#[test]
fn a_sighting_during_a_quiet_close_opens_the_ticket_once_it_has_closed() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    let id = sighting_held(&store, &github);
    clock.advance(DAY);
    quiet_poll(&store, &github, "{ days = 1 }").unwrap();
    clock.advance(DAY);
    github.add_comment(IssueNumber(1), comment_at(1, "tester", "Again.", LATER));
    run_poll(&store, &github);
    // Still open and closing; the hold is gone.
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);
    assert!(store.holds(id).unwrap().is_empty());
    finish_close(&store, &github, id);
    run_poll(&store, &github);
    assert_eq!(store.ticket(id).unwrap().state, TicketState::Open);
    assert_eq!(named(&store, id, "ticket.reopened").len(), 1);
    assert_eq!(github.reopened(), vec![IssueNumber(1)]);
}

#[test]
fn a_sighting_posted_before_the_hold_was_set_does_not_end_it() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    let before = store.now();
    clock.advance(DAY);
    store.hold(id, &Hold::Sighting).unwrap();
    github.add_comment(IssueNumber(1), comment_at(1, "tester", "Old.", before));
    run_poll(&store, &github);
    assert_eq!(store.holds(id).unwrap(), vec![Hold::Sighting]);
    github.add_comment(IssueNumber(1), comment_at(2, "tester", "New.", LATER));
    run_poll(&store, &github);
    assert!(store.holds(id).unwrap().is_empty());
}

/// D-1064-1: a repo with no `import.triage` sends its imported parks and
/// its triage topics to the repo's role, not to `[console] triage`.
#[test]
fn a_repo_without_import_triage_uses_the_repos_role() {
    let (store, _clock) = store();
    let config = config_repo_role();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    github.add_issue(issue(2, "member", &["yard"]));
    let made = poll(&store, &config, &github, REPO, &same).unwrap().made;
    for id in &made {
        let park = store.open_park(*id).unwrap().expect("parked imported");
        assert_eq!(park.addressee, "switchyard", "{id:?}");
    }
    let id = made[0];
    github.add_comment(IssueNumber(2), comment(1, "stranger", "Outside."));
    let topics = poll(&store, &config, &github, REPO, &same).unwrap().topics;
    assert_eq!(topics.len(), 1);
    assert_eq!(store.post(topics[0]).unwrap().addressee, "switchyard");
    // Replaced text after triage reaches the same role.
    triage(&store, id);
    github.edit_issue(IssueNumber(1), |issue| issue.body = "Rewritten.".into());
    poll(&store, &config, &github, REPO, &same).unwrap();
    let replaced: Vec<_> = store
        .posts_since(crate::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.headline().starts_with("Outside text replaced on #1"))
        .collect();
    assert_eq!(replaced.len(), 1);
    assert_eq!(replaced[0].addressee, "switchyard");
}

/// D-1064-1: the publish path shows text it keeps to the repo's role when
/// the repo sets no `import.triage`.
#[test]
fn a_publish_tells_the_repos_role_when_the_repo_sets_no_triage() {
    let (store, _clock) = store();
    let config = config_repo_role();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "stranger", &["yard"]));
    let id = poll(&store, &config, &github, REPO, &same).unwrap().made[0];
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
                by: "switchyard",
                running: false,
            },
        )
        .unwrap();
    publish(&store, &config, &github, REPO, &same).unwrap();
    let told: Vec<_> = store
        .posts_since(crate::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.headline().starts_with("Outside text replaced"))
        .collect();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].addressee, "switchyard");
}

/// The import has just archived a closed issue's texts, so the first poll
/// after it must not ask for them again. The upserted comment does not change
/// the fake issue's `updated_at`, so it reaches the archive only if the poll
/// read the unchanged issue's comments.
#[test]
fn the_first_poll_after_an_import_does_not_reread_an_unchanged_closed_issue() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    github.add_issue(issue(1, "member", &["yard"]));
    github.set_issue_state(IssueNumber(1), IssueState::Closed);
    crate::import::github(&store, &config(), &github, REPO, &[], false, "surveyor").unwrap();
    let imported = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert_eq!(imported.len(), 1);

    github
        .upsert_comment(REPO, IssueNumber(1), "<!-- probe -->", "Read again.")
        .unwrap();
    run_poll(&store, &github);
    assert_eq!(
        store.archived_issue(REPO, IssueNumber(1)).unwrap(),
        imported,
        "the poll read the closed issue's comments again"
    );
}

#[test]
fn an_untouched_import_is_redacted_on_sync() {
    use crate::ports::github::redact::{Redacting, Redactor};
    const TOKEN: &str = "ghs_held0123456789token";
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    github.hold_tokens(&[TOKEN]);
    github.set_time(store.now());
    let mut imported = issue(1, "member", &["yard"]);
    imported.body = format!("A token: {TOKEN}");
    github.add_issue(imported);
    clock.advance(std::time::Duration::from_secs(5));
    let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
    let redacting = Redacting {
        code_host: &github,
        redactor: &redactor,
        failed: &|| {},
    };
    let clean = |text: &str| redacting.clean(text);
    crate::import::github(&store, &config(), &github, REPO, &[], false, "surveyor").unwrap();
    for _ in 0..2 {
        poll(&store, &config(), &redacting, REPO, &clean).unwrap();
        publish(&store, &config(), &redacting, REPO, &clean).unwrap();
    }
    let body = github.issue(IssueNumber(1)).unwrap().body;
    assert!(!body.contains(TOKEN), "imported body was not redacted");
    assert_eq!(replaced_notices(&store), 0);
}

/// Make a ticket for issue `number`, whose body is [`SECRET`], as an import
/// does; `on_github` says whether the issue is there to read.
fn import_secret(store: &Store, github: &FakeCodeHost, number: i64, on_github: bool) {
    let mut imported = issue(number, "member", &["yard"]);
    imported.body = SECRET.to_string();
    if on_github {
        github.add_issue(imported.clone());
    }
    let ticket = polled_ticket(&config().repos[REPO], REPO, "surveyor", &imported);
    store.import_ticket(&ticket, "surveyor").unwrap().unwrap();
}

/// Record an import that began at `began`, as `yard import github` does.
fn record_import(store: &Store, began: Timestamp) {
    let import = IssueImport {
        began,
        had_tickets: false,
    };
    store.record_import(REPO, &import, Some("yard")).unwrap();
}

#[test]
fn an_issue_that_cannot_be_read_leaves_the_rest_of_an_import_redacted() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    github.set_time(store.now());
    let clean = |text: &str| Ok::<_, crate::ports::PortError>(text.replace("lid", "[redacted]"));
    // #98 is older than the import; #99 is part of it.
    import_secret(&store, &github, 98, false);
    clock.advance(std::time::Duration::from_secs(5));
    let began = store.now();
    import_secret(&store, &github, 99, false);
    import_secret(&store, &github, 1, true);
    record_import(&store, began);
    clock.advance(std::time::Duration::from_secs(5));

    let failed = poll(&store, &config(), &github, REPO, &clean).unwrap_err();

    assert!(failed.to_string().contains("#99"), "{failed}");
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().body,
        clean(SECRET).unwrap()
    );
}

#[test]
fn a_stopped_poll_leaves_the_rest_of_an_import_to_the_next() {
    let (store, clock) = store();
    let github = FakeCodeHost::new();
    github.set_time(store.now());
    let clean = |text: &str| Ok::<_, crate::ports::PortError>(text.replace("lid", "[redacted]"));
    clock.advance(std::time::Duration::from_secs(5));
    let began = store.now();
    import_secret(&store, &github, 1, true);
    import_secret(&store, &github, 2, true);
    record_import(&store, began);
    let body = |number| github.issue(IssueNumber(number)).unwrap().body;

    // Yes to the poll and to the first issue, then no.
    let asked = std::cell::Cell::new(0);
    let twice = || {
        asked.set(asked.get() + 1);
        asked.get() <= 2
    };
    super::poll(&store, &config(), &github, REPO, &clean, &twice).unwrap();
    assert_eq!(
        (body(1), body(2)),
        (clean(SECRET).unwrap(), SECRET.to_string())
    );

    poll(&store, &config(), &github, REPO, &clean).unwrap();
    assert_eq!(body(2), clean(SECRET).unwrap());
}

#[test]
fn a_redacted_import_nobody_edited_is_not_reported_as_replaced() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let clean = |text: &str| Ok::<_, crate::ports::PortError>(text.replace("lid", "[redacted]"));
    let mut imported = issue(1, "member", &["yard"]);
    imported.body = SECRET.to_string();
    github.add_issue(imported.clone());
    // As `yard import github` does: the ticket is made and nothing is
    // written to the issue.
    let ticket = polled_ticket(&config().repos[REPO], REPO, "surveyor", &imported);
    let id = store
        .import_ticket(&ticket, "surveyor")
        .unwrap()
        .unwrap()
        .id;
    triage(&store, id);
    poll(&store, &config(), &github, REPO, &clean).unwrap();
    assert_eq!(
        github.issue(IssueNumber(1)).unwrap().body,
        clean(SECRET).unwrap(),
        "yard still writes the redacted text"
    );
    assert_eq!(replaced_notices(&store), 0);
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(
        !archived
            .iter()
            .any(|row| row.url.contains("#yard-replaced-")),
        "{archived:?}"
    );
}

/// Import issue 1 as `yard import github` does, with its title and text
/// holding `lid`, which the test redactor shortens, and triage it. Returns
/// its ticket.
fn imported_and_triaged(store: &Store, github: &FakeCodeHost) -> TicketId {
    let mut imported = issue(1, "member", &["yard"]);
    imported.title = "The lid sticks".to_string();
    imported.body = SECRET.to_string();
    github.add_issue(imported.clone());
    let ticket = polled_ticket(&config().repos[REPO], REPO, "surveyor", &imported);
    let id = store
        .import_ticket(&ticket, "surveyor")
        .unwrap()
        .unwrap()
        .id;
    triage(store, id);
    id
}

/// How many notices yard has posted that a text on issue 1 was replaced on
/// GitHub.
fn replaced_notices(store: &Store) -> usize {
    store
        .posts_since(crate::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| {
            post.headline()
                .starts_with(&replaced_text_headline(IssueNumber(1)))
        })
        .count()
}

#[test]
fn a_redacted_import_nobody_edited_is_not_reported_on_poll() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let clean = |text: &str| Ok::<_, crate::ports::PortError>(text.replace("lid", "[redacted]"));
    imported_and_triaged(&store, &github);
    poll(&store, &config(), &github, REPO, &clean).unwrap();
    let written = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(
        written.title,
        clean("The lid sticks").unwrap(),
        "title redacted"
    );
    assert_eq!(written.body, clean(SECRET).unwrap(), "body redacted");
    assert!(
        store
            .archived_issue(REPO, IssueNumber(1))
            .unwrap()
            .iter()
            .all(|row| !row.url.contains("#yard-replaced-"))
    );
    assert_eq!(replaced_notices(&store), 0);
}

#[test]
fn a_redacted_import_edited_in_yard_is_published_without_a_notice() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let clean = |text: &str| Ok::<_, crate::ports::PortError>(text.replace("lid", "[redacted]"));
    let id = imported_and_triaged(&store, &github);
    let at = store.ticket(id).unwrap().revision;
    store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(at),
                title: Some("A new title."),
                body: Some("It leaks more."),
                by: "surveyor",
                running: false,
            },
        )
        .unwrap();
    publish(&store, &config(), &github, REPO, &clean).unwrap();
    let written = github.issue(IssueNumber(1)).unwrap();
    assert_eq!(written.title, "A new title.");
    assert_eq!(written.body, "It leaks more.");
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    assert!(
        !archived
            .iter()
            .any(|row| row.url.contains("#yard-replaced-")),
        "{archived:?}"
    );
    assert_eq!(replaced_notices(&store), 0);
}

#[test]
fn a_real_edit_of_a_redacted_import_is_kept_and_reported_once() {
    let (store, _clock) = store();
    let github = FakeCodeHost::new();
    let clean = |text: &str| Ok::<_, crate::ports::PortError>(text.replace("lid", "[redacted]"));
    imported_and_triaged(&store, &github);
    github.edit_issue(IssueNumber(1), |issue| {
        issue.body = "Someone's real edit.".into()
    });
    poll(&store, &config(), &github, REPO, &clean).unwrap();
    poll(&store, &config(), &github, REPO, &clean).unwrap();
    let archived = store.archived_issue(REPO, IssueNumber(1)).unwrap();
    let rows: Vec<_> = archived
        .iter()
        .filter(|row| row.url.contains("#yard-replaced-"))
        .collect();
    assert_eq!(rows.len(), 1, "{archived:?}");
    assert!(rows[0].body.contains("Someone's real edit."), "{rows:?}");
    assert_eq!(replaced_notices(&store), 1);
}
