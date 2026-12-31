//! Which roles the owner's reply in a thread starts (console-api.md, Who
//! gets a post; t-3019), who has it in "For your information" instead, and
//! what follows from that for running activations and silent roles.

use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::store::commitments::YARDD;
use crate::store::testing::store;
use crate::store::{NewPost, OWNER, ParkRouting, PostKind};
use crate::values::clock::fake::FakeClock;

const A: &str = "surveyor";
const B: &str = "flywheel";
const C: &str = "switchyard";
/// A configured role with no activations.
const CHIEF: &str = "chief";

fn set_up() -> (Store, Arc<FakeClock>) {
    let (store, clock) = store();
    let mut routing = ParkRouting {
        roles: [A, B, C, CHIEF].map(String::from).to_vec(),
        unknown_filer: A.to_string(),
        ..store.routing.clone()
    };
    for role in [A, B, C] {
        routing.activating.insert(
            role.to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 3,
                max_tokens_per_day: Some(1_000_000),
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        routing.starting.push(role.to_string());
    }
    (store.with_routing(routing), clock)
}

fn new(sender: &str, to: Option<&str>, reply_to: Option<i64>) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: to.map(str::to_string),
        kind: PostKind::Post,
        ticket: None,
        reply_to,
        body: "Words.".to_string(),
    }
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// A thread opened by `from` to `to`, tagging `tags`.
fn thread(store: &Store, from: &str, to: &str, tags: &[&str]) -> i64 {
    store
        .new_post_tagged(&new(from, Some(to), None), &names(tags))
        .unwrap()
        .id
}

/// A's thread to C, which B is in too.
fn three(store: &Store) -> i64 {
    thread(store, A, C, &[B])
}

fn post(store: &Store, from: &str, root: i64, tags: &[&str]) -> i64 {
    store
        .new_post_tagged(&new(from, None, Some(root)), &names(tags))
        .unwrap()
        .id
}

/// End every queued activation, so the next post's starts show.
fn drain(store: &Store) {
    for row in store.activations(None, None).unwrap() {
        if row.state == ActivationState::Queued {
            store.stop_activation(row.id).unwrap();
        }
    }
}

/// The roles with a queued activation, then those `post` records as "For
/// your information", each in name order.
fn outcome(store: &Store, post: i64) -> (Vec<String>, Vec<String>) {
    let mut started: Vec<String> = store
        .activations(None, None)
        .unwrap()
        .into_iter()
        .filter(|row| row.state == ActivationState::Queued)
        .map(|row| row.role)
        .collect();
    started.sort();
    let mut statement = store
        .conn
        .prepare("SELECT role FROM fyi_unstarted WHERE post = ?1 ORDER BY role")
        .unwrap();
    let listed = statement
        .query_map([post], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    (started, listed)
}

/// What the owner's reply does: who it starts and who it is listed for.
fn says(store: &Store, root: i64, tags: &[&str], quote: Option<i64>) -> (Vec<String>, Vec<String>) {
    drain(store);
    let id = store.with_quote(quote, || post(store, OWNER, root, tags));
    outcome(store, id)
}

fn expect(started: &[&str], listed: &[&str]) -> (Vec<String>, Vec<String>) {
    (names(started), names(listed))
}

/// Run `role` on the thread; it declares it waits on the owner.
fn waits(store: &Store, role: &str, root: i64) {
    let run = running(store, role, root);
    store
        .declare_activation_end(run.id, &Declare::WaitingOn(OWNER.to_string()), "asked")
        .unwrap();
    store
        .end_activation(run.id, Exit::Job { succeeded: true }, &Ended::default())
        .unwrap();
}

fn running(store: &Store, role: &str, root: i64) -> Activation {
    drain(store);
    let subject = Subject::parse(&format!("topic:{root}")).unwrap();
    let row = store.start_activation(role, subject, OWNER).unwrap();
    let started = Started {
        key: row.job_key(),
        ..Started::default()
    };
    store.mark_running(row.id, &started).unwrap()
}

#[test]
fn tags_start_only_the_tagged_and_all_starts_every_role() {
    let (store, _) = set_up();
    let root = three(&store);
    assert_eq!(says(&store, root, &[B], None), expect(&[B], &[A, C]));
    // `all` reaches the store as every role's name (console-api.md, Tags).
    assert_eq!(
        says(&store, root, &[A, B, C], None),
        expect(&[B, A, C], &[])
    );
    // A tag wins over a quote of another role.
    let by_a = post(&store, A, root, &[]);
    assert_eq!(says(&store, root, &[C], Some(by_a)), expect(&[C], &[B, A]));
}

#[test]
fn a_quote_starts_its_writer_and_a_quote_of_no_role_goes_to_the_lead() {
    let (store, _) = set_up();
    let root = three(&store);
    let by_b = post(&store, B, root, &[]);
    let by_yardd = post(&store, YARDD, root, &[]);
    // The last role post is A's, not the root's addressee's.
    let by_a = post(&store, A, root, &[]);
    assert_eq!(says(&store, root, &[], Some(by_b)), expect(&[B], &[A, C]));
    // The owner's quoting post now points at B.
    assert_eq!(
        says(&store, root, &[], Some(by_yardd)),
        expect(&[B], &[A, C])
    );
    let by_a_again = post(&store, A, root, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[A], &[B, C]));
    let by_owner = post(&store, OWNER, root, &[]);
    assert_eq!(
        says(&store, root, &[], Some(by_owner)),
        expect(&[A], &[B, C])
    );
    assert!(by_a < by_a_again);
}

#[test]
fn an_untagged_follow_up_stays_with_the_tagged_role_that_has_not_posted() {
    let (store, _) = set_up();
    let root = three(&store);
    post(&store, OWNER, root, &[B]);
    assert_eq!(says(&store, root, &[], None), expect(&[B], &[A, C]));
}

#[test]
fn a_role_with_no_activations_ends_the_search_and_nothing_starts() {
    let (store, _) = set_up();
    let root = three(&store);
    post(&store, OWNER, root, &[CHIEF]);
    post(&store, A, root, &[]);
    let by_chief = post(&store, CHIEF, root, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[], &[B, A, C]));
    post(&store, A, root, &[]);
    assert_eq!(
        says(&store, root, &[], Some(by_chief)),
        expect(&[], &[B, A, C])
    );
}

#[test]
fn a_drop_in_does_not_take_over_but_a_reply_to_the_owner_does() {
    let (store, _) = set_up();
    let root = thread(&store, OWNER, "all", &[]);
    let by_a = post(&store, A, root, &[]);
    post(&store, B, by_a, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[A], &[B]));
    let owner = post(&store, OWNER, root, &[]);
    post(&store, B, owner, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[B], &[A]));

    let root = thread(&store, B, OWNER, &[]);
    post(&store, A, root, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[B], &[A]));
}

#[test]
fn an_owner_tag_or_quote_qualifies_later_role_posts() {
    let (store, _) = set_up();
    let root = thread(&store, OWNER, "all", &[]);
    let by_a = post(&store, A, root, &[]);
    post(&store, B, by_a, &[]);
    post(&store, OWNER, root, &[B]);
    post(&store, A, root, &[]);
    post(&store, B, by_a, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[B], &[A]));

    let root = thread(&store, OWNER, "all", &[]);
    let by_a = post(&store, A, root, &[]);
    let by_b = post(&store, B, by_a, &[]);
    store.with_quote(Some(by_b), || post(&store, OWNER, root, &[]));
    post(&store, A, root, &[]);
    post(&store, B, by_a, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[B], &[A]));
}

#[test]
fn a_role_waiting_on_the_owner_starts_as_well_unless_fyi_names_it() {
    let (store, _) = set_up();
    let root = three(&store);
    waits(&store, C, root);
    assert_eq!(says(&store, root, &[B], None), expect(&[B, C], &[A]));
    drain(&store);
    let fyi = store
        .write_post_fyi(
            &new(OWNER, None, Some(root)),
            &names(&[B]),
            &names(&[C]),
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    assert_eq!(outcome(&store, fyi.id), expect(&[B], &[A, C]));
}

#[test]
fn a_role_known_only_by_fyi_is_listed() {
    let (store, _) = set_up();
    let root = thread(&store, A, C, &[]);
    store
        .write_post_fyi(
            &new(A, None, Some(root)),
            &[],
            &names(&[B]),
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap();
    assert_eq!(says(&store, root, &[], None), expect(&[A], &[B, C]));
}

#[test]
fn a_yardd_thread_goes_to_its_reader_only_when_nothing_else_names_a_role() {
    let (store, _) = set_up();
    let root = thread(&store, YARDD, OWNER, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[A], &[]));
    let root = thread(&store, YARDD, OWNER, &[]);
    assert_eq!(says(&store, root, &[B], None), expect(&[B], &[]));
    assert!(!store.subscribers(root).unwrap().contains(&A.to_string()));
}

#[test]
fn a_direct_thread_stays_with_its_role_though_another_posted_last() {
    let (store, _) = set_up();
    let root = thread(&store, OWNER, A, &[]);
    post(&store, A, root, &[B]);
    post(&store, B, root, &[]);
    assert_eq!(says(&store, root, &[], None), expect(&[A], &[B]));
    // The role the app sends is not a tag.
    assert_eq!(says(&store, root, &[B], None), expect(&[B], &[A]));
}

#[test]
fn a_settled_thread_starts_only_the_roles_the_reply_is_for() {
    let (store, _) = set_up();
    let mut alert = new(YARDD, Some(C), None);
    alert.kind = PostKind::Alert;
    let root = store.new_post(&alert).unwrap().id;
    post(&store, B, root, &[]);
    store.resolve_topic(root, C, None).unwrap();
    assert_eq!(says(&store, root, &[B], None), expect(&[B], &[C]));
}

#[test]
fn a_running_role_the_reply_is_not_for_is_neither_sent_it_nor_marked_again() {
    let (store, _) = set_up();
    let root = three(&store);
    drain(&store);
    let (named, other) = (running(&store, B, root), running(&store, C, root));
    assert_eq!(named.state, ActivationState::Running);
    let id = post(&store, OWNER, root, &[B]);
    let sent = store.sends_for(&named.job_key()).unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].item, format!("P-{id}"));
    assert!(store.sends_for(&other.job_key()).unwrap().is_empty());
    assert!(!store.activation(other.id).unwrap().again);
}

#[test]
fn a_reply_to_another_role_does_not_make_a_role_silent() {
    let (store, clock) = set_up();
    let root = three(&store);
    for role in [A, B, C] {
        post(&store, role, root, &[]);
    }
    clock.advance(Duration::from_secs(60));
    post(&store, OWNER, root, &[B]);
    clock.advance(Duration::from_secs(3 * 3600));
    let silent = store.silent(&[A, B, C], 120).unwrap();
    let silent: Vec<&str> = silent.iter().map(|row| row.role.as_str()).collect();
    assert_eq!(silent, [B]);
}
