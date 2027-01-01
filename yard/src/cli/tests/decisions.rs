use super::*;

#[test]
fn an_owner_reply_to_a_keep_list_question_wakes_yard_wait_for_the_configured_role() {
    let (store, clock) = crate::store::testing::store();
    let mut roles: Vec<String> = crate::config::testing::ROLES.map(String::from).to_vec();
    roles.push("coordinator".to_string());
    let store = store.with_routing(crate::store::ParkRouting {
        roles,
        yardd_replies_to: Some("coordinator".to_string()),
        ..Default::default()
    });
    let pace = Pace {
        clock: clock.as_ref(),
        sleep: &|_| {},
    };
    let ticket = crate::store::testing::ticket(&store, "Build the app", &[]).id;
    let (question, reply) = owner_replies_to_yardds_question(&store, ticket);
    assert_eq!(reply.addressee, "all");
    assert_eq!(reply.tags, ["coordinator"]);
    let woke = wait_output(
        &store,
        &pace,
        "coordinator",
        question.id,
        Some(0),
        &mut || false,
    )
    .unwrap();
    assert_eq!(woke.value["posts"][0]["id"], reply.id, "{}", woke.value);
    let topic = store.topic(question.id).unwrap();
    assert!(topic.waiting_on("coordinator").is_some());
    // A reply in words does not answer the question.
    assert!(topic.open);
    assert!(
        !topic
            .replies
            .iter()
            .any(|post| post.kind == PostKind::Answer)
    );
}

#[test]
fn a_stop_report_goes_to_the_taker_an_open_stopped_park_keeps_not_the_routed_one() {
    let (store, _) = crate::store::testing::store();
    let mut roles: Vec<String> = crate::config::testing::ROLES.map(String::from).to_vec();
    roles.push("coordinator".to_string());
    let store = store.with_routing(crate::store::ParkRouting {
        roles: roles.clone(),
        ..crate::store::testing::routing()
    });
    let ticket = crate::store::testing::ticket(&store, "Build the app", &[]).id;
    // An open `stopped` park, filed while it routed to flywheel.
    let payload =
        serde_json::json!({"step": "build", "reason": "stopped", "seen": "s", "logs": []});
    store.append_event(ticket, "parked", &payload).unwrap();
    assert_eq!(store.stopped_taker(ticket).unwrap(), "flywheel");
    // `stopped` is routed to another role since; the open park keeps flywheel.
    let store = store.with_routing(crate::store::ParkRouting {
        roles,
        parks: [("stopped".to_string(), "coordinator".to_string())].into(),
        ..crate::store::testing::routing()
    });
    assert_eq!(store.stopped_taker(ticket).unwrap(), "flywheel");
}

#[test]
fn an_owner_reply_to_yardd_goes_to_the_parks_taker_else_the_unknown_filer() {
    let (store, _) = crate::store::testing::store();
    // No park and no setting: the role `unknown_filer` names.
    let ticket = crate::store::testing::ticket(&store, "Build the app", &[]).id;
    let (_, reply) = owner_replies_to_yardds_question(&store, ticket);
    assert_eq!(reply.tags, ["surveyor"]);
    // A `workflow_edit` park goes to switchyard, which reads the reply.
    let parked = crate::store::testing::ticket(&store, "Edit a workflow", &[]).id;
    let payload =
        serde_json::json!({"step": "push", "reason": "workflow_edit", "seen": "s", "logs": []});
    store.append_event(parked, "parked", &payload).unwrap();
    let (_, reply) = owner_replies_to_yardds_question(&store, parked);
    assert_eq!(reply.tags, ["switchyard"]);
    assert_eq!(reply.tags, ["switchyard"]);
}

#[test]
fn a_read_records_the_readers_first_pick_up_and_a_second_changes_nothing() {
    let world = World::new("board-pick-up");
    world
        .yard(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "look",
        ])
        .unwrap();
    world.yard(&["read", "--for", "flywheel"]).unwrap();
    let first = world.store.pickups_in(1).unwrap();
    world.clock.advance(Duration::from_secs(60));
    world.yard(&["read", "--for", "flywheel"]).unwrap();
    assert_eq!(first[&1].len(), 1);
    assert_eq!(first[&1][0].role, "flywheel");
    assert_eq!(first[&1][0].at, Timestamp(1_000));
    assert_eq!(world.store.pickups_in(1).unwrap(), first);
}

#[test]
fn a_read_for_a_role_by_another_caller_records_no_pick_up_by_that_role() {
    let world = World::new("board-pick-up-other");
    world
        .yard(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "look",
        ])
        .unwrap();
    world
        .yard_as("admin", &["read", "--for", "flywheel"])
        .unwrap();
    assert!(world.store.pickups_in(1).unwrap().is_empty());
    world
        .yard_as("flywheel", &["read", "--for", "flywheel"])
        .unwrap();
    assert_eq!(world.store.pickups_in(1).unwrap()[&1].len(), 1);
}

#[test]
fn a_read_by_id_or_topic_records_a_pick_up_by_the_calling_role_only() {
    let world = World::new("board-pick-up-id");
    world
        .yard(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "look",
        ])
        .unwrap();
    world.yard(&["read", "--id", "1"]).unwrap();
    assert!(world.store.pickups_in(1).unwrap().is_empty());
    world.yard_as("owner", &["read", "--id", "1"]).unwrap();
    assert!(world.store.pickups_in(1).unwrap().is_empty());
    world
        .yard_as("flywheel", &["read", "--topic", "1"])
        .unwrap();
    let picked = world.store.pickups_in(1).unwrap();
    assert_eq!(picked[&1].len(), 1);
    assert_eq!(picked[&1][0].role, "flywheel");
}

#[test]
fn a_reply_with_a_question_mark_that_does_not_tag_the_owner_says_so_and_still_posts() {
    let mut world = World::new("untagged-question");
    world
        .config
        .roles
        .get_or_insert_default()
        .insert("flywheel".to_string(), crate::config::Role::default());
    world
        .yard(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "look",
        ])
        .unwrap();
    let reply = [
        "post",
        "--from",
        "flywheel",
        "--kind",
        "post",
        "--reply-to",
        "1",
    ];
    let untagged = world
        .yard(&[&reply[..], &["--text", "Merge it?"]].concat())
        .unwrap();
    assert_eq!(untagged.code, 0);
    assert_eq!(untagged.text, "2");
    assert!(
        untagged
            .notes
            .iter()
            .any(|note| note.contains("--to owner")),
        "{:?}",
        untagged.notes
    );
    let tagged = world
        .yard(&[&reply[..], &["--text", "Merge it?", "--to", "owner"]].concat())
        .unwrap();
    assert!(!tagged.notes.iter().any(|note| note.contains("--to owner")));
    let plain = world
        .yard(&[&reply[..], &["--text", "Merged."]].concat())
        .unwrap();
    assert!(!plain.notes.iter().any(|note| note.contains("--to owner")));
}

#[test]
fn a_read_by_id_prints_the_body_as_stored_with_no_newline_added() {
    let world = World::new("board-raw");
    world
        .yard(&[
            "post", "--from", "owner", "--to", "all", "--kind", "post", "--text", "hello\n",
        ])
        .unwrap();
    let body = world.yard(&["read", "--id", "1"]).unwrap();
    assert!(body.raw);
    assert_eq!(body.text, "hello\n");
}

#[test]
fn an_answer_after_the_activations_own_decision_on_the_ticket_is_not_refused() {
    let mut world = parked_on_questions("guard-answer-own");
    world.activate_flywheel();
    let id = world.activation();
    decide_on_ticket(&world, id, "flywheel", "Cut it.");
    world
        .yard_in(
            id,
            "flywheel",
            &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
        )
        .unwrap();
}

#[test]
fn an_answer_after_another_activations_decision_is_refused_until_the_read() {
    let mut world = parked_on_questions("guard-answer-other");
    world.activate_flywheel();
    let answering = world.activation();
    let other = world.activation();
    decide_on_ticket(&world, other, "flywheel", "Cut it.");
    let answer = || {
        world.yard_in(
            answering,
            "flywheel",
            &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
        )
    };
    let error = answer().unwrap_err().to_string();
    assert!(
        error.contains("by flywheel") && error.contains("Cut it."),
        "{error}"
    );
    assert!(
        error.contains("`yard read --decisions --ticket t-1`"),
        "{error}"
    );
    // The refused answer records nothing: the one decision is the id the
    // other activation's decision post minted (t-1231).
    assert_eq!(world.store.decisions(TicketId(1)).unwrap().len(), 1);
    world
        .yard_in(
            answering,
            "flywheel",
            &["read", "--decisions", "--ticket", "t-1"],
        )
        .unwrap();
    answer().unwrap();
    assert_eq!(world.store.decisions(TicketId(1)).unwrap().len(), 2);
}

#[test]
fn an_unratified_team_decision_does_not_refuse_an_answer_the_read_would_not_show() {
    let mut world = parked_on_questions("guard-unratified");
    world.activate_flywheel();
    let answering = world.activation();
    world.clock.advance(std::time::Duration::from_secs(1));
    // A proposal no second role has ratified: `read --decisions` hides it.
    world
        .store
        .record_decision(
            TicketId(1),
            crate::store::DecisionKind::Team,
            "Cut it.",
            None,
            Some("flywheel"),
            None,
        )
        .unwrap();
    world
        .yard_in(
            answering,
            "flywheel",
            &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
        )
        .unwrap();
}

#[test]
fn a_settle_is_guarded_by_another_activations_decision_and_not_by_its_own() {
    let (mut world, open) = parked_on_round_limit("guard-settle", &["off by one"]);
    world.activate_flywheel();
    let settling = world.activation();
    let other = world.activation();
    decide_on_ticket(&world, settling, "flywheel", "Keep the bound.");
    // The other activation is guarded too, until it reads.
    world
        .yard_in(
            other,
            "flywheel",
            &["read", "--decisions", "--ticket", "t-1"],
        )
        .unwrap();
    decide_on_ticket(&world, other, "flywheel", "Drop the bound.");
    let finding = open[0].to_string();
    let settle = || {
        world.yard_in(
            settling,
            "flywheel",
            &[
                "settle",
                "t-1",
                &finding,
                "--by",
                "flywheel",
                "--text",
                "Not a defect.",
            ],
        )
    };
    let error = settle().unwrap_err().to_string();
    assert!(error.contains("Drop the bound."), "{error}");
    assert!(!error.contains("Keep the bound."), "{error}");
    world
        .yard_in(
            settling,
            "flywheel",
            &["read", "--decisions", "--ticket", "t-1"],
        )
        .unwrap();
    settle().unwrap();
    assert!(world.store.open_findings(TicketId(1)).unwrap().is_empty());
}

#[test]
fn a_repo_decision_is_refused_after_another_roles_in_that_repo_only() {
    let mut world = World::new("guard-repo");
    world.activate_flywheel();
    let widgets = world.config.repos["example/widgets"].clone();
    world
        .config
        .repos
        .insert("example/other".to_string(), widgets);
    let id = world.activation();
    decide_in_repo(&world, None, "surveyor", "example/other", "Other rule.").unwrap();
    decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "First.").unwrap();
    decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
    let error = decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Second.")
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("by surveyor") && error.contains("Their rule."),
        "{error}"
    );
    assert!(
        !error.contains("Other rule.") && !error.contains("First."),
        "{error}"
    );
    assert!(
        error.contains("`yard read --decisions --repo example/widgets`"),
        "{error}"
    );
}

#[test]
fn read_decisions_for_a_ticket_shows_new_repo_decisions_and_the_retry_succeeds() {
    let mut world = World::new("guard-read");
    world.activate_flywheel();
    world.new_ticket("a", &[]);
    let id = world.activation();
    decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
    assert!(decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.").is_err());
    let read = world
        .yard_in(id, "flywheel", &["read", "--decisions", "--ticket", "t-1"])
        .unwrap();
    // One decision, whose body's second line is the rule (its first is
    // the `Read at` line).
    let line = &read.text;
    assert_eq!(line.matches("new: ").count(), 1, "{line}");
    assert!(
        line.starts_with("new: in example/widgets: ") && line.contains("Their rule."),
        "{line}"
    );
    decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.").unwrap();
    // The guard skips the activation's own decision; the read prints it
    // as new all the same, once.
    let again = world
        .yard_in(id, "flywheel", &["read", "--decisions", "--ticket", "t-1"])
        .unwrap();
    let line = &again.text;
    assert_eq!(line.matches("new: ").count(), 1, "{line}");
    assert!(
        line.starts_with("new: ") && line.contains("Mine."),
        "{line}"
    );
    let last = world
        .yard_in(id, "flywheel", &["read", "--decisions", "--ticket", "t-1"])
        .unwrap();
    assert!(!last.text.contains("new: "), "{}", last.text);
}

#[test]
fn a_decision_in_the_millisecond_of_the_activations_seen_at_is_guarded() {
    let mut world = parked_on_questions("guard-same-ms");
    world.activate_flywheel();
    let answering = world.activation_now();
    let other = world.activation_now();
    // No `decide_on_ticket`: it moves the clock on, and this is the same
    // millisecond for every write below.
    let decide = |id: i64, text: &str| {
        let text = &format!("Read at: none.\n{text}");
        world
            .yard_in(
                id,
                "flywheel",
                &[
                    "post",
                    "--from",
                    "flywheel",
                    "--to",
                    "owner",
                    "--kind",
                    "decision",
                    "--ticket",
                    "t-1",
                    "--text",
                    &format!("Rule on the ticket\n{text}"),
                ],
            )
            .unwrap();
    };
    let answer = || {
        world.yard_in(
            answering,
            "flywheel",
            &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
        )
    };
    let read = || {
        world
            .yard_in(
                answering,
                "flywheel",
                &["read", "--decisions", "--ticket", "t-1"],
            )
            .unwrap()
    };
    decide(other, "Cut it.");
    assert!(answer().unwrap_err().to_string().contains("Cut it."));
    read();
    // Written after the read, in the same millisecond: not covered by it.
    decide(other, "Cut it twice.");
    let error = answer().unwrap_err().to_string();
    assert!(error.contains("Cut it twice."), "{error}");
    assert!(!error.contains("Cut it."), "{error}");
    read();
    answer().unwrap();
}

#[test]
fn a_repo_decision_in_the_millisecond_of_the_activations_seen_at_is_guarded() {
    let mut world = World::new("guard-repo-same-ms");
    world.activate_flywheel();
    let id = world.activation_now();
    let decide = |by: Option<i64>, role: &str, text: &str| {
        let text = &format!("Read at: none.\n{text}");
        let args = [
            "post",
            "--from",
            role,
            "--kind",
            "decision",
            "--reach",
            "repo",
            "--repo",
            "example/widgets",
            "--doc",
            "d.md",
            "--text",
            text,
        ];
        match by {
            Some(id) => world.yard_in(id, role, &args),
            None => world.yard(&args),
        }
    };
    decide(None, "surveyor", "Their rule.").unwrap();
    assert!(decide(Some(id), "flywheel", "Mine.").is_err());
    world
        .yard_in(
            id,
            "flywheel",
            &["read", "--decisions", "--repo", "example/widgets"],
        )
        .unwrap();
    decide(None, "surveyor", "Their next rule.").unwrap();
    let error = decide(Some(id), "flywheel", "Mine.")
        .unwrap_err()
        .to_string();
    assert!(error.contains("Their next rule."), "{error}");
}

#[test]
fn a_decision_recorded_while_the_brief_is_built_is_guarded_once_the_activation_runs() {
    let mut world = parked_on_questions("guard-brief-time");
    world.activate_flywheel();
    let note = world.value(&[
        "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "look",
    ]);
    let subject = crate::store::Subject::parse(&format!("post:{}", note["id"])).unwrap();
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let id = store
        .start_activation("flywheel", subject, "owner")
        .unwrap()
        .id;
    // The engine marks `seen_at` first, builds the brief, then marks the
    // row running; a decision lands between, in the same millisecond.
    store.mark_seen(id).unwrap();
    world
        .yard(&[
            "post", "--from", "flywheel", "--to", "owner", "--kind", "decision", "--ticket", "t-1",
            "--text", "Cut it.",
        ])
        .unwrap();
    let started = crate::store::Started {
        key: format!("A-{id}"),
        ..crate::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let error = world
        .yard_in(
            id,
            "flywheel",
            &["answer", "t-1", "--by", "flywheel", "--text", "A fade."],
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("Cut it."), "{error}");
}

#[test]
fn a_read_that_fails_moves_seen_at_nowhere_and_the_refusal_stands() {
    let mut world = World::new("guard-read-fails");
    world.activate_flywheel();
    world.new_ticket("a", &[]);
    let id = world.activation();
    decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
    assert!(decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.").is_err());
    for args in [
        &["read", "--decisions", "--topic", "999"][..],
        &["read", "--decisions", "--ticket", "t-1", "--topic", "999"][..],
    ] {
        assert!(world.yard_in(id, "flywheel", args).is_err(), "{args:?}");
    }
    let error = decide_in_repo(&world, Some(id), "flywheel", "example/widgets", "Mine.")
        .unwrap_err()
        .to_string();
    assert!(error.contains("Their rule."), "{error}");
}

#[test]
fn read_decisions_by_and_for_give_the_new_repo_decisions_in_json_too() {
    let mut world = World::new("guard-read-json");
    world.activate_flywheel();
    let id = world.activation();
    decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
    let by = world
        .yard_in(id, "flywheel", &["read", "--decisions", "--by", "surveyor"])
        .unwrap();
    let new = |value: &Value| {
        value
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item.as_str())
            .filter(|line| line.starts_with("new: ") && line.contains("Their rule."))
            .count()
    };
    assert_eq!((new(&by.value), by.text.matches("new: ").count()), (1, 1));
    // `seen_at` moved: the other form sees none new, until another lands.
    decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
    let which = world
        .yard_in(
            id,
            "flywheel",
            &["read", "--decisions", "--for", "flywheel"],
        )
        .unwrap();
    assert_eq!(
        (new(&which.value), which.text.matches("new: ").count()),
        (1, 1)
    );
}

/// roles.md section 2b (R19): a decision of the roles, ratified or
/// not, is never an owner's answer.
#[test]
fn a_ratified_decision_is_never_listed_as_an_owners_answer() {
    let world = World::new("ratified-not-owner");
    world.new_ticket("a", &[]);
    let decision = world
        .yard(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "flywheel",
            "--kind",
            "decision",
            "--major",
            "--ticket",
            "t-1",
            "--text",
            "Raise the round cap.",
        ])
        .unwrap()
        .text;
    let ratify = format!("RATIFIED P-{decision}\nFor this repo only.");
    world
        .yard(&[
            "post",
            "--from",
            "flywheel",
            "--kind",
            "post",
            "--reply-to",
            &decision,
            "--text",
            &ratify,
        ])
        .unwrap();
    for name in ["surveyor", "flywheel"] {
        let read = world.yard(&["read", "--decisions", "--for", name]).unwrap();
        assert_eq!(read.value, json!([]), "{name}");
        assert!(read.text.is_empty(), "{name}: {}", read.text);
    }
    // It is the role's decision, standing.
    let by = world
        .yard(&["read", "--decisions", "--by", "surveyor"])
        .unwrap();
    assert!(by.text.contains("Raise the round cap."), "{}", by.text);
}

#[test]
fn activation_cost_reads_call1_by_role_and_window() {
    let world = World::new("cost-call1");
    let db = rusqlite::Connection::open(&world.config.database).unwrap();
    for (id, role, value) in [(1, "flywheel", 100), (2, "coordinator", 900)] {
        let key = format!("t-0-activation-5-{id}");
        db.execute("INSERT INTO activations (id, role, subject_kind, state, key, queued_at, started_at) VALUES (?1, ?2, 'due', 'running', ?3, 1000, 1000)", rusqlite::params![id, role, key]).unwrap();
        world
            .store
            .log_append(
                &key,
                0,
                &[serde_json::json!({"kind":"call1_usage", "cache_write":value})],
            )
            .unwrap();
    }
    let all = world.yard(&["activation", "cost"]).unwrap().text;
    assert!(all.contains("flywheel fresh activations, last 24h: call-1 cache write average 100.0 tokens (1 counted)"), "{all}");
    assert!(all.contains("coordinator fresh activations, last 24h: call-1 cache write average 900.0 tokens (1 counted)"), "{all}");
    let filtered = world
        .yard(&[
            "activation",
            "cost",
            "--role",
            "flywheel",
            "--call1-hours",
            "1",
        ])
        .unwrap()
        .text;
    assert!(filtered.contains("flywheel fresh activations, last 1h: call-1 cache write average 100.0 tokens (1 counted)"), "{filtered}");
    assert!(
        !filtered.contains("coordinator fresh activations"),
        "{filtered}"
    );
    world.clock.advance(Duration::from_secs(3601));
    let expired = world
        .yard(&["activation", "cost", "--call1-hours", "1"])
        .unwrap()
        .text;
    assert!(!expired.contains("fresh activations, last 1h"), "{expired}");
    assert!(
        world
            .yard(&["activation", "cost"])
            .unwrap()
            .text
            .contains("flywheel fresh activations, last 24h")
    );
}

/// roles.md section 1, "Areas": `yard activation cost` prints the
/// GitHub API budget left for each App as of yardd's last call.
#[test]
fn activation_cost_prints_the_github_budget_left_for_each_app() {
    let world = World::new("cost-budget");
    let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
    assert!(
        out.text
            .contains("GitHub API budget: no call has reported one"),
        "{}",
        out.text
    );
    for (app, remaining) in [("agents", 4_321), ("switchyard", 77), ("agents", 4_320)] {
        world
            .store
            .record_github_call(&crate::store::GithubCall {
                app: app.to_string(),
                method: "GET".to_string(),
                route: "/repos/{owner}/{repo}".to_string(),
                status: Some(200),
                remaining: Some(remaining),
                rate_limit: None,
                rate_reset: None,
                rate_resource: None,
                installation_token: None,
                ticket: None,
                actor: None,
                outcome: None,
                caller: None,
            })
            .unwrap();
    }
    let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
    let budget: Vec<&str> = out
        .text
        .lines()
        .filter(|line| line.starts_with("GitHub API budget"))
        .collect();
    assert_eq!(budget.len(), 2, "{}", out.text);
    assert!(budget[0].starts_with("GitHub API budget of App agents: 4320 requests left as of "));
    assert!(budget[1].starts_with("GitHub API budget of App switchyard: 77 requests left"));
}

/// roles.md section 6: `--threads` reads any span, ending at `--day`, and
/// prints every move-up reason.
#[test]
fn activation_cost_by_thread_reads_a_past_span() {
    let world = World::new("cost-threads");
    let args = [
        "activation",
        "cost",
        "--role",
        "flywheel",
        "--threads",
        "--day",
        "2026-12-07",
    ];
    let out = world.yard(&args).unwrap();
    assert_eq!(
        (&out.value["from"], &out.value["to"]),
        (&"2026-12-01".into(), &"2026-12-07".into())
    );
    for line in [
        "threads 0, cost $0.00, per thread mean - median -",
        "moved up: 0 (- of threads): asked 0, corrected 0, required 0, repeated_error 0, run_failed 0",
        "not tied to a thread: 0 runs, $0.00",
    ] {
        assert!(out.text.lines().any(|l| l == line), "{}", out.text);
    }
}

/// roles.md section 3, "An activation delegates": `yard activation
/// cost` reports a day's helper tokens beside the activation's own,
/// and `-` when a helper gave no usage.
#[test]
fn activation_cost_reports_the_days_helper_tokens() {
    let mut world = World::new("cost-helpers");
    world.activate_flywheel();
    // An activation whose helper reported its usage ends, then one
    // whose helper gave none.
    let end_with_helper = |world: &World, usage: Option<u64>| {
        let id = world.activation();
        let store = Store::open(&world.config.database, world.clock.clone())
            .unwrap()
            .with_activation(id, "flywheel");
        world.jobs.use_tokens(usage);
        let helper = crate::activations::run_helper(
            &store,
            &world.config,
            &world.jobs,
            "model-a",
            "Read the diff.",
            None,
            false,
        )
        .unwrap();
        let helper = crate::activations::wait_helper(
            &store,
            &world.jobs,
            helper.id,
            Some("flywheel"),
            &mut || false,
        )
        .unwrap();
        assert_eq!(helper.tokens, usage.map(|tokens| tokens as i64));
        store
            .end_activation(
                id,
                crate::store::Exit::Job { succeeded: true },
                &crate::store::Ended {
                    tokens_in: Some(8),
                    tokens_out: Some(12),
                    ..Default::default()
                },
            )
            .unwrap();
    };
    end_with_helper(&world, Some(100));
    let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
    assert!(
        out.text
            .contains("helpers 100 tokens in 1 jobs (0 with no usage)"),
        "{}",
        out.text
    );
    end_with_helper(&world, None);
    let out = world.yard(&["activation", "cost", "--days", "1"]).unwrap();
    assert!(
        out.text
            .contains("helpers - tokens in 2 jobs (1 with no usage)"),
        "{}",
        out.text
    );
}

#[test]
fn read_decisions_outside_an_activation_prints_nothing_new() {
    let world = World::new("guard-read-plain");
    world.new_ticket("a", &[]);
    decide_in_repo(&world, None, "surveyor", "example/widgets", "Their rule.").unwrap();
    let read = world
        .yard(&["read", "--decisions", "--ticket", "t-1"])
        .unwrap();
    assert!(!read.text.contains("new: "), "{}", read.text);
}

#[test]
fn read_decisions_takes_the_ticket_and_repo_a_brief_names_when_it_leaves_decisions_out() {
    let mut world = World::new("read-decisions-scope");
    let charter = world.dir.join("charter.md");
    world.config.authority.path = Some(crate::config::testing::authority_file(&world.dir));
    std::fs::write(&charter, "## Standing rules\n\n- Rule one.\n").unwrap();
    world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let role = crate::config::Role {
        charter: Some(charter),
        decisions_max_bytes: 1_000,
        ..crate::config::Role::default()
    };
    world.config.roles = Some([("flywheel".to_string(), role)].into());
    let repo = "example/widgets";
    let ticket = world.new_ticket("T", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let post = |text: &str, more: &[&str]| {
        let mut args = vec![
            "post", "--from", "surveyor", "--to", "flywheel", "--kind", "decision", "--text", text,
        ];
        args.extend(more);
        world.yard(&args).unwrap()
    };
    // Twelve on the ticket pass the cap of ten; eight repo rules pass the budget.
    let rulings: Vec<String> = (1..=12).map(|n| format!("Ruling {n}.")).collect();
    for text in &rulings {
        post(text, &["--ticket", &ticket]);
    }
    let rules: Vec<String> = (1..=8).map(|n| format!("Repo rule {n}.")).collect();
    for text in &rules {
        post(text, &["--reach", "repo", "--repo", repo, "--doc", "d.md"]);
    }
    let alert = world.value(&[
        "post", "--from", "surveyor", "--to", "flywheel", "--kind", "alert", "--ticket", &ticket,
        "--text", "Look.",
    ]);
    let subject = format!("post:{}", alert["id"]);
    let brief = world
        .yard(&[
            "activation",
            "brief",
            "--role",
            "flywheel",
            "--subject",
            &subject,
        ])
        .unwrap()
        .text;
    let pointers: Vec<&str> = brief
        .lines()
        .filter(|line| line.contains("left out; `yard read"))
        .filter_map(|line| line.split('`').nth(1))
        .collect();
    assert_eq!(pointers.len(), 2, "{brief}");
    let mut read = String::new();
    for pointer in pointers {
        let args: Vec<&str> = pointer.split_whitespace().skip(1).collect();
        read += &world.yard(&args).unwrap().text;
    }
    let omitted: Vec<&String> = rulings
        .iter()
        .chain(&rules)
        .filter(|text| !brief.contains(text.as_str()))
        .collect();
    assert!(
        omitted.iter().any(|text| text.starts_with("Ruling")),
        "{brief}"
    );
    assert!(
        omitted.iter().any(|text| text.starts_with("Repo")),
        "{brief}"
    );
    for text in omitted {
        assert!(read.contains(text.as_str()), "{text} missing from {read}");
    }
    let other = world
        .yard(&["read", "--decisions", "--repo", "no/such"])
        .unwrap();
    assert_eq!(other.text, "");
}

/// `read --decisions --by` lists the role's own decision posts and
/// rulings newest first, each marked, and not an owner answer it
/// recorded in session, nor another role's decision.
#[test]
fn read_decisions_by_lists_the_roles_own_decisions_newest_first() {
    let world = World::new("read-decisions-by");
    let ticket = world.new_ticket("T", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = TicketId(ticket.trim_start_matches("t-").parse().unwrap());
    let post = |from: &str, text: &str, more: &[&str]| {
        world.clock.advance(Duration::from_secs(3_600));
        let mut args = vec![
            "post", "--from", from, "--to", "flywheel", "--kind", "decision", "--ticket", &ticket,
            "--text", text,
        ];
        args.extend(more);
        world.value(&args)["id"].as_i64().unwrap()
    };
    let first = post("surveyor", "First ruling.", &[]);
    let second = post(
        "surveyor",
        "Second ruling.",
        &["--replaces", &format!("P-{first}")],
    );
    post("switchyard", "Not surveyor's.", &[]);
    world.clock.advance(Duration::from_secs(3_600));
    let team = world
        .store
        .record_decision(
            id,
            crate::store::DecisionKind::Team,
            "A team rule.",
            None,
            Some("surveyor"),
            None,
        )
        .unwrap();
    world
        .store
        .record_owner_said(&crate::store::OwnerSaid {
            ticket: Some(id),
            topic: None,
            text: "Owner said so.",
            recorded_by: "surveyor",
            said_at: world.store.now(),
        })
        .unwrap();
    let out = world
        .yard(&["read", "--decisions", "--by", "surveyor"])
        .unwrap();
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", out.text);
    assert!(
        lines[0].starts_with(&format!("- {} on {ticket} by surveyor", team.name())),
        "{}",
        lines[0]
    );
    assert!(lines[0].contains("(awaiting its ratifier): A team rule."));
    assert!(lines[1].starts_with(&format!("- P-{second} on {ticket}")));
    assert!(
        lines[1].ends_with("(holds): Second ruling."),
        "{}",
        lines[1]
    );
    assert!(lines[2].starts_with(&format!("- P-{first} on {ticket}")));
    assert!(
        lines[2].ends_with("(replaced): First ruling."),
        "{}",
        lines[2]
    );
    assert!(!out.text.contains("Owner said so."));
    assert!(!out.text.contains("Not surveyor's."));

    // --since keeps what was recorded in the window: the team decision
    // an hour ago and the second ruling three hours ago.
    world.clock.advance(Duration::from_secs(3_600));
    let recent = world
        .yard(&["read", "--decisions", "--by", "surveyor", "--since", "3h"])
        .unwrap();
    assert_eq!(recent.text.lines().count(), 2, "{}", recent.text);
    assert!(!recent.text.contains("First ruling."));
    let day = world
        .yard(&["read", "--decisions", "--by", "surveyor", "--since", "1d"])
        .unwrap();
    assert_eq!(day.text, out.text);

    // `--for` keeps its meaning: the owner's answers, here the one
    // recorded in session.
    let answers = world
        .yard(&["read", "--for", "surveyor", "--decisions"])
        .unwrap();
    assert!(answers.text.contains("Owner said so."), "{}", answers.text);
    assert!(!answers.text.contains("ruling"));

    for bad in [
        &["read", "--decisions", "--by", "surveyor", "--since", "3m"][..],
        &["read", "--decisions", "--by", "surveyor", "--since", "0h"],
        &[
            "read",
            "--decisions",
            "--by",
            "surveyor",
            "--for",
            "surveyor",
        ],
        &[
            "read",
            "--decisions",
            "--by",
            "surveyor",
            "--ticket",
            &ticket,
        ],
    ] {
        let args = ["yard", "--config", "unused.toml"].iter().chain(bad);
        assert!(Cli::try_parse_from(args).is_err(), "{bad:?}");
    }
}

/// A decision with newlines in it stays on one line of the listing, and
/// two decisions on different tickets recorded in one millisecond list
/// in the order they were written, not by their per-ticket numbers.
#[test]
fn read_decisions_by_keeps_one_line_each_and_orders_ties_by_write() {
    let world = World::new("read-decisions-by-ties");
    let first = world.new_ticket("A", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let second = world.new_ticket("B", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let id = |name: &str| TicketId(name.trim_start_matches("t-").parse().unwrap());
    let record = |ticket: &str, text: &str| {
        world
            .store
            .record_decision(
                id(ticket),
                crate::store::DecisionKind::Role,
                text,
                None,
                Some("surveyor"),
                None,
            )
            .unwrap()
    };
    world.clock.advance(Duration::from_secs(3_600));
    // The first ticket gets n = 1 and 2; the second, written after, n = 1.
    record(&first, "Read at: none.\nThe ruling.");
    let older = record(&first, "Second on first.");
    let newer = record(&second, "First on second.");
    let out = world
        .yard(&["read", "--decisions", "--by", "surveyor"])
        .unwrap();
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", out.text);
    assert!(
        lines[0].starts_with(&format!("- {} ", newer.name())),
        "{}",
        out.text
    );
    assert!(
        lines[1].starts_with(&format!("- {} ", older.name())),
        "{}",
        out.text
    );
    assert!(
        lines[2].ends_with("Read at: none.\\nThe ruling."),
        "{}",
        out.text
    );
}

/// The socket skips clap's conflicts: `--by` with `--topic` is refused
/// in dispatch too, not answered with the topic's owner answers.
#[test]
fn read_decisions_by_with_topic_is_refused() {
    let world = World::new("read-decisions-by-topic");
    let bad = ["read", "--decisions", "--by", "surveyor", "--topic", "1"];
    let args = ["yard", "--config", "unused.toml"].iter().chain(&bad);
    assert!(Cli::try_parse_from(args).is_err());
    let args = [
        "yard",
        "--config",
        "unused.toml",
        "read",
        "--decisions",
        "--topic",
        "1",
    ];
    let mut cli = Cli::try_parse_from(args).unwrap();
    let Command::Read(ReadArgs { by, since, .. }) = &mut cli.command else {
        panic!("not a read");
    };
    *by = Some("surveyor".into());
    *since = Some(Since::Span(3_600_000));
    let env = Env {
        store: &world.store,
        config: &world.config,
        code_host: &world.code_host,
        jobs: &world.jobs,
        git: &world.git,
    };
    let refused = execute(&cli.command, &env, &mut "".as_bytes());
    assert!(matches!(refused, Err(CliError::Usage(_))), "{refused:?}");
}

/// R15: a role's sessions, a reset, and the role's writes by time.
#[test]
fn sessions_reset_and_read_by_since() {
    let mut world = World::new("sessions");
    world.activate_flywheel();
    let id = world.activation();
    world
        .yard_in(
            id,
            "flywheel",
            &["journal", "add", "--text", "held: waits on surveyor"],
        )
        .unwrap();
    let session = world.store.activation(id).unwrap().session_id.unwrap();
    // A session and its activations are read through `yard query`
    // (D-222-1, 3).
    let list = world
        .yard(&[
            "query",
            "SELECT s.id, s.role, s.kind, count(a.id) FROM sessions s \
                 JOIN activations a ON a.session_id = s.id GROUP BY s.id",
        ])
        .unwrap();
    assert!(
        list.text
            .contains(&format!("\n{session}\tflywheel\tpost\t1")),
        "{}",
        list.text
    );
    // What a headline's left-out line names: by span or by time.
    for since in ["1h", "1970-01-01T00:00Z"] {
        let writes = world
            .yard(&["read", "--by", "flywheel", "--since", since])
            .unwrap();
        assert!(
            writes.text.contains("journal line J-1"),
            "{since}: {}",
            writes.text
        );
        assert!(
            writes.text.contains("held: waits on surveyor"),
            "{}",
            writes.text
        );
    }
    // Another role does not read flywheel's journal.
    let other = world
        .yard_as("surveyor", &["read", "--by", "flywheel", "--since", "1h"])
        .unwrap();
    assert!(!other.text.contains("J-1"), "{}", other.text);
    let late = world
        .yard(&["read", "--by", "flywheel", "--since", "2999-01-01T00:00Z"])
        .unwrap();
    assert_eq!(late.text, "");
    // Only the session's role or the owner resets it.
    let refused = world.yard(&[
        "session",
        "reset",
        &format!("S-{session}"),
        "--by",
        "surveyor",
        "--why",
        "x",
    ]);
    assert!(refused.is_err());
    world
        .yard(&[
            "session",
            "reset",
            &format!("S-{session}"),
            "--by",
            "owner",
            "--why",
            "stale",
        ])
        .unwrap();
    let show = world
        .yard(&[
            "query",
            &format!("SELECT reset_by, reset_why, job FROM sessions WHERE id = {session}"),
        ])
        .unwrap();
    assert!(show.text.contains("owner\tstale\tNULL"), "{}", show.text);
}

/// H8: `yard session list`, `show` and `search` print the session log
/// as the caller may read it: a build job of the ticket sees a tool's
/// input and not its result, and a review job is refused.
#[test]
fn session_list_show_and_search_print_the_log_by_reader() {
    let world = World::new("session-log");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let key = format!("t-{}-build-100-1", t.id.0);
    let batch = [
        serde_json::json!({"kind": "said", "at": 1_000, "text": "chose the narrow fix"}),
        serde_json::json!({"kind": "tool", "at": 1_001, "name": "Bash",
            "text": "ls", "result": "zebrafile", "failed": false, "left_out": 3}),
    ];
    world.store.log_append(&key, 0, &batch).unwrap();
    let run = world.store.session_run(&key).unwrap().unwrap().id;
    let as_job = |job: &str, args: &[&str]| {
        let store = Store::open(&world.config.database, world.clock.clone())
            .unwrap()
            .with_caller(&format!("lane:{}", t.id))
            .with_caller_job(job);
        let env = Env {
            store: &store,
            config: &world.config,
            code_host: &world.code_host,
            jobs: &world.jobs,
            git: &world.git,
        };
        let args = ["yard", "--config", "unused.toml"].iter().chain(args);
        let cli = Cli::try_parse_from(args).unwrap();
        execute(&cli.command, &env, &mut "".as_bytes())
    };

    let list = world
        .yard(&["session", "list", "--ticket", &t.id.to_string()])
        .unwrap();
    assert!(
        list.text
            .starts_with(&format!("{run}\t-\t{}\t-\tbuild\tauthor\t", t.id)),
        "{}",
        list.text
    );
    let show = world.yard(&["session", "show", &run.to_string()]).unwrap();
    assert!(
        show.text
            .contains("\ttool\tBash\tls\tresult: zebrafile\t3 bytes left out"),
        "{}",
        show.text
    );
    let found = world.yard(&["session", "search", "zebrafile"]).unwrap();
    assert!(
        found.text.starts_with(&format!("run {run} #1 tool")),
        "{}",
        found.text
    );

    let me = format!("t-{}-fix-200-2", t.id.0);
    let show = as_job(&me, &["session", "show", &run.to_string()]).unwrap();
    assert!(show.text.contains("\ttool\tBash\tls"), "{}", show.text);
    assert!(!show.text.contains("zebrafile"), "{}", show.text);
    assert!(!show.text.contains("left out"), "{}", show.text);
    let found = as_job(&me, &["session", "search", "zebrafile"]).unwrap();
    assert_eq!(found.text, "nothing found");

    let review = format!("t-{}-review-200-3", t.id.0);
    for args in [
        vec!["session", "list"],
        vec!["session", "show", "1"],
        vec!["session", "search", "fix"],
    ] {
        assert!(as_job(&review, &args).is_err(), "{args:?}");
    }
}

/// `yard session show` prints the reviewer's decisions, its calls and a
/// tool's action, and filters on either kind; an author-side job reads none
/// of them.
#[test]
fn session_show_prints_the_reviewers_events_and_hides_them_from_a_job() {
    let world = World::new("session-show-reviewer");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let key = format!("t-{}-build-100-1", t.id.0);
    let batch = [
        json!({"kind": "tool", "at": 1_000, "name": "Bash", "text": "ls", "action": "a_call"}),
        json!({"kind": "permission", "at": 1_001, "text": "deletes data", "action": "a_call",
            "decision": "deny", "decided_by": "reviewer", "reviewer_model": "p/judge",
            "stage": 2}),
        json!({"kind": "reviewer_usage", "at": 1_002, "generation": "g1", "purpose": "stage_2",
            "action": "a_call", "model": "p/judge", "input": 10, "cost": 0.5}),
    ];
    world.store.log_append(&key, 0, &batch).unwrap();
    let show = |args: &[&str]| {
        let args = [&["session", "show", key.as_str()], args].concat();
        world.yard(&args).unwrap().text
    };

    let all = show(&[]);
    assert!(all.contains("\ttool\tBash\tls\taction: a_call"), "{all}");
    for (kind, fields) in [
        (
            "permission",
            [
                "deletes data",
                r#""decision":"deny""#,
                r#""decided_by":"reviewer""#,
                r#""stage":2"#,
                r#""reviewer_model":"p/judge""#,
            ],
        ),
        (
            "reviewer_usage",
            [
                r#""generation":"g1""#,
                r#""purpose":"stage_2""#,
                r#""action":"a_call""#,
                r#""input":10"#,
                r#""cost":0.5"#,
            ],
        ),
    ] {
        let only = show(&["--kind", kind]);
        for field in fields {
            assert!(all.contains(field), "{field}: {all}");
            assert!(only.contains(field), "{field}: {only}");
        }
        assert!(only.contains(&format!("\t{kind}\t")), "{only}");
        assert!(!only.contains("\ttool\t"), "{only}");
    }

    let me = format!("t-{}-fix-200-2", t.id.0);
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_caller(&format!("lane:{}", t.id))
        .with_caller_job(&me);
    let env = Env {
        store: &store,
        config: &world.config,
        code_host: &world.code_host,
        jobs: &world.jobs,
        git: &world.git,
    };
    for kind in [None, Some("permission"), Some("reviewer_usage")] {
        let mut args = vec!["yard", "--config", "unused.toml", "session", "show", &key];
        args.extend(kind.iter().flat_map(|kind| ["--kind", *kind]));
        let cli = Cli::try_parse_from(args).unwrap();
        let text = execute(&cli.command, &env, &mut "".as_bytes())
            .unwrap()
            .text;
        assert_eq!(text.contains("\ttool\tBash\tls"), kind.is_none(), "{text}");
        for hidden in ["a_call", "permission\t", "reviewer_usage", "deletes data"] {
            assert!(!text.contains(hidden), "{hidden}: {text}");
        }
    }
}

/// t-1453: a role knows a job by its key, so `yard session show` takes one
/// and prints that job's run.
#[test]
fn session_show_takes_a_job_key() {
    let world = World::new("session-show-key");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let key = format!("t-{}-build-100-1", t.id.0);
    let batch = [serde_json::json!({"kind": "said", "at": 1_000, "text": "chose the narrow fix"})];
    world.store.log_append(&key, 0, &batch).unwrap();

    let args = ["yard", "--config", "unused.toml", "session", "show", &key];
    let parsed = Cli::try_parse_from(args);
    assert!(parsed.is_ok(), "{}", parsed.err().unwrap());
    let show = world.yard(&["session", "show", &key]).unwrap();
    assert!(show.text.contains("chose the narrow fix"), "{}", show.text);
}

/// t-1453: the brief's lookups run as written: the ticket's jobs by key,
/// then one job's session log by the key it lists.
#[test]
fn the_brief_lookups_list_a_tickets_jobs_and_open_one_session_log() {
    use crate::ports::job_runner::JobKind;

    let world = World::new("brief-lookups");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let run = world.store.start_run(t.id, "test-host").unwrap();
    let job = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let batch = [json!({"kind": "said", "at": 1_000, "text": "chose the narrow fix"})];
    world.store.log_append(&job.key, 0, &batch).unwrap();

    let sql = format!(
        "SELECT key, run_id, host FROM jobs WHERE key LIKE 't-{}-%'",
        t.id.0
    );
    let listed = world.yard(&["query", &sql]).unwrap();
    assert!(listed.text.contains(&job.key), "{}", listed.text);
    let show = world.yard(&["session", "show", &job.key]).unwrap();
    assert!(show.text.contains("chose the narrow fix"), "{}", show.text);
}

/// t-1453: a valid job key with no session log is a usage error that names
/// the job, not a run that does not exist.
#[test]
fn session_show_names_a_job_with_no_session_log() {
    let world = World::new("session-show-no-log");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let key = format!("t-{}-build-100-2", t.id.0);

    let err = world.yard(&["session", "show", &key]).err().unwrap();
    let text = format!("{err:?}");
    assert!(
        text.contains(&format!("job {key} has no session log")),
        "{text}"
    );
    assert!(!text.contains("does not exist"), "{text}");
}

#[test]
fn read_decisions_prints_whether_each_owner_answer_was_signed() {
    let world = World::new("board-decisions");
    let store = &world.store;
    let post = |sender: &str, kind, reply_to, body: &str| {
        let addressee = (kind == PostKind::Question).then(|| "owner".to_string());
        store
            .new_post(&NewPost {
                sender: sender.to_string(),
                addressee,
                kind,
                ticket: None,
                reply_to,
                body: body.to_string(),
            })
            .unwrap()
            .id
    };
    let mut answers = Vec::new();
    for (label, signed) in [(Some("phone"), true), (Some("mac"), false), (None, false)] {
        let question = post("switchyard", PostKind::Question, None, "May I?");
        let answer = post("owner", PostKind::Answer, Some(question), "A. Yes");
        if let Some(label) = label {
            store.record_owner_write(answer, label, signed).unwrap();
        }
        answers.push(answer);
    }
    // A keep-list question answered on the console's session alone, as
    // with `[console] signed_writes` off: it approves, and prints `session`.
    let keep_list = r#"{"topic": "t", "keep_list": true, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A"}"#;
    let question = post("switchyard", PostKind::Question, None, keep_list);
    let answer = post("owner", PostKind::Answer, Some(question), "A. Yes");
    store.record_owner_write(answer, "mac", false).unwrap();
    answers.push(answer);
    let out = world
        .yard(&["read", "--for", "switchyard", "--decisions"])
        .unwrap();
    let lines: Vec<&str> = out.text.lines().collect();
    assert_eq!(lines.len(), 4, "{}", out.text);
    for ((line, id), end) in lines.iter().zip(&answers).zip([
        "\tA. Yes\tsigned\tphone\tholds",
        "\tA. Yes\tunsigned\tmac\tholds",
        "\tA. Yes\tunsigned\t-\tholds",
        "\tA. Yes\tsession\tmac\tholds",
    ]) {
        assert!(line.starts_with(&format!("{id}\t")), "{line}");
        assert!(line.ends_with(end), "{line}");
    }
    let none = world.yard(&["read", "--for", "flywheel", "--decisions"]);
    assert_eq!(none.unwrap().text, "");
}

/// A role records an owner answer given in its session; `read
/// --decisions` lists it until the owner retracts it. A time more than a
/// minute ahead, a time with no offset, and a recorder that is not a
/// role are refused.
#[test]
fn an_owner_answer_in_session_is_read_until_it_is_retracted() {
    let world = World::new("owner-said");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let record = |extra: &[&str]| {
        let mut args = vec![
            "decision",
            "record",
            "--asked",
            "May I?",
            "--covers",
            "the ship",
            "--life",
            "once",
            "--owner-said",
            "Yes.",
            "--ticket",
            "t-1",
        ];
        args.extend_from_slice(extra);
        world.yard(&args)
    };
    let ahead = (world.store.now().0 + 61_000).to_string();
    for refused in [
        vec!["--by", "surveyor", "--said-at", ahead.as_str()],
        vec!["--by", "surveyor", "--said-at", "2026-12-03T14:05:00"],
        vec!["--by", "admin"],
        vec!["--by", "lane:t-1"],
    ] {
        assert!(record(&refused).is_err(), "{refused:?} was taken");
    }
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

    let out = record(&["--by", "surveyor", "--said-at", "1970-01-01T00:00:01Z"]).unwrap();
    assert_eq!(
        out.text,
        "D-1-1 recorded as the owner's answer: once, holds"
    );
    let read = world
        .yard(&["read", "--for", "surveyor", "--decisions"])
        .unwrap();
    assert_eq!(
        read.text,
        "D-1-1\t1000\towner\tsurveyor\towner_session\tt-1\t-\tYes.\tin_session\tholds\tMay I?\tthe ship\tonce"
    );
    world.store.retract_decision("D-1-1", "owner").unwrap();
    let read = world
        .yard(&["read", "--for", "surveyor", "--decisions"])
        .unwrap();
    assert_eq!(read.text, "");
}

/// `decision record --owner-said` needs `--asked`, `--covers` and
/// `--life`; it refuses an unknown keep-list item or `--for` role,
/// `--ends-when` without `standing`, and `--title` with a subject. `use`
/// and `end` act on what it recorded.
#[test]
fn a_record_needs_its_terms_and_is_used_and_ended() {
    let world = World::new("owner-said-life");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let until = format!("until:{}", world.store.now().0 + 3_600_000);
    let base = [
        ("--owner-said", "Yes."),
        ("--asked", "May I?"),
        ("--covers", "the ship"),
        ("--life", "once"),
        ("--ticket", "t-1"),
        ("--by", "surveyor"),
    ];
    let args = |drop: &str, extra: &[&'static str]| {
        let mut args = vec!["decision", "record"];
        for (flag, value) in &base {
            if *flag != drop {
                args.extend([*flag, *value]);
            }
        }
        args.extend_from_slice(extra);
        args
    };
    for missing in ["--asked", "--covers", "--life"] {
        let line = ["yard"].into_iter().chain(args(missing, &[]));
        assert!(
            Cli::try_parse_from(line).is_err(),
            "taken without {missing}"
        );
    }
    let title = ["yard"]
        .into_iter()
        .chain(args("", &["--title", "Installs"]));
    assert!(
        Cli::try_parse_from(title).is_err(),
        "--title taken with --ticket"
    );
    let record = |drop: &str, extra: &[&str]| {
        let mut line = args(drop, &[]);
        line.extend_from_slice(extra);
        world.yard(&line)
    };
    for refused in [
        vec!["--keep-list", "sudo"],
        vec!["--for", "admin"],
        vec!["--ends-when", "the beta ends"],
    ] {
        assert!(record("", &refused).is_err(), "{refused:?} was taken");
    }
    assert!(record("--life", &["--life", "sometimes"]).is_err());
    assert!(world.store.decisions(TicketId(1)).unwrap().is_empty());

    let out = record("--life", &["--life", &until]).unwrap();
    assert!(
        out.text
            .starts_with("D-1-1 recorded as the owner's answer: until "),
        "{}",
        out.text
    );
    let out = record("", &["--for", "flywheel", "--for", "switchyard"]).unwrap();
    assert_eq!(
        out.text,
        "D-1-2 recorded as the owner's answer: once, for flywheel, switchyard, holds"
    );
    let used = world
        .yard(&[
            "decision", "use", "D-1-2", "--did", "merged", "--by", "flywheel",
        ])
        .unwrap();
    assert_eq!(used.text, "D-1-2 used by flywheel: holds");
    let ended = world
        .yard(&[
            "decision", "end", "D-1-2", "--why", "moot", "--by", "surveyor",
        ])
        .unwrap();
    assert_eq!(ended.text, "D-1-2 ended");
    let read = world
        .yard(&["read", "--for", "surveyor", "--decisions"])
        .unwrap();
    assert!(
        read.text
            .contains("\tin_session\tended\tMay I?\tthe ship\tonce"),
        "{}",
        read.text
    );
}

/// t-1452: a keep-list record for its recorder alone reads whole to the
/// recorder and admin, and as one line with no words to another role, in
/// every form of `read --decisions` and in `--json`; `use` by another role
/// is refused with the same sentence.
#[test]
fn a_recorder_only_record_gives_another_role_one_line_and_no_words() {
    const NOTE: &str = "for surveyor only; another role needs a confirmed record";
    let world = World::new("recorder-only");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let record = |subject: &[&str]| {
        let mut args = vec![
            "decision",
            "record",
            "--owner-said",
            "Yes, the ZEBRA key.",
            "--asked",
            "May I rotate the ZEBRA key?",
            "--covers",
            "the ZEBRA key",
            "--life",
            "once",
            "--keep-list",
            "credentials",
            "--by",
            "surveyor",
        ];
        args.extend_from_slice(subject);
        world.yard(&args).unwrap()
    };
    let on_ticket = record(&["--ticket", "t-1"]);
    assert!(on_ticket.text.contains("holds"), "{}", on_ticket.text);
    let on_topic = record(&["--title", "Rotate a key"]);
    let topic = on_topic.value["topic"].as_i64().unwrap().to_string();
    let on_topic = format!("D-P{topic}-1");

    let forms: [(&[&str], &str); 4] = [
        (&["--ticket", "t-1"], "D-1-1"),
        (&["--topic", &topic], &on_topic),
        (&["--for", "surveyor"], "D-1-1"),
        (&["--owner"], "D-1-1"),
    ];
    for (form, id) in forms {
        let mut args = vec!["read", "--decisions"];
        args.extend_from_slice(form);
        let other = world.yard_as("flywheel", &args).unwrap();
        let json = other.value.to_string();
        for read in [&other.text, &json] {
            assert!(!read.contains("ZEBRA"), "{form:?}: {read}");
            assert!(read.contains(id) && read.contains(NOTE), "{form:?}: {read}");
        }
        for whole in [
            world.yard_as("surveyor", &args).unwrap(),
            world.yard(&args).unwrap(),
        ] {
            assert!(whole.text.contains("ZEBRA"), "{form:?}: {}", whole.text);
        }
    }
    // The thread it opened, which every role reads, carries no words either.
    let thread = world
        .yard_as("flywheel", &["read", "--topic", &topic])
        .unwrap();
    assert!(!thread.text.contains("ZEBRA"), "{}", thread.text);

    let use_by =
        |role: &str| world.yard(&["decision", "use", "D-1-1", "--did", "rotated", "--by", role]);
    let refused = use_by("flywheel").unwrap_err().to_string();
    assert!(refused.contains(NOTE), "{refused}");
    use_by("surveyor").unwrap();
}

/// The help of `decision record` states the question-first rule and when a
/// keep-list record waits.
#[test]
fn the_help_of_decision_record_states_the_keep_list_rule() {
    let mut root = Cli::command();
    let decision = root.find_subcommand_mut("decision").unwrap();
    let record = decision.find_subcommand_mut("record").unwrap();
    let help = record.render_long_help().to_string();
    let help = help.split_whitespace().collect::<Vec<_>>().join(" ");
    for said in [
        "For break-glass use",
        "one question that names the exact action and its target",
        "do not ask twice",
        "in loose words, ask once and wait for the yes",
        "After a \"yes, but\", change the plan and ask again",
        "the exact question they said yes to",
        "When `--for` names another role it is pending",
    ] {
        assert!(help.contains(said), "{said}\n{help}");
    }
}

/// A console answer a later answer in session replaces is marked
/// `replaced` in `read --decisions`, and the session answer `holds`.
#[test]
fn read_decisions_marks_a_console_answer_a_later_session_answer_replaces() {
    let world = World::new("console-replaced");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let body = r#"{"topic": "t", "keep_list": false, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Question,
            ticket: Some(TicketId(1)),
            reply_to: None,
            body: body.into(),
        })
        .unwrap();
    world
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A. Yes".into(),
        })
        .unwrap();
    let later = (world.store.now().0 + 30_000).to_string();
    world
        .yard(&[
            "decision",
            "record",
            "--asked",
            "May I?",
            "--covers",
            "the ship",
            "--life",
            "once",
            "--owner-said",
            "No, do not.",
            "--ticket",
            "t-1",
            "--by",
            "surveyor",
            "--said-at",
            &later,
        ])
        .unwrap();
    let read = world
        .yard(&["read", "--for", "surveyor", "--decisions"])
        .unwrap();
    let lines: Vec<&str> = read.text.lines().collect();
    assert_eq!(lines.len(), 2, "{}", read.text);
    assert!(lines[0].ends_with("\treplaced"), "{}", lines[0]);
    assert!(lines[1].contains("\tin_session\tholds\t"), "{}", lines[1]);
}

/// A role reads, by ticket and by topic, a reversal another role
/// recorded: flywheel records the owner's later "No" first, surveyor
/// then records the owner's earlier "Yes". The later-said answer holds
/// though it was recorded first, each line carries the time the owner
/// said it, and the lines are newest recorded first.
#[test]
fn read_decisions_marks_the_later_said_answer_another_role_recorded() {
    let world = World::new("decisions-reversal");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let body = r#"{"topic": "t", "keep_list": false, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let question = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Question,
            ticket: Some(TicketId(1)),
            reply_to: None,
            body: body.into(),
        })
        .unwrap();
    let topic = question.id.to_string();
    // The clock stands at 1s; "later" is inside the 60s allowed ahead.
    let (earlier, later) = (1, 60_000);
    let record = |text: &str, by: &str, said_at: i64| {
        world
            .yard(&[
                "decision",
                "record",
                "--asked",
                "May I?",
                "--covers",
                "the ship",
                "--life",
                "once",
                "--owner-said",
                text,
                "--topic",
                &topic,
                "--by",
                by,
                "--said-at",
                &said_at.to_string(),
            ])
            .unwrap();
    };
    record("No, stop.", "flywheel", later);
    record("Yes, go on.", "surveyor", earlier);
    let expected = |text: &str| {
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("recorded by surveyor"), "{text}");
        assert!(
            lines[0].contains(&crate::store::shown_at(Timestamp(earlier))),
            "{text}"
        );
        assert!(lines[0].contains("(replaced): Yes, go on."), "{text}");
        assert!(lines[1].contains("recorded by flywheel"), "{text}");
        assert!(
            lines[1].contains(&crate::store::shown_at(Timestamp(later))),
            "{text}"
        );
        assert!(lines[1].contains("(holds): No, stop."), "{text}");
    };
    let by_ticket = world
        .yard(&["read", "--decisions", "--ticket", "t-1"])
        .unwrap();
    expected(&by_ticket.text);
    let by_topic = world
        .yard(&["read", "--decisions", "--topic", &topic])
        .unwrap();
    expected(&by_topic.text);
    // `--topic` without `--decisions` still prints the thread.
    let thread = world.yard(&["read", "--topic", &topic]).unwrap();
    assert!(thread.text.contains("May I?"), "{}", thread.text);
    // A console answer given now, after "Yes" was said but before "No",
    // is replaced too: by when the owner said it, not when recorded.
    world
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(question.id),
            body: "A. Yes".into(),
        })
        .unwrap();
    let by_topic = world
        .yard(&["read", "--decisions", "--topic", &topic])
        .unwrap();
    let lines: Vec<&str> = by_topic.text.lines().collect();
    assert_eq!(lines.len(), 3, "{}", by_topic.text);
    assert!(lines[1].contains("(holds): No, stop."), "{}", by_topic.text);
    assert!(
        lines[2].contains("on the console") && lines[2].contains("(replaced; unsigned, -)"),
        "{}",
        by_topic.text
    );
}

/// `read --decisions --owner` lists the owner's rulings that hold: a ruling
/// a later answer replaces, or one `decision end` ends, leaves the list, and
/// `--all` brings each back marked with what replaced or ended it.
#[test]
fn read_decisions_owner_lists_the_rulings_that_hold() {
    let world = World::new("owner-rulings");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let record = |text: &str, said_at: &str| {
        world
            .yard(&[
                "decision",
                "record",
                "--asked",
                "May I?",
                "--covers",
                "the ship",
                "--life",
                "standing",
                "--owner-said",
                text,
                "--ticket",
                "t-1",
                "--by",
                "surveyor",
                "--said-at",
                said_at,
            ])
            .unwrap();
    };
    record("Ship it.", "1970-01-01T00:00:00Z");
    record("Do not ship.", "1970-01-01T00:00:01Z");
    let read = |extra: &[&str]| {
        let mut args = vec!["read", "--decisions", "--owner"];
        args.extend_from_slice(extra);
        world.yard(&args).unwrap()
    };
    let at = |ms| crate::store::shown_at(Timestamp(ms));
    assert_eq!(
        read(&[]).text,
        format!(
            "- D-1-2, said {}, ticket t-1, in session, recorded by surveyor (holds): Do not ship.",
            at(1000)
        )
    );
    let all = read(&["--all"]);
    let lines: Vec<&str> = all.text.lines().collect();
    assert_eq!(lines.len(), 2, "{}", all.text);
    assert!(
        lines[1].starts_with(&format!("- D-1-1, said {}, ", at(0)))
            && lines[1].ends_with("(replaced by D-1-2): Ship it."),
        "{}",
        all.text
    );
    world
        .yard(&[
            "decision", "end", "D-1-2", "--why", "moot", "--by", "flywheel",
        ])
        .unwrap();
    // With the later one ended, the earlier ruling holds again.
    let now = read(&[]);
    assert_eq!(now.text.lines().count(), 1, "{}", now.text);
    assert_eq!(now.value[0]["id"], "D-1-1", "{}", now.value);
    assert_eq!(now.value[0]["state"], "holds");
    let all = read(&["--all"]);
    assert!(
        all.text.contains("(ended by flywheel: moot): Do not ship."),
        "{}",
        all.text
    );
    for refused in [
        vec!["yard", "read", "--decisions", "--owner", "--ticket", "t-1"],
        vec!["yard", "read", "--decisions", "--owner", "--by", "surveyor"],
        vec!["yard", "read", "--owner"],
        vec!["yard", "read", "--decisions", "--all"],
    ] {
        assert!(
            Cli::try_parse_from(&refused).is_err(),
            "{refused:?} was taken"
        );
    }
}

/// `session show <number>`: when no run has that id but a job does, the
/// job's run is shown. Job and run ids are counted apart, and only run 1
/// exists here, so job 3 is no run.
#[test]
fn session_show_takes_a_job_number_when_no_run_has_it() {
    use crate::ports::job_runner::JobKind;

    let world = World::new("session-show-job-number");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let run = world.store.start_run(t.id, "test-host").unwrap();
    world.store.new_job(run, t.id, JobKind::Build).unwrap();
    world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let job = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let batch = [json!({"kind": "said", "at": 1_000, "text": "chose the job's narrow fix"})];
    world.store.log_append(&job.key, 0, &batch).unwrap();

    let show = world
        .yard(&["session", "show", &job.id.0.to_string()])
        .unwrap();
    assert!(
        show.text.contains("chose the job's narrow fix"),
        "{}",
        show.text
    );
}

/// A job number with no session log is refused, and the refusal names
/// `yard job log <number>` for a check or build job.
#[test]
fn session_show_names_the_job_log_command_for_a_job_number_with_no_log() {
    use crate::ports::job_runner::JobKind;

    let world = World::new("session-show-job-no-log");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let run = world.store.start_run(t.id, "test-host").unwrap();
    world.store.new_job(run, t.id, JobKind::Build).unwrap();
    world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let job = world.store.new_job(run, t.id, JobKind::Check).unwrap();
    let number = job.id.0;

    let error = world
        .yard(&["session", "show", &number.to_string()])
        .err()
        .unwrap();
    let text = error.to_string();
    assert!(
        text.contains(&format!("job {number} has no session log")),
        "{text}"
    );
    assert!(text.contains(&format!("yard job log {number}")), "{text}");
    assert!(!text.contains("does not exist"), "{text}");
}

/// A number that is a session run and also a job still means the session
/// run: session run 1 belongs to job 2, and job 1 has no session log, so
/// `session show 1` shows job 2's log rather than refusing about job 1.
#[test]
fn session_show_of_a_session_run_number_that_is_also_a_job_means_the_run() {
    use crate::ports::job_runner::JobKind;

    let world = World::new("session-show-run-and-job");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let run = world.store.start_run(t.id, "test-host").unwrap();
    let no_log = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let with_log = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    assert_eq!(no_log.id.0, 1, "the test needs job 1 to have no log");
    let batch = [json!({"kind": "said", "at": 1_000, "text": "job two's narrow fix"})];
    world.store.log_append(&with_log.key, 0, &batch).unwrap();
    let session_run: String = {
        let database = rusqlite::Connection::open(&world.config.database).unwrap();
        database
            .query_row("SELECT job FROM session_runs WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(session_run, with_log.key, "session run 1 must be job 2's");

    let show = world.yard(&["session", "show", "1"]).unwrap();
    assert!(show.text.contains("job two's narrow fix"), "{}", show.text);
}

#[test]
fn a_job_key_shows_its_own_session_not_the_session_run_with_its_number() {
    // t-3448: `job output` names a model job's session by its job key, since
    // the number 1 is also session run 1, which is job 2's. The key shows
    // job 1's own session, which has no log here, not job 2's.
    use crate::ports::job_runner::JobKind;

    let world = World::new("session-show-by-key");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let run = world.store.start_run(t.id, "test-host").unwrap();
    let no_log = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let with_log = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    assert_eq!(no_log.id.0, 1, "the test needs job 1 to have no log");
    let batch = [json!({"kind": "said", "at": 1_000, "text": "job two's narrow fix"})];
    world.store.log_append(&with_log.key, 0, &batch).unwrap();

    let session = world.yard(&["session", "show", &no_log.key]).unwrap_err();
    assert!(
        session.to_string().contains("has no session log"),
        "{session}"
    );
    let shown = world.yard(&["session", "show", &with_log.key]).unwrap();
    assert!(
        shown.text.contains("job two's narrow fix"),
        "{}",
        shown.text
    );
}
#[test]
fn session_show_takes_a_job_number_that_a_pipeline_run_also_has() {
    use crate::ports::job_runner::JobKind;

    let world = World::new("session-show-pipeline-run-collision");
    let t = world
        .store
        .new_ticket(&crate::store::testing::new_ticket("t", &[]))
        .unwrap();
    let run = world.store.start_run(t.id, "test-host").unwrap();
    world.store.start_run(t.id, "test-host").unwrap();
    let last = world.store.start_run(t.id, "test-host").unwrap();
    assert_eq!(last.0, 3, "the test needs a pipeline run numbered 3");
    world.store.new_job(run, t.id, JobKind::Build).unwrap();
    world.store.new_job(run, t.id, JobKind::Build).unwrap();
    let job = world.store.new_job(run, t.id, JobKind::Build).unwrap();
    assert_eq!(job.id.0, 3, "the test needs job 3");
    let batch = [json!({"kind": "said", "at": 1_000, "text": "job three's narrow fix"})];
    world.store.log_append(&job.key, 0, &batch).unwrap();

    let show = world.yard(&["session", "show", "3"]).unwrap();
    assert!(
        show.text.contains("job three's narrow fix"),
        "{}",
        show.text
    );
}
