//! The next activation on a ticket: when it resumes the last session or
//! starts fresh, and what a second park's resume sends.

use super::*;

/// Drive a park activation on a fresh ticket to `end`, then start the
/// role's next activation on that ticket: both ids. The runner can
/// resume any job, so only the end decides.
fn next_after(end: EndReason) -> (Harness, i64, i64) {
    let h = harness("activation_max_minutes = 10");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let script = |state| {
        h.jobs
            .script_text(JobKind::Activation, state, JobOutput::None, "earlier words")
    };
    let again = |h: &Harness| {
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.park(t1);
        h.jobs.hold(true);
        let [next] = h.tick().try_into().unwrap();
        next
    };
    let first;
    let next;
    match end {
        EndReason::Settled => {
            h.jobs.hold(true);
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            h.store.append_event(t1, "unparked", &json!({})).unwrap();
            h.jobs.hold(false);
            h.tick();
            h.park(t1);
            h.jobs.hold(true);
            [next] = h.tick().try_into().unwrap();
        }
        EndReason::Waiting => {
            h.jobs.hold(true);
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            h.post_on(ROLE, "surveyor", t1);
            h.jobs.hold(false);
            h.tick();
            next = again(&h);
        }
        EndReason::Unsettled | EndReason::Failed => {
            script(match end {
                EndReason::Failed => JobState::Failed,
                _ => JobState::Succeeded,
            });
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            [next] = h.tick().try_into().unwrap();
        }
        EndReason::Timeout => {
            h.jobs.hold(true);
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            h.clock.advance(Duration::from_secs(10 * 60));
            [next] = h.tick().try_into().unwrap();
        }
        EndReason::Compacted => {
            script(JobState::Succeeded);
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            h.jobs.use_usage(Usage {
                compactions: Some(1),
                ..Usage::default()
            });
            [next] = h.tick().try_into().unwrap();
            h.jobs.use_usage(Usage::default());
        }
        EndReason::Stopped => {
            script(JobState::Succeeded);
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            h.store.stop_activation(first).unwrap();
            h.tick();
            next = again(&h);
        }
        EndReason::Interrupted => {
            h.jobs.script_cut(JobKind::Activation);
            h.jobs.hold(true);
            h.park(t1);
            [first] = h.tick().try_into().unwrap();
            restart_yardd(&h);
            h.jobs.hold(false);
            [next] = h.tick().try_into().unwrap();
        }
    }
    assert_eq!(h.row(first).end_reason, Some(end));
    (h, first, next)
}

#[test]
fn the_next_activation_resumes_the_session_after_waiting_settled_unsettled_interrupted_timeout_or_failed()
 {
    for end in [
        EndReason::Waiting,
        EndReason::Settled,
        EndReason::Unsettled,
        EndReason::Interrupted,
        EndReason::Timeout,
        EndReason::Failed,
    ] {
        let (h, first, next) = next_after(end);
        let [(from, _)] = h.jobs.resumed().try_into().unwrap();
        assert_eq!(Some(from.0), h.row(first).handle, "{end:?}");
        let row = h.row(next);
        assert_eq!((row.resumes, row.resumed), (Some(first), true), "{end:?}");
    }
}

#[test]
fn the_next_activation_starts_fresh_after_any_other_end() {
    for end in [EndReason::Stopped, EndReason::Compacted] {
        let (h, first, next) = next_after(end);
        assert!(h.jobs.resumed().is_empty(), "{end:?}");
        let row = h.row(next);
        assert_eq!((row.resumes, row.resumed), (Some(first), false), "{end:?}");
        let brief = h.jobs.started().last().unwrap().brief.clone();
        let text = format!("A-{first}'s final text:\nearlier words");
        assert!(brief.contains(&text), "{end:?}\n{brief}");
    }
}

/// The one restart of a `timeout` or `failed` end resumes the same
/// session with one line saying why it stopped and what settles the
/// subject; a `compacted` end's restart starts fresh (roles.md section
/// 3, How an activation ends).
#[test]
fn a_timeout_or_failed_end_restarts_by_resuming_its_session_with_one_line() {
    for (end, why) in [
        (EndReason::Timeout, "timeout after 10 minutes"),
        (EndReason::Failed, "the job failed"),
    ] {
        let (h, first, next) = next_after(end);
        let row = h.row(next);
        assert_eq!(row.retry_of, Some(first), "{end:?}");
        assert_eq!((row.resumes, row.resumed), (Some(first), true), "{end:?}");
        let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert_eq!(Some(from.0), h.row(first).handle, "{end:?}");
        let ticket = h.row(first).ticket.unwrap();
        assert_eq!(
            prompt,
            format!(
                "Owner: available. Away is not approval; anything needing the owner's yes still waits.\n\nYour last session stopped ({why}) before {ticket}'s park was unparked or \
                 answered; carry on."
            ),
            "{end:?}"
        );
    }
    let (h, first, next) = next_after(EndReason::Compacted);
    assert!(h.jobs.resumed().is_empty());
    let row = h.row(next);
    assert_eq!((row.resumes, row.resumed), (Some(first), false));
}

/// Something written while the stopped run's restart waited is shown to
/// the resumed session after the line, not lost.
#[test]
fn a_stopped_runs_restart_shows_what_was_written_after_its_cursor() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.park(t1);
    let [_] = h.tick().try_into().unwrap();
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Decision,
        ticket: Some(t1),
        reply_to: None,
        body: "marker-write-while-stopped".to_string(),
    };
    h.store.new_post(&new).unwrap();
    let [_] = h.tick().try_into().unwrap();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(
        prompt.starts_with("Your last session stopped (the job failed)"),
        "{prompt}"
    );
    assert!(prompt.contains("marker-write-while-stopped"), "{prompt}");
}

/// A ticket event newer than the session's cursor is shown after the
/// line too, though nothing was written to the store.
#[test]
fn a_failed_parks_restart_shows_an_unblock_from_another_session() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "subject", &[]).id;
    let blocker = ticket(&h.store, "dependency", &[]).id;
    h.store.block(t1, blocker).unwrap();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let other = h
        .store
        .start_activation(ROLE, Subject::parse("improve").unwrap(), "yardd")
        .unwrap();
    h.store
        .mark_running(
            other.id,
            &crate::store::Started {
                key: other.job_key(),
                ..Default::default()
            },
        )
        .unwrap();
    let other = other.id;
    h.writing(Some(other));
    h.store.unblock(t1, blocker).unwrap();
    h.writing(None);
    h.store
        .end_activation(other, Exit::Stopped, &Ended::default())
        .unwrap();
    let [_] = h.tick().try_into().unwrap();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(
        prompt.contains(&format!("unblocked from {blocker}")),
        "{prompt}"
    );
    assert!(prompt.contains("## The factory now"), "{prompt}");
    assert!(
        !prompt.contains(&format!("Blocked by: {blocker}")),
        "{prompt}"
    );
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
}

#[test]
fn a_stopped_runs_restart_shows_a_ticket_event_newer_than_its_cursor() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.park(t1);
    for _ in 0..200 {
        h.store.append_event(t1, "padding", &json!({})).unwrap();
    }
    let [_] = h.tick().try_into().unwrap();
    h.store
        .append_event(t1, "note", &json!({"text": "marker-event-while-stopped"}))
        .unwrap();
    let work = crate::store::testing::count_operation(&mut h.store);
    let [_] = h.tick().try_into().unwrap();
    assert!(work.taken().event_rows < 100, "{:?}", work.taken());
    drop(work);
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(
        prompt.starts_with("Your last session stopped (the job failed)"),
        "{prompt}"
    );
    assert!(prompt.contains("marker-event-while-stopped"), "{prompt}");
}

/// A ticketless commitment firing is its own session, so its retry is found by
/// `retry_of`: a timeout or failed end resumes the earlier job.
#[test]
fn a_timeout_or_failed_ticketless_firing_restarts_by_resuming_its_job() {
    for end in [EndReason::Timeout, EndReason::Failed] {
        let h = harness("activation_max_minutes = 10");
        h.jobs.resumable();
        match end {
            EndReason::Timeout => h.jobs.hold(true),
            _ => (0..2).for_each(|_| {
                h.jobs
                    .script(JobKind::Activation, JobState::Failed, JobOutput::None)
            }),
        }
        h.store.start_yardd_run_of("before").unwrap();
        let commitment = h
            .store
            .add_commitment(ROLE, "deploy:done", "water the plants", 30)
            .unwrap();
        h.store.start_yardd_run_of("after").unwrap();
        let [first] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).ticket, None);
        assert_eq!(h.row(first).subject, format!("due:{}", commitment.id));
        if end == EndReason::Timeout {
            h.clock.advance(Duration::from_secs(10 * 60));
        }
        let [next] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(end), "{end:?}");
        let row = h.row(next);
        assert_eq!(
            (row.retry_of, row.resumes, row.resumed),
            (Some(first), Some(first), true),
            "{end:?}"
        );
        let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
        assert_eq!(Some(from.0), h.row(first).handle, "{end:?}");
        assert!(
            prompt.starts_with("Owner: available. Away is not approval; anything needing the owner's yes still waits.\n\nYour last session stopped ("),
            "{prompt}"
        );
        assert!(
            prompt.ends_with("was done or dropped; carry on."),
            "{prompt}"
        );
    }
}

/// A restart resumed after a failed end that fails too is a failed
/// resume: it gets one fresh restart, and that one failing alerts.
#[test]
fn a_resumed_restart_of_a_failed_end_that_fails_again_alerts() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let [retry] = h.tick().try_into().unwrap();
    assert!(h.row(retry).resumed);
    let [fresh] = h.tick().try_into().unwrap();
    assert!(!h.row(fresh).resumed);
    assert!(h.alerts().is_empty());
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(retry).end_reason, Some(EndReason::Failed));
    assert_eq!(h.alerts().len(), 1);
}

#[test]
fn a_new_park_resumes_the_last_session_on_its_ticket_with_the_park_as_the_prompt() {
    let (h, _, next) = next_after(EndReason::Settled);
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    let park = h.row(next).subject;
    let seq = park.strip_prefix("park:").unwrap();
    assert!(prompt.contains(&format!("Park E-{seq}")), "{prompt}");
}

/// A resume on a second park of the same ticket sends only what the
/// session was not shown (roles.md section 10, Boundaries): the events
/// after the first activation's prompt and the new park's report, never
/// the first park, the events before it or the ticket's lead again.
#[test]
fn a_resume_on_a_second_park_sends_only_the_events_since_and_the_new_park() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let old = h
        .store
        .append_event(t1, "note", &json!({"text": "OLD-EVENT"}))
        .unwrap()
        .seq;
    h.jobs.hold(true);
    let first_park = h.park_saying(t1, "FIRST-REPORT");
    let [first] = h.tick().try_into().unwrap();
    // Written while the first activation runs: after its prompt.
    let new = h
        .store
        .append_event(t1, "note", &json!({"text": "NEW-EVENT"}))
        .unwrap()
        .seq;
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
    let session = h
        .store
        .role_session(h.row(first).session_id.unwrap())
        .unwrap();
    let shown = session.shown_event.unwrap();
    assert!(old < shown && first_park <= shown && new > shown, "{shown}");
    let second_park = h.park_saying(t1, "SECOND-REPORT");
    h.jobs.hold(true);
    let [_] = h.tick().try_into().unwrap();
    let prompt = h.jobs.resumed().last().unwrap().1.clone();
    let subject = section(&prompt, "Subject");
    assert!(subject.contains("SECOND-REPORT"), "{prompt}");
    assert!(!prompt.contains("FIRST-REPORT"), "{prompt}");
    assert!(
        subject.contains(&format!("Park E-{second_park}")),
        "{prompt}"
    );
    assert!(subject.contains(&format!("- E-{new} ")), "{prompt}");
    assert!(subject.contains("NEW-EVENT"), "{prompt}");
    assert!(subject.contains(" unparked: "), "{prompt}");
    assert!(!prompt.contains("OLD-EVENT"), "{prompt}");
    assert!(!prompt.contains(&format!("E-{first_park}")), "{prompt}");
    assert!(!prompt.contains(&format!("E-{old} ")), "{prompt}");
    // The ticket's lead and done-when list were sent with the first.
    assert!(!prompt.contains("Done when:"), "{prompt}");
    // Every event since is listed, and nothing else in the part.
    let listed = subject
        .lines()
        .filter(|line| line.starts_with("- E-"))
        .count();
    assert_eq!(listed, 2, "{prompt}");
}

/// A current park's report is sent to a session that began on a post,
/// even when its event cursor already listed that park in the first prompt.
#[test]
fn a_park_that_existed_at_the_first_post_prompt_still_gets_its_report() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    let root = h.post_on("surveyor", ROLE, t1);
    let second = h.park_saying(t1, "SECOND-REPORT");
    let [first] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).subject, format!("topic:{root}"));
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    let [park] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    assert_eq!(h.row(park).subject, format!("park:{second}"));
    // The still-current park follows the post activation and resumes it.
    let prompt = h.jobs.resumed().last().unwrap().1.clone();
    let subject = section(&prompt, "Subject");
    assert!(subject.contains(&format!("Park E-{second}")), "{prompt}");
    assert!(subject.contains("SECOND-REPORT"), "{prompt}");
}

/// A post activation shows no ticket events, so a later park resume
/// has not been shown them: it gets the whole subject part.
#[test]
fn a_park_resume_after_a_post_activation_still_sends_the_old_events() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.store
        .append_event(t1, "note", &json!({"text": "OLD-EVENT"}))
        .unwrap();
    let root = h.post_on("surveyor", ROLE, t1);
    h.jobs.hold(true);
    let [post] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(post).end_reason, Some(EndReason::Waiting));
    let prompt = h.resumed_park(t1);
    assert!(
        section(&prompt, "Subject").contains("OLD-EVENT"),
        "{prompt}"
    );
    // That prompt listed the events: the next park resume sends none of them.
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.jobs.hold(false);
    h.tick();
    let again = h.resumed_park(t1);
    assert!(!again.contains("OLD-EVENT"), "{again}");
}

/// A post subject resumed in the ticket's session is its post, not the
/// earlier activations' final text the session holds already.
#[test]
fn a_post_resumed_in_a_ticket_session_leaves_out_the_earlier_final_text() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let first = h.post_on("surveyor", ROLE, t1);
    h.post_on("surveyor", ROLE, t1);
    h.jobs.hold(true);
    let [a] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(first));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(a).end_reason, Some(EndReason::Waiting));
    let prompt = h.jobs.resumed().last().unwrap().1.clone();
    let subject = section(&prompt, "Subject");
    assert!(subject.contains("about the ticket"), "{prompt}");
    assert!(!subject.contains("final text"), "{prompt}");
    assert!(!subject.contains("Earlier activations"), "{prompt}");
}

#[test]
fn a_park_activation_that_opened_a_topic_is_resumed_by_the_reply() {
    let h = harness("");
    h.jobs.resumable();
    h.jobs.hold(true);
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let root = h.post_on(ROLE, "surveyor", t1);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    let reply = h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.row(next).subject, format!("topic:{root}"));
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(prompt.contains(&format!("P-{reply}")), "{prompt}");
    assert_eq!(h.row(next).resumes, Some(first));
}

/// A park activation on `t1` that opened a topic to `surveyor` and
/// ended `waiting` with `text` as its final text: the topic's root.
fn waiting_on_surveyor(h: &Harness, t1: TicketId, text: &str) -> (i64, i64) {
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        text,
    );
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let root = h.post_on(ROLE, "surveyor", t1);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    (first, root)
}

#[test]
fn a_park_hand_off_whose_session_cannot_be_resumed_starts_fresh_with_the_park_activations_text() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let (first, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    assert!(h.jobs.resumed().is_empty());
    assert_eq!(h.row(next).subject, format!("topic:{root}"));
    let brief = h.jobs.started().last().unwrap().brief.clone();
    let text = format!("A-{first}'s final text:\nasked surveyor about scope");
    assert!(brief.contains(&text), "{brief}");
}

#[test]
fn a_resume_that_fails_after_it_launched_restarts_fresh_with_the_session_it_tried_to_resume() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let (first, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Failed,
        JobOutput::None,
        "no such session",
    );
    let [resumed] = h.tick().try_into().unwrap();
    assert_eq!(h.row(resumed).resumes, Some(first));
    assert_eq!(h.jobs.resumed().len(), 1);
    let [restart] = h.tick().try_into().unwrap();
    assert_eq!(h.row(resumed).end_reason, Some(EndReason::Failed));
    assert_eq!(h.row(restart).retry_of, Some(resumed));
    assert!(!h.row(restart).resumed);
    assert_eq!(h.jobs.resumed().len(), 1);
    let brief = h.jobs.started().last().unwrap().brief.clone();
    let text = format!("A-{first}'s final text, which A-{resumed} tried to resume:\nasked");
    assert!(brief.contains(&text), "{brief}");
}

/// A runner that could not be reached is no failed resume: the restart still
/// resumes the subject's session (roles.md section 7).
#[test]
fn a_runner_back_after_a_failed_start_still_resumes_the_session() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let (_, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.unreachable(true);
    assert!(h.tick().is_empty());
    assert!(h.jobs.resumed().is_empty());
    h.jobs.unreachable(false);
    let [restart] = h.tick().try_into().unwrap();
    assert!(h.row(restart).resumed, "{:?}", h.rows());
    assert_eq!(h.jobs.resumed().len(), 1);
}

#[test]
fn a_failed_resume_does_not_use_up_the_fresh_starts_retry() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let (first, root) = waiting_on_surveyor(&h, t1, "asked surveyor about scope");
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    for _ in 0..3 {
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    }
    let [resumed] = h.tick().try_into().unwrap();
    let [fresh] = h.tick().try_into().unwrap();
    assert_eq!(h.row(resumed).resumes, Some(first));
    assert_eq!(h.row(fresh).retry_of, Some(resumed));
    // The fresh start fails too: it is restarted once, as any first
    // failure is, and the owner hears of nothing yet.
    let [again] = h.tick().try_into().unwrap();
    assert_eq!(h.row(again).retry_of, Some(fresh));
    assert!(h.alerts().is_empty());
    assert!(h.tick().is_empty());
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{again}")) && alert.contains("twice"));
}

#[test]
fn a_resume_prompt_over_its_budget_keeps_the_first_and_the_newest_post_and_counts_the_rest() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(60));
    let big = |n: usize| NewPost {
        sender: "surveyor".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: format!("reply {n}\n{}", "x".repeat(6_000)),
    };
    let ids: Vec<i64> = (0..9)
        .map(|n| {
            let tags = [ROLE.to_string()];
            let post = h.store.new_post_with(&big(n), &tags, (None, None), None);
            post.unwrap().id
        })
        .collect();
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    // The heads and notices only: the bodies are long.
    let digest: Vec<&str> = prompt
        .lines()
        .filter(|line| line.starts_with("### P-") || line.contains("left out"))
        .collect();
    let shown = crate::brief::shown_posts(&prompt);
    // The root was in the first brief: what is new starts after it.
    assert!(!shown.contains(&root), "{digest:?}");
    // Addressed to the role: each whole, none cut or left out, whatever
    // the subject budget (section 10; F-1510).
    assert_eq!(shown, ids, "{digest:?}");
    let line = format!("new posts left out; `yard read --topic {root}`");
    assert!(!prompt.contains(&line), "{digest:?}");
}
