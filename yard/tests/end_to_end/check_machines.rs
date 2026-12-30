//! A check sent to a check machine, as the ticket's conductor sees it: its
//! pass is the head's receipt, and any other end leaves the check to be run
//! here. A wrong receipt merges an unchecked commit; a wrong failure starts a
//! fix job for code that is fine.

use super::*;
use std::cell::Cell;
use yard::ports::rental::fake::Fake;
use yard::service::check_machines::Remote;
use yard::service::gate::{Gated, Need, Starts};

/// A pass over `ticket` on a host whose one build slot another job takes as
/// this ticket's check comes to be started, while `full` says so.
fn pass(world: &World, rental: &Fake, ticket: TicketId, full: &Cell<bool>) -> Report {
    std::fs::create_dir_all(&world.passes).unwrap();
    std::fs::write(world.passes.join("setup.sh"), "echo setup").unwrap();
    let text = include_str!("../../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace("lane-host", "test-host")
        + "\n[rentals.boat]\nkind = \"boat\"\nkey_path = \"keys/boat\"\n\
           [check_machines]\nenabled = true\nrental = \"boat\"\n\
           repos = [\"example/widgets\"]\nmonthly_limit_usd = 1.0\n\
           setup_script = \"setup.sh\"\n";
    let config = yard::config::Config::parse(&text, &world.passes).unwrap();
    let remote = Remote::of(&config, REPO, rental, &world.git).unwrap();

    let shared = yard::service::Shared::new(1);
    let slots = shared.slots("test-host");
    let starts = Starts::default();
    let take_the_slot = || {
        let jobs = world.store.jobs(ticket)?;
        let checking = jobs
            .last()
            .is_some_and(|job| job.kind == JobKind::Check && job.ended_at.is_none());
        if full.get() && checking {
            slots.reserve("other", None);
        }
        Ok(())
    };
    let gate = Gated {
        jobs: &world.jobs,
        slots: &slots,
        review_slots: None,
        starts: &starts,
        apply_caps: &take_the_slot,
        clear: &|| {},
        need: &|_| Need::default(),
        store: &world.store,
        holder: "lane-a",
        lease: LEASE,
        queue: Duration::from_millis(1),
        retry: Duration::from_secs(30),
        spend_factor: yard::config::Limits::DEFAULT.spend_factor,
        paused: &|| None,
        remote: Some(&remote),
        host_check: None,
    };
    world.conductor_over("lane-a", &gate).run(ticket).unwrap()
}

/// A world at the real time, which the fake rental reads deadlines against,
/// and a rental whose machines are up at once.
fn world() -> (World, Fake) {
    let world = World::new();
    let real = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    world.clock.step(Timestamp(real.as_millis() as i64));
    // The build's work, clean once committed: uncommitted work is never sent.
    world.git.track_changes();
    world.git.touch();
    let rental = Fake::default();
    rental.up_at_once();
    (world, rental)
}

fn local_checks(world: &World) -> usize {
    let kinds = world.job_kinds();
    kinds.iter().filter(|kind| **kind == JobKind::Check).count()
}

/// The head named in the command that runs a check, its third argument.
fn head_in(command: &str) -> &str {
    command.split('\'').nth(7).unwrap()
}

#[test]
fn a_machines_pass_is_the_receipt_the_merge_reads_for_that_head() {
    let (world, rental) = world();
    rental.answer_at_once(|command| (0, format!("# yard-check passed {}\n", head_in(command))));
    world.jobs.use_check_command(Some(&["cargo test", "CI=1"]));
    let ticket = world.ticket(TicketKind::Task, &[]);
    let report = pass(&world, &rental, ticket, &Cell::new(true));
    assert_eq!(report, done());
    assert_eq!(local_checks(&world), 0);

    let events = world.store.events(ticket).unwrap();
    let sent = events
        .iter()
        .find(|event| event.name == "check_machine.reserved")
        .unwrap();
    let passed = events.iter().find(|event| event.name == "check.done");
    assert_eq!(passed.unwrap().payload["commit"], sent.payload["head"]);
    // The receipt a later check of this head reads.
    assert_eq!(world.store.check_hosts(ticket).unwrap(), ["test-host"]);
}

#[test]
fn any_other_end_leaves_the_whole_check_to_run_here_and_is_no_failed_check() {
    type Answer = fn(&str) -> (i64, String);
    let answers: [Answer; 2] = [
        |_| (1, "# yard-check failed 1\n".to_string()),
        |_| (75, "setup failed\n".to_string()),
    ];
    for answer in answers {
        let (world, rental) = world();
        rental.answer_at_once(answer);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let full = Cell::new(true);
        let report = pass(&world, &rental, ticket, &full);
        assert!(
            matches!(report.outcome, Outcome::Wait { .. }),
            "{:?}",
            report.outcome
        );
        assert_eq!(local_checks(&world), 0);
        let record = world.record(ticket);
        assert!(record.iter().any(|name| name == "check_machine.usage"));

        full.set(false);
        assert_eq!(pass(&world, &rental, ticket, &full), done());
        assert_eq!(local_checks(&world), 1);
        assert_eq!(count(&world, JobKind::Fix), 0);
        let record = world.record(ticket);
        assert!(!record.iter().any(|name| name == "check.failed"));
    }
}
