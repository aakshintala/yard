//! A role's helper jobs (`docs/design/harness.md`, section 1, H9).

use super::*;
use crate::store::{Delegated, Helper};
use crate::types::JobId;

/// A harness whose activation runs, held, and whose store runs with
/// that activation's token behind it. Returns it and the id.
fn running() -> (Harness, i64) {
    let h = harness("");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let h = Harness {
        store: h.store.with_activation(id, ROLE),
        ..h
    };
    (h, id)
}

fn run(h: &Harness, model: &str) -> Result<Helper, String> {
    run_helper(
        &h.store,
        &h.config,
        &h.jobs,
        model,
        "Read the diff.",
        None,
        false,
    )
}

fn wait(h: &Harness, helper: &Helper) -> Helper {
    wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || false).unwrap()
}

#[test]
fn an_activation_starts_a_helper_of_its_own_with_no_token() {
    let (h, id) = running();
    let helper = run(&h, "model-a").unwrap();
    assert_eq!(helper.parent, Some(id));
    assert_eq!(helper.role, ROLE);
    assert_eq!(helper.state, None);
    assert!(helper.key.starts_with("t-0-helper-"), "{}", helper.key);
    assert_eq!(crate::worker::key_kind(&helper.key), Some(JobKind::Helper));
    assert!(helper.handle.is_some());
    let spec = h.jobs.started().pop().unwrap();
    assert_eq!(spec.kind, JobKind::Helper);
    assert_eq!(spec.brief, "Read the diff.");
    assert_eq!(spec.token, None);
    let job = spec.activation.unwrap();
    assert_eq!((job.id, job.model.as_str()), (id, "model-a"));
    assert!(job.token.is_empty(), "a helper holds no token");
    // In the activation's own directory, until its limit.
    assert_eq!(spec.worktree, h._dir.to_path_buf());
    assert!(
        job.timeout_ms > 0 && job.timeout_ms <= 30 * 60_000,
        "{}",
        job.timeout_ms
    );
    // It is a job of no ticket's run, and its parent is the activation.
    let (kind, run, parent) = h.store.job_row_place(helper.id).unwrap();
    assert_eq!((kind.as_str(), run, parent), ("helper", None, Some(id)));
}

#[test]
fn a_helper_is_refused_outside_an_activation_and_on_a_harness_with_no_environment() {
    let (h, id) = running();
    let error = run(&h, "fiber/gpt").unwrap_err();
    assert!(error.contains("carries_env = false"), "{error}");
    assert!(error.contains("harness fiber"), "{error}");
    let error = run(&h, "unknown-model").unwrap_err();
    assert!(error.contains("no [harness] serves"), "{error}");
    let outside = Harness {
        store: h.store.without_activation(),
        ..h
    };
    let error = run(&outside, "model-a").unwrap_err();
    assert!(error.contains("only from an activation"), "{error}");
    // Nothing started but the activation, and no row was written.
    assert_eq!(outside.jobs.started().len(), 1);
    assert!(outside.store.helpers(id, false).unwrap().is_empty());
}

#[test]
fn an_ended_activation_starts_no_helper() {
    let (h, id) = running();
    h.store.stop_activation(id).unwrap();
    h.tick();
    let error = run(&h, "model-a").unwrap_err();
    assert!(error.contains("not running"), "{error}");
}

#[test]
fn wait_prints_a_done_helpers_text_and_exits_0() {
    let (h, _) = running();
    h.jobs.script_text(
        JobKind::Helper,
        JobState::Succeeded,
        JobOutput::None,
        "The diff renames one field.\n",
    );
    let helper = run(&h, "model-a").unwrap();
    h.jobs.hold(false);
    let ended = wait(&h, &helper);
    assert_eq!(ended.state, Some(JobState::Succeeded));
    assert_eq!(ended.reason, None);
    let out = helper_output(&ended).unwrap();
    assert_eq!(
        (out.text.as_str(), out.code, out.notes.len()),
        ("The diff renames one field.\n", 0, 0)
    );
    // Read again later, by a later activation of the role, it is the same.
    let again = wait(&h, &helper);
    assert_eq!(helper_output(&again).unwrap(), out);
}

#[test]
fn wait_tells_an_empty_answer_from_a_failure() {
    let (h, _) = running();
    h.jobs
        .script_text(JobKind::Helper, JobState::Succeeded, JobOutput::None, "");
    h.jobs.script_text(
        JobKind::Helper,
        JobState::Failed,
        JobOutput::None,
        "reading\ncargo: the build ran out of disk\nSTATUS: ERROR\n",
    );
    let empty = run(&h, "model-a").unwrap();
    let failed = run(&h, "model-a").unwrap();
    h.jobs.hold(false);
    let out = helper_output(&wait(&h, &empty)).unwrap();
    assert_eq!(
        (out.text.as_str(), out.code, out.notes),
        ("", 0, vec!["the helper ended with no text".to_string()])
    );
    let out = helper_output(&wait(&h, &failed)).unwrap();
    assert_eq!(
        (out.text.as_str(), out.code, out.notes),
        (
            "",
            1,
            vec!["failed: cargo: the build ran out of disk".to_string()]
        )
    );
}

#[test]
fn a_failure_reason_in_the_harness_errors_is_the_recorded_reason() {
    let (h, _) = running();
    h.jobs.script_text(
        JobKind::Helper,
        JobState::Failed,
        JobOutput::None,
        "some model text\n",
    );
    h.jobs
        .script_errors(JobKind::Helper, "starting\nrate limit: try at 5pm\n");
    let failed = run(&h, "model-a").unwrap();
    h.jobs.hold(false);
    let out = helper_output(&wait(&h, &failed)).unwrap();
    assert_eq!(
        (out.code, out.notes),
        (1, vec!["failed: rate limit: try at 5pm".to_string()])
    );
}

#[test]
fn only_the_helpers_own_role_waits_for_it() {
    let (h, _) = running();
    let helper = run(&h, "model-a").unwrap();
    let error = wait_helper(&h.store, &h.jobs, helper.id, Some("surveyor"), &mut || {
        false
    })
    .unwrap_err();
    assert!(error.contains("not surveyor's"), "{error}");
    // A job that is not a helper is no helper to wait for.
    let error = wait_helper(&h.store, &h.jobs, JobId(999), Some(ROLE), &mut || false).unwrap_err();
    assert!(error.contains("no helper job 999"), "{error}");
}

#[test]
fn a_waiter_that_leaves_stops_waiting_and_the_helper_runs_on() {
    let (h, _) = running();
    let helper = run(&h, "model-a").unwrap();
    let error = wait_helper(&h.store, &h.jobs, helper.id, Some(ROLE), &mut || true).unwrap_err();
    assert!(error.contains("stopped waiting"), "{error}");
    assert_eq!(h.store.helper(helper.id).unwrap().state, None);
}

#[test]
fn ending_the_activation_cancels_its_helpers_and_wait_says_so() {
    let (h, id) = running();
    let helper = run(&h, "model-a").unwrap();
    h.store.stop_activation(id).unwrap();
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    assert!(
        h.jobs.stopped().contains(&helper.key),
        "{:?}",
        h.jobs.stopped()
    );
    let ended = h.store.helper(helper.id).unwrap();
    assert!(ended.cancelled());
    let out = helper_output(&ended).unwrap();
    assert_eq!(
        (out.text.as_str(), out.code, out.notes),
        (
            "",
            1,
            vec![format!("cancelled: activation A-{id} ended (stopped)")]
        )
    );
    // A stopped helper whose usage could not be read is unknown, not 0.
    assert_eq!(
        h.row(id).delegated,
        Delegated {
            jobs: 1,
            tokens: None,
            unknown: 1
        }
    );
    assert_eq!(h.row(id).delegated.words(), "1 job, unknown tokens");
}

/// F-2407: a helper's own cost counts in its activation's kind of
/// session, beside the activation's own.
#[test]
fn a_helpers_cost_counts_under_its_activations_kind_of_session() {
    let (h, id) = running();
    let helper = h.store.new_helper("model-a").unwrap();
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            "",
            (
                Some(10),
                &Usage {
                    cost_usd: Some(5.0),
                    ..Usage::default()
                },
            ),
            None,
        )
        .unwrap();
    h.jobs.use_usage(Usage {
        cost_usd: Some(1.0),
        ..Usage::default()
    });
    h.jobs.hold(false);
    h.tick();
    assert!(h.row(id).ended_at.is_some());
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(day.cost_by_kind.values().sum::<f64>(), 6.0);
    assert_eq!(day.cost_by_kind.len(), 1, "{:?}", day.cost_by_kind);
}

#[test]
fn a_helper_that_ended_before_its_activation_keeps_its_end() {
    let (h, id) = running();
    h.jobs.script_text(
        JobKind::Helper,
        JobState::Succeeded,
        JobOutput::None,
        "done reading",
    );
    let helper = run(&h, "model-a").unwrap();
    // The activation's session exits; its helper had already ended.
    h.jobs.hold(false);
    h.tick();
    assert!(h.row(id).ended_at.is_some());
    let ended = h.store.helper(helper.id).unwrap();
    assert_eq!(
        (ended.state, ended.tokens),
        (Some(JobState::Succeeded), Some(100))
    );
    assert!(!h.jobs.stopped().contains(&helper.key));
}

#[test]
fn delegated_figures_are_sums_over_helper_rows_and_count_in_the_day() {
    let (h, id) = running();
    assert_eq!(
        h.row(id).delegated,
        Delegated {
            jobs: 0,
            tokens: Some(0),
            unknown: 0
        }
    );
    let first = run(&h, "model-a").unwrap();
    let second = run(&h, "model-a").unwrap();
    let before = h.store.activation_tokens_today(ROLE).unwrap();
    h.jobs.hold(false);
    h.jobs.use_tokens(Some(250));
    wait(&h, &first);
    // A helper that reports no usage adds 0 to the day and makes the
    // total unknown in part, never a silent 0.
    h.jobs.use_tokens(None);
    wait(&h, &second);
    let row = h.row(id);
    assert_eq!(
        row.delegated,
        Delegated {
            jobs: 2,
            tokens: Some(250),
            unknown: 1
        }
    );
    assert_eq!(
        row.delegated.words(),
        "2 jobs, at least 250 tokens (1 of them unknown)"
    );
    let line = crate::cli::activation_line(&row);
    assert!(
        line.contains(" delegated 2 jobs, at least 250 tokens (1 of them unknown) "),
        "{line}"
    );
    assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), before + 250);
}

#[test]
fn a_helper_whose_activation_ended_while_it_started_is_stopped() {
    let (h, id) = running();
    // The row is made; the activation ends and cancels it before the
    // runner has the job.
    let helper = h.store.new_helper("model-a").unwrap();
    h.store.stop_activation(id).unwrap();
    h.tick();
    assert!(h.store.helper(helper.id).unwrap().cancelled());
    let spec = h.jobs.started().pop().unwrap();
    let handle = h.jobs.start(&helper.key, &spec).unwrap();
    let error = settle_started(&h.store, &h.jobs, &helper, &handle).unwrap_err();
    assert!(error.contains("ended before"), "{error}");
    assert!(
        h.jobs.stopped().contains(&helper.key),
        "{:?}",
        h.jobs.stopped()
    );
}

#[test]
fn a_helper_row_whose_start_never_came_is_failed_not_waited_on_for_ever() {
    let (h, id) = running();
    let helper = h.store.new_helper("model-a").unwrap();
    // A start still on its way is left alone.
    poll_helpers(&h.store, &h.jobs, id).unwrap();
    assert_eq!(h.store.helper(helper.id).unwrap().state, None);
    // The service went down between the row and the start.
    h.clock.advance(HELPER_START_GRACE + Duration::from_secs(1));
    let ended = wait(&h, &helper);
    assert_eq!(ended.state, Some(JobState::Failed));
    let out = helper_output(&ended).unwrap();
    assert_eq!(out.code, 1);
    assert!(
        out.notes[0].contains("start was interrupted"),
        "{:?}",
        out.notes
    );
}

#[test]
fn the_tick_records_a_helper_nobody_waits_for() {
    let (h, id) = running();
    let helper = run(&h, "model-a").unwrap();
    // Its helper ends; nobody waits for it.
    h.jobs.hold(false);
    poll_helpers(&h.store, &h.jobs, id).unwrap();
    let ended = h.store.helper(helper.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Succeeded));
    assert_eq!(ended.tokens, Some(100));
}

/// `yard job run --slot` (t-1224): the helper is placed on the host and
/// repo it builds, started on that host's runner in the worktree made for
/// it, not on the activation's, and holds a token for its own job alone. A
/// worktree that cannot be made ends it failed, and an ended helper's
/// worktree is removed once.
#[test]
fn a_slot_helper_is_placed_with_a_token_of_its_own_and_its_worktree_removed_once() {
    let (h, id) = running();
    let made = std::cell::RefCell::new(Vec::new());
    let ready = |checkout: TicketId| -> Result<(std::path::PathBuf, Box<dyn JobRunner>), String> {
        made.borrow_mut().push(checkout);
        Ok((
            std::path::PathBuf::from("/tmp/checkout"),
            Box::new(FakeJobRunner::new()),
        ))
    };
    let place = SlotPlace {
        outputs: None,
        repo: "example/widgets".to_string(),
        host: "box".to_string(),
        ready: &ready,
    };
    let started = h.jobs.started().len();
    let helper = run_slot_helper(&h.store, &h.config, &place, "model-a", "Walk.", false).unwrap();
    assert_eq!((helper.parent, helper.state), (Some(id), None));
    assert!(helper.handle.is_some());
    assert_eq!(*made.borrow(), vec![slot_checkout(helper.id)]);
    // Not on the activation's runner.
    assert_eq!(h.jobs.started().len(), started);
    let placed = h.store.running_slot_helper(&helper.key).unwrap().unwrap();
    assert_eq!(
        (placed.repo.as_str(), placed.host.as_str()),
        ("example/widgets", "box")
    );
    let tokens = h
        .store
        .tokens_of(&format!("helper:{}", helper.key))
        .unwrap();
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].scope, serde_json::json!({ "job": helper.key }));
    assert!(tokens[0].live(h.store.now()));
    // A worktree that cannot be made: failed, with the reason, and no token.
    let refuse = |_: TicketId| -> Result<(std::path::PathBuf, Box<dyn JobRunner>), String> {
        Err("the remote does not hold main".to_string())
    };
    let refused = SlotPlace {
        outputs: None,
        ready: &refuse,
        ..place
    };
    let error =
        run_slot_helper(&h.store, &h.config, &refused, "model-a", "Walk.", false).unwrap_err();
    assert!(
        error.contains("could not start: the remote does not hold main"),
        "{error}"
    );
    let ended = h.store.helpers(id, false).unwrap();
    let failed = ended.iter().find(|row| row.id != helper.id).unwrap();
    assert_eq!(failed.state, Some(JobState::Failed));
    assert!(
        h.store
            .tokens_of(&format!("helper:{}", failed.key))
            .unwrap()
            .is_empty()
    );
    // The failed one's worktree goes now, the running one's once it ends.
    let removed = std::cell::RefCell::new(Vec::new());
    let remove = |host: &str, repo: &str, checkout: TicketId| -> Result<(), String> {
        removed
            .borrow_mut()
            .push((host.to_string(), repo.to_string(), checkout));
        Ok(())
    };
    assert!(sweep_slot_helpers(&h.store, &remove).is_empty());
    let box_ = |job: JobId| {
        (
            "box".to_string(),
            "example/widgets".to_string(),
            slot_checkout(job),
        )
    };
    assert_eq!(*removed.borrow(), vec![box_(failed.id)]);
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            "",
            (None, &Usage::default()),
            None,
        )
        .unwrap();
    assert!(sweep_slot_helpers(&h.store, &remove).is_empty());
    assert!(sweep_slot_helpers(&h.store, &remove).is_empty());
    assert_eq!(*removed.borrow(), vec![box_(failed.id), box_(helper.id)]);
    assert!(
        !h.store
            .tokens_of(&format!("helper:{}", helper.key))
            .unwrap()[0]
            .live(h.store.now())
    );
}

/// `yardd` names no folder of its own to a helper that runs in its role's
/// account: the account's runner gives it one (roles.md section 7).
#[test]
fn a_helper_of_a_role_with_an_account_is_given_no_folder() {
    let (mut h, _) = running();
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .account = Some("surveyor".to_string());
    run(&h, "model-a").unwrap();
    let spec = h.jobs.started().pop().unwrap();
    assert_eq!(spec.worktree, std::path::PathBuf::new());
}
