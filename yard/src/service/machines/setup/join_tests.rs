//! Setup steps 3 to 9 on a machine that remembers what was done to it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::join::{Tool, worker_toml};
use super::steps::{Inputs, Outcome, Step, prepare, wake};
use super::tests::{LABEL, exited, inputs, made, ops};
use super::*;
use crate::ports::network::{Device, fake::Fake as Network};
use crate::ports::redact::Redactor;
use crate::ports::rental::CommandStatus;
use crate::ports::rental::fake::{Fake, Sent};
use crate::service::actor;
use crate::worker::WorkerConfig;

const HOUR: u64 = 60 * 60;

/// What the scripts would have done, by step.
#[derive(Default)]
pub(in crate::service::machines) struct Machine {
    pub(in crate::service::machines) done: Vec<String>,
    /// How many times each step's action ran.
    pub(in crate::service::machines) acted: BTreeMap<String, u32>,
    /// The secrets' files, by path.
    pub(in crate::service::machines) files: BTreeMap<String, String>,
    pub(in crate::service::machines) worker_token: String,
    pub(in crate::service::machines) probe: String,
    pub(in crate::service::machines) signed_in: bool,
    pub(in crate::service::machines) toolchain_hash: Option<String>,
    /// Long-running units retain their result until polled.
    pub(in crate::service::machines) units: BTreeMap<String, bool>,
    /// The answer to the command this many from now is lost.
    pub(in crate::service::machines) lose: Option<usize>,
}

impl Machine {
    /// The step and words a command carries, which its script's text ends
    /// with.
    pub(in crate::service::machines) fn answer(
        &mut self,
        sent: &Sent,
    ) -> Result<CommandStatus, Failure> {
        let (_, words) = sent
            .command
            .rsplit_once("' 'yard-setup' '")
            .or_else(|| sent.command.rsplit_once("' '"))
            .unwrap();
        let words: Vec<&str> = words.trim_end_matches('\'').split("' '").collect();
        let text = &sent.command;
        let of = |step: &str| text.contains(&format!("Setup step `{step}`"));
        let steps = [
            "users",
            "binary",
            "network",
            "token",
            "services",
            "clones",
            "toolchain",
            "logins",
            "check",
        ];
        let status = if text.contains("Write standard input to a file") {
            self.files.insert(words[0].into(), sent.stdin.clone());
            exited(0, "")
        } else if text.contains("Run a setup step that can outlast") {
            match words[0] {
                "start" => {
                    if self.units.contains_key(words[1]) {
                        exited(1, "unit already exists")
                    } else {
                        self.act(words[1]);
                        if words[1] == "toolchain" {
                            self.toolchain_hash = Some(words[4].into());
                        }
                        self.units.insert(words[1].into(), true);
                        exited(0, "")
                    }
                }
                "poll" => match self.units.get(words[1]) {
                    Some(true) => {
                        self.units.remove(words[1]);
                        exited(0, "")
                    }
                    Some(false) => exited(75, ""),
                    None => exited(3, ""),
                },
                _ => unreachable!(),
            }
        } else if text.contains("Try TCP connections") {
            exited(0, &self.probe)
        } else if of("token") && words[0] == "check" {
            let held = actor::hash(&self.worker_token);
            exited(i64::from(!sent.stdin.contains(&held)), "")
        } else if of("toolchain") && words[0] == "check" {
            exited(
                i64::from(self.toolchain_hash.as_deref() != Some(words[1])),
                "toolchain missing",
            )
        } else if of("logins") {
            exited(i64::from(!self.signed_in), "not signed in")
        } else if let Some(step) = steps.into_iter().find(|step| of(step)) {
            if words[0] == "act" {
                if step == "token" {
                    self.worker_token = self.files.remove(words[1]).unwrap();
                }
                self.act(step);
            }
            let done = step == "check" || self.done.iter().any(|done| done == step);
            exited(i64::from(!done), "it is missing")
        } else {
            exited(0, "") // unpack.py
        };
        match &mut self.lose {
            Some(0) => {
                self.lose = None;
                return Err(Failure::NoAnswer);
            }
            Some(left) => *left -= 1,
            None => {}
        }
        Ok(status)
    }

    fn act(&mut self, step: &str) {
        self.done.push(step.into());
        *self.acted.entry(step.into()).or_default() += 1;
    }
}

struct Rig {
    store: Store,
    rental: Fake,
    id: i64,
    machine: String,
    network: Network,
    on: Arc<Mutex<Machine>>,
    /// The GitHub tokens minted so far.
    minted: Cell<u32>,
    said: RefCell<String>,
    /// The host serves only tools yard cannot check.
    unchecked_only: bool,
    fiber: bool,
    connected: bool,
    slot: Result<(), String>,
    toolchain: String,
}

type Pass =
    fn(&Store, &dyn Rental, i64, u64, &Inputs<'_>, &Redactor<'_>) -> Result<Outcome, SetupError>;

impl Rig {
    fn new() -> Rig {
        let (store, rental, id, machine) = made();
        let on = Arc::new(Mutex::new(Machine {
            probe: "connected connected timed-out".into(),
            signed_in: true,
            ..Machine::default()
        }));
        let told = on.clone();
        rental.answer_runs(move |sent| told.lock().unwrap().answer(sent));
        Rig {
            store,
            rental,
            id,
            machine,
            network: Network::default(),
            on,
            minted: Cell::new(0),
            said: RefCell::default(),
            unchecked_only: false,
            fiber: false,
            connected: true,
            slot: Ok(()),
            toolchain: "#!/bin/sh\nexit 0\n".into(),
        }
    }

    /// One pass, as a `yardd` that has just started makes it: it knows only
    /// what the store holds.
    fn pass(&self, pass: Pass, now: u64) -> Result<Outcome, SetupError> {
        let mint = |_: &str, _: &serde_json::Value| {
            self.minted.set(self.minted.get() + 1);
            Ok(format!("ghs_notarealtoken{}", self.minted.get()))
        };
        let repos = ["owner/name".to_string()];
        let tool = |name: &str, status: Option<&str>| Tool {
            name: name.into(),
            status: status.map(String::from),
        };
        let mut tools = vec![tool("claude", Some("claude auth status")), tool("pi", None)];
        if self.fiber {
            tools.push(tool("fiber", Some("fiber status")));
        }
        if self.unchecked_only {
            tools.remove(0);
        }
        let connected = || self.connected;
        let slot = || self.slot.clone();
        let inputs = Inputs {
            connected: &connected,
            slot: &slot,
            repos: &repos,
            toolchain: Some(&self.toolchain),
            tools: &tools,
            ..inputs(&self.network, &mint)
        };
        let redactor = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        let ended = pass(&self.store, &self.rental, self.id, now, &inputs, &redactor);
        self.said.borrow_mut().push_str(&format!("{ended:?}\n"));
        ended
    }

    fn row(&self) -> RentedMachine {
        self.store.rented_machine(self.id).unwrap().unwrap()
    }

    /// The machine has stopped, and the person has it started again.
    fn start_again(&self, now: u64) {
        self.rental.set_state(&self.machine, State::Stopped);
        let ended = self.pass(prepare, now).unwrap();
        assert!(matches!(ended, Outcome::Stopped { stopped: true, .. }));
        let mut row = self.row();
        row.wanted = "up".into();
        self.store.update_rented_machine(&row).unwrap();
        self.rental.set_state(&self.machine, State::Up);
    }

    /// The value of every secret the machine was sent, by its file's name.
    fn secrets(&self) -> BTreeMap<String, Vec<String>> {
        let mut found = BTreeMap::<String, Vec<String>>::new();
        for sent in self.rental.commands() {
            if sent.command.contains("Write standard input to a file") {
                let name = sent.command.trim_end_matches('\'').rsplit('/').next();
                found
                    .entry(name.unwrap().into())
                    .or_default()
                    .push(sent.stdin);
            }
        }
        found
    }
}

#[test]
fn a_stop_of_yardd_at_any_command_repeats_no_finished_step_and_shows_no_secret() {
    let mut lost = 0;
    loop {
        let rig = Rig::new();
        rig.on.lock().unwrap().lose = Some(lost);
        let mut passes = 0;
        while !matches!(rig.pass(prepare, 1100), Ok(Outcome::Prepared)) {
            passes += 1;
            assert!(passes < 6, "command {lost}: {}", rig.said.borrow());
        }
        let on = rig.on.lock().unwrap();
        let once = [
            "binary",
            "clones",
            "network",
            "services",
            "token",
            "toolchain",
            "users",
        ];
        let acted: Vec<_> = on
            .acted
            .iter()
            .map(|(step, n)| (step.as_str(), *n))
            .collect();
        assert_eq!(acted, once.map(|step| (step, 1)), "command {lost}");
        assert_eq!(rig.row().setup_step, None);
        // Each step was one attempt, however often it was looked at.
        let steps: Vec<_> = ops(&rig.store, rig.id)[1..].to_vec();
        assert_eq!(steps.len(), once.len(), "command {lost}: {steps:?}");
        assert!(
            steps
                .iter()
                .all(|(_, end)| end.as_deref() == Some("passed"))
        );

        let secrets = rig.secrets();
        let names: Vec<_> = secrets.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            ["clone-token", "github-token", "join-key", "worker-token"]
        );
        let commands: String = rig
            .rental
            .commands()
            .into_iter()
            .map(|s| s.command)
            .collect();
        let kept = format!(
            "{commands}{:?}{:?}{:?}{:?}{}",
            rig.row(),
            rig.store.machine_ops(rig.id).unwrap(),
            rig.store.audit_rows().unwrap(),
            rig.rental.find(LABEL).unwrap(),
            rig.said.borrow(),
        );
        for secret in secrets.values().flatten() {
            assert!(!secret.is_empty() && !kept.contains(secret), "{secret}");
        }
        // The lost answer was past the last command: every one has been tried.
        if on.lose.is_some() {
            assert_eq!(passes, 2, "one for each step that runs in a unit");
            break;
        }
        lost += 1;
        assert!(lost < 60, "{}", rig.said.borrow());
    }
    assert!(lost > 20, "{lost}");
}

#[test]
fn completed_setup_units_are_cleared_before_the_step_is_needed_again() {
    let rig = Rig::new();
    assert_eq!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::Running(Step::Clones)
    );
    // The check can turn true just before the unit exits. Do not start the
    // next step or leave the still-running unit behind.
    rig.on.lock().unwrap().units.insert("clones".into(), false);
    assert_eq!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::Running(Step::Clones)
    );
    rig.on.lock().unwrap().units.insert("clones".into(), true);
    assert_eq!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::Running(Step::Toolchain)
    );
    assert_eq!(rig.pass(prepare, 1100).unwrap(), Outcome::Prepared);
    assert!(rig.on.lock().unwrap().units.is_empty());

    // A later setup must be able to start the same unit on the same boot.
    let mut row = rig.row();
    row.setup_step = Some("services".into());
    rig.store.update_rented_machine(&row).unwrap();
    rig.on.lock().unwrap().done.retain(|step| step != "clones");
    assert_eq!(
        rig.pass(prepare, 1200).unwrap(),
        Outcome::Running(Step::Clones)
    );
    assert_eq!(rig.pass(prepare, 1200).unwrap(), Outcome::Prepared);
    assert_eq!(rig.on.lock().unwrap().acted["clones"], 2);
}

#[test]
fn open_network_rules_stop_setup_at_once_with_the_text_to_add() {
    let rig = Rig::new();
    rig.on.lock().unwrap().probe = "connected connected refused".into();
    let Outcome::Stopped { why, .. } = rig.pass(prepare, 1100).unwrap() else {
        panic!("{}", rig.said.borrow());
    };
    assert!(why.starts_with("setup stopped at step network: the network's rules are open"));
    for text in [
        "\"tag:yard-rented\"",
        "100.64.0.1:7879",
        "100.64.0.1:22",
        "100.64.0.2:22",
    ] {
        assert!(why.contains(text), "{text}: {why}");
    }
    assert!(rig.store.tokens_of("worker:rented").unwrap().is_empty());
    // The person mends the rules and starts it again: no second key.
    rig.on.lock().unwrap().probe = "connected connected timed-out".into();
    rig.start_again(1150);
    assert_eq!(
        rig.pass(prepare, 1200).unwrap(),
        Outcome::Running(Step::Clones)
    );
    assert_eq!(rig.secrets()["join-key"].len(), 1);
}

#[test]
fn an_hour_without_a_sign_in_stops_the_machine_and_a_start_gives_another() {
    let rig = Rig::new();
    rig.on.lock().unwrap().signed_in = false;
    for step in [Step::Clones, Step::Toolchain] {
        assert_eq!(rig.pass(prepare, 1100).unwrap(), Outcome::Running(step));
    }
    for now in [1100, 1100 + HOUR - 1] {
        let Outcome::SignIn { words } = rig.pass(prepare, now).unwrap() else {
            panic!("{}", rig.said.borrow());
        };
        assert!(words.contains("`rental ssh machine`"), "{words}");
        assert!(words.contains("claude, pi (yard cannot check this one)"));
    }
    let Outcome::Stopped { why, .. } = rig.pass(prepare, 1100 + HOUR).unwrap() else {
        panic!("{}", rig.said.borrow());
    };
    assert!(why.starts_with("setup stopped at step logins: nobody signed in within an hour"));
    assert_eq!(rig.row().wanted, "asleep");

    // Started again it waits at that step, and waking it again and again does
    // not move the end of the hour.
    rig.start_again(8_000);
    let acted = rig.on.lock().unwrap().acted.clone();
    for now in [9_000, 9_000 + HOUR - 1] {
        let waits = rig.pass(wake, now).unwrap();
        assert!(matches!(waits, Outcome::SignIn { .. }), "{waits:?}");
    }
    let ended = rig.pass(wake, 9_000 + HOUR).unwrap();
    assert!(matches!(ended, Outcome::Stopped { .. }), "{ended:?}");

    // The service's own deadline cuts the next hour short: a new one follows.
    rig.start_again(14_000);
    rig.pass(wake, 14_000).unwrap();
    rig.rental.set_state(&rig.machine, State::Stopped);
    assert_eq!(
        rig.pass(prepare, 15_000).unwrap(),
        Outcome::NotUp(State::Stopped)
    );
    rig.rental.set_state(&rig.machine, State::Up);
    let waits = rig.pass(wake, 14_000 + 2 * HOUR).unwrap();
    assert!(matches!(waits, Outcome::SignIn { .. }), "{waits:?}");
    rig.on.lock().unwrap().signed_in = true;
    assert_eq!(
        rig.pass(prepare, 14_100 + 2 * HOUR).unwrap(),
        Outcome::Prepared
    );
    assert_eq!(rig.on.lock().unwrap().acted, acted);
}

#[test]
fn a_changed_toolchain_runs_again_while_waiting_for_sign_in() {
    let mut rig = Rig::new();
    rig.on.lock().unwrap().signed_in = false;
    assert_eq!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::Running(Step::Clones)
    );
    assert_eq!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::Running(Step::Toolchain)
    );
    assert!(matches!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::SignIn { .. }
    ));
    assert!(matches!(
        rig.pass(prepare, 1101).unwrap(),
        Outcome::SignIn { .. }
    ));
    assert_eq!(rig.on.lock().unwrap().acted["toolchain"], 1);
    rig.toolchain.push_str("# changed\n");
    assert_eq!(
        rig.pass(prepare, 1102).unwrap(),
        Outcome::Running(Step::Toolchain)
    );
    assert!(matches!(
        rig.pass(prepare, 1103).unwrap(),
        Outcome::SignIn { .. }
    ));
    rig.on.lock().unwrap().signed_in = true;
    assert_eq!(rig.pass(prepare, 1104).unwrap(), Outcome::Prepared);
    assert_eq!(rig.on.lock().unwrap().acted["toolchain"], 2);

    // Rerunning the script does not extend the original hour paid for sign-in.
    let mut rig = Rig::new();
    rig.on.lock().unwrap().signed_in = false;
    rig.pass(prepare, 1100).unwrap();
    rig.pass(prepare, 1100).unwrap();
    assert!(matches!(
        rig.pass(prepare, 1100).unwrap(),
        Outcome::SignIn { .. }
    ));
    rig.toolchain.push_str("# changed\n");
    assert_eq!(
        rig.pass(prepare, 1100 + HOUR - 1).unwrap(),
        Outcome::Running(Step::Toolchain)
    );
    assert!(matches!(
        rig.pass(prepare, 1100 + HOUR).unwrap(),
        Outcome::Stopped { .. }
    ));
}

#[test]
fn tools_yard_cannot_check_still_wait_for_the_person() {
    let mut rig = Rig::new();
    rig.unchecked_only = true;
    rig.on.lock().unwrap().signed_in = false;
    for step in [Step::Clones, Step::Toolchain] {
        assert_eq!(rig.pass(prepare, 1100).unwrap(), Outcome::Running(step));
    }
    let Outcome::SignIn { words } = rig.pass(prepare, 1100).unwrap() else {
        panic!("{}", rig.said.borrow());
    };
    assert!(!words.contains("fiber hub install"), "{words}");
    rig.fiber = true;
    let Outcome::SignIn { words } = rig.pass(prepare, 1101).unwrap() else {
        panic!("{}", rig.said.borrow());
    };
    assert!(
        words.contains("provider extensions") && words.contains("fiber hub install"),
        "{words}"
    );
    assert!(words.contains("pi (yard cannot check this one)"), "{words}");
    assert!(words.contains("`touch ~/.yard-signed-in`"), "{words}");
}

#[test]
fn a_host_with_no_worker_or_no_build_slot_is_not_prepared() {
    let mut rig = Rig::new();
    rig.connected = false;
    for step in [Step::Clones, Step::Toolchain] {
        assert_eq!(rig.pass(prepare, 1100).unwrap(), Outcome::Running(step));
    }
    let failed = |line: &str| Outcome::Failed {
        step: Step::Check,
        line: line.into(),
    };
    let ended = rig.pass(prepare, 1100).unwrap();
    assert_eq!(ended, failed("the worker has not connected to yardd"));
    rig.connected = true;
    rig.slot = Err("no build slot ran".into());
    assert_eq!(
        rig.pass(prepare, 1100).unwrap(),
        failed("no build slot ran")
    );
    assert_eq!(rig.row().setup_step.as_deref(), Some("logins"));
}

#[test]
fn a_start_renews_a_token_near_its_end_and_a_lost_network_identity() {
    let rig = Rig::new();
    // One pass for each step that runs in a unit, then the rest.
    for step in [Step::Clones, Step::Toolchain] {
        assert_eq!(rig.pass(prepare, 1100).unwrap(), Outcome::Running(step));
    }
    assert_eq!(rig.pass(prepare, 1100).unwrap(), Outcome::Prepared);
    let first = rig.on.lock().unwrap().worker_token.clone();
    // An older setup lacks the user-service dependency; wake repairs it.
    rig.on
        .lock()
        .unwrap()
        .done
        .retain(|done| done != "services");
    assert_eq!(rig.pass(wake, 2000).unwrap(), Outcome::Prepared);
    assert_eq!(rig.on.lock().unwrap().worker_token, first);

    let held = rig.store.tokens_of("worker:rented").unwrap();
    assert_eq!(held.len(), 1);
    // An hour is left: still good, but not for long enough.
    crate::store::testing::connection(&rig.store)
        .execute(
            "UPDATE tokens SET expires_at = ?1",
            [rig.store.now().0 + 3_600_000],
        )
        .unwrap();
    rig.on.lock().unwrap().done.retain(|done| done != "network");
    rig.network.insert(Device {
        id: "old".into(),
        name: LABEL.into(),
    });
    // `yardd` stops while the key is on its way, and `prepare` goes on.
    rig.on.lock().unwrap().lose = Some(3);
    assert!(rig.pass(wake, 3000).is_err());
    assert_eq!(rig.pass(wake, 3000).unwrap(), Outcome::Prepared);
    use crate::ports::network::PrivateNetwork;
    assert!(rig.network.find(LABEL).unwrap().is_empty());

    let on = rig.on.lock().unwrap();
    assert_ne!(on.worker_token, first);
    assert_eq!((on.acted["network"], on.acted["token"]), (2, 2));
    assert_eq!(on.acted["services"], 2);
    assert_eq!(rig.row().setup_step, None);
    let held = rig.store.tokens_of("worker:rented").unwrap();
    assert_eq!(held.len(), 2);
    assert!(held[0].revoked_at.is_some() && held[1].revoked_at.is_none());
    // Both were issued under the yes to `P-1`, and the audit says so.
    let audit = rig.store.audit_rows().unwrap();
    let issued = audit
        .iter()
        .filter(|(actor, action, _)| actor == "yardd (yes P-1)" && action.contains("issue"));
    assert_eq!(issued.count(), 2, "{audit:?}");
}

#[test]
fn the_worker_can_read_the_config_it_is_given() {
    let network = Network::default();
    let token = |_: &str, _: &serde_json::Value| Err(Failure::Gone);
    let text = worker_toml("rented", &inputs(&network, &token));
    let config = WorkerConfig::parse(&text, std::path::Path::new("/etc/yard")).unwrap();
    assert_eq!(config.host, "rented");
    assert_eq!(
        config.token_file.to_str(),
        Some("/var/lib/yard-worker/worker.token")
    );
    assert!(text.contains("yardd = \"100.64.0.1:7879\"\n"), "{text}");
}
