//! `--fyi` (t-1464): a post that informs the role without starting it, and
//! the next brief that lists it.

use super::*;
use crate::brief::UNSTARTED_PART;

/// Surveyor's post with `--fyi` naming the role: a root to the owner, or a
/// reply to `reply_to`.
fn fyi(h: &Harness, reply_to: Option<i64>, body: &str) -> i64 {
    fyi_to(h, reply_to.is_none().then_some("owner"), reply_to, body)
}

/// [`fyi`] with its `--to`.
fn fyi_to(h: &Harness, to: Option<&str>, reply_to: Option<i64>, body: &str) -> i64 {
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: to.map(str::to_string),
        kind: PostKind::Post,
        ticket: None,
        reply_to,
        body: body.to_string(),
    };
    h.store
        .write_post_fyi(
            &new,
            &[],
            &[ROLE.to_string()],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap()
        .id
}

/// The brief of a park on a new ticket: another subject than the post's.
/// The run ends before this returns.
fn next_brief(h: &Harness, title: &str) -> String {
    let ticket = ticket(&h.store, title, &[]).id;
    h.jobs.hold(true);
    h.park(ticket);
    let [_] = h.tick().try_into().unwrap();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    h.end_all(&[ticket]);
    brief
}

#[test]
fn an_fyi_post_starts_nothing_and_the_next_run_lists_it_once() {
    let h = harness("");
    let root = fyi(&h, None, "The queue is paused\nmore detail");
    let reply = fyi(&h, Some(root), "It moves again");
    assert!(h.tick().is_empty());
    let topic = h.store.topic(root).unwrap();
    assert!(topic.is_subscribed(ROLE));

    let brief = next_brief(&h, "one");
    let listed = section(&brief, UNSTARTED_PART);
    let newest = format!("- P-{reply} in thread P-{root} from surveyor: It moves again\n");
    let oldest = format!("- P-{root} in thread P-{root} from surveyor: The queue is paused\n");
    assert!(listed.starts_with(&(newest + &oldest)), "{brief}");

    let after = next_brief(&h, "two");
    assert_eq!(section(&after, UNSTARTED_PART), "", "{after}");
}

#[test]
fn a_resumed_session_is_told_of_an_unstarted_post_once() {
    let h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.settled_park(t1);
    let post = fyi(&h, None, "Read this later");
    let prompt = h.resumed_park(t1);
    let listed = section(&prompt, UNSTARTED_PART);
    assert!(
        listed.contains(&format!("- P-{post} in thread")),
        "{prompt}"
    );
    h.end_all(&[t1]);
    let again = h.resumed_park(t1);
    assert_eq!(section(&again, UNSTARTED_PART), "", "{again}");
}

#[test]
fn an_fyi_reply_marks_no_running_or_queued_run_to_go_again() {
    let h = harness("");
    h.jobs.resumable();
    h.jobs.hold(true);
    let root = h.post("surveyor", ROLE, PostKind::Post, None);
    let [running] = h.tick().try_into().unwrap();
    fyi(&h, Some(root), "no need to run again");
    assert!(!h.row(running).again);
    assert_eq!(h.rows().len(), 1);
    // A queued run of the thread is not queued twice either.
    let queued = h.post("surveyor", ROLE, PostKind::Post, None);
    let before = h.rows();
    fyi(&h, Some(queued), "still nothing new");
    assert_eq!(h.rows().len(), before.len());
    assert!(h.rows().iter().all(|row| !row.again));
}

#[test]
fn an_fyi_reply_in_a_park_topic_does_not_start_the_taker() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    // The park's run and its restart both end with the park still there.
    while !h.tick().is_empty() {}
    let park = h.store.old_park_root(t1).unwrap();
    let rows = h.rows().len();
    fyi(&h, Some(park), "for when you are next up");
    assert_eq!(h.rows().len(), rows);
    // The same reply without the mark does start the taker.
    h.post("surveyor", "", PostKind::Post, Some(park));
    assert_eq!(h.rows().len(), rows + 1);
}

#[test]
fn the_unstarted_list_keeps_its_cap_and_counts_the_rest() {
    for (config, cap) in [("", 2000), ("headlines_max_bytes = 600", 400)] {
        let h = harness(config);
        let body = format!("{}\n{}", "x".repeat(140), "y".repeat(160));
        let ids: Vec<i64> = (0..30).map(|_| fyi(&h, None, &body)).collect();
        let brief = next_brief(&h, "one");
        let listed = section(&brief, UNSTARTED_PART);
        assert!(listed.len() <= cap, "{}", listed.len());
        let shown = listed.lines().filter(|l| l.starts_with("- P-")).count();
        // Newest first; the rest are the oldest.
        let left = ids.len() - shown;
        let rest = format!(
            "{left} more; `yard read --for {ROLE} --after {}`",
            ids[0] - 1
        );
        assert!(listed.contains(&rest), "{listed}");
        // The cut posts count as shown.
        let after = next_brief(&h, "two");
        assert_eq!(section(&after, UNSTARTED_PART), "", "{after}");
    }
}

#[test]
fn a_run_on_the_thread_itself_shows_the_post_and_counts_it() {
    let h = harness("");
    let root = fyi(&h, None, "In the thread");
    // The owner's reply starts the thread's subscribers.
    h.post("owner", "", PostKind::Post, Some(root));
    h.jobs.hold(true);
    let [_] = h.tick().try_into().unwrap();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    assert!(brief.contains("In the thread"), "{brief}");
    assert_eq!(section(&brief, UNSTARTED_PART), "", "{brief}");
    h.jobs.hold(false);
    h.tick();
    let after = next_brief(&h, "one");
    assert_eq!(section(&after, UNSTARTED_PART), "", "{after}");
}

/// A role with no daily budget cannot be started, so `--fyi` is how a role
/// is written to there: it is taken, and starts nothing (D-1462-1).
#[test]
fn a_role_with_no_budget_takes_an_fyi_post_and_no_run_is_queued() {
    let h = build("");
    assert_eq!(h.config.role(ROLE).max_tokens_per_day, None);
    let root = fyi(&h, None, "For the record");
    fyi(&h, Some(root), "And this");
    assert!(h.store.topic(root).unwrap().is_subscribed(ROLE));
    assert!(h.rows().is_empty());
    assert!(h.tick().is_empty());
}

/// The role asked for these wakes itself, so the sender's mark does not stop
/// them; the run's subject shows the post, which then counts as shown
/// (D-1464-1).
#[test]
fn the_roles_own_wake_and_commitment_still_fire_on_an_fyi_post() {
    for wake in [true, false] {
        let h = harness(if wake {
            "wake_on = [\"post:post\"]"
        } else {
            ""
        });
        if !wake {
            h.store
                .add_commitment(ROLE, "post:post", "read posts", 30)
                .unwrap();
        }
        // A `post:` trigger takes posts to the role or to `all`.
        let post = fyi_to(&h, Some("all"), None, "You asked for these");
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        assert!(h.row(id).subject.starts_with("due:"), "{wake}");
        let brief = h.jobs.started().last().unwrap().brief.clone();
        let subject = section(&brief, "Subject");
        // A commitment's subject names what matched it by id.
        let shown = match wake {
            true => format!("What woke you, P-{post}:\nYou asked for these"),
            false => format!("trigger: post:post\npost: {post}"),
        };
        assert!(subject.contains(&shown), "{wake}: {brief}");
        assert_eq!(section(&brief, UNSTARTED_PART), "", "{wake}: {brief}");
        h.jobs.hold(false);
        while !h.tick().is_empty() {}
        let after = next_brief(&h, "one");
        assert_eq!(section(&after, UNSTARTED_PART), "", "{wake}: {after}");
    }
}

/// Posts written after a prompt took its `shown_seq`, while it is built, are
/// left to the next prompt, the ones past the cap too: listed in both, they
/// would be told twice.
#[test]
fn a_post_written_while_a_prompt_is_built_is_listed_only_by_the_next() {
    let h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let run = h.settled_park(t1);
    let early = fyi(&h, None, "before the prompt");
    let read_at = h.store.write_seq().unwrap();
    let body = "x".repeat(140);
    let raced: Vec<i64> = (0..30).map(|_| fyi(&h, None, &body)).collect();

    let only_early = format!("- P-{early} in thread P-{early} from surveyor: before the prompt\n");
    let brief = h.fresh_at(run, read_at);
    let text = brief.text();
    assert_eq!(
        section(&text, UNSTARTED_PART).trim_end(),
        only_early.trim_end()
    );
    let row = h.row(run);
    let held = h.store.role_session(row.session_id.unwrap()).unwrap();
    let last = crate::brief::Resuming {
        id: run,
        end_reason: "settled".to_string(),
        ended_at: row.ended_at.unwrap(),
        session: held.id,
        shown_seq: held.shown_seq.unwrap(),
        read_at,
        shown_event: held.shown_event,
        shown_action: 0,
        fixed_hash: held.fixed_hash,
    };
    let subject = Subject::parse(&row.subject).unwrap();
    let role = h.config.role(ROLE);
    let prompt =
        crate::brief::resume_prompt(&h.store, ROLE, &role, &brief, subject, &last).unwrap();
    assert_eq!(
        section(&prompt, UNSTARTED_PART).trim_end(),
        only_early.trim_end()
    );

    // The prompt recorded `read_at`: the next lists the rest, once.
    h.store
        .record_prompt(held.id, read_at, held.shown_event, 0, "", "job")
        .unwrap();
    let next = next_brief(&h, "two");
    let listed = section(&next, UNSTARTED_PART);
    let newest = raced.last().unwrap();
    assert!(listed.starts_with(&format!("- P-{newest} in ")), "{listed}");
    assert!(listed.contains(" more; `yard read --for"), "{listed}");
    assert!(!listed.contains("before the prompt"), "{listed}");
    let after = next_brief(&h, "three");
    assert_eq!(section(&after, UNSTARTED_PART), "", "{after}");
}

/// A firing's restart shares no session with it and is sent one line when
/// nothing informs the role; with an unshown post the usual prompt follows.
#[test]
fn the_restart_of_a_run_with_its_own_session_lists_an_unstarted_post_once() {
    for end in [EndReason::Timeout, EndReason::Unsettled] {
        let h = harness("activation_max_minutes = 10");
        h.jobs.resumable();
        h.jobs.hold(true);
        h.store.start_yardd_run_of("before").unwrap();
        h.store
            .add_commitment(ROLE, "deploy:done", "water the plants", 30)
            .unwrap();
        h.store.start_yardd_run_of("after").unwrap();
        let [first] = h.tick().try_into().unwrap();
        let post = fyi(&h, None, "Read this later");
        match end {
            EndReason::Timeout => h.clock.advance(Duration::from_secs(10 * 60)),
            _ => h.jobs.hold(false),
        }
        let [next] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(end));
        assert!(h.row(next).resumed, "{end:?}");
        let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
        let line = match end {
            EndReason::Timeout => "Your last session stopped (",
            _ => "C-",
        };
        assert!(prompt.starts_with(line), "{prompt}");
        let listed = section(&prompt, UNSTARTED_PART);
        assert!(
            listed.starts_with(&format!("- P-{post} in thread")),
            "{end:?}: {prompt}"
        );
        h.jobs.hold(false);
        while !h.tick().is_empty() {}
        let after = next_brief(&h, "one");
        assert_eq!(section(&after, UNSTARTED_PART), "", "{end:?}: {after}");
    }
}

/// A self-improvement run's restart stays one line and leaves the post to
/// the role's next other run (D-1464-1).
#[test]
fn the_restart_of_an_improve_run_leaves_an_unstarted_post_unshown() {
    let h = harness("activation_max_minutes = 10");
    h.jobs.resumable();
    h.jobs.hold(true);
    let improve = Subject::parse("improve").unwrap();
    h.store.start_activation(ROLE, improve, "owner").unwrap();
    h.tick();
    let post = fyi(&h, None, "Read this later");
    h.clock.advance(Duration::from_secs(10 * 60));
    h.tick();
    let [(_, prompt)] = h.jobs.resumed().try_into().unwrap();
    assert!(!prompt.contains("## "), "{prompt}");
    h.jobs.hold(false);
    while !h.tick().is_empty() {}
    let next = next_brief(&h, "one");
    let listed = section(&next, UNSTARTED_PART);
    assert!(listed.starts_with(&format!("- P-{post} in ")), "{next}");
}

/// `sender`'s reply to `root` that names nobody.
fn unnamed(h: &Harness, sender: &str, root: i64) -> Result<i64, crate::store::StoreError> {
    let new = NewPost {
        sender: sender.to_string(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "Done".to_string(),
    };
    h.store
        .write_post_fyi(&new, &[], &[], (None, None), None, None, &[])
        .map(|post| post.id)
}

#[test]
fn a_reply_naming_nobody_is_listed_for_the_other_roles_in_the_thread() {
    let h = harness("");
    let root = fyi(&h, None, "Watch the queue");
    next_brief(&h, "one");
    let reply = unnamed(&h, "surveyor", root).unwrap();
    assert!(h.tick().is_empty());
    let brief = next_brief(&h, "two");
    let listed = section(&brief, UNSTARTED_PART);
    assert!(
        listed.contains(&format!(
            "- P-{reply} in thread P-{root} from surveyor: Done\n"
        )),
        "{brief}"
    );
}

#[test]
fn a_lone_roles_unnamed_reply_is_taken_in_a_thread_yardd_wrote() {
    let h = harness("");
    let alert = h.post("yardd", ROLE, PostKind::Alert, None);
    unnamed(&h, ROLE, alert).unwrap();
    assert!(h.store.alert_delivery_answered(alert).unwrap());

    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    let park = h.store.old_park_root(t1).unwrap();
    unnamed(&h, ROLE, park).unwrap();

    let own = h.post(ROLE, "owner", PostKind::Post, None);
    let refused = unnamed(&h, ROLE, own).unwrap_err().to_string();
    assert!(refused.contains("reach nobody"), "{refused}");
}

/// t-1472: a resumed session's prompt keeps to its subject's ticket as a
/// fresh brief does, and the unstarted posts are listed still.
#[test]
fn a_resumed_prompt_keeps_to_its_ticket_and_still_lists_an_unstarted_post() {
    let mut h = harness("");
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    let t2 = ticket(&h.store, "two", &[]).id;
    h.settled_park(t1);
    h.jobs.hold(true);
    h.park(t2);
    let [other] = h.tick().try_into().unwrap();
    h.writing(Some(other));
    let kept = h.post_on(ROLE, "surveyor", t1);
    let unrelated = h.post_on(ROLE, "surveyor", t2);
    h.writing(None);
    let post = fyi(&h, None, "Read this later");
    let prompt = h.resumed_park(t1);
    let headlines = section(&prompt, crate::brief::HEADLINES);
    assert!(
        headlines.contains(&format!("topic opened P-{kept}")),
        "{prompt}"
    );
    assert!(!headlines.contains(&format!("P-{unrelated}")), "{prompt}");
    let listed = section(&prompt, UNSTARTED_PART);
    assert!(
        listed.contains(&format!("- P-{post} in thread")),
        "{prompt}"
    );
    let factory = section(&prompt, "The factory now");
    assert!(!factory.contains("t-2"), "{prompt}");
    assert!(factory.contains("1 parked,"), "{prompt}");
}

/// The item yardd sends the role for the owner's reaction to `post`.
fn reacted(h: &Harness, post: i64) -> i64 {
    h.store.react(post, "owner", "+1").unwrap();
    h.clock.advance(Duration::from_secs(5));
    let [item] = h.store.send_reactions().unwrap().try_into().unwrap();
    item.id
}

/// A question of the role's to the owner, or a major decision of its to
/// surveyor.
fn asked(h: &Harness, kind: PostKind) -> i64 {
    let major = kind == PostKind::Decision;
    let to = if major { "surveyor" } else { "owner" };
    let new = NewPost {
        sender: ROLE.to_string(),
        addressee: Some(to.to_string()),
        kind,
        ticket: Some(ticket(&h.store, "subject", &[]).id),
        reply_to: None,
        body: "Shall it merge?".to_string(),
    };
    let reach = crate::store::NewReach {
        major,
        ..Default::default()
    };
    let reach = major.then_some(&reach);
    h.store
        .new_post_with(&new, &[], (None, None), reach)
        .unwrap()
        .id
}

fn answered(h: &Harness, from: &str, kind: PostKind, to: i64, body: &str) {
    let new = NewPost {
        sender: from.to_string(),
        addressee: None,
        kind,
        ticket: None,
        reply_to: Some(to),
        body: body.to_string(),
    };
    h.store.new_post(&new).unwrap();
}

/// t-1794: a reaction to a post that waits for no answer starts nothing,
/// on this tick or a later one, and the next brief lists its item once,
/// under the thread of the post it is about.
#[test]
fn a_reaction_to_a_post_that_waits_for_nothing_is_listed_once_in_the_next_brief() {
    for case in ["plain", "plain reply", "answered", "ratified"] {
        let h = harness("wake_on = [\"post:post\"]");
        let root = match case {
            "plain" | "plain reply" => h.post(ROLE, "surveyor", PostKind::Post, None),
            "answered" => {
                let root = asked(&h, PostKind::Question);
                answered(&h, "owner", PostKind::Answer, root, "yes");
                root
            }
            _ => {
                let root = asked(&h, PostKind::Decision);
                answered(
                    &h,
                    "surveyor",
                    PostKind::Post,
                    root,
                    &format!("RATIFIED {root}"),
                );
                root
            }
        };
        let post = match case {
            "plain reply" => h.post(ROLE, "", PostKind::Post, Some(root)),
            _ => root,
        };
        while !h.tick().is_empty() {}
        let rows = h.rows().len();
        let item = reacted(&h, post);
        assert!(h.tick().is_empty(), "{case}");
        h.clock.advance(Duration::from_secs(600));
        assert!(h.tick().is_empty(), "{case}");
        assert_eq!(h.rows().len(), rows, "{case}");

        let brief = next_brief(&h, "one");
        let line = format!("- P-{item} in thread P-{root} from yardd: owner reacted +1 to ");
        let listed = section(&brief, UNSTARTED_PART);
        assert_eq!(listed.matches(&line).count(), 1, "{case}: {brief}");
        let after = next_brief(&h, "two");
        assert_eq!(section(&after, UNSTARTED_PART), "", "{case}: {after}");
    }
}

#[test]
fn a_reaction_to_a_post_that_waits_for_an_answer_starts_its_author() {
    for kind in [PostKind::Question, PostKind::Decision] {
        let h = harness("");
        let post = asked(&h, kind);
        while !h.tick().is_empty() {}
        let rows = h.rows().len();
        let item = reacted(&h, post);
        assert_eq!(h.tick().len(), 1, "{kind:?}");
        let brief = h.jobs.started().last().unwrap().brief.clone();
        assert!(brief.contains("owner reacted +1 to"), "{kind:?}: {brief}");
        assert_eq!(section(&brief, UNSTARTED_PART), "", "{kind:?}");
        assert_eq!(h.rows()[rows].subject, format!("due:P-{item}"));
    }
}

/// The item is no arrival either: a run waiting on what it wrote ends
/// `waiting`, not `unsettled` and restarted.
#[test]
fn a_reaction_that_starts_nothing_does_not_unsettle_a_waiting_run() {
    let mut h = harness("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let update = h.post(ROLE, "surveyor", PostKind::Post, None);
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    h.alert_on(t1);
    h.writing(None);
    h.clock.advance(Duration::from_secs(60));
    reacted(&h, update);
    assert!(!h.row(id).again);
    h.jobs.hold(false);
    assert!(h.tick().is_empty());
    assert_eq!(h.row(id).end_reason, Some(crate::store::EndReason::Waiting));
}
