//! A red main files its fix (pipeline.md section 5, "A red main files its
//! fix"): one urgent `fixes_main` ticket per breakage, later red runs that
//! share a failing test noted on it, a closed one never reopened.

use super::*;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::github::{Check, CommitCi, GitHub};
use crate::types::{CommitSha, Priority};

/// Main is red at `head`, its check `test` failing with `log`; the commits
/// of `history` are main's, newest first. `Pending` reads a run not done.
struct RedRun {
    ci: Mutex<BaseCi>,
    head: Mutex<String>,
    log: Mutex<String>,
    check: Mutex<String>,
    extra_logs: Mutex<Vec<(i64, String, String)>>,
    history: Mutex<Vec<(CommitSha, CommitCi)>>,
    attempt: Mutex<u32>,
    /// Heads the next `base_head` reads answer, as main moving on.
    heads: Mutex<Vec<String>>,
}

impl RedRun {
    fn new() -> RedRun {
        RedRun {
            ci: Mutex::new(BaseCi::Red),
            head: Mutex::new(String::new()),
            log: Mutex::new(String::new()),
            check: Mutex::new("test".to_string()),
            extra_logs: Mutex::new(Vec::new()),
            history: Mutex::new(Vec::new()),
            attempt: Mutex::new(1),
            heads: Mutex::new(Vec::new()),
        }
    }

    /// Main red at `head`, which follows the red `reds` and the green
    /// `green`, with the libtest lines failing `tests`.
    fn red(&self, head: &str, reds: &[&str], green: &str, tests: &[&str]) {
        *self.head.lock().unwrap() = head.to_string();
        let lines: Vec<String> = tests
            .iter()
            .map(|test| format!("test {test} ... FAILED"))
            .collect();
        *self.log.lock().unwrap() =
            format!("running {} tests\n{}\n", tests.len(), lines.join("\n"));
        let sha = |s: &str| CommitSha(s.to_string());
        let mut history = vec![(sha(head), CommitCi::Ended("failure".to_string()))];
        history.extend(
            reds.iter()
                .map(|red| (sha(red), CommitCi::Ended("failure".to_string()))),
        );
        history.push((sha(green), CommitCi::Green));
        *self.history.lock().unwrap() = history;
    }

    fn github(&self) -> FakeCodeHost {
        let github = FakeCodeHost::new();
        let head = self.head.lock().unwrap().clone();
        let check = self.check.lock().unwrap();
        github.set_main_red_attempt(&head, &[&check], *self.attempt.lock().unwrap());
        let heads = self.heads.lock().unwrap().clone();
        github.queue_base_heads(&heads.iter().map(String::as_str).collect::<Vec<_>>());
        github.add_failed_log_in(
            &CommitSha(head.clone()),
            "CI",
            9,
            &check,
            &self.log.lock().unwrap(),
        );
        for (run, job, log) in self.extra_logs.lock().unwrap().iter() {
            github.add_failed_log_in(&CommitSha(head.clone()), "CI", *run, job, log);
        }
        github.set_history(self.history.lock().unwrap().clone());
        github
    }
}

impl Lanes for RedRun {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(*self.ci.lock().unwrap())
    }

    fn main_failed(&self, repo: &str) -> Result<Vec<Check>, ConductorError> {
        Ok(self.github().base_failed(repo)?)
    }

    fn main_run(
        &self,
        repo: &str,
        counted: &[String],
        filed: &crate::dispatcher::Filed<'_>,
    ) -> Result<Option<MainRun>, ConductorError> {
        Ok(read_main_run(&self.github(), repo, counted, filed)?)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

/// A dispatcher over `lanes` and its store.
fn red_main(name: &str, lanes: Arc<RedRun>) -> (Dispatcher, Store, TempDir) {
    red_main_config(name, lanes, |_| {})
}

fn red_main_config(
    name: &str,
    lanes: Arc<RedRun>,
    configure: impl FnOnce(&mut Config),
) -> (Dispatcher, Store, TempDir) {
    let (mut config, dir) = config(name);
    config.console = crate::config::testing::parse(
        &format!(
            "{}\n[console]\nlisten = \"127.0.0.1:0\"\n",
            crate::config::testing::full("yard.db")
        ),
        dir.path(),
    )
    .unwrap()
    .console;
    configure(&mut config);
    let clock: Arc<dyn Clock> =
        Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    (dispatcher, store, dir)
}

/// The tickets yardd filed for main, oldest first.
fn fixes(store: &Store) -> Vec<crate::store::Ticket> {
    store
        .list_tickets()
        .unwrap()
        .into_iter()
        .filter(|ticket| ticket.title.starts_with("Main is red at"))
        .collect()
}

/// The notes yardd wrote on `ticket`.
fn notes(store: &Store, ticket: TicketId) -> Vec<String> {
    store
        .ticket_decision_posts(ticket)
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd")
        .map(|post| post.body)
        .collect()
}

/// A failed push run files one urgent ticket marked `fixes_main`, naming
/// the run, the range since the last green run and the failing tests with
/// their output; more ticks at that head file nothing more.
#[test]
fn a_red_run_files_one_urgent_ticket_with_its_range_and_tests() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &["bbb222"], "aaa111", &["net::a", "net::b"]);
    let (mut dispatcher, store, _dir) = red_main("fix-files", lanes.clone());
    for _ in 0..3 {
        dispatcher.tick().unwrap();
    }
    let filed = fixes(&store);
    assert_eq!(filed.len(), 1, "one ticket for one run");
    let fix = &filed[0];
    assert!(fix.fixes_main);
    assert_eq!(fix.priority, Priority::Urgent);
    assert_eq!(fix.title, "Main is red at ccc333: net::a and 1 more");
    for part in [
        "ccc333",
        "test (run 9)",
        "aaa111..ccc333",
        "the 2 commit(s) since main's last green run: ccc333, bbb222",
        "- `net::a`",
        "- `net::b`",
        "test net::a ... FAILED",
    ] {
        assert!(fix.body.contains(part), "{part:?} in {}", fix.body);
    }
    assert!(!fix.body.contains("Red again"));
    assert!(notes(&store, fix.id).is_empty());
}

/// An aggregate check's shard failure must reach the job diagnosing main,
/// without attributing failures from an unrelated workflow to the red check.
#[test]
fn an_aggregate_red_check_includes_its_failed_shard() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &[]);
    *lanes.check.lock().unwrap() = "check".to_string();
    *lanes.log.lock().unwrap() = "tests: failure\n".to_string();
    *lanes.extra_logs.lock().unwrap() = vec![
        (9, "tests (6)".into(), "test browser::opens ... FAILED\nthread 'browser::opens' panicked: Chrome did not start\n".into()),
        (10, "check".into(), "test unrelated ... FAILED\nunrelated failure\n".into()),
    ];
    let (mut dispatcher, store, _dir) = red_main_config("fix-shard", lanes, |config| {
        for repo in config.repos.values_mut() {
            repo.main_checks = vec!["check".to_string()];
        }
    });
    dispatcher.tick().unwrap();
    let filed = fixes(&store);
    assert_eq!(filed.len(), 1);
    let body = &filed[0].body;
    assert!(body.contains("`browser::opens`"), "{body}");
    assert!(body.contains("Chrome did not start"), "{body}");
    assert!(body.contains("tests (6)"), "{body}");
    assert!(!body.contains("unrelated"), "{body}");
}

/// Failure output must survive clean-up after the failed step.
#[test]
fn a_red_run_keeps_failure_output_before_long_cleanup() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    {
        let mut log = lanes.log.lock().unwrap();
        log.push_str("thread 'net::a' panicked: expected response 200, got 500\n");
        log.push_str(&"Post job cleanup: git configuration removed\n".repeat(100));
    }
    let (mut dispatcher, store, _dir) = red_main("fix-cleanup", lanes);
    dispatcher.tick().unwrap();
    let filed = fixes(&store);
    assert_eq!(filed.len(), 1);
    assert!(
        filed[0].body.contains("expected response 200, got 500"),
        "failure output missing from filed ticket: {}",
        filed[0].body
    );
}

/// GitHub's timestamped post-job marker must not hide a preceding failure.
#[test]
fn a_red_run_keeps_failure_before_timestamped_cleanup() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    {
        let mut log = lanes.log.lock().unwrap();
        log.push_str("thread 'net::a' panicked: distinct failure\n");
        log.push_str("2026-12-02T07:28:45.9876977Z Post job cleanup.\n");
        log.push_str(&"cleanup output\n".repeat(100));
    }
    let (mut dispatcher, store, _dir) = red_main("fix-timestamped-cleanup", lanes);
    dispatcher.tick().unwrap();
    let filed = fixes(&store);
    assert_eq!(filed.len(), 1);
    assert!(filed[0].body.contains("distinct failure"));
}

/// CRLF offsets preserve UTF-8 failure output and the last 40 full lines.
#[test]
fn a_red_run_keeps_crlf_failure_before_cleanup() {
    for marker in ["Post job cleanup:", "Post job cleanup."] {
        let lanes = Arc::new(RedRun::new());
        lanes.red("ccc333", &[], "aaa111", &["net::a"]);
        {
            let mut log = lanes.log.lock().unwrap();
            *log = format!(
                "test net::a ... FAILED\r\n{}failure: café\r\n{marker}\r\ncleanup\r\n",
                "earlier output\r\n".repeat(45)
            );
        }
        let (mut dispatcher, store, _dir) = red_main("fix-crlf-cleanup", lanes);
        dispatcher.tick().unwrap();
        let filed = fixes(&store);
        assert_eq!(filed.len(), 1);
        assert!(filed[0].body.contains("failure: café"));
        assert!(!filed[0].body.contains(marker));
        assert_eq!(filed[0].body.matches("earlier output").count(), 39);
    }
}

/// Error annotations retain each failed step, and the complete log is
/// available to the ticket's lane without GitHub credentials.
#[test]
fn a_long_red_log_attaches_full_evidence_for_the_lane() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    {
        let mut log = lanes.log.lock().unwrap();
        log.push_str("##[group]Run first test\nfirst failure details\n##[error]first failed\n");
        log.push_str(&"intervening output\n".repeat(100));
        log.push_str("##[group]Run second test\nsecond failure details\n##[error]second failed\n");
        log.push_str(&"Post job cleanup: removed\n".repeat(100));
    }
    let full = lanes.log.lock().unwrap().clone();
    let (mut dispatcher, store, _dir) = red_main("fix-full-log", lanes);
    dispatcher.tick().unwrap();
    let fix = &fixes(&store)[0];
    assert!(fix.body.contains("first failure details"));
    assert!(fix.body.contains("second failure details"));
    assert!(!fix.body.contains("intervening output"));
    let id: i64 = fix
        .body
        .split("yard file get ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let lane = format!("lane:{}", fix.id);
    let row = store.readable_file(id, &lane).unwrap();
    assert_eq!(store.file_bytes(&row).unwrap(), full.as_bytes());
    let post = store.post(row.post.unwrap()).unwrap();
    assert_eq!(post.ticket, Some(fix.id));
    assert!(store.post_activations(&post).unwrap().is_empty());
    dispatcher.tick().unwrap();
    assert_eq!(fixes(&store).len(), 1);
}

#[test]
fn oversized_red_log_keeps_a_character_aligned_suffix() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    lanes.log.lock().unwrap().push_str(&"é\n".repeat(100));
    let full = lanes.log.lock().unwrap().clone();
    let (mut dispatcher, store, _dir) = red_main_config("fix-log-limit", lanes, |config| {
        config.console.as_mut().unwrap().file_max_bytes = 101;
    });
    dispatcher.tick().unwrap();
    let fix = &fixes(&store)[0];
    assert!(fix.body.contains("file size limit"));
    let id: i64 = fix
        .body
        .split("yard file get ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let row = store
        .readable_file(id, &format!("lane:{}", fix.id))
        .unwrap();
    let bytes = store.file_bytes(&row).unwrap();
    assert!(bytes.len() <= 101);
    let suffix = std::str::from_utf8(&bytes).unwrap();
    assert!(full.ends_with(suffix));
    assert!(!suffix.is_empty());
}

#[test]
fn refused_red_log_still_files_the_excerpt() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    lanes.log.lock().unwrap().push_str(&"cleanup\n".repeat(100));
    let (mut dispatcher, store, _dir) = red_main_config("fix-log-refused", lanes, |config| {
        config.console.as_mut().unwrap().file_kinds.clear();
    });
    dispatcher.tick().unwrap();
    let fix = &fixes(&store)[0];
    assert!(fix.body.contains("was not kept"));
    assert!(!fix.body.contains("yard file get"));
    assert!(fix.body.contains("cleanup"));
}

/// A run still going files nothing: only a finished red run does.
#[test]
fn a_pending_run_files_nothing() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    *lanes.ci.lock().unwrap() = BaseCi::Pending;
    let (mut dispatcher, store, _dir) = red_main("fix-pending", lanes.clone());
    dispatcher.tick().unwrap();
    assert!(fixes(&store).is_empty());
}

/// A later red run that fails the same tests, or some of them, files
/// nothing new: it is noted on the open ticket, with its new names, and
/// they join the list the next run is matched against.
#[test]
fn a_repeat_failure_notes_the_open_ticket_and_files_nothing() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    let (mut dispatcher, store, _dir) = red_main("fix-repeat", lanes.clone());
    dispatcher.tick().unwrap();
    let fix = fixes(&store)[0].id;

    lanes.red("ddd444", &["ccc333"], "aaa111", &["net::a"]);
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    dispatcher.tick().unwrap();
    assert_eq!(fixes(&store).len(), 1, "the same test files nothing new");
    let noted = notes(&store, fix);
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert!(noted[0].contains("ddd444"));
    assert!(noted[0].contains("aaa111..ddd444"));
    assert!(!noted[0].contains("New to this ticket's list"));

    lanes.red(
        "eee555",
        &["ddd444", "ccc333"],
        "aaa111",
        &["net::a", "net::c"],
    );
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    // Only `net::c` is failing now: it joined the list, so it matches.
    lanes.red("fff666", &["eee555"], "aaa111", &["net::c"]);
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert_eq!(fixes(&store).len(), 1);
    let noted = notes(&store, fix);
    assert_eq!(noted.len(), 3, "{noted:?}");
    assert!(noted[1].contains("New to this ticket's list:\n\n- `net::c`"));
    let body = &store.ticket(fix).unwrap().body;
    assert!(!body.contains("eee555"), "the body is not rewritten");
    let listed = store.main_fixes(&fixes(&store)[0].repo).unwrap();
    assert_eq!(listed[0].tests, vec!["net::a", "net::c"]);
}

/// A run that shares no failing test with the open ticket files its own;
/// one that overlaps both is noted on the oldest.
#[test]
fn a_different_breakage_files_its_own_ticket() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    let (mut dispatcher, store, _dir) = red_main("fix-other", lanes.clone());
    dispatcher.tick().unwrap();
    lanes.red("ddd444", &["ccc333"], "aaa111", &["disk::b"]);
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    let filed = fixes(&store);
    assert_eq!(filed.len(), 2);
    assert!(filed[1].body.contains("- `disk::b`"));

    lanes.red(
        "eee555",
        &["ddd444", "ccc333"],
        "aaa111",
        &["disk::b", "net::a"],
    );
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert_eq!(fixes(&store).len(), 2);
    assert_eq!(notes(&store, filed[0].id).len(), 1, "the oldest takes it");
    assert!(notes(&store, filed[1].id).is_empty());
}

/// A closed fix is never reopened: a red run after it files a new ticket
/// that says it is red again after it. A green run closes nothing.
#[test]
fn a_red_run_after_the_fix_closed_files_a_new_ticket() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    let (mut dispatcher, store, _dir) = red_main("fix-again", lanes.clone());
    dispatcher.tick().unwrap();
    let first = fixes(&store)[0].id;
    *lanes.ci.lock().unwrap() = BaseCi::Green;
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert_eq!(store.ticket(first).unwrap().state, TicketState::Open);

    store.close_ticket(first).unwrap();
    lanes.red("ddd444", &[], "ccc333", &["net::a"]);
    *lanes.ci.lock().unwrap() = BaseCi::Red;
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    let filed = fixes(&store);
    assert_eq!(filed.len(), 2);
    assert_eq!(store.ticket(first).unwrap().state, TicketState::Closed);
    let again = format!("Red again after {first}.");
    assert!(filed[1].body.starts_with(&again), "{}", filed[1].body);
    assert!(notes(&store, first).is_empty());
}

/// A red main leaves a failing test's closed flake ticket closed and names
/// it in the fix it files (D-1520-1).
#[test]
fn a_red_main_names_the_closed_flake_ticket_and_leaves_it_closed() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    let (mut dispatcher, store, _dir) = red_main("fix-flake", lanes.clone());
    let flake = store
        .new_ticket(&crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Flaky test: net::a".to_string(),
            body: "Fails now and then.".to_string(),
            kind: crate::store::TicketKind::Bug,
            internal: false,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    store.close_ticket(flake).unwrap();
    dispatcher.tick().unwrap();
    let fix = &fixes(&store)[0];
    let line = format!("{flake}, now closed, tracked `net::a`.");
    assert!(fix.body.ends_with(&line), "{}", fix.body);
    assert_eq!(store.ticket(flake).unwrap().state, TicketState::Closed);
}

/// A rerun of the head that fails more tests is a new run: it is noted on
/// the open ticket with its new names, and one rerun is filed once however
/// many ticks read it; after the fix closed, a red rerun files a successor.
#[test]
fn a_rerun_at_the_same_commit_is_a_new_run() {
    let lanes = Arc::new(RedRun::new());
    lanes.red("ccc333", &[], "aaa111", &["net::a"]);
    let (mut dispatcher, store, _dir) = red_main("fix-rerun", lanes.clone());
    dispatcher.tick().unwrap();
    dispatcher.tick().unwrap();
    let fix = fixes(&store)[0].id;
    assert!(notes(&store, fix).is_empty(), "one run, polled twice");

    *lanes.attempt.lock().unwrap() = 2;
    lanes.red("ccc333", &[], "aaa111", &["net::a", "net::c"]);
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    dispatcher.tick().unwrap();
    assert_eq!(fixes(&store).len(), 1);
    let noted = notes(&store, fix);
    assert_eq!(noted.len(), 1, "{noted:?}");
    assert!(noted[0].contains("New to this ticket's list:\n\n- `net::c`"));

    store.close_ticket(fix).unwrap();
    *lanes.attempt.lock().unwrap() = 3;
    dispatcher.clock.sleep(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    let filed = fixes(&store);
    assert_eq!(filed.len(), 2, "a red rerun after the close files again");
    assert!(
        filed[1]
            .body
            .starts_with(&format!("Red again after {fix}."))
    );
}

/// Main moving on during the read files nothing from it: the head, the red
/// read and the failed checks must be one snapshot.
#[test]
fn a_head_that_moves_during_the_read_is_not_filed() {
    let github = FakeCodeHost::new();
    github.set_main_red("ccc333", &["test"]);
    github.queue_base_heads(&["ccc333", "ddd444"]);
    let none = |_: &str| false;
    assert_eq!(read_main_run(&github, "r", &[], &none).unwrap(), None);
    // Settled, the same read gives the run.
    github.queue_base_heads(&["ccc333", "ccc333"]);
    let run = read_main_run(&github, "r", &[], &none).unwrap().unwrap();
    assert_eq!(run.key, "ccc333#9.1");
    // Not red on the head: nothing.
    github.set_base(BaseCi::Green);
    assert_eq!(read_main_run(&github, "r", &[], &none).unwrap(), None);
}
