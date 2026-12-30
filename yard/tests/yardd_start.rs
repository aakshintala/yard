//! The real `yardd` binary at start (t-201): a job the runner never started
//! is ended as not started, so the next pass runs it again and the ticket
//! does not park for it.

use crate::StoreConfig;
use crate::hermetic;
use crate::roles_d;

use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yard::ports::clock::SystemClock;
use yard::ports::job_runner::{JobKind, JobState};
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::Tier;

/// The daemon, killed when the test ends.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn yardd_started_ends_a_job_its_runner_never_started_as_not_started() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-start-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    // A single-host config: the example is the box's, with a worker.
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    assert!(!config.remote(&config.service.host));

    // A build recorded on the daemon's host, for a runner that never got it.
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let run = store.start_run(ticket, &config.service.host).unwrap();
    store.new_job(run, ticket, JobKind::Build).unwrap();

    let child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _daemon = Daemon(child);

    let deadline = Instant::now() + Duration::from_secs(60);
    let ended = loop {
        let jobs = store.jobs(ticket).unwrap();
        if let Some(job) = jobs.into_iter().find(|job| job.state.is_some()) {
            break job;
        }
        assert!(Instant::now() < deadline, "yardd never ended the job");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(ended.state, Some(JobState::Failed));
    assert!(ended.never_started(), "{:?}", ended.log);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A `[console] file_script_hosts` entry that is not a bare host name stops
/// `yardd` at start, with the reason (console-api.md, Amendment D-318-1,
/// part 4).
#[test]
fn yardd_stops_at_start_on_a_script_host_that_is_not_a_bare_host_name() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-hosts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = include_str!("../yard.example.toml").to_string()
        + "\n[console]\nlisten = \"127.0.0.1:0\"\nfile_script_hosts = [\"localhost\"]\n";
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let out = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        stderr.contains("file_script_hosts holds \"localhost\", not a bare host name"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn yardd_refuses_to_start_on_a_time_zone_the_system_lacks() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-zone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    let text =
        format!("{text}\n[console]\nlisten = \"127.0.0.1:0\"\ntime_zone = \"Nowhere/Land\"\n");
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    yard::config::Config::parse(&text, &dir).unwrap();

    let out = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("time_zone") && stderr.contains("Nowhere/Land"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The example config on one host, with `extra`, for a daemon in a fresh
/// `dir`.
fn settings_config(dir: &std::path::Path, extra: &str) -> String {
    let _ = std::fs::remove_dir_all(dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        )
        + extra
}

/// Whether `yard status` gets an answer from the daemon of `dir`.
fn status_answers(dir: &std::path::Path) -> bool {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .arg("status")
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// settings.md: a value set while the file had a pool row, which the file
/// has since dropped, is ignored at start with `setting.ignored`, and
/// `yardd` starts on the file's value.
#[test]
fn yardd_starts_ignoring_a_set_value_the_file_no_longer_allows() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-settings-{}", std::process::id()));
    let pool = "\n[[models.pool]]\nmodel = \"claude-x\"\nfamily = \"family-c\"\n";
    let before = settings_config(&dir, pool);
    let config = yard::config::Config::parse(&before, &dir).unwrap();
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    yard::settings::set(
        &config,
        &store,
        "models.review",
        Some("[\"claude-x\"]"),
        "flywheel",
        "quota",
    )
    .unwrap();
    // The file without its pool row.
    let after = before.replace(pool, "");
    std::fs::write(dir.join("yard.toml"), &after).unwrap();

    let child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut daemon = Daemon(child);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let ignored = store.setting_events().unwrap().into_iter().any(|event| {
            event.name == "setting.ignored" && event.payload["key"] == "models.review"
        });
        // Serving is a request answered, not a socket file that exists.
        if ignored && config.service.socket.exists() && status_answers(&dir) {
            break;
        }
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "yardd stopped at start"
        );
        assert!(Instant::now() < deadline, "yardd never ignored the value");
        std::thread::sleep(Duration::from_millis(100));
    }
    // Serving: a request was answered, and the value did not stop it.
    assert!(daemon.0.try_wait().unwrap().is_none(), "yardd stopped");
    let row = &store.settings().unwrap()[0];
    assert!(row.ignored.as_deref().unwrap().contains("claude-x"));
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}

/// setup.md section 8: with no repo and no `[github]`, `yardd` starts and
/// answers, `yard doctor` says so as a note, and a command that needs
/// GitHub says it is not connected.
#[test]
fn yardd_starts_and_answers_with_no_github_and_no_repo() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-unconnected-{}", std::process::id()));
    let mut text = String::new();
    let mut drop_table = false;
    for line in settings_config(&dir, "").lines() {
        if line.starts_with('[') {
            let name = line.trim_start_matches('[');
            drop_table = name.starts_with("repos.") || name.starts_with("github");
        }
        if !drop_table {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.push_str("[repos]\n");
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let mut daemon = Daemon(start_yardd(&dir));
    wait_until_answering(&dir, &mut daemon.0);
    let yard = |args: &[&str]| {
        hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .arg("--config")
            .arg(dir.join("yard.toml"))
            .args(args)
            .env_remove("YARD_URL")
            .env_remove("YARD_TOKEN")
            .output()
            .unwrap()
    };
    // `doctor` is read before the command line: it takes its own `--config`.
    let doctor = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("doctor")
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&doctor.stdout).to_string();
    assert!(
        said.contains("ok   GitHub: not connected yet"),
        "{said}\n{}",
        String::from_utf8_lossy(&doctor.stderr)
    );
    let token = yard(&["gh-token", "--repo", "example/widgets"]);
    let said = String::from_utf8_lossy(&token.stderr).to_string();
    assert!(!token.status.success(), "{said}");
    assert!(said.contains("GitHub is not connected"), "{said}");
    let pick = yard(&["deploy", "pick"]);
    let said = String::from_utf8_lossy(&pick.stderr).to_string();
    assert!(!pick.status.success(), "{said}");
    assert!(said.contains("GitHub is not connected"), "{said}");
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}

/// t-745: a running `yardd` holds the store's owner lock, so `yard --direct`
/// and a second `yardd` on the same store are refused, naming `yardd`.
#[test]
fn a_running_yardd_owns_the_store_against_direct_and_a_second_yardd() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-owner-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = settings_config(&dir, "");
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let start = || {
        hermetic::command(env!("CARGO_BIN_EXE_yardd"))
            .arg("--config")
            .arg(dir.join("yard.toml"))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut daemon = Daemon(start());
    let deadline = Instant::now() + Duration::from_secs(60);
    while !status_answers(&dir) {
        assert!(
            daemon.0.try_wait().unwrap().is_none(),
            "yardd stopped at start"
        );
        assert!(Instant::now() < deadline, "yardd never answered");
        std::thread::sleep(Duration::from_millis(100));
    }
    let direct = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .args(["--direct", "--config"])
        .arg(dir.join("yard.toml"))
        .args(["ticket", "list"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&direct.stderr).to_string();
    assert!(!direct.status.success(), "{said}");
    assert!(said.contains("owns the store"), "{said}");
    assert!(said.contains(&format!("pid {}", daemon.0.id())), "{said}");
    let second = start().wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&second.stderr).to_string();
    assert!(!second.status.success(), "{said}");
    assert!(said.contains("owns the store"), "{said}");
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Start `yardd` on the config in `dir`, its stderr piped.
fn start_yardd(dir: &std::path::Path) -> Child {
    hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Wait until `yard status` gets an answer from the daemon of `dir`.
fn wait_until_answering(dir: &std::path::Path, daemon: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !status_answers(dir) {
        assert!(
            daemon.try_wait().unwrap().is_none(),
            "yardd stopped at start"
        );
        assert!(Instant::now() < deadline, "yardd never answered");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// t-745, D-745-9: a writer other than `yardd` that has the store open
/// first (a `--direct` command still running) keeps `yardd` from starting
/// beside it; once that store closes, `yardd` starts.
#[test]
fn yardd_does_not_start_beside_a_direct_store_that_is_still_open() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-direct-first-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = settings_config(&dir, "");
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    let direct = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    // Refused, it stops at once; one that started would run until killed.
    let mut refused = start_yardd(&dir);
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = refused.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = refused.kill();
            let _ = refused.wait();
            panic!("yardd started beside a store another process has open for writing");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut said = String::new();
    std::io::Read::read_to_string(&mut refused.stderr.take().unwrap(), &mut said).unwrap();
    assert!(!status.success(), "{said}");
    assert!(said.contains("open for writing"), "{said}");
    // A second direct command shares the store with the first.
    drop(Store::open_configured(&config, Arc::new(SystemClock)).unwrap());
    drop(direct);
    let mut daemon = Daemon(start_yardd(&dir));
    wait_until_answering(&dir, &mut daemon.0);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}

/// t-745, D-745-1: a marker left by a failed check is posted as one alert
/// to the owner and one to the coordinator by the next `yardd` start on a
/// store that passes, and renamed; a start after that posts nothing again.
#[test]
fn yardd_start_on_a_repaired_store_posts_the_earlier_failure_once() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-restart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = settings_config(&dir, "");
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    drop(Store::open(&config.database, Arc::new(SystemClock)).unwrap());
    let marker = yard::service::quick_check::marker(&config.database);
    std::fs::write(
        &marker,
        "2026-12-13T18:05:00Z\nTree 20 page 94638: btreeInitPage() returns error code 11\n",
    )
    .unwrap();
    let alerts = |to: &str| {
        let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
        store
            .read_posts(&yard::store::PostFilter {
                addressee: to,
                after: 0,
                kind: Some(yard::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.body.starts_with("The store failed quick_check at"))
            .collect::<Vec<_>>()
    };
    let archived = || {
        std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("yard.db.quick_check_failed.")
            })
            .count()
    };

    let mut daemon = Daemon(start_yardd(&dir));
    wait_until_answering(&dir, &mut daemon.0);
    for to in ["owner", "coordinator"] {
        let posts = alerts(to);
        assert_eq!(posts.len(), 1, "{to}: {posts:?}");
        assert_eq!(posts[0].sender, "yardd");
        assert!(
            posts[0].body.starts_with(
                "The store failed quick_check at 2026-12-13T18:05:00Z; it passes now\n\n"
            ),
            "{}",
            posts[0].body
        );
        let whole = format!(
            "{}\n{}",
            posts[0].body,
            posts[0].detail.as_deref().unwrap_or_default()
        );
        assert!(whole.contains("Tree 20 page 94638"), "{whole}");
    }
    assert!(!marker.exists());
    assert_eq!(archived(), 1);

    drop(daemon);
    let mut daemon = Daemon(start_yardd(&dir));
    wait_until_answering(&dir, &mut daemon.0);
    assert_eq!(alerts("owner").len(), 1);
    assert_eq!(alerts("coordinator").len(), 1);
    assert_eq!(archived(), 1);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}

/// settings.md: a file that fails its load alone still fails the start,
/// whatever values are stored.
#[test]
fn yardd_does_not_start_on_a_file_that_fails_alone_whatever_is_set() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-settings-bad-{}", std::process::id()));
    let good = settings_config(&dir, "");
    let config = yard::config::Config::parse(&good, &dir).unwrap();
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    yard::settings::set(
        &config,
        &store,
        "parks.absent_minutes",
        Some("45"),
        "flywheel",
        "w",
    )
    .unwrap();
    let bad = good.replace("absent_minutes = 30", "absent_minutes = 0");
    std::fs::write(dir.join("yard.toml"), &bad).unwrap();
    let out = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("absent_minutes is 0"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// t-530: `yardd` refuses to start on a config that renames the build
/// node, its brief kept, under an open ticket whose last result is the
/// build's.
#[test]
fn yardd_refuses_to_start_on_a_renamed_job_node_with_its_brief_kept() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-rename-{}", std::process::id()));
    let renamed = ONE_REVIEW.replace("[pipeline.default.build]", "[pipeline.default.make]");
    let text = settings_config(&dir, &renamed);
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let built = serde_json::json!({
        "job": 1, "commit": "c1", "node": "build", "outcome": "done"
    });
    store.append_event(ticket, "build.done", &built).unwrap();

    let out = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--accept-pipeline-parks"), "{stderr}");
    assert!(
        stderr.contains("t-1 (example/widgets): its last node build is not in pipeline default"),
        "{stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A pipeline with one review, a code review: a ticket whose last node
/// done is the default's behaviour review has lost it.
const ONE_REVIEW: &str = r#"
[pipeline.default.build]
type = "job"
brief = "build"
done = "check"

[pipeline.default.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.default.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.default.publish]
type = "publish"
done = "wait_ci"

[pipeline.default.wait_ci]
type = "wait_ci"
pass = "review"

[pipeline.default.review]
type = "review"
kind = "code"
approved = "merge"
findings = "fix"

[pipeline.default.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.default.merge]
type = "merge"
"#;

/// pipeline.md, P7: `yardd` refuses to start on a config whose pipelines
/// would park an open ticket `pipeline_changed`, naming it, unless started
/// with `--accept-pipeline-parks`.
#[test]
fn yardd_refuses_to_start_on_a_pipeline_that_would_park_an_open_ticket() {
    use std::io::BufRead;
    let dir = PathBuf::from("/tmp").join(format!("yardd-pipeline-{}", std::process::id()));
    let text = roles_d::move_tables(&dir, &settings_config(&dir, ONE_REVIEW));
    std::fs::write(dir.join("yard.toml"), text).unwrap();
    let config = yard::config::Config::load(&dir.join("yard.toml")).unwrap();
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    // A placement at the review node the pipeline no longer has still parks.
    let placed = yard::conductor::Event::TicketPlaced {
        node: "behaviour_review".to_string(),
        by: "role".to_string(),
        decision: "D-1-1".to_string(),
        after_job: None,
    };
    let (name, payload) = placed.to_record().unwrap();
    store.append_event(ticket, &name, &payload).unwrap();

    let child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut refused = Daemon(child);
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = refused.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "yardd started despite the removed placement"
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut refused.0.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(!status.success());
    assert!(stderr.contains("--accept-pipeline-parks"), "{stderr}");
    assert!(
        stderr.contains(
            "t-1 (example/widgets): its last node behaviour_review is not in pipeline default"
        ),
        "{stderr}"
    );

    // Told to accept them, it starts, and says which will park.
    let mut child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .arg("--accept-pipeline-parks")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let _daemon = Daemon(child);
    let (send, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let line = lines
        .recv_timeout(Duration::from_secs(60))
        .expect("yardd said nothing");
    assert!(line.contains("will park pipeline_changed: t-1"), "{line}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store that fails `pragma quick_check` stops `yardd` at start with exit
/// 3, its bytes untouched and the marker written beside it (t-745,
/// D-745-1).
#[test]
fn yardd_exits_3_on_a_store_that_fails_quick_check() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-quick-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = include_str!("../yard.example.toml");
    std::fs::write(dir.join("yard.toml"), text).unwrap();
    let config = yard::config::Config::parse(text, &dir).unwrap();
    drop(Store::open(&config.database, Arc::new(SystemClock)).unwrap());
    let mut bytes = std::fs::read(&config.database).unwrap();
    let page = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    bytes[page..page + 64].fill(0xff);
    std::fs::write(&config.database, &bytes).unwrap();

    let out = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{stderr}");
    assert!(stderr.contains("fails quick_check"), "{stderr}");
    assert_eq!(std::fs::read(&config.database).unwrap(), bytes);
    let marker = yard::service::quick_check::marker(&config.database);
    assert!(marker.exists(), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// t-784: the owner lock is named after the file the database resolves to,
/// so the real binaries refuse each other through two names of one store: a
/// running `yardd` on `yard.db` refuses `yard --direct` and a second `yardd`
/// whose config names the symlink `alias.db`, and a store open through the
/// alias keeps `yardd` on `yard.db` from starting.
#[test]
fn yardd_and_direct_through_a_symlinked_database_take_one_lock() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-alias-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let text = settings_config(&dir, "");
    assert!(text.contains("database = \"yard.db\""));
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let aliased = text.replace("database = \"yard.db\"", "database = \"alias.db\"");
    std::fs::write(dir.join("alias.toml"), &aliased).unwrap();
    std::os::unix::fs::symlink(dir.join("yard.db"), dir.join("alias.db")).unwrap();
    let mut daemon = Daemon(start_yardd(&dir));
    wait_until_answering(&dir, &mut daemon.0);
    let direct = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .args(["--direct", "--config"])
        .arg(dir.join("alias.toml"))
        .args(["ticket", "list"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&direct.stderr).to_string();
    assert!(!direct.status.success(), "{said}");
    assert!(said.contains("owns the store"), "{said}");
    assert!(said.contains(&format!("pid {}", daemon.0.id())), "{said}");
    let second = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("alias.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();
    let said = String::from_utf8_lossy(&second.stderr).to_string();
    assert!(!second.status.success(), "{said}");
    assert!(said.contains("owns the store"), "{said}");
    drop(daemon);
    // A store open through the alias keeps `yardd` on the real name out.
    let config = yard::config::Config::parse(&aliased, &dir).unwrap();
    let open = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let refused = start_yardd(&dir).wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&refused.stderr).to_string();
    assert!(!refused.status.success(), "{said}");
    drop(open);
    let _ = std::fs::remove_dir_all(&dir);
}
