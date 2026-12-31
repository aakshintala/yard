//! What a move refuses, before anything stops.
use super::*;
use crate::store::testing::{activation_failed_to_start, store};
use crate::store::{NewPost, ParkRouting, PostKind, SubjectKind};
use crate::values::authority::Actor;

const ROLE: &str = "flywheel";

/// `store` as the service on `host` opens it.
fn on(store: &mut Store, host: &str) {
    let routing = ParkRouting {
        role_host: host.into(),
        role_hosts: [(ROLE.into(), host.into())].into(),
        roles: vec![ROLE.into()],
        set_up: vec![ROLE.into()],
        starting: vec![ROLE.into()],
        unknown_filer: ROLE.into(),
        triage: ROLE.into(),
        ..Default::default()
    };
    store.set_routing(routing).unwrap();
}

fn thread(store: &Store) -> Subject {
    let root = store.new_post(&NewPost {
        sender: "owner".into(),
        addressee: Some("owner".into()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Work here".into(),
    });
    Subject::of(SubjectKind::Topic, Some(root.unwrap().id))
}

/// A store on `new`, with a thread placed when it ran on `old`.
fn setup() -> (Store, Subject) {
    let (mut store, _) = store();
    on(&mut store, "old");
    let subject = thread(&store);
    store
        .set_role_subject_host(&Actor::Owner, ROLE, subject, "old")
        .unwrap();
    on(&mut store, "new");
    (store, subject)
}

fn ask(subject: Subject, host: &str) -> MoveAsk<'_> {
    MoveAsk {
        role: ROLE,
        subject,
        host,
        abandon_lost: false,
        confirm: true,
    }
}

fn refused(store: &Store, actor: &Actor, ask: &MoveAsk<'_>, why: &str) {
    let said = store.move_role(actor, ask).unwrap_err().to_string();
    assert!(said.contains(why), "{said}");
    assert!(store.pending_role_moves().unwrap().is_empty());
}

#[test]
fn only_the_owner_and_admin_move_a_thread() {
    let (store, subject) = setup();
    for actor in [
        Actor::Identity("role:flywheel".into()),
        Actor::Identity("owner".into()),
        Actor::Identity("lane:t-1".into()),
        Actor::Uid(501),
    ] {
        refused(
            &store,
            &actor,
            &ask(subject, "new"),
            "only the owner or admin",
        );
    }
    store
        .move_role(&Actor::Admin, &ask(subject, "new"))
        .unwrap();
    assert_eq!(store.pending_role_moves().unwrap().len(), 1);
}

#[test]
fn a_move_that_cannot_happen_stops_nothing() {
    let (store, subject) = setup();
    let owner = Actor::Owner;
    let remote = "host \"far\" names no configured host";
    refused(&store, &owner, &ask(subject, "far"), remote);
    let unknown = MoveAsk {
        role: "nobody",
        ..ask(subject, "new")
    };
    refused(&store, &owner, &unknown, "unknown role");
    let improve = Subject::parse("improve").unwrap();
    refused(&store, &owner, &ask(improve, "new"), "only a thread's");
    let fresh = thread(&store);
    refused(&store, &owner, &ask(fresh, "new"), "yard role host");
    store
        .set_role_subject_host(&owner, ROLE, fresh, "new")
        .unwrap();
    refused(&store, &owner, &ask(fresh, "new"), "already placed");
}

#[test]
fn the_services_own_machine_is_never_abandoned_as_lost() {
    let (mut store, subject) = setup();
    on(&mut store, "old");
    let lost = MoveAsk {
        abandon_lost: true,
        ..ask(subject, "old")
    };
    assert!(store.move_role(&Actor::Owner, &lost).is_err());
    assert!(store.pending_role_moves().unwrap().is_empty());
}

#[test]
fn a_held_target_is_refused_until_that_machine_is_resumed() {
    let (store, subject) = setup();
    for _ in 0..3 {
        activation_failed_to_start(&store);
    }
    assert!(store.activations_held_on("new").unwrap());
    refused(
        &store,
        &Actor::Owner,
        &ask(subject, "new"),
        "yard activation resume --host new",
    );
    store.resume_activations_on("old").unwrap();
    assert!(store.activations_held_on("new").unwrap());
    assert!(store.resume_activations_on("nowhere").is_err());
    store.resume_activations_on("new").unwrap();
    store
        .move_role(&Actor::Owner, &ask(subject, "new"))
        .unwrap();
}
