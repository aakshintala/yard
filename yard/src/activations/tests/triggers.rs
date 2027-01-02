//! What wakes a role: the daily improve run, parks, wake_on matches, new
//! tickets, commitments and their fires, and events that came while it ran.

use super::*;

/// Roles ticket R8: when the day turns the role's self-improvement run
/// starts on its own brief, and settles only by posting its report.
#[test]
fn the_improve_run_starts_each_day_and_settles_by_its_report() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.tick();
    assert!(h.row(first).end_reason.is_some());
    h.jobs.hold(true);
    h.clock.advance(DAY);
    let [run] = h.tick().try_into().unwrap();
    let row = h.row(run);
    assert_eq!(row.subject, "improve");
    let brief = h.jobs.started().last().unwrap().brief.clone();
    assert!(
        brief.starts_with("<yard-fixed>\n## How a self-improvement run works"),
        "{brief}"
    );
    assert!(
        brief.contains("## The last run's report\n\nNo earlier report."),
        "{brief}"
    );
    assert_eq!(row.brief_bytes, Some(brief.len() as i64));
    // A clean exit with no report is unsettled, and its session is
    // resumed once with one line (D-1074-1).
    h.jobs.resumable();
    h.jobs.hold(false);
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.row(run).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(next).retry_of, Some(run));
    assert!(h.row(next).resumed);
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert_eq!(
        prompt,
        "Owner: available. Away is not approval; anything needing the owner's yes still waits.\n\nYour improve report is not written yet: write it with the command your brief \
         names, or post why you can't."
    );
    // The restart posts its report, and settles.
    let report = NewPost {
        sender: ROLE.to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Wrote nothing.".to_string(),
    };
    // Stamped with the activation, as a post its token writes is.
    let id = h.store.new_post(&report).unwrap().id;
    crate::store::testing::execute(
        &h.store,
        "UPDATE posts SET activation = ?1 WHERE id = ?2",
        [next, id],
    );
    h.tick();
    assert_eq!(h.row(next).end_reason, Some(EndReason::Settled));
}

/// A run that posts its report and then fails is `failed`, and so is
/// not the last run: the next period does not start after it.
#[test]
fn an_improve_run_that_reports_and_then_fails_ends_failed() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.clock.advance(DAY);
    let [run] = h.tick().try_into().unwrap();
    assert_eq!(h.row(run).subject, "improve");
    let report = NewPost {
        sender: ROLE.to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Half done.".to_string(),
    };
    let id = h.store.new_post(&report).unwrap().id;
    crate::store::testing::execute(
        &h.store,
        "UPDATE posts SET activation = ?1 WHERE id = ?2",
        [run, id],
    );
    h.tick();
    assert_eq!(h.row(run).end_reason, Some(EndReason::Failed));
    assert!(h.store.improve_period(ROLE).unwrap().report.is_none());
}

#[test]
fn a_park_starts_one_activation_and_a_reply_in_its_topic_starts_no_second() {
    let h = harness("");
    h.jobs.hold(true);
    let t1 = ticket(&h.store, "one", &[]).id;
    let seq = h.park(t1);
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("park:{seq}"));
    h.tick();
    let topic = h.store.old_park_root(t1).unwrap();
    h.post("owner", "", PostKind::Post, Some(topic));
    h.post(ROLE, "", PostKind::Post, Some(topic));
    let [row] = h.rows().try_into().unwrap();
    assert!(waits_to_be_sent(&h.store, &row), "{row:?}");
    // It ends unsettled with the park still there: one restart.
    h.jobs.hold(false);
    let [restart] = h.tick().try_into().unwrap();
    assert_eq!(h.row(restart).subject, format!("park:{seq}"));
}

#[test]
fn a_wake_on_match_settles_on_a_clean_exit_and_retries_a_crash_once() {
    let h = harness("wake_on = [\"ticket:*:merged\"]");
    let t1 = ticket(&h.store, "one", &[]).id;
    let merged = h
        .store
        .append_event(t1, "merge.done", &json!({}))
        .unwrap()
        .seq;
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(
        (row.subject, row.ticket),
        (format!("due:E-{merged}"), Some(t1))
    );
    h.tick();
    h.tick();
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
    let t2 = ticket(&h.store, "two", &[]).id;
    h.store.append_event(t2, "merge.done", &json!({})).unwrap();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [crashed] = h.tick().try_into().unwrap();
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(crashed).end_reason, Some(EndReason::Unsettled));
    h.tick();
    assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.alerts().len(), 1);
}

#[test]
fn a_new_ticket_wakes_a_role_with_ticket_new() {
    let h = harness("wake_on = [\"ticket:*:new\"]");
    let t1 = ticket(&h.store, "one", &[]).id;
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("due:t-{}", t1.0));
    let [id] = h.tick().try_into().unwrap();
    assert!(h.jobs.started()[0].brief.contains("What woke you"));
    assert_eq!(id, row.id);
}

#[test]
fn a_fired_commitment_starts_a_due_activation() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let commitment = h
        .store
        .add_commitment(
            ROLE,
            &format!("ticket:{t1}:merged"),
            "file the follow-up",
            30,
        )
        .unwrap();
    h.store.append_event(t1, "merge.done", &json!({})).unwrap();
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(
        (row.subject, row.ticket),
        (format!("due:{}", commitment.id), Some(t1))
    );
    h.tick();
    h.store
        .close_commitment(
            commitment.id,
            crate::store::CommitmentState::Done,
            Some("filed"),
        )
        .unwrap();
    h.tick();
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
}

/// A fire of a repeating commitment settles on a clean exit, fails on a
/// failed job, leaves the commitment open, and its tokens add up.
#[test]
fn a_repeating_fire_settles_on_a_clean_exit_and_counts_its_tokens() {
    let h = harness("");
    h.jobs.use_usage(crate::ports::job_runner::Usage {
        input_tokens: Some(10),
        output_tokens: Some(2),
        cache_read_tokens: Some(100),
        cache_write_tokens: Some(20),
        ..Default::default()
    });
    let commitment = h
        .store
        .add_repeating_commitment(ROLE, "ticket:*:merged", "read the diff", 30, Some(1))
        .unwrap();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.store.append_event(t1, "merge.done", &json!({})).unwrap();
    let [first] = h.tick().try_into().unwrap();
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
    assert!(h.row(first).subject.starts_with("due:F-"));

    let t2 = ticket(&h.store, "two", &[]).id;
    h.store.append_event(t2, "merge.done", &json!({})).unwrap();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    let [second] = h.tick().try_into().unwrap();
    h.tick();
    assert_eq!(h.row(second).end_reason, Some(EndReason::Failed));

    let open = h.store.commitment(commitment.id).unwrap();
    assert_eq!(open.state, crate::store::CommitmentState::Open);
    assert_eq!(open.fires, 2);
    assert_eq!(h.store.commitment_tokens(&open).unwrap(), 2 * 132);
}

/// Two matches of one repeating trigger before the role starts are two
/// activations: each keeps its ticket and its match, and a brief asks for
/// no `done`, which is refused for a repeating commitment.
#[test]
fn two_matches_of_a_repeating_trigger_before_it_starts_are_two_activations() {
    let h = harness("");
    h.jobs.use_usage(crate::ports::job_runner::Usage {
        input_tokens: Some(10),
        output_tokens: Some(2),
        cache_read_tokens: Some(100),
        cache_write_tokens: Some(20),
        ..Default::default()
    });
    let commitment = h
        .store
        .add_repeating_commitment(ROLE, "ticket:*:new", "read the ticket", 30, Some(1))
        .unwrap();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    let [first, second]: [_; 2] = h.rows().try_into().unwrap();
    assert_ne!(first.subject, second.subject);
    assert_eq!((first.ticket, second.ticket), (Some(t1), Some(t2)));
    h.tick();
    h.tick();
    let started = h.jobs.started();
    assert_eq!(started.len(), 2);
    for (job, ticket) in started.iter().zip([t1, t2]) {
        assert!(
            job.brief.contains(&format!("new ticket: {ticket}")),
            "{}",
            job.brief
        );
        assert!(
            !job.brief
                .contains(&format!("yard commitment done C-{}", commitment.id))
        );
        assert!(job.brief.contains("`yard commitment done` is refused"));
    }
    let open = h.store.commitment(commitment.id).unwrap();
    assert_eq!(h.store.commitment_tokens(&open).unwrap(), 2 * 132);
}

/// An `every:` fire has no match; its brief also asks for no `done`.
#[test]
fn an_every_fire_brief_does_not_ask_for_done() {
    let h = harness("");
    let commitment = h
        .store
        .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
        .unwrap();
    h.clock.advance(Duration::from_secs(3_600));
    h.store.fire_due().unwrap();
    h.clock.advance(Duration::from_secs(600));
    h.tick();
    let brief = &h.jobs.started()[0].brief;
    assert!(!brief.contains(&format!("yard commitment done C-{}", commitment.id)));
    assert!(
        brief.contains("`yard commitment done` is refused"),
        "{brief}"
    );
}

#[test]
fn a_spend_stop_starts_a_park_activation_its_taker_settles_by_unparking() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let stop = h
        .store
        .append_event(t1, "spend.stopped", &json!({"median_tokens": 100}))
        .unwrap()
        .seq;
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("park:{stop}"));
    let [id] = h.tick().try_into().unwrap();
    assert!(
        h.jobs.started()[0]
            .brief
            .contains(&format!("Park E-{stop}"))
    );
    // A reply in its park topic is an event on the same subject.
    let topic = h.store.old_park_root(t1).unwrap();
    h.post("owner", "", PostKind::Post, Some(topic));
    assert_eq!(h.rows().len(), 1);
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
}

#[test]
fn an_event_that_came_while_it_ran_starts_another_though_it_settled() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.post("surveyor", "", PostKind::Post, Some(root));
    assert!(waits_to_be_sent(&h.store, &h.row(id)));
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    let [_, next] = h.rows().try_into().unwrap();
    assert_eq!(
        (next.subject, next.retry_of),
        (format!("topic:{root}"), None)
    );
}

#[test]
fn an_event_after_a_stop_was_requested_starts_a_fresh_activation() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    // Before the stop: dropped with the activation. After it: kept.
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.store.stop_activation(id).unwrap();
    assert!(!h.row(id).again);
    h.post("surveyor", "", PostKind::Post, Some(root));
    let [fresh] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    let fresh = h.row(fresh);
    assert_eq!(
        (fresh.subject, fresh.retry_of),
        (format!("topic:{root}"), None)
    );
    assert!(h.alerts().is_empty());
    // One event before the stop alone starts nothing.
    h.store.stop_activation(fresh.id).unwrap();
    h.tick();
    assert_eq!(h.rows().len(), 2);
}

#[test]
fn an_event_during_a_restart_that_ends_unsettled_still_starts_a_follow_up() {
    let h = harness("");
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.jobs.hold(false);
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(retry).retry_of, Some(first));
    h.jobs.hold(true);
    h.post("surveyor", "", PostKind::Post, Some(root));
    assert!(waits_to_be_sent(&h.store, &h.row(retry)));
    h.jobs.hold(false);
    let [follow_up] = h.tick().try_into().unwrap();
    assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.alerts().len(), 1);
    let follow_up = h.row(follow_up);
    assert_eq!(
        (follow_up.subject, follow_up.retry_of),
        (format!("topic:{root}"), None)
    );
}
