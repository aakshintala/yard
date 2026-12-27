//! t-955: questions asked beside an estimate over `split_lines` send the
//! ticket back to the questions pass once they are answered, so the size
//! check runs again; an estimate within the limit settles them as before.

use super::*;
use crate::conductor::{ParkReport, Step};
use crate::types::JobId;

/// Ticket t-1 parked on its questions after a questions pass whose form
/// held `estimate`; returns the names of the events `yard answer` adds.
fn answered_after(name: &str, estimate: Option<u32>) -> Vec<String> {
    answered_rows(name, estimate, None)
        .into_iter()
        .map(|row| row.name)
        .collect()
}

/// [`answered_after`] with the rows themselves, the questions pass having
/// run as `node` (`None`: the default pipeline's).
fn answered_rows(name: &str, estimate: Option<u32>, node: Option<&str>) -> Vec<EventRow> {
    let world = World::new(name);
    world.new_ticket("a", &[]);
    let (store, id) = (&world.store, TicketId(1));
    let run = store.start_run(id, "test-host").unwrap();
    let job = store
        .new_job(run, id, crate::ports::job_runner::JobKind::Questions)
        .unwrap();
    let form = json!({"questions": ["Which API?"], "estimate": estimate});
    store
        .insert_handoff(job.id, id, "questions", "done", &form)
        .unwrap();
    for event in [
        Event::QuestionsAsked {
            job: JobId(job.id.0),
            questions: vec!["Which API?".to_string()],
            description: Default::default(),
            warning: None,
            node: node.map(str::to_string),
        },
        Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "questions no doc answers: Which API?".to_string(),
            logs: Vec::new(),
        }),
    ] {
        let (name, payload) = event.to_row().unwrap();
        store.append_event(id, &name, &payload).unwrap();
    }
    world
        .yard(&["answer", "t-1", "--by", "surveyor", "--text", "The v2 API."])
        .unwrap();
    store.events(id).unwrap().into_iter().skip(2).collect()
}

#[test]
fn the_rerun_goes_to_the_node_the_questions_pass_ran_as() {
    let rows = answered_rows("answer-node", Some(1_200), Some("survey"));
    let answered = rows
        .iter()
        .find(|row| row.name == "question.answered")
        .expect("the answer reruns the pass");
    assert_eq!(answered.payload["then"], "survey", "{rows:?}");
}

/// An estimate over the limit, or none, reruns the pass; one within it
/// settles the questions.
#[test]
fn an_answer_to_questions_reruns_the_pass_unless_the_estimate_is_within_the_limit() {
    for (name, estimate, reruns) in [
        ("answer-over", Some(1_200), true),
        ("answer-small", Some(300), false),
        ("answer-none", None, true),
    ] {
        let names = answered_after(name, estimate);
        let has = |event: &str| names.iter().any(|name| name == event);
        assert_eq!(has("question.answered"), reruns, "{name}: {names:?}");
        assert_eq!(has("questions.answered"), !reruns, "{name}: {names:?}");
    }
}
