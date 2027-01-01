use super::*;
use crate::ports::rental::fake::Fake;
use crate::store::machine_asks::UP;
use crate::store::machines::MachineCost;
use crate::store::{QuestionBody, testing};
use crate::types::CommitSha;

fn config(limit: u32, size: &str) -> Config {
    let text = crate::config::testing::full("yard.db").replace(
        "[service]\n",
        "[service]\nworker_listen = \"127.0.0.1:7879\"\n",
    );
    let text = text.replace("[roles.flywheel]\n", "[roles.flywheel]\nchief = true\n");
    Config::parse(
        &format!(
            "{text}\n[rentals.boat]\nkind = \"boat\"\nkey_path = \"boat.key\"\n\
             [network]\nkind = \"tailscale\"\ntag = \"tag:yard-rented\"\nkey_path = \"network.key\"\n\
             [hosts.rented-1]\nlanes = 1\nbuilds = 1\n[hosts.rented-1.rented]\n\
             rental = \"boat\"\nsize = \"{size}\"\nmonthly_limit_usd = {limit}\n"
        ),
        std::path::Path::new("config"),
    )
    .unwrap()
}

struct World {
    store: Store,
    fake: Arc<Fake>,
    config: Config,
    now: i64,
    worktree: Option<WorktreeState>,
}

impl World {
    fn new() -> Self {
        let config = config(40, "default");
        let fake = Arc::new(Fake::default());
        fake.set_terms(Some(0.0), Some("$20 a month"));
        Self {
            store: testing::store().0.with_routing(config.park_routing()),
            fake,
            config,
            now: 1_000,
            worktree: None,
        }
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        self.output(args).map(|output| output.text)
    }

    fn output(&self, args: &[&str]) -> Result<Output, String> {
        let args = ["yard", "host"].iter().chain(args);
        let crate::cli::Command::Host { command } =
            crate::cli::Cli::try_parse_from(args).unwrap().command
        else {
            unreachable!()
        };
        Asks {
            store: &self.store,
            config: &self.config,
            rental: &|_| Some(self.fake.clone()),
            worktree: &|_| Ok(self.worktree.clone()),
            now: self.now,
        }
        .run(&command)
        .map_err(|error| error.to_string())
    }

    fn question(&self, item: KeepItem) -> i64 {
        self.store
            .open_machine_ask(item, "rented-1")
            .unwrap()
            .expect("a question is open")
    }

    fn say(&self, question: i64, words: &str) {
        self.store
            .new_post(&NewPost {
                sender: OWNER.into(),
                addressee: None,
                kind: PostKind::Answer,
                ticket: None,
                reply_to: Some(question),
                body: words.into(),
            })
            .unwrap();
    }

    fn rented() -> Self {
        let world = Self::new();
        world.run(&["rent", "rented-1"]).unwrap();
        world.say(world.question(KeepItem::Spend), "A. Yes, rent it");
        world
    }

    fn machine(&self) -> RentedMachine {
        self.store.live_rented_machine("rented-1").unwrap().unwrap()
    }
}

#[test]
fn filing_refuses_a_question_for_a_different_host() {
    let world = World::new();
    let ask = RentAsk {
        host: "another-host".into(),
        service: "boat".into(),
        size: "default".into(),
        hourly_price: 0.036,
        storage_price: 0.0,
        plan: "$20 a month".into(),
        monthly_limit: 40.0,
    };
    let asks = Asks {
        store: &world.store,
        config: &world.config,
        rental: &|_| Some(world.fake.clone()),
        worktree: &|_| Ok(None),
        now: world.now,
    };
    assert!(
        asks.file(KeepItem::Spend, "rented-1", ask.question())
            .is_err()
    );
    assert_eq!(
        world
            .store
            .open_machine_ask(KeepItem::Spend, "another-host")
            .unwrap(),
        None
    );
}

#[test]
fn rent_asks_once_with_the_price_it_read() {
    let world = World::new();
    let said = world.run(&["rent", "rented-1"]).unwrap();
    let id = world.question(KeepItem::Spend);
    assert_eq!(said, format!("rented-1: asked the owner in P-{id}"));
    let ask = RentAsk::from_body(&world.store.post(id).unwrap().body).unwrap();
    assert_eq!(
        (ask.hourly_price, ask.plan.as_str(), ask.monthly_limit),
        (0.036, "$20 a month", 40.0)
    );
    let again = world.run(&["rent", "rented-1"]).unwrap_err();
    assert!(again.contains(&format!("P-{id}")), "{again}");
}

#[test]
fn rent_refuses_a_price_it_cannot_read_and_a_limit_below_the_plan() {
    let mut world = World::new();
    let refused = |world: &World, why: &str| {
        let error = world.run(&["rent", "rented-1"]).unwrap_err();
        assert!(error.contains(why), "{error}");
    };
    world.fake.set_terms(None, Some("$20 a month"));
    refused(&world, "can't read the price of a stopped machine");
    world.fake.set_terms(Some(0.0), Some("the good one"));
    refused(&world, "can't read the plan's price");
    world.fake.set_terms(Some(0.0), Some("$20 a month"));
    world.fake.set_limits(Err(Failure::NoAnswer));
    refused(&world, "can't read the price from boat");
    world.fake = Arc::new(Fake::default());
    world.fake.set_terms(Some(0.0), Some("$20 a month"));
    world.config = config(19, "default");
    refused(&world, "the limit of $19 a month is below the $20");
}

#[test]
fn a_changed_config_asks_again_only_for_more_than_the_yes() {
    let mut world = World::rented();
    let before = world.machine();
    for (limit, size) in [(40, "default"), (30, "default"), (40, "small")] {
        world.config = config(limit, size);
        let said = world.run(&["rent", "rented-1"]).unwrap();
        assert!(said.contains(&before.question), "{said}");
    }
    assert_eq!(world.machine(), before);
    world.config = config(40, "large");
    let said = world.run(&["rent", "rented-1"]).unwrap();
    assert!(said.contains("asked the owner"), "{said}");
}

/// Sleep never stops a machine half set up or leaving, and a second one
/// changes nothing but a wait for the jobs or a refused start.
#[test]
fn sleep_records_what_is_wanted() {
    let world = World::rented();
    let sleep = |now: bool| match now {
        true => world.run(&["sleep", "rented-1", "--now"]),
        false => world.run(&["sleep", "rented-1"]),
    };
    let set = |edit: &dyn Fn(&mut RentedMachine)| {
        let mut machine = world.machine();
        edit(&mut machine);
        world.store.update_rented_machine(&machine).unwrap();
    };
    assert!(sleep(true).is_err(), "it is not made yet");
    set(&|machine| {
        machine.service_id = Some("m-1".into());
        machine.setup_step = Some("tools".into());
    });
    assert!(sleep(true).is_err(), "it is being set up");
    set(&|machine| {
        machine.setup_step = None;
        machine.leaving_step = Some("saving".into());
    });
    assert!(sleep(true).is_err(), "it is leaving");
    let refused = "boat refused to start it: no credit left";
    for (wanted, why, now, after) in [
        (UP, "t-1 needs it", false, SLEEP_WHEN_DONE),
        (UP, "t-1 needs it", true, "yard host sleep --now"),
        (ASLEEP, SLEEP_WHEN_DONE, true, "yard host sleep --now"),
        (
            ASLEEP,
            "yard host sleep --now",
            false,
            "yard host sleep --now",
        ),
        (
            ASLEEP,
            "idle: no ticket for 20 minutes",
            false,
            "idle: no ticket for 20 minutes",
        ),
        (ASLEEP, refused, false, SLEEP_WHEN_DONE),
    ] {
        set(&|machine| {
            machine.leaving_step = None;
            machine.wanted = wanted.into();
            machine.why = why.into();
        });
        sleep(now).unwrap();
        let machine = world.machine();
        assert_eq!(
            (machine.wanted.as_str(), machine.why.as_str()),
            (ASLEEP, after),
            "{why}"
        );
    }
}

#[test]
fn delete_lists_tickets_and_commits_that_are_not_pushed() {
    let mut world = World::rented();
    let ticket = testing::ticket(&world.store, "placed", &[]).id;
    world
        .store
        .append_event(ticket, "placed", &serde_json::json!({"host": "rented-1"}))
        .unwrap();
    let first_line = |world: &World| {
        let id = world.question(KeepItem::Deletion);
        let body = world.store.post(id).unwrap().body;
        world.say(id, "B. No");
        QuestionBody::parse(&body).unwrap().context[0].clone()
    };
    // Asleep: only what yard last knew.
    let commit = "a".repeat(40);
    world
        .store
        .append_event(
            ticket,
            WIP_SAVED,
            &serde_json::json!({"commit": commit, "after_job": 1, "kept": true}),
        )
        .unwrap();
    world.run(&["delete", "rented-1"]).unwrap();
    assert_eq!(
        first_line(&world),
        format!(
            "{ticket}: the machine can't be read now. From what yard last knew: commit {commit} \
             was not pushed, and yard's own host keeps a copy."
        )
    );
    // Connected: read now.
    world.store.worker_registered("rented-1", "1").unwrap();
    let head = "b".repeat(40);
    world.worktree = Some(WorktreeState {
        head: CommitSha(head.clone()),
        uncommitted: vec!["a.rs".into(), "b.rs".into()],
    });
    world.run(&["delete", "rented-1"]).unwrap();
    assert_eq!(
        first_line(&world),
        format!("{ticket}: commit {head} is not pushed, and 2 changed files are uncommitted.")
    );
    assert_eq!(world.machine().wanted, "up", "a no records nothing");
}

#[test]
fn delete_warning_does_not_read_unrelated_ticket_history() {
    let mut world = World::new();
    let ticket = testing::ticket(&world.store, "placed", &[]).id;
    world
        .store
        .append_event(
            ticket,
            WIP_SAVED,
            &serde_json::json!({"commit": "abc", "after_job": 1, "kept": true}),
        )
        .unwrap();
    for _ in 0..100 {
        world
            .store
            .append_event(ticket, "unrelated", &serde_json::json!({}))
            .unwrap();
    }
    let operation = testing::count_operation(&mut world.store);
    let asks = Asks {
        store: &world.store,
        config: &world.config,
        rental: &|_| Some(world.fake.clone()),
        worktree: &|_| Ok(None),
        now: world.now,
    };
    assert!(
        asks.lost_with(ticket, false)
            .unwrap()
            .contains("commit abc was not pushed")
    );
    assert!(
        operation.taken().event_rows <= 2,
        "deletion warning read unrelated history"
    );
}

#[test]
fn list_prints_every_rented_host() {
    let world = World::new();
    assert_eq!(
        world.run(&["list"]).unwrap(),
        "HOST      ID  WANTED  STATE       REASON  SPENT  LIMIT  DISK KEPT UNTIL\n\
         rented-1  -   -       not rented  -       $0.00  $40    -"
    );
    let mut world = World::rented();
    // A machine yard has asked for but not yet made has no id to show.
    let made = world.run(&["list"]).unwrap();
    assert_eq!(
        made.lines().nth(1).unwrap().split_whitespace().nth(1),
        Some("-")
    );
    let mut machine = world.machine();
    machine.service_id = Some("m-1".into());
    machine.wanted = "asleep".into();
    machine.why = "idle".into();
    world.store.update_rented_machine(&machine).unwrap();
    // 2026-12-01 00:00 UTC, up for ten hours, read on the third.
    let start = 1_796_083_200_000;
    let run = world
        .store
        .begin_machine_run(machine.id, start, 0.036)
        .unwrap();
    world.now = start + 2 * DAY_MS;
    world
        .store
        .end_machine_run(run, start + 10 * 3_600_000)
        .unwrap();
    world.config = config(30, "default");
    let cells = |world: &World| {
        let text = world.run(&["list"]).unwrap();
        let line = text.lines().nth(1).unwrap().to_string();
        line.split_whitespace()
            .map(String::from)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        cells(&world),
        [
            "rented-1",
            "m-1",
            "asleep",
            "stopped",
            "idle",
            "$0.36",
            "$30",
            "2026-12-15"
        ]
    );
    let json = world.output(&["list"]).unwrap().value;
    assert_eq!(json[0]["id"], "m-1");
    // The service's own figure counts when it is higher.
    world
        .store
        .put_machine_cost(
            machine.id,
            &MachineCost {
                month: "2026-12".into(),
                service_cost: Some(1.5),
                told: false,
            },
        )
        .unwrap();
    assert_eq!(cells(&world)[5], "$1.50");
}
