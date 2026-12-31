//! Starting activations: the subjects that start one, what a brief records,
//! the stable part, parallel limits and the start's key and token.

use super::*;

#[test]
fn a_saved_machine_is_not_replaced_by_a_reloaded_service_host() {
    let mut h = harness("");
    h.post("owner", ROLE, PostKind::Post, None);
    let [queued] = h.rows().try_into().unwrap();
    h.config.service.host = "different-machine".to_string();
    assert!(h.tick().is_empty());
    assert!(
        h.jobs.started().is_empty(),
        "must not launch on a fallback machine"
    );
    assert_eq!(h.row(queued.id).state, ActivationState::Queued);
    assert_eq!(h.rows().len(), 1, "waiting must not create a failed retry");
    assert_eq!(
        h.store.activation_placement(queued.id).unwrap().host,
        "lane-host"
    );
    h.config.service.host = "lane-host".to_string();
    assert_eq!(h.tick(), vec![queued.id]);
}

#[test]
fn a_running_job_is_observed_after_the_service_host_changes() {
    let mut h = harness("");
    let root = h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let route = h.store.role_route(id).unwrap().unwrap();
    h.config.service.host = "different-machine".to_string();
    h.post(ROLE, "", PostKind::Post, Some(root));
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    assert_eq!(h.store.role_route(id).unwrap(), Some(route));
    assert_eq!(h.jobs.started().len(), 1);
}

#[test]
fn a_running_job_is_observed_after_its_account_or_runner_changes() {
    for change_runner in [false, true] {
        let mut h = harness("");
        let root = h.post("owner", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        let route = h.store.role_route(id).unwrap().unwrap();
        let role = h.config.roles.as_mut().unwrap().get_mut(ROLE).unwrap();
        role.account = Some("another-role-account".into());
        if change_runner {
            role.runner = Some(h._dir.path().join("changed-runner.sock"));
            h.store.stop_activation(id).unwrap();
        } else {
            h.post(ROLE, "", PostKind::Post, Some(root));
        }
        assert!(h.tick().is_empty());
        assert_eq!(h.row(id).state, ActivationState::Ended);
        assert_eq!(
            h.row(id).end_reason,
            Some(if change_runner {
                EndReason::Stopped
            } else {
                EndReason::Settled
            })
        );
        assert_eq!(h.store.role_route(id).unwrap(), Some(route));
        assert_eq!(h.jobs.started().len(), 1);
    }
}

#[test]
fn a_waiting_machine_does_not_reserve_local_parallel_or_ticket_capacity() {
    for parallel in [1, 2] {
        let mut h = harness(&format!("max_parallel = {parallel}"));
        let ticket = ticket(&h.store, "placement", &[]).id;
        h.post_on("owner", ROLE, ticket);
        let [waiting] = h.rows().try_into().unwrap();
        h.config.service.host = "new-local".into();
        h.store.set_routing(h.config.park_routing()).unwrap();
        h.post_on("owner", ROLE, ticket);
        let local = h
            .rows()
            .into_iter()
            .find(|row| row.id != waiting.id)
            .unwrap();
        h.jobs.hold(true);
        assert_eq!(h.tick(), vec![local.id], "max_parallel = {parallel}");
        assert_eq!(h.row(waiting.id).state, ActivationState::Queued);
        assert_eq!(h.row(local.id).state, ActivationState::Running);
        assert_eq!(h.jobs.started().len(), 1);
    }
}

#[test]
fn a_triage_note_from_the_owner_starts_the_role_on_the_triage_brief() {
    let h = harness("");
    let note = h.store.joined(|| {
        let id = h.post("owner", ROLE, PostKind::Post, None);
        h.store.mark_triage(id).map(|()| id)
    });
    let note = note.unwrap();
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("post:{note}"));
    assert_eq!(h.tick(), vec![row.id]);
    let [spec] = h.jobs.started().try_into().unwrap();
    for said in [
        "### Triage",
        "Do not answer for them.",
        // The role's own charter line, read from its file.
        "- flywheel: Land tickets.",
        &format!("Triage the owner's new thread P-{note}"),
    ] {
        assert!(spec.brief.contains(said), "{said}\n{}", spec.brief);
    }
}

#[test]
fn a_topic_opened_to_the_role_starts_one_its_reply_and_close_settle() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(
        (row.subject.as_str(), row.state),
        (format!("topic:{root}").as_str(), ActivationState::Queued)
    );
    assert_eq!(h.tick(), vec![row.id]);
    let [spec] = h.jobs.started().try_into().unwrap();
    assert_eq!(spec.kind, JobKind::Activation);
    let job = spec.activation.unwrap();
    assert_eq!((job.id, job.model.as_str()), (row.id, "model-a:medium"));
    assert!(spec.brief.contains(&format!("Settle topic P-{root}")));
    let running = h.row(row.id);
    assert_eq!(running.state, ActivationState::Running);
    assert_eq!(running.key.as_deref(), Some(row.job_key().as_str()));
    // The job's session replies and closes the topic.
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
    assert!(h.tick().is_empty());
    let ended = h.row(row.id);
    assert_eq!(ended.end_reason, Some(EndReason::Settled));
    assert_eq!(h.rows().len(), 1, "a settled activation starts nothing");
}

#[test]
fn an_owners_note_starts_a_post_activation_its_reply_settles() {
    let h = harness("");
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(row.subject, format!("post:{note}"));
    assert!(row.uncapped);
    h.tick();
    h.post(ROLE, "", PostKind::Post, Some(note));
    h.tick();
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
    assert_eq!(h.rows().len(), 1);
}

#[test]
fn an_old_reply_does_not_settle_a_new_failed_owner_request() {
    for sender in ["surveyor", ROLE] {
        let h = harness("");
        let root = h.post("owner", ROLE, PostKind::Post, None);
        h.tick();
        let old = h.post(ROLE, "", PostKind::Post, Some(root));
        h.tick();
        // Keep the completed first run identical; vary only the old reply's sender.
        crate::store::testing::execute(
            &h.store,
            "UPDATE posts SET sender = ?1 WHERE id = ?2",
            rusqlite::params![sender, old],
        );
        h.clock.advance(Duration::from_secs(1));
        h.post("owner", ROLE, PostKind::Post, Some(root));
        let [run] = h.tick().try_into().unwrap();
        assert!(h.store.topic(root).unwrap().open);
        assert_eq!(h.row(run).subject, format!("topic:{root}"));
        assert_eq!(h.row(run).retry_of, None);
        h.store
            .end_activation(
                run,
                crate::store::Exit::Job { succeeded: false },
                &crate::store::Ended::default(),
            )
            .unwrap();
        assert_eq!(h.row(run).end_reason, Some(EndReason::Failed));
        let retries: Vec<_> = h
            .rows()
            .into_iter()
            .filter(|row| row.retry_of == Some(run))
            .collect();
        assert_eq!(
            retries.len(),
            1,
            "old sender {sender}: a new unanswered request needs its retry"
        );
    }
}

#[test]
fn a_brief_records_the_roles_first_pick_up_of_the_posts_it_shows() {
    let h = harness("");
    let note = h.post("owner", ROLE, PostKind::Post, None);
    h.tick();
    let [spec] = h.jobs.started().try_into().unwrap();
    assert!(spec.brief.contains(&format!("### P-{note} ")));
    let first = h.store.pickups_in(note).unwrap();
    assert_eq!(
        first[&note],
        [crate::store::Pickup {
            role: ROLE.to_string(),
            at: crate::types::Timestamp(1_000)
        }]
    );
    // A later pick-up of the same post changes nothing.
    h.clock.advance(Duration::from_secs(60));
    h.store.pick_up(ROLE, &[note]).unwrap();
    assert_eq!(h.store.pickups_in(note).unwrap(), first);
}

#[test]
fn starting_records_the_brief_and_marks_its_lessons_applied() {
    let h = harness("");
    let evidence = h.post("owner", "surveyor", PostKind::Post, None);
    let new = NewLesson {
        role: ROLE.to_string(),
        kind: LessonKind::Fact,
        scopes: vec!["always".to_string()],
        evidence: format!("P-{evidence}"),
        text: "quote every URL in zsh".to_string(),
        replaces: None,
    };
    let lesson = h.store.add_lesson(&new, 8000).unwrap().id;
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let row = h.row(id);
    assert_eq!(row.lessons_applied, vec![lesson]);
    let lesson = h.store.lesson(lesson).unwrap();
    assert_eq!(lesson.last_applied_activation, Some(id));
    assert_eq!(lesson.last_applied_at, row.started_at);
    assert!(row.brief_bytes.unwrap() > row.stable_bytes.unwrap());
    assert_eq!(row.stable_hash.as_ref().map(String::len), Some(64));
}

#[test]
fn two_activations_on_different_subjects_share_the_stable_part() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.post("owner", ROLE, PostKind::Post, None);
    let [one, two] = h.tick().try_into().unwrap();
    let (one, two) = (h.row(one), h.row(two));
    assert_ne!(one.subject, two.subject);
    assert_eq!(one.stable_bytes, two.stable_bytes);
    assert_eq!(one.stable_hash, two.stable_hash);
}

#[test]
fn only_the_current_park_on_each_ticket_starts_and_two_tickets_run_together() {
    let h = harness("");
    let (t1, t2) = (
        ticket(&h.store, "one", &[]).id,
        ticket(&h.store, "two", &[]).id,
    );
    h.park(t1);
    h.store.append_event(t1, "unparked", &json!({})).unwrap();
    h.park(t1);
    h.park(t2);
    let [a, b, c] = h.rows().try_into().unwrap();
    assert_eq!(
        (a.ticket, b.ticket, c.ticket),
        (Some(t1), Some(t1), Some(t2))
    );
    assert_eq!(h.tick(), vec![b.id, c.id]);
    assert_eq!(h.row(a.id).state, ActivationState::Ended);
    assert_eq!(h.row(a.id).end_reason, Some(EndReason::Settled));
    assert_eq!(h.row(a.id).started_at, None, "a released park never starts");
    assert_eq!(h.row(b.id).state, ActivationState::Running);
    // Both current parks remain open, so only those two may restart.
    let next = h.tick();
    assert_eq!(next.len(), 2);
    assert_eq!(h.row(next[0]).retry_of, Some(b.id));
    assert_eq!(h.row(next[1]).retry_of, Some(c.id));
}

#[test]
fn max_parallel_holds_the_rest_queued() {
    let h = harness("max_parallel = 1");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.post("switchyard", ROLE, PostKind::Post, None);
    assert_eq!(h.tick().len(), 1);
    assert!(h.tick().is_empty());
    h.jobs.hold(false);
    assert_eq!(h.tick().len(), 1);
}

#[test]
fn an_unsettled_end_starts_once_more_then_alerts_the_owner() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    // The job exits without posting: the role still owes.
    let [second] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
    assert_eq!(h.row(second).retry_of, Some(first));
    assert!(h.tick().is_empty());
    assert_eq!(h.row(second).end_reason, Some(EndReason::Unsettled));
    let [alert] = h.alerts().try_into().unwrap();
    assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
    assert!(h.tick().is_empty());
    assert_eq!(h.rows().len(), 2);
}

#[test]
fn an_activation_key_is_one_a_worker_takes_and_names_its_kind() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [row] = h.rows().try_into().unwrap();
    let key = row.job_key();
    assert_eq!(crate::worker::key_ticket(&key), Some("t-0"));
    assert_eq!(crate::worker::key_kind(&key), Some(JobKind::Activation));
    h.tick();
    assert_eq!(h.jobs.started()[0].ticket, TicketId(0));
}

#[test]
fn an_activation_gets_a_role_token_that_works_only_while_it_runs() {
    let h = harness("");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let token = h.jobs.started()[0].activation.clone().unwrap().token;
    let hash = crate::service::actor::hash(&token);
    let row = h.store.token_by_hash(&hash).unwrap().unwrap();
    assert_eq!(row.identity, format!("role:{ROLE}"));
    assert_eq!(row.activation_id, Some(id));
    assert!(h.store.token_used(row.id, "test").unwrap());
    h.store.stop_activation(id).unwrap();
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    assert!(!h.store.token_used(row.id, "test").unwrap());
    let row = h.store.token_by_hash(&hash).unwrap().unwrap();
    assert!(row.revoked_at.is_some());
}

#[test]
fn a_start_whose_reply_was_lost_is_found_by_its_key_and_not_started_twice() {
    let h = harness("");
    h.jobs.hold(true);
    h.jobs.fail_next_start(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty(), "the start reported an error");
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(h.row(row.id).state, ActivationState::Running);
    assert_eq!(h.jobs.started().len(), 1, "the job launched");
    h.jobs.drop_host_after_waits(0);
    h.tick();
    assert_eq!(h.row(row.id).state, ActivationState::Running);
    assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
    assert!(h.jobs.stopped().is_empty());
    h.tick();
    assert_eq!(h.row(row.id).state, ActivationState::Running);
    assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
    assert!(h.jobs.stopped().is_empty());
    h.jobs.hold(false);
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.store.resolve_topic(root, "yardd", Some("done")).unwrap();
    h.tick();
    assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
    let log = h.row(row.id).log.unwrap();
    assert!(!log.contains("activation-start-errors"), "{log}");
    assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
}

#[test]
fn a_stop_without_termination_acknowledgement_stays_pending_until_recovery() {
    let h = harness("");
    h.jobs.hold(true);
    h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.store.stop_activation(id).unwrap();
    h.jobs.fail_next_stop();
    h.tick();
    let pending = h.row(id);
    assert_eq!(pending.state, ActivationState::Running);
    assert!(pending.stop_requested_at.is_some());
    assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
    assert_eq!((h.rows().len(), h.jobs.started().len()), (1, 1));
}

#[test]
fn a_start_that_launched_nothing_stops_its_key_before_it_ends_failed_and_restarts() {
    let h = harness("");
    h.jobs.fail_next_start(false);
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let [row] = h.rows().try_into().unwrap();
    assert_eq!(h.row(row.id).state, ActivationState::Running);
    assert!(h.jobs.stopped().is_empty());
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.jobs.stopped(), vec![row.job_key()]);
    let ended = h.row(row.id);
    assert_eq!(ended.end_reason, Some(EndReason::Failed));
    let text = std::fs::read_to_string(ended.log.expect("the startup error is kept")).unwrap();
    assert!(text.contains("the worker dropped"), "{text}");
    assert_eq!(h.row(retry).retry_of, Some(row.id));
}

#[test]
fn a_start_that_cannot_build_its_brief_keeps_the_error_in_its_log() {
    let h = harness("");
    let charter = h.config.role(ROLE).charter.unwrap();
    std::fs::remove_file(&charter).unwrap();
    h.post("surveyor", ROLE, PostKind::Post, None);
    assert!(h.tick().is_empty());
    let ended = h.rows().remove(0);
    assert_eq!(ended.end_reason, Some(EndReason::Failed));
    assert!(h.jobs.started().is_empty());
    let text = std::fs::read_to_string(ended.log.expect("the startup error is kept")).unwrap();
    assert!(text.contains("charter.md"), "{text}");
}

#[test]
fn a_repeated_park_of_one_reason_finds_the_topic_the_first_opened() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let topic = h.store.old_park_root(t1).unwrap();
    h.clock.advance(Duration::from_secs(60));
    let second = h.park(t1);
    assert_eq!(h.store.parks().unwrap().len(), 1, "the topic is kept");
    let event = h
        .store
        .events(t1)
        .unwrap()
        .into_iter()
        .find(|event| event.seq == second)
        .unwrap();
    assert_eq!(h.store.park_topic(&event).unwrap(), Some(topic));
    // A reason that differs opens a new topic, and the first's event
    // still finds the first.
    h.clock.advance(Duration::from_secs(60));
    let payload = json!({"step": "build", "reason": "ci_failed"});
    let third = h.store.append_event(t1, "parked", &payload).unwrap();
    let newest = h.store.old_park_root(t1).unwrap();
    assert_ne!(newest, topic);
    assert_eq!(h.store.park_topic(&third).unwrap(), Some(newest));
}

#[test]
fn a_note_tagging_another_role_starts_it_too_and_the_addressee_only_once() {
    let other_dir = crate::testing::TempDir::new("activation-charter", "other");
    let other = other_dir.join("charter.md");
    let text = format!(
        "# Switchyard\n\nLand tickets.\n{}",
        crate::config::testing::MAY_DECIDE
    );
    std::fs::write(&other, text).unwrap();
    let h = build(&format!(
        "max_tokens_per_day = 100\n[roles.switchyard]\ncharter = {:?}\n\
         model = {{ model = \"model-b\", family = \"family-b\" }}\n",
        other.display().to_string()
    ));
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "both of you".to_string(),
    };
    let note = h
        .store
        .new_post_tagged(&new, &["switchyard".to_string()])
        .unwrap()
        .id;
    let rows: Vec<(String, String)> = h
        .rows()
        .into_iter()
        .map(|row| (row.role, row.subject))
        .collect();
    assert_eq!(
        rows,
        vec![
            (ROLE.to_string(), format!("post:{note}")),
            ("switchyard".to_string(), format!("topic:{note}")),
        ]
    );
}

/// A role with an account of its own (roles.md section 7): its session's
/// token is good from that account alone.
#[test]
fn a_session_in_its_roles_account_gets_a_token_bound_to_it() {
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    let account = crate::accounts::user_name(uid).unwrap();
    for (role, bound) in [
        (String::new(), None),
        (format!("account = {account:?}\n"), Some(uid)),
    ] {
        let h = harness(&role);
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Post, None);
        assert_eq!(h.tick().len(), 1);
        let [spec] = h.jobs.started().try_into().unwrap();
        let hash = crate::service::actor::hash(&spec.activation.unwrap().token);
        let token = h.store.token_by_hash(&hash).unwrap().unwrap();
        assert_eq!(token.bind_uid, bound, "{role}");
    }
}

#[test]
fn a_start_fails_on_an_unknown_account_or_an_unreachable_runner() {
    for (role, gone, said) in [
        ("account = \"no-such-user-here\"\n", false, "no such user"),
        ("", true, "cannot be reached"),
    ] {
        let h = harness(role);
        h.jobs.unreachable(gone);
        h.post("surveyor", ROLE, PostKind::Post, None);
        assert!(h.tick().is_empty());
        let row = h.rows().remove(0);
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Failed), "{said}");
        let log = std::fs::read_to_string(h.row(row.id).log.unwrap()).unwrap();
        assert!(log.contains(said), "{log}");
        assert!(h.jobs.started().is_empty());
    }
}
