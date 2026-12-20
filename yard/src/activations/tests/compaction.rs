//! The compaction tests (ticket R16): an unrestored compaction is stopped,
//! a restore puts a brief back, and compactions are counted by day.

use super::*;

#[test]
fn a_compaction_nothing_recorded_stops_the_activation_while_it_runs() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    // Still running while no compaction is shown.
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Running);
    // One a later turn followed, with no restore behind it: stopped now,
    // the job still held.
    h.jobs.use_compactions_confirmed(Some(1));
    let started = h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Compacted));
    assert_eq!(h.jobs.stopped(), vec![h.row(id).job_key()]);
    assert!(started.iter().any(|next| h.row(*next).retry_of == Some(id)));
    assert_eq!(h.role_alerts().len(), 1);
}

#[test]
fn a_compaction_no_turn_followed_before_the_job_ended_is_stopped_at_its_end() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    // While it runs, a hook may still be on its way.
    h.jobs.use_compactions_pending(1);
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Running);
    // The job ended right after the compaction, with nothing recorded.
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Compacted));
    assert_eq!(h.role_alerts().len(), 1);
}

/// D-207-4: a restore that has no mark for its compaction adds no
/// countable row, so a repeat of it adds nothing and a later compaction
/// no restore ran for is still detected.
#[test]
fn a_restore_that_cannot_read_the_boundary_records_no_compaction() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    // The hook's input leads to no mark, and it runs twice for one
    // compaction.
    let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
    for _ in 0..2 {
        assert!(!restored(&h.store, id, &json!({}), shown_seq, Some(&hash)).unwrap());
    }
    assert_eq!(h.store.compactions_recorded(id).unwrap(), 0);
    // A second compaction with no restore behind it.
    h.jobs.use_compactions_confirmed(Some(2));
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Compacted));
}

/// F-1811: two distinct compactions that both gave no mark are not
/// one recorded compaction.
#[test]
fn two_compactions_with_no_marks_are_not_counted_as_one_restored() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
    restored(&h.store, id, &json!({"before": 9}), shown_seq, Some(&hash)).unwrap();
    restored(&h.store, id, &json!({"before": 8}), shown_seq, Some(&hash)).unwrap();
    // Never one shared row for both.
    assert_eq!(h.store.compactions_recorded(id).unwrap(), 0);
}

#[test]
fn a_compaction_restore_recorded_does_not_stop_a_running_activation() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    h.restore(id, "m1");
    h.jobs.use_compactions_confirmed(Some(1));
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Running);
    // A second one it did not record is stopped.
    h.jobs.use_compactions_confirmed(Some(2));
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Compacted));
}

#[test]
fn an_unrestored_compaction_ends_a_timed_out_activation_compacted_but_not_a_stopped_one() {
    let h = harness("activation_max_minutes = 10");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.jobs.use_compactions_confirmed(Some(1));
    h.clock.advance(Duration::from_secs(10 * 60));
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Compacted));
    assert_eq!(h.role_alerts().len(), 1);
    // The owner's stop is kept as it was asked: nothing restarts.
    let h = harness("");
    h.jobs.hold(true);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    h.jobs.use_compactions_confirmed(Some(1));
    h.store.stop_activation(id).unwrap();
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Stopped));
}

#[test]
fn with_compaction_hooks_off_a_session_whose_last_context_is_unknown_is_resumed_inside_the_ttl() {
    let h = harness("compaction_hooks = false\ncompact_window_tokens = 100000");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.settled_park(t1);
    h.park(t1);
    h.jobs.hold(true);
    h.tick();
    assert_eq!(h.jobs.resumed().len(), 1);
}

#[test]
fn restore_of_a_self_improvement_run_puts_its_own_brief_back() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    h.jobs.hold(true);
    h.clock.advance(DAY);
    let [run] = h.tick().try_into().unwrap();
    assert_eq!(h.row(run).subject, "improve");
    let (text, ..) = restore(&h.store, &h.config, run).unwrap();
    assert!(
        text.starts_with("<yard-fixed>\n## How a self-improvement run works"),
        "{text}"
    );
    assert_eq!(text, h.fresh(run).framed());
    // The run's token may run both hooks' commands.
    for command in ["compact-note", "restore", "restored --shown-seq 3"] {
        let words: Vec<&str> = ["yard", "activation"]
            .into_iter()
            .chain(command.split(' '))
            .collect();
        let cli = <crate::cli::Cli as clap::Parser>::parse_from(words);
        assert_eq!(
            crate::improve::refusal(&h.store, ROLE, &cli.command, ""),
            None
        );
    }
}

#[test]
fn roles_sharing_a_charter_directory_never_share_hook_settings() {
    let state = Path::new("/state");
    let a = activation_dir(Path::new("/c/roles/a.md"), "a", state);
    let b = activation_dir(Path::new("/c/roles/b.md"), "b", state);
    assert_ne!(a, b);
    assert!(a != Path::new("/c/roles") && b != Path::new("/c/roles"));
    // And a start puts them in the role's own directory, not the charter's.
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    h.tick();
    let spec = h.jobs.started().last().unwrap().clone();
    let charter = h.config.role(ROLE).charter.unwrap();
    assert_ne!(Some(spec.worktree.as_path()), charter.parent());
    assert!(spec.worktree.ends_with(ROLE), "{:?}", spec.worktree);
}

#[test]
fn taking_the_hooks_out_keeps_another_command_in_the_same_entry() {
    let dir = crate::testing::TempDir::new("activation-hooks", "shared-entry");
    let path = dir.join(HOOK_SETTINGS);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let theirs = json!({"hooks": {"SessionStart": [{"matcher": "compact", "hooks": [
        {"type": "command", "command": "yard activation restore"},
        {"type": "command", "command": "their-own-hook"}]}]}});
    std::fs::write(&path, theirs.to_string()).unwrap();
    for on in [true, false] {
        hook_settings(&dir, on).unwrap();
        let read: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let all = read["hooks"]["SessionStart"].to_string();
        assert!(all.contains("their-own-hook"), "{on}: {all}");
        assert_eq!(all.contains("yard activation restore"), on, "{all}");
    }
    let read: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(read["hooks"]["SessionStart"][0]["matcher"], "compact");
}

#[test]
fn a_ticket_an_activation_filed_is_among_the_writes_the_compacted_alert_lists() {
    let mut h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.writing(Some(first));
    let filed = ticket(&h.store, "filed by the activation", &[]).id;
    h.writing(None);
    crate::store::testing::execute(
        &h.store,
        "UPDATE tickets SET activation = ?1 WHERE id = ?2",
        [first, filed.0],
    );
    assert_eq!(
        h.store.activation_writes(first).unwrap(),
        vec![format!("ticket filed {filed}")]
    );
    h.jobs.use_usage(Usage {
        compactions: Some(1),
        ..Usage::default()
    });
    h.tick();
    let [alert] = h.role_alerts().try_into().unwrap();
    assert!(
        alert.contains(&format!("A-{first} wrote: ticket filed {filed}")),
        "{alert}"
    );
}

/// F-1805, F-1814: an action on an existing ticket is a write the
/// compacted alert lists.
#[test]
fn a_ticket_action_is_among_the_writes_the_compacted_alert_lists() {
    use crate::store::TicketEdit;
    let mut h = harness("");
    let existing = ticket(&h.store, "was there already", &[]);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.writing(Some(first));
    let id = existing.id;
    h.store
        .set_priority(id, crate::types::Priority::Low, ROLE, None)
        .unwrap();
    h.store
        .edit_ticket(
            id,
            &TicketEdit {
                at: Some(existing.revision),
                title: Some("a new title"),
                body: None,
                by: ROLE,
                running: false,
            },
        )
        .unwrap();
    h.store.label(id, "urgent-ish", false).unwrap();
    h.store
        .append_event(id, "unparked", &json!({"by": ROLE}))
        .unwrap();
    h.store
        .append_event(id, "close.requested", &json!({"by": ROLE}))
        .unwrap();
    h.writing(None);
    // Another actor's action on it is not this activation's.
    h.store
        .set_priority(id, crate::types::Priority::Normal, "owner", None)
        .unwrap();
    let writes = h.store.activation_writes(first).unwrap();
    for action in [
        "priority",
        "edit",
        "label urgent-ish added",
        "unparked",
        "close.requested",
    ] {
        assert!(
            writes
                .iter()
                .any(|write| write.starts_with(&format!("ticket {id} ")) && write.contains(action)),
            "{action}: {writes:?}"
        );
    }
    assert_eq!(writes.len(), 5, "{writes:?}");
    h.jobs.use_usage(Usage {
        compactions: Some(1),
        ..Usage::default()
    });
    h.tick();
    let [alert] = h.role_alerts().try_into().unwrap();
    assert!(!alert.contains("wrote nothing"), "{alert}");
    assert!(alert.contains(&format!("ticket {id} unparked")), "{alert}");
}

/// F-1815: the writes of an activation with more than the card's text
/// holds are all under the detail.
#[test]
fn a_long_list_of_writes_is_whole_under_the_alerts_detail() {
    let mut h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    h.writing(Some(first));
    for _ in 0..3500 {
        h.post(ROLE, "surveyor", PostKind::Post, None);
    }
    h.writing(None);
    h.jobs.use_usage(Usage {
        compactions: Some(1),
        ..Usage::default()
    });
    h.tick();
    let filter = PostFilter {
        addressee: ROLE,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    };
    let posts = h.store.read_posts(&filter).unwrap();
    let alert = posts
        .iter()
        .find(|post| post.sender == "yardd" && post.addressee == ROLE)
        .unwrap();
    let detail = alert.detail.clone().unwrap_or_default();
    let writes = h.store.activation_writes(first).unwrap();
    assert_eq!(writes.len(), 3500);
    assert!(writes.join(", ").len() > crate::store::cards::BODY_MAX_BYTES);
    for write in &writes {
        assert!(
            detail.lines().any(|line| line == write),
            "{write} not in the detail"
        );
    }
    crate::store::cards::tests::assert_budget("compacted", &alert.body);
    // The writes line is past the template's three lines: it leads the
    // detail, the count true of what it shows.
    let line = detail
        .lines()
        .find(|line| line.starts_with("- A-"))
        .expect("the writes line in the detail");
    let shown = line.matches("post P-").count();
    assert!(
        line.ends_with(&format!(", and {} more", 3500 - shown)),
        "{line}"
    );
}

#[test]
fn restore_keeps_a_post_whole_or_leaves_it_out_with_the_lookup() {
    let h = harness("restore_posts_max_bytes = 1000");
    let big = "x".repeat(3000) + " and then the qualification at the end.";
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some(ROLE.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: big,
    };
    let root = h.store.new_post_headed(&new, &[], "A big note").unwrap().id;
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    // The root is the header; a large reply is the newest post.
    let reply = NewPost {
        sender: "surveyor".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "y".repeat(2000) + " the words being answered.",
    };
    let newest = h
        .store
        .new_post_headed(&reply, &[], "A big reply")
        .unwrap()
        .id;
    let (text, ..) = restore(&h.store, &h.config, id).unwrap();
    // Never a piece of it, so never one that ends before its last words.
    assert!(!text.contains("[cut]\n\nThe newest") && !text.contains(&"y".repeat(100)));
    assert!(
        text.contains(&format!(
            "The newest post, P-{newest}, is larger than the budget and is left out; \
             `yard read --id {newest}`"
        )),
        "{text}"
    );
}

/// F-2413: an oversized newest post is passed over, and the smaller older
/// post that fits is still put back.
#[test]
fn restore_keeps_a_smaller_older_post_when_the_newest_is_over_the_budget() {
    let h = harness("restore_posts_max_bytes = 1000");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let reply = |body: String| NewPost {
        sender: "surveyor".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body,
    };
    h.store
        .new_post_headed(&reply("a short older reply".to_string()), &[], "Short")
        .unwrap();
    let newest = h
        .store
        .new_post_headed(&reply("y".repeat(2000)), &[], "Big")
        .unwrap()
        .id;
    let (text, ..) = restore(&h.store, &h.config, id).unwrap();
    assert!(text.contains("a short older reply"), "{text}");
    assert!(!text.contains(&"y".repeat(100)), "{text}");
    assert!(
        text.contains(&format!(
            "The newest post, P-{newest}, is larger than the budget"
        )),
        "{text}"
    );
}

#[test]
fn restore_keeps_a_newest_post_that_fits_the_budget_without_the_omission_note() {
    let h = harness("restore_posts_max_bytes = 1000");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    // Larger than the budget less the note that would say it was left
    // out, and smaller than the budget less the heading.
    let reply = NewPost {
        sender: "surveyor".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "y".repeat(880),
    };
    let newest = h
        .store
        .new_post_headed(&reply, &[], "A fitting reply")
        .unwrap()
        .id;
    let (text, ..) = restore(&h.store, &h.config, id).unwrap();
    assert!(text.contains(&"y".repeat(880)), "{text}");
    assert!(!text.contains(&format!("P-{newest}, is larger")), "{text}");
}

#[test]
fn compactions_are_counted_on_the_day_each_happened_not_the_day_its_activation_ended() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    // The store's day begins at 1970-01-01T00:00:01Z: restore at 23:59.
    h.clock
        .advance(Duration::from_secs(23 * 3600 + 59 * 60 - 1));
    let [id] = h.tick().try_into().unwrap();
    h.restore(id, "m1");
    h.clock.advance(Duration::from_secs(120));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).state, ActivationState::Ended);
    let days = h.store.cost_days(&[ROLE], 2).unwrap();
    let by = |day: &str| days.iter().find(|d| d.day == day).unwrap().compactions;
    assert_eq!((by("1970-01-01"), by("1970-01-02")), (1, 0));
}
