//! Sessions and boundary prompts (ticket R15): which session an
//! activation gets, and what a resumed session is told.

use super::*;

/// The role's post on `ticket`, a reply when `reply_to` names a post.
fn note(h: &Harness, ticket: TicketId, reply_to: Option<i64>, body: &str) -> i64 {
    let new = NewPost {
        sender: ROLE.to_string(),
        addressee: reply_to.is_none().then(|| "surveyor".to_string()),
        kind: PostKind::Post,
        ticket: Some(ticket),
        reply_to,
        body: body.to_string(),
    };
    h.store.new_post(&new).unwrap().id
}

#[test]
fn each_activation_gets_its_session_by_the_table_and_a_ticketless_fire_one_of_its_own() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let a = h.settled_park(t1);
    let b = h.settled_park(t1);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [c] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.tick();
    let (a, b, c) = (h.row(a), h.row(b), h.row(c));
    assert!(a.session_id.is_some());
    assert_eq!(a.session_id, b.session_id);
    assert_ne!(a.session_id, c.session_id);
    let session = h.store.role_session(a.session_id.unwrap()).unwrap();
    assert_eq!(
        (session.kind.as_str(), session.key.clone()),
        ("ticket", format!("ticket:{}", t1.0))
    );
    let topic = h.store.role_session(c.session_id.unwrap()).unwrap();
    assert_eq!(topic.key, format!("topic:{root}"));
    // A fire with no ticket: one session per firing.
    h.store
        .add_repeating_commitment(ROLE, "every:1h", "look at the queue", 30, Some(1))
        .unwrap();
    let mut fires = Vec::new();
    for _ in 0..2 {
        h.clock.advance(Duration::from_secs(3_600));
        h.store.fire_due().unwrap();
        h.clock.advance(Duration::from_secs(600));
        let [id] = h.tick().try_into().unwrap();
        h.tick();
        fires.push(h.row(id).session_id.unwrap());
    }
    assert_ne!(fires[0], fires[1]);
    for fire in fires {
        assert_eq!(h.store.role_session(fire).unwrap().kind, "due");
    }
}

#[test]
fn a_joined_tickets_decision_is_given_once_and_an_unrelated_tickets_is_no_headline() {
    let mut h = harness("");
    h.jobs.resumable();
    let t2 = ticket(&h.store, "two", &[]).id;
    let t1 = ticket(&h.store, "one", &[t2]).id;
    let t3 = ticket(&h.store, "three", &[]).id;
    // t1 is a slice of a split, so t2's decisions are its headlines' too.
    h.store
        .append_event(t1, crate::store::TICKET_SPLIT, &json!({"parent": "t-99"}))
        .unwrap();
    h.settled_park(t1);
    h.jobs.hold(true);
    h.park(t2);
    h.park(t3);
    let [a2, a3] = h.tick().try_into().unwrap();
    h.writing(Some(a2));
    let joined = h.decide(t2, "Read at: none.\nThe shared crate stays.");
    h.clock.advance(Duration::from_secs(60));
    h.writing(Some(a3));
    let other = h.decide(t3, "Read at: none.\nOne more round.");
    h.writing(None);
    h.end_all(&[t2, t3]);
    let prompt = h.resumed_park(t1);
    let decisions = section(&prompt, "Decisions since you last ran");
    assert!(decisions.contains(&format!("P-{joined}")), "{prompt}");
    let headlines = section(&prompt, crate::brief::HEADLINES);
    assert!(!headlines.contains(&format!("P-{joined}")), "{headlines}");
    assert!(!headlines.contains(&format!("P-{other}")), "{headlines}");
}

#[test]
fn posts_to_the_role_stay_whole_when_the_lines_overflow_the_subject_budget() {
    let min = crate::config::MIN_PART_BYTES;
    let h = harness(&format!("subject_max_bytes = {min}"));
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.jobs.hold(true);
    let [first] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(first).end_reason, Some(EndReason::Waiting));
    h.clock.advance(Duration::from_secs(60));
    let reply = |sender: &str, body: String, tags: &[String]| {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body,
        };
        h.store
            .new_post_with(&new, tags, (None, None), None)
            .unwrap()
    };
    reply("surveyor", "tag".to_string(), &["switchyard".to_string()]);
    let mut tagged = Vec::new();
    for n in 0..12 {
        for m in 0..4 {
            let sender = if m % 2 == 0 { "surveyor" } else { "switchyard" };
            reply(
                sender,
                format!("between us {n} {m}\n{}", "y".repeat(100)),
                &[],
            );
        }
        tagged.push(reply(
            "switchyard",
            format!("flywheel: question {n}\n{}", "q".repeat(150)),
            &[ROLE.to_string()],
        ));
    }
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    let new = section(&prompt, "What is new");
    for post in &tagged {
        assert!(
            new.contains(&format!("### P-{} post from switchyard", post.id)),
            "{new}"
        );
    }
    assert!(new.contains(&"q".repeat(150)), "{new}");
    assert!(new.contains("new posts left out"), "{new}");
}

#[test]
fn twenty_replies_to_all_are_twenty_lines_and_the_one_that_tags_the_role_is_whole() {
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
    let reply = |sender: &str, body: String, tags: &[String]| {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body,
        };
        h.store
            .new_post_with(&new, tags, (None, None), None)
            .unwrap()
    };
    // Surveyor tags the role and switchyard in: a topic of three.
    let joining = reply(
        "surveyor",
        "switchyard knows the lanes".to_string(),
        &[ROLE.to_string(), "switchyard".to_string()],
    );
    let replies: Vec<crate::store::Post> = (0..20)
        .map(|n| {
            let sender = if n % 2 == 0 { "surveyor" } else { "switchyard" };
            reply(sender, format!("between us, point {n}"), &[])
        })
        .collect();
    assert!(replies.iter().all(|post| post.addressee == "all"));
    let tagged = reply(
        "switchyard",
        "flywheel: which lane takes this?".to_string(),
        &[ROLE.to_string()],
    );
    h.jobs.hold(true);
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    let new = section(&prompt, "What is new");
    let lines: Vec<&str> = new
        .lines()
        .filter(|line| line.starts_with("- P-") && line.contains(" post from "))
        .collect();
    assert_eq!(lines.len(), 20, "{new}");
    for post in &replies {
        assert!(new.contains(&format!("- P-{} post", post.id)), "{new}");
    }
    assert!(
        new.contains(&format!("### P-{} post from switchyard", tagged.id)),
        "{new}"
    );
    // Tagging the role: whole.
    assert!(
        new.contains(&format!("### P-{} post from surveyor", joining.id)),
        "{new}"
    );
    assert!(new.contains("which lane takes this?"), "{new}");
    assert!(
        new.contains(&format!("`yard read --topic {root}`")),
        "{new}"
    );
}

#[test]
fn a_write_made_while_the_session_ran_is_in_its_next_boundary_prompt() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.settled_park(t1);
    // Both sessions run; the other one writes after t1's prompt was
    // built and before its activation ends.
    h.jobs.hold(true);
    h.park(t1);
    h.park(t2);
    let [_, a2] = h.tick().try_into().unwrap();
    h.clock.advance(Duration::from_secs(60));
    h.writing(Some(a2));
    let opened = h.post_on(ROLE, "surveyor", t1);
    h.writing(None);
    h.end_all(&[t1, t2]);
    let prompt = h.resumed_park(t1);
    let headlines = section(&prompt, crate::brief::HEADLINES);
    assert!(
        headlines.contains(&format!("topic opened P-{opened} on {t1}")),
        "{prompt}"
    );
    // Shown once: the prompt after it starts past it.
    h.end_all(&[t1]);
    let again = h.resumed_park(t1);
    assert!(
        !again.contains(&format!("topic opened P-{opened}")),
        "{again}"
    );
}

/// t-1472: a ticket action made after a prompt read the store and before its
/// activation started is in neither that prompt nor lost: the next lists it.
#[test]
fn a_ticket_action_made_while_a_prompt_was_built_is_in_the_next_one() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    let first = h.settled_park(t1);
    let session = h.row(first).session_id.unwrap();
    h.jobs.hold(true);
    h.park(t2);
    let [other] = h.tick().try_into().unwrap();
    // The next prompt reads the store here, and the other session acts
    // before that prompt's activation starts.
    let read = (h.store.write_seq().unwrap(), h.store.action_seq().unwrap());
    h.writing(Some(other));
    h.store
        .append_event(t1, "ticket.edited", &json!({}))
        .unwrap();
    h.writing(None);
    let acted = h.store.action_seq().unwrap();
    assert!(acted > read.1);
    h.clock.advance(Duration::from_secs(60));
    h.resumed_park(t1);
    h.end_all(&[t1]);
    let held = h.store.role_session(session).unwrap();
    assert_eq!(held.shown_action, Some(acted));
    h.store
        .record_prompt(
            session,
            read.0,
            held.shown_event,
            read.1,
            held.fixed_hash.as_deref().unwrap(),
            held.job.as_deref().unwrap(),
        )
        .unwrap();

    h.clock.advance(Duration::from_secs(60));
    let prompt = h.resumed_park(t1);
    let headlines = section(&prompt, crate::brief::HEADLINES);
    assert!(headlines.contains(&format!("on {t1}, ")), "{prompt}");
    assert!(headlines.contains("edited"), "{prompt}");
    // Shown once: the prompt after it starts past it.
    h.end_all(&[t1]);
    let again = h.resumed_park(t1);
    let headlines = section(&again, crate::brief::HEADLINES);
    assert!(!headlines.contains("edited"), "{again}");

    // A session from before the cursor was kept goes on from when the
    // activation it last ran was queued.
    let mut old = h.store.role_session(session).unwrap();
    old.shown_action = None;
    assert_eq!(h.store.shown_action(&old, &h.row(first)).unwrap(), 0);
    let last = h.rows().into_iter().next_back().unwrap();
    assert_eq!(h.store.shown_action(&old, &last).unwrap(), acted);
}

#[test]
fn a_reply_and_a_topic_opened_on_the_subjects_ticket_are_headlines() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.settled_park(t1);
    let root = h.post_on("surveyor", ROLE, t1);
    h.jobs.hold(true);
    h.park(t2);
    let started = h.tick();
    assert_eq!(started.len(), 2);
    let a2 = started
        .iter()
        .copied()
        .find(|id| h.row(*id).ticket == Some(t2))
        .unwrap();
    h.writing(Some(a2));
    let opened = h.post_on(ROLE, "surveyor", t1);
    let reply = note(&h, t1, Some(root), "on the first ticket");
    let elsewhere = h.post_on(ROLE, "surveyor", t2);
    h.writing(None);
    h.end_all(&[t2]);
    let prompt = h.resumed_park(t1);
    let headlines = section(&prompt, crate::brief::HEADLINES);
    assert!(
        headlines.contains(&format!("topic opened P-{opened}")),
        "{headlines}"
    );
    assert!(
        headlines.contains(&format!("reply P-{reply}")),
        "{headlines}"
    );
    assert!(
        !headlines.contains(&format!("P-{elsewhere}")),
        "{headlines}"
    );
}

#[test]
fn a_repo_decision_by_another_role_while_the_session_was_idle_is_in_it_whole() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.settled_park(t1);
    h.clock.advance(Duration::from_secs(3_600));
    let repo = h.store.ticket(t1).unwrap().repo;
    let body = format!(
        "Read at: none.\nNo crate depends on the CLI. {}",
        "Why: ".repeat(120)
    );
    assert!(body.len() > 400);
    // Addressed to switchyard: it starts no activation of the role.
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("switchyard".to_string()),
        kind: PostKind::Decision,
        ticket: None,
        reply_to: None,
        body: body.clone(),
    };
    let asked = crate::store::NewReach {
        reach: Some(crate::store::ReachKind::Repo),
        repo: Some(repo.clone()),
        doc: Some("docs/contracts.md".to_string()),
        repos: vec![repo.clone()],
        ..crate::store::NewReach::default()
    };
    let decision = h
        .store
        .new_post_with(&new, &[], (None, None), Some(&asked))
        .unwrap()
        .id;
    let prompt = h.resumed_park(t1);
    let decisions = section(&prompt, "Decisions since you last ran");
    assert!(decisions.contains(&format!("P-{decision}")), "{prompt}");
    assert!(decisions.contains(body.trim()), "{decisions}");
}

#[test]
fn a_changed_charter_reaches_a_resumed_session_whole_and_once() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let turn = |h: &Harness| {
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
    };
    turn(&h);
    std::fs::write(
        h.config.role(ROLE).charter.unwrap(),
        "# Flywheel\n\nLand tickets, newest rule first.\n",
    )
    .unwrap();
    h.post("surveyor", "", PostKind::Post, Some(root));
    turn(&h);
    h.post("surveyor", "", PostKind::Post, Some(root));
    turn(&h);
    let [(_, first), (_, second)] = h.jobs.resumed().try_into().unwrap();
    assert!(first.contains("replaces the earlier one"), "{first}");
    assert!(first.contains("<yard-fixed>"), "{first}");
    assert!(
        first.contains("Land tickets, newest rule first."),
        "{first}"
    );
    assert!(!second.contains("replaces the earlier one"), "{second}");
    assert!(!second.contains("newest rule first"), "{second}");
}

/// One turn of a resumable session on topic `root`: it runs and ends
/// waiting on its own reply.
fn waiting_turn(h: &Harness, root: i64) {
    h.jobs.hold(true);
    let [id] = h.tick().try_into().unwrap();
    h.post(ROLE, "", PostKind::Post, Some(root));
    h.jobs.hold(false);
    h.tick();
    assert_eq!(h.row(id).end_reason, Some(EndReason::Waiting));
}

fn always_lesson(text: &str, evidence: i64, replaces: Option<i64>) -> NewLesson {
    NewLesson {
        role: ROLE.to_string(),
        kind: LessonKind::Fact,
        scopes: vec!["always".to_string()],
        evidence: format!("P-{evidence}"),
        text: text.to_string(),
        replaces,
    }
}

#[test]
fn a_changed_always_lesson_reaches_a_resumed_session_alone() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let kept = h
        .store
        .add_lesson(&always_lesson("KEPT-LESSON stays", root, None), 8000)
        .unwrap()
        .id;
    let old = h
        .store
        .add_lesson(&always_lesson("OLD-LESSON goes", root, None), 8000)
        .unwrap()
        .id;
    waiting_turn(&h, root);
    let new = h
        .store
        .add_lesson(&always_lesson("NEW-LESSON comes", root, Some(old)), 8000)
        .unwrap()
        .id;
    h.post("surveyor", "", PostKind::Post, Some(root));
    waiting_turn(&h, root);
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    let fixed = section(&prompt, "Lessons, always: what changed");
    assert!(
        fixed.contains(&format!("- L-{new}: NEW-LESSON comes")),
        "{prompt}"
    );
    assert!(fixed.contains(&format!("L-{old}")), "{prompt}");
    assert!(!prompt.contains(&format!("L-{kept}")), "{prompt}");
    assert!(!prompt.contains("KEPT-LESSON"), "{prompt}");
    let charter = std::fs::read_to_string(h.config.role(ROLE).charter.unwrap()).unwrap();
    let line = charter
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap();
    assert!(!prompt.contains(line), "{prompt}");
    assert!(!prompt.contains("## Charter"), "{prompt}");
    assert!(!prompt.contains("## Authority"), "{prompt}");
    assert!(!prompt.contains("## How an activation works"), "{prompt}");
    assert!(prompt.contains("replaces the earlier one"), "{prompt}");
}

#[test]
fn a_changed_charter_reaches_a_resumed_session_without_the_rest_of_the_fixed_part() {
    let h = harness("");
    h.jobs.resumable();
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    h.store
        .add_lesson(&always_lesson("KEPT-LESSON stays", root, None), 8000)
        .unwrap();
    waiting_turn(&h, root);
    std::fs::write(
        h.config.role(ROLE).charter.unwrap(),
        "# Flywheel\n\nLand tickets, newest rule first.\n",
    )
    .unwrap();
    h.post("surveyor", "", PostKind::Post, Some(root));
    waiting_turn(&h, root);
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(prompt.contains("## Charter"), "{prompt}");
    assert!(prompt.contains("newest rule first"), "{prompt}");
    assert!(!prompt.contains("KEPT-LESSON"), "{prompt}");
    assert!(!prompt.contains("## Lessons, always"), "{prompt}");
    assert!(!prompt.contains("## Authority"), "{prompt}");
    assert!(!prompt.contains("## How an activation works"), "{prompt}");
}

#[test]
fn a_session_reset_starts_fresh_with_the_returning_subject_block() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let first = h.settled_park(t1);
    let session = h.row(first).session_id.unwrap();
    assert!(h.store.role_session(session).unwrap().job.is_some());
    assert!(h.store.reset_session(session, "surveyor", "stale").is_err());
    let reset = h
        .store
        .reset_session(session, "owner", "stale context")
        .unwrap();
    assert_eq!(reset.job, None);
    h.park(t1);
    h.jobs.hold(true);
    let [next] = h.tick().try_into().unwrap();
    assert!(h.jobs.resumed().is_empty());
    let brief = h.jobs.started().last().unwrap().brief.clone();
    assert!(
        brief.contains("### Earlier activations on this subject"),
        "{brief}"
    );
    assert!(brief.contains(&format!("- A-{first} ")), "{brief}");
    let row = h.row(next);
    assert_eq!(
        (row.resumes, row.resumed, row.session_id),
        (Some(first), false, Some(session))
    );
    // The fresh conversation is the session's from now on.
    assert_eq!(h.store.role_session(session).unwrap().job, row.handle);
}

#[test]
fn a_full_brief_carries_headlines_without_journal_lines() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.jobs.hold(true);
    h.park(t2);
    let [a2] = h.tick().try_into().unwrap();
    h.writing(Some(a2));
    let opened = h.post_on(ROLE, "surveyor", t1);
    let line = h
        .store
        .add_journal(&format!("why: the split keeps {t1} small"), None)
        .unwrap();
    h.writing(None);
    h.end_all(&[t2]);
    h.park(t1);
    h.jobs.hold(true);
    h.tick();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    let headlines = section(&brief, crate::brief::HEADLINES);
    assert!(
        headlines.contains(&format!("topic opened P-{opened} on {t1}")),
        "{headlines}"
    );
    assert!(
        !headlines.contains(&format!("J-{}", line.id)),
        "{headlines}"
    );
    // The journal part carries the line.
    assert!(section(&brief, "Your journal").contains(&format!("J-{}", line.id)));
}

#[test]
fn headlines_past_the_budget_end_with_a_line_whose_read_lists_them() {
    let mut h = harness("headlines_max_bytes = 600");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.settled_park(t1);
    h.jobs.hold(true);
    h.park(t2);
    let [a2] = h.tick().try_into().unwrap();
    h.writing(Some(a2));
    for n in 0..12 {
        h.clock.advance(Duration::from_secs(60));
        note(&h, t1, None, &format!("held {n}: {}", "x".repeat(200)));
    }
    h.writing(None);
    h.end_all(&[t2]);
    let prompt = h.resumed_park(t1);
    let headlines = section(&prompt, crate::brief::HEADLINES);
    assert!(headlines.len() <= 600, "{}", headlines.len());
    let line = headlines
        .lines()
        .find(|line| line.contains("writes left out"))
        .unwrap_or_else(|| panic!("{headlines}"));
    let n: usize = line.split(' ').next().unwrap().parse().unwrap();
    let shown = headlines
        .lines()
        .filter(|line| line.starts_with("- "))
        .count();
    assert_eq!(n + shown, 12, "{headlines}");
    let at = line.split("--since ").nth(1).unwrap().trim_end_matches('`');
    let since = crate::store::parse_at(at).unwrap();
    let listed = h.store.role_writes_since(ROLE, since).unwrap();
    assert!(listed.len() >= n, "{at}: {}", listed.len());
}

/// A correction delivered to the session mid-run is not repeated under
/// "Corrections to your decisions" in the next boundary prompt.
#[test]
fn a_correction_delivered_mid_run_is_not_repeated_in_the_boundary_prompt() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [a1] = h.tick().try_into().unwrap();
    h.writing(Some(a1));
    let mine = h.decide(t1, "Read at: none.\nKeep the old flag.");
    h.writing(None);
    h.end_all(&[t1]);
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("switchyard".to_string()),
        kind: PostKind::Decision,
        ticket: Some(t1),
        reply_to: None,
        body: "Read at: none.\nDrop the old flag.".to_string(),
    };
    let asked = crate::store::NewReach {
        replaces: Some(mine),
        ..crate::store::NewReach::default()
    };
    let fix = h
        .store
        .new_post_with(&new, &[], (None, None), Some(&asked))
        .unwrap()
        .id;
    let item = format!("P-{fix}");
    let id = h
        .store
        .queue_send("k", Some(t1), Some(a1), &item, "decision", "text")
        .unwrap()
        .unwrap();
    h.store.answer_send(id, harness::Sent::Sent).unwrap();
    let prompt = h.resumed_park(t1);
    assert!(
        !prompt.contains("## Corrections to your decisions"),
        "{prompt}"
    );
}

#[test]
fn a_correction_comes_ahead_of_the_headlines_and_is_never_cut() {
    let mut h = harness("headlines_max_bytes = 600");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [a1] = h.tick().try_into().unwrap();
    h.writing(Some(a1));
    let mine = h.decide(t1, "Read at: none.\nKeep the old flag.");
    h.writing(None);
    h.end_all(&[t1]);
    // Another session of the role fills the headlines past their budget.
    h.jobs.hold(true);
    h.park(t2);
    let [a2] = h.tick().try_into().unwrap();
    h.writing(Some(a2));
    for n in 0..12 {
        note(&h, t1, None, &format!("held {n}: {}", "x".repeat(200)));
    }
    h.writing(None);
    h.end_all(&[t2]);
    // Surveyor replaces the session's decision.
    let body = format!("Read at: none.\nDrop the old flag. {}", "z".repeat(500));
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some("switchyard".to_string()),
        kind: PostKind::Decision,
        ticket: Some(t1),
        reply_to: None,
        body: body.clone(),
    };
    let asked = crate::store::NewReach {
        replaces: Some(mine),
        ..crate::store::NewReach::default()
    };
    let fix = h
        .store
        .new_post_with(&new, &[], (None, None), Some(&asked))
        .unwrap()
        .id;
    let prompt = h.resumed_park(t1);
    let corrections = prompt.find("## Corrections to your decisions").unwrap();
    let headlines = prompt
        .find(&format!("## {}", crate::brief::HEADLINES))
        .unwrap();
    assert!(corrections < headlines, "{prompt}");
    let block = section(&prompt, "Corrections to your decisions");
    assert!(block.contains(&format!("P-{fix} by surveyor")), "{block}");
    assert!(
        block.contains(&format!("corrects your P-{mine}")),
        "{block}"
    );
    // Its first 400 bytes, whatever the headlines' budget.
    let shown = format!("Drop the old flag. {}", "z".repeat(300));
    assert!(block.contains(&shown), "{block}");
    assert!(!block.contains(&"z".repeat(400)), "{block}");
    // Also whole among the new decisions, where it qualifies (F-1509).
    let decisions = section(&prompt, "Decisions since you last ran");
    assert!(decisions.contains(&format!("P-{fix}")), "{decisions}");
    assert!(decisions.contains(&"z".repeat(500)), "{decisions}");
    assert!(section(&prompt, crate::brief::HEADLINES).contains("writes left out"));
}
