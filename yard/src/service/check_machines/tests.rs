//! Prevent a check counted that did not pass, one run paid for twice, spend
//! past the limit, and a lane's secrets on a rented machine.

use std::sync::Arc;

use super::*;
use crate::config::Fraction;
use crate::ports::git::fake::FakeGit;
use crate::ports::rental::Limits;
use crate::ports::rental::fake::Fake;
use crate::service::gate::tests::spec;
use crate::store::testing::TicketEvents;
use crate::store::testing::{routing, ticket};
use crate::testing::TempDir;
use crate::types::{CommitSha, Timestamp};
use crate::values::clock::fake::FakeClock;
use crate::values::runner::LaneToken;

const NOW: Duration = Duration::ZERO;
const SECRET: &str = "lane-token-text";

/// One repo's check machines over a fake rental, git and clock. The clock
/// starts at the real time, which the fake rental reads deadlines against.
pub(crate) struct Rig {
    pub(crate) store: Store,
    pub(crate) clock: Arc<FakeClock>,
    git: FakeGit,
    pub(crate) rental: Fake,
    settings: CheckMachines,
    _dir: TempDir,
}

impl Rig {
    pub(crate) fn new(machines: u32) -> Rig {
        let real = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let clock = Arc::new(FakeClock::new(Timestamp(real.as_millis() as i64)));
        let store = Store::in_memory(clock.clone())
            .unwrap()
            .with_routing(routing());
        let dir = TempDir::new("check-machines", "setup");
        let setup = dir.path().join("setup.sh");
        std::fs::write(&setup, "echo the setup script").unwrap();
        let git = FakeGit::new();
        git.track_changes();
        let rental = Fake::default();
        rental.up_at_once();
        let settings = CheckMachines {
            enabled: true,
            repos: vec!["example/widgets".into()],
            machines,
            monthly_limit_usd: Some(Fraction(1.0)),
            setup_script: Some(setup),
            env: vec!["ONLY_ON_MACHINES=ci".into()],
            ..Default::default()
        };
        Rig {
            store,
            clock,
            git,
            rental,
            settings,
            _dir: dir,
        }
    }

    pub(crate) fn remote(&self) -> Remote<'_> {
        Remote {
            rental: &self.rental,
            settings: &self.settings,
            repo: "example/widgets",
            check: "sh check.sh 'all'",
            test_report: None,
            check_env: vec!["SLOT={slot_dir}".into()],
            role: Some("surveyor"),
            git: &self.git,
            poll: Duration::from_millis(1),
        }
    }

    /// A claimed ticket's check of `head`, saved on the remote, and its key.
    pub(crate) fn check(&self, head: &str) -> (String, JobSpec) {
        let id = ticket(&self.store, "t", &[]).id;
        let worktree = self.git.worktree("example/widgets", id).unwrap();
        let claimed = crate::conductor::event::Event::Claimed {
            holder: "run@h".into(),
            worktree: worktree.clone(),
        };
        let (name, payload) = claimed.to_record().unwrap();
        self.store.append_event(id, &name, &payload).unwrap();
        self.git.set_head(CommitSha(head.into()));
        self.git.save_wip(&worktree).unwrap();
        let run = self.store.start_run(id, "h").unwrap();
        let job = self.store.new_job(run, id, JobKind::Check).unwrap();
        let spec = JobSpec {
            ticket: id,
            worktree: worktree.path,
            head: Some(CommitSha(head.into())),
            token: Some(LaneToken(SECRET.into())),
            ..spec(JobKind::Check)
        };
        (job.key, spec)
    }

    fn offer(&self, key: &str, spec: &JobSpec) -> Offer {
        let remote = self.remote();
        if !remote.wants(&self.store, spec).unwrap() {
            return Offer::No;
        }
        remote.offer(&self.store, key, spec, &|| Ok(())).unwrap()
    }

    fn drive(&self, key: &str) -> Option<JobState> {
        self.remote().drive(&self.store, key, NOW).unwrap()
    }

    /// Send a check of `head` and drive it until its command runs.
    fn running(&self, head: &str) -> (String, JobSpec) {
        let (key, spec) = self.check(head);
        assert_eq!(self.offer(&key, &spec), Offer::Sent(handle_of(&key)));
        assert_eq!(self.drive(&key), None);
        (key, spec)
    }

    pub(crate) fn start_of(&self, key: &str) -> (String, u64) {
        let run = self.store.check_machine_run(key).unwrap().unwrap();
        let start = run.start.unwrap();
        (start.machine_id, start.process.unwrap())
    }

    pub(crate) fn end(&self, key: &str, exit: i64, stdout: &str) -> JobState {
        let (machine, process) = self.start_of(key);
        self.rental.finish(&machine, process, exit, stdout);
        self.drive(key).unwrap()
    }

    fn usage(&self, key: &str) -> CheckMachineUsage {
        let run = self.store.check_machine_run(key).unwrap().unwrap();
        run.usage.unwrap()
    }

    pub(crate) fn pass_time(&self, seconds: i64) {
        self.clock
            .step(Timestamp(self.store.now().0 + seconds * 1000));
    }

    /// How many checks were started on machines, by their commands.
    fn started(&self) -> usize {
        let sent = self.rental.commands();
        let runs = |c: &&crate::ports::rental::fake::Sent| c.command.contains("run-check.sh' ");
        sent.iter().filter(runs).count()
    }
}

/// Missing or unreadable remote reports must never invent named failures;
/// a named remote failure must retain evidence for the exact head only.
#[test]
fn named_remote_failures_keep_their_evidence_for_a_local_rerun() {
    for report in [
        None,
        Some("broken xml"),
        Some("<testsuite><testcase name=\"a\"/></testsuite>"),
        Some("<testsuite><testcase name=\"a\"><failure/></testcase></testsuite>"),
    ] {
        let rig = Rig::new(1);
        let mut remote = rig.remote();
        remote.test_report = Some("target/junit.xml");
        let (key, spec) = rig.check("abc");
        assert_eq!(
            remote.offer(&rig.store, &key, &spec, &|| Ok(())).unwrap(),
            Offer::Sent(handle_of(&key))
        );
        assert_eq!(remote.drive(&rig.store, &key, NOW).unwrap(), None);
        let command = rig.rental.commands().last().unwrap().command.clone();
        assert!(command.contains("rm -f --"), "{command}");
        if let Some(report) = report {
            rig.rental
                .set_file("/home/lane/checkout/target/junit.xml", report);
        }
        rig.rental
            .set_file("/opt/yard-check/check.log", "remote full log");
        let (machine, process) = rig.start_of(&key);
        rig.rental
            .finish(&machine, process, 1, "remote tail\n# yard-check failed 1");
        assert_eq!(
            remote.drive(&rig.store, &key, NOW).unwrap(),
            Some(JobState::Failed)
        );
        assert!(lost(&rig.store, &handle_of(&key)));
        let first = rerun(&rig.store, &spec).unwrap();
        assert_eq!(
            first.is_some(),
            report.is_some_and(|r| r.contains("<failure/>"))
        );
        if let Some(first) = first {
            assert_eq!(first.log, "remote full log");
            assert_eq!(first.report, report.unwrap());
        }
        let other = JobSpec {
            head: Some(CommitSha("other".into())),
            ..spec.clone()
        };
        assert_eq!(rerun(&rig.store, &other).unwrap(), None);
        let merge = JobSpec {
            command: Some(crate::ports::job_runner::CheckCommand::new("true")),
            ..spec
        };
        assert_eq!(rerun(&rig.store, &merge).unwrap(), None);
    }
}

#[test]
fn a_passed_check_is_billed_with_its_idle_time_and_no_secret_reaches_its_machine() {
    let rig = Rig::new(1);
    // Main moved on since the head left it: the check reads main as the lane
    // has it, as it would there.
    rig.git.set_main_head(CommitSha("newer-main".into()));
    let (key, spec) = rig.running("abc");
    let sent = rig.rental.commands();
    let run = sent.last().unwrap();
    assert_eq!(
        run.command,
        format!(
            "'/opt/yard-check/run-check.sh' 'https://github.com/example/widgets.git' \
             '{}' 'abc' 'newer-main' '32' '2400' 'sh check.sh '\\''all'\\''' \
             'SLOT=/home/lane/slot' 'CARGO_TARGET_DIR=/home/lane/build' 'ONLY_ON_MACHINES=ci'",
            wip_ref(&format!("yard/{}", spec.ticket))
        )
    );
    let inputs: Vec<&str> = sent.iter().map(|c| c.stdin.as_str()).collect();
    assert_eq!(inputs, ["echo the setup script", PREPARE, DRIVER, ""]);
    assert!(!format!("{sent:?}").contains(SECRET));

    rig.pass_time(600);
    let state = rig.end(&key, 0, "ok\n# yard-check passed abc\n");
    assert_eq!(state, JobState::Succeeded);
    assert!(!lost(&rig.store, &handle_of(&key)));
    let usage = rig.usage(&key);
    // Ten minutes of work and five idle, at $0.036 an hour.
    assert_eq!(usage.seconds, 900);
    assert!((usage.dollars - 0.009).abs() < 1e-9);
    let result = result(&rig.store, &handle_of(&key)).unwrap();
    assert_eq!(
        result.log,
        "the check passed on check machine yard-check-1 (900 s, $0.01)"
    );
}

/// A wrong pass merges a broken commit; a wrong failure starts a fix job.
#[test]
fn every_end_but_a_pass_of_that_head_is_a_lost_job_and_the_head_is_not_sent_again() {
    use CheckMachineResult::{Failed, NoResult};
    for (exit, said, expected) in [
        (1, "# yard-check failed 3\n", Failed),
        (0, "", NoResult),
        (0, "# yard-check passed other\n", NoResult),
        (0, "# yard-check passed abc\nmore\n", NoResult),
        (75, "setup failed\n", NoResult),
        (1, "# yard-check passed abc\n", NoResult),
    ] {
        let rig = Rig::new(1);
        let (key, spec) = rig.running("abc");
        assert_eq!(rig.end(&key, exit, said), JobState::Failed, "{said}");
        assert_eq!(rig.usage(&key).result, expected, "{said}");
        assert!(lost(&rig.store, &handle_of(&key)), "{said}");
        assert_eq!(rig.offer("again", &spec), Offer::No, "{said}");
    }

    // Its machine deleted by hand.
    let rig = Rig::new(1);
    let (key, _) = rig.running("abc");
    rig.rental.remove(&rig.start_of(&key).0);
    assert_eq!(rig.drive(&key), Some(JobState::Failed));
    assert_eq!(rig.usage(&key).result, NoResult);

    // Running past its longest time, its machine stopped.
    let rig = Rig::new(1);
    let (key, _) = rig.running("abc");
    rig.pass_time(70 * 60);
    assert_eq!(rig.drive(&key), Some(JobState::Failed));
    assert_eq!(rig.usage(&key).result, NoResult);
    let id = rig.start_of(&key).0;
    assert_eq!(rig.rental.read(&id).unwrap().state, State::Stopping);
}

#[test]
fn checks_run_at_once_on_a_machine_each_and_the_next_waits_for_one() {
    for machines in [2, 3] {
        let rig = Rig::new(machines);
        let runs: Vec<_> = (0..machines)
            .map(|n| rig.running(&format!("head-{n}")).0)
            .collect();
        let used: std::collections::BTreeSet<String> =
            rig.rental.running().into_iter().map(|(id, _)| id).collect();
        assert_eq!(used.len(), machines as usize);

        let (next, spec) = rig.check("next");
        assert_eq!(rig.offer(&next, &spec), Offer::Busy);
        // The machine that is freed, still up, takes it.
        rig.end(&runs[1], 0, "# yard-check passed head-1");
        assert_eq!(rig.offer(&next, &spec), Offer::Sent(handle_of(&next)));
        assert_eq!(rig.drive(&next), None);
        assert_eq!(rig.start_of(&next).0, rig.start_of(&runs[1]).0);
    }
}

#[test]
fn nothing_is_rented_past_the_limit_or_without_known_hours() {
    let hours = |hours_remaining| {
        Ok(Limits {
            hours_remaining,
            period_end: None,
            hourly_dollars: Some(0.036),
        })
    };
    for limits in [
        hours(Some(1.9)),
        hours(None),
        Ok(Limits {
            hours_remaining: Some(100.0),
            period_end: None,
            hourly_dollars: None,
        }),
        Err(Failure::NoAnswer),
    ] {
        let rig = Rig::new(1);
        rig.rental.set_limits(limits.clone());
        let (key, spec) = rig.check("abc");
        assert_eq!(rig.offer(&key, &spec), Offer::No, "{limits:?}");
        assert!(rig.rental.find("yard-check-1").unwrap().is_empty());
    }
    // The most a check can cost is 90 minutes at $0.036, $0.054: a limit of
    // $0.10 has room for one under way, not two.
    let mut rig = Rig::new(2);
    rig.settings.monthly_limit_usd = Some(Fraction(0.10));
    rig.running("one");
    let (key, spec) = rig.check("two");
    assert_eq!(rig.offer(&key, &spec), Offer::No);
    assert_eq!(rig.rental.running().len(), 1);
}

#[test]
fn only_a_listed_repos_whole_check_of_a_clean_saved_head_is_sent() {
    type Change = fn(&mut Rig, &mut JobSpec);
    let cases: [(&str, Change); 7] = [
        ("dirty worktree", |rig, _| rig.git.touch()),
        ("unsaved head", |_, spec| {
            spec.head = Some(CommitSha("newer".into()));
        }),
        ("merge step's or host's command", |_, spec| {
            spec.command = Some(crate::ports::job_runner::CheckCommand::new("sh other.sh"));
        }),
        ("no head", |_, spec| spec.head = None),
        ("review", |_, spec| spec.kind = JobKind::Review),
        ("repo not listed", |rig, _| {
            rig.settings.repos = vec!["example/other".into()];
        }),
        ("turned off", |rig, _| rig.settings.enabled = false),
    ];
    for (name, change) in cases {
        let mut rig = Rig::new(1);
        let (key, mut spec) = rig.check("abc");
        change(&mut rig, &mut spec);
        assert_eq!(rig.offer(&key, &spec), Offer::No, "{name}");
        assert!(rig.store.check_machine_run(&key).unwrap().is_none());
    }
}

#[test]
fn a_check_that_inherits_a_variable_from_its_host_stays_there() {
    let rig = Rig::new(1);
    let (_, spec) = rig.check("abc");
    let mut remote = rig.remote();
    remote.check_env = vec!["HOME".into(), "CARGO_HOME".into()];
    assert!(remote.wants(&rig.store, &spec).unwrap());
    remote.check_env.push("WHICH_TESTS".into());
    assert!(!remote.wants(&rig.store, &spec).unwrap());
}

/// Idle time a later run uses is paid for once, and none after a stop.
#[test]
fn a_machines_time_is_billed_once() {
    let rig = Rig::new(1);
    let (first, _) = rig.running("one");
    rig.pass_time(600);
    rig.end(&first, 0, "# yard-check passed one");
    rig.pass_time(60);
    let (second, _) = rig.running("two");
    rig.pass_time(600);
    rig.end(&second, 0, "# yard-check passed two");
    assert_eq!(rig.usage(&first).seconds, 900);
    // 600 of work and 300 idle, 240 of which the first run paid for.
    assert_eq!(rig.usage(&second).seconds, 660);

    // Stopped inside the time paid ahead: what nothing used is taken back,
    // from as far back as it was billed.
    let rig = Rig::new(1);
    let (first, spec) = rig.running("one");
    rig.pass_time(600);
    rig.end(&first, 0, "# yard-check passed one");
    let (second, _) = rig.running("two");
    rig.pass_time(10);
    rig.end(&second, 0, "# yard-check passed two");
    let (third, third_spec) = rig.check("three");
    assert_eq!(
        rig.offer(&third, &third_spec),
        Offer::Sent(handle_of(&third))
    );
    rig.rental.lose_next_start_answer();
    rig.pass_time(10);
    rig.drive(&third);
    let billed = [&first, &second, &third].map(|key| rig.usage(key).seconds);
    assert_eq!(billed, [620, 0, 0]);
    let events = rig.store.events(spec.ticket).unwrap();
    let shown = lines(events.iter().map(|e| (e.name.as_str(), &e.payload)));
    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains(": pass, 620 s, $"), "{shown:?}");

    // Past its longest time its machine is stopped at once: no idle.
    let rig = Rig::new(1);
    let (key, _) = rig.running("abc");
    rig.pass_time(70 * 60);
    rig.drive(&key);
    assert_eq!(rig.usage(&key).seconds, 70 * 60);
}

/// `yardd` keeps nothing of a run in memory, so each drive is as after a
/// restart.
#[test]
fn a_restart_goes_on_with_the_run_and_never_starts_it_twice() {
    let mut rig = Rig::new(1);
    let (key, _) = rig.running("abc");
    // Turned off meanwhile: a run under way still finishes.
    rig.settings.enabled = false;
    assert_eq!(rig.drive(&key), None);
    assert_eq!(rig.started(), 1);
    let state = rig.end(&key, 0, "# yard-check passed abc");
    assert_eq!(state, JobState::Succeeded);

    // The start's answer was lost: the command may be running.
    let rig = Rig::new(1);
    let (key, spec) = rig.check("abc");
    rig.offer(&key, &spec);
    rig.rental.lose_next_start_answer();
    assert_eq!(rig.drive(&key), Some(JobState::Failed));
    assert_eq!(rig.started(), 1);
    let id = &rig.rental.find("yard-check-1").unwrap()[0].id;
    assert_eq!(rig.rental.read(id).unwrap().state, State::Stopping);

    // Yardd died between recording the start and recording its process.
    let rig = Rig::new(1);
    let (key, spec) = rig.check("abc");
    rig.offer(&key, &spec);
    let start = CheckMachineStart {
        key: key.clone(),
        machine_id: "fake-1".into(),
        process: None,
    };
    rig.store.start_check_machine(&start).unwrap();
    assert_eq!(rig.drive(&key), Some(JobState::Failed));
    assert_eq!(rig.started(), 0);

    // The answer to making the machine was lost: the next look finds it.
    let rig = Rig::new(1);
    let (key, spec) = rig.check("abc");
    rig.offer(&key, &spec);
    rig.rental.lose_next_make_answer();
    assert_eq!(rig.drive(&key), None);
    assert_eq!(rig.drive(&key), None);
    assert_eq!(rig.rental.find("yard-check-1").unwrap().len(), 1);
    assert_eq!(rig.rental.running().len(), 1);
}

#[test]
fn a_stopped_ticket_ends_its_run_and_does_not_count_as_a_no_result() {
    let rig = Rig::new(1);
    let (key, spec) = rig.running("abc");
    let mut ended = Vec::new();
    stop_ticket(
        Some(&rig.rental),
        &rig.store,
        spec.ticket,
        &|_| true,
        &mut |key| {
            ended.push(key.to_string());
            Ok(())
        },
        &mut |key, error| panic!("{key}: {error}"),
    )
    .unwrap();
    assert_eq!(ended, std::slice::from_ref(&key));
    assert!(rig.rental.running().is_empty());
    assert_eq!(rig.usage(&key).result, CheckMachineResult::Stopped);
    assert_eq!(rig.store.check_machine_no_results().unwrap(), None);
}

#[test]
fn a_machine_is_kept_five_minutes_and_made_or_started_again_after() {
    let rig = Rig::new(1);
    let ahead = |rig: &Rig| {
        let machine = rig.rental.find("yard-check-1").unwrap().remove(0);
        let deadline: u64 = machine.deadline.unwrap().parse().unwrap();
        deadline - seconds(&rig.store)
    };
    let (first, _) = rig.running("one");
    assert_eq!(ahead(&rig), 15 * 60);
    rig.pass_time(120);
    // A running check's deadline moves on with it.
    assert_eq!(rig.drive(&first), None);
    assert_eq!(ahead(&rig), 15 * 60);
    rig.end(&first, 0, "# yard-check passed one");
    assert_eq!(ahead(&rig), 5 * 60);

    let id = rig.start_of(&first).0;
    rig.rental.set_state(&id, State::Stopped);
    let (second, spec) = rig.check("two");
    rig.offer(&second, &spec);
    // Started by one look, used by the next.
    rig.drive(&second);
    rig.drive(&second);
    assert_eq!(rig.start_of(&second).0, id);
    rig.end(&second, 0, "# yard-check passed two");

    rig.rental.remove(&id);
    let (third, _) = rig.running("three");
    assert_ne!(rig.start_of(&third).0, id);
}

#[test]
fn three_no_results_in_a_row_stop_sending_for_an_hour_and_tell_the_role_once() {
    let rig = Rig::new(2);
    let alerts = |rig: &Rig| {
        let posts = rig
            .store
            .posts_from(YARDD, Timestamp(0), &[PostKind::Alert]);
        posts.unwrap()
    };
    let no_result = |head: &str| {
        let key = rig.running(head).0;
        rig.end(&key, 75, "");
    };
    no_result("a");
    no_result("b");
    // A failed check is an answer from the machine, so it breaks the row.
    let key = rig.running("c").0;
    rig.end(&key, 1, "# yard-check failed 1");
    no_result("d");
    no_result("e");
    // Admitted before the third, and waiting for a machine since.
    let (waiting, waiting_spec) = rig.check("w");
    assert!(rig.remote().wants(&rig.store, &waiting_spec).unwrap());
    // Two at once: the fourth in a row must not tell the role again.
    let last = [rig.running("f").0, rig.running("g").0];
    assert!(alerts(&rig).is_empty());
    for key in &last {
        rig.end(key, 75, "");
    }
    let told = alerts(&rig);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].addressee, "surveyor");

    let offered = rig
        .remote()
        .offer(&rig.store, &waiting, &waiting_spec, &|| Ok(()));
    assert_eq!(offered.unwrap(), Offer::No);

    let (key, spec) = rig.check("h");
    rig.pass_time(59 * 60);
    assert_eq!(rig.offer(&key, &spec), Offer::No);
    rig.pass_time(60);
    assert_eq!(rig.offer(&key, &spec), Offer::Sent(handle_of(&key)));
}
