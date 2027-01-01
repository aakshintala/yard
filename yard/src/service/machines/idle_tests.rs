//! Sleeping when idle and waking for a ticket (machines.md section 3).

use super::*;
use crate::service::deploy::HostUpdate;
use crate::store::{DeployStep, Reason, Waiting};
use crate::update_helper::{Answer, Helper};

/// The default `idle_minutes`.
const IDLE: i64 = 20 * MINUTE;

/// A wait yard sees end by itself, on no host.
const ON_CHECKS: Reason = Reason::Ci;

impl World {
    /// Waits are kept only once a run of yardd has ticked.
    fn ticked(&self) {
        self.store.start_yardd_run_of("test").unwrap();
        self.store.yardd_ticked().unwrap();
    }

    /// A ticket whose worktree is on the host, with its step free to start.
    pub(super) fn placed(&self) -> TicketId {
        let ticket = testing::ticket(&self.store, "placed", &[]).id;
        let placed = serde_json::json!({"host": HOST});
        let event = crate::values::constants::PLACED;
        self.store.append_event(ticket, event, &placed).unwrap();
        ticket
    }

    fn waits(&self, ticket: TicketId, waiting: &Waiting) {
        assert!(self.store.wait_set(ticket, waiting).unwrap());
    }

    /// A ticket on the sleeping host's disk asks for it.
    pub(super) fn asks(&self) -> TicketId {
        self.ticked();
        let ticket = self.placed();
        self.waits(ticket, &Waiting::new(Reason::HostWaking).on(HOST));
        ticket
    }
}

fn needed_by(ticket: TicketId) -> (String, String) {
    (UP.into(), format!("{ticket} needs it"))
}

#[test]
fn a_machine_nothing_needs_sleeps_after_its_idle_minutes() {
    let (mut world, worker) = World::up();
    world.after(IDLE - MINUTE);
    assert_eq!(world.sent("stop"), 0);
    world.after(MINUTE);
    assert_eq!(world.sent("stop"), 1);
    let idle = "idle: no ticket for 20 minutes".to_string();
    assert_eq!(world.wants(), (ASLEEP.into(), idle.clone()));
    world.shared.workers.remove(&worker);
    world.fake.set_state("m-rented-1", State::Stopped);
    world.run(2 * HOUR);
    world.restart();
    world.run(2 * HOUR);
    assert_eq!(world.wants().1, idle);
    assert_eq!((world.sent("start"), world.sent("stop")), (1, 1));
    assert!(world.alerts().is_empty());
}

/// Slept when idle or by a person, a machine is stopped only once its runner
/// has stopped the build daemons and flushed the disk, or has had two minutes.
#[test]
fn a_machine_is_made_ready_before_it_is_stopped() {
    for asked in [false, true] {
        for answers in [true, false] {
            let (mut world, _worker) = World::up();
            world.ready.store(false, Ordering::SeqCst);
            if asked {
                let mut row = world.row();
                (row.wanted, row.why) = (ASLEEP.into(), SLEEP_WHEN_DONE.into());
                world.store.update_rented_machine(&row).unwrap();
                world.look();
            } else {
                world.after(IDLE - MINUTE);
                world.after(MINUTE);
            }
            let case = format!("asked {asked}, answers {answers}");
            assert_eq!(world.wants().0, ASLEEP, "{case}");
            assert_eq!(world.sent("stop"), 0, "{case}");
            // The two minutes go on over a restart of yardd.
            world.restart();
            world.ready.store(answers, Ordering::SeqCst);
            world.after(MINUTE);
            assert_eq!(world.sent("stop"), usize::from(answers), "{case}");
            world.after(MINUTE);
            assert_eq!(world.sent("stop"), 1, "{case}");
            assert_eq!(world.prepares.load(Ordering::SeqCst), 2, "{case}");
        }
    }
}

/// Each line of what counts as idle that keeps the machine up. Once the need
/// is over, the whole idle time passes again before it sleeps.
#[test]
fn each_need_keeps_the_machine_up_and_starts_the_idle_time_again() {
    type Step = fn(&World) -> TicketId;
    type End = fn(&World, TicketId);
    fn job_ends(world: &World, ticket: TicketId) {
        let key = world.store.jobs(ticket).unwrap().remove(0).key;
        let ended = (None, Default::default());
        world.store.end_job_unfenced(&key, "done", ended).unwrap();
        world.store.close_ticket(ticket).unwrap();
    }
    fn closes(world: &World, ticket: TicketId) {
        world.store.close_ticket(ticket).unwrap();
    }
    let cases: [(&str, Step, End); 6] = [
        ("a job", World::job, job_ends),
        (
            "a build slot",
            |world| {
                world.shared.slots(HOST).reserve("build", None);
                TicketId(0)
            },
            |world, _| world.shared.slots(HOST).free_key("build"),
        ),
        ("a step that could start now", World::placed, closes),
        (
            "a wait only its step can end",
            |world| {
                let ticket = world.placed();
                world.waits(ticket, &Waiting::new(Reason::JobCap).on(HOST));
                ticket
            },
            closes,
        ),
        (
            "a ticket that would be placed there",
            |world| {
                let ticket = testing::ticket(&world.store, "ready", &[]).id;
                world.waits(ticket, &Waiting::new(Reason::LaneCap).on(HOST));
                ticket
            },
            closes,
        ),
        (
            "a deploy",
            |world| {
                let deploy = world.store.begin_deploy("abc", &[HOST.into()]);
                TicketId(deploy.unwrap().unwrap().id)
            },
            |world, deploy| assert!(world.store.end_deploy(deploy.0, "done").unwrap()),
        ),
    ];
    for (name, begin, end) in cases {
        let (world, _worker) = World::up();
        world.ticked();
        world.run(IDLE - 5 * MINUTE);
        let need = begin(&world);
        world.run(HOUR);
        assert_eq!(world.wants().0, UP, "{name}");
        end(&world, need);
        world.after(MINUTE);
        world.after(IDLE - MINUTE);
        assert_eq!(world.sent("stop"), 0, "{name}: slept early");
        world.after(MINUTE);
        assert_eq!(world.sent("stop"), 1, "{name}: did not sleep");
    }
}

/// A build waiting for a slot of the host is a need like one that has it.
#[test]
fn a_build_waiting_for_a_slot_keeps_the_machine_up() {
    let (world, _worker) = World::up();
    let slots = world.shared.slots(HOST);
    slots.set_cap(0);
    let gone = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| {
            slots.take_unless(
                "build",
                Duration::from_secs(20),
                &Default::default(),
                &|_| {},
                &mut || gone.load(Ordering::SeqCst),
            )
        });
        slots.until_queued(1);
        world.after(HOUR);
        let wants = world.wants().0;
        gone.store(true, Ordering::SeqCst);
        assert!(waits.join().unwrap().is_err());
        assert_eq!(wants, UP);
    });
}

/// The waits section 3 says do not count, and a ticket that is stopped.
#[test]
fn a_ticket_waiting_elsewhere_lets_its_machine_sleep() {
    type Step = fn(&World, TicketId);
    let cases: [(&str, Step); 6] = [
        ("checks", |world, ticket| {
            world.waits(ticket, &Waiting::new(ON_CHECKS));
        }),
        ("GitHub", |world, ticket| {
            world.waits(ticket, &Waiting::new(Reason::Github));
        }),
        ("a red main", |world, ticket| {
            let repo = world.store.ticket(ticket).unwrap().repo;
            world.shared.lock().red.insert(repo);
            world.waits(ticket, &Waiting::new(Reason::MainRed));
        }),
        ("a pause", |world, ticket| {
            world.shared.lock().paused = true;
            world.waits(ticket, &Waiting::new(Reason::Paused));
        }),
        ("a review on another host", |world, ticket| {
            let run = world.store.start_run(ticket, HOST).unwrap();
            let kind = crate::ports::job_runner::JobKind::Review;
            let job = world.store.new_job(run, ticket, kind).unwrap();
            world.store.set_job_host(job.id, HOST).unwrap();
            let head = crate::types::CommitSha("head".into());
            world.store.order_review(&job.key, &head).unwrap();
        }),
        ("a person, parked", |world, ticket| {
            let park = serde_json::json!(
                {"reason": "nothing_built", "step": "build", "seen": "", "logs": []}
            );
            world.store.append_event(ticket, "parked", &park).unwrap();
        }),
    ];
    for (name, begin) in cases {
        let (world, _worker) = World::up();
        world.ticked();
        begin(&world, world.placed());
        world.after(MINUTE);
        world.after(IDLE);
        assert_eq!(world.sent("stop"), 1, "{name}");
        // A sleeping machine ends no job that runs elsewhere.
        let jobs = usize::from(name == "a review on another host");
        assert_eq!(world.jobs(), jobs, "{name}");
    }
}

/// A red main that is green again leaves the ticket's merge to its host.
#[test]
fn a_wait_that_is_over_keeps_the_machine_up() {
    let (world, _worker) = World::up();
    world.ticked();
    world.waits(world.placed(), &Waiting::new(Reason::MainRed));
    world.run(HOUR);
    assert_eq!(world.wants().0, UP);
}

/// Every tick runs a pass over a waiting ticket: one look that meets it
/// proves no work, two in a row do.
#[test]
fn a_passing_look_at_a_ticket_does_not_start_the_idle_time_again() {
    let (world, _worker) = World::up();
    world.ticked();
    let ticket = world.placed();
    world.waits(ticket, &Waiting::new(ON_CHECKS));
    let in_pass = |on: bool| {
        if on {
            world.store.wait_end(ticket).unwrap();
            world.shared.lock().running.insert(ticket);
        } else {
            world.shared.lock().running.remove(&ticket);
            world.waits(ticket, &Waiting::new(ON_CHECKS));
        }
    };
    world.after(MINUTE);
    in_pass(true);
    world.after(MINUTE);
    in_pass(false);
    world.after(IDLE - 3 * MINUTE);
    assert_eq!(world.sent("stop"), 0);
    in_pass(true);
    world.after(MINUTE);
    world.after(MINUTE);
    in_pass(false);
    world.after(MINUTE);
    world.after(IDLE - MINUTE);
    assert_eq!(world.sent("stop"), 0, "a pass at work was not counted");
    world.after(MINUTE);
    assert_eq!(world.sent("stop"), 1);
}

/// Setup has its own end; a machine is never put to sleep under it.
#[test]
fn a_machine_in_setup_does_not_sleep() {
    let (world, _worker) = World::up();
    let mut row = world.row();
    row.setup_step = Some("tools".into());
    world.store.update_rented_machine(&row).unwrap();
    world.run(HOUR);
    assert_eq!((world.wants().0.as_str(), world.sent("stop")), (UP, 0));
}

/// The ticket comes while the machine stops: it is started only once it has
/// stopped, and its own stop is no unasked one.
#[test]
fn a_ticket_during_the_stop_waits_for_it_and_then_wakes_the_machine() {
    let (mut world, worker) = World::up();
    world.after(IDLE);
    world.fake.set_state("m-rented-1", State::Stopping);
    let ticket = world.asks();
    world.after(MINUTE);
    assert_eq!((world.wants().0.as_str(), world.sent("start")), (ASLEEP, 1));
    world.shared.workers.remove(&worker);
    world.fake.set_state("m-rented-1", State::Stopped);
    world.after(MINUTE);
    assert_eq!((world.wants(), world.sent("start")), (needed_by(ticket), 2));
    assert_eq!(world.deadline(), world.now() + AHEAD);
    world.fake.set_state("m-rented-1", State::Up);
    world.connect();
    world.after(MINUTE);
    assert_eq!((world.wants(), world.sent("stop")), (needed_by(ticket), 1));
    assert!(world.alerts().is_empty());
}

/// Yardd stops with a job running; the service stops the machine at its
/// deadline. The ticket then wakes it, as after any sleep.
#[test]
fn work_cut_off_by_the_deadline_wakes_the_machine_after_a_restart() {
    let (mut world, _worker) = World::up();
    world.ticked();
    let ticket = world.placed();
    world.wait(AHEAD);
    assert_eq!(world.at_service().state, State::Stopped);
    world.restart();
    world.look();
    assert_eq!((world.wants().0.as_str(), world.sent("start")), (ASLEEP, 1));
    world.waits(ticket, &Waiting::new(Reason::HostWaking).on(HOST));
    world.after(MINUTE);
    assert_eq!((world.wants(), world.sent("start")), (needed_by(ticket), 2));
    assert!(world.alerts().is_empty());
}

/// A deploy left the machine out, and its worker is refused for its build. The
/// ticket on its disk keeps it up while its helper is asked for yardd's build.
/// Once the helper could not install it, the ticket neither keeps the machine
/// up at a cost nor wakes it again.
#[test]
fn a_machine_whose_update_failed_sleeps_and_is_not_woken() {
    let (world, worker) = World::up();
    let ticket = world.asks();
    world.after(IDLE);
    assert_eq!(world.sent("stop"), 0, "{ticket} needs it");
    world.shared.workers.remove(&worker);
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let helpers = &world.shared.helpers;
    helpers.set(Helper::default(), &commit[..12], "ghs_x");
    let deploy = world.store.begin_deploy(commit, &[]).unwrap().unwrap();
    let asleep = [HOST.to_string()];
    assert!(world.store.leave_out_asleep(deploy.id, &asleep).unwrap());
    world
        .store
        .deploy_step(deploy.id, DeployStep::Workers)
        .unwrap();
    assert!(world.store.end_deploy(deploy.id, "done").unwrap());
    let refused = |last: Option<&Answer>| {
        let tokens = Default::default();
        let (order, _) = helpers.refusing(&world.config, &world.store, &tokens, HOST, last);
        (order, helpers.update_of(HOST))
    };
    let (order, update) = refused(None);
    assert_eq!(update, Some(HostUpdate::Going));
    world.after(MINUTE);
    world.after(IDLE);
    assert_eq!(world.sent("stop"), 0, "its update may still end well");

    let last = Answer {
        id: Some(format!("{}-install", order.unwrap().id)),
        action: Some("install".into()),
        commit: Some(commit.into()),
        outcome: "refused".into(),
        reason: Some("the disk is full".into()),
        running: None,
        from: None,
        to: None,
    };
    assert_eq!(refused(Some(&last)), (None, Some(HostUpdate::Failed)));
    world.after(MINUTE);
    world.after(IDLE);
    assert_eq!((world.wants().0.as_str(), world.sent("stop")), (ASLEEP, 1));
    world.fake.set_state("m-rented-1", State::Stopped);
    let starts = world.sent("start");
    world.run(HOUR);
    assert_eq!(world.sent("start"), starts);
}

/// Nothing starts a machine yard holds, may delete, was refused, or has no
/// yes to pay for.
#[test]
fn no_ticket_wakes_a_machine_that_must_stay_asleep() {
    let refused = World::new(UP, "a ticket needs it", State::Stopped);
    refused.asks();
    refused.fake.refuse_next_machine_start("no credit left");
    refused.look();
    assert_eq!(refused.wants().0, ASLEEP);
    let starts = refused.sent("start");
    refused.run(HOUR);
    assert_eq!(refused.sent("start"), starts, "asked again by itself");

    let held = World::new(ASLEEP, "it stopped twice", State::Stopped);
    held.asks();
    let mut watch = held.store.machine_watch(1).unwrap();
    watch.held = true;
    held.store.put_machine_watch(1, &watch).unwrap();
    held.run(HOUR);
    assert_eq!(held.sent("start"), 0, "held");

    let unused = World::new(ASLEEP, "idle", State::Stopped);
    unused.store.begin_machine_run(1, START, 0.036).unwrap();
    unused.look();
    unused.after(30 * DAY);
    assert!(unused.asked_to_delete().is_some());
    let starts = unused.sent("start");
    unused.asks();
    unused.after(MINUTE);
    assert_eq!(unused.sent("start"), starts, "the owner may say delete");

    let dear = World::new(ASLEEP, "idle", State::Stopped);
    dear.asks();
    dear.price(0.05);
    dear.run(HOUR);
    assert_eq!((dear.wants().0.as_str(), dear.sent("start")), (ASLEEP, 0));
    let ask = dear.store.open_machine_ask(KeepItem::Spend, HOST).unwrap();
    assert!(ask.is_some(), "no new yes was asked for");
}

/// A machine woken only to keep its disk stays up when a ticket asks.
#[test]
fn a_ticket_keeps_a_machine_up_that_was_woken_for_its_disk() {
    let world = World::new(ASLEEP, "idle", State::Stopped);
    world.look();
    world.after(9 * DAY);
    assert_eq!(world.wants(), (UP.into(), KEEP_DISK.into()));
    let ticket = world.asks();
    world.fake.set_state("m-rented-1", State::Up);
    world.after(MINUTE);
    assert_eq!((world.wants(), world.sent("stop")), (needed_by(ticket), 0));
}
