//! Resuming a role's session: the resume prompt, what it carries and leaves
//! out, restores and compactions counted once.

use super::*;

#[test]
fn compaction_kind_controls_returning_session() {
    for (driver, resumes) in [("claude", true), ("fiber", true), ("grok", false)] {
        let mut h = harness("");
        let template = h.config.harness["claude"].clone();
        h.config
            .harness
            .entry(driver.to_string())
            .or_insert(template);
        for (name, entry) in &mut h.config.harness {
            entry.models.retain(|model| model != "model-a");
            if name == driver {
                entry.models.push("model-a".to_string());
            }
        }
        h.jobs.resumable();
        let ticket = ticket(&h.store, "one", &[]).id;
        h.settled_park(ticket);
        h.store
            .yardd_notice(&NewPost {
                sender: "yardd".to_string(),
                addressee: Some(ROLE.to_string()),
                kind: PostKind::Post,
                ticket: Some(ticket),
                reply_to: None,
                body: "A notice".to_string(),
            })
            .unwrap();
        let [id] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).resumed, resumes, "{driver}");
    }
}

#[test]
fn unseen_compaction_still_resumes_a_failed_retry() {
    let mut h = harness("");
    let template = h.config.harness["claude"].clone();
    h.config
        .harness
        .get_mut("claude")
        .unwrap()
        .models
        .retain(|m| m != "model-a");
    h.config.harness.insert("grok".to_string(), template);
    h.jobs.resumable();
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    let [retry] = h.tick().try_into().unwrap();
    assert_eq!(h.row(retry).retry_of, Some(first));
    assert!(h.row(retry).resumed);
}

#[test]
fn a_ticket_notice_resumes_the_ticket_session_on_its_first_activation() {
    let h = harness("");
    h.jobs.resumable();
    let ticket = ticket(&h.store, "one", &[]).id;
    h.settled_park(ticket);
    let notice = h
        .store
        .yardd_notice(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some(ROLE.to_string()),
            kind: PostKind::Post,
            ticket: Some(ticket),
            reply_to: None,
            body: "Three conflicts repaired".to_string(),
        })
        .unwrap();
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).subject, format!("post:{}", notice.id));
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(prompt.contains("Three conflicts repaired"), "{prompt}");
}

#[test]
fn a_returning_park_carries_the_earlier_activations_and_keeps_the_stable_part() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let long = "x".repeat(2_000);
    for text in ["first final text", long.as_str()] {
        h.jobs.script_text(
            JobKind::Activation,
            JobState::Succeeded,
            JobOutput::None,
            text,
        );
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        h.store.stop_activation(id).unwrap();
        h.tick();
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
    }
    let earlier: Vec<i64> = h.rows().iter().map(|row| row.id).collect();
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    let brief = &h.jobs.started()[2].brief;
    for earlier in &earlier {
        assert!(brief.contains(&format!("- A-{earlier} (park:")), "{brief}");
    }
    let newest = format!("A-{}'s final text:\n", earlier[1]);
    let at = brief.find(&newest).unwrap() + newest.len();
    let shown = brief[at..].split("\n\n").next().unwrap();
    assert!(shown.len() <= 1_500 && shown.starts_with("xxx"), "{shown}");
    assert!(!brief.contains("first final text"));
    let rows: Vec<Activation> = [earlier[0], id].map(|id| h.row(id)).to_vec();
    assert_eq!(rows[0].stable_hash, rows[1].stable_hash);
    assert_eq!(rows[0].stable_bytes, rows[1].stable_bytes);
}

#[test]
fn a_reply_five_hours_after_a_waiting_end_resumes_that_session_with_the_posts_since() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(5 * 3600));
    let reply = h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    let [(from, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert_eq!(Some(from.0), h.row(first).handle);
    assert!(prompt.contains("5h 0m ago"), "{prompt}");
    assert!(prompt.contains(&format!("P-{reply}")), "{prompt}");
    let row = h.row(next);
    assert_eq!((row.resumes, row.resumed), (Some(first), true));
}

#[test]
fn a_reply_whose_job_cannot_be_resumed_starts_fresh_with_the_earlier_final_text() {
    let h = harness("");
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        "asked surveyor which repo",
    );
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(5 * 3600));
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    assert!(h.jobs.resumed().is_empty());
    let brief = &h.jobs.started()[1].brief;
    let text = format!("A-{first}'s final text:\nasked surveyor which repo");
    assert!(brief.contains(&text), "{brief}");
    let row = h.row(next);
    assert_eq!((row.resumes, row.resumed), (Some(first), false));
}

#[test]
fn a_ticketless_every_fire_is_its_own_session_and_resumes_nothing() {
    let h = harness("");
    h.jobs.resumable();
    h.store
        .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
        .unwrap();
    let mut ids = Vec::new();
    for _ in 0..2 {
        h.clock.advance(Duration::from_secs(3_600));
        h.store.fire_due().unwrap();
        // It waits for the next sweep.
        h.clock.advance(Duration::from_secs(600));
        let [id] = h.tick().try_into().unwrap();
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Settled));
        ids.push(id);
    }
    assert!(h.jobs.resumed().is_empty());
    let second = h.row(ids[1]);
    assert_eq!((second.resumes, second.resumed), (None, false));
}

#[test]
fn a_reply_to_an_owners_note_that_cannot_resume_starts_fresh_with_the_notes_final_text() {
    let h = harness("");
    h.jobs.hold(true);
    h.jobs.script_text(
        JobKind::Activation,
        JobState::Succeeded,
        JobOutput::None,
        "asked the owner which repo",
    );
    let root = h.post("owner", ROLE, PostKind::Post, None);
    let [first] = h.tick().try_into().unwrap();
    assert_eq!(h.row(first).subject, format!("post:{root}"));
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Settled));
    h.clock.advance(Duration::from_secs(60));
    h.post("owner", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    assert_eq!(h.row(next).subject, format!("topic:{root}"));
    assert!(h.jobs.resumed().is_empty());
    let brief = h.jobs.started().last().unwrap().brief.clone();
    let text = format!("A-{first}'s final text:\nasked the owner which repo");
    assert!(brief.contains(&text), "{brief}");
}

#[test]
fn a_post_that_arrived_while_the_session_ran_and_was_never_picked_up_is_in_the_resume_prompt() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.clock.advance(Duration::from_secs(60));
    // Arrives while A-first runs; the role never reads it.
    let during = h.post("surveyor", "", PostKind::Post, Some(root));
    h.clock.advance(Duration::from_secs(60));
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    // The post that waited for A-first to end starts the resume.
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(
        crate::brief::shown_posts(&prompt).contains(&during),
        "{prompt}"
    );
}

/// harness.md section 2 (H6): a post in the subject of a running
/// activation is sent to it and starts no second; the next boundary
/// prompt does not repeat it, and still carries a decision on the
/// subject's ticket, recorded before that post, that the session was
/// never shown.
#[test]
fn a_post_delivered_mid_run_is_not_repeated_and_an_earlier_unshown_decision_still_is() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let root = h.post_on("surveyor", ROLE, t1);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.clock.advance(Duration::from_secs(60));
    // Outside the subject: not sent, and shown at the next boundary.
    let decision = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Decision,
        ticket: Some(t1),
        reply_to: None,
        body: "Use the new crate.".to_string(),
    };
    h.store.new_post(&decision).unwrap();
    h.clock.advance(Duration::from_secs(60));
    let during = h.post("surveyor", "", PostKind::Post, Some(root));
    let key = h.row(first).job_key();
    let [send] = h.store.sends_for(&key).unwrap().try_into().unwrap();
    assert_eq!(send.item, format!("P-{during}"));
    crate::sends::deliver_job(&h.store, &key, &|_, _, _| Ok(harness::Sent::Sent)).unwrap();
    assert_eq!(h.store.sends_for(&key).unwrap()[0].state, "sent");
    assert!(!h.row(first).again);

    // Read in that run: its end starts nothing for it.
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    assert_eq!(h.rows().len(), 1);

    h.clock.advance(Duration::from_secs(60));
    let later = h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    let shown = crate::brief::shown_posts(&prompt);
    assert!(shown.contains(&later), "{prompt}");
    assert!(!shown.contains(&during), "{prompt}");
    assert!(prompt.contains("Use the new crate."), "{prompt}");
}

/// A reply in a park's topic delivered to its running activation is not
/// given again by the subject part a resumed park prompt falls back to.
#[test]
fn a_reply_in_a_park_topic_delivered_mid_run_is_not_in_the_resume_prompt() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let topic = h.store.old_park_root(t1).unwrap();
    let reply = |body: &str| NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(topic),
        body: body.to_string(),
    };
    h.clock.advance(Duration::from_secs(60));
    h.store.new_post(&reply("DELIVERED-MID-RUN")).unwrap();
    let key = h.row(first).job_key();
    crate::sends::deliver_job(&h.store, &key, &|_, _, _| Ok(harness::Sent::Sent)).unwrap();
    h.post_on(ROLE, "surveyor", t1);
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(60));
    h.store.new_post(&reply("NEW-AFTER")).unwrap();
    // The same park goes on: its topic is the one the session was in.
    h.park(t1);
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    let spec = h.jobs.resumed_specs().pop().unwrap();
    let [message] = spec.activation.unwrap().owner_messages.try_into().unwrap();
    assert!(message.ends_with("\nNEW-AFTER"), "{message}");
    assert!(!prompt.contains("NEW-AFTER"), "{prompt}");
    for text in [&prompt, &message] {
        assert!(!text.contains("DELIVERED-MID-RUN"), "{text}");
    }
}

/// With a post delivered in its subject and nothing new in it, the
/// resume prompt of a park or a post subject leaves the subject part out
/// and does not put the delivered post back through it.
#[test]
fn a_delivered_post_is_not_restored_by_the_subject_part_of_a_park_resume() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    let topic = h.store.old_park_root(t1).unwrap();
    h.clock.advance(Duration::from_secs(60));
    h.store
        .new_post(&NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(topic),
            body: "DELIVERED-MID-RUN".to_string(),
        })
        .unwrap();
    let key = h.row(first).job_key();
    crate::sends::deliver_job(&h.store, &key, &|_, _, _| Ok(harness::Sent::Sent)).unwrap();
    // Another post, elsewhere, so not every new post was delivered.
    h.post_on(ROLE, "surveyor", t1);
    h.jobs.hold(false);
    h.tick();
    h.clock.advance(Duration::from_secs(60));
    h.park(t1);
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(!prompt.contains("DELIVERED-MID-RUN"), "{prompt}");
}

#[test]
fn a_resume_prompt_carries_the_matched_lessons_and_a_changed_fixed_part() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    std::fs::write(
        h.config.role(ROLE).charter.unwrap(),
        "# Flywheel\n\nLand tickets, newest rule first.\n",
    )
    .unwrap();
    let new = NewLesson {
        role: ROLE.to_string(),
        kind: LessonKind::Fact,
        scopes: vec!["kind:topic".to_string()],
        evidence: format!("P-{root}"),
        text: format!("quote every URL in zsh {} TAIL", "y".repeat(320)),
        replaces: None,
    };
    let lesson = h.store.add_lesson(&new, 8000).unwrap().id;
    h.clock.advance(Duration::from_secs(3600));
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    // 300 characters: 23 of the sentence, 274 of the filler and "...".
    let cut = format!("quote every URL in zsh {}...\n", "y".repeat(274));
    assert!(prompt.contains(&cut), "{prompt}");
    assert!(!prompt.contains("TAIL"), "{prompt}");
    let full = "Full text: `yard lesson list --role flywheel --history`\n";
    assert!(prompt.contains(full), "{prompt}");
    assert!(prompt.contains("newest rule first"), "{prompt}");
    assert!(prompt.contains("replaces the earlier one"), "{prompt}");
    assert!(h.row(next).lessons_applied.contains(&lesson));
}

#[test]
fn a_restore_records_the_fixed_part_it_delivered_so_a_return_to_the_old_one_is_sent() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    // The charter changes from A to B while the session runs, and a
    // compaction puts B back.
    let charter = h.config.role(ROLE).charter.unwrap();
    let a = std::fs::read_to_string(&charter).unwrap();
    std::fs::write(&charter, "# Flywheel\n\nLand tickets, newest rule first.\n").unwrap();
    let restored = h.restore(first, "m1");
    assert!(restored.contains("newest rule first"), "{restored}");
    // It changes back to A before the session's next activation: the
    // session holds B, so A is sent again.
    std::fs::write(&charter, &a).unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(3600));
    h.post("surveyor", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(prompt.contains("replaces the earlier one"), "{prompt}");
    assert!(!prompt.contains("newest rule first"), "{prompt}");
}

#[test]
fn a_compaction_whose_transcript_has_no_boundary_yet_is_counted_once() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let path = h._dir.join("transcript.jsonl");
    std::fs::write(&path, "{\"type\":\"user\"}\n").unwrap();
    let hook = json!({"transcript_path": path});
    let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
    // The hook runs twice for the one compaction.
    for _ in 0..2 {
        restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap();
    }
    assert_eq!(h.store.compactions_recorded(id).unwrap(), 1);
    // The session went on and compacted again: the transcript is longer.
    std::fs::write(&path, "{\"type\":\"user\"}\n{\"type\":\"assistant\"}\n").unwrap();
    restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap();
    assert_eq!(h.store.compactions_recorded(id).unwrap(), 2);
}

#[test]
fn a_compaction_whose_boundary_is_not_written_yet_is_not_read_as_the_earlier_one() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let path = h._dir.join("transcript.jsonl");
    let boundary = |uuid: &str| {
        format!(
            "{{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"uuid\":\"{uuid}\",\
             \"compactMetadata\":{{\"preTokens\":9,\"postTokens\":3}}}}\n"
        )
    };
    let hook = json!({"transcript_path": path});
    let restore_now = || {
        let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
        restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap()
    };
    // The first compaction's boundary is the last line: its id is the mark.
    let first = format!("{{\"type\":\"assistant\"}}\n{}", boundary("b1"));
    std::fs::write(&path, &first).unwrap();
    assert_eq!(
        compaction_of(&hook),
        (Some(9), Some(3), Some("turns:1".into()))
    );
    assert!(restore_now());
    // The session went on, and compacted again: a turn follows the old
    // boundary and the new one is not written yet.
    std::fs::write(&path, format!("{first}{{\"type\":\"assistant\"}}\n")).unwrap();
    let (before, after, mark) = compaction_of(&hook);
    assert_eq!((before, after), (None, None));
    assert_eq!(mark.as_deref(), Some("turns:2"));
    assert!(restore_now());
    assert_eq!(h.store.compactions_recorded(id).unwrap(), 2);
}

#[test]
fn restores_straddling_one_boundarys_append_count_once_and_a_later_compaction_is_still_seen() {
    let h = harness("");
    h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    let path = h._dir.join("transcript.jsonl");
    let boundary = "{\"type\":\"system\",\"subtype\":\"compact_boundary\",\"uuid\":\"b1\",\
                    \"compactMetadata\":{\"preTokens\":9,\"postTokens\":3}}\n";
    let hook = json!({"transcript_path": path});
    let restore_now = || {
        let (_, shown_seq, hash) = restore(&h.store, &h.config, id).unwrap();
        restored(&h.store, id, &hook, shown_seq, Some(&hash)).unwrap()
    };
    // One compaction: a restore before its boundary is written, another
    // after it is, and no turn of the model between them.
    std::fs::write(&path, "{\"type\":\"assistant\"}\n").unwrap();
    assert!(restore_now());
    std::fs::write(&path, format!("{{\"type\":\"assistant\"}}\n{boundary}")).unwrap();
    assert!(!restore_now());
    assert_eq!(h.store.compactions_recorded(id).unwrap(), 1);
    // A second compaction that no restore follows: seen is 2, recorded 1.
    assert!(unrestored(&h.store, id, Some(2)).unwrap());
}

#[test]
fn a_returning_park_carries_an_earlier_topic_activation_on_its_ticket() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let root = h.post_on("surveyor", ROLE, t1);
    let [earlier] = h.tick().try_into().unwrap();
    h.store.stop_activation(earlier).unwrap();
    h.tick();
    assert_eq!(h.row(earlier).subject, format!("topic:{root}"));
    h.park(t1);
    h.tick();
    let brief = &h.jobs.started()[1].brief;
    assert!(brief.contains(&format!("- A-{earlier} (topic:")), "{brief}");
}

#[test]
fn a_park_activation_after_an_earlier_one_carries_the_new_posts_in_its_topic() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let [first] = h.tick().try_into().unwrap();
    h.store.stop_activation(first).unwrap();
    h.tick();
    h.clock.advance(Duration::from_secs(60));
    let topic = h.store.old_park_root(t1).unwrap();
    let new = NewPost {
        sender: "owner".to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: Some(t1),
        reply_to: Some(topic),
        body: "Resume it with the narrow fix.".to_string(),
    };
    h.store.new_post(&new).unwrap();
    let [second] = h.tick().try_into().unwrap();
    let spec = &h.jobs.started()[1];
    let brief = &spec.brief;
    assert!(brief.contains(&format!("Thread P-{topic}")), "{brief}");
    let line = brief
        .lines()
        .position(|line| line.contains("from owner") && line.ends_with("(new) [revision 1]"))
        .unwrap_or_else(|| panic!("{brief}"));
    assert_eq!(
        brief.lines().nth(line + 1).unwrap(),
        "Given below, in the owner's own message."
    );
    assert!(!brief.contains("narrow fix"), "{brief}");
    let [message] = &spec.activation.as_ref().unwrap().owner_messages[..] else {
        panic!("one owner message");
    };
    assert!(message.ends_with("\nResume it with the narrow fix."));
    assert_eq!(h.row(second).subject, h.row(first).subject);
}
