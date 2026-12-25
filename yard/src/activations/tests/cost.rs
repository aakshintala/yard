//! What an activation's end records, and the cost table built from it.

use super::*;

/// Run one owner's note to the role through to a settled end, its job
/// reporting `usage`. Returns the activation's id.
fn settled_run(h: &Harness, usage: Usage) -> i64 {
    h.jobs.use_usage(usage);
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(note));
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
    id
}

#[test]
fn the_end_records_the_jobs_usage_wall_time_and_cost_and_null_for_what_it_lacks() {
    let h = harness("");
    let full = Usage {
        input_tokens: Some(8),
        output_tokens: Some(3_619),
        cache_read_tokens: Some(108_073),
        cache_write_tokens: Some(25_027),
        cost_usd: Some(0.25),
        cost_estimated: Some(false),
        cost_per_session: Some(true),
        duration_ms: Some(22_811),
        ..Usage::default()
    };
    let row = h.row(settled_run(&h, full));
    assert_eq!(
        (
            row.tokens_in,
            row.cache_read,
            row.cache_write,
            row.tokens_out
        ),
        (Some(8), Some(108_073), Some(25_027), Some(3_619))
    );
    assert_eq!(row.wall_ms, Some(22_811));
    assert_eq!(
        (row.cost_usd, row.cost_per_session),
        (Some(0.25), Some(true))
    );
    let bare = h.row(settled_run(&h, Usage::default()));
    assert_eq!(
        (
            bare.tokens_in,
            bare.cache_read,
            bare.cache_write,
            bare.tokens_out
        ),
        (None, None, None, None)
    );
    assert_eq!((bare.wall_ms, bare.cost_usd), (None, None));
    let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(today.activations, 2);
    assert_eq!((today.tokens_in, today.wall_ms), (Some(8), Some(22_811)));
    // The run that gave no cost is counted, not read as zero.
    assert_eq!((today.cost_usd, today.cost_missing), (Some(0.25), 1));
}

/// P-467: a resumed run on Claude Code reports its session's cost so
/// far, and a run on any other harness its own. Either way the cost
/// table counts the session once.
#[test]
fn the_cost_table_counts_a_session_resumed_once_once_whichever_shape_its_cost_has() {
    for (cumulative, first, second) in [(true, 0.10, 0.25), (false, 0.10, 0.15)] {
        let h = harness("");
        let usage = |cost| Usage {
            cost_usd: Some(cost),
            cost_per_session: Some(cumulative),
            ..Usage::default()
        };
        let earlier = settled_run(&h, usage(first));
        h.jobs.use_usage(usage(second));
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [later] = h.tick().try_into().unwrap();
        crate::store::testing::set_resumed(&h.store, later, earlier);
        h.post(ROLE, "", PostKind::Post, Some(note));
        h.tick();
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        let cost = today.cost_usd.unwrap();
        assert!(
            (cost - 0.25).abs() < 1e-9,
            "cumulative {cumulative}: {cost}"
        );
        assert_eq!(today.cost_missing, 0);
    }
}

#[test]
fn resumed_cost_is_attributed_to_each_runs_wake() {
    let h = harness("");
    let first = settled_run(
        &h,
        Usage {
            cost_usd: Some(0.10),
            cost_per_session: Some(true),
            ..Usage::default()
        },
    );
    let missing = settled_run(
        &h,
        Usage {
            cost_per_session: Some(true),
            ..Usage::default()
        },
    );
    crate::store::testing::set_resumed(&h.store, missing, first);
    h.jobs.use_usage(Usage {
        cost_usd: Some(0.25),
        cost_per_session: Some(true),
        ..Usage::default()
    });
    let t = ticket(&h.store, "one", &[]).id;
    let park = h.settled_park(t);
    crate::store::testing::set_resumed(&h.store, park, missing);
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    let post: f64 = day
        .cost_by_wake_model
        .iter()
        .filter(|((wake, _), _)| wake == "post")
        .map(|(_, c)| c)
        .sum();
    let park: f64 = day
        .cost_by_wake_model
        .iter()
        .filter(|((wake, _), _)| wake.starts_with("park."))
        .map(|(_, c)| c)
        .sum();
    assert!((post - 0.10).abs() < 1e-9);
    assert!((park - 0.15).abs() < 1e-9);
    assert_eq!(day.cost_missing, 1);
    assert!(
        (day.cost_by_wake_model.values().sum::<f64>() - day.cost_by_kind.values().sum::<f64>())
            .abs()
            < 1e-9
    );
}

#[test]
fn helper_model_and_old_rows_are_attributed_without_changing_totals() {
    let h = harness("");
    h.jobs.hold(true);
    h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let h = Harness {
        store: h.store.with_activation(id, ROLE),
        ..h
    };
    let helper = h.store.new_helper("another-model").unwrap();
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            "",
            (
                Some(10),
                &Usage {
                    cost_usd: Some(0.5),
                    ..Usage::default()
                },
            ),
            None,
        )
        .unwrap();
    h.jobs.use_usage(Usage {
        cost_usd: Some(0.25),
        ..Usage::default()
    });
    h.jobs.hold(false);
    h.tick();
    // A helper counts under its activation's reason, on its own model.
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(
        day.cost_by_wake_model
            .get(&("post".into(), "another-model".into())),
        Some(&0.5)
    );
    crate::store::testing::execute(
        &h.store,
        "UPDATE activations SET wake_reason = NULL WHERE id = ?1",
        [id],
    );
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(
        day.cost_by_wake_model
            .get(&("unknown".into(), "another-model".into())),
        Some(&0.5)
    );
    assert_eq!(day.cost_by_wake_model.values().sum::<f64>(), 0.75);
    assert_eq!(day.cost_by_kind.values().sum::<f64>(), 0.75);
    // `--json` gives the same pairs as a list, in the map's order.
    let pairs: Vec<_> = day
        .cost_by_wake_model
        .iter()
        .map(|((wake, model), cost)| {
            serde_json::json!({"wake_reason": wake, "model": model, "cost_usd": cost})
        })
        .collect();
    assert_eq!(pairs.len(), 2);
    let value = serde_json::to_value(&day).unwrap();
    assert_eq!(value["cost_by_wake_model"], serde_json::Value::from(pairs));
    let none = crate::store::CostDay {
        cost_by_wake_model: Default::default(),
        ..day
    };
    let value = serde_json::to_value(&none).unwrap();
    assert_eq!(value["cost_by_wake_model"], serde_json::json!([]));
}

#[test]
fn a_helper_outside_any_activation_is_attributed_to_helper_and_its_model() {
    let h = harness(
        "max_tokens_per_day = 100000000\n\n[roles.chief]\nactivations = false\nchief = true\n",
    );
    let helper = run_caller_helper(
        &h.store, &h.config, &h.jobs, "chief", "model-a", "Read.", None, false,
    )
    .unwrap();
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            "",
            (
                Some(10),
                &Usage {
                    cost_usd: Some(0.5),
                    ..Usage::default()
                },
            ),
            None,
        )
        .unwrap();
    let [day] = h
        .store
        .cost_days(&["chief"], 1)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(
        day.cost_by_wake_model,
        [(("helper".to_string(), "model-a".to_string()), 0.5)].into()
    );
    assert_eq!(day.cost_by_kind.values().sum::<f64>(), 0.5);
}

/// A run in the middle of a resume chain that recorded no cost neither
/// counts as zero nor hides the earlier total: the session is its latest
/// figure, and the run with none is counted as missing.
#[test]
fn the_cost_table_counts_a_resumed_session_once_across_a_run_with_no_cost() {
    for last in [0.25, 0.30] {
        let h = harness("");
        let usage = |cost: Option<f64>| Usage {
            cost_usd: cost,
            cost_per_session: Some(true),
            ..Usage::default()
        };
        let mut earlier = settled_run(&h, usage(Some(0.10)));
        for cost in [None, Some(last)] {
            h.jobs.use_usage(usage(cost));
            let note = h.post("owner", ROLE, PostKind::Post, None);
            let [later] = h.tick().try_into().unwrap();
            crate::store::testing::set_resumed(&h.store, later, earlier);
            h.post(ROLE, "", PostKind::Post, Some(note));
            h.tick();
            earlier = later;
        }
        let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
        let cost = today.cost_usd.unwrap();
        assert!((cost - last).abs() < 1e-9, "{last}: {cost}");
        assert_eq!((today.activations, today.cost_missing), (3, 1));
        assert!(
            (today.cost_by_wake_model.values().sum::<f64>()
                - today.cost_by_kind.values().sum::<f64>())
            .abs()
                < 1e-9
        );
        assert!(crate::cli::cost_line(&today).contains("cost by wake and model"));
    }
}

/// A fresh conversation with no cost, followed by its cumulative resume,
/// adds the resume's whole figure: the older conversation's total is not
/// taken off it.
#[test]
fn the_cost_table_stops_at_a_fresh_conversation() {
    let h = harness("");
    let usage = |cost: Option<f64>| Usage {
        cost_usd: cost,
        cost_per_session: Some(true),
        ..Usage::default()
    };
    let old = settled_run(&h, usage(Some(0.10)));
    let mut earlier = old;
    for (cost, resumes) in [(None, false), (Some(0.25), true)] {
        h.jobs.use_usage(usage(cost));
        let note = h.post("owner", ROLE, PostKind::Post, None);
        let [later] = h.tick().try_into().unwrap();
        if resumes {
            crate::store::testing::set_resumed(&h.store, later, earlier);
        } else {
            crate::store::testing::set_follows(&h.store, later, earlier);
        }
        h.post(ROLE, "", PostKind::Post, Some(note));
        h.tick();
        earlier = later;
    }
    let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    let cost = today.cost_usd.unwrap();
    assert!((cost - 0.35).abs() < 1e-9, "{cost}");
    assert_eq!(today.cost_missing, 1);
}

/// A resumed run whose record has no cost and no cost shape is counted as
/// missing; it does not fail the table.
#[test]
fn the_cost_table_counts_a_resumed_run_with_no_cost_or_shape_as_missing() {
    let h = harness("");
    let earlier = settled_run(
        &h,
        Usage {
            cost_usd: Some(0.10),
            cost_per_session: Some(true),
            ..Usage::default()
        },
    );
    h.jobs.use_usage(Usage::default());
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [later] = h.tick().try_into().unwrap();
    crate::store::testing::set_resumed(&h.store, later, earlier);
    h.post(ROLE, "", PostKind::Post, Some(note));
    h.tick();
    let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!((today.cost_usd, today.cost_missing), (Some(0.10), 1));
}

/// Section 9, journal use: lines per activation, and the activations
/// that wrote none, by the day they ended.
#[test]
fn the_cost_table_counts_journal_lines_and_the_activations_that_wrote_none() {
    let mut h = harness("");
    let wrote = settled_run(&h, Usage::default());
    settled_run(&h, Usage::default());
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare);
    h.store = store.with_activation(wrote, ROLE);
    h.store
        .add_journal("held: surveyor owes the scope", None)
        .unwrap();
    h.store.add_journal("rejected the retry", None).unwrap();
    let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(
        (today.activations, today.journal_lines, today.journal_none),
        (2, 2, 1)
    );
}

#[test]
fn the_cost_table_counts_stamped_unprompted_notes_splits_misses_and_shows_the_session_day() {
    let mut h = harness("");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let unstamped = h.post(ROLE, "surveyor", PostKind::Post, None);
    let (spare, _) = crate::store::testing::store();
    let store = std::mem::replace(&mut h.store, spare);
    h.store = store.with_activation(id, ROLE);
    let stamped = h.post(ROLE, "surveyor", PostKind::Post, None);
    h.post(ROLE, "", PostKind::Post, Some(unstamped));
    // A post another sender writes is never stamped with this activation.
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.store
        .add_miss(stamped, "context", ROLE, "missed the ruling")
        .unwrap();
    h.store
        .add_miss(stamped, "commitment", "surveyor", "said it would")
        .unwrap();
    let day = h.store.last_days(1).unwrap().remove(0);
    h.store
        .record_session_day(&SessionDay {
            role: ROLE.to_string(),
            day: day.clone(),
            tokens_in: 10,
            cache_read: 20,
            cache_write: 30,
            tokens_out: 40,
            wall_ms: 50,
            turns: 6,
            recorded_by: ROLE.to_string(),
            recorded_at: crate::types::Timestamp(0),
            cost_usd: Some(1.5),
        })
        .unwrap();
    let [today] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(today.day, day);
    assert_eq!(today.unprompted_notes, 1);
    assert_eq!((today.misses_by_role, today.misses_by_others), (1, 1));
    let session = today.session.unwrap();
    assert_eq!((session.turns, session.cost_usd), (6, Some(1.5)));
}

#[test]
fn the_cost_table_gives_compactions_per_session_and_counts_a_session_on_the_day_it_compacted() {
    let h = harness("activation_max_minutes = 2000");
    // One session compacts twice, another once, on one day.
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [one] = h.tick().try_into().unwrap();
    h.restore(one, "m1");
    h.restore(one, "m2");
    // It ends the next day: its compactions still count on the first.
    h.clock.advance(DAY);
    h.jobs.hold(false);
    h.tick();
    // The self-improvement run that day is another session.
    let [two] = h
        .rows()
        .iter()
        .filter(|row| row.subject == "improve" && row.state == ActivationState::Running)
        .map(|row| row.id)
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    h.restore(two, "m3");
    let (s1, s2) = (h.row(one).session_id, h.row(two).session_id);
    assert_ne!(s1, s2);
    let days = h.store.cost_days(&[ROLE], 2).unwrap();
    let [today, yesterday] = days.try_into().unwrap();
    assert_eq!(yesterday.compactions, 2);
    assert_eq!(yesterday.sessions, 1);
    assert_eq!(
        yesterday.compactions_by_session,
        vec![crate::store::SessionCompactions {
            session: s1,
            compactions: 2
        }]
    );
    assert_eq!(today.compactions, 1);
    assert_eq!(today.sessions, 2);
    let line = crate::cli::cost_line(&today);
    assert!(
        line.contains(&format!(
            "compactions 1 in 2 sessions (session {}: 1)",
            s2.unwrap()
        )),
        "{line}"
    );
}

#[test]
fn a_park_answered_with_yard_answer_counts_in_the_median_wait() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    h.clock.advance(Duration::from_secs(120));
    // What `yard answer` writes: the answer, then `unparked` by the role.
    h.store
        .append_event(t1, "questions.answered", &json!({"by": ROLE}))
        .unwrap();
    h.store
        .append_event(t1, "unparked", &json!({"by": ROLE}))
        .unwrap();
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(day.park_answer_median_ms, Some(120_000.0));
}

/// F-1807: an `unparked` that a settle, a diagnose again, an adoption or
/// a filed capture wrote is no answer, so its time is not in the median.
#[test]
fn an_unpark_a_settle_or_a_diagnose_again_wrote_is_not_in_the_median_wait() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    h.clock.advance(Duration::from_secs(60));
    h.store
        .append_event(t1, "unparked", &json!({"by": ROLE}))
        .unwrap();
    for record in [
        "findings.settled",
        "diagnose.again",
        "head.adopted",
        "capture.filed",
    ] {
        h.park(t1);
        h.clock.advance(Duration::from_secs(3600));
        h.store
            .append_event(t1, record, &json!({"by": ROLE}))
            .unwrap();
        h.store
            .append_event(t1, "unparked", &json!({"by": ROLE}))
            .unwrap();
    }
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(day.park_answer_median_ms, Some(60_000.0));
}

#[test]
fn the_cost_table_lists_a_wake_after_the_cache_lifetime_and_the_park_to_answer_time() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.settled_park(t1);
    h.clock.advance(Duration::from_secs(2 * 60 * 60));
    h.jobs.use_usage(Usage {
        cache_write_tokens: Some(30_000),
        cost_usd: Some(2.0),
        ..Usage::default()
    });
    let late = h.settled_park(t1);
    h.jobs.use_usage(Usage::default());
    assert!(h.row(late).resumed);
    h.park(t1);
    h.clock.advance(Duration::from_secs(90));
    h.store
        .append_event(t1, "unparked", &json!({"by": ROLE}))
        .unwrap();
    let [day] = h.store.cost_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!(
        day.late_wakes,
        vec![crate::store::LateWake {
            activation: late,
            cache_write: Some(30_000)
        }]
    );
    assert_eq!(day.park_answer_median_ms, Some(90_000.0));
    // The priced figure of section 6, summed per kind of session.
    assert_eq!(day.cost_by_kind.get("ticket"), Some(&2.0));
}
