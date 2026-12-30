//! A thread's move to another machine (`docs/design/role-machines.md`,
//! section 5). Remote placement is off, so the machine a thread leaves is one
//! its service ran on under another name.

use super::*;
use crate::activations::moves::drive;
use crate::ports::job_runner::{JobRunner, fake::FakeJobRunner};
use crate::store::{Helper, MoveAnswer, MoveAsk, Subject};
use crate::values::authority::Actor;

/// The machine `yardd` runs on now.
const HERE: &str = "new-box";

/// A thread with a session running on the machine `yardd` ran on before.
/// Returns the harness, the thread's root and the session.
fn placed() -> (Harness, i64, i64) {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    (h, root, id)
}

/// `yardd` runs on [`HERE`] from now on.
fn on_new_box(mut h: Harness) -> Harness {
    h.config.service.host = HERE.to_string();
    let mut routing = h.config.park_routing();
    routing.role_host = HERE.to_string();
    h.store.set_routing(routing).unwrap();
    h
}

fn subject(root: i64) -> Subject {
    Subject::parse(&format!("topic:{root}")).unwrap()
}

fn asked(h: &Harness, root: i64, abandon_lost: bool, confirm: bool) -> MoveAnswer {
    let ask = MoveAsk {
        role: ROLE,
        subject: subject(root),
        host: HERE,
        abandon_lost,
        confirm,
    };
    h.store.move_role(&Actor::Owner, &ask).unwrap()
}

/// The words of a confirmed request.
fn moved(h: &Harness, root: i64, abandon_lost: bool) -> String {
    match asked(h, root, abandon_lost, true) {
        MoveAnswer::Moved(asked) => asked.words(),
        MoveAnswer::Confirm(reasons) => panic!("asked to confirm: {reasons:?}"),
    }
}

fn thread_text(h: &Harness, root: i64) -> String {
    let topic = h.store.topic(root).unwrap();
    let bodies: Vec<_> = topic.replies.into_iter().map(|post| post.body).collect();
    bodies.join("\n")
}

/// A slot helper of the running session.
fn slot_helper(h: &Harness) -> Helper {
    let ready = |_: TicketId| -> Result<(std::path::PathBuf, Box<dyn JobRunner>), String> {
        // Its handle must not be one `h.jobs` gave another job, so that a
        // test can hold it alone: `h.jobs` answers for it too, so it is
        // padded to have a job of that handle.
        let runner = FakeJobRunner::new();
        for n in 0..9 {
            runner
                .start(&format!("earlier-{n}"), &h.jobs.started()[0])
                .unwrap();
        }
        Ok(("/tmp/checkout".into(), Box::new(runner)))
    };
    let place = SlotPlace {
        outputs: None,
        repo: "example/widgets".to_string(),
        host: "box".to_string(),
        ready: &ready,
    };
    let spec = h.jobs.started()[0].clone();
    for n in h.jobs.started().len()..10 {
        h.jobs.start(&format!("same-handle-{n}"), &spec).unwrap();
    }
    run_slot_helper(&h.store, &h.config, &place, "model-a", "Walk.", false).unwrap()
}

#[test]
fn a_person_s_stop_or_restart_of_a_moving_session_ends_its_slot_helper() {
    for restart in [false, true] {
        let (h, root, id) = placed();
        let h = Harness {
            store: h.store.with_activation(id, ROLE),
            ..h
        };
        let slot = slot_helper(&h);
        let h = on_new_box(h);
        moved(&h, root, false);
        if restart {
            h.store.restart_role_activations(ROLE).unwrap();
        } else {
            h.store.stop_activation(id).unwrap();
        }
        h.tick();
        assert_eq!(h.row(id).state, ActivationState::Ended);
        assert!(h.jobs.stopped().contains(&slot.key), "restart: {restart}");
        let token = &h.store.tokens_of(&format!("helper:{}", slot.key)).unwrap()[0];
        assert!(h.store.usable_token_identity(token.id).unwrap().is_none());
    }
}

#[test]
fn a_default_chosen_by_command_stands_until_the_config_s_own_changes() {
    let mut h = on_new_box(harness(""));
    let configured = |h: &mut Harness, host: &str| {
        let mut routing = h.config.park_routing();
        routing.role_host = HERE.to_string();
        routing
            .role_hosts
            .insert(ROLE.to_string(), host.to_string());
        h.store.set_routing(routing).unwrap();
        h.store.role_default_host(ROLE).unwrap()
    };
    assert_eq!(configured(&mut h, "config-box"), "config-box");
    h.store.set_role_host(&Actor::Owner, ROLE, HERE).unwrap();
    assert_eq!(configured(&mut h, "config-box"), HERE);
    assert_eq!(configured(&mut h, "other-box"), "other-box");
}

#[test]
fn an_unconfirmed_request_says_what_it_does_and_changes_nothing() {
    let (h, root, id) = placed();
    let h = on_new_box(h);
    let MoveAnswer::Confirm(reasons) = asked(&h, root, false, false) else {
        panic!("moved without a confirmation");
    };
    let reasons = reasons.join("\n");
    assert!(reasons.contains("fresh conversation"), "{reasons}");
    assert!(reasons.contains("confirmed ended"), "{reasons}");
    assert_eq!(h.row(id).stop_requested_at, None);
    assert!(h.store.pending_role_moves().unwrap().is_empty());
}

#[test]
fn a_move_is_stop_pending_until_the_stop_is_confirmed_then_starts_afresh() {
    let (h, root, id) = placed();
    let h = on_new_box(h);
    let before = h.store.activation_placement(id).unwrap();
    h.jobs.fail_next_stop();
    assert!(moved(&h, root, false).contains("stop pending"));
    h.post("surveyor", ROLE, PostKind::Post, Some(root));

    assert_eq!(h.tick(), Vec::<i64>::new());
    assert_eq!(h.row(id).state, ActivationState::Running);
    assert_eq!(h.store.pending_role_moves().unwrap().len(), 1);
    let again = moved(&h, root, false);
    assert!(again.contains("stop pending"), "{again}");
    assert!(!thread_text(&h, root).contains("moved from"));

    // The stop is accepted and the session still runs.
    assert_eq!(h.tick(), Vec::<i64>::new());
    assert!(h.jobs.stopped().contains(&h.row(id).job_key()));
    assert_eq!(h.row(id).state, ActivationState::Running);
    assert_eq!(h.store.pending_role_moves().unwrap().len(), 1);

    h.jobs.hold(false);
    let mut started = h.tick();
    h.jobs.hold(true);
    started.extend(h.tick());
    let [next] = started.try_into().unwrap();
    assert_eq!(h.row(id).state, ActivationState::Ended);
    assert!(h.store.pending_role_moves().unwrap().is_empty());
    let now = h.store.activation_placement(next).unwrap();
    assert_eq!(
        (now.host.as_str(), now.generation),
        (HERE, before.generation + 1)
    );
    assert!(!h.row(next).resumed);
    assert_eq!(h.store.activation_placement(id).unwrap(), before);
    assert!(thread_text(&h, root).contains("moved from"));
}

#[test]
fn a_kept_helper_holds_the_move_until_its_stop_is_confirmed() {
    let (h, root, id) = placed();
    let h = Harness {
        store: h.store.with_activation(id, ROLE),
        ..h
    };
    let kept = run_helper(
        &h.store, &h.config, &h.jobs, "model-a", "Test it.", None, true,
    )
    .unwrap();
    h.jobs.hold_job(kept.handle.as_ref().unwrap(), true);
    // The session ends by itself; its kept helper goes on.
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    assert_eq!(h.store.helper(kept.id).unwrap().state, None);

    let h = on_new_box(h);
    moved(&h, root, false);
    h.jobs.fail_next_stop();
    h.tick();
    assert_eq!(h.store.pending_role_moves().unwrap().len(), 1);
    // The stop is accepted and the helper still runs.
    h.tick();
    assert!(h.jobs.stopped().contains(&kept.key));
    assert_eq!(h.store.pending_role_moves().unwrap().len(), 1);
    assert_eq!(h.store.helper(kept.id).unwrap().state, None);
    h.jobs.hold_job(kept.handle.as_ref().unwrap(), false);
    h.jobs.hold(false);
    h.tick();
    h.tick();
    assert!(h.store.pending_role_moves().unwrap().is_empty());
}

#[test]
fn a_move_waits_for_a_plain_helper_to_end_and_leaves_a_slot_helper_running() {
    let (h, root, id) = placed();
    let h = Harness {
        store: h.store.with_activation(id, ROLE),
        ..h
    };
    let plain = run_helper(
        &h.store, &h.config, &h.jobs, "model-a", "Test it.", None, false,
    )
    .unwrap();
    let slot = slot_helper(&h);

    let h = on_new_box(h);
    moved(&h, root, false);
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Running);
    assert_eq!(h.store.helper(plain.id).unwrap().state, None);
    assert_eq!(h.store.pending_role_moves().unwrap().len(), 1);

    h.jobs.hold_job(slot.handle.as_ref().unwrap(), true);
    h.jobs.hold(false);
    h.tick();
    assert!(h.store.pending_role_moves().unwrap().is_empty());
    assert_eq!(h.row(id).state, ActivationState::Ended);
    assert_eq!(h.store.helper(slot.id).unwrap().state, None);
    assert!(!h.jobs.stopped().contains(&slot.key));
    let token = &h.store.tokens_of(&format!("helper:{}", slot.key)).unwrap()[0];
    assert!(h.store.usable_token_identity(token.id).unwrap().is_some());

    // Its end is still recorded, with its session long over.
    h.jobs.hold_job(slot.handle.as_ref().unwrap(), false);
    h.tick();
    assert!(h.store.helper(slot.id).unwrap().state.is_some());
}

#[test]
fn a_lost_machine_is_fenced_at_once_and_its_late_result_is_history() {
    let (h, root, id) = placed();
    let h = Harness {
        store: h.store.with_activation(id, ROLE),
        ..h
    };
    let helper = run_helper(
        &h.store, &h.config, &h.jobs, "model-a", "Test it.", None, false,
    )
    .unwrap();
    let h = on_new_box(h);
    h.jobs.fail_next_stop();
    let said = moved(&h, root, true);
    assert!(said.contains("abandoned as lost"), "{said}");
    assert!(said.contains("might still run"), "{said}");
    assert_eq!(h.row(id).state, ActivationState::Ended);
    assert!(!h.store.activation_placement_current(id).unwrap());
    assert!(thread_text(&h, root).contains("Warning: its old code might still run"));

    // The lost machine does not answer, and the thread goes on without it.
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.store.activation_placement(next).unwrap().host, HERE);
    assert_eq!(h.store.lost_jobs().unwrap().len(), 2);

    // It answers again and accepts the stops, but the jobs still run.
    assert_eq!(h.tick(), Vec::<i64>::new());
    assert!(h.jobs.stopped().contains(&h.row(id).job_key()));
    assert!(h.jobs.stopped().contains(&helper.key));
    assert_eq!(h.store.lost_jobs().unwrap().len(), 2);
    // Once ended, their end changes nothing here.
    h.jobs.hold(false);
    drive(&h.store, &h.jobs).unwrap();
    assert!(h.store.lost_jobs().unwrap().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    assert_eq!(h.row(next).state, ActivationState::Running);
}
