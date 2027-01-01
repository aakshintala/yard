//! A rented machine from the command that asks for it to the one that deletes
//! it, and what the pass does when its setup does not go straight through
//! (machines.md sections 2 to 4).

use std::sync::Mutex;

use super::*;
use crate::ports::rental::Failure;
use crate::service::machines::asks::Asks;
use crate::service::machines::setup::join_tests::Machine as Simulated;
use crate::service::{actor, deploy};
use crate::store::{NewPost, OWNER, PostKind};

const DEVICE: &str = "yard-rented-1";

/// Everything a person prepares, and no machine yet.
struct Renting {
    world: World,
    /// What the setup scripts would have done on the machine.
    on: Arc<Mutex<Simulated>>,
    dir: crate::testing::TempDir,
}

impl Renting {
    fn new(name: &str) -> Renting {
        let dir = crate::testing::TempDir::new("machines", name);
        let mut config = config_in(&dir, &format!("{RENTAL}{}", rented_host(HOST)));
        config.client.url = Some("https://yard.example.com".into());
        let store = open(&dir, &config);
        let mut world = World::on(store, config);
        world.fake.up_at_once();
        world.price(0.036);
        world.setup = Some(SettingUp {
            commit: Some("0123456789abcdef0123456789abcdef01234567"),
            email: Box::new(|| Some("yard@example.com".into())),
            token: Box::new(|_, _, _| Ok("ghs_notarealtoken".into())),
            slot: Box::new(|_, _, _| Ok(())),
        });
        let on = Arc::new(Mutex::new(Simulated {
            probe: "connected connected timed-out".into(),
            signed_in: true,
            ..Simulated::default()
        }));
        let renting = Renting { world, on, dir };
        renting.on_join(|| ());
        renting
    }

    fn toolchain(&mut self) {
        let script = self.dir.join("toolchain.sh");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        self.world
            .config
            .hosts
            .get_mut(HOST)
            .unwrap()
            .rented
            .as_mut()
            .unwrap()
            .toolchain = Some(script);
    }

    /// The machine joins the private network when its setup step says so, and
    /// `then` runs before that step's answer comes back.
    fn on_join(&self, then: impl Fn() + Send + 'static) {
        let (on, network) = (self.on.clone(), self.world.network.clone());
        self.world.fake.answer_runs(move |sent| {
            let joins = |on: &Simulated| on.acted.get("network").copied();
            let mut on = on.lock().unwrap();
            let before = joins(&on);
            let answer = on.answer(sent);
            if joins(&on) != before {
                network.insert(Device {
                    id: "d-1".into(),
                    name: DEVICE.into(),
                });
                then();
            }
            answer
        });
    }

    fn host(&self, args: &[&str]) -> String {
        let args = ["yard", "host"].iter().chain(args);
        let crate::cli::Command::Host { command } =
            crate::cli::Cli::try_parse_from(args).unwrap().command
        else {
            unreachable!()
        };
        let asks = Asks {
            store: &self.world.store,
            config: &self.world.config,
            rental: &|_| Some(self.world.fake.clone()),
            worktree: &|_| Ok(None),
            now: self.world.now(),
        };
        asks.run(&command).unwrap().text
    }

    fn says(&self, item: KeepItem, words: &str) {
        let asked = self.world.store.open_machine_ask(item, HOST).unwrap();
        let post = NewPost {
            sender: OWNER.into(),
            addressee: None,
            kind: PostKind::Answer,
            ticket: None,
            reply_to: Some(asked.expect("a question is open")),
            body: words.into(),
        };
        self.world.store.new_post(&post).unwrap();
    }

    /// Asked for and agreed to.
    fn rent(&self) {
        self.host(&["rent", HOST]);
        assert!(
            self.world
                .store
                .live_rented_machine(HOST)
                .unwrap()
                .is_none()
        );
        self.says(KeepItem::Spend, "A. Yes, rent it");
    }

    /// Look until the machine is set up.
    fn set_up(&self) {
        for _ in 0..20 {
            self.world.after(MINUTE);
            if self.world.row().service_id.is_some() && self.world.row().setup_step.is_none() {
                return;
            }
        }
        panic!("still at {:?}: {}", self.world.row(), self.card());
    }

    /// The service's id for the machine.
    fn id(&self) -> String {
        self.world.row().service_id.unwrap()
    }

    /// The machine has stopped, and its worker's connection ended.
    fn stopped(&self, worker: &Arc<Connection>) {
        self.world.shared.workers.remove(worker);
        self.world.fake.set_state(&self.id(), State::Stopped);
        self.world.after(MINUTE);
    }

    fn acted(&self, step: &str) -> u32 {
        let on = self.on.lock().unwrap();
        on.acted.get(step).copied().unwrap_or(0)
    }

    fn looked_at(&self, step: &str) -> usize {
        let step = format!("Setup step `{step}`");
        let sent = self.world.fake.commands();
        sent.iter().filter(|s| s.command.contains(&step)).count()
    }

    fn card(&self) -> String {
        testing::connection(&self.world.store)
            .query_row(
                "SELECT coalesce(group_concat(card), '') FROM role_alerts",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn on_network(&self) -> bool {
        !self.world.network.find(DEVICE).unwrap().is_empty()
    }
}

fn open(dir: &std::path::Path, config: &Config) -> Store {
    Store::open(
        &dir.join("yard.db"),
        Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(START),
        )),
    )
    .unwrap()
    .with_routing(config.park_routing())
}

/// The whole life of a machine, each part driven as in the real service: the
/// person's commands and answers, and looks at the machine.
#[test]
fn a_machine_is_rented_set_up_used_slept_woken_limited_and_deleted() {
    let mut renting = Renting::new("life");
    let script = renting.dir.join("toolchain.sh");
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    renting
        .world
        .config
        .hosts
        .get_mut(HOST)
        .unwrap()
        .rented
        .as_mut()
        .unwrap()
        .toolchain = Some(script.clone());

    // Rent: nothing is made before the yes, and one machine after it.
    renting.rent();
    let worker = renting.world.connect();
    renting.set_up();
    assert_eq!(renting.world.wants().0, UP);
    assert_eq!(renting.world.alerts(), [] as [String; 0]);
    for step in ["users", "binary", "network", "token", "services", "clones"] {
        assert_eq!(renting.acted(step), 1, "{step}");
    }
    assert!(renting.on_network());
    let token = renting.on.lock().unwrap().worker_token.clone();
    let holds = |token: &str| {
        let caller = actor::resolve_bearer(&renting.world.store, token, "test");
        caller.unwrap().is_some()
    };
    assert!(holds(&token));

    // A ticket keeps it up; when it is done, the machine sleeps.
    let world = &renting.world;
    world.ends_jobs.store(true, Ordering::SeqCst);
    let ticket = world.job();
    world.run(HOUR);
    assert_eq!((world.wants().0.as_str(), world.sent("stop")), (UP, 0));
    let key = world.store.jobs(ticket).unwrap().remove(0).key;
    let ended = (None, Default::default());
    world.store.end_job_unfenced(&key, "done", ended).unwrap();
    world.store.close_ticket(ticket).unwrap();
    world.run(30 * MINUTE);
    assert_eq!(
        world.wants(),
        (ASLEEP.into(), "idle: no ticket for 20 minutes".into())
    );
    assert_eq!(world.sent("stop"), 1);
    renting.stopped(&worker);

    // A deploy leaves it out and wakes nothing.
    let asleep = deploy::asleep(&world.config, &world.store).unwrap();
    assert_eq!(asleep, [HOST]);
    let deploy = world
        .store
        .begin_deploy(&"b".repeat(40), &[])
        .unwrap()
        .unwrap();
    world.store.leave_out_asleep(deploy.id, &asleep).unwrap();
    world.run(HOUR);
    world.store.end_deploy(deploy.id, "done").unwrap();
    assert_eq!((world.wants().0.as_str(), world.sent("start")), (ASLEEP, 0));

    assert_eq!(renting.acted("toolchain"), 1);
    // A ticket on its disk wakes it; a changed toolchain is checked and run
    // before a connecting worker can take work.
    std::fs::write(&script, "#!/bin/sh\n# changed\nexit 0\n").unwrap();
    let looked = renting.looked_at("network");
    let final_checks = renting.looked_at("check");
    let ticket = world.asks();
    world.after(MINUTE);
    assert_eq!(world.wants(), (UP.into(), format!("{ticket} needs it")));
    assert_eq!(world.sent("start"), 1);
    assert!(world.shared.rests(HOST));
    world.after(MINUTE);
    assert!(renting.looked_at("network") > looked);
    assert_eq!(renting.acted("toolchain"), 2);
    assert!(world.shared.rests(HOST));
    // The worker can still be updating: no final check or login runs again.
    world.after(MINUTE);
    assert_eq!(renting.acted("toolchain"), 2);
    assert_eq!(renting.looked_at("check"), final_checks);
    assert!(!world.shared.rests(HOST));
    assert_eq!(world.wants().0, UP);
    let worker = renting.world.connect();
    let world = &renting.world;
    assert_eq!((renting.acted("network"), renting.acted("token")), (1, 1));
    assert!(world.alerts().is_empty(), "{}", renting.card());

    // The month's money ends: its job is stopped, and then the machine.
    let mut agreed = world.row();
    (agreed.hourly_price, agreed.monthly_limit) = (1.0, 6.0);
    world.store.update_machine_yes(&agreed).unwrap();
    world.price(1.0);
    world.job();
    world.run(7 * HOUR);
    assert_eq!(
        world.wants(),
        (ASLEEP.into(), "its monthly limit is reached".into())
    );
    assert_eq!((world.jobs(), world.sent("stop")), (0, 2));
    renting.stopped(&worker);
    world.asks();
    world.run(HOUR);
    assert_eq!(world.sent("start"), 1);

    // Delete: nothing before the yes, then its access goes with the machine.
    let id = renting.id();
    renting.host(&["delete", HOST]);
    world.after(MINUTE);
    assert!(renting.on_network() && world.fake.read(&id).is_ok());
    renting.says(KeepItem::Deletion, "A. Yes, delete it");
    world.run(30 * MINUTE);
    assert!(!renting.on_network());
    let caller = actor::resolve_bearer(&world.store, &token, "test").unwrap();
    assert!(caller.is_none());
    assert_eq!(world.fake.read(&id).err(), Some(Failure::Gone));
    assert!(world.store.live_rented_machine(HOST).unwrap().is_none());
}

/// A yes to delete that lands while the machine joins the network takes it
/// off again in the same look, and setup goes no further.
#[test]
fn a_yes_to_delete_during_the_network_step_wins_once_the_step_returns() {
    let renting = Renting::new("delete-in-step");
    renting.rent();
    let store = open(&renting.dir, &renting.world.config);
    let store = Mutex::new(store);
    renting.on_join(move || {
        let store = store.lock().unwrap();
        let mut row = store.live_rented_machine(HOST).unwrap().unwrap();
        row.wanted = DELETED.into();
        row.why = "the owner's yes to P-7".into();
        store.update_rented_machine(&row).unwrap();
    });
    // One look makes the machine, and the next takes it up to the network.
    renting.world.after(MINUTE);
    let id = renting.id();
    renting.world.after(MINUTE);
    assert_eq!(renting.acted("network"), 1);
    assert!(!renting.on_network());
    renting.world.run(30 * MINUTE);
    assert!(!renting.on_network());
    assert_eq!(renting.acted("network"), 1);
    assert_eq!((renting.acted("token"), renting.acted("services")), (0, 0));
    assert_eq!(
        renting.world.fake.read(&id).err(),
        Some(Failure::Gone),
        "{:?}",
        renting.world.row()
    );
}

/// Setup that can't go on stops the machine and says what to do, no ticket
/// starts it, and `yard host rent` goes on with the same machine.
#[test]
fn a_setup_that_stopped_goes_on_with_the_same_machine_when_asked() {
    let mut renting = Renting::new("halt");
    renting.rent();
    let _worker = renting.world.connect();
    renting.on.lock().unwrap().probe = "connected connected connected".into();
    renting.world.run(10 * MINUTE);
    let (wanted, why) = renting.world.wants();
    assert_eq!(wanted, ASLEEP);
    assert!(why.starts_with("setup stopped at step network"), "{why}");
    assert_eq!(renting.world.alerts(), ["machine rented-1 setup"]);
    assert!(renting.card().contains("yard host rent rented-1"));
    let (body, detail): (String, String) = testing::connection(&renting.world.store).query_row(
        "SELECT body, coalesce(detail, '') FROM posts WHERE body LIKE '%setup stopped%' ORDER BY id DESC LIMIT 1",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert!(body.contains("Show the detail"), "{body}");
    assert!(detail.contains("setup stopped at step network"), "{detail}");
    let id = renting.id();
    renting.world.fake.set_state(&id, State::Stopped);
    renting.world.asks();
    renting.world.run(HOUR);
    assert_eq!(renting.world.sent("start"), 0);

    renting.on.lock().unwrap().probe = "connected connected timed-out".into();
    renting.host(&["rent", HOST]);
    renting.set_up();
    assert_eq!(renting.id(), id);
    assert!(renting.world.alerts().is_empty(), "{}", renting.card());
    assert_eq!(renting.acted("users"), 1);
}

/// The sign-in is the person's: they are told the terminal command, and setup
/// ends by itself once they have signed in.
#[test]
fn a_person_is_told_how_to_sign_in_and_setup_goes_on_by_itself() {
    let mut renting = Renting::new("sign-in");
    renting.rent();
    let _worker = renting.world.connect();
    renting.on.lock().unwrap().signed_in = false;
    renting.world.run(20 * MINUTE);
    assert_eq!(renting.world.alerts(), ["machine rented-1 signin"]);
    let terminal = format!("rental ssh {}", renting.id());
    assert!(renting.card().contains(&terminal), "{}", renting.card());
    let post: String = testing::connection(&renting.world.store).query_row(
        "SELECT body FROM posts WHERE body LIKE '%waits for you to sign in%' ORDER BY id DESC LIMIT 1",
        [], |row| row.get(0),
    ).unwrap();
    assert!(post.contains(&terminal), "{post}");
    for name in renting.world.config.harness.keys() {
        assert!(post.contains(name), "{post}");
    }
    renting.on.lock().unwrap().signed_in = true;
    renting.set_up();
    assert!(renting.world.alerts().is_empty());
}

/// Step 2 may read its build's runs and checks, and each repo is cloned with a
/// token of its own: a token reaches one repo.
#[test]
fn each_setup_token_reads_one_repo_and_only_what_its_step_needs() {
    let mut renting = Renting::new("tokens");
    let other = renting.world.config.repos.values().next().unwrap().clone();
    let own = renting.world.config.own_repo().unwrap().to_string();
    renting.world.config.service.own_repo = Some(own.clone());
    let repos = &mut renting.world.config.repos;
    repos.insert("owner/second".into(), other);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = asked.clone();
    renting.world.setup.as_mut().unwrap().token = Box::new(move |_, repo, reads| {
        kept.lock().unwrap().push((repo.to_string(), reads.clone()));
        Ok(format!("ghs_for_{repo}"))
    });
    renting.rent();
    let _worker = renting.world.connect();
    renting.set_up();

    let build = serde_json::json!({"contents": "read", "actions": "read", "checks": "read"});
    let clone = serde_json::json!({"contents": "read"});
    let repos: Vec<String> = renting.world.config.repos.keys().cloned().collect();
    let mut expected = vec![(own, build)];
    expected.extend(repos.iter().map(|repo| (repo.clone(), clone.clone())));
    assert_eq!(*asked.lock().unwrap(), expected);
    let lines: Vec<String> = repos.iter().map(|r| format!("ghs_for_{r}")).collect();
    let sent = renting.world.fake.commands();
    assert!(sent.iter().any(|sent| sent.stdin == lines.join("\n")));
}

/// A price above the yes during setup stops the machine at once.
#[test]
fn a_price_rise_during_setup_stops_the_machine() {
    let mut renting = Renting::new("price-in-setup");
    renting.rent();
    let _worker = renting.world.connect();
    renting.on.lock().unwrap().signed_in = false;
    renting.world.run(20 * MINUTE);
    assert_eq!(renting.world.sent("stop"), 0);
    renting.world.price(1.0);
    renting.world.run(11 * MINUTE);
    assert_eq!(renting.world.wants(), (ASLEEP.into(), PRICE_UP.into()));
    assert_eq!(renting.world.sent("stop"), 1);
}

/// A host without a toolchain still waits for services to be repaired on wake.
#[test]
fn wake_reserves_a_host_without_a_toolchain_until_services_are_repaired() {
    let mut renting = Renting::new("wake-services");
    renting.rent();
    let worker = renting.world.connect();
    renting.set_up();
    renting.world.run(30 * MINUTE);
    renting.stopped(&worker);
    renting
        .on
        .lock()
        .unwrap()
        .done
        .retain(|step| step != "services");
    renting.world.asks();
    renting.world.after(MINUTE);
    assert!(renting.world.shared.rests(HOST));
    renting.world.after(MINUTE);
    assert_eq!(renting.acted("services"), 2);
    assert!(!renting.world.shared.rests(HOST));
}

/// A disk-only wake cannot spend the work setup's extra time or money.
#[test]
fn a_disk_only_wake_skips_the_toolchain_and_sleeps_again() {
    let mut renting = Renting::new("disk-wake-toolchain");
    renting.toolchain();
    renting.rent();
    let worker = renting.world.connect();
    renting.set_up();
    renting.world.run(30 * MINUTE);
    renting.stopped(&worker);
    std::fs::write(
        renting.dir.join("toolchain.sh"),
        "#!/bin/sh\n# changed\nexit 0\n",
    )
    .unwrap();
    let checks = renting.looked_at("toolchain");
    let stops = renting.world.sent("stop");
    renting.world.after(9 * DAY);
    assert_eq!(renting.world.sent("start"), 1);
    assert_eq!(renting.world.row().setup_step, None);
    renting.world.after(MINUTE);
    assert_eq!(renting.world.sent("stop"), stops + 1);
    assert_eq!(renting.world.wants().0, ASLEEP);
    assert_eq!(renting.looked_at("toolchain"), checks);
    assert_eq!(renting.acted("toolchain"), 1);
}

/// A refused start of a finished host is cleared by the sleep command.
#[test]
fn a_refused_wake_of_a_finished_host_can_be_cleared_by_sleep() {
    let mut renting = Renting::new("refused-wake-toolchain");
    renting.toolchain();
    renting.rent();
    let worker = renting.world.connect();
    renting.set_up();
    renting.world.run(30 * MINUTE);
    renting.stopped(&worker);
    renting
        .world
        .fake
        .refuse_next_machine_start("no credit left");
    renting.world.asks();
    renting.world.after(MINUTE);
    assert_eq!(renting.world.wants().0, ASLEEP);
    assert_eq!(renting.world.row().setup_step, None);
    assert!(
        renting.card().contains("yard host sleep"),
        "{}",
        renting.card()
    );
    renting.host(&["sleep", HOST]);
    assert!(!start_was_refused(&renting.world.wants().1));
}

/// A wake that gives up is seen at once: a `yard host rent` before the next
/// look starts the machine again, and no stop is counted as unasked.
#[test]
fn a_rent_right_after_a_wake_gave_up_starts_the_machine_again() {
    let mut renting = Renting::new("wake-halt");
    renting.rent();
    let worker = renting.world.connect();
    renting.set_up();
    let id = renting.id();
    renting.world.run(30 * MINUTE);
    renting.stopped(&worker);
    renting.world.run(5 * MINUTE);
    renting.on.lock().unwrap().probe = "connected connected connected".into();
    renting.world.asks();
    for _ in 0..10 {
        renting.world.after(MINUTE);
        if renting.world.wants().1.starts_with("setup stopped") {
            break;
        }
    }
    let (wanted, why) = renting.world.wants();
    assert_eq!(wanted, ASLEEP, "{why}");
    assert!(why.starts_with("setup stopped at step network"), "{why}");

    renting.world.fake.set_state(&id, State::Stopped);
    renting.on.lock().unwrap().probe = "connected connected timed-out".into();
    let started = renting.world.sent("start");
    renting.host(&["rent", HOST]);
    renting.world.after(MINUTE);
    assert_eq!(renting.world.wants().0, UP, "{:?}", renting.world.row());
    assert_eq!(renting.world.sent("start"), started + 1);
}
