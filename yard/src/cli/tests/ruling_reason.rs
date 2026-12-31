//! A role's reason (t-1036, console-api.md "A ruling"): a role's `yard
//! unpark`, `yard settle` and `yard park move` need `--ruling`, stored as
//! `ruling` on the event and drawn on its activity line. The owner and admin
//! need not give one.

use super::*;
use crate::conductor::Event;
use crate::service::console::step_text;
use crate::store::testing::{FactsFold, position};

/// The ticket's last event and its activity line.
fn last_line(world: &World) -> (EventRow, String) {
    let row = world.store.events(TicketId(1)).unwrap().pop().unwrap();
    let line = step_text(&Event::from_row(&row).unwrap()).unwrap();
    (row, line)
}

/// Each command run bare by a role is refused, naming the command, and
/// writes nothing.
#[test]
fn a_roles_unpark_settle_and_park_move_with_no_reason_are_refused() {
    let world = parked_on_surveyor("ruling-refused");
    let before = world.store.events(TicketId(1)).unwrap().len();
    for (command, args) in [
        ("unpark", &["unpark", "t-1", "--by", "surveyor"][..]),
        ("settle", &["settle", "t-1", "1", "--by", "surveyor"]),
        (
            "park move",
            &[
                "park", "move", "t-1", "--to", "flywheel", "--by", "surveyor",
            ],
        ),
    ] {
        let error = world.yard(args).unwrap_err().to_string();
        assert_eq!(
            error,
            format!("a role's {command} needs --ruling: the reason, in one line"),
        );
    }
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
}

/// `settle --text` and `park move --why` are the older names of
/// `--ruling`; each event carries `ruling`, and its line shows it.
#[test]
fn the_older_flags_give_the_ruling_and_the_line_shows_it() {
    let world = parked_on_surveyor("ruling-aliases");
    let settle = [
        "settle",
        "t-1",
        "1",
        "--by",
        "surveyor",
        "--text",
        "Not a defect.",
    ];
    world.yard(&settle).unwrap();
    let record = world.store.events(TicketId(1)).unwrap();
    let settled = record
        .iter()
        .rfind(|row| row.name == "findings.settled")
        .unwrap();
    assert_eq!(settled.payload["ruling"], "Not a defect.");
    assert_eq!(
        step_text(&Event::from_row(settled).unwrap()).unwrap(),
        "Findings settled by surveyor: Not a defect."
    );

    let world = parked_on_failed("ruling-move", JobKind::Build);
    let moved = [
        "park", "move", "t-1", "--to", "surveyor", "--why", "yours", "--by", "flywheel",
    ];
    world.yard(&moved).unwrap();
    let (row, line) = last_line(&world);
    assert_eq!(row.payload["ruling"], "yours");
    assert_eq!(row.payload.get("why"), None);
    assert_eq!(
        line,
        "Park moved from flywheel to surveyor by flywheel: yours"
    );
    let moved = [
        "park", "move", "t-1", "--to", "flywheel", "--ruling", "back", "--by", "surveyor",
    ];
    world.yard(&moved).unwrap();
    assert_eq!(last_line(&world).0.payload["ruling"], "back");

    let unpark = ["unpark", "t-1", "--by", "flywheel", "--why", "CI was down"];
    world.yard(&unpark).unwrap();
    assert_eq!(last_line(&world).1, "Unparked by flywheel: CI was down");
}

/// The owner and admin may run each command with no reason: settle
/// records no decision, and nothing stores a `ruling`.
#[test]
fn the_owner_and_admin_need_give_no_reason() {
    let world = parked_on_surveyor("ruling-owner");
    let output = world
        .yard(&["settle", "t-1", "1", "--by", "owner"])
        .unwrap();
    assert_eq!(output.text, "findings settled on t-1; t-1 may run again");
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());
    let record = world.store.events(TicketId(1)).unwrap();
    let settled = record
        .iter()
        .rfind(|row| row.name == "findings.settled")
        .unwrap();
    assert_eq!(settled.payload.get("ruling"), None);

    let world = parked_on_failed("ruling-admin", JobKind::Build);
    let moved = ["park", "move", "t-1", "--to", "surveyor", "--by", "admin"];
    world.yard(&moved).unwrap();
    let (row, line) = last_line(&world);
    assert_eq!(row.payload.get("ruling"), None);
    assert_eq!(line, "Park moved from flywheel to surveyor by admin");
    world.yard(&["unpark", "t-1", "--by", "owner"]).unwrap();
    assert_eq!(last_line(&world).1, "Unparked by owner");
}

/// An older client sends `text` and `why` over the socket; yardd reads
/// them as `ruling`.
#[test]
fn an_older_clients_text_and_why_are_read_as_the_ruling() {
    let settle: SettleArgs =
        serde_json::from_value(json!({"ticket": "t-1", "findings": [1], "text": "R"})).unwrap();
    assert_eq!(settle.ruling.as_deref(), Some("R"));
    let moved: ParkCommand =
        serde_json::from_value(json!({"move": {"ticket": "t-1", "to": "surveyor", "why": "W"}}))
            .unwrap();
    let ParkCommand::Move { ruling, .. } = moved else {
        panic!("{moved:?}");
    };
    assert_eq!(ruling.as_deref(), Some("W"));
}

/// A role's `unpark --model` needs a reason too: the `--why` of a bare
/// unpark. Without one it is refused and writes nothing; with one the
/// `--model` move succeeds and its line shows the reason.
#[test]
fn a_roles_model_move_needs_a_reason() {
    let world = parked_on_failed("ruling-model", JobKind::Build);
    let before = world.store.events(TicketId(1)).unwrap().len();
    let reasonless = ["unpark", "t-1", "--model", "model-a", "--by", "surveyor"];
    let error = world.yard(&reasonless).unwrap_err().to_string();
    assert_eq!(
        error,
        "a role's unpark needs --ruling: the reason, in one line"
    );
    assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    let given = [
        "unpark", "t-1", "--model", "model-a", "--by", "surveyor", "--why", "cheaper",
    ];
    world.yard(&given).unwrap();
    let (row, line) = last_line(&world);
    assert_eq!(row.payload["ruling"], "cheaper");
    assert_eq!(row.payload.get("why"), None);
    assert_eq!(line, "Unparked by surveyor: cheaper");
}

/// A role's plain reason is stored as `ruling`, and an older `unparked`
/// that kept it as `why` reads as `ruling`; neither is a decision the
/// fold answers.
#[test]
fn a_plain_reason_is_the_ruling_and_an_old_why_reads_as_one() {
    let world = parked_on_failed("ruling-why", JobKind::Build);
    world
        .yard(&["unpark", "t-1", "--by", "flywheel", "--why", "CI was down"])
        .unwrap();
    let (row, line) = last_line(&world);
    assert_eq!(row.payload["ruling"], "CI was down");
    assert_eq!(row.payload.get("why"), None);
    assert_eq!(line, "Unparked by flywheel: CI was down");
    let old = EventRow {
        payload: json!({"by": "flywheel", "why": "CI was down"}),
        ..row
    };
    let Event::Unparked { ruling, why, .. } = Event::from_row(&old).unwrap() else {
        panic!("not unparked");
    };
    assert_eq!(ruling.as_deref(), Some("CI was down"));
    assert_eq!(why, None);
    assert!(!crate::conductor::names_decision("CI was down"));
    assert!(crate::conductor::names_decision("D-12-3"));
}

/// A ticket parked `workflow_edit` at the push step, holding `c1`, whose
/// branch the role has pushed: the remote reads `c1`.
fn parked_on_a_pushed_workflow_edit(name: &str) -> World {
    let mut world = World::new(name);
    world.new_ticket("Edit a workflow", &[]);
    let head = Some(crate::types::CommitSha("c1".to_string()));
    world.store = world
        .store
        .with_branch_heads(std::sync::Arc::new(move |_, _| Ok(head.clone())));
    world
        .store
        .append_event(
            TicketId(1),
            "build.done",
            &json!({"job": 1, "commit": "c1"}),
        )
        .unwrap();
    let held = json!({"commit": "c1", "branch": "yard/t-1", "paths": [], "permissions": [],
        "question": null, "remote": "c0"});
    world
        .store
        .append_event(TicketId(1), crate::store::PUSH_HELD, &held)
        .unwrap();
    let parked = json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
    world
        .store
        .append_event(TicketId(1), "parked", &parked)
        .unwrap();
    world
}

/// A role that pushed a `workflow_edit` park's held head unparks it in one
/// command, bare or with a ruling: each records the push and goes on, and a
/// ruling is the unpark's reason, not a send-back (t-1061).
#[test]
fn a_role_unparks_a_pushed_workflow_edit_park_bare_or_with_a_ruling() {
    for (name, extra) in [
        ("workflow-bare", &[][..]),
        ("workflow-ruling", &["--ruling", "pushed it"]),
    ] {
        let world = parked_on_a_pushed_workflow_edit(name);
        let args = [&["unpark", "t-1", "--by", "surveyor"][..], extra].concat();
        world.yard(&args).unwrap();
        let record = world.store.events(TicketId(1)).unwrap();
        let done = record.iter().rfind(|row| row.name == "push.done").unwrap();
        assert_eq!(done.payload["commit"], "c1", "{name}");
        let (row, line) = last_line(&world);
        assert_eq!(row.name, "unparked", "{name}");
        assert_eq!(row.payload["pushed"], "c1", "{name}");
        // Folded, the record owes no send-back: the head is pushed and no
        // workflow_edit fix job is owed.
        let events: Vec<Event> = world
            .store
            .events(TicketId(1))
            .unwrap()
            .iter()
            .map(|row| Event::from_row(row).unwrap())
            .collect();
        let facts = crate::conductor::Facts::fold(&events);
        assert_eq!(facts.fix_owed, None, "{name}");
        assert_eq!(facts.answering, None, "{name}");
        assert_eq!(facts.pushed, facts.head, "{name}");
        assert_eq!(
            facts.pushed,
            Some(crate::types::CommitSha("c1".to_string())),
            "{name}"
        );
        // The ticket goes on past the push: it is neither sent to a fix job
        // nor parked again.
        let derived = position(
            crate::conductor::Shape::from(crate::store::TicketKind::Task),
            &events,
            None,
        );
        assert!(
            !matches!(
                derived.position,
                crate::conductor::Position::Run(crate::conductor::Step::Fix)
                    | crate::conductor::Position::Park(_)
            ),
            "{name}: {:?}",
            derived.position
        );
        let decisions = world.store.decisions(TicketId(1)).unwrap();
        match extra.is_empty() {
            true => {
                assert!(decisions.is_empty(), "{name}");
                assert_eq!(line, "Unparked by surveyor, c1 pushed by hand", "{name}");
            }
            false => {
                assert_eq!(decisions.len(), 1, "{name}");
                assert_eq!(decisions[0].text, "pushed it", "{name}");
                assert_eq!(row.payload["ruling"], decisions[0].name(), "{name}");
            }
        }
    }
}

/// A held close's park (at `after_merge`) checks no remote head when
/// unparked, so a role's bare unpark of it is refused until the close's
/// commit is on its ref; given a reason it goes on as for any park (t-1061).
#[test]
fn a_bare_unpark_of_a_held_close_park_needs_the_close_pushed() {
    for (name, remote, bare_ok) in [
        ("close-none", None, false),
        ("close-pushed", Some("s1"), true),
    ] {
        let mut world = World::new(name);
        world.new_ticket("Close with a workflow edit", &[]);
        let head = remote.map(|sha| crate::types::CommitSha(sha.to_string()));
        world.store = world
            .store
            .with_branch_heads(std::sync::Arc::new(move |_, _| Ok(head.clone())));
        let held = json!({"commit": "s1", "paths": []});
        let append = |name: &str, payload: &serde_json::Value| {
            world
                .store
                .append_event(TicketId(1), name, payload)
                .unwrap();
        };
        append(crate::store::CLOSE_HELD, &held);
        append(
            "parked",
            &json!({"step": "after_merge", "reason": "workflow_edit", "seen": "s", "logs": []}),
        );
        let bare = world.yard(&["unpark", "t-1", "--by", "surveyor"]);
        assert_eq!(bare.is_ok(), bare_ok, "{name}: {bare:?}");
        if !bare_ok {
            let error = bare.unwrap_err().to_string();
            assert!(error.contains("needs --ruling"), "{name}: {error}");
            world
                .yard(&[
                    "unpark",
                    "t-1",
                    "--by",
                    "surveyor",
                    "--why",
                    "closing anyway",
                ])
                .unwrap();
        }
    }
}
