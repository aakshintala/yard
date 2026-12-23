//! `--fyi` (t-1464): a post that informs the role without starting it, and
//! the next brief that lists it.

use super::*;
use crate::brief::UNSTARTED_PART;

/// Surveyor's post with `--fyi` naming the role: a root to the owner, or a
/// reply to `reply_to`.
fn fyi(h: &Harness, reply_to: Option<i64>, body: &str) -> i64 {
    let new = NewPost {
        sender: "surveyor".to_string(),
        addressee: reply_to.is_none().then(|| "owner".to_string()),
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
