//! `yard job run` outside any activation (t-1211): the chief's jobs and the
//! owner token's, their refusals, their day cap, their spend and who may wait
//! for or cancel them.

use super::*;
use crate::store::Helper;

const CHIEF: &str = "chief";

/// A harness with a chief, a role that never activates, capped at `cap`
/// tokens a day when one is given.
fn with_chief(cap: Option<u64>) -> Harness {
    let cap = cap.map_or(String::new(), |cap| format!("max_tokens_per_day = {cap}\n"));
    harness(&format!(
        "max_tokens_per_day = 100000000\n\n[roles.{CHIEF}]\nactivations = false\nchief = true\n{cap}"
    ))
}

fn run(h: &Harness, caller: &str, model: &str) -> Result<Helper, String> {
    run_caller_helper(
        &h.store,
        &h.config,
        &h.jobs,
        caller,
        model,
        "Read the diff.",
        None,
    )
}

/// End `helper` as succeeded, reporting `tokens` and `cost`.
fn finish(h: &Harness, helper: &Helper, tokens: u64, cost: f64) {
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            "",
            (
                Some(tokens),
                &Usage {
                    cost_usd: Some(cost),
                    ..Usage::default()
                },
            ),
            None,
        )
        .unwrap();
}

/// The chief's `--slot` job is a caller's, with a slot helper's token bound
/// to no activation; its end revokes the token and its checkout is removed.
/// The owner token, and a chief at its cap, get no checkout.
#[test]
fn the_chief_alone_runs_a_slot_job_outside_an_activation() {
    let h = with_chief(Some(50));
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
    let run = |caller: &str| {
        run_caller_slot_helper(&h.store, &h.config, caller, &place, "model-a", "Walk.")
    };
    let error = run(crate::store::OWNER).unwrap_err();
    assert!(error.contains("--slot needs an activation"), "{error}");

    let helper = run(CHIEF).unwrap();
    assert_eq!((helper.parent, helper.role.as_str()), (None, CHIEF));
    assert_eq!(
        h.store.job_caller(helper.id).unwrap().as_deref(),
        Some(CHIEF)
    );
    // `yard job show` names its host, while it runs and after it ends.
    let shown = |state: &str| {
        let out = crate::service::tools::show(&h.store, helper.id).unwrap();
        assert_eq!(out.value["host"], "box");
        let line = format!(
            "job {} (Helper): selected box; actual box; {state}",
            helper.id.0
        );
        assert_eq!(out.text, line);
    };
    // The fake remote host has no live worker connection: its handle keeps
    // the actual route, but cannot attest that the process is still running.
    shown("unknown");
    let holder = format!("helper:{}", helper.key);
    let tokens = h.store.tokens_of(&holder).unwrap();
    assert_eq!(tokens[0].scope, serde_json::json!({ "job": helper.key }));
    assert_eq!(tokens[0].activation_id, None);
    // It lasts the normal job timeout, there being no activation's limit.
    let end = h.store.now().0 + h.config.job_timeout().as_millis() as i64;
    assert!(tokens[0].live(crate::types::Timestamp(end - 1)));
    assert!(!tokens[0].live(crate::types::Timestamp(end)));

    finish(&h, &helper, 60, 0.0);
    shown("succeeded");
    assert!(!h.store.tokens_of(&holder).unwrap()[0].live(h.store.now()));
    let removed = std::cell::RefCell::new(Vec::new());
    let remove = |_: &str, _: &str, checkout: TicketId| -> Result<(), String> {
        removed.borrow_mut().push(checkout);
        Ok(())
    };
    assert!(sweep_slot_helpers(&h.store, &remove).is_empty());
    assert_eq!(*removed.borrow(), vec![slot_checkout(helper.id)]);

    let error = run(CHIEF).unwrap_err();
    assert!(error.contains("60 of its 50 tokens"), "{error}");
    assert_eq!(*made.borrow(), vec![slot_checkout(helper.id)]);
}

#[test]
fn the_chief_and_the_owner_run_a_job_outside_any_activation_named_as_its_caller() {
    let h = with_chief(None);
    for caller in [CHIEF, crate::store::OWNER] {
        let helper = run(&h, caller, "model-a").unwrap();
        assert_eq!((helper.parent, helper.role.as_str()), (None, caller));
        assert_eq!(
            h.store.job_caller(helper.id).unwrap().as_deref(),
            Some(caller)
        );
        assert!(helper.key.starts_with("t-0-helper-"), "{}", helper.key);
        let spec = h.jobs.started().pop().unwrap();
        assert_eq!((spec.kind, spec.token), (JobKind::Helper, None));
        let job = spec.activation.unwrap();
        // No activation, so no `YARD_ACTIVATION`; and no token, as any helper.
        assert_eq!((job.id, job.token.as_str()), (0, ""));
        // The normal job timeout stands in for the activation's limit.
        assert_eq!(
            u128::from(job.timeout_ms),
            h.config.job_timeout().as_millis()
        );
        // Its parent is no activation and no ticket's run.
        let (kind, run, parent) = h.store.job_row_place(helper.id).unwrap();
        assert_eq!((kind.as_str(), run, parent), ("helper", None, None));
    }
}

#[test]
fn a_role_that_activates_a_lane_and_a_stranger_are_refused_outside_an_activation() {
    let h = with_chief(None);
    for caller in [ROLE, "lane:t-1", "worker:box", "reviewer:x", "admin"] {
        let error = run(&h, caller, "model-a").unwrap_err();
        assert!(error.contains("is none of them"), "{caller}: {error}");
    }
    assert!(h.jobs.started().is_empty());
}

/// A role that never activates is not the chief by that: only the role
/// whose table says `chief = true` runs jobs outside an activation.
#[test]
fn a_non_activating_role_that_is_not_the_chief_is_refused() {
    let h = harness(&format!(
        "max_tokens_per_day = 100000000\n\n[roles.{CHIEF}]\nactivations = false\nchief = true\n\n\
         [roles.scout]\nactivations = false\n"
    ));
    assert!(run(&h, CHIEF, "model-a").is_ok());
    let error = run(&h, "scout", "model-a").unwrap_err();
    assert!(error.contains("is none of them"), "{error}");
    assert!(!may_run_as_caller(&h.config, "scout"));
}

/// D-1211-1, 3: the helper's safeguards hold for a caller's job too.
#[test]
fn a_callers_job_keeps_the_helper_safeguards() {
    let h = with_chief(None);
    let error = run(&h, crate::store::OWNER, "fiber/gpt").unwrap_err();
    assert!(error.contains("carries_env = false"), "{error}");
    let error = run(&h, CHIEF, "unknown-model").unwrap_err();
    assert!(error.contains("no [harness] serves"), "{error}");
    assert!(h.jobs.started().is_empty());
}

/// D-1211-1, 4: the chief's jobs count against its day cap; the owner's
/// are counted but uncapped, and a chief with no cap is uncapped too.
#[test]
fn the_chiefs_day_cap_stops_its_jobs_and_the_owners_have_none() {
    let h = with_chief(Some(50));
    let first = run(&h, CHIEF, "model-a").unwrap();
    finish(&h, &first, 60, 0.0);
    assert_eq!(h.store.activation_tokens_today(CHIEF).unwrap(), 60);
    let error = run(&h, CHIEF, "model-a").unwrap_err();
    assert!(error.contains("60 of its 50 tokens"), "{error}");
    let owner = run(&h, crate::store::OWNER, "model-a").unwrap();
    finish(&h, &owner, 1_000_000_000, 0.0);
    assert_eq!(
        h.store
            .activation_tokens_today(crate::store::OWNER)
            .unwrap(),
        1_000_000_000
    );
    run(&h, crate::store::OWNER, "model-a").unwrap();
    let uncapped = with_chief(None);
    let job = run(&uncapped, CHIEF, "model-a").unwrap();
    finish(&uncapped, &job, 1_000_000_000, 0.0);
    run(&uncapped, CHIEF, "model-a").unwrap();
}

#[test]
fn a_callers_spend_shows_under_the_caller_in_the_cost_figures() {
    let h = with_chief(None);
    let chief = run(&h, CHIEF, "model-a").unwrap();
    finish(&h, &chief, 10, 2.0);
    for _ in 0..2 {
        let owner = run(&h, crate::store::OWNER, "model-a").unwrap();
        finish(&h, &owner, 7, 0.5);
    }
    let days = h
        .store
        .cost_days(&[CHIEF, crate::store::OWNER, ROLE], 1)
        .unwrap();
    let [chief, owner, role] = days.try_into().unwrap();
    assert_eq!(
        (chief.delegated_jobs, chief.delegated_tokens, chief.cost_usd),
        (1, Some(10), Some(2.0))
    );
    assert_eq!(chief.cost_by_kind.get("helper"), Some(&2.0));
    assert_eq!(
        (owner.delegated_jobs, owner.delegated_tokens, owner.cost_usd),
        (2, Some(14), Some(1.0))
    );
    // No role's figures hold them.
    assert_eq!((role.delegated_jobs, role.cost_usd), (0, None));
    // A job that reported no usage leaves the day's tokens unknown.
    let bare = run(&h, CHIEF, "model-a").unwrap();
    h.store
        .finish_helper(
            bare.id,
            JobState::Failed,
            "",
            (None, &Usage::default()),
            None,
        )
        .unwrap();
    let [chief] = h.store.cost_days(&[CHIEF], 1).unwrap().try_into().unwrap();
    assert_eq!(
        (
            chief.delegated_jobs,
            chief.delegated_tokens,
            chief.delegated_missing
        ),
        (2, None, 1)
    );
}

/// D-1211-1, 2: only the caller, or admin, waits for or cancels its job.
#[test]
fn only_the_caller_or_admin_waits_for_or_cancels_its_job() {
    let h = with_chief(None);
    h.jobs.hold(true);
    let helper = run(&h, CHIEF, "model-a").unwrap();
    let error = wait_helper(
        &h.store,
        &h.jobs,
        helper.id,
        Some(crate::store::OWNER),
        &mut || false,
    )
    .unwrap_err();
    assert!(error.contains("not owner's"), "{error}");
    let error =
        cancel_helper(&h.store, &h.jobs, helper.id, crate::store::OWNER, false).unwrap_err();
    assert!(error.contains("only its caller or admin"), "{error}");
    assert_eq!(h.store.helper(helper.id).unwrap().state, None);
    let ended = cancel_helper(&h.store, &h.jobs, helper.id, CHIEF, false).unwrap();
    assert!(ended.cancelled());
    assert!(h.jobs.stopped().contains(&helper.key));
    let out = helper_output(&ended).unwrap();
    assert_eq!(out.notes, vec![format!("cancelled: by {CHIEF}")]);
    // Admin cancels anyone's.
    let other = run(&h, crate::store::OWNER, "model-a").unwrap();
    let ended = cancel_helper(&h.store, &h.jobs, other.id, "admin", true).unwrap();
    assert!(ended.cancelled());
}

/// Nothing ends a caller's job but its own end, its timeout or a cancel:
/// the tick records the end whether or not anyone waits, and no
/// activation's end touches it.
#[test]
fn the_tick_records_a_callers_job_that_ended_unwaited() {
    let h = with_chief(None);
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Helper,
        JobState::Succeeded,
        JobOutput::None,
        "Done.\n",
    );
    let helper = run(&h, crate::store::OWNER, "model-a").unwrap();
    // A role's activation starts and ends; the owner's job runs on.
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.store.stop_activation(id).unwrap();
    h.tick();
    assert!(h.row(id).ended_at.is_some());
    assert!(!h.jobs.stopped().contains(&helper.key));
    assert_eq!(h.store.helper(helper.id).unwrap().state, None);
    h.jobs.hold(false);
    h.tick();
    let ended = h.store.helper(helper.id).unwrap();
    assert_eq!(ended.state, Some(JobState::Succeeded));
    assert_eq!(helper_output(&ended).unwrap().text, "Done.\n");
}
