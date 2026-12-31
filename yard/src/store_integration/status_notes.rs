//! Agreement between save refusals and the status facts pack. Edit for this scenario.
use crate::conductor::refused_for_workflows;
use crate::store::testing::{connection, execute, store, ticket};
use crate::store::{Activating, OWNER, Store};
use crate::types::{TicketId, Timestamp};
use crate::values::clock::fake::FakeClock;
use serde_json::json;
use std::sync::Arc;
const ROLE: &str = "flywheel";
const REPO: &str = "example/widgets";
const DAY_MS: i64 = 86_400_000;

fn activating() -> (Store, Arc<FakeClock>) {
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

fn pack(store: &Store) -> (String, i64) {
    let activation = note_now(store);
    let subject = store.activation(activation).unwrap().subject;
    let id: i64 = subject.strip_prefix("status:").unwrap().parse().unwrap();
    let pack = store.status_facts(&store.status_note(id).unwrap()).unwrap();
    (pack, activation)
}

fn event(store: &Store, id: TicketId, name: &str, payload: serde_json::Value) {
    store.append_event(id, name, &payload).unwrap();
}

fn part<'a>(pack: &'a str, title: &str) -> &'a str {
    let from = pack.split_once(&format!("### {title}")).expect(title).1;
    let from = from.split_once("\n\n").unwrap().1;
    from.split("\n\n### ").next().unwrap().trim_end()
}

fn note_now(store: &Store) -> i64 {
    let queued = store.note_status(REPO, OWNER).unwrap();
    if !store.is_status_prep(queued).unwrap() {
        return queued;
    }
    execute(
        store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled' WHERE id = ?1",
        [queued],
    );
    store.queue_missed_status_notes().unwrap();
    connection(store)
        .query_row(
            "SELECT MAX(id) FROM activations WHERE subject_kind = 'status'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn the_count_leaves_out_exactly_the_saves_refused_for_workflows_names() {
    let refusal = "refusing to allow a GitHub App to create or update workflow";
    // (title, error, left out of the count)
    let cases = [
        (
            "Full refusal",
            format!(
                "git push failed: remote: {refusal} `.github/workflows/ci.yml` without `workflows` permission"
            ),
            true,
        ),
        (
            "Open path",
            format!("git push failed: remote: {refusal} `.github/workflows/ci.yml"),
            true,
        ),
        (
            "No path named",
            format!("git push failed: remote: {refusal} without `workflows` permission"),
            true,
        ),
        (
            "Only the refusal",
            "git push failed: remote: refusing to allow a GitHub App to push".to_string(),
            false,
        ),
        (
            "Only the workflow",
            "git push failed: create or update workflow for a GitHub App".to_string(),
            false,
        ),
    ];
    let (store, _) = activating();
    for (title, error, _) in &cases {
        let id = ticket(&store, title, &[]).id;
        for _ in 0..2 {
            event(
                &store,
                id,
                "wip.failed",
                json!({"error": error, "after_job": 1}),
            );
        }
    }
    let (text, _) = pack(&store);
    let section = part(&text, "Stopped or failed");
    for (title, error, left_out) in &cases {
        assert_eq!(
            refused_for_workflows(error).is_some(),
            *left_out,
            "{title}: {error}"
        );
        assert_eq!(section.contains(title), !left_out, "{title}: {section}");
    }
}
