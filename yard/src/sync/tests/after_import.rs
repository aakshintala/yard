//! The first polls after an import (move.md section 5).

use std::time::Duration;

use super::*;
use crate::ports::clock::Clock;
use crate::ports::clock::fake::FakeClock;
use crate::store::testing::execute;

/// Time passes, and GitHub's changes from now on are dated by the clock.
fn pass_time(clock: &FakeClock, github: &FakeGitHub) {
    clock.advance(Duration::from_secs(60));
    github.set_time(clock.now());
}

fn import(store: &Store, config: &Config, github: &FakeGitHub) {
    crate::import::github(store, config, github, REPO, &[], false, "surveyor").unwrap();
}

/// The ticket of issue #1, polled, triaged and held for a sighting; then a
/// sighting, an outside comment and a close, all before a second import.
/// The first poll after it, under `after`, acts on all three.
fn acted_on_after_a_second_import(after: &Config) {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    pass_time(&clock, &github);
    github.add_issue(issue(1, "member", &["yard"]));
    let id = run_poll(&store, &github).made[0];
    triage(&store, id);
    store.hold(id, &Hold::Sighting).unwrap();

    pass_time(&clock, &github);
    github.add_comment(IssueNumber(1), comment(1, "tester", "Seen again."));
    github.add_comment(IssueNumber(1), comment(2, "stranger", "Mine too."));
    github.set_issue_state(IssueNumber(1), IssueState::Closed);

    pass_time(&clock, &github);
    import(&store, after, &github);
    let polled = poll(&store, after, &github, REPO, &same).unwrap();

    assert_eq!(
        polled.topics.len(),
        1,
        "the outside comment opened no topic"
    );
    assert_eq!(
        store.sighting_set_at(id).unwrap(),
        None,
        "the sighting cleared no hold"
    );
    assert_eq!(
        store.close_requested().unwrap(),
        vec![id],
        "the close was not asked for"
    );
}

#[test]
fn what_changed_on_a_tickets_issue_before_an_import_is_acted_on_after_it() {
    acted_on_after_a_second_import(&config());
}

#[test]
fn the_same_after_an_import_with_only_label_removed() {
    acted_on_after_a_second_import(&config_with("[\"bug\", \"area:*\"]", None, "surveyor"));
}

#[test]
fn the_first_poll_reads_only_what_changed_since_the_import_began() {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    pass_time(&clock, &github);
    for number in [1, 2] {
        github.add_issue(issue(number, "member", &["yard"]));
        github.set_issue_state(IssueNumber(number), IssueState::Closed);
    }
    pass_time(&clock, &github);
    import(&store, &config(), &github);
    pass_time(&clock, &github);
    github.add_comment(IssueNumber(2), comment(1, "stranger", "Still here."));

    let before = github.comment_reads().len();
    run_poll(&store, &github);
    assert_eq!(github.comment_reads()[before..], [IssueNumber(2)]);
}

#[test]
fn with_a_ticket_before_the_import_and_no_saved_place_only_older_tickets_are_read() {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    pass_time(&clock, &github);
    github.add_issue(issue(1, "member", &["yard"]));
    github.add_issue(issue(2, "member", &["yard"]));
    github.set_issue_state(IssueNumber(2), IssueState::Closed);
    // A ticket on #1 and no poll: as after an import the poll never ran
    // behind.
    import(&store, &config(), &github);
    execute(&store, "DELETE FROM issue_imports", []);
    pass_time(&clock, &github);
    import(&store, &config(), &github);

    let before = github.comment_reads().len();
    run_poll(&store, &github);
    assert_eq!(github.comment_reads()[before..], [IssueNumber(1)]);
}

#[test]
fn an_import_stopped_and_run_again_opens_no_topic_for_old_comments() {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    pass_time(&clock, &github);
    for number in [1, 2] {
        github.add_issue(issue(number, "member", &["yard"]));
    }
    github.add_comment(IssueNumber(1), comment(1, "stranger", "An old report."));
    execute(
        &store,
        "CREATE TRIGGER stop BEFORE INSERT ON tickets WHEN NEW.github_issue = 2
         BEGIN SELECT RAISE(ABORT, 'stopped'); END",
        [],
    );
    crate::import::github(&store, &config(), &github, REPO, &[], false, "surveyor").unwrap_err();
    assert!(
        store
            .ticket_for_issue(REPO, IssueNumber(1))
            .unwrap()
            .is_some()
    );
    execute(&store, "DROP TRIGGER stop", []);
    pass_time(&clock, &github);
    import(&store, &config(), &github);

    let reads = github.comment_reads().len();
    assert!(run_poll(&store, &github).topics.is_empty());
    assert_eq!(github.comment_reads()[reads..], [IssueNumber(1)]);
}

#[test]
fn a_dry_run_records_nothing_for_the_poll() {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    pass_time(&clock, &github);
    crate::import::github(&store, &config(), &github, REPO, &[], true, "surveyor").unwrap();
    assert_eq!(store.poll_import(REPO, Some("yard")).unwrap(), None);
}

#[test]
fn a_poll_that_stops_partway_goes_on_from_where_it_got_to() {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    for number in [1, 2, 3] {
        pass_time(&clock, &github);
        github.add_issue(issue(number, "member", &["yard"]));
        github.set_issue_state(IssueNumber(number), IssueState::Closed);
    }
    github.fail_comments_of(Some(IssueNumber(3)));
    poll(&store, &config(), &github, REPO, &same).unwrap_err();
    assert_eq!(github.comment_reads(), [1, 2, 3].map(IssueNumber));

    github.fail_comments_of(None);
    run_poll(&store, &github);
    // #2 is at the saved place, which is asked for again; #1 is not.
    assert_eq!(github.comment_reads()[3..], [2, 3].map(IssueNumber));
}

#[test]
fn only_label_changed_with_no_import_after_it_reads_from_the_first_issue() {
    let (store, clock) = store();
    let github = FakeGitHub::new();
    pass_time(&clock, &github);
    github.add_issue(issue(1, "member", &["yard"]));
    github.set_issue_state(IssueNumber(1), IssueState::Closed);
    pass_time(&clock, &github);
    import(&store, &config(), &github);
    let unfenced = config_with("[\"bug\"]", None, "surveyor");

    let before = github.comment_reads().len();
    poll(&store, &unfenced, &github, REPO, &same).unwrap();
    assert_eq!(github.comment_reads()[before..], [IssueNumber(1)]);
}
