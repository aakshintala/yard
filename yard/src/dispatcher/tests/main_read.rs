//! The main read against GitHub's answers of 12-13 (t-717): a push whose
//! `yard` run waits for the run before it is pending, not green; its failed
//! run makes main red and holds merges; a later passing run turns it green.

use crate::StoreConfig;
use std::time::Duration;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::github::live::stub::{Reply, Stub, reply};
use crate::ports::github::live::tests::key_file;
use crate::ports::github::live::{AppConfig, LiveConfig, LiveGitHub, TokenSource};
use crate::ports::github::{GitHub, OpenPr, ReviewStatus, Squash};
use crate::service::hold::HoldMerges;
use crate::types::CommitSha;

/// Main read as the live Lanes reads it: a new adapter for each read, here
/// against a stub of GitHub.
struct LiveMain {
    api: String,
    key: std::path::PathBuf,
}

impl LiveMain {
    fn github(&self) -> LiveGitHub {
        let app = AppConfig {
            app_id: 1,
            key_path: Ok(self.key.clone()),
        };
        let config = LiveConfig {
            api: self.api.clone(),
            base_branch: "main".to_string(),
            agents: TokenSource::Key(app.clone()),
            reviewer: app,
        };
        let clock = Arc::new(crate::ports::clock::SystemClock);
        LiveGitHub::new(config, clock, Box::new(|_, _| Ok(())))
    }
}

impl Lanes for LiveMain {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn ticket_open_prs(
        &self,
        repo: &str,
    ) -> Result<Option<Vec<crate::types::PrNumber>>, ConductorError> {
        Ok(Some(
            self.github()
                .open_prs(repo, "")?
                .into_iter()
                .map(|pr| pr.number)
                .collect(),
        ))
    }

    fn ticket_pr_state(
        &self,
        repo: &str,
        pr: crate::types::PrNumber,
    ) -> Result<Option<crate::ports::github::PrState>, ConductorError> {
        Ok(Some(self.github().pr_state(repo, pr)?))
    }

    fn main_reading(&self, repo: &str) -> crate::ports::github::MainReading {
        self.github().main_reading(repo)
    }

    fn main_run_from(
        &self,
        repo: &str,
        counted: &[String],
        filed: &crate::dispatcher::Filed<'_>,
        reading: &crate::ports::github::MainReading,
    ) -> Result<Option<MainRun>, ConductorError> {
        let Some(head) = reading.head.clone()? else {
            return Ok(None);
        };
        Ok(read_main_run_at(
            &self.github(),
            repo,
            counted,
            filed,
            head,
            reading.failed.clone()?,
        )?)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        Ok(self.github().base_ci(repo)?)
    }

    fn main_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, ConductorError> {
        Ok(self.github().base_finished_run(repo)?)
    }

    fn main_failed(&self, repo: &str) -> Result<Vec<crate::ports::github::Check>, ConductorError> {
        Ok(self.github().base_failed(repo)?)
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

/// Where main's CI is, in the order 12-13 saw it on 4d057ec2.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// The `app` workflow's checks passed; `yard`'s run waits its turn.
    Queued,
    /// `yard`'s run failed: `check` failed and `check-macos` was cancelled.
    Failed,
    /// A later run passed.
    Passed,
}

/// GitHub's answer to `line` in `phase`.
fn answer(repo: &str, phase: Phase, line: &str) -> Reply {
    let head = "4d057ec2";
    let run = |name: &str, conclusion: &str, id: u64| {
        let conclusion = match conclusion {
            "null" => "null".to_string(),
            done => format!("\"{done}\""),
        };
        let status = match conclusion.as_str() {
            "null" => "in_progress",
            _ => "completed",
        };
        format!(
            r#"{{"id": {id}, "name": "{name}", "status": "{status}", "conclusion": {conclusion},
                "app": {{"slug": "github-actions"}}}}"#
        )
    };
    let mut checks = vec![run("app", "success", 1), run("platform", "success", 2)];
    match phase {
        Phase::Queued => {}
        Phase::Failed => {
            checks.push(run("check", "failure", 3));
            checks.push(run("check-macos", "cancelled", 4));
        }
        Phase::Passed => {
            checks.push(run("check", "success", 3));
            checks.push(run("check-macos", "success", 4));
        }
    }
    let yard_run = match phase {
        Phase::Queued => r#"{"head_sha": "4d057ec2", "status": "pending", "conclusion": null}"#,
        Phase::Failed => {
            r#"{"head_sha": "4d057ec2", "status": "completed", "conclusion": "failure"}"#
        }
        Phase::Passed => {
            r#"{"head_sha": "4d057ec2", "status": "completed", "conclusion": "success"}"#
        }
    };
    let app_run = r#"{"head_sha": "4d057ec2", "status": "completed", "conclusion": "success"}"#;
    let path = |rest: &str| format!("/repos/{repo}{rest}");
    let line = line.to_string();
    if line == format!("GET {}", path("/installation")) {
        return reply(
            "",
            200,
            r#"{"id": 42, "app_id": 1, "app_slug": "agents", "permissions": {"contents": "write"}, "account": {"login": "example"}}"#,
        );
    }
    if line == "POST /app/installations/42/access_tokens" {
        return reply(
            "",
            201,
            r#"{"token": "tok-1", "expires_at": "2099-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
        );
    }
    if line
        == format!(
            "GET {}",
            path(&format!("/commits/{head}/check-runs?per_page=100&page=1"))
        )
    {
        let body = format!(
            r#"{{"total_count": {}, "check_runs": [{}]}}"#,
            checks.len(),
            checks.join(",")
        );
        return reply("", 200, &body);
    }
    if line
        == format!(
            "GET {}",
            path(&format!("/commits/{head}/status?per_page=100&page=1"))
        )
    {
        return reply("", 200, r#"{"state": "pending", "statuses": []}"#);
    }
    if line == format!("GET {}", path("/commits/main/status?per_page=1")) {
        let body = format!(r#"{{"sha": "{head}", "state": "pending", "statuses": []}}"#);
        return reply("", 200, &body);
    }
    let runs = "/actions/runs?branch=main&event=push&head_sha=4d057ec2&per_page=100&page=1";
    if line == format!("GET {}", path(runs)) {
        let body = format!(r#"{{"total_count": 2, "workflow_runs": [{app_run}, {yard_run}]}}"#);
        return reply("", 200, &body);
    }
    if line.starts_with(&format!("GET {}", path("/actions/jobs/"))) {
        return reply(
            "",
            200,
            r#"{"run_id": 49092190904, "run_attempt": 1, "labels": ["ubuntu-latest"]}"#,
        );
    }
    reply("", 404, &format!("unexpected `{line}`"))
}

/// Whether a merge into `repo` is held, as the merge step's port reads the
/// dispatcher's state.
pub(super) fn merge_held(shared: &Shared, repo: &str) -> bool {
    let fake = FakeCodeHost::new();
    let hold = HoldMerges {
        code_host: &fake,
        shared,
        wait: Duration::from_secs(60),
        pass: None,
        red_main_holds: &|_| true,
    };
    let head = CommitSha("c1".to_string());
    let pr = hold
        .open_pr(&OpenPr {
            draft: false,
            labels: Vec::new(),
            repo: repo.to_string(),
            branch: "yard/t-1".to_string(),
            head: head.clone(),
            title: "t".to_string(),
            body: String::new(),
        })
        .unwrap();
    hold.post_status(repo, &head, ReviewStatus::Approved)
        .unwrap();
    hold.merge(repo, pr, &head, &Squash::default()).is_err()
}

#[test]
fn a_failed_run_behind_a_waiting_head_alerts() {
    older_failure_alerts(false);
}

#[test]
fn a_passing_app_run_does_not_hide_an_older_failed_yard_run() {
    older_failure_alerts(true);
}

fn older_failure_alerts(with_app: bool) {
    let (mut config, _dir) = config("main-read-older-failure");
    let repo = config.repos.keys().next().unwrap().clone();
    let settings = config.repos.get_mut(&repo).unwrap();
    settings.required_checks = vec!["check".to_string()];
    settings.main_checks = vec!["check".to_string()];
    let named = repo.clone();
    let stub = Stub::serve(move |line| {
        if line.contains("/actions/runs?") && !line.contains("head_sha=") {
            let app = if with_app {
                r#"{"id":4,"workflow_id":20,"name":"app","head_sha":"newer","status":"completed","conclusion":"success"},"#
            } else {
                ""
            };
            return reply(
                "",
                200,
                &format!(
                    r#"{{"total_count":4,"workflow_runs":[{{"id":2,"workflow_id":10,"name":"yard","head_sha":"4d057ec2","status":"pending","conclusion":null}},{app}{{"id":3,"workflow_id":10,"name":"yard","head_sha":"cancelled","status":"completed","conclusion":"cancelled"}},{{"id":1,"workflow_id":10,"name":"yard","head_sha":"older","status":"completed","conclusion":"failure"}}]}}"#
                ),
            );
        }
        if line.contains("/commits/newer/check-runs?") {
            return reply("", 200, r#"{"total_count":0,"check_runs":[]}"#);
        }
        if line.contains("/commits/newer/status?") {
            return reply("", 200, r#"{"state":"pending","statuses":[]}"#);
        }
        if line.contains("/commits/older/check-runs?") {
            return reply(
                "",
                200,
                r#"{"total_count":1,"check_runs":[{"id":4,"name":"check-macos","status":"completed","conclusion":"failure","app":{"slug":"github-actions"}}]}"#,
            );
        }
        if line.starts_with(&format!("GET /repos/{named}/actions/jobs/")) {
            return reply(
                "",
                200,
                r#"{"run_id":1,"run_attempt":1,"labels":["macOS"]}"#,
            );
        }
        if line.contains("/commits/older/status?") {
            return reply("", 200, r#"{"state":"pending","statuses":[]}"#);
        }
        answer(&named, Phase::Queued, line)
    });
    let key = key_file("dispatcher-main-older-failure");
    let lanes = Arc::new(LiveMain {
        api: stub.url.clone(),
        key: key.to_path_buf(),
    });
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher = Dispatcher::new(config.clone(), clock.clone(), lanes, shared).unwrap();
    dispatcher.tick().unwrap();
    dispatcher.tick().unwrap();
    dispatcher.settle();
    let store = Store::open(&config.database, clock).unwrap();
    let alerts = store
        .read_posts(&crate::store::PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(crate::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(
        alerts.len(),
        1,
        "the failed older run should alert once: {alerts:?}"
    );
    let text = format!(
        "{} {}",
        alerts[0].body,
        alerts[0].detail.as_deref().unwrap_or("")
    );
    assert!(text.contains("older") && text.contains("run 1"), "{text}");
}

#[test]
fn failures_without_an_actions_run_still_alert_once_per_day() {
    for kind in ["status", "external-app", "missing-job"] {
        let (mut config, _dir) = config(&format!("main-read-{kind}"));
        let repo = config.repos.keys().next().unwrap().clone();
        let settings = config.repos.get_mut(&repo).unwrap();
        settings.main_checks = vec!["check".to_string()];
        let named = repo.clone();
        let stub = Stub::serve(move |line| {
            if line.contains("/actions/runs?") {
                let runs = if kind == "status" {
                    "[]"
                } else {
                    r#"[{"id":7,"workflow_id":10,"head_sha":"4d057ec2","status":"completed","conclusion":"failure"}]"#
                };
                return reply("", 200, &format!(r#"{{"workflow_runs":{runs}}}"#));
            }
            if line.contains("/check-runs?") {
                let app = if kind == "missing-job" {
                    "github-actions"
                } else {
                    "external"
                };
                let checks = if kind == "status" {
                    "[]".to_string()
                } else {
                    format!(
                        r#"[{{"id":4,"name":"outside","status":"completed","conclusion":"failure","app":{{"slug":"{app}"}}}}]"#
                    )
                };
                return reply("", 200, &format!(r#"{{"check_runs":{checks}}}"#));
            }
            if line.contains("/commits/4d057ec2/status?") {
                return reply(
                    "",
                    200,
                    if kind == "status" {
                        r#"{"statuses":[{"context":"outside","state":"failure"}]}"#
                    } else {
                        r#"{"statuses":[]}"#
                    },
                );
            }
            if line.contains("/actions/jobs/") {
                return reply("", 404, r#"{"message":"Not Found"}"#);
            }
            answer(&named, Phase::Passed, line)
        });
        let key = key_file(&format!("dispatcher-main-{kind}"));
        let lanes = Arc::new(LiveMain {
            api: stub.url.clone(),
            key: key.to_path_buf(),
        });
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000)));
        let shared = Arc::new(Shared::new(1));
        let dispatcher = Dispatcher::new(config.clone(), clock.clone(), lanes, shared).unwrap();
        dispatcher.read_main();
        dispatcher.read_main();
        let store = Store::open(&config.database, clock).unwrap();
        let alerts = store
            .read_posts(&crate::store::PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap();
        assert_eq!(alerts.len(), 1, "{kind}: {alerts:?}");
        let text = format!(
            "{} {}",
            alerts[0].body,
            alerts[0].detail.as_deref().unwrap_or("")
        );
        assert!(
            text.contains("outside") && text.contains("4d057ec2"),
            "{kind}: {text}"
        );
        assert!(!text.contains("The run:"), "{kind}: {text}");
    }
}

#[test]
fn a_failed_run_on_mains_head_makes_main_red_and_holds_merges_once_it_ends() {
    let (mut config, _dir) = config("main-read-live");
    let repo = config.repos.keys().next().unwrap().clone();
    // The repo's own setting: `check` decides main, as yard's CI names it.
    let settings = config.repos.get_mut(&repo).unwrap();
    settings.required_checks = vec!["check".to_string()];
    settings.main_checks = vec!["check".to_string()];
    let phase = Arc::new(Mutex::new(Phase::Queued));
    let (read, named) = (phase.clone(), repo.clone());
    let stub = Stub::serve(move |line| answer(&named, *read.lock().unwrap(), line));
    let key = key_file("dispatcher-main-read");
    let lanes = Arc::new(LiveMain {
        api: stub.url.clone(),
        key: key.to_path_buf(),
    });
    let fake = Arc::new(FakeClock::new(Timestamp(1_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), lanes, shared.clone()).unwrap();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let changes = |store: &Store| -> Vec<bool> {
        let all = store.main_changes_since(Timestamp(0)).unwrap();
        all.iter().map(|change| change.red).collect()
    };

    // Only `app`'s checks exist and passed while `yard`'s run waits: main
    // is pending, so it keeps what it had, and nothing is recorded.
    dispatcher.tick().unwrap();
    assert!(shared.lock().red.is_empty());
    assert_eq!(changes(&store), Vec::<bool>::new());
    let heads = || {
        stub.lines()
            .iter()
            .filter(|line| line.contains("/commits/main/status?per_page=1"))
            .count()
    };
    assert_eq!(heads(), 1, "one head read for colour, details and alerts");
    dispatcher.read_main();
    assert_eq!(heads(), 1, "a second pass inside a minute reads nothing");

    // The run fails: main is red and merges are held.
    *phase.lock().unwrap() = Phase::Failed;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(shared.lock().red.contains(&repo));
    assert_eq!(changes(&store), [true]);
    assert_eq!(
        heads(),
        2,
        "newly red main and its fix share the head reading"
    );
    assert!(merge_held(&shared, &repo), "a red main holds the merge");

    // The next push waits its turn again: main stays red.
    *phase.lock().unwrap() = Phase::Queued;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(shared.lock().red.contains(&repo));
    assert_eq!(changes(&store), [true]);

    // A later run passes: main is green and merges go through.
    *phase.lock().unwrap() = Phase::Passed;
    fake.advance(Duration::from_secs(60));
    dispatcher.tick().unwrap();
    dispatcher.finish_main_reads();
    assert!(shared.lock().red.is_empty());
    assert_eq!(changes(&store), [true, false]);
    assert_eq!(heads(), 4);
    assert!(!merge_held(&shared, &repo));
}

#[test]
fn ticket_pr_refresh_lists_once_per_repo_and_reads_only_missing_states() {
    let (config, _dir) = config("pr-refresh-list-counts");
    let phase = Arc::new(Mutex::new(0));
    let read = phase.clone();
    let stub = Stub::serve(move |line| {
        let phase = *read.lock().unwrap();
        if line.ends_with("/installation") {
            return reply(
                "",
                200,
                r#"{"id":1,"app_id":1,"app_slug":"agents", "permissions": {"contents": "write"},"account":{"login":"example"}}"#,
            );
        }
        if line.starts_with("POST /app/installations/") {
            return reply(
                "",
                201,
                r#"{"token":"test-token","expires_at":"2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}}"#,
            );
        }
        if line.contains("/pulls?") {
            if phase == 3 {
                return reply("", 500, "list unavailable");
            }
            let pulls: Vec<_> = (1..=if phase == 0 { 3 } else { 2 })
                .map(|number| {
                    json!({
                        "number":number,"head":{"sha":"head","ref":"branch"}
                    })
                })
                .collect();
            return reply("", 200, &serde_json::to_string(&pulls).unwrap());
        }
        if line.ends_with("/pulls/3") {
            return if phase == 1 {
                reply("", 500, "state unavailable")
            } else {
                reply("", 200, r#"{"state":"closed","merged_at":"2026-12-26"}"#)
            };
        }
        reply("", 599, line)
    });
    let key = key_file("pr-refresh-list-counts");
    let lanes = Arc::new(LiveMain {
        api: stub.url.clone(),
        key: key.to_path_buf(),
    });
    let fake = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open_configured(&config, fake.clone()).unwrap();
    let mut ids = Vec::new();
    for pr in 1..=3 {
        let id = ticket(&store, &format!("pr-{pr}"), &[]).id;
        store
            .append_event(id, "open_pr.done", &json!({"pr":pr}))
            .unwrap();
        ids.push(id);
    }
    let mut dispatcher =
        Dispatcher::new(config, fake.clone(), lanes, Arc::new(Shared::new(1))).unwrap();
    dispatcher.refresh_ticket_prs();
    fake.advance(Duration::from_secs(60));
    dispatcher.refresh_ticket_prs();
    let lines = stub.lines();
    assert_eq!(
        lines.iter().filter(|line| line.contains("/pulls?")).count(),
        2
    );
    assert!(!lines.iter().any(|line| line.contains("/pulls/")
        || line.contains("/check-runs")
        || line.contains("/status")));
    // A PR missing from the list needs its state alone; an error keeps it open.
    *phase.lock().unwrap() = 1;
    fake.advance(Duration::from_secs(60));
    dispatcher.refresh_ticket_prs();
    assert!(super::super::watch::pr_open(&store.events(ids[2]).unwrap()));
    *phase.lock().unwrap() = 2;
    fake.advance(Duration::from_secs(60));
    dispatcher.refresh_ticket_prs();
    assert!(!super::super::watch::pr_open(
        &store.events(ids[2]).unwrap()
    ));
    *phase.lock().unwrap() = 3;
    fake.advance(Duration::from_secs(60));
    dispatcher.refresh_ticket_prs();
    assert!(!super::super::watch::pr_open(
        &store.events(ids[2]).unwrap()
    ));
    assert_eq!(
        stub.lines()
            .iter()
            .filter(|line| line.ends_with("/pulls/3"))
            .count(),
        2
    );
    assert!(
        !stub
            .lines()
            .iter()
            .any(|line| line.contains("/check-runs") || line.contains("/status"))
    );
}
