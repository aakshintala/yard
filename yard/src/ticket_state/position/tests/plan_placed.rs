//! A ticket placed at a `plan` or `plan_verify` node counts the plans and
//! verdicts after the placement, not the old ones (t-1198).

use super::*;

fn pipeline() -> Pipeline {
    let loaded =
        crate::conductor::pipeline_load::load(crate::conductor::pipeline_load::plan::PLANNED)
            .unwrap();
    loaded.get("p").unwrap().clone()
}

fn planned(n: i64) -> Event {
    Event::Planned {
        job: JobId(n),
        plan: format!("plan {n}"),
        node: None,
    }
}

fn verified(n: i64, findings: &[&str]) -> Event {
    Event::PlanVerified {
        job: JobId(n),
        findings: findings.iter().map(|f| f.to_string()).collect(),
        node: None,
    }
}

fn placed(node: &str) -> Event {
    Event::TicketPlaced {
        after_job: None,
        node: node.to_string(),
        by: "flywheel".to_string(),
        decision: "D-1-1".to_string(),
    }
}

fn walk(events: &[Event]) -> Step {
    pipeline().walk(TicketKind::Task.into(), &Facts::fold(events))
}

fn history() -> Vec<Event> {
    vec![claimed(), asked(&[]), planned(1), verified(2, &[])]
}

#[test]
fn a_ticket_placed_at_plan_plans_again_and_verifies_the_new_plan() {
    let mut events = history();
    events.push(placed("plan"));
    assert_eq!(walk(&events), Step::Plan);
    events.push(planned(3));
    assert_eq!(walk(&events), Step::PlanVerify);
    events.push(verified(4, &[]));
    assert_eq!(walk(&events), Step::Build);
}

#[test]
fn a_ticket_placed_at_plan_verify_verifies_again_and_revises_on_findings() {
    let mut events = history();
    events.push(placed("plan_verify"));
    assert_eq!(walk(&events), Step::PlanVerify);
    events.push(verified(3, &["no test named"]));
    assert_eq!(walk(&events), Step::Plan);
    events.push(planned(4));
    assert_eq!(walk(&events), Step::PlanVerify);
    events.push(verified(5, &[]));
    assert_eq!(walk(&events), Step::Build);
}
