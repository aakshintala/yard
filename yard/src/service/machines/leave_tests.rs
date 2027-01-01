//! Leaving after the owner's yes, and after a machine vanished (machines.md
//! section 2, "Leaving").

use super::*;
use crate::service::authz::Facts;
use crate::service::{actor, tokens};
use crate::values::step::ParkReason;

const YES: &str = "the owner's yes to P-7";

impl World {
    /// An up machine that joined: a ticket placed there, a job, its worker's
    /// connection and that worker's token.
    fn joined() -> (World, TicketId, Arc<Connection>, String) {
        let (world, worker) = World::up();
        let ticket = world.placed();
        world.job();
        world.network.insert(Device {
            id: "d-1".into(),
            name: "yard-rented-1".into(),
        });
        let token = tokens::issue_rented(&world.store, HOST, 30, "P-1").unwrap();
        // Asked only once a token is revoked.
        worker.set_token_check(Arc::new(|| false));
        (world, ticket, worker, token)
    }

    /// What the owner's yes to deleting the machine records.
    fn delete_yes(&self) {
        let mut row = self.row();
        row.wanted = DELETED.into();
        row.why = YES.into();
        self.store.update_rented_machine(&row).unwrap();
    }

    fn refuses(&self, token: &str) -> bool {
        actor::resolve_bearer(&self.store, token, "test")
            .unwrap()
            .is_none()
    }

    fn on_network(&self) -> usize {
        self.network.find("yard-rented-1").unwrap().len()
    }

    /// A look while the private network can't be asked.
    fn look_offline(&self) {
        let look = |pass: &Pass<'_>| {
            Pass {
                network: None,
                ..*pass
            }
            .look(HOST)
        };
        self.with(look).unwrap();
    }
}

/// A machine that can still reach the person's things must never be left to a
/// service that is slow or fails to delete it, whenever yardd stops.
#[test]
fn a_deleted_machine_loses_its_access_first_and_its_leaving_outlives_restarts() {
    let (mut world, ticket, worker, token) = World::joined();
    world.fake.slow_deletes();
    assert!(!world.refuses(&token));
    let read_before = world.row();
    world.delete_yes();
    // What was read before the yes, and is written after it, does not undo it.
    world.store.update_rented_machine(&read_before).unwrap();
    assert_eq!(world.wants(), (DELETED.into(), YES.into()));

    // Steps 1 and 2 need neither the network nor the service.
    world.fake.silence(true);
    world.look_offline();
    let park = world.store.last_park(ticket).unwrap();
    assert_eq!(park, Some(ParkReason::HostLost));
    assert_eq!(world.jobs(), 0);
    assert!(world.refuses(&token) && !worker.alive());
    assert!(tokens::issue_rented(&world.store, HOST, 30, "P-1").is_err());
    assert_eq!((world.on_network(), world.sent("delete")), (1, 0));
    assert_eq!(world.row().leaving_step.as_deref(), Some("network"));

    // Step 3.
    world.restart();
    world.after(MINUTE);
    assert_eq!((world.on_network(), world.sent("delete")), (0, 0));
    assert_eq!(world.row().leaving_step.as_deref(), Some("delete"));

    // Step 4 is sent once, and only a read that says gone ends it.
    world.fake.silence(false);
    for _ in 0..2 {
        world.restart();
        world.after(MINUTE);
        assert_eq!((world.sent("delete"), world.row().gone), (1, false));
        assert_eq!(world.at_service().state, State::Deleting);
    }
    world.fake.remove("m-rented-1");
    world.after(MINUTE);
    assert!(world.row().gone);
    assert!(world.store.open_machine_run(1).unwrap().is_none());
    assert_eq!(world.alerts(), Vec::<String>::new());
    assert!(tokens::issue_rented(&world.store, HOST, 30, "P-1").is_err());
}

/// yardd stops between recording a step and doing it: that step is done, not
/// skipped. The token step parks once more: a ticket may have been placed there
/// after step 1, while the worker was still connected.
#[test]
fn a_step_that_was_only_recorded_is_done_after_a_restart() {
    for (step, parked, refused, on_network) in [
        ("tickets", true, true, 0),
        ("token", true, true, 0),
        ("network", false, false, 0),
        ("delete", false, false, 1),
    ] {
        let (mut world, ticket, _, token) = World::joined();
        world.delete_yes();
        let mut row = world.row();
        row.leaving_step = Some(step.into());
        world.store.update_rented_machine(&row).unwrap();
        world.restart();
        world.look();
        world.after(MINUTE);
        let did = (
            world.store.open_park(ticket).unwrap().is_some(),
            world.refuses(&token),
            world.on_network(),
        );
        assert_eq!(did, (parked, refused, on_network), "{step}");
        assert!(world.row().gone, "{step}");
        assert_eq!(world.sent("delete"), 1, "{step}");
    }
}

/// yardd stops after finishing a step and before recording the next: it goes
/// on from there, and no ticket is parked, no token revoked, no device removed
/// and no machine deleted twice.
#[test]
fn a_finished_step_is_not_done_again_after_a_restart() {
    // The write yardd dies at, then what is done by then: parks, revokes,
    // removals from the network, deletes.
    for (dies_at, done) in [
        ("NEW.leaving_step = 'token'", (1, 0, 0, 0)),
        ("NEW.leaving_step = 'network'", (1, 1, 0, 0)),
        ("NEW.leaving_step = 'delete'", (1, 1, 1, 0)),
        ("NEW.gone", (1, 1, 1, 1)),
    ] {
        let (mut world, ticket, _, token) = World::joined();
        let sql = |world: &World, text: &str| {
            testing::connection(&world.store)
                .execute_batch(text)
                .unwrap()
        };
        let did = |world: &World| {
            let audit = world.store.audit_rows().unwrap();
            (
                world.store.events_named(ticket, &["parked"]).unwrap().len(),
                audit.iter().filter(|row| row.1 == "token.revoke").count(),
                world.network.removes(),
                world.sent("delete"),
            )
        };
        world.delete_yes();
        sql(
            &world,
            &format!(
                "CREATE TRIGGER dies BEFORE UPDATE ON rented_machines WHEN {dies_at} \
                 BEGIN SELECT RAISE(ABORT, 'yardd died'); END"
            ),
        );
        // The delete is sent at one look and read as done at the next.
        let died = (0..2).any(|_| {
            world.wait(MINUTE);
            world.with(|pass| pass.look(HOST)).is_err()
        });
        assert!(died, "{dies_at}");
        assert_eq!(did(&world), done, "{dies_at}");

        sql(&world, "DROP TRIGGER dies");
        world.restart();
        world.after(MINUTE);
        world.after(MINUTE);
        assert!(world.row().gone, "{dies_at}");
        assert_eq!(did(&world), (1, 1, 1, 1), "{dies_at}");
        assert!(world.refuses(&token), "{dies_at}");
        assert_eq!(world.jobs(), 0, "{dies_at}");
    }
}

/// The answer to `delete` is lost: the machine is read, and what is gone is
/// not deleted again.
#[test]
fn a_delete_with_a_lost_answer_is_read_after_a_restart() {
    let (mut world, ..) = World::joined();
    world.delete_yes();
    world.fake.lose_next_delete_answer();
    world.look();
    assert!(!world.row().gone);
    world.restart();
    world.after(MINUTE);
    assert_eq!((world.sent("delete"), world.row().gone), (1, true));
    assert!(world.store.open_machine_op(1).unwrap().is_none());
}

/// A machine yard can't delete costs money until the person deletes it, so
/// they are told which one.
#[test]
fn the_person_is_told_what_to_delete_when_the_service_does_not() {
    let told = ["machine rented-1 delete"];
    let body = |world: &World| {
        let alert = world.store.open_alert(told[0]).unwrap().unwrap();
        world
            .store
            .post(alert.post.or(alert.owner).unwrap())
            .unwrap()
            .body
    };
    // It refuses: told at once, and not asked again at each look.
    let (world, ..) = World::joined();
    world.delete_yes();
    world.fake.refuse_deletes(Some("not this key's machine"));
    world.look();
    world.run(HOUR / 2);
    assert_eq!(world.alerts(), told);
    assert!(body(&world).contains("Delete machine m-rented-1 on boat's own page"));
    assert_eq!((world.sent("delete"), world.row().gone), (1, false));
    world.fake.remove("m-rented-1");
    world.after(MINUTE);
    assert!(world.row().gone && world.alerts().is_empty());

    // It never finishes: told after ten minutes.
    let (world, ..) = World::joined();
    world.delete_yes();
    world.fake.slow_deletes();
    world.look();
    world.after(9 * MINUTE);
    assert!(world.alerts().is_empty());
    world.after(MINUTE);
    assert_eq!(world.alerts(), told);
    assert_eq!(world.sent("delete"), 1);

    // It is not set up any more: access is cut all the same.
    let (world, _, _, token) = World::joined();
    world.delete_yes();
    let look = |pass: &Pass<'_>| {
        Pass {
            rental: &|_| None,
            network: pass.network.clone(),
            ..*pass
        }
        .look(HOST)
    };
    world.with(look).unwrap();
    assert!(world.refuses(&token));
    assert_eq!(world.on_network(), 0);
    assert_eq!(world.alerts(), told);
}

/// A machine that stays on the private network is not deleted, so it goes on
/// costing money: the person hears of it, until it is off.
#[test]
fn the_person_is_told_while_the_machine_cannot_leave_the_network() {
    let (world, ..) = World::joined();
    world.fake.slow_deletes();
    world.delete_yes();
    world.look_offline();
    world.wait(9 * MINUTE);
    world.look_offline();
    assert_eq!(world.alerts(), Vec::<String>::new());
    world.wait(MINUTE);
    world.look_offline();
    assert_eq!(world.alerts(), ["machine rented-1 network"]);
    assert_eq!((world.on_network(), world.sent("delete")), (1, 0));

    // The network answers again; the service is still deleting.
    world.after(MINUTE);
    assert_eq!((world.on_network(), world.sent("delete")), (0, 1));
    assert!(!world.row().gone);
    assert_eq!(world.alerts(), Vec::<String>::new());
}

/// A `make` whose answer was lost may have left a machine that costs money.
#[test]
fn a_machine_whose_id_was_never_recorded_is_found_by_its_label_and_deleted() {
    let world = World::new(UP, "a ticket needs it", State::Up);
    let mut row = world.row();
    row.service_id = None;
    world.store.update_rented_machine(&row).unwrap();
    world.store.begin_machine_op(1, "make", "k", START).unwrap();
    world.delete_yes();
    world.look();
    world.after(MINUTE);
    assert!(world.fake.find("yard-rented-1").unwrap().is_empty());
    assert!(world.row().gone);

    // One just sent may not show yet, so none found says nothing at first.
    let world = World::new(UP, "a ticket needs it", State::Up);
    world.store.update_rented_machine(&row).unwrap();
    world.store.begin_machine_op(1, "make", "k", START).unwrap();
    world.fake.remove("m-rented-1");
    world.delete_yes();
    world.after(9 * MINUTE);
    assert!(!world.row().gone);
    world.after(MINUTE);
    assert!(world.row().gone);
}

/// A second machine found under the host's label never joined: deleting it
/// must not cut the host's own machine off.
#[test]
fn deleting_a_second_machine_leaves_the_hosts_own_on_the_network() {
    let (world, _, _, token) = World::joined();
    let mut extra = row("rented-1-extra-m-2", ASLEEP, "yard had no record of it");
    extra.service_id = Some("m-2".into());
    extra.label = "yard-rented-1".into();
    extra.wanted = DELETED.into();
    world.store.create_rented_machine(&extra).unwrap();
    world
        .fake
        .insert_machine("yard-rented-1".into(), machine("m-2", State::Stopped));
    for _ in 0..2 {
        world.with(|pass| pass.look(&extra.host)).unwrap();
    }
    assert!(world.store.rented_machine(2).unwrap().unwrap().gone);
    assert_eq!(world.fake.find("yard-rented-1").unwrap().len(), 1);
    assert_eq!(world.on_network(), 1);
    assert!(!world.refuses(&token));
}

/// The disk is lost with the machine, so its tickets park; the host's token
/// and network device must not outlive it, and nobody is asked. Its worker's
/// connection may stay open for a while: that keeps nothing.
#[test]
fn a_vanished_machine_leaves_and_alerts() {
    let (world, ticket, worker, token) = World::joined();
    world.fake.remove("m-rented-1");
    // The person hears of it though the private network can't be asked.
    world.wait(MINUTE);
    world.look_offline();
    assert_eq!(world.alerts(), ["machine rented-1 gone"]);
    assert!(world.refuses(&token) && !worker.alive());
    assert!(!world.row().gone);
    world.after(MINUTE);
    assert!(world.row().gone);
    assert!(world.store.open_park(ticket).unwrap().is_some());
    assert_eq!((world.jobs(), world.on_network()), (0, 0));
    assert_eq!(world.alerts(), ["machine rented-1 gone"]);
    assert_eq!((world.sent("delete"), world.asked_to_delete()), (0, None));
}
