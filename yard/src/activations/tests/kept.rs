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
    read(&h, &helper);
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
    let seen = keep(&h);
    let_end(&h, &seen);
    h.jobs.hold(false);
    read(&h, &seen);
    h.jobs.hold(true);
    let killed = keep(&h);
    let ended = cancel_helper(&h.store, &h.jobs, killed.id, ROLE, false).unwrap();
    assert!(ended.cancelled());
    for helper in [&seen, &killed] {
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

/// A wait that saw the end but whose answer was never delivered is no read:
/// the wake is held for the delivery, and then starts the role.
#[test]
fn an_end_waited_for_but_not_delivered_still_starts_the_role() {
    let (h, _, id) = on_park("");
    let helper = keep(&h);
    end_activation(&h, id);
    let_end(&h, &helper);
    h.jobs.hold(false);
    wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || false).unwrap();
    h.jobs.hold(true);
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Open);
    assert_eq!(h.tick(), Vec::<i64>::new());
    h.clock.advance(Duration::from_secs(16));
    assert_eq!(h.tick().len(), 1);
    assert_eq!(commitment(&h, &helper).state, CommitmentState::Fired);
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

/// Whether the ask of activation `id` names the ended job of `helper`.
fn named(h: &Harness, id: i64, helper: &Helper) -> bool {
    let brief = h.fresh(id).text();
    section(&brief, "The ask").contains(&format!("`yard job wait {}`", helper.id.0))
}

/// `yard job wait` by the role, its answer delivered.
fn read(h: &Harness, helper: &Helper) {
    let ended = wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || false).unwrap();
    assert!(ended.state.is_some());
    helper_read(&h.store, helper.id).unwrap();
}

/// End `helpers` by themselves, as yardd's tick records it.
fn end_all_kept(h: &Harness, helpers: &[Helper]) {
    for helper in helpers {
        let_end(h, helper);
    }
    h.jobs.hold(false);
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    h.jobs.hold(true);
}

/// An ask names 4: six that ended on one park take two activations, and each
/// job is named to the role.
#[test]
fn more_ended_helpers_than_an_ask_names_start_a_further_activation_for_the_rest() {
    let (h, _, id) = on_park("max_parallel = 6\n");
    let helpers: Vec<Helper> = (0..6).map(|_| keep(&h)).collect();
    end_activation(&h, id);
    end_all_kept(&h, &helpers);
    let [first] = h.tick().try_into().unwrap();
    let (shown, rest) = helpers.split_at(4);
    for helper in shown {
        assert!(named(&h, first, helper));
        assert_eq!(commitment(&h, helper).state, CommitmentState::Fired);
    }
    for helper in rest {
        assert_eq!(commitment(&h, helper).state, CommitmentState::Open);
    }
    // It reads all it was told of but one, and ends.
    let h = acting(h, first);
    for helper in &shown[1..] {
        read(&h, helper);
    }
    h.clock.advance(Duration::from_secs(60));
    end_activation_any(&h);
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    let second = h.rows().last().unwrap().id;
    assert_ne!(second, first);
    for helper in rest {
        assert!(named(&h, second, helper));
        assert_eq!(commitment(&h, helper).state, CommitmentState::Fired);
    }
}

/// Helpers that end while an activation is queued fold into it only as far as
/// its ask can name them, however far apart they end.
#[test]
fn helpers_that_end_one_by_one_before_the_activation_starts_are_all_named_in_turn() {
    let (h, _, id) = on_park("max_parallel = 6\n");
    let helpers: Vec<Helper> = (0..6).map(|_| keep(&h)).collect();
    end_activation(&h, id);
    for helper in &helpers {
        h.clock.advance(Duration::from_secs(1));
        end_all_kept(&h, std::slice::from_ref(helper));
    }
    let states: Vec<_> = helpers
        .iter()
        .map(|one| commitment(&h, one).state)
        .collect();
    assert_eq!(states[..4], [CommitmentState::Fired; 4]);
    assert_eq!(states[4..], [CommitmentState::Open; 2]);
    assert_eq!(h.rows().len(), 2);
    let [first] = h.tick().try_into().unwrap();
    assert!(helpers[..4].iter().all(|one| named(&h, first, one)));
    // It fails unread: the restart is told of the same four, not of the rest
    // in their place.
    h.clock.advance(Duration::from_secs(31 * 60));
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Timeout));
    let again = h.rows().last().unwrap().id;
    assert!(helpers[..4].iter().all(|one| named(&h, again, one)));
    let h = acting(h, again);
    helpers[..4].iter().for_each(|one| read(&h, one));
    end_activation_any(&h);
    let last = h.rows().last().unwrap().id;
    assert_ne!(last, again);
    assert!(helpers[4..].iter().all(|one| named(&h, last, one)));
}

/// The job ended by itself before the kill reached it, seen or not: the role
/// is done with it all the same.
#[test]
fn a_kill_of_a_kept_helper_that_already_ended_settles_it() {
    let (h, _, id) = on_park("");
    let unseen = keep(&h);
    let seen = keep(&h);
    let_end(&h, &unseen);
    h.store
        .finish_helper(
            seen.id,
            JobState::Succeeded,
            "",
            (None, &Usage::default()),
            None,
        )
        .unwrap();
    h.jobs.hold(false);
    for helper in [&unseen, &seen] {
        let ended = cancel_helper(&h.store, &h.jobs, helper.id, ROLE, false).unwrap();
        assert_eq!(ended.state, Some(JobState::Succeeded));
        assert!(!ended.cancelled());
        assert_eq!(commitment(&h, helper).state, CommitmentState::Done);
    }
    h.jobs.hold(true);
    let count = h.rows().len();
    h.clock.advance(Duration::from_secs(120));
    h.store.wake_ended_kept().unwrap();
    assert_eq!(h.rows().len(), count);
    assert_eq!(h.row(id).state, ActivationState::Running);
}

/// A role with one place, whose activation on the first ticket's park ended
/// with `count` kept helpers running, and which now runs on another park:
/// the harness acting as that one, the first ticket, its park's subject, and
/// the helpers.
fn busy_elsewhere(count: usize) -> (Harness, TicketId, String, Vec<Helper>) {
    let (h, t, id) = on_park("max_parallel = 1\n");
    let mut helpers = vec![keep(&h)];
    // The rest start as a wider config would let them.
    let mut wide = h.config.clone();
    wide.roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .max_parallel = 6;
    for _ in 1..count {
        let more = run_helper(&h.store, &wide, &h.jobs, "model-a", "Test it.", None, true).unwrap();
        h.jobs.hold_job(more.handle.as_ref().unwrap(), true);
        helpers.push(more);
    }
    assert_eq!(end_activation(&h, id), Some(EndReason::Waiting));
    let subject = h.row(id).subject;
    let other = ticket(&h.store, "Other", &[]).id;
    h.park(other);
    let [busy] = h.tick().try_into().unwrap();
    assert_ne!(h.row(busy).subject, subject);
    (acting(h, busy), t, subject, helpers)
}

fn queued(h: &Harness) -> Vec<String> {
    h.rows()
        .into_iter()
        .filter(|row| row.state == ActivationState::Queued)
        .map(|row| row.subject)
        .collect()
}

/// The start a kept helper's end queued waits for a place; the activation
/// that holds the place reads or kills the job meanwhile, so nothing starts,
/// on the park or, once that is unparked, as a `due` one.
#[test]
fn a_kept_helper_read_or_killed_while_its_start_is_queued_starts_nothing() {
    for unparked in [false, true] {
        for kill in [false, true] {
            let (h, t, subject, helpers) = busy_elsewhere(1);
            let [helper] = helpers.try_into().unwrap();
            if unparked {
                h.store.append_event(t, "unparked", &json!({})).unwrap();
            }
            end_all_kept(&h, std::slice::from_ref(&helper));
            let made = commitment(&h, &helper);
            assert_eq!(made.state, CommitmentState::Fired);
            let due = format!("due:{}", made.id);
            assert_eq!(queued(&h), [if unparked { due } else { subject }]);
            assert_eq!(h.tick(), Vec::<i64>::new());
            match kill {
                true => {
                    cancel_helper(&h.store, &h.jobs, helper.id, ROLE, false).unwrap();
                }
                false => read(&h, &helper),
            }
            assert_eq!(commitment(&h, &helper).state, CommitmentState::Done);
            assert_eq!(queued(&h), Vec::<String>::new());
            let count = h.rows().len();
            h.clock.advance(Duration::from_secs(120));
            h.tick();
            assert_eq!(h.rows().len(), count);
        }
    }
}

/// A queued start with another reason stays: another helper's unread end, or
/// another event on the subject, before or after the helper's end.
struct AdvancingClock(Arc<FakeClock>);

impl crate::ports::clock::Clock for AdvancingClock {
    fn now(&self) -> crate::types::Timestamp {
        let now = self.0.now();
        self.0.advance(Duration::from_millis(1));
        now
    }
}

#[test]
fn an_unread_helper_keeps_its_wake_when_fired_before_queue_timestamp() {
    let (mut h, _, subject, helpers) = busy_elsewhere(2);
    crate::store::testing::set_clock(&mut h.store, Arc::new(AdvancingClock(h.clock.clone())));
    end_all_kept(&h, &helpers);
    let waiting = h.rows().last().unwrap().clone();
    assert!(commitment(&h, &helpers[0]).fired_at.unwrap() > waiting.queued_at);
    read(&h, &helpers[1]);
    assert_eq!(queued(&h), [subject]);
    end_activation_any(&h);
    assert!(
        h.rows()
            .iter()
            .any(|row| row.id == waiting.id && row.state == ActivationState::Running)
    );
    assert!(named(&h, waiting.id, &helpers[0]));
}

#[test]
fn an_earlier_unread_helper_does_not_keep_a_later_wake() {
    let (h, _, subject, helpers) = busy_elsewhere(2);
    end_all_kept(&h, &helpers[..1]);
    let busy_ticket = h
        .rows()
        .into_iter()
        .find(|row| row.state == ActivationState::Running)
        .unwrap()
        .ticket
        .unwrap();
    h.store.unpark(busy_ticket, "owner", || Ok(())).unwrap();
    end_activation_any(&h);
    let first = h
        .rows()
        .into_iter()
        .find(|row| row.subject == subject && row.state == ActivationState::Running)
        .unwrap()
        .id;
    assert_eq!(h.row(first).subject, subject);
    assert!(named(&h, first, &helpers[0]));
    h.clock.advance(Duration::from_secs(1));
    end_activation_any(&h);
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    let other = ticket(&h.store, "Busy again", &[]).id;
    h.park(other);
    assert_eq!(h.tick().len(), 1);
    h.clock.advance(Duration::from_secs(1));
    end_all_kept(&h, &helpers[1..]);
    assert_eq!(queued(&h), [subject]);
    read(&h, &helpers[1]);
    assert!(queued(&h).is_empty());
    assert_eq!(commitment(&h, &helpers[0]).state, CommitmentState::Fired);
}

#[test]
fn a_queued_start_with_another_reason_outlives_the_read_of_a_kept_helper() {
    let (h, _, subject, helpers) = busy_elsewhere(2);
    end_all_kept(&h, &helpers);
    read(&h, &helpers[0]);
    assert_eq!(queued(&h), std::slice::from_ref(&subject));
    let waiting = h.rows().last().unwrap().id;
    assert!(named(&h, waiting, &helpers[1]) && !named(&h, waiting, &helpers[0]));
    read(&h, &helpers[1]);
    assert_eq!(queued(&h), Vec::<String>::new());

    for event_first in [true, false] {
        let (h, t, subject, helpers) = busy_elsewhere(1);
        // The park given to its role again.
        let event = || {
            let moved = json!({"from": "design", "to": ROLE});
            h.store.append_event(t, "park.moved", &moved).unwrap();
        };
        if event_first {
            event();
            assert_eq!(queued(&h), std::slice::from_ref(&subject));
        }
        end_all_kept(&h, &helpers);
        if !event_first {
            event();
        }
        assert_eq!(commitment(&h, &helpers[0]).state, CommitmentState::Fired);
        read(&h, &helpers[0]);
        assert_eq!(queued(&h), [subject]);
    }
}

/// The job timeout ends a kept helper, before or after its activation ends,
/// and the role is started with it.
#[test]
fn the_job_timeout_ends_a_kept_helper_and_starts_the_role() {
    for activation_first in [true, false] {
        let mut h = harness("");
        h.config.jobs.job_timeout_secs = 600;
        h.jobs.hold_to_limits(h.clock.clone());
        let t = ticket(&h.store, "Kept", &[]).id;
        h.jobs.hold(true);
        h.park(t);
        let [id] = h.tick().try_into().unwrap();
        let h = acting(h, id);
        let helper = keep(&h);
        if activation_first {
            assert_eq!(end_activation(&h, id), Some(EndReason::Waiting));
        }
        h.clock.advance(Duration::from_secs(599));
        assert_eq!(h.tick(), Vec::<i64>::new());
        assert_eq!(state(&h, &helper), None);
        h.clock.advance(Duration::from_secs(1));
        let started = h.tick();
        if !activation_first {
            // Its activation still runs, so the end waits for it.
            assert_eq!(h.row(id).state, ActivationState::Running);
            assert_eq!(started, Vec::<i64>::new());
        }
        let ended = h.store.helper(helper.id).unwrap();
        assert_eq!(ended.state, Some(JobState::Failed));
        assert!(
            ended
                .reason
                .unwrap()
                .contains("ran past its timeout of 600 s")
        );
        if !activation_first {
            assert_eq!(commitment(&h, &helper).state, CommitmentState::Open);
            assert_eq!(end_activation_any_reason(&h, id), Some(EndReason::Waiting));
        }
        assert_eq!(commitment(&h, &helper).state, CommitmentState::Fired);
        let woken = h.rows().last().unwrap().id;
        assert_ne!(woken, id);
        assert!(named(&h, woken, &helper));
    }
}

fn end_activation_any_reason(h: &Harness, id: i64) -> Option<EndReason> {
    end_activation_any(h);
    h.row(id).end_reason
}
