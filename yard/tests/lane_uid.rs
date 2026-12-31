//! Lanes off `yardd`'s uid (identities.md ticket 5): what the kernel keeps
//! from a process running as the lane user, on paths laid out as
//! `deploy/INSTALL.md`'s table says and `yard check-perms` checks.
//!
//! These need a second and third user, which a test that is not root cannot
//! make. Linux CI makes them (`.github/workflows/yard.yml`); elsewhere each
//! test says what it needs and passes:
//! - `YARD_TEST_LANE_USER`: a user other than the test's, which the test
//!   runs commands as with passwordless `sudo -n -u`.
//! - `YARD_TEST_SOCKET_GROUP`: a group the test process is in, not its
//!   primary group; `YARD_TEST_SOCKET_USER`: a user in that group and no
//!   other of the test's. The lane user is in neither.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::Arc;

use yard::cli::check_perms::{self, Accounts, Outcome};
use yard::config::Config;
use yard::ports::clock::fake::FakeClock;
use yard::store::Store;
use yard::types::Timestamp;
use yard::worker::WorkerConfig;

fn mode(path: &Path, bits: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
}

/// A directory every user can enter, under `/tmp`, so the other users reach
/// what the test gives them.
fn temp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(format!("/tmp/yard-lane-uid-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    mode(&dir, 0o755);
    dir
}

fn sudo(user: &str, command: &[&str]) -> Output {
    hermetic::command("sudo")
        .args(["-n", "-u", user, "--"])
        .args(command)
        .output()
        .unwrap()
}

/// `command` run as `user` through `sudo -n`. Tests read a failed command
/// as a denial, so every call first runs a control that `user` is really reached: `id -un`
/// as `user` succeeds and prints `user`. When it does not, sudo itself
/// refused (a password asked, no rule) and no command ran as `user`, so the
/// test fails rather than passing on denials nothing was denied.
fn as_user(user: &str, command: &[&str]) -> Output {
    let id = sudo(user, &["id", "-un"]);
    let name = String::from_utf8_lossy(&id.stdout);
    assert!(
        id.status.success() && name.trim() == user,
        "cannot run as {user}: {}",
        String::from_utf8_lossy(&id.stderr).trim()
    );
    sudo(user, command)
}

fn text(output: &Output) -> String {
    format!(
        "status {:?}\nstdout {}\nstderr {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// INSTALL.md's users: `yard`, `yard-worker` and root are the test's own
/// user, `yard-lane` is the lane user.
struct Stand {
    me: (u32, u32),
    lane: (u32, u32),
}

impl Accounts for Stand {
    fn user(&self, name: &str) -> Option<(u32, u32)> {
        match name {
            check_perms::LANE => Some(self.lane),
            check_perms::YARD | check_perms::WORKER | check_perms::ROOT => Some(self.me),
            _ => None,
        }
    }
    fn group(&self, name: &str) -> Option<u32> {
        yard::accounts::group(name)
    }
    fn user_name(&self, uid: u32) -> Option<String> {
        yard::accounts::user_name(uid)
    }
    fn group_name(&self, gid: u32) -> Option<String> {
        yard::accounts::group_name(gid)
    }
}

/// A process as the lane user cannot open the store, list or read the
/// credentials directory, read the worker's token file, or read the
/// worker's `/proc/<pid>/environ`, with each path as `yard check-perms`
/// wants it.
#[test]
fn the_lane_uid_cannot_reach_the_store_the_keys_the_worker_token_or_its_environment() {
    let Some(lane) = hermetic::opt_in("YARD_TEST_LANE_USER") else {
        eprintln!("skipped: set YARD_TEST_LANE_USER to a second user (Linux CI does)");
        return;
    };
    let lane_ids = yard::accounts::user(&lane).expect("YARD_TEST_LANE_USER names no user");
    // SAFETY: neither has preconditions.
    let me = unsafe { (libc::geteuid(), libc::getegid()) };
    assert_ne!(lane_ids.0, me.0, "the lane user must not be the test's own");
    let dir = temp_dir("reach");

    // yardd's config and store, as INSTALL.md lays them out.
    let config_file = dir.join("yard.toml");
    let example = include_str!("../yard.example.toml");
    let text_of_config = example
        .replacen("database = \"yard.db\"", "database = \"store/yard.db\"", 1)
        .replacen(
            "key_path = \"keys/agents.pem\"",
            "key_credential = \"agents.pem\"",
            1,
        );
    fs::write(&config_file, &text_of_config).unwrap();
    mode(&config_file, 0o644);
    let config = Config::load(&config_file).unwrap();
    let store_dir = dir.join("store");
    fs::create_dir_all(&store_dir).unwrap();
    mode(&store_dir, 0o700);
    drop(Store::open(&config.database, Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap());
    let credentials = dir.join("credentials");
    fs::create_dir_all(&credentials).unwrap();
    mode(&credentials, 0o700);
    let key = credentials.join("agents.pem");
    fs::write(&key, "KEY-SECRET").unwrap();
    mode(&key, 0o400);

    // The worker's config and token file.
    let worker_file = dir.join("worker.toml");
    fs::write(
        &worker_file,
        "yardd = \"127.0.0.1:7979\"\nhost = \"lane-host\"\ntoken_file = \"worker.token\"\n\
         yard = \"yard\"\nstate = \"lane/jobs\"\n\
         check_tmp = \"lane/tmp\"\nclones = \"lane/clones\"\nworktrees = \"lane/worktrees\"\npath = \"/usr/bin:/bin\"\n",
    )
    .unwrap();
    let worker = WorkerConfig::load(&worker_file).unwrap();
    fs::write(&worker.token_file, "TOKEN-SECRET").unwrap();
    mode(&worker.token_file, 0o400);

    // `yard check-perms` passes each path the probes below try.
    let stand = Stand { me, lane: lane_ids };
    let lines = check_perms::lines(&config, Some(&worker), &credentials, &stand, None);
    for label in [
        "store directory",
        "store",
        "credentials source directory",
        "worker token (the worker's)",
    ] {
        let line = lines.iter().find(|line| line.label == label).unwrap();
        assert_eq!(line.outcome, Outcome::Ok, "{line}");
    }

    // sudo works, and the lane user reads what is open to it.
    let open = dir.join("open");
    fs::write(&open, "open").unwrap();
    mode(&open, 0o644);
    let control = as_user(&lane, &["cat", open.to_str().unwrap()]);
    assert!(control.status.success(), "{}", text(&control));

    // The store, through yard's own open.
    let yard = dir.join("yard");
    fs::copy(env!("CARGO_BIN_EXE_yard"), &yard).unwrap();
    mode(&yard, 0o755);
    let store = as_user(
        &lane,
        &[
            yard.to_str().unwrap(),
            "--direct",
            "--config",
            config_file.to_str().unwrap(),
            "ticket",
            "list",
        ],
    );
    assert!(!store.status.success(), "{}", text(&store));
    // Refused at the owner lock beside the database, which every open takes
    // first.
    let refused = String::from_utf8_lossy(&store.stderr);
    assert!(
        refused.contains("owner lock") && refused.contains("Permission denied"),
        "{}",
        text(&store)
    );
    let raw = as_user(&lane, &["cat", config.database.to_str().unwrap()]);
    assert!(!raw.status.success(), "{}", text(&raw));

    // The credentials directory: neither listed nor read.
    let list = as_user(&lane, &["ls", credentials.to_str().unwrap()]);
    assert!(!list.status.success(), "{}", text(&list));
    let read = as_user(&lane, &["cat", key.to_str().unwrap()]);
    assert!(!read.status.success(), "{}", text(&read));
    assert!(!String::from_utf8_lossy(&read.stdout).contains("KEY-SECRET"));

    // The worker's token file.
    let token = as_user(&lane, &["cat", worker.token_file.to_str().unwrap()]);
    assert!(!token.status.success(), "{}", text(&token));
    assert!(!String::from_utf8_lossy(&token.stdout).contains("TOKEN-SECRET"));

    // A process of the worker's user, with its token in its environment.
    if cfg!(target_os = "linux") {
        // `cat` on a pipe lives until the test drops its stdin: no clock
        // decides how long the process exists.
        let mut worker_process = hermetic::command("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .env("YARD_TOKEN", "ENV-SECRET")
            .spawn()
            .unwrap();
        let environ = format!("/proc/{}/environ", worker_process.id());
        let mine = fs::read(&environ).unwrap();
        assert!(String::from_utf8_lossy(&mine).contains("ENV-SECRET"));
        let read = as_user(&lane, &["cat", &environ]);
        // Still running when the lane user read: a refusal is not a missing
        // process.
        assert!(worker_process.try_wait().unwrap().is_none());
        drop(worker_process.stdin.take());
        let _ = worker_process.wait();
        assert!(!read.status.success(), "{}", text(&read));
        assert!(
            String::from_utf8_lossy(&read.stderr).contains("Permission denied"),
            "{}",
            text(&read)
        );
        assert!(!String::from_utf8_lossy(&read.stdout).contains("ENV-SECRET"));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Whether `user` can connect to the Unix socket at `path`.
fn connects(user: &str, path: &Path) -> Output {
    as_user(
        user,
        &[
            "python3",
            "-c",
            "import socket, sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])",
            path.to_str().unwrap(),
        ],
    )
}

/// With `[service] socket_group`, a user who is only in that group connects
/// to the socket yardd binds, and a user in neither yardd's group nor that
/// one is refused (D-62-1 5).
#[test]
fn a_user_only_in_the_socket_group_connects_and_one_in_neither_is_refused() {
    let (Some(group), Some(member), Some(lane)) = (
        hermetic::opt_in("YARD_TEST_SOCKET_GROUP"),
        hermetic::opt_in("YARD_TEST_SOCKET_USER"),
        hermetic::opt_in("YARD_TEST_LANE_USER"),
    ) else {
        eprintln!(
            "skipped: set YARD_TEST_SOCKET_GROUP, YARD_TEST_SOCKET_USER and \
             YARD_TEST_LANE_USER (Linux CI does)"
        );
        return;
    };
    let gid = yard::accounts::group(&group).expect("YARD_TEST_SOCKET_GROUP names no group");
    // SAFETY: getegid has no preconditions; getgroups writes at most `len`.
    let (primary, groups) = unsafe {
        let len = libc::getgroups(0, std::ptr::null_mut());
        let mut groups = vec![0 as libc::gid_t; len.max(0) as usize];
        let len = libc::getgroups(len, groups.as_mut_ptr());
        groups.truncate(len.max(0) as usize);
        (libc::getegid(), groups)
    };
    assert_ne!(
        primary, gid,
        "the socket group must not be the test's primary group"
    );
    assert!(
        groups.contains(&gid),
        "the test process is not in {group}: run it from a fresh login (sudo -u \"$USER\")"
    );
    let dir = temp_dir("socket");
    let socket = dir.join("run").join("yardd.sock");
    let _listener = yard::service::bind(&socket, Some(&group)).unwrap();

    let joined = as_user(&member, &["id", "-Gn"]);
    let joined = String::from_utf8_lossy(&joined.stdout).to_string();
    assert!(
        joined.split_whitespace().any(|name| name == group),
        "{joined}"
    );
    let lane_groups = as_user(&lane, &["id", "-G"]);
    let lane_groups = String::from_utf8_lossy(&lane_groups.stdout).to_string();
    for theirs in lane_groups.split_whitespace() {
        let theirs: u32 = theirs.parse().unwrap();
        assert!(
            theirs != gid && theirs != primary,
            "the lane user is in a group of the socket's"
        );
    }

    let member_try = connects(&member, &socket);
    assert!(member_try.status.success(), "{}", text(&member_try));
    let lane_try = connects(&lane, &socket);
    assert!(!lane_try.status.success(), "{}", text(&lane_try));
    assert!(
        String::from_utf8_lossy(&lane_try.stderr).contains("Permission denied"),
        "{}",
        text(&lane_try)
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Reviews out of lanes' reach (identities.md ticket 6). The review runner's
/// user (`yard-review-run`) and the lane user (`yard-lane`) are both played
/// by `YARD_TEST_LANE_USER`, and the review worker's user (`yard-review`) by
/// the test's own: neither of those can read the review worker's token file
/// or its `/proc/<pid>/environ`. The lane user cannot read a review checkout
/// that `Runner::review_checkout` makes, run here as the test's own user
/// standing in for `yard-review-run`.
#[test]
fn the_review_runner_and_lanes_cannot_reach_the_review_token_and_lanes_cannot_read_review_checkouts()
 {
    let Some(other) = hermetic::opt_in("YARD_TEST_LANE_USER") else {
        eprintln!("skipped: set YARD_TEST_LANE_USER to a second user (Linux CI does)");
        return;
    };
    let dir = temp_dir("review");

    // The review worker's token file, 0600 as INSTALL.md says.
    let token = dir.join("review.token");
    fs::write(&token, "REVIEW-SECRET").unwrap();
    mode(&token, 0o600);
    let read = as_user(&other, &["cat", token.to_str().unwrap()]);
    assert!(!read.status.success(), "{}", text(&read));
    assert!(!String::from_utf8_lossy(&read.stdout).contains("REVIEW-SECRET"));

    // A review checkout, made by the review runner's own code: the test's
    // user plays `yard-review-run` here and the other user plays a lane. The
    // runner fetches the head from a repo on disk, as it fetches from GitHub.
    let origin = dir.join("remote/owner/name");
    fs::create_dir_all(&origin).unwrap();
    let git = |args: &[&str]| {
        let done = hermetic::command("git")
            .arg("-C")
            .arg(&origin)
            .args([
                "-c",
                "user.name=yard test",
                "-c",
                "user.email=t@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(done.status.success(), "{}", text(&done));
        String::from_utf8_lossy(&done.stdout).trim().to_string()
    };
    git(&["init", "--quiet", "-b", "main"]);
    git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    fs::write(origin.join("main.rs"), "UNMERGED-CODE").unwrap();
    git(&["add", "main.rs"]);
    git(&["commit", "--quiet", "-m", "one"]);
    let head = git(&["rev-parse", "HEAD"]);
    let review_file = dir.join("review-worker.toml");
    fs::write(
        &review_file,
        format!(
            "yardd = \"127.0.0.1:7979\"\nhost = \"worker:review\"\ntoken_file = \"review.token\"\n\
             yard = \"yard\"\nstate = \"review/jobs\"\n\
             check_tmp = \"review/tmp\"\nclones = \"review/clones\"\n\
             worktrees = \"review/worktrees\"\npath = \"/usr/bin:/bin\"\nreview = true\nremote = \"{}\"\n",
            dir.join("remote").display()
        ),
    )
    .unwrap();
    let runner = yard::worker::runner::Runner::new(WorkerConfig::load(&review_file).unwrap());
    let order: yard::ports::job_runner::live::Order = serde_json::from_value(serde_json::json!({
        "kind": "review", "ticket": "t-1", "worktree": "", "findings": []
    }))
    .unwrap();
    let review = yard::ports::job_runner::live::ReviewOrder {
        repo: "owner/name".to_string(),
        commit: yard::types::CommitSha(head),
        base_branch: "main".to_string(),
        wip_ref: None,
        bundle: None,
        // Pushed, so the runner takes it from the remote by its sha.
        published: true,
        fetch_token: None,
        nonce: None,
    };
    let made = runner.review_checkout(&order, &review).unwrap();
    let worktrees = dir.join("review").join("worktrees");
    let checkout = made.worktree;
    let source = checkout.join("main.rs");
    // The runner's own user reads it, so the denials below are the modes'.
    assert_eq!(fs::read_to_string(&source).unwrap(), "UNMERGED-CODE");
    // The lane user reaches `dir` and `dir/review`, but nothing under the
    // worktrees root.
    mode(&dir.join("review"), 0o755);
    for path in [&worktrees, &checkout] {
        let list = as_user(&other, &["ls", path.to_str().unwrap()]);
        assert!(!list.status.success(), "{}", text(&list));
    }
    let read = as_user(&other, &["cat", source.to_str().unwrap()]);
    assert!(!read.status.success(), "{}", text(&read));
    assert!(!String::from_utf8_lossy(&read.stdout).contains("UNMERGED-CODE"));

    if cfg!(target_os = "linux") {
        let mut worker_process = hermetic::command("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .env("GIT_CONFIG_VALUE_0", "AUTHORIZATION: basic FETCH-SECRET")
            .spawn()
            .unwrap();
        let environ = format!("/proc/{}/environ", worker_process.id());
        let read = as_user(&other, &["cat", &environ]);
        assert!(worker_process.try_wait().unwrap().is_none());
        drop(worker_process.stdin.take());
        let _ = worker_process.wait();
        assert!(!read.status.success(), "{}", text(&read));
        assert!(!String::from_utf8_lossy(&read.stdout).contains("FETCH-SECRET"));
    }
    let _ = fs::remove_dir_all(&dir);
}
