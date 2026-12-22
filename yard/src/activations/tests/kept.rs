//! Kept helper jobs (`yard job run --keep`; `docs/design/roles.md` section
//! 3, "An activation delegates"; t-1446): what outlives an activation, and
//! what starts the role again.

use super::*;
use crate::store::{Commitment, CommitmentState, Helper};

/// `h` with its store behind the token of activation `id`.
fn acting(h: Harness, id: i64) -> Harness {
    Harness {
        store: h.store.with_activation(id, ROLE),
        ..h
    }
}

/// A harness whose one activation runs on the park of the ticket returned,
/// held.
fn on_park(role: &str) -> (Harness, TicketId, i64) {
    let h = harness(role);
    let t = ticket(&h.store, "Kept", &[]).id;
    h.jobs.hold(true);
    h.park(t);
    let [id] = h.tick().try_into().unwrap();
    (acting(h, id), t, id)
}

/// Start a kept helper that runs until [`let_end`], whatever the
/// activation's own job does.
fn keep(h: &Harness) -> Helper {
    let helper = run_helper(
        &h.store, &h.config, &h.jobs, "model-a", "Test it.", None, true,
    )
    .unwrap();
    h.jobs.hold_job(helper.handle.as_ref().unwrap(), true);
    helper
}

fn let_end(h: &Harness, helper: &Helper) {
    h.jobs.hold_job(helper.handle.as_ref().unwrap(), false);
}

fn state(h: &Harness, helper: &Helper) -> Option<JobState> {
    h.store.helper(helper.id).unwrap().state
}

fn commitment(h: &Harness, helper: &Helper) -> Commitment {
    h.store.kept_commitment(helper.id).unwrap().unwrap()
}

/// End the running activation's own job, and start nothing new.
fn end_activation(h: &Harness, id: i64) -> Option<EndReason> {
    h.jobs.hold(false);
    assert_eq!(h.tick(), Vec::<i64>::new());
    h.jobs.hold(true);
    h.row(id).end_reason
}

#[test]
fn a_kept_helper_outlives_its_activation_and_its_end_starts_the_role_on_the_same_park() {
    let (h, t, id) = on_park("");
    let helper = keep(&h);
    assert!(helper.keep);
    let made = commitment(&h, &helper);
    let subject = h.row(id).subject;
    assert_eq!(made.trigger, format!("job:{}:ended", helper.id.0));
    assert_eq!(made.subject.as_deref(), Some(subject.as_str()));
    assert_eq!(
        (made.state, made.activation),
        (CommitmentState::Open, Some(id))
    );
    // The commitment is all it has left, and the park is still parked.
    assert_eq!(end_activation(&h, id), Some(EndReason::Waiting));
    assert_eq!(state(&h, &helper), None);
    assert!(h.jobs.stopped().is_empty(), "{:?}", h.jobs.stopped());
    assert_eq!(h.tick(), Vec::<i64>::new());

    let_end(&h, &helper);
    h.jobs.hold(false);
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    h.jobs.hold(true);
    assert_eq!(state(&h, &helper), Some(JobState::Succeeded));
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Fired);
    let [woken] = h.tick().try_into().unwrap();
    let row = h.row(woken);
    assert_eq!(
        (row.subject.as_str(), row.ticket),
        (subject.as_str(), Some(t))
    );
    let ask = h.fresh(woken).text();
    let ask = section(&ask, "The ask");
    let wait = format!("yard job wait {}", helper.id.0);
    assert!(ask.contains(&wait), "{ask}");
    let started = h.jobs.started().last().unwrap().brief.clone();
    assert!(started.contains(&wait), "{started}");

    // That activation reads it, and the commitment is done.
    let h = acting(h, woken);
    let read = wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || false).unwrap();
    assert_eq!(read.state, Some(JobState::Succeeded));
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Done);
    let ask = h.fresh(woken).text();
    assert!(!section(&ask, "The ask").contains(&wait));
    // Nothing on it is left to wait for.
    end_activation_any(&h);
    assert_eq!(h.row(woken).end_reason, Some(EndReason::Unsettled));
}

fn end_activation_any(h: &Harness) {
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
}

#[test]
fn a_resumed_session_is_told_which_kept_helper_ended() {
    let (h, _, id) = on_park("");
    h.jobs.resumable();
    let helper = keep(&h);
    assert_eq!(end_activation(&h, id), Some(EndReason::Waiting));
    let_end(&h, &helper);
    h.jobs.hold(false);
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    h.jobs.hold(true);
    assert_eq!(h.tick().len(), 1);
    let resumed = h.jobs.resumed();
    let prompt = &resumed.last().expect("not resumed").1;
    assert!(
        prompt.contains(&format!("yard job wait {}", helper.id.0)),
        "{prompt}"
    );
}

#[test]
fn a_helper_without_keep_is_still_stopped_with_its_activation() {
    let (h, _, id) = on_park("");
    let kept = keep(&h);
    let plain = run_helper(
        &h.store, &h.config, &h.jobs, "model-a", "Read.", None, false,
    )
    .unwrap();
    h.jobs.hold_job(plain.handle.as_ref().unwrap(), true);
    assert_eq!(h.store.kept_commitment(plain.id).unwrap(), None);
    end_activation(&h, id);
    assert!(h.store.helper(plain.id).unwrap().cancelled());
    assert_eq!(state(&h, &kept), None);
    assert_eq!(h.jobs.stopped(), vec![plain.key]);
}

#[test]
fn a_timeout_and_a_failure_leave_a_kept_helper_running_and_a_stop_stops_it() {
    // The activation's own limit passes; the helper's is the job timeout.
    let (h, _, id) = on_park("");
    let helper = keep(&h);
    let spec = h.jobs.started().last().unwrap().clone();
    assert_eq!(
        u128::from(spec.activation.unwrap().timeout_ms),
        h.config.job_timeout().as_millis()
    );
    h.clock.advance(Duration::from_secs(31 * 60));
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Timeout));
    assert_eq!(state(&h, &helper), None);
    assert!(!h.jobs.stopped().contains(&helper.key));
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Open);
    // The restart is told that the helper runs, so it starts no second.
    let again = h.rows().last().unwrap().id;
    assert_ne!(again, id);
    let ask = h.fresh(again).text();
    let ask = section(&ask, "The ask");
    assert!(
        ask.contains(&format!(
            "Still running for this, its end starts you here again: job {}",
            helper.id.0
        )),
        "{ask}"
    );

    let h = harness("");
    let t = ticket(&h.store, "Kept", &[]).id;
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs.hold(true);
    h.park(t);
    let [id] = h.tick().try_into().unwrap();
    let h = acting(h, id);
    let helper = keep(&h);
    end_activation_any(&h);
    assert_eq!(h.row(id).end_reason, Some(EndReason::Failed));
    assert_eq!(state(&h, &helper), None);

    let (h, _, id) = on_park("");
    let helper = keep(&h);
    h.store.stop_activation(id).unwrap();
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    assert!(h.store.helper(helper.id).unwrap().cancelled());
    assert!(h.jobs.stopped().contains(&helper.key));
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Dropped);
    assert_eq!(h.tick(), Vec::<i64>::new());
}

#[test]
fn a_helper_that_ends_first_wakes_nothing_until_its_activation_ends() {
    let (h, _, id) = on_park("");
    let helper = keep(&h);
    h.store
        .finish_helper(
            helper.id,
            JobState::Failed,
            "",
            (None, &Usage::default()),
            Some("failed: it broke"),
        )
        .unwrap();
    assert_eq!(h.tick(), Vec::<i64>::new());
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Open);
    assert_eq!(h.rows().len(), 1);
    // Unread when the activation ends: a failed one starts the role too.
    end_activation_any(&h);
    assert_eq!(h.row(id).state, ActivationState::Ended);
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Fired);
    assert_eq!(h.rows().len(), 2);
}

#[test]
fn a_kept_helper_its_own_activation_read_or_killed_wakes_nothing() {
    let (h, t, _) = on_park("");
    let read = keep(&h);
    let_end(&h, &read);
    h.jobs.hold(false);
    wait_helper(&h.store, &h.jobs, read.id, Some(ROLE), &mut || false).unwrap();
    h.jobs.hold(true);
    let killed = keep(&h);
    let ended = cancel_helper(&h.store, &h.jobs, killed.id, ROLE, false).unwrap();
    assert!(ended.cancelled());
    for helper in [&read, &killed] {
        assert_eq!(commitment(&h, helper).state, CommitmentState::Done);
    }
    h.store.append_event(t, "unparked", &json!({})).unwrap();
    end_activation_any(&h);
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn a_later_activation_of_the_role_can_kill_a_kept_helper_and_admin_s_kill_wakes_the_role() {
    let (h, _, id) = on_park("");
    let mine = keep(&h);
    let theirs = keep(&h);
    end_activation(&h, id);
    let ended = cancel_helper(&h.store, &h.jobs, mine.id, ROLE, false).unwrap();
    assert!(ended.cancelled());
    assert_eq!(h.tick(), Vec::<i64>::new());
    assert_eq!(commitment(&h, &mine).state, CommitmentState::Done);
    let error = cancel_helper(&h.store, &h.jobs, theirs.id, "surveyor", false).unwrap_err();
    assert!(error.contains(ROLE), "{error}");
    cancel_helper(&h.store, &h.jobs, theirs.id, "admin", true).unwrap();
    assert_eq!(h.tick().len(), 1);
    assert_eq!(commitment(&h, &theirs).state, CommitmentState::Fired);
}

/// A tick that sees the end while a waiter is between two polls starts
/// nothing; a waiter that is gone loses its hold.
#[test]
fn a_reader_holds_the_wake_and_one_that_left_loses_it() {
    let (h, _, id) = on_park("");
    let helper = keep(&h);
    end_activation(&h, id);
    let error = wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || true).unwrap_err();
    assert!(error.contains("stopped waiting"), "{error}");
    let_end(&h, &helper);
    h.jobs.hold(false);
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    h.jobs.hold(true);
    assert!(state(&h, &helper).is_some());
    assert_eq!(h.tick(), Vec::<i64>::new());
    h.clock.advance(Duration::from_secs(16));
    assert_eq!(h.tick().len(), 1);
}

#[test]
fn a_park_no_longer_parked_gets_a_due_activation_that_names_the_job_and_the_park() {
    let (h, t, id) = on_park("");
    let subject = h.row(id).subject;
    let helper = keep(&h);
    end_activation(&h, id);
    h.store.append_event(t, "unparked", &json!({})).unwrap();
    let_end(&h, &helper);
    h.jobs.hold(false);
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    h.jobs.hold(true);
    let [woken] = h.tick().try_into().unwrap();
    let made = commitment(&h, &helper);
    assert_eq!(h.row(woken).subject, format!("due:{}", made.id));
    let brief = h.fresh(woken).text();
    assert!(
        brief.contains(&format!("yard job wait {}", helper.id.0)) && brief.contains(&subject),
        "{brief}"
    );
}

#[test]
fn a_role_keeps_at_most_max_parallel_helpers_running() {
    let (h, _, _) = on_park("max_parallel = 2\n");
    let first = keep(&h);
    let second = keep(&h);
    let run = |keep| run_helper(&h.store, &h.config, &h.jobs, "model-a", "More.", None, keep);
    let error = run(true).unwrap_err();
    for helper in [&first, &second] {
        assert!(error.contains(&format!("job {}", helper.id.0)), "{error}");
    }
    assert!(error.contains("max_parallel"), "{error}");
    // Nothing was written, and one that is not kept is not counted.
    assert_eq!(h.store.helpers(h.rows()[0].id, false).unwrap().len(), 2);
    run(false).unwrap();
    cancel_helper(&h.store, &h.jobs, first.id, ROLE, false).unwrap();
    run(true).unwrap();
}

#[test]
fn a_kept_helper_s_tokens_count_after_its_activation_and_across_a_restart() {
    let (h, _, id) = on_park("");
    let helper = keep(&h);
    end_activation(&h, id);
    let before = h.store.activation_tokens_today(ROLE).unwrap();
    assert_eq!(h.row(id).delegated.jobs, 1);
    restart_yardd(&h);
    assert_eq!(h.tick(), Vec::<i64>::new());
    assert_eq!(state(&h, &helper), None);
    h.jobs.use_tokens(Some(250));
    let_end(&h, &helper);
    h.jobs.hold(false);
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    assert_eq!(state(&h, &helper), Some(JobState::Succeeded));
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), before + 250);
    let delegated = h.row(id).delegated;
    assert_eq!((delegated.jobs, delegated.tokens), (1, Some(250)));
}

#[test]
fn a_kept_slot_helper_keeps_its_token_and_one_that_does_not_start_owes_nothing() {
    let (h, _, id) = on_park("");
    // Each fake numbers its own jobs: one before the helper's keeps its handle
    // apart from the activation's.
    let first = h.jobs.started().remove(0);
    let ready = |_: TicketId| -> Result<(std::path::PathBuf, Box<dyn JobRunner>), String> {
        let host = FakeJobRunner::new();
        host.start("another", &first).unwrap();
        Ok((std::path::PathBuf::from("/tmp/checkout"), Box::new(host)))
    };
    let limits = crate::ports::job_runner::live::OutputLimits {
        files: 1,
        mb: 1,
        total_mb: 1,
    };
    let place = SlotPlace {
        outputs: Some(limits),
        repo: "example/widgets".to_string(),
        host: "box".to_string(),
        ready: &ready,
    };
    let helper = run_slot_helper(&h.store, &h.config, &place, "model-a", "Walk.", true).unwrap();
    let refuse = |_: TicketId| -> Result<(std::path::PathBuf, Box<dyn JobRunner>), String> {
        Err("no checkout".to_string())
    };
    let refused = SlotPlace {
        ready: &refuse,
        outputs: None,
        ..place
    };
    run_slot_helper(&h.store, &h.config, &refused, "model-a", "Walk.", true).unwrap_err();
    let failed = h.store.helpers(id, false).unwrap();
    let failed = failed.iter().find(|row| row.id != helper.id).unwrap();
    assert_eq!(commitment(&h, failed).state, CommitmentState::Dropped);

    h.jobs.hold_job(helper.handle.as_ref().unwrap(), true);
    assert_eq!(end_activation(&h, id), Some(EndReason::Waiting));
    assert_eq!(state(&h, &helper), None);
    let name = format!("helper:{}", helper.key);
    let token = &h.store.tokens_of(&name).unwrap()[0];
    assert_eq!(token.activation_id, None);
    assert!(token.live(h.store.now()));
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            "",
            (None, &Usage::default()),
            None,
        )
        .unwrap();
    assert!(!h.store.tokens_of(&name).unwrap()[0].live(h.store.now()));
}
