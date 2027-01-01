//! A check's `PATH` is the file's (settings.md, "What a check runs with";
//! t-268): the real `yardd`, started with an empty `PATH`, runs a ticket's
//! local check, and the check finds its program in the directory `[jobs]
//! path` names, which nothing else on the machine's `PATH` holds.

use crate::hermetic;
use yard::store::testing::TicketEvents;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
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

fn git(dir: &Path, args: &[&str]) -> String {
    let out = hermetic::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Yard")
        .env("GIT_AUTHOR_EMAIL", "yard@example.invalid")
        .env("GIT_COMMITTER_NAME", "Yard")
        .env("GIT_COMMITTER_EMAIL", "yard@example.invalid")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// The directories `git`, `sh` and the rest of a check's ordinary tools
/// live in on this machine, without `bin`'s program.
fn system_dirs() -> Vec<PathBuf> {
    ["git", "sh"]
        .iter()
        .filter_map(|program| {
            hermetic::find_tool(program)?
                .parent()
                .map(Path::to_path_buf)
        })
        .collect()
}

#[test]
fn yardd_started_with_an_empty_path_runs_a_check_that_finds_its_program() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-check-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups", "bin"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    // A check under the test's dir must not start the machine's sccache.
    std::fs::write(dir.join("no_rustc_wrapper"), "").unwrap();

    // The check's program, only in `bin`: it records that it ran.
    let marker = dir.join("checked");
    let program = dir.join("bin/widget-check");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho \"$PATH\" > {:?}\n",
            marker.display().to_string()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(std::iter::once(dir.join("bin")).chain(system_dirs()))
        .unwrap()
        .into_string()
        .unwrap();

    // The repo's clone, with an origin, and the ticket's worktree on its
    // branch at a commit.
    let origin = dir.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(
        &origin,
        &["init", "--quiet", "--bare", "--initial-branch=main"],
    );
    let clone = dir.join("clones/example/widgets");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "--quiet", "--initial-branch=main"]);
    git(
        &clone,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    std::fs::write(clone.join("README"), "widgets\n").unwrap();
    git(&clone, &["add", "README"]);
    git(&clone, &["commit", "--quiet", "-m", "widgets"]);
    git(&clone, &["push", "--quiet", "origin", "main"]);
    git(&clone, &["fetch", "--quiet", "origin"]);
    let worktree = dir.join("worktrees/example/widgets/t-1");
    git(
        &clone,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "yard/t-1",
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    let commit = git(&worktree, &["rev-parse", "HEAD"]);

    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    // A single-host config: the example is the box's, with a worker.
    let text = include_str!("../yard.example.toml")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        )
        .replace(
            "path = \"/var/lib/yard/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin\"",
            &format!("path = {path:?}"),
        )
        .replace("check = \"cargo test\"", "check = \"widget-check\"")
        // A job yardd starts on its own host reaches it at its network API.
        + "\n[console]\nlisten = \"127.0.0.1:0\"\n";
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = yard::config::Config::parse(&text, &dir).unwrap();
    assert_eq!(config.jobs.path, path);
    assert_eq!(config.repos["example/widgets"].check, "widget-check");

    // A ticket claimed on the daemon's host and built: its next step is the
    // local check.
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
    let host = config.service.host.clone();
    let run = store.start_run(ticket, &host).unwrap();
    let build = store.new_job(run, ticket, JobKind::Build).unwrap();
    store
        .finish_job(build.id, JobState::Succeeded, "", None)
        .unwrap();
    store
        .append_event(
            ticket,
            "claim.done",
            &json!({
                "holder": format!("run@{host}"),
                "worktree": {"path": worktree, "branch": "yard/t-1"},
            }),
        )
        .unwrap();
    let questions = store.new_job(run, ticket, JobKind::Questions).unwrap();
    store
        .finish_job(questions.id, JobState::Succeeded, "", None)
        .unwrap();
    store
        .append_event(
            ticket,
            "questions.done",
            &json!({"job": questions.id, "questions": []}),
        )
        .unwrap();
    store
        .append_event(
            ticket,
            "build.done",
            &json!({"job": build.id, "commit": commit}),
        )
        .unwrap();

    let child = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .env("PATH", "")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut daemon = Daemon(child);

    let deadline = Instant::now() + Duration::from_secs(90);
    let check = loop {
        let jobs = store.jobs(ticket).unwrap();
        if let Some(job) = jobs
            .into_iter()
            .find(|job| job.kind == JobKind::Check && job.state.is_some())
        {
            break job;
        }
        if let Ok(Some(status)) = daemon.0.try_wait() {
            panic!("yardd exited {status}");
        }
        assert!(
            Instant::now() < deadline,
            "yardd never ended a check: {:?}; jobs {:?}; marker {}",
            store.events(ticket).unwrap(),
            store.jobs(ticket).unwrap(),
            marker.exists()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(check.state, Some(JobState::Succeeded), "{check:?}");
    let seen = std::fs::read_to_string(&marker).unwrap();
    // `[jobs] path`, with the directory of the `yard` yardd runs put first
    // (t-1105), so a stale `yard` the path finds never shadows it.
    let yard_dir = Path::new(env!("CARGO_BIN_EXE_yardd")).parent().unwrap();
    assert_eq!(
        seen.trim(),
        format!("{}:{path}", yard_dir.display()),
        "the check ran with [jobs] path, the running yard's directory first"
    );
    drop(daemon);
    let _ = std::fs::remove_dir_all(&dir);
}
