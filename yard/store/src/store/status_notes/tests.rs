use serde_json::json;

use super::*;
use crate::store::testing::{execute, new_ticket, store, ticket};
use crate::store::{Activating, NewTicket};
use crate::values::clock::fake::FakeClock;
use crate::values::ids::JobId;
use crate::values::runner::{JobKind, JobState, Usage};
use std::sync::Arc;

const REPO: &str = "example/widgets";
const ROLE: &str = "flywheel";

/// The test store with flywheel activating, at day 10.
pub(super) fn activating() -> (Store, Arc<FakeClock>) {
    let (store, clock) = store();
    clock.step(Timestamp(10 * DAY_MS));
    let mut routing = crate::store::testing::routing();
    routing.activating.insert(
        ROLE.to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    (store.with_routing(routing), clock)
}

fn park(store: &Store, id: TicketId) {
    let payload = json!({"step": "build", "reason": "ci_failed", "seen": "ci red", "logs": []});
    store.append_event(id, "parked", &payload).unwrap();
}

pub(super) fn end(store: &Store, activation: i64) {
    execute(
        store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled' WHERE id = ?1",
        [activation],
    );
}

/// The note's activation when `queued` is it, or once `queued`, its
/// preparation run, has ended.
fn past_prep(store: &Store, queued: i64) -> i64 {
    if !store.is_status_prep(queued).unwrap() {
        return queued;
    }
    end(store, queued);
    store.queue_missed_status_notes().unwrap();
    store
        .conn
        .query_row(
            "SELECT MAX(id) FROM activations WHERE subject_kind = 'status'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// A note started now, past any preparation run: its activation.
pub(super) fn note_now(store: &Store) -> i64 {
    past_prep(store, store.note_status(REPO, OWNER).unwrap())
}

/// The notes due now, each past any preparation run.
fn due(store: &Store) -> Vec<i64> {
    let queued = store.queue_due_status(4).unwrap();
    queued.into_iter().map(|id| past_prep(store, id)).collect()
}

/// The status activations of the store, by subject.
fn status_subjects(store: &Store) -> Vec<String> {
    store
        .conn
        .prepare("SELECT subject_id FROM activations WHERE subject_kind = 'status' ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_status_slug_is_the_repo_name_then_status() {
    assert_eq!(status_slug("example/Widgets"), "widgets-status");
    assert_eq!(status_slug("yard"), "yard-status");
    assert_eq!(status_slug("owner/my_repo"), "my-repo-status");
    assert_eq!(status_slug("owner/foo.js"), "foo-js-status");
    assert_eq!(status_slug("owner/123"), "repo-123-status");
}

#[test]
fn valid_repo_names_open_channels_on_demand_and_on_schedule() {
    let (store, clock) = activating();
    let mut routing = crate::store::testing::routing();
    routing.activating = store.routing.activating.clone();
    let long = format!("owner/{}", "a".repeat(134));
    for repo in ["owner/my_repo", "owner/foo.js", "owner/123", long.as_str()] {
        routing
            .repo_roles
            .insert(repo.to_string(), ROLE.to_string());
    }
    let store = store.with_routing(routing);
    for repo in ["owner/my_repo", "owner/foo.js", "owner/123", long.as_str()] {
        let activation = store.note_status(repo, OWNER).unwrap();
        let work = store.work(&status_slug(repo)).unwrap();
        assert!(work.name.len() <= 140 && work.scope.len() <= 140);
        end(&store, activation);
    }
    let id = ticket(&store, "Scheduled", &[]).id;
    execute(
        &store,
        "UPDATE tickets SET repo = ?1 WHERE id = ?2",
        rusqlite::params![long, id.0],
    );
    park(&store, id);
    clock.step(Timestamp(10 * DAY_MS + 4 * HOUR_MS));
    let queued = due(&store);
    assert_eq!(queued.len(), 1);
}

#[test]
fn repeated_test_failures_and_spend_stops_show_in_the_pack() {
    let (store, _) = activating();
    let id = ticket(&store, "Repeated", &[]).id;
    for name in ["ci.tests_failed", "spend.stopped"] {
        for _ in 0..2 {
            store.append_event(id, name, &json!({})).unwrap();
        }
    }
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let note = store
        .status_note(subject.strip_prefix("status:").unwrap().parse().unwrap())
        .unwrap();
    let pack = store.status_facts(&note).unwrap();
    assert!(pack.contains("ci.tests_failed 2 times"), "{pack}");
    assert!(pack.contains("spend.stopped 2 times"), "{pack}");
}

#[test]
fn a_note_is_due_only_after_its_period_and_only_with_pack_activity() {
    let (store, clock) = activating();
    // No activity: nothing is due.
    assert!(store.queue_due_status(4).unwrap().is_empty());
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    let [first] = due(&store).try_into().unwrap();
    let row = store.activation(first).unwrap();
    assert_eq!(row.role, ROLE);
    let note = store.status_note(1).unwrap();
    assert_eq!(row.subject, "status:1");
    assert_eq!((note.repo.as_str(), note.by.as_str()), (REPO, "yardd"));
    // The channel is open, by the role.
    assert_eq!(store.work("widgets-status").unwrap().slug, "widgets-status");
    // One live note at a time, and none inside the period.
    assert!(store.queue_due_status(4).unwrap().is_empty());
    end(&store, first);
    clock.step(Timestamp(10 * DAY_MS + 3 * HOUR_MS));
    park(&store, id);
    assert!(store.queue_due_status(4).unwrap().is_empty());
    // The period passed and a park came after the last note: due.
    clock.step(Timestamp(10 * DAY_MS + 4 * HOUR_MS));
    let [second] = due(&store).try_into().unwrap();
    end(&store, second);
    // A period with no activity since the last note: not due.
    clock.step(Timestamp(10 * DAY_MS + 9 * HOUR_MS));
    assert!(store.queue_due_status(4).unwrap().is_empty());
    // every_hours 0 turns the schedule off.
    park(&store, id);
    assert!(store.queue_due_status(0).unwrap().is_empty());
    assert_eq!(status_subjects(&store), ["1", "2"]);
}

#[test]
fn ticketless_role_questions_start_at_most_one_scheduled_note() {
    let store = two_ticketless_questions();
    let queued = store.queue_due_status(4).unwrap();
    assert!(
        queued.len() <= 1,
        "expected at most one note, got {}",
        queued.len()
    );
}

/// Flywheel runs four quiet repos, `example/a` to `example/d`, and asks the
/// owner two questions that are about no ticket.
fn two_ticketless_questions() -> Store {
    let (store, _) = activating();
    let mut routing = crate::store::testing::routing();
    routing.activating = store.routing.activating.clone();
    for repo in ["example/a", "example/b", "example/c", "example/d"] {
        routing
            .repo_roles
            .insert(repo.to_string(), ROLE.to_string());
    }
    let store = store.with_routing(routing);
    for title in ["First question?", "Second question?"] {
        let body = json!({
            "topic": "widgets", "keep_list": false, "title": title,
            "context": ["A decision is needed."], "options": [
                {"key": "A", "label": "Yes", "recommended": true}],
            "recommendation": "Yes."
        })
        .to_string();
        store
            .new_post(&crate::store::NewPost {
                sender: ROLE.to_string(),
                addressee: Some(OWNER.to_string()),
                kind: crate::store::PostKind::Question,
                ticket: None,
                reply_to: None,
                body,
            })
            .unwrap();
    }
    store
}

#[test]
fn a_question_or_alert_about_a_ticket_of_the_repo_is_not_activity() {
    let (store, _) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    let question = json!({
        "topic": "widgets", "keep_list": false, "title": "Ship it?",
        "context": ["A decision is needed."], "options": [
            {"key": "A", "label": "Yes", "recommended": true}],
        "recommendation": "Yes."
    })
    .to_string();
    for (kind, body) in [
        (crate::store::PostKind::Question, question),
        (
            crate::store::PostKind::Alert,
            "The runner is full.".to_string(),
        ),
    ] {
        store
            .new_post(&crate::store::NewPost {
                sender: ROLE.to_string(),
                addressee: Some(OWNER.to_string()),
                kind,
                ticket: Some(id),
                reply_to: None,
                body,
            })
            .unwrap();
    }
    assert!(store.queue_due_status(4).unwrap().is_empty());
}

#[test]
fn a_parked_ticket_in_a_quiet_repo_still_makes_its_note_due_beside_ticketless_questions() {
    let store = two_ticketless_questions();
    let parked = store
        .new_ticket(&NewTicket {
            repo: "example/a".to_string(),
            ..new_ticket("Fix the socket path", &[])
        })
        .unwrap()
        .id;
    park(&store, parked);
    let [first] = due(&store).try_into().unwrap();
    assert_eq!(store.activation(first).unwrap().role, ROLE);
    assert_eq!(store.status_note(1).unwrap().repo, "example/a");
}

#[test]
fn ticketless_questions_start_no_note_and_stay_out_of_the_pack() {
    let store = two_ticketless_questions();
    assert!(store.queue_due_status(4).unwrap().is_empty());
    let note = StatusNote {
        id: 0,
        repo: "example/a".to_string(),
        role: ROLE.to_string(),
        by: "yardd".to_string(),
        at: Timestamp(0),
    };
    assert!(!store.status_facts(&note).unwrap().contains("question?"));
}

#[test]
fn a_merge_hold_counts_as_activity() {
    let (store, clock) = activating();
    let since = Through::default();
    let held = ticket(&store, "Hold me", &[]).id;
    assert!(!store.status_activity(REPO, since).unwrap());
    clock.step(Timestamp(10 * DAY_MS + HOUR_MS));
    store
        .set_merge_hold(held, true, OWNER, Some("wait for the release"))
        .unwrap();
    assert!(store.status_activity(REPO, since).unwrap());
}

#[test]
fn a_note_on_demand_is_refused_naming_why_and_resets_the_clock() {
    let (plain, _) = store();
    // The test routing names flywheel, which has activations off.
    let error = plain.note_status(REPO, OWNER).unwrap_err().to_string();
    assert!(error.contains("activations off"), "{error}");
    let (store, _) = activating();
    let error = store
        .note_status("example/other", OWNER)
        .unwrap_err()
        .to_string();
    assert!(error.contains("has no role"), "{error}");
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    let first = note_now(&store);
    assert_eq!(store.status_note(1).unwrap().by, OWNER);
    let error = store.note_status(REPO, OWNER).unwrap_err().to_string();
    assert!(error.contains(&format!("A-{first}")), "{error}");
    end(&store, first);
    // The note on demand reset the clock: the schedule waits a period.
    assert!(store.queue_due_status(4).unwrap().is_empty());
    assert_eq!(status_subjects(&store), ["1"]);
}

#[test]
fn the_pack_names_parks_holds_and_milestones_and_says_none_for_an_empty_list() {
    let (store, clock) = activating();
    let quiet = store.status_facts(&StatusNote {
        id: 1,
        repo: REPO.to_string(),
        role: ROLE.to_string(),
        by: "yardd".to_string(),
        at: store.now(),
    });
    let quiet = quiet.unwrap();
    assert!(quiet.contains("This is the repo's first note."), "{quiet}");
    assert!(quiet.contains("### Merge holds\n\nNone.\n"), "{quiet}");
    assert!(quiet.contains("### Milestones\n\nNone.\n"), "{quiet}");
    let parked = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, parked);
    let held = ticket(&store, "Ship the card", &[]).id;
    store
        .set_merge_hold(held, true, OWNER, Some("wait for the release"))
        .unwrap();
    clock.step(Timestamp(10 * DAY_MS + HOUR_MS));
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    assert!(
        pack.contains(&format!("- {held} Ship the card: held by owner")),
        "{pack}"
    );
    assert!(pack.contains("wait for the release"), "{pack}");
    assert!(
        pack.contains(&format!("- {parked} Fix the socket path")),
        "{pack}"
    );
    assert!(pack.contains("- (no milestone): 2 open"), "{pack}");
    assert!(
        pack.contains("### Cost\n\nAs expected: leave cost out of the note."),
        "{pack}"
    );
}

#[test]
fn an_unknown_routing_skips_every_repo_silently() {
    let (store, _) = store();
    let store = store.with_routing(crate::store::testing::team());
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    assert!(store.queue_due_status(4).unwrap().is_empty());
}

#[test]
fn activity_a_note_already_held_is_not_counted_again_in_the_same_millisecond() {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    let [first] = due(&store).try_into().unwrap();
    end(&store, first);
    // No time passes before the note ends; four hours pass with no activity.
    clock.step(Timestamp(10 * DAY_MS + 4 * HOUR_MS));
    assert!(store.queue_due_status(4).unwrap().is_empty());
}

#[test]
fn a_failed_note_does_not_consume_its_activity() {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    let [first] = due(&store).try_into().unwrap();
    execute(
        &store,
        "UPDATE activations SET state = 'ended', end_reason = 'failed' WHERE id = ?1",
        [first],
    );
    clock.step(Timestamp(10 * DAY_MS + 4 * HOUR_MS));
    let [second] = due(&store).try_into().unwrap();
    assert_ne!(first, second);
}

#[test]
fn a_first_note_counts_activity_older_than_a_period() {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    clock.step(Timestamp(10 * DAY_MS + 30 * HOUR_MS));
    assert_eq!(due(&store).len(), 1);
}

#[test]
fn the_pack_keeps_every_item_and_a_questions_body() {
    let (store, _) = activating();
    for n in 0..12 {
        let id = ticket(&store, &format!("Stuck {n}"), &[]).id;
        park(&store, id);
    }
    let question = json!({
        "topic": "widgets", "keep_list": false, "title": "Approve the change?",
        "context": ["The release freezes on Friday."], "options": [
            {"key": "A", "label": "Ship it", "recommended": true}],
        "recommendation": "Approve before Friday."
    })
    .to_string();
    let t = ticket(&store, "Needs a ruling", &[]).id;
    let post = crate::store::NewPost {
        sender: ROLE.to_string(),
        addressee: Some(OWNER.to_string()),
        kind: crate::store::PostKind::Question,
        ticket: Some(t),
        reply_to: None,
        body: question,
    };
    store.new_post(&post).unwrap();
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    assert_eq!(pack.matches("Stuck ").count(), 12, "{pack}");
    assert!(!pack.contains("and 2 more"), "{pack}");
    // A question to the owner is a card, not news: the pack leaves it out.
    for said in [
        "Approve the change?",
        "The release freezes on Friday.",
        "Ship it",
        "Approve before Friday.",
    ] {
        assert!(!pack.contains(said), "{said}\n{pack}");
    }
}

#[test]
fn activity_after_a_note_in_the_same_millisecond_still_counts() {
    let (store, clock) = activating();
    let id = ticket(&store, "Fix the socket path", &[]).id;
    park(&store, id);
    let [first] = due(&store).try_into().unwrap();
    // A second park, in the same millisecond as the note, after it queued.
    park(&store, id);
    end(&store, first);
    clock.step(Timestamp(10 * DAY_MS + 4 * HOUR_MS));
    assert_eq!(due(&store).len(), 1);
}

#[test]
fn a_status_channel_is_numbered_when_another_channel_shows_its_name() {
    let (store, _clock) = activating();
    let mut routing = crate::store::testing::routing();
    routing.activating = store.routing.activating.clone();
    routing
        .repo_roles
        .insert(REPO.to_string(), ROLE.to_string());
    let store = store.with_routing(routing);
    store
        .open_work(&NewWork {
            slug: "other".to_string(),
            name: format!("{REPO} Status"),
            scope: "Taken by hand.".to_string(),
            keeper: None,
            by: OWNER.to_string(),
        })
        .unwrap();
    note_now(&store);
    assert_eq!(
        store.work(&status_slug(REPO)).unwrap().name,
        format!("2: {REPO} status")
    );
}

#[test]
fn a_failed_read_of_the_channels_ends_the_note_with_its_error() {
    let (store, _clock) = activating();
    store
        .open_work(&NewWork {
            slug: "other".to_string(),
            name: "Other".to_string(),
            scope: "Any.".to_string(),
            keeper: None,
            by: OWNER.to_string(),
        })
        .unwrap();
    execute(&store, "UPDATE works SET scope = CAST(x'ff' AS TEXT)", []);
    let error = store.note_status(REPO, OWNER).unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error}");
    // The note's transaction ended with it.
    assert!(store.conn.is_autocommit());
    assert!(status_subjects(&store).is_empty());
}

#[test]
fn a_busy_days_higher_spend_is_left_out_of_the_cost_section() {
    let (store, clock) = activating();
    let now = store.now().0;
    // One job and its merge, `at`.
    let merged = |at: i64, cost: f64| {
        let id = ticket(&store, &format!("Merged {at} {cost}"), &[]).id;
        execute(
            &store,
            "INSERT INTO runs (ticket_id, host, started_at) VALUES (?1, 'test', ?2)",
            rusqlite::params![id.0, at],
        );
        execute(
            &store,
            "INSERT INTO jobs (run_id, kind, key, started_at, ended_at, cost_usd)
             VALUES (last_insert_rowid(), 'build', ?1, ?2, ?2, ?3)",
            rusqlite::params![format!("job-{}", id.0), at, cost],
        );
        clock.step(Timestamp(at));
        store.append_event(id, "merge.done", &json!({})).unwrap();
    };
    // The 7 days before: $10 and one merge a day.
    for day in (1..=7).rev() {
        merged(now - day * DAY_MS - HOUR_MS, 10.0);
    }
    // The last 24 hours: spend up 80%, merges doubled, so each merge cost less.
    merged(now - 2 * HOUR_MS, 9.0);
    merged(now - HOUR_MS, 9.0);
    clock.step(Timestamp(now));
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    assert!(
        pack.contains("### Cost\n\nAs expected: leave cost out of the note."),
        "{pack}"
    );
}

/// One ticket with one job of `kind` and `cost` started and ended at `at`, merged then
/// when `merge` is set. Call in time order: the clock only moves on.
fn work(store: &Store, clock: &FakeClock, at: i64, kind: &str, cost: f64, merge: bool) {
    let id = ticket(store, &format!("Work {kind} {at} {cost}"), &[]).id;
    execute(
        store,
        "INSERT INTO runs (ticket_id, host, started_at) VALUES (?1, 'test', ?2)",
        rusqlite::params![id.0, at],
    );
    execute(
        store,
        "INSERT INTO jobs (run_id, kind, key, model, started_at, ended_at, cost_usd)
         VALUES (last_insert_rowid(), ?1, ?2, 'opus', ?3, ?3, ?4)",
        rusqlite::params![kind, format!("job-{}", id.0), at, cost],
    );
    if merge {
        clock.step(Timestamp(at));
        store.append_event(id, "fix.done", &json!({})).unwrap();
        store.append_event(id, "merge.done", &json!({})).unwrap();
    }
}

/// The 7 days before the last 24 hours of `now`: $10 and `merges` a day.
fn ordinary_week(store: &Store, clock: &FakeClock, now: i64, merges: u32) {
    for day in (1..=7).rev() {
        for n in 0..merges {
            let at = now - day * DAY_MS - HOUR_MS + i64::from(n);
            work(store, clock, at, "build", 10.0 / f64::from(merges), true);
        }
    }
}

/// The Cost section of a note started now.
fn cost_now(store: &Store) -> String {
    let activation = note_now(store);
    cost_of(store, activation)
}

/// The Cost section of the pack built now for `activation`, which then settles.
fn cost_of(store: &Store, activation: i64) -> String {
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    end(store, activation);
    let from = pack.split_once("### Cost\n\n").unwrap().1;
    from.split_once("\n\n### ").unwrap().0.to_string()
}

#[test]
fn running_ticket_uses_its_configured_pipeline() {
    use crate::values::pipeline::{Command, NodeType, Pipeline};
    use crate::values::pipeline_load::{Loaded, PipelineSetting};
    use std::collections::BTreeMap;
    use std::time::Duration;

    let (mut store, _) = activating();
    let mut pipeline = Pipeline::default_pipeline().clone();
    let check = pipeline
        .nodes
        .iter()
        .find(|node| node.name == "check")
        .unwrap()
        .clone();
    let mut format = check;
    format.name = "format".to_string();
    format.kind = NodeType::Command;
    format.edges = vec![
        ("pass".into(), "check".into()),
        ("fail".into(), "repair".into()),
    ];
    format.command = Some(Command {
        run: "cargo fmt --check".into(),
        timeout_secs: None,
        receipt: false,
    });
    pipeline
        .nodes
        .iter_mut()
        .find(|node| node.name == "build")
        .unwrap()
        .edges
        .iter_mut()
        .find(|(outcome, _)| outcome == "done")
        .unwrap()
        .1 = "format".into();
    pipeline.nodes.push(format);
    let loaded = Loaded {
        pipelines: BTreeMap::from([("custom".into(), Pipeline::keep(pipeline))]),
        forms: BTreeMap::new(),
    };
    store.pipelines = Some((
        loaded,
        BTreeMap::from([(REPO.into(), Some(PipelineSetting::One("custom".into())))]),
    ));
    let id = ticket(&store, "Custom pipeline", &[]).id;
    store.claim(id, "lane", Duration::from_secs(60)).unwrap();
    for (name, payload) in [
        (
            "claim.done",
            json!({"holder": "lane", "worktree": {"path": "worktrees/t-1", "branch": "yard/t-1"}}),
        ),
        ("questions.done", json!({"job": 1, "questions": []})),
        ("build.done", json!({"job": 2, "commit": "abc"})),
        (
            "command.done",
            json!({"job": 3, "commit": "abc", "node": "format"}),
        ),
        ("check.started", json!({"job": 4, "slot": 1})),
    ] {
        store.append_event(id, name, &payload).unwrap();
    }
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let note = store
        .status_note(subject.strip_prefix("status:").unwrap().parse().unwrap())
        .unwrap();
    let pack = store.status_facts(&note).unwrap();
    assert!(pack.contains("checking locally"), "{pack}");
    assert!(!pack.contains("pipeline changed"), "{pack}");
}

#[test]
fn repo_helper_spend_is_included_in_status_cost() {
    let (store, clock) = activating();
    let now = store.now().0;
    ordinary_week(&store, &clock, now, 1);
    work(&store, &clock, now - 2 * HOUR_MS, "build", 10.0, true);
    execute(
        &store,
        "INSERT INTO jobs (run_id, caller, kind, key, model, started_at, ended_at, cost_usd, slot_repo)
         VALUES (NULL, 'test', 'helper', 'helper-cost', 'opus', ?1, ?1, 30.0, ?2)",
        rusqlite::params![now - HOUR_MS, REPO],
    );
    clock.step(Timestamp(now));
    let cost = cost_now(&store);
    assert!(cost.starts_with("News:"), "{cost}");
    assert!(cost.contains("Last 24 hours: $40.00 spent"), "{cost}");
}

#[test]
fn progress_gives_the_last_day_and_the_daily_average_of_merges() {
    let (store, clock) = activating();
    let now = store.now().0;
    ordinary_week(&store, &clock, now, 2);
    work(&store, &clock, now - HOUR_MS, "build", 1.0, true);
    clock.step(Timestamp(now));
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    end(&store, activation);
    let from = pack.split_once("### Progress\n\n").expect(&pack).1;
    let section = from.split_once("\n\n### ").unwrap().0;
    assert_eq!(
        section,
        "- Tickets merged, last 24 hours: 1.\n\
         - Tickets merged, daily average of the 7 days before: 2.0."
    );
}

#[test]
fn progress_is_given_even_when_nothing_merged() {
    let (store, _) = activating();
    let activation = note_now(&store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    end(&store, activation);
    assert!(
        pack.contains(
            "### Progress\n\n- Tickets merged, last 24 hours: 0.\n\
             - Tickets merged, daily average of the 7 days before: 0.0."
        ),
        "{pack}"
    );
}

#[test]
fn a_wasteful_day_gives_both_periods_and_what_added_most() {
    let (store, clock) = activating();
    let now = store.now().0;
    ordinary_week(&store, &clock, now, 2);
    work(&store, &clock, now - 3 * HOUR_MS, "review", 12.0, false);
    work(&store, &clock, now - 2 * HOUR_MS, "build", 4.0, true);
    work(&store, &clock, now - HOUR_MS, "build", 4.0, true);
    clock.step(Timestamp(now));
    let cost = cost_now(&store);
    for said in [
        "News: spend and spend per merged ticket are both well above",
        "Last 24 hours: $20.00 spent, 2.0 tickets merged, $10.00 per merged ticket, \
         1.00 fix rounds per merged ticket.",
        "Daily average of the 7 days before: $10.00 spent, 2.0 tickets merged, \
         $5.00 per merged ticket, 1.00 fix rounds per merged ticket.",
        "- review: $12.00 against $0.00\n- build: $8.00 against $10.00",
        "- opus: $20.00 against $10.00",
    ] {
        assert!(cost.contains(said), "{said}\n{cost}");
    }
}

#[test]
fn a_day_with_no_merges_says_so_when_spend_is_up() {
    let (store, clock) = activating();
    let now = store.now().0;
    ordinary_week(&store, &clock, now, 1);
    work(&store, &clock, now - HOUR_MS, "build", 12.5, false);
    clock.step(Timestamp(now));
    let cost = cost_now(&store);
    assert!(
        cost.contains("nothing merged in the last 24 hours"),
        "{cost}"
    );
    assert!(
        cost.contains("Last 24 hours: $12.50 spent, nothing merged."),
        "{cost}"
    );
}

#[test]
fn a_quiet_day_a_young_repo_and_a_week_with_no_merges_are_not_news() {
    // Each merge cost five times as much, but the day spent less.
    let (store, clock) = activating();
    let now = store.now().0;
    ordinary_week(&store, &clock, now, 10);
    work(&store, &clock, now - HOUR_MS, "build", 5.0, true);
    clock.step(Timestamp(now));
    assert_eq!(cost_now(&store), "As expected: leave cost out of the note.");
    // Nothing merged in the week, and then a first job under 7 days old.
    for (first, merge) in [(8 * DAY_MS, false), (6 * DAY_MS, true)] {
        let (store, clock) = activating();
        work(&store, &clock, now - first, "build", 1.0, merge);
        work(&store, &clock, now - HOUR_MS, "build", 50.0, true);
        clock.step(Timestamp(now));
        assert_eq!(cost_now(&store), "As expected: leave cost out of the note.");
    }
}

#[test]
fn a_rise_the_last_note_covered_is_not_news_again() {
    let (store, clock) = activating();
    let now = store.now().0;
    ordinary_week(&store, &clock, now, 1);
    work(&store, &clock, now - HOUR_MS, "build", 30.0, true);
    clock.step(Timestamp(now));
    assert!(cost_now(&store).starts_with("News:"));
    clock.step(Timestamp(now + 4 * HOUR_MS));
    assert_eq!(cost_now(&store), "As expected: leave cost out of the note.");
}

/// An ordinary day so far, with a review started an hour ago still running.
fn day_with_a_running_review(store: &Store, clock: &FakeClock, now: i64) -> JobId {
    ordinary_week(store, clock, now, 1);
    work(store, clock, now - 2 * HOUR_MS, "build", 10.0, true);
    clock.step(Timestamp(now - HOUR_MS));
    let id = ticket(store, "In review", &[]).id;
    let run = store.start_run(id, "test").unwrap();
    let job = store.new_job(run, id, JobKind::Review).unwrap().id;
    clock.step(Timestamp(now));
    job
}

fn finish(store: &Store, job: JobId, cost: f64) {
    let usage = Usage {
        cost_usd: Some(cost),
        ..Usage::default()
    };
    store
        .finish_job_using(job, JobState::Succeeded, "", None, &usage)
        .unwrap();
}

#[test]
fn a_rise_from_a_job_that_ended_after_the_last_note_is_news() {
    let (store, clock) = activating();
    let now = store.now().0;
    let review = day_with_a_running_review(&store, &clock, now);
    assert_eq!(cost_now(&store), "As expected: leave cost out of the note.");
    clock.step(Timestamp(now + HOUR_MS));
    finish(&store, review, 20.0);
    clock.step(Timestamp(now + 4 * HOUR_MS));
    let cost = cost_now(&store);
    assert!(cost.contains("Last 24 hours: $30.00 spent"), "{cost}");
    // That note told it.
    clock.step(Timestamp(now + 8 * HOUR_MS));
    assert_eq!(cost_now(&store), "As expected: leave cost out of the note.");
}

#[test]
fn a_job_that_ends_before_a_late_pack_is_built_is_told_by_the_next_note_only() {
    let (store, clock) = activating();
    let now = store.now().0;
    let review = day_with_a_running_review(&store, &clock, now);
    let activation = note_now(&store);
    clock.step(Timestamp(now + HOUR_MS));
    finish(&store, review, 20.0);
    assert_eq!(
        cost_of(&store, activation),
        "As expected: leave cost out of the note."
    );
    clock.step(Timestamp(now + 4 * HOUR_MS));
    assert!(cost_now(&store).starts_with("News:"));
}
