//! The cost report by owner thread (roles.md section 6; t-1900).

use super::*;

/// End run `id` settled, its job reporting `cost` as its session's so far.
fn cost(h: &Harness, id: i64, cost: f64) {
    h.store
        .declare_activation_end(id, &Declare::Settled, "Nothing owed.")
        .unwrap();
    let ended = Ended {
        cost_usd: Some(cost),
        cost_per_session: Some(true),
        ..Ended::default()
    };
    let exit = Exit::Job { succeeded: true };
    h.store.end_activation(id, exit, &ended).unwrap();
}

fn today(h: &Harness) -> String {
    h.store.today().date()
}

fn report(h: &Harness, days: u32) -> crate::store::ThreadCosts {
    let from = h.store.last_days(days).unwrap().pop().unwrap();
    h.store.thread_costs(ROLE, &from, &today(h)).unwrap()
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

fn by_root(report: &crate::store::ThreadCosts) -> Vec<(i64, usize, f64)> {
    let rows = report.rows.iter();
    rows.map(|r| (r.root, r.runs, r.cost_usd)).collect()
}

#[test]
fn old_direct_runs_split_by_thread_and_sum_to_the_roles_total() {
    let h = harness("");
    h.jobs.hold(true);
    let first = h.post(OWNER, ROLE, PostKind::Post, None);
    let [run] = h.tick().try_into().unwrap();
    cost(&h, run, 1.0);
    let second = h.post(OWNER, ROLE, PostKind::Post, None);
    let [next] = h.tick().try_into().unwrap();
    // Both later runs resume the one old session: each adds what it grew by.
    crate::store::testing::set_resumed(&h.store, next, run);
    cost(&h, next, 3.0);
    // One more run, given both messages as the owner's own.
    h.post(OWNER, ROLE, PostKind::Post, Some(first));
    let [both] = h.tick().try_into().unwrap();
    let session = h.row(both).session_id.unwrap();
    let posts = [(first, 1), (second, 1)];
    h.store
        .record_post_deliveries(session, &posts, false)
        .unwrap();
    h.store
        .record_owner_messages(session, both, &[first, second])
        .unwrap();
    crate::store::testing::set_resumed(&h.store, both, next);
    cost(&h, both, 7.0);
    // A run no owner thread woke.
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [other] = h.tick().try_into().unwrap();
    cost(&h, other, 8.0);

    let report = report(&h, 7);
    assert_eq!(by_root(&report), [(first, 2, 3.0), (second, 2, 4.0)]);
    assert_eq!((report.not_tied.runs, report.not_tied.cost_usd), (1, 8.0));
    assert_eq!(
        (report.mean_cost_usd, report.median_cost_usd),
        (Some(3.5), Some(3.5))
    );
    // Before the setting: no move, no cheaper start.
    assert_eq!((report.moved, report.started_cheaper), (0, 0));
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    near(
        report.cost_usd + report.not_tied.cost_usd,
        day.cost_usd.unwrap(),
    );

    // The session starts fresh and is given one message again, to another
    // run: what the old runs were given does not change.
    h.store
        .record_post_deliveries(session, &[(first, 1)], true)
        .unwrap();
    h.store.record_owner_messages(session, other, &[]).unwrap();
    h.store
        .record_post_deliveries(session, &[(second, 1)], false)
        .unwrap();
    let again = self::report(&h, 7);
    assert_eq!(by_root(&again), [(first, 2, 3.0), (second, 2, 4.0)]);
}

#[test]
fn a_span_takes_threads_by_first_post_and_all_their_runs() {
    let h = harness("");
    h.jobs.hold(true);
    let next_day = || h.clock.advance(std::time::Duration::from_secs(86_400));
    // A new day can start the role's other runs too: take the post's.
    let woken = |post: i64| {
        let mut ran = h.tick().into_iter();
        ran.find(|&id| h.row(id).subject().unwrap().id == Some(post))
            .unwrap()
    };
    let before = h.post(OWNER, ROLE, PostKind::Post, None);
    cost(&h, woken(before), 16.0);
    next_day();
    let day = today(&h);
    let inside = h.post(OWNER, ROLE, PostKind::Post, None);
    cost(&h, woken(inside), 1.0);
    next_day();
    // A later run, given a message of the next day's thread and of this one.
    let after = h.post(OWNER, ROLE, PostKind::Post, None);
    let shared = woken(after);
    let session = h.row(shared).session_id.unwrap();
    h.store
        .record_post_deliveries(session, &[(inside, 1)], false)
        .unwrap();
    h.store
        .record_owner_messages(session, shared, &[inside])
        .unwrap();
    cost(&h, shared, 4.0);

    let report = h.store.thread_costs(ROLE, &day, &day).unwrap();
    assert_eq!(by_root(&report), [(inside, 2, 3.0)]);
    assert_eq!((report.later_runs, report.rows[0].later_runs), (1, 1));
    assert!(before < inside);

    // A thread whose run is queued or running is one all the same.
    let waiting = h.post(OWNER, ROLE, PostKind::Post, None);
    let report = h.store.thread_costs(ROLE, &today(&h), &today(&h)).unwrap();
    assert_eq!(by_root(&report), [(after, 1, 2.0), (waiting, 0, 0.0)]);
    h.tick();
    let report = h.store.thread_costs(ROLE, &today(&h), &today(&h)).unwrap();
    assert_eq!(by_root(&report), [(after, 1, 2.0), (waiting, 0, 0.0)]);
}

#[test]
fn a_held_message_a_failed_run_never_took_is_not_charged_for_it() {
    let h = harness("");
    h.jobs.hold(true);
    let first = h.post(OWNER, ROLE, PostKind::Post, None);
    let [run] = h.tick().try_into().unwrap();
    let held = h.post(OWNER, ROLE, PostKind::Post, None);
    let job = h.row(run).job_key();
    let item = format!("P-{held}");
    let send = h
        .store
        .queue_send(&job, None, Some(run), &item, "post", "More.")
        .unwrap()
        .unwrap();
    h.store.answer_send(send, harness::Sent::Held).unwrap();
    let exit = Exit::Job { succeeded: false };
    h.store
        .end_activation(run, exit, &Ended::default())
        .unwrap();

    let report = report(&h, 1);
    let runs: Vec<(i64, usize)> = report.rows.iter().map(|r| (r.root, r.runs)).collect();
    assert_eq!(runs, [(first, 1), (held, 0)]);
}

#[test]
fn moves_count_by_their_stored_reason_and_a_pick_counts_under_its_pick() {
    let h = threads();
    let (asked, run) = opened(&h);
    h.store.hand_up_activation(run, "A ruling.").unwrap();
    end(&h, run);
    let moved = started(&h, NORMAL);
    cost(&h, moved, 1.0);
    let (required, run) = opened(&h);
    cost(&h, run, 1.0);
    let decision = crate::store::NewPost {
        sender: OWNER.into(),
        addressee: Some(ROLE.into()),
        kind: PostKind::Decision,
        ticket: None,
        reply_to: Some(required),
        body: "Do it the other way.".into(),
    };
    h.store.new_post(&decision).unwrap();
    let run = started(&h, NORMAL);
    cost(&h, run, 1.0);
    let (picked, run) = opened(&h);
    h.store
        .set_thread_pick(picked, Some("haiku"), None)
        .unwrap();
    cost(&h, run, 1.0);

    let report = report(&h, 1);
    let stored: Vec<(i64, String)> = moves(&h).into_iter().map(|m| (m.root, m.reason)).collect();
    assert_eq!(
        stored,
        [(asked, "asked".into()), (required, "required".into())]
    );
    assert_eq!((report.threads, report.started_cheaper), (3, 3));
    assert_eq!(report.moved, 2);
    let counted: Vec<(&str, usize)> = report
        .moved_by_reason
        .iter()
        .map(|(reason, count)| (reason.as_str(), *count))
        .collect();
    assert_eq!(
        counted,
        [
            ("asked", 1),
            ("corrected", 0),
            ("repeated_error", 0),
            ("required", 1),
            ("run_failed", 0)
        ]
    );
    assert_eq!(report.picked, 1);
    assert_eq!(report.picks.get("haiku/auto"), Some(&1));
}
