//! Prevent a resumed ticket from losing, reordering or double-counting work.
use super::*;
use crate::ticket_state::values::{Cause, ReviewKind};
use crate::ticket_state::{Event, Facts};
use crate::types::{CommitSha, FindingId, JobId, ReviewId, TicketId};

#[test]
fn point_edits_preserve_order_and_reinsertion_gets_a_new_position() {
    let mut members = KeyedMembers::default();
    insert_once(&mut members, "b", 1);
    insert_once(&mut members, "a", 2);
    insert_once(&mut members, "b", 99);
    set(&mut members, "b", 3);
    assert_eq!(members.ordered(), [("b", 3), ("a", 2)]);
    assert_eq!(
        members.drain_changes(),
        [
            Change::Insert {
                ordinal: 0,
                key: "b",
                value: 1
            },
            Change::Insert {
                ordinal: 1,
                key: "a",
                value: 2
            },
            Change::Replace { key: "b", value: 3 },
        ]
    );
    members.remove(&"missing");
    members.remove(&"b");
    set(&mut members, "b", 4);
    assert_eq!(members.ordered(), [("a", 2), ("b", 4)]);
    assert_eq!(
        members.drain_changes(),
        [
            Change::Remove { key: "b" },
            Change::Insert {
                ordinal: 2,
                key: "b",
                value: 4
            },
        ]
    );
    members.clear();
    insert_once(&mut members, "b", 5);
    assert_eq!(members.ordered(), [("b", 5)]);
    assert_eq!(
        members.drain_changes(),
        [
            Change::Clear,
            Change::Insert {
                ordinal: 3,
                key: "b",
                value: 5
            },
        ]
    );
}

#[test]
fn append_preserves_duplicates_and_counter_changes_touch_only_one_row() {
    let mut sequence = KeyedMembers::default();
    let mut next = 0;
    append(&mut sequence, &mut next, "head");
    append(&mut sequence, &mut next, "head");
    assert_eq!(sequence.ordered(), [(0, "head"), (1, "head")]);
    assert_eq!(next, 2);
    let mut counters = KeyedMembers::default();
    set(&mut counters, "build", 0);
    increment(&mut counters, "review");
    increment(&mut counters, "build");
    increment(&mut counters, "review");
    assert_eq!(counters.ordered(), [("build", 1), ("review", 2)]);
}

#[test]
fn restore_keeps_ordinals_and_does_not_emit_old_members_again() {
    let mut members = KeyedMembers::restore(7, [(6, "a", 2), (2, "b", 1)]).unwrap();
    assert!(members.drain_changes().is_empty());
    assert_eq!(members.ordered(), [("b", 1), ("a", 2)]);
    set(&mut members, "b", 3);
    set(&mut members, "c", 4);
    assert_eq!(members.next_ordinal(), 8);
    let rows = members
        .rows()
        .map(|(at, key, value)| (at, *key, *value))
        .collect::<Vec<_>>();
    let mut restored = KeyedMembers::restore(members.next_ordinal(), rows).unwrap();
    assert_eq!(restored.ordered(), [("b", 3), ("a", 2), ("c", 4)]);
    restored.clear();
    let mut empty = KeyedMembers::<&str, i32>::restore(restored.next_ordinal(), []).unwrap();
    set(&mut empty, "d", 5);
    assert_eq!(
        empty.drain_changes(),
        [Change::Insert {
            ordinal: 8,
            key: "d",
            value: 5
        }]
    );
    assert!(KeyedMembers::<&str, i32>::restore(0, [(0, "a", 1)]).is_err());
    assert!(KeyedMembers::restore(2, [(0, "a", 1), (1, "a", 2)]).is_err());
    assert!(KeyedMembers::restore(2, [(0, "a", 1), (0, "b", 2)]).is_err());
}

#[test]
fn exhausted_ordinals_and_counters_cannot_wrap_and_replace_old_work() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let mut members = KeyedMembers::<u64, &str>::default();
    let mut next = u64::MAX;
    assert!(catch_unwind(AssertUnwindSafe(|| append(&mut members, &mut next, "new"))).is_err());
    assert_eq!(next, u64::MAX);
    assert!(members.drain_changes().is_empty());
    let mut full = KeyedMembers::<&str, u32>::restore(u64::MAX, []).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| set(&mut full, "new", 1))).is_err());
    assert!(full.ordered().is_empty());
    assert!(full.drain_changes().is_empty());
    let mut counter = KeyedMembers::restore(1, [(0, "build", u32::MAX)]).unwrap();
    assert!(catch_unwind(AssertUnwindSafe(|| increment(&mut counter, "build"))).is_err());
    assert_eq!(counter.get(&"build"), Some(u32::MAX));
    assert!(counter.drain_changes().is_empty());
}

#[test]
fn a_long_collection_emits_only_the_affected_member() {
    for size in [400, 4_000] {
        let mut members = KeyedMembers::restore(size, (0..size).map(|i| (i, i, 1))).unwrap();
        increment(&mut members, 7);
        assert_eq!(
            members.drain_changes(),
            [Change::Replace { key: 7, value: 2 }]
        );
        assert!(members.drain_changes().is_empty());
        assert_eq!(members.get(&8), Some(1));
    }
}

#[test]
fn append_collections_and_node_totals_match_full_fold_prefixes() {
    let mut pushes = KeyedMembers::default();
    let mut captures = KeyedMembers::default();
    let mut commands = KeyedMembers::default();
    let mut totals = KeyedMembers::default();
    let (mut pushed_next, mut captured_next, mut command_next) = (0, 0, 0);
    let mut events = Vec::new();
    for index in 0..60 {
        let commit = CommitSha(format!("head-{}", index % 3));
        let capture = TicketId(1 + index % 5);
        let node = format!("command-{}", index % 2);
        for event in [
            Event::Pushed {
                commit: commit.clone(),
            },
            Event::CaptureFiled {
                capture,
                by: "role".into(),
            },
            Event::CommandPassed {
                job: JobId(index),
                commit,
                node,
                receipt: None,
            },
        ] {
            match &event {
                // A commit published again, or passed again by the same
                // node, is no new member.
                Event::Pushed { commit } => {
                    if !pushes.ordered().iter().any(|(_, known)| known == commit) {
                        append(&mut pushes, &mut pushed_next, commit.clone());
                    }
                }
                Event::CaptureFiled { capture, .. } => {
                    append(&mut captures, &mut captured_next, *capture)
                }
                Event::CommandPassed { commit, node, .. } => {
                    let pass = (node.clone(), commit.clone());
                    if !commands.ordered().iter().any(|(_, known)| *known == pass) {
                        append(&mut commands, &mut command_next, pass);
                    }
                    increment(&mut totals, node.clone());
                }
                _ => unreachable!(),
            }
            events.push(event);
            let facts = Facts::fold(&events);
            assert_eq!(
                pushes
                    .ordered()
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect::<Vec<_>>(),
                facts.pushed_all
            );
            assert_eq!(
                captures
                    .ordered()
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect::<Vec<_>>(),
                facts.captures
            );
            assert_eq!(
                commands
                    .ordered()
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect::<Vec<_>>(),
                facts
                    .commands
                    .iter()
                    .map(|pass| (pass.node.clone(), pass.commit.clone()))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                totals
                    .ordered()
                    .into_iter()
                    .collect::<std::collections::BTreeMap<_, _>>(),
                facts.node_runs
            );
        }
    }
}

#[test]
fn growing_finding_members_match_the_full_fold_after_each_prefix() {
    let mut events = Vec::new();
    let mut causes = KeyedMembers::default();
    let mut evidence = KeyedMembers::default();
    let mut raised = KeyedMembers::default();
    // Literal expectations are independent of Facts::raise: the reference
    // fold shares that helper and cannot catch a wrong key on its own.
    for (index, (kind, node, findings, expected)) in [
        (
            ReviewKind::Behaviour,
            "behaviour_review",
            vec![1, 2],
            vec![("behaviour_review", 1), ("behaviour_review", 2)],
        ),
        (
            ReviewKind::Code,
            "code_review",
            vec![2, 3],
            vec![
                ("behaviour_review", 1),
                ("behaviour_review", 2),
                ("code_review", 3),
            ],
        ),
        (
            ReviewKind::Behaviour,
            "behaviour_review",
            vec![1, 4],
            vec![
                ("behaviour_review", 1),
                ("behaviour_review", 2),
                ("code_review", 3),
                ("behaviour_review", 4),
            ],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let findings: Vec<_> = findings.into_iter().map(FindingId).collect();
        for finding in &findings {
            insert_once(&mut raised, *finding, node.to_string());
        }
        events.push(Event::Reviewed {
            job: JobId(index as i64 + 1),
            review: ReviewId(index as i64 + 1),
            commit: CommitSha("head".into()),
            findings,
            kind,
            causes: Vec::new(),
            node: Some(node.into()),
        });
        let facts = Facts::fold(&events);
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(node, id)| (node.to_string(), FindingId(id)))
            .collect();
        assert_eq!(facts.raised_under, expected, "review prefix {}", index + 1);
        assert_eq!(
            raised
                .ordered()
                .into_iter()
                .map(|(id, node)| (node, id))
                .collect::<Vec<_>>(),
            expected
        );
    }
    // Include repeated keys, changing causes and evidence, and a reopen. The
    // independent legacy fold is also checked by Facts::fold at each prefix.
    for round in 0..3 {
        for id in 1..=40 {
            let finding = FindingId(id);
            let cause = if round == 1 {
                Cause::SpecGap
            } else {
                Cause::Environment
            };
            let job = JobId(round + 1);
            let text = format!("evidence {round}");
            events.push(Event::FindingsCauseSet {
                findings: vec![finding],
                cause,
                by: "role".into(),
                ruling: "ruled".into(),
            });
            set(&mut causes, finding, cause);
            let facts = Facts::fold(&events);
            assert_eq!(causes.ordered(), facts.causes);
            assert_eq!(
                raised
                    .ordered()
                    .into_iter()
                    .map(|(id, node)| (node, id))
                    .collect::<Vec<_>>(),
                facts.raised_under
            );
            assert_eq!(
                evidence.ordered(),
                facts
                    .evidence
                    .iter()
                    .map(|(id, job, text)| (*id, (*job, text.clone())))
                    .collect::<Vec<_>>()
            );
            events.push(Event::FindingEvidence {
                job,
                finding,
                text: text.clone(),
            });
            set(&mut evidence, finding, (job, text));
            let facts = Facts::fold(&events);
            assert_eq!(causes.ordered(), facts.causes);
            assert_eq!(
                raised
                    .ordered()
                    .into_iter()
                    .map(|(id, node)| (node, id))
                    .collect::<Vec<_>>(),
                facts.raised_under
            );
            assert_eq!(
                evidence.ordered(),
                facts
                    .evidence
                    .iter()
                    .map(|(id, job, text)| (*id, (*job, text.clone())))
                    .collect::<Vec<_>>()
            );
        }
        if round == 1 {
            events.push(Event::TicketReopened { by: "role".into() });
            causes.clear();
            evidence.clear();
            raised.clear();
            let facts = Facts::fold(&events);
            assert_eq!(causes.ordered(), facts.causes);
            assert!(raised.ordered().is_empty());
            assert!(facts.raised_under.is_empty());
            assert!(evidence.ordered().is_empty());
            assert!(facts.evidence.is_empty());
        }
    }
}
