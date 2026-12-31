//! Which role posts in a thread start a subscriber (t-1465): `flywheel`
//! activates and reads; `surveyor` and `chief` are configured roles that
//! only write.

use super::*;
use crate::brief::UNSTARTED_PART;
use crate::store::{Declare, PostReach};

const SENDER: &str = "surveyor";
const THIRD: &str = "chief";

/// The tables of [`SENDER`] and [`THIRD`].
fn others() -> String {
    [SENDER, THIRD]
        .map(|name| {
            format!(
                "\n[roles.{name}]\ncharter = {{CHARTER}}\nactivations = false\n\
                 model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n"
            )
        })
        .concat()
}

fn three(extra: &str) -> Harness {
    harness(&format!("{extra}\n{}", others()))
}

/// A post of `kind` naming `to`: a root with its addressee first, or a
/// reply with each as a `--to` name.
fn write(h: &Harness, from: &str, kind: PostKind, reply_to: Option<i64>, to: &[&str]) -> i64 {
    let new = NewPost {
        sender: from.to_string(),
        addressee: reply_to.is_none().then(|| to[0].to_string()),
        kind,
        ticket: None,
        reply_to,
        body: "hello".to_string(),
    };
    let tags: Vec<String> = match reply_to {
        Some(_) => to.iter().map(|name| name.to_string()).collect(),
        None => Vec::new(),
    };
    h.store
        .write_post_fyi(&new, &tags, &[], (None, None), None, None, &[])
        .unwrap()
        .id
}

fn reply(h: &Harness, from: &str, to_post: i64, to: &[&str]) -> i64 {
    write(h, from, PostKind::Post, Some(to_post), to)
}

/// A thread the role follows and no post of it names the role.
fn followed(h: &Harness) -> i64 {
    let root = write(h, SENDER, PostKind::Post, None, &["owner"]);
    h.store.subscribe_topic(root, ROLE).unwrap();
    root
}

/// End every queued and running run.
fn drain(h: &Harness) {
    h.jobs.hold(false);
    while !h.tick().is_empty() {}
}

/// Whether `write` queues a run of the role; the run is then ended.
fn starts(h: &Harness, write: impl FnOnce() -> i64) -> bool {
    drain(h);
    let before = h.rows().len();
    write();
    let started = h.rows().len() > before;
    drain(h);
    started
}

#[test]
fn a_wait_declared_on_an_owner_answer_wakes_for_the_writer() {
    let h = three("");
    let question = write(&h, ROLE, PostKind::Question, None, &["owner"]);
    h.jobs.hold(true);
    let answer = h.post("owner", ROLE, PostKind::Answer, Some(question));
    let [id] = h.tick().try_into().unwrap();
    h.store
        .declare_activation_end(id, &Declare::WaitingOn(SENDER.to_string()), "asked")
        .unwrap();
    drain(&h);
    assert!(starts(&h, || reply(&h, SENDER, answer, &[])));
}

#[test]
fn a_roles_post_that_names_the_role_starts_it() {
    let h = three("");
    assert!(starts(&h, || write(
        &h,
        SENDER,
        PostKind::Post,
        None,
        &[ROLE]
    )));
    let root = followed(&h);
    assert!(starts(&h, || reply(&h, SENDER, root, &[ROLE])));
}

#[test]
fn a_reply_to_the_roles_question_decision_or_post_naming_the_writer_starts_it() {
    let h = three("");
    let question = write(&h, ROLE, PostKind::Question, None, &["owner"]);
    assert!(starts(&h, || reply(&h, SENDER, question, &[])));
    let decision = write(&h, ROLE, PostKind::Decision, None, &["owner"]);
    assert!(starts(&h, || reply(&h, SENDER, decision, &[])));
    let asked = write(&h, ROLE, PostKind::Post, None, &[SENDER]);
    assert!(starts(&h, || reply(&h, SENDER, asked, &[])));
    // Named is the writer of the reply, not some other role.
    assert!(!starts(&h, || reply(&h, THIRD, asked, &[])));
    // A post of the role that names nobody who replies.
    let told = write(&h, ROLE, PostKind::Post, None, &["owner"]);
    assert!(!starts(&h, || reply(&h, SENDER, told, &[])));
}

/// The role's run on `root`, ended declaring a wait on `on`, or settled.
fn run_on(h: &Harness, root: i64, on: Option<&str>) {
    drain(h);
    h.jobs.hold(true);
    reply(h, SENDER, root, &[ROLE]);
    let [id] = h.tick().try_into().unwrap();
    if let Some(on) = on {
        let declare = Declare::WaitingOn(on.to_string());
        h.store
            .declare_activation_end(id, &declare, "asked")
            .unwrap();
    }
    h.clock.advance(Duration::from_secs(1));
    drain(h);
}

#[test]
fn a_declared_wait_on_the_writer_starts_the_role_until_a_later_run_ends_otherwise() {
    let h = three("");
    let root = followed(&h);
    assert!(!starts(&h, || reply(&h, SENDER, root, &[])));
    run_on(&h, root, Some(SENDER));
    assert!(!starts(&h, || reply(&h, THIRD, root, &[])));
    assert!(starts(&h, || reply(&h, SENDER, root, &[])));
    // That run ended without a wait, which ends the earlier one.
    assert!(!starts(&h, || reply(&h, SENDER, root, &[])));
}

/// A run on another subject that opened the thread posted in it.
#[test]
fn a_declared_wait_of_the_run_that_opened_the_thread_counts() {
    let mut h = three("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [id] = h.tick().try_into().unwrap();
    h.writing(Some(id));
    let root = write(&h, ROLE, PostKind::Post, None, &["owner"]);
    h.writing(None);
    let declare = Declare::WaitingOn(SENDER.to_string());
    h.store
        .declare_activation_end(id, &declare, "asked")
        .unwrap();
    h.end_all(&[t1]);
    assert!(starts(&h, || reply(&h, SENDER, root, &[])));
}

#[test]
fn a_third_roles_reply_naming_nobody_starts_nothing_and_the_next_run_lists_it() {
    let h = three("");
    let root = followed(&h);
    let post = reply(&h, THIRD, root, &[]);
    assert!(h.rows().is_empty());
    assert!(h.tick().is_empty());

    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.hold(true);
    h.park(t1);
    let [_] = h.tick().try_into().unwrap();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    let listed = section(&brief, UNSTARTED_PART);
    assert!(
        listed.contains(&format!("- P-{post} in thread P-{root}")),
        "{brief}"
    );
}

/// Whether the brief of the role's next run, on another subject, lists `post`.
fn next_run_lists(h: &Harness, post: i64) -> bool {
    drain(h);
    let other = ticket(&h.store, "another subject", &[]).id;
    h.jobs.hold(true);
    h.park(other);
    let [_] = h.tick().try_into().unwrap();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    section(&brief, UNSTARTED_PART).contains(&format!("- P-{post} in thread"))
}

#[test]
fn a_role_with_no_budget_is_listed_a_post_that_does_not_concern_it() {
    let h = build(&others());
    assert_eq!(h.config.role(ROLE).max_tokens_per_day, None);
    let root = followed(&h);
    let post = reply(&h, THIRD, root, &[]);
    assert!(h.rows().is_empty());

    // The owner starts the role, on another subject.
    write(&h, "owner", PostKind::Decision, None, &[ROLE]);
    h.jobs.hold(true);
    let [_] = h.tick().try_into().unwrap();
    let brief = h.jobs.started().last().unwrap().brief.clone();
    let listed = section(&brief, UNSTARTED_PART);
    assert!(
        listed.contains(&format!("- P-{post} in thread P-{root}")),
        "{brief}"
    );
}

#[test]
fn a_post_in_a_thread_with_a_session_attached_is_listed_unless_it_concerns_the_role() {
    for named in [false, true] {
        let h = three("");
        let root = followed(&h);
        h.store.attach_topic(root, THIRD).unwrap();
        let to: &[&str] = if named { &[ROLE] } else { &[] };
        let post = reply(&h, SENDER, root, to);
        assert!(h.rows().is_empty());
        // Named, only the attached session kept it from starting (D-1464-1).
        assert_eq!(next_run_lists(&h, post), !named);
    }
}

#[test]
fn a_post_in_a_park_is_listed_for_a_subscriber_it_does_not_start() {
    // Settled: the park starts nothing, its taker included.
    let h = three("");
    let t1 = ticket(&h.store, "one", &[]).id;
    h.park(t1);
    drain(&h);
    let park = h.store.old_park_root(t1).unwrap();
    h.store.unpark(t1, "owner", || Ok(())).unwrap();
    drain(&h);
    assert!(!h.store.topic(park).unwrap().open);
    let before = h.rows().len();
    let post = reply(&h, SENDER, park, &[ROLE]);
    assert_eq!(h.rows().len(), before);
    assert!(next_run_lists(&h, post));

    // Open, with another role its taker.
    let h = three("");
    let t1 = ticket(&h.store, "one", &[]).id;
    let parked = json!({"step": "build", "reason": "job_failed", "for": SENDER});
    h.store.append_event(t1, "parked", &parked).unwrap();
    let park = h.store.old_park_root(t1).unwrap();
    let topic = h.store.topic(park).unwrap();
    assert!(topic.open && topic.root.addressee == SENDER);
    h.store.subscribe_topic(park, ROLE).unwrap();
    let post = reply(&h, THIRD, park, &[]);
    assert!(h.rows().is_empty());
    assert!(next_run_lists(&h, post));
}

#[test]
fn a_queued_or_running_run_goes_again_only_for_a_post_that_would_start_it() {
    for running in [false, true] {
        for named in [false, true] {
            let h = three("");
            let root = followed(&h);
            h.jobs.hold(true);
            reply(&h, SENDER, root, &[ROLE]);
            if running {
                h.tick();
            }
            let [row] = h.rows().try_into().unwrap();
            let to: &[&str] = if named { &[ROLE] } else { &[] };
            reply(&h, THIRD, root, to);
            assert_eq!(h.rows().len(), 1);
            if !running {
                // A queued run has not read the thread: it needs no second go.
                assert!(!h.row(row.id).again);
                continue;
            }
            // The run ends before the post reaches its session.
            h.store
                .declare_activation_end(row.id, &Declare::Settled, "done")
                .unwrap();
            h.jobs.hold(false);
            h.tick();
            assert_eq!(h.rows().len(), 1 + usize::from(named), "named: {named}");
        }
    }
}

#[test]
fn owner_and_yardd_posts_and_a_root_to_all_still_start_a_subscriber() {
    let h = three("");
    let root = followed(&h);
    assert!(starts(&h, || reply(&h, "owner", root, &[ROLE])));
    assert!(starts(&h, || write(
        &h,
        "owner",
        PostKind::Decision,
        None,
        &[ROLE]
    )));
    let question = write(&h, ROLE, PostKind::Question, None, &["owner"]);
    drain(&h);
    assert!(starts(&h, || write(
        &h,
        "owner",
        PostKind::Answer,
        Some(question),
        &[]
    )));
    assert!(starts(&h, || reply(&h, "yardd", root, &[])));
    assert!(starts(&h, || write(
        &h,
        SENDER,
        PostKind::Post,
        None,
        &["all"]
    )));
    // An alert starts its role from the sweep that delivers it.
    drain(&h);
    h.jobs.hold(true);
    write(&h, "yardd", PostKind::Alert, None, &[ROLE]);
    h.clock.advance(Duration::from_secs(600));
    assert_eq!(h.tick().len(), 1);
}

#[test]
fn a_reaction_does_not_start_the_posts_writer() {
    let h = three("");
    let post = write(&h, ROLE, PostKind::Post, None, &["owner"]);
    drain(&h);
    h.store.react(post, "owner", "+1").unwrap();
    h.clock.advance(DAY);
    assert!(!starts(&h, || {
        h.store.send_reactions().unwrap();
        post
    }));
}

/// A `wake_on` match and a commitment are the role's own asks: they fire on
/// a post the rule would not start it for.
#[test]
fn the_roles_wake_and_commitment_still_fire_on_a_post_that_names_nobody() {
    for wake in [true, false] {
        let h = three(if wake {
            "wake_on = [\"post:post\"]"
        } else {
            ""
        });
        let root = followed(&h);
        if !wake {
            h.store
                .add_commitment(ROLE, "post:post", "read posts", 30)
                .unwrap();
        }
        // A `post:` trigger takes posts to the role or to `all`.
        reply(&h, THIRD, root, &[]);
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        assert!(h.row(id).subject.starts_with("due:"), "{wake}");
    }
}

#[test]
fn a_roles_post_says_whom_it_starts_and_who_reads_it_later() {
    let h = three("");
    let root = followed(&h);
    h.store.subscribe_topic(root, THIRD).unwrap();
    let reach = |post: i64| {
        let post = h.store.post(post).unwrap();
        h.store.post_reach(&post).unwrap()
    };
    let expect = |starts: &[&str], later: &[&str]| {
        Some(PostReach {
            starts: starts.iter().map(|name| name.to_string()).collect(),
            reads_later: later.iter().map(|name| name.to_string()).collect(),
        })
    };
    assert_eq!(
        reach(reply(&h, THIRD, root, &[])),
        expect(&[], &[ROLE, SENDER])
    );
    // A role already queued is still one the post starts.
    reply(&h, THIRD, root, &[ROLE]);
    assert_eq!(
        reach(reply(&h, THIRD, root, &[ROLE])),
        expect(&[ROLE], &[SENDER])
    );
    assert_eq!(reach(reply(&h, "owner", root, &[])), None);
}
