//! What a ticket shows of the members of a `group` node: the one park their
//! parks make, its reason and `seen` (parks.md section 1b), and the members
//! running (console-api.md, "Running members").

use super::{Facts, Shape, environment_seen, spec_gap_seen, stuck_seen};
use crate::ports::job_runner::JobKind;
use crate::ticket_state::pipeline::NodeType;
use crate::ticket_state::step::{ParkReason, ParkReport, Step};
use crate::ticket_state::values::ReviewKind;

/// One park of a group's members on the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPark {
    /// The members it is the park of, in `members` order: one, unless it is
    /// a park open findings make, which every review that left one shares.
    pub members: Vec<String>,
    pub park: ParkReport,
    /// Whether open findings make it: its `seen` is then the bare form, and
    /// the conductor adds the findings' text from the store.
    pub from_findings: bool,
}

/// The parks of the members of the group the walk stopped in, or whose fix it
/// stopped at, the one that gives the ticket's reason first. Empty while a
/// member is still to run, and when the ordinary rule of a finding's park
/// already says it all: one review left the findings and no job parked.
pub fn group_parks(shape: Shape, facts: &Facts) -> Vec<GroupPark> {
    let pipeline = shape.pipeline;
    let waits = pipeline.group_waits(shape, facts);
    if !pipeline.group_due(shape, facts).is_empty() {
        return Vec::new();
    }
    let first = match waits.first() {
        Some((_, node)) => node.name.as_str(),
        // Every member has ended: only the parks findings make are left, and
        // they hold the fix.
        None if super::next_step(shape, facts) == Step::Fix => {
            let review = pipeline.nodes.iter().find(|node| {
                matches!(node.kind, NodeType::Review(_)) && pipeline.left_open_finding(node, facts)
            });
            match review {
                Some(node) => node.name.as_str(),
                None => return Vec::new(),
            }
        }
        None => return Vec::new(),
    };
    let Some(group) = pipeline.group_of(first) else {
        return Vec::new();
    };
    let mut parks: Vec<GroupPark> = waits
        .iter()
        .filter_map(|(_, node)| {
            Some(GroupPark {
                members: vec![node.name.clone()],
                park: facts.member_park(&node.name)?.clone(),
                from_findings: false,
            })
        })
        .collect();
    let recorded = !parks.is_empty();
    let mut add = |step, reason, findings: Vec<crate::types::FindingId>, seen: String| {
        let raised = |node: &str| {
            findings.iter().any(|id| {
                let by = facts.raised_under.iter().find(|(_, known)| known == id);
                by.is_some_and(|(by, _)| by == node)
            })
        };
        let members: Vec<String> = group
            .members
            .iter()
            .filter(|name| raised(name))
            .cloned()
            .collect();
        if !members.is_empty() {
            parks.push(GroupPark {
                members,
                park: ParkReport {
                    step,
                    reason,
                    seen,
                    logs: Vec::new(),
                },
                from_findings: true,
            });
        }
    };
    add(
        Step::Fix,
        ParkReason::SpecGap,
        facts.spec_gaps(),
        spec_gap_seen(facts, None, |_| None),
    );
    if facts.fix_owed.is_none() {
        add(
            Step::Verify,
            ParkReason::FindingStuck,
            facts.stuck(),
            stuck_seen(shape, facts, |_| None),
        );
    }
    add(
        Step::Fix,
        ParkReason::Environment,
        facts.environment_findings(),
        environment_seen(facts, None, |_| None),
    );
    let mut named: Vec<&String> = parks.iter().flat_map(|park| &park.members).collect();
    named.sort();
    named.dedup();
    if !recorded && named.len() < 2 {
        return Vec::new();
    }
    let place = |park: &GroupPark| {
        let member = group
            .members
            .iter()
            .position(|name| *name == park.members[0]);
        (rank(park.park.reason), member)
    };
    parks.sort_by_key(place);
    parks
}

/// The word a `parked` event carries for `reason`.
fn word(reason: ParkReason) -> String {
    match serde_json::to_value(reason) {
        Ok(serde_json::Value::String(word)) => word,
        _ => format!("{reason:?}"),
    }
}

/// The members of the group a ticket at `step` runs whose job is started and
/// not ended, in `members` order, as words: `check, code review`. `running`
/// is each such job's kind and the node that produced it. `None` when the
/// step is no group's, or the jobs running are none of a member's; empty
/// when no job of the ticket runs, so each member still waits to start.
pub fn members_at(
    shape: Shape,
    facts: &Facts,
    step: Step,
    running: &[(JobKind, Option<String>)],
) -> Option<String> {
    // The walk stays at the first member with no result, parked or not.
    let waits = shape.pipeline.group_waits(shape, facts);
    let due = shape.pipeline.group_due(shape, facts);
    if waits.first()?.0 != step || due.is_empty() {
        return None;
    }
    let names: Vec<String> = due
        .iter()
        .filter(|(step, node)| {
            let behaviour = node.kind == NodeType::Review(ReviewKind::Behaviour);
            running.iter().any(|(kind, producer)| match step {
                Step::Check => *kind == JobKind::Check,
                Step::Verify => *kind == JobKind::Verify,
                _ => {
                    matches!(kind, JobKind::Review | JobKind::Behaviour)
                        && match producer {
                            Some(name) => *name == node.name,
                            None => (*kind == JobKind::Behaviour) == behaviour,
                        }
                }
            })
        })
        .map(|(_, node)| node.name.replace('_', " "))
        .collect();
    (running.is_empty() || !names.is_empty()).then(|| names.join(", "))
}

/// Where `reason` comes among the reasons of several parked members.
fn rank(reason: ParkReason) -> u8 {
    match reason {
        ParkReason::SpecGap => 0,
        ParkReason::FindingStuck => 1,
        ParkReason::Environment => 2,
        ParkReason::JobFailed => 3,
        _ => 4,
    }
}

/// The ticket's one park for `parks`, as [`group_parks`] gives them: the
/// first's step and reason, and a `seen` naming every parked member with its
/// reason and detail. One park of one member stands as it is.
pub fn one_park(parks: &[GroupPark]) -> Option<ParkReport> {
    let first = parks.first()?;
    if parks.len() == 1 && first.members.len() == 1 {
        return Some(first.park.clone());
    }
    let seen: Vec<String> = parks
        .iter()
        .map(|GroupPark { members, park, .. }| {
            format!(
                "{}: {}: {}",
                members.join(", "),
                word(park.reason),
                park.seen
            )
        })
        .collect();
    Some(ParkReport {
        step: first.park.step,
        reason: first.park.reason,
        seen: format!("parked members of the group:\n{}", seen.join("\n")),
        logs: parks
            .iter()
            .flat_map(|park| park.park.logs.clone())
            .collect(),
    })
}
