//! `yard ticket hold --merge-only --until` (`docs/design/move.md`, section 3,
//! Merge holds).

use super::park_until_tests::{
    park_another, post, reopened, running, runs_of_surveyor, stoppable, surveyor,
};
use super::*;
use crate::store::{PostKind, TICKET_MERGE_HOLD};

/// `surveyor` holds the merge of `ticket` until `until`.
fn hold(world: &deploy_tests::World, ticket: TicketId, until: &str) -> Result<Output, Failure> {
    let id = ticket.to_string();
    let args = [
        "ticket",
        "hold",
        &id,
        "--merge-only",
        "--why",
        "wait",
        "--until",
        until,
        "--by",
        "surveyor",
    ];
    world.send_as(surveyor(), &args)
}

fn settle(store: &Store) {
    store.settle_merge_holds(&["lane-b".to_string()]).unwrap();
}

fn close(store: &Store, ticket: TicketId) {
    store
        .close_or_request(
            ticket,
            None,
            "close.requested",
            &serde_json::json!({"by": "owner", "reason": "not wanted"}),
            || Ok(()),
        )
        .unwrap();
}

/// The posts yardd sent `surveyor` about `ticket`.
fn told(store: &Store, ticket: TicketId) -> Vec<String> {
    let filter = crate::store::PostFilter {
        addressee: "surveyor",
        after: 0,
        kind: Some(PostKind::Post),
        open_questions: false,
    };
    let posts = store.read_posts(&filter).unwrap();
    posts
        .into_iter()
        .filter(|post| post.sender == "yardd" && post.ticket == Some(ticket))
        .map(|post| post.body)
        .collect()
}

#[test]
fn a_fired_until_clears_the_hold_with_no_run_after_a_restart() {
    let (world, ticket) = stoppable("hold-fires");
    let other = running(&world, "two");
    let until = format!("ticket:{other}:parked");
    let said = hold(&world, ticket, &until).unwrap().text;
    let clears = format!("merge hold clears when {until}");
    assert!(said.contains(&clears), "{said}");

    let store = reopened(&world);
    settle(&store);
    assert!(store.merge_hold(ticket).unwrap().is_some());
    park_another(&store, other);

    let store = reopened(&world);
    settle(&store);
    assert!(store.merge_hold(ticket).unwrap().is_none());
    let last = store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, TICKET_MERGE_HOLD);
    assert_eq!(
        last.payload,
        serde_json::json!({"by": "yardd", "set": false, "why": null, "until": until})
    );
    assert_eq!(runs_of_surveyor(&store, ticket), 0);
}

#[test]
fn a_fact_met_before_a_restart_still_clears_the_hold() {
    let (world, ticket) = stoppable("hold-facts");
    let other = running(&world, "two");
    let third = running(&world, "three");
    hold(&world, ticket, "host:lane-b:free").unwrap();
    hold(&world, other, "deploy:done").unwrap();
    hold(&world, third, &format!("ticket:{other}:ci_ended")).unwrap();
    let store = reopened(&world);
    assert!(store.ci_waits().unwrap().contains(&other));
    store.fire_host_free("lane-b").unwrap();
    store.fire_ci_ends(other, "CI passed").unwrap();
    store.start_yardd_run_of("next").unwrap();

    let store = reopened(&world);
    settle(&store);
    assert!(store.merge_hold(ticket).unwrap().is_none());
    assert!(store.merge_hold(third).unwrap().is_none());
    assert!(!store.ci_waits().unwrap().contains(&other));
}

#[test]
fn a_refused_until_sets_no_hold() {
    let (world, ticket) = stoppable("hold-refused");
    let store = reopened(&world);
    let gone = crate::store::testing::ticket(&store, "gone", &[]).id;
    close(&store, gone);
    let asked = post(&store, PostKind::Question, None, None);
    store
        .new_post(&crate::store::NewPost {
            sender: "owner".to_string(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(asked),
            body: "yes".to_string(),
        })
        .unwrap();
    for (until, why) in [
        (format!("question:{asked}:answered"), "happened already"),
        (format!("ticket:{gone}:merged"), "can no longer happen"),
        (format!("ticket:{ticket}:merged"), "the merge of"),
        ("every:1h".to_string(), "one-shot"),
        ("host:nowhere:free".to_string(), "can no longer happen"),
    ] {
        let answer = hold(&world, ticket, &until);
        let said = format!("{:?}", answer.expect_err(&until));
        assert!(said.contains(why), "{until}: {said}");
        assert!(store.merge_hold(ticket).unwrap().is_none(), "{until}");
    }
}

#[test]
fn a_hold_whose_trigger_can_no_longer_fire_stays_with_a_post() {
    let (world, ticket) = stoppable("hold-never");
    let other = running(&world, "two");
    let waited = crate::store::testing::ticket(&world.store, "waited", &[]).id;
    let until = format!("ticket:{waited}:merged");
    hold(&world, ticket, &until).unwrap();
    hold(&world, other, &format!("ticket:{waited}:ci_ended")).unwrap();
    let store = reopened(&world);
    close(&store, waited);
    settle(&store);
    settle(&store);
    for held in [ticket, other] {
        assert!(store.merge_hold(held).unwrap().is_some());
        let told = told(&store, held);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("can no longer fire"), "{told:?}");
        assert_eq!(runs_of_surveyor(&store, held), 1);
    }
    let shown = world
        .send(&["ticket", "show", &ticket.to_string()])
        .unwrap()
        .text;
    assert!(
        shown.contains(&format!("merge hold stays: {until} can no longer fire")),
        "{shown}"
    );
}

#[test]
fn a_hold_set_again_drops_the_earlier_trigger() {
    let (world, ticket) = stoppable("hold-replaced");
    hold(&world, ticket, "host:lane-b:free").unwrap();
    let store = reopened(&world);
    store
        .set_merge_hold(ticket, true, "designer", Some("still"))
        .unwrap();
    assert_eq!(store.merge_hold_until(ticket).unwrap(), None);
    store.fire_host_free("lane-b").unwrap();
    settle(&store);
    assert!(store.merge_hold(ticket).unwrap().is_some());
}
