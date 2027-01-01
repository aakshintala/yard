use super::join::Reach;
use super::steps::{Inputs, Outcome, Step, prepare};
use super::*;
use crate::ports::network;
use crate::ports::redact::Redactor;
use crate::ports::rental::{CommandState, CommandStatus, fake::Fake};
use crate::store::machines::MachineCost;
use crate::store::testing;

pub(super) const LABEL: &str = "yard-rented";
const TOKEN: &str = "ghs_notarealtoken0123456789abcdefghij";

fn setup() -> (Store, Fake, i64) {
    let store = testing::store().0;
    let fake = Fake::default();
    fake.set_time(1000);
    fake.set_terms(Some(0.0), Some("basic"));
    let id = store
        .create_rented_machine(&RentedMachine {
            id: 0,
            host: "rented".into(),
            service: "fake".into(),
            service_id: None,
            label: LABEL.into(),
            wanted: "up".into(),
            why: "setup".into(),
            setup_step: None,
            leaving_step: None,
            question: "P-1".into(),
            size: "default".into(),
            hourly_price: 0.036,
            storage_price: 0.0,
            plan: "basic".into(),
            monthly_limit: 40.0,
            gone: false,
        })
        .unwrap();
    (store, fake, id)
}

fn other(id: &str, created: &str) -> Machine {
    Machine {
        id: id.into(),
        state: State::Up,
        size: None,
        deadline: None,
        started: None,
        stopped_reason: None,
        created: Some(created.into()),
        billing_multiplier: None,
    }
}

/// Each operation with its answer.
pub(super) fn ops(store: &Store, id: i64) -> Vec<(String, Option<String>)> {
    let ops = store.machine_ops(id).unwrap().into_iter();
    ops.map(|op| (op.operation, op.answer)).collect()
}

/// Milliseconds the machine is counted as up, in the first 10,000 seconds.
fn counted(store: &Store, id: i64) -> i64 {
    let runs = store.machine_runs_between(id, 0, 10_000_000).unwrap();
    runs.iter()
        .map(|run| run.ended_at.unwrap() - run.started_at)
        .sum()
}

#[test]
fn lost_answer_recovers_same_machine_after_restart() {
    let (store, fake, id) = setup();
    fake.lose_next_make_answer();
    assert!(matches!(
        create(&store, &fake, id, 1000, 120, None),
        Err(SetupError::Rental(Failure::NoAnswer))
    ));
    let first = fake.find(LABEL).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].deadline.as_deref(), Some("1720"));
    let kept = store.machine_watch(id).unwrap().deadline;
    assert_eq!(kept, Some(1_720_000), "the pass does not know its deadline");
    let recovered = create(&store, &fake, id, 1001, 120, None).unwrap();
    assert_eq!(recovered.machine.id, first[0].id);
    assert_eq!(
        store.rented_machine(id).unwrap().unwrap().service_id,
        Some(recovered.machine.id)
    );
    assert_eq!(
        ops(&store, id),
        [("make".into(), Some("created".to_string()))]
    );
    assert_eq!(fake.find(LABEL).unwrap().len(), 1);
    // The cost counts from the send, not from the recovery.
    assert_eq!(counted(&store, id), 9_000_000);
    let watch = store.machine_watch(id).unwrap();
    let price = store.rented_machine(id).unwrap().unwrap().hourly_price;
    let cost = crate::service::machines::cost::own_count(&store, id, &watch, 0, 10_000_000);
    assert!((cost.unwrap() - 2.5 * price).abs() < 1e-9);
}

#[test]
fn an_unreadable_or_higher_price_never_creates() {
    let (store, fake, id) = setup();
    for storage in [None, Some(0.01)] {
        fake.set_terms(storage, Some("basic"));
        assert!(matches!(
            create(&store, &fake, id, 1000, 120, None),
            Err(SetupError::TermsChanged)
        ));
    }
    assert!(fake.find(LABEL).unwrap().is_empty());
    assert!(ops(&store, id).is_empty());
}

#[test]
fn the_older_or_the_recorded_of_two_machines_is_kept_and_the_other_stopped() {
    for recorded in [None, Some("new")] {
        let (store, fake, id) = setup();
        fake.insert_machine(LABEL.into(), other("new", "2026-12-30T10:00:00Z"));
        fake.insert_machine(LABEL.into(), other("old", "2026-12-29T10:00:00Z"));
        let mut row = store.rented_machine(id).unwrap().unwrap();
        row.service_id = recorded.map(String::from);
        store.update_rented_machine(&row).unwrap();
        let (kept, extra) = match recorded {
            None => ("old", "new"),
            Some(_) => ("new", "old"),
        };
        // The stop's answer is lost, and the next call goes on from there.
        fake.lose_next_stop_answer();
        assert!(create(&store, &fake, id, 1000, 120, None).is_err());
        let created = create(&store, &fake, id, 1001, 120, None).unwrap();
        assert_eq!(created.machine.id, kept);
        assert_eq!(created.duplicates, [extra]);
        assert_eq!(fake.read(kept).unwrap().state, State::Up);
        assert_eq!(fake.read(extra).unwrap().state, State::Stopping);
        assert!(ops(&store, id).iter().all(|(_, answer)| answer.is_some()));
    }
}

#[test]
fn a_refused_make_costs_nothing_and_is_not_sent_again() {
    let (store, fake, id) = setup();
    fake.set_time(50_000);
    for _ in 0..2 {
        assert!(create(&store, &fake, id, 1000, 120, None).is_err());
        assert_eq!(
            ops(&store, id),
            [("make".into(), Some("refused".to_string()))]
        );
    }
    assert_eq!(counted(&store, id), 0);
    let row = store.rented_machine(id).unwrap().unwrap();
    assert_eq!(row.wanted, "asleep");
    assert!(row.why.starts_with("setup stopped at step make: "));
}

#[test]
fn a_busy_make_is_repeated_as_sent_and_never_with_another_disk() {
    let (store, fake, id) = setup();
    fake.busy_next(30);
    assert!(matches!(
        create(&store, &fake, id, 1000, 120, Some(50)),
        Err(SetupError::Rental(Failure::Busy(Some(30))))
    ));
    assert!(matches!(
        create(&store, &fake, id, 1030, 120, Some(60)),
        Err(SetupError::InvalidIntent)
    ));
    assert!(fake.find(LABEL).unwrap().is_empty());
    let made = create(&store, &fake, id, 1030, 120, Some(50)).unwrap();
    // The first deadline, not one counted from the repeat.
    assert_eq!(made.machine.deadline.as_deref(), Some("1720"));
    assert_eq!(ops(&store, id).len(), 1);
}

#[test]
fn an_intent_past_its_deadline_gives_way_to_a_new_one() {
    let (store, fake, id) = setup();
    fake.busy_next(30);
    assert!(create(&store, &fake, id, 1000, 120, None).is_err());
    fake.set_time(5000);
    let made = create(&store, &fake, id, 5000, 120, None).unwrap();
    assert_eq!(made.machine.deadline.as_deref(), Some("5720"));
    assert_eq!(ops(&store, id)[0].1.as_deref(), Some("expired"));
}

#[test]
fn the_first_deadline_ends_where_the_months_money_does() {
    // $0.036 left buys an hour, and 10 minutes of it are kept for a wake.
    for (spent, deadline) in [(39.964, Some("4000")), (39.99, None)] {
        let (store, fake, id) = setup();
        let cost = MachineCost {
            month: "1970-01".into(),
            service_cost: Some(spent),
            told: false,
        };
        store.put_machine_cost(id, &cost).unwrap();
        match (create(&store, &fake, id, 1000, 7200, None), deadline) {
            (Ok(made), Some(_)) => assert_eq!(made.machine.deadline.as_deref(), deadline),
            (Err(SetupError::LimitReached), None) => {
                assert!(fake.find(LABEL).unwrap().is_empty());
            }
            (got, _) => panic!("{got:?}"),
        }
    }
}

/// A machine that is up and has passed no step.
pub(super) fn made() -> (Store, Fake, i64, String) {
    let (store, fake, id) = setup();
    fake.up_at_once();
    let machine = create(&store, &fake, id, 1000, 120, None).unwrap().machine;
    (store, fake, id, machine.id)
}

pub(super) fn inputs<'a>(
    network: &'a network::fake::Fake,
    token: &'a steps::TokenOf<'a>,
) -> Inputs<'a> {
    Inputs {
        email: "yard@example.com",
        repo: "owner/name",
        commit: "0123456789abcdef0123456789abcdef01234567",
        token,
        network,
        reach: Reach {
            yardd: "100.64.0.1".parse().unwrap(),
            worker_port: 7879,
            api_port: 443,
            denied_port: 22,
            other: "100.64.0.2".parse().unwrap(),
        },
        url: "https://yard.example.com",
        worker_token_days: 30,
        repos: &[],
        toolchain: None,
        tools: &[],
        terminal: "rental ssh machine",
        connected: &|| true,
        slot: &|| Ok(()),
    }
}

pub(super) fn exited(code: i64, stdout: &str) -> CommandStatus {
    CommandStatus {
        state: CommandState::Exited,
        exit_code: Some(code),
        stdout: stdout.into(),
        stderr: String::new(),
    }
}

fn step(store: &Store, fake: &Fake, id: i64) -> Result<Outcome, SetupError> {
    let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
    let network = network::fake::Fake::default();
    let inputs = inputs(&network, &|_, _| Ok(TOKEN.to_string()));
    // What no test queues an answer for passes, the network's rules included.
    fake.answer_runs(|_| Ok(exited(0, "connected connected timed-out")));
    prepare(store, fake, id, 1100, &inputs, &redactor)
}

fn exits(fake: &Fake, code: i64, stderr: &str) {
    fake.queue_run_answer(Ok(CommandStatus {
        state: CommandState::Exited,
        exit_code: Some(code),
        stdout: String::new(),
        stderr: stderr.into(),
    }));
}

#[test]
fn deletion_during_setup_stops_before_network_and_preserves_deletion() {
    let (store, fake, id, _) = made();
    let network = network::fake::Fake::default();
    let token = |_: &str, _: &serde_json::Value| {
        let mut row = store.rented_machine(id).unwrap().unwrap();
        row.wanted = "deleted".into();
        row.leaving_step = Some("drained".into());
        store.update_rented_machine(&row).unwrap();
        Ok(TOKEN.to_string())
    };
    let inputs = inputs(&network, &token);
    let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
    fake.answer_runs(|_| Ok(exited(0, "connected connected timed-out")));
    exits(&fake, 0, ""); // users already exist
    exits(&fake, 1, "missing binary");
    assert!(matches!(
        prepare(&store, &fake, id, 1100, &inputs, &redactor),
        Err(SetupError::InvalidIntent)
    ));
    let row = store.rented_machine(id).unwrap().unwrap();
    assert_eq!(row.wanted, "deleted");
    assert_eq!(row.leaving_step.as_deref(), Some("drained"));
    assert_eq!(row.setup_step.as_deref(), Some("users"));
    assert!(
        !fake
            .commands()
            .iter()
            .any(|sent| sent.command.contains("tailscale"))
    );
}

#[test]
fn a_restart_or_lost_answer_costs_a_check_and_never_repeats_a_finished_step() {
    let (store, fake, id, _) = made();
    // `users` is missing, and the answer of the action that makes it is lost.
    exits(&fake, 1, "there is no user");
    fake.queue_run_answer(Err(Failure::NoAnswer));
    assert!(matches!(
        step(&store, &fake, id),
        Err(SetupError::Rental(Failure::NoAnswer))
    ));
    // It had worked: one check says so. `binary` then waits for its unit.
    exits(&fake, 0, "");
    exits(&fake, 1, "yard is not installed");
    exits(&fake, 0, "");
    exits(&fake, 0, "");
    exits(&fake, 75, "still fetching");
    let before = fake.commands().len();
    assert_eq!(
        step(&store, &fake, id).unwrap(),
        Outcome::Running(Step::Binary)
    );
    assert_eq!(fake.commands().len() - before, 5);
    // The unit has ended since: `users` is not looked at again. The network
    // is asked twice, and the token, services, clones and last check once;
    // a successful clone check also clears any finished setup unit.
    let before = fake.commands().len();
    assert_eq!(step(&store, &fake, id).unwrap(), Outcome::Prepared);
    assert_eq!(fake.commands().len() - before, 8);
    assert_eq!(step(&store, &fake, id).unwrap(), Outcome::Prepared);
    assert_eq!(fake.commands().len() - before, 8);
    assert_eq!(
        ops(&store, id)[1..],
        [
            ("setup:users".into(), Some("passed".to_string())),
            ("setup:binary".into(), Some("passed".to_string())),
        ]
    );
}

#[test]
fn unrecognized_or_inconsistent_setup_history_is_not_reported_prepared() {
    let (store, fake, id, _) = made();
    let mut row = store.rented_machine(id).unwrap().unwrap();
    row.setup_step = Some("unknown".into());
    store.update_rented_machine(&row).unwrap();
    assert!(matches!(
        step(&store, &fake, id),
        Err(SetupError::InvalidIntent)
    ));
    assert!(fake.commands().is_empty());

    row.setup_step = Some("made".into());
    store.update_rented_machine(&row).unwrap();
    store
        .begin_machine_op(id, "setup:binary", "key", 1100000)
        .unwrap();
    assert!(matches!(
        step(&store, &fake, id),
        Err(SetupError::InvalidIntent)
    ));
    assert!(fake.commands().is_empty());
    assert_eq!(ops(&store, id).last().unwrap().1, None);
}

#[test]
fn a_third_failure_stops_the_machine_and_says_why_without_the_token() {
    let (store, fake, id, machine) = made();
    let mut row = store.rented_machine(id).unwrap().unwrap();
    row.setup_step = Some("users".into());
    store.update_rented_machine(&row).unwrap();
    let mut said = Vec::new();
    for _ in 0..3 {
        exits(&fake, 1, "yard is not installed");
        exits(&fake, 0, "");
        exits(&fake, 0, "");
        exits(&fake, 1, &format!("first line\nno build for {TOKEN}\n"));
        exits(&fake, 1, "yard is not installed");
        // The stop's answer is lost too.
        fake.lose_next_stop_answer();
        said.push(format!("{:?}", step(&store, &fake, id)));
    }
    assert!(said[0].starts_with("Ok(Failed") && said[0].contains("no build for"));
    assert!(said[2].contains("NoAnswer"));
    // No more commands: the machine is only stopped, and counted until it is.
    let sent = fake.commands().len();
    fake.set_state(&machine, State::Stopped);
    let Outcome::Stopped { why, stopped: true } = step(&store, &fake, id).unwrap() else {
        panic!("not stopped");
    };
    assert!(why.starts_with("setup stopped at step binary: first line\nno build for"));
    assert_eq!(fake.commands().len(), sent);
    assert_eq!(counted(&store, id), 100_000);

    // The token went only as standard input, once for each try.
    let row = store.rented_machine(id).unwrap().unwrap();
    let kept = format!(
        "{row:?} {:?} {said:?} {why}",
        store.machine_ops(id).unwrap()
    );
    assert!(!kept.contains(TOKEN), "{kept}");
    let commands = fake.commands();
    assert!(commands.iter().all(|sent| !sent.command.contains(TOKEN)));
    let carried = commands.iter().filter(|sent| sent.stdin == TOKEN);
    assert_eq!(carried.count(), 3);
    assert_eq!(
        commands.iter().filter(|s| s.stdin.contains(TOKEN)).count(),
        3
    );

    // Started again later, it has three new tries.
    let mut row = row;
    row.wanted = "up".into();
    store.update_rented_machine(&row).unwrap();
    fake.set_state(&machine, State::Up);
    exits(&fake, 1, "");
    exits(&fake, 1, "no space");
    exits(&fake, 1, "");
    assert!(matches!(
        step(&store, &fake, id).unwrap(),
        Outcome::Failed { step: Step::Binary, line } if line == "no space"
    ));
}

#[test]
fn failed_steps_show_earlier_lines_without_secrets() {
    let (store, fake, id, _) = made();
    let secret = "this-is-a-known-secret-value";
    let redactor = Redactor::new(vec![secret.into()], Box::new(|_| false), None, Vec::new());
    let network = network::fake::Fake::default();
    let inputs = inputs(&network, &|_, _| Ok(TOKEN.to_string()));
    fake.answer_runs(|_| Ok(exited(0, "connected connected timed-out")));
    let output = format!(
        "discarded one\ndiscarded two\n{secret}\n{}\nlast error",
        (4..=21)
            .map(|n| format!("cause {n}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    for attempt in 0..3 {
        exits(&fake, 1, "missing user");
        exits(&fake, 1, &output);
        exits(&fake, 1, "still missing");
        let outcome = prepare(&store, &fake, id, 1100 + attempt, &inputs, &redactor).unwrap();
        let text = match outcome {
            Outcome::Failed { line, .. } => line,
            Outcome::Stopped { why, .. } => why,
            other => panic!("{other:?}"),
        };
        assert!(text.contains("cause 4"), "{text}");
        assert!(!text.contains("discarded two"), "{text}");
        assert!(text.contains("last error"), "{text}");
        assert!(!text.contains(secret), "{text}");
    }
}

#[test]
fn a_refused_step_stops_the_machine_at_once() {
    // The service says no to the first check, the action or the second check.
    for answered in [&[][..], &[1], &[1, 0]] {
        let (store, fake, id, _) = made();
        for &code in answered {
            exits(&fake, code, "there is no user");
        }
        fake.queue_run_answer(Err(Failure::Refused("commands are off".into())));
        assert_eq!(
            step(&store, &fake, id).unwrap(),
            Outcome::Stopped {
                why: "setup stopped at step users: commands are off".into(),
                stopped: false,
            }
        );
        assert_eq!(store.rented_machine(id).unwrap().unwrap().wanted, "asleep");
        assert!(ops(&store, id).iter().all(|(name, answer)| {
            // Only the stop still waits for the service.
            name == "stop" || answer.is_some()
        }));
    }
}

#[test]
fn a_stop_that_found_the_machine_stopped_still_gives_three_new_tries() {
    let (store, fake, id, machine) = made();
    let fail = || {
        exits(&fake, 1, "");
        exits(&fake, 1, "no user");
        exits(&fake, 1, "");
        step(&store, &fake, id).unwrap()
    };
    let want = |wanted: &str| {
        let mut row = store.rented_machine(id).unwrap().unwrap();
        row.wanted = wanted.into();
        store.update_rented_machine(&row).unwrap();
    };
    for _ in 0..2 {
        assert!(matches!(fail(), Outcome::Failed { .. }));
    }
    want("asleep");
    fake.set_state(&machine, State::Stopped);
    assert!(matches!(
        step(&store, &fake, id).unwrap(),
        Outcome::Stopped { stopped: true, .. }
    ));
    want("up");
    fake.set_state(&machine, State::Up);
    assert!(matches!(fail(), Outcome::Failed { .. }));
}

#[test]
fn recovering_a_stopped_machine_ends_its_cost() {
    let (store, fake, id) = setup();
    fake.lose_next_make_answer();
    assert!(create(&store, &fake, id, 1000, 120, None).is_err());
    // Its deadline passes before anyone looks for it.
    fake.set_time(5000);
    create(&store, &fake, id, 5000, 120, None).unwrap();
    assert_eq!(store.open_machine_run(id).unwrap(), None);
    assert_eq!(counted(&store, id), 4_000_000);
}
