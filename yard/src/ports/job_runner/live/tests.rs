//! The live runner against a stand-in `claude` harness ([`FAKE_CLAUDE`]): a
//! shell script each test writes into its `bin`, which the config's
//! `[harness.claude]` names, serving the `example/` models. Each run counts
//! itself in `claude.count`, keeps its argv, environment and first stdin
//! line, and prints the stream the test set with [`Setup::record`] or wrote
//! to `claude.stdout`.
//!
//! The text of every record ends, as a real model's does, with the
//! `STATUS: <status>` line the harness layer tells the model to end with.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use super::*;
use crate::ports::job_runner::MergeConflict;
use crate::store::{Cause, Finding, FindingState, TicketKind};
use crate::testing::wait::{self, wait_until};
use crate::types::FindingId;
use crate::types::{CommitSha, ReviewId, TicketId, Tier};

mod checks;
mod jobs;
mod pasted_text;
mod sccache;
mod sessions;
mod test_report;
mod threads;
mod witness;
use witness::{Witness, wait_for_session};

/// A stand-in `claude`. Run `<n>` counts itself in `claude.count` and
/// writes beside itself its argv (`claude-<n>.argv`), its
/// `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN` (`claude-<n>.env`), its first
/// stdin line (`claude-<n>.stdin`), its `YARD_ACTIVATION`, `YARD_TOKEN`,
/// `YARD_URL`, `YARD_CONFIG` and `RUST_TEST_THREADS` (`run-<n>.activation`,
/// `.token`, `.url`, `.config`, `.threads`; `unset` when unset) and its directory (`run-<n>.cwd`). It
/// runs `claude.pre` when there is one. While a `hold` file exists it writes
/// its pid to `run-started` and waits for a `release` file. It prints
/// `claude.stdout` when there is one, else a result line of session
/// `session-<n>` whose text is `claude.text` (a JSON string), prints
/// `claude.stderr`, holds while `claude.hold` exists, and exits with
/// `claude.exit` (default 0).
const FAKE_CLAUDE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
n=$(( $(cat "$dir/claude.count" 2>/dev/null || echo 0) + 1 ))
echo $n > "$dir/claude.count"
printf '%s\n' "$@" > "$dir/claude-$n.argv"
printf '%s %s' "$DELEGATE_JOB_ID" "$DELEGATE_JOB_CHAIN" > "$dir/claude-$n.env"
echo "$YARD_ACTIVATION" > "$dir/run-$n.activation"
printf '%s' "${YARD_DELEGATED-unset}" > "$dir/run-$n.delegated"
printf '%s' "${YARD_JOB-unset}" > "$dir/run-$n.job"
printf '%s' "${YARD_TOKEN-unset}" > "$dir/run-$n.token"
printf '%s' "${CLAUDE_CODE_AUTO_COMPACT_WINDOW-unset}" > "$dir/run-$n.window"
printf '%s' "${YARD_URL-unset}" > "$dir/run-$n.url"
printf '%s' "${YARD_CONFIG-unset}" > "$dir/run-$n.config"
printf '%s' "${RUST_TEST_THREADS-unset}" > "$dir/run-$n.threads"
pwd > "$dir/run-$n.cwd"
head -n 1 > "$dir/claude-$n.stdin"
[ -f "$dir/claude.pre" ] && . "$dir/claude.pre"
if [ -f "$dir/hold" ]; then
    echo $$ > "$dir/run-started.tmp" && mv "$dir/run-started.tmp" "$dir/run-started"
    while [ ! -f "$dir/release" ] && [ -d "$dir" ]; do sleep 0.01; done
fi
if [ -f "$dir/claude.stdout" ]; then
    cat "$dir/claude.stdout"
elif [ -f "$dir/claude.text" ]; then
    printf '{"type":"result","subtype":"success","is_error":false,"session_id":"session-%s","result":%s,"usage":{"input_tokens":1000,"output_tokens":200,"cache_read_input_tokens":50}}\n' "$n" "$(cat "$dir/claude.text")"
fi
[ -f "$dir/claude.stderr" ] && cat "$dir/claude.stderr" >&2
while [ -f "$dir/claude.hold" ]; do sleep 0.05; done
exit $(cat "$dir/claude.exit" 2>/dev/null || echo 0)
"#;

struct Setup {
    root: PathBuf,
}

impl Setup {
    fn new(name: &str) -> Setup {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        Setup::at(crate::testing::temp_path(&format!("live-{n}-{name}")))
    }

    fn at(root: PathBuf) -> Setup {
        let _ = fs::remove_dir_all(&root);
        crate::testing::remove_at_exit(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("worktree")).unwrap();
        let claude = root.join("bin/claude");
        fs::write(&claude, FAKE_CLAUDE).unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
        // Every check here runs under `root`, so this config is nearer than the
        // machine's own and keeps checks from starting a real sccache server.
        no_rustc_wrapper(&root);
        Setup { root }
    }

    fn config(&self) -> LiveConfig {
        let model = |name: &str, effort: Option<&str>| Model {
            harness: None,
            model: name.to_string(),
            effort: effort.map(str::to_string),
            family: name.to_string(),
            provider: format!("model:{name}"),
        };
        let models = HashMap::from([
            (
                (JobKind::Build, Tier::Normal),
                vec![model("example/builder", None)],
            ),
            (
                (JobKind::Diagnose, Tier::Normal),
                vec![model("example/builder", None)],
            ),
            (
                (JobKind::Review, Tier::Normal),
                vec![model("example/reviewer", Some("medium"))],
            ),
            (
                (JobKind::Verify, Tier::Normal),
                vec![model("example/reviewer", Some("medium"))],
            ),
        ]);
        // The fake first, then the system's tools for the check's own commands.
        let path = std::env::join_paths(
            std::iter::once(self.root.join("bin"))
                .chain(std::env::split_paths(crate::testing::SYSTEM_PATH)),
        );
        LiveConfig {
            builds: None,
            yard: yard_binary(),
            path: path.unwrap(),
            check_env: Vec::new(),
            state: self.root.join("state"),
            briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into(),
            models,
            check: "true".to_string(),
            check_tests: None,
            format: None,
            base_branch: "main".to_string(),
            clones: self.root.join("clones"),
            worktrees: self.root.join("worktrees"),
            check_tmp: self.root.join("tmp"),
            check_timeout: Duration::from_secs(30),
            base_timeout: Duration::from_secs(30),
            failed_test_pattern: None,
            running_test_pattern: None,
            test_report: None,
            job_timeout: None,
            session_keep_days: 60,
            lease: None,
            harness: self.harnesses(&[]),
            credential_config: None,
            url: None,
            token: None,
            api_url: None,
            own_uid_sends: false,
            send_dir: None,
            cache_max_gb: None,
            test_threads: 4,
        }
    }

    /// A clone of a bare remote whose `main` has one commit, and a lane
    /// worktree on `yard/t-3` made from `origin/main`, laid out as the git
    /// adapter has them. Returns the lane's path.
    fn repo(&self) -> PathBuf {
        let remote = self.root.join("remote.git");
        let clone = self.root.join("clones/example/widgets");
        let seed = self.root.join("seed");
        let lane = self.root.join("worktrees/example/widgets/t-3");
        run_git(
            &self.root,
            &["init", "--quiet", "--bare", "-b", "main", p(&remote)],
        );
        run_git(&self.root, &["init", "--quiet", "-b", "main", p(&seed)]);
        fs::write(seed.join("lib.rs"), "pub fn widget() {}\n").unwrap();
        run_git(&seed, &["add", "lib.rs"]);
        run_git(&seed, &["commit", "--quiet", "-m", "seed"]);
        run_git(&seed, &["push", "--quiet", p(&remote), "main"]);
        fs::create_dir_all(clone.parent().unwrap()).unwrap();
        run_git(&self.root, &["clone", "--quiet", p(&remote), p(&clone)]);
        run_git(
            &clone,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "yard/t-3",
                p(&lane),
                "origin/main",
            ],
        );
        lane
    }

    /// Move `main` on the remote one commit on, and fetch it into the clone,
    /// so `origin/main` is ahead of the lane's base. Returns the new tip.
    fn advance_main(&self) -> String {
        let clone = self.root.join("clones/example/widgets");
        run_git(
            &clone,
            &["commit", "--quiet", "--allow-empty", "-m", "next"],
        );
        run_git(&clone, &["push", "--quiet", "origin", "main"]);
        run_git(&clone, &["rev-parse", "HEAD"])
    }

    /// A script the check runs as `sh <script>`, so one check can behave
    /// differently in the lane and on the base.
    fn script(&self, name: &str, body: &str) -> String {
        let path = self.root.join(name);
        fs::write(&path, body).unwrap();
        format!("sh {}", p(&path))
    }

    /// Name `wrapper` as the worktree's rustc wrapper, and put a stub
    /// `sccache` on the path that records its arguments and `TMPDIR` to
    /// `sccache.log`.
    fn rustc_wrapper(&self, wrapper: &str) {
        self.cargo_config("worktree", "config.toml", wrapper);
        self.stub(&self.bin("sccache"));
    }

    /// Write `<dir>/.cargo/<file>` under the root, naming `wrapper`.
    fn cargo_config(&self, dir: &str, file: &str, wrapper: &str) {
        let cargo = self.root.join(dir).join(".cargo");
        fs::create_dir_all(&cargo).unwrap();
        let config = format!("[build]\nrustc-wrapper = \"{wrapper}\"\n");
        fs::write(cargo.join(file), config).unwrap();
    }

    /// An executable at `path` that records its arguments and `TMPDIR` to
    /// `sccache.log`.
    fn stub(&self, path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let log = self.root.join("sccache.log");
        let body = format!(
            "#!/bin/sh\nprintf '%s %s\\n' \"$*\" \"$TMPDIR\" >>{}\n",
            p(&log)
        );
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Run `check` as a check job and return what the stub `sccache` logged.
    fn check_log(&self, check: &str) -> Option<String> {
        let mut config = self.config();
        config.check = check.to_string();
        let runner = LiveJobRunner::new(config);
        let job = runner
            .start("t-3-check-1-1", &self.spec(JobKind::Check))
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
        fs::read_to_string(self.root.join("sccache.log")).ok()
    }

    fn runner(&self) -> LiveJobRunner {
        LiveJobRunner::new(self.config())
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.root.join("bin").join(name)
    }

    /// What the stand-in harness gives from now on: a result whose text is
    /// `text` with the status line appended. Returns that text.
    fn record(&self, status: &str, text: &str) -> String {
        let text = format!("{text}\n\nSTATUS: {status}");
        self.result_text(&text);
        text
    }

    /// What the stand-in harness gives from now on: a result whose text is
    /// `text` as it is.
    fn result_text(&self, text: &str) {
        let _ = fs::remove_file(self.bin("claude.stdout"));
        fs::write(
            self.bin("claude.text"),
            Value::String(text.to_string()).to_string(),
        )
        .unwrap();
    }

    /// How many times the harness was started.
    fn runs(&self) -> usize {
        fs::read_to_string(self.bin("claude.count")).map_or(0, |n| n.trim().parse().unwrap())
    }

    fn spec(&self, kind: JobKind) -> JobSpec {
        let finding = Finding {
            id: FindingId(7),
            review: ReviewId(1),
            body: "The widget drops its fourth item.".to_string(),
            state: FindingState::Open,
            cause: Cause::TestGap,
            blocks_main: false,
            unasked: false,
            follow_up: None,
        };
        JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: TicketId(3),
            ticket_kind: TicketKind::Task,
            kind,
            worktree: self.root.join("worktree"),
            brief: "Add the widget\n\nIt should hold three items.".to_string(),
            revision: 1,
            findings: vec![finding],
            authors: vec!["example/builder".to_string()],
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

use crate::testing::yard_binary;

/// A watch on a directory, taken before the caller looks, so an entry made
/// after it is never missed. `wait` blocks in the kernel, with no sleeping.
struct DirWatch {
    dir: PathBuf,
    queue: std::os::fd::OwnedFd,
    #[cfg(not(target_os = "linux"))]
    _dir: fs::File,
}

#[cfg(target_os = "linux")]
impl DirWatch {
    fn new(dir: &Path) -> DirWatch {
        use std::ffi::CString;
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;

        // SAFETY: inotify_init1 takes a flag and returns a new fd we own.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        // SAFETY: `fd` is new and owned by nothing else.
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        let path = CString::new(dir.as_os_str().as_bytes()).unwrap();
        let mask = libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE;
        // SAFETY: `fd` is an inotify fd and `path` a valid C string.
        let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) };
        assert!(watch >= 0, "{}", std::io::Error::last_os_error());
        DirWatch {
            dir: dir.to_path_buf(),
            queue,
        }
    }

    /// `true` once something happened in the directory since the watch was
    /// taken, `false` at the timeout.
    fn wait(&self, timeout: Duration) -> bool {
        use std::os::fd::AsRawFd;

        let mut poll = libc::pollfd {
            fd: self.queue.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
        // SAFETY: `poll` is one valid pollfd.
        let ready = unsafe { libc::poll(&mut poll, 1, millis) };
        if ready > 0 {
            // Drain the queue so the next wait sees only newer events.
            let mut buffer = [0u8; 4096];
            // SAFETY: the buffer is valid for its length; the fd is ours.
            let drained = unsafe { libc::read(poll.fd, buffer.as_mut_ptr().cast(), buffer.len()) };
            assert!(drained > 0, "{}", std::io::Error::last_os_error());
        }
        ready > 0
    }
}

#[cfg(not(target_os = "linux"))]
impl DirWatch {
    fn new(dir: &Path) -> DirWatch {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        // SAFETY: kqueue takes no arguments and returns a new fd we own.
        let fd = unsafe { libc::kqueue() };
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        // SAFETY: `fd` is new and owned by nothing else.
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        let handle = fs::File::open(dir).unwrap();
        // SAFETY: kevent is plain data, valid zeroed.
        let mut change: libc::kevent = unsafe { std::mem::zeroed() };
        change.ident = handle.as_raw_fd() as libc::uintptr_t;
        change.filter = libc::EVFILT_VNODE;
        change.flags = libc::EV_ADD | libc::EV_CLEAR;
        change.fflags = libc::NOTE_WRITE;
        let none = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: one valid change, no event wanted; the queue is ours.
        let ready = unsafe { libc::kevent(fd, &change, 1, std::ptr::null_mut(), 0, &none) };
        assert!(ready >= 0, "{}", std::io::Error::last_os_error());
        DirWatch {
            dir: dir.to_path_buf(),
            queue,
            _dir: handle,
        }
    }

    /// `true` once something happened in the directory since the watch was
    /// taken, `false` at the timeout.
    fn wait(&self, timeout: Duration) -> bool {
        use std::os::fd::AsRawFd;

        let limit = libc::timespec {
            tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
            tv_nsec: libc::c_long::from(timeout.subsec_nanos() as i32),
        };
        // SAFETY: kevent is plain data, valid zeroed.
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        // SAFETY: room for one event, valid; the queue is ours.
        let ready = unsafe {
            libc::kevent(
                self.queue.as_raw_fd(),
                std::ptr::null(),
                0,
                &mut event,
                1,
                &limit,
            )
        };
        assert!(ready >= 0, "{}", std::io::Error::last_os_error());
        ready > 0
    }
}

/// The closest directory that exists above `path`.
fn nearest_dir(path: &Path) -> PathBuf {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.is_dir())
        .unwrap_or(Path::new("/"))
        .to_path_buf()
}

/// Wait for `path` to appear, failing the test at the shared wait bound. It
/// blocks on a watch of the nearest directory above it, taken before each look.
fn wait_for_file(path: &Path) {
    let deadline = wait::Deadline::new(format!("{} to appear", path.display()));
    loop {
        let watch = DirWatch::new(&nearest_dir(path));
        if path.exists() {
            return;
        }
        // A directory made since the watch was taken needs a watch of its own.
        if nearest_dir(path) != watch.dir {
            continue;
        }
        watch.wait(deadline.left());
    }
}

/// A job timeout and a start time the job-timeout tests set: time is their subject.
const MINUTE: Duration = Duration::from_secs(60);

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Run `git -C dir args` with a fixed identity, returning trimmed stdout.
fn run_git(dir: &Path, args: &[&str]) -> String {
    let output = crate::testing::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "yard test")
        .env("GIT_AUTHOR_EMAIL", "yard-test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yard test")
        .env("GIT_COMMITTER_EMAIL", "yard-test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// No test that runs a live check reaches the machine's sccache: a test build
/// refuses to start a check whose sccache wrapper resolves outside the test
/// process's temp roots, however the check finds it (`RUSTC_WRAPPER` in its
/// environment, a cargo config, or a bare name on its `PATH`), and the check
/// fails to start with an error naming the wrapper, so the shared server never
/// starts. A stub of the test's own, under its root, still starts. This holds
/// in every test that runs a live check, so none of them run again here.
#[test]
fn no_live_check_test_starts_the_machines_sccache_server() {
    const MACHINES: &str = "/yard-test-machine/bin/sccache";
    let check = |setup: &Setup, check_env: &[String]| {
        let mut config = setup.config();
        config.check = "true".to_string();
        config.check_env = check_env.to_vec();
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        match runner.start(key, &setup.spec(JobKind::Check)) {
            Ok(job) => Ok(runner.wait(&job).unwrap()),
            Err(error) => Err(error.to_string()),
        }
    };
    let refused = |what: &str, ran: Result<JobState, String>| {
        let error = ran.expect_err(what);
        assert!(
            error.contains("machine's sccache server"),
            "{what}: {error}"
        );
        assert!(error.contains(MACHINES), "{what}: {error}");
    };

    let setup = Setup::new("no-test-sccache-env");
    refused(
        "RUSTC_WRAPPER",
        check(&setup, &[format!("RUSTC_WRAPPER={MACHINES}")]),
    );
    let setup = Setup::new("no-test-sccache-config");
    setup.cargo_config("worktree", "config.toml", MACHINES);
    refused("a cargo config", check(&setup, &[]));

    // A bare name resolves on the check's `PATH`: outside the temp roots it
    // is refused, in the test's own `bin` it is let through, and found
    // nowhere it starts nothing and is let through too.
    let setup = Setup::new("no-test-sccache-path");
    let path = |dirs: &[&Path]| Some(std::env::join_paths(dirs).unwrap());
    let cwd = setup.root.join("worktree");
    let sh = super::machine_sccache::refuse("sh", &cwd, path(&[Path::new("/bin")]).as_ref());
    assert!(sh.is_err(), "{sh:?}");
    setup.stub(&setup.bin("sccache"));
    let bin = setup.root.join("bin");
    let ours = super::machine_sccache::refuse("sccache", &cwd, path(&[&bin]).as_ref());
    assert!(ours.is_ok(), "{ours:?}");
    let nowhere = super::machine_sccache::refuse("sccache", &cwd, path(&[&cwd]).as_ref());
    assert!(nowhere.is_ok(), "{nowhere:?}");

    // A non-executable file ahead of the machine's wrapper is skipped by the
    // shell, so it does not make the lookup the test's.
    let dead = setup.root.join("dead");
    fs::create_dir_all(&dead).unwrap();
    fs::write(dead.join("sh"), "").unwrap();
    let skipped =
        super::machine_sccache::refuse("sh", &cwd, path(&[&dead, Path::new("/bin")]).as_ref());
    assert!(skipped.is_err(), "{skipped:?}");
    // A symlink under the test's root to the machine's wrapper, and a path
    // that climbs out of the root, are the machine's.
    let link = setup.root.join("bin").join("sh");
    std::os::unix::fs::symlink(std::fs::canonicalize("/bin/sh").unwrap(), &link).unwrap();
    let linked = super::machine_sccache::refuse("sh", &cwd, path(&[&bin]).as_ref());
    assert!(linked.is_err(), "{linked:?}");
    let climbing = setup
        .root
        .join("..")
        .join("..")
        .join("..")
        .join("bin")
        .join("sh");
    let climbed = super::machine_sccache::refuse(&climbing.display().to_string(), &cwd, None);
    assert!(climbed.is_err(), "{climbed:?}");

    // The test's own stub, named the same ways, starts the server.
    let stub = setup.bin("sccache").display().to_string();
    assert_eq!(
        check(&setup, &[format!("RUSTC_WRAPPER={stub}")]),
        Ok(JobState::Succeeded)
    );
    let started = fs::read_to_string(setup.root.join("sccache.log")).unwrap();
    assert!(started.starts_with("--start-server "), "{started}");
}

/// The question brief `prepare` builds for a ticket of `kind`.
fn question_prompt(kind: TicketKind) -> String {
    let setup = Setup::new("questions");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Questions, Tier::Normal), reviewer);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        ticket_kind: kind,
        ..setup.spec(JobKind::Questions)
    };
    LiveJobRunner::new(config)
        .prepare(&spec)
        .unwrap()
        .prompt
        .unwrap()
}

/// A second supervisor for a job dir another one holds exits at once.
fn second_supervisor_is_refused(setup: &Setup, key: &str) {
    let dir = setup.root.join("state").join(key);
    let marker = setup.root.join("second-ran");
    let status = crate::testing::command(yard_binary())
        .args(["supervise", "--dir"])
        .arg(&dir)
        .args(["--", "/bin/sh", "-c"])
        .arg(format!(": > {}", marker.display()))
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(super::supervise::LOCKED));
    assert!(!marker.exists());
}

/// SIGKILL the supervisor of job `key`, and only it: what it started runs on
/// in its own process group.
fn kill_supervisor(setup: &Setup, key: &str) {
    let lock = fs::read_to_string(setup.root.join(format!("state/{key}/lock"))).unwrap();
    let pid = lock.split(' ').next().unwrap();
    crate::testing::command("kill")
        .args(["-KILL", pid])
        .status()
        .unwrap();
}

/// Whether the process `pid` runs and is not a zombie.
fn running(pid: &str) -> bool {
    process_start(pid.trim().parse().unwrap()).is_some()
}

/// Runs `unlock <path>` when dropped, so a panic or an early error cannot
/// leave a locked dir behind. Ignores the command's own failure: the dir may
/// never have been locked.
struct Unlock {
    command: [&'static str; 2],
    path: PathBuf,
}

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = crate::testing::command(self.command[0])
            .arg(self.command[1])
            .arg(&self.path)
            .status();
    }
}

/// An entry of `family` named `model`.
fn entry(model: &str, family: &str) -> Model {
    Model {
        harness: None,
        model: model.to_string(),
        effort: None,
        family: family.to_string(),
        provider: format!("p-{family}"),
    }
}

/// An entry of `family` named `model` whose `harness` is `harness`.
fn harnessed_entry(model: &str, family: &str, harness: &str) -> Model {
    Model {
        harness: Some(harness.to_string()),
        ..entry(model, family)
    }
}

/// A check script that fails `first` the first time it runs in this
/// worktree and `again` every time after, printing its arguments.
fn flaky_check(setup: &Setup, first: &[&str], again: &[&str]) -> String {
    let fails = |tests: &[&str]| {
        let lines: Vec<String> = tests
            .iter()
            .map(|test| format!("echo 'test {test} ... FAILED'\n"))
            .collect();
        let exit = if tests.is_empty() {
            "exit 0"
        } else {
            "exit 101"
        };
        format!("{}{exit}\n", lines.concat())
    };
    setup.script(
        "check.sh",
        &format!(
            "echo \"args: $*\"\n\
             if [ ! -e .ran ]; then touch .ran\n{}fi\n{}",
            fails(first),
            // A rerun prints a pass line for each first-run test it passes.
            first
                .iter()
                .filter(|test| !again.contains(test))
                .map(|test| format!("echo 'test {test} ... ok'\n"))
                .collect::<String>()
                + &fails(again)
        ),
    )
}

/// The rerun of a check: its stdout.
fn rerun_log(setup: &Setup, key: &str) -> String {
    fs::read_to_string(setup.root.join(format!("state/{key}-rerun/stdout"))).unwrap()
}

/// A check launched from an order runs under the order's timeouts, not the
/// runner's own: the runner here is built the way a worker builds it, from
/// the order's check settings.
fn run_check_under_order_timeouts(
    name: &str,
    script: &str,
    check_timeout_ms: u64,
    base_timeout_ms: u64,
) -> (Setup, String, JobOutput) {
    let setup = Setup::new(name);
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", script);
    config.check_tests = Some(config.check.clone());
    let spec = JobSpec {
        models: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let mut order = LiveJobRunner::new(config.clone()).prepare(&spec).unwrap();
    let check = order.check.as_mut().unwrap();
    check.check_timeout_ms = check_timeout_ms;
    check.base_timeout_ms = Some(base_timeout_ms);
    let runner = LiveJobRunner::new(config.with_check(order.check.as_ref().unwrap()));
    let key = "t-3-check-1-1";
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let output = runner.result(&job).unwrap().output;
    (setup, key.to_string(), output)
}

/// The state a finished check and its base run left under `key`: each log
/// and exit, as the supervisors wrote them. `result` reads these alone, so
/// the classification needs no clock.
fn ended_check(setup: &Setup, key: &str, check: (&str, &str), base: (&str, &str)) {
    for (dir, (log, exit)) in [(key.to_string(), check), (format!("{key}-base"), base)] {
        let dir = setup.root.join("state").join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("kind"), "check").unwrap();
        fs::write(dir.join("stdout"), log).unwrap();
        fs::write(dir.join("exit"), exit).unwrap();
    }
}

fn result_of_ended_check(setup: &Setup, key: &str) -> JobOutput {
    let mut config = setup.config();
    config.check_tests = Some("true".to_string());
    LiveJobRunner::new(config)
        .result(&JobHandle(key.to_string()))
        .unwrap()
        .output
}

/// Block until a stop is waiting on `start`: it counts itself in under the
/// start's lock before it waits, so this holds no matter how late its thread
/// ran. The bound only fails a test whose stop never waits.
fn wait_until_waited(start: &super::Setup) {
    let state = start.state.lock().unwrap();
    let (_state, timeout) = start
        .done
        .wait_timeout_while(state, Duration::from_secs(60), |state| state.waiting == 0)
        .unwrap();
    assert!(!timeout.timed_out(), "no stop waited on the start");
}

/// Make the job `key` look started `ago`: its supervisor took the lock then.
fn started_ago(setup: &Setup, key: &str, ago: Duration) {
    let lock = setup.root.join(format!("state/{key}/lock"));
    let file = fs::File::open(lock).unwrap();
    file.set_modified(std::time::SystemTime::now() - ago)
        .unwrap();
}

/// Every file under `dir`, read as bytes, holds no `needle`.
fn nowhere_under(dir: &Path, needle: &str) -> bool {
    fs::read_dir(dir).unwrap().all(|entry| {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => nowhere_under(&path, needle),
            false => {
                let bytes = fs::read(&path).unwrap_or_default();
                !bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
            }
        }
    })
}

/// What [`in_process_job_gets_yard_url_and_no_yard_config`] sets in the
/// child it starts: the `YARD_CONFIG` a `yardd` would have in its own
/// environment.
const YARD_CONFIG_CHILD: &str = "YARD_TEST_RUNNER_YARD_CONFIG_CHILD";

/// A recorded Claude Code stream of the harness crate.
fn recorded(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("harness/tests/streams")
        .join(name);
    fs::read_to_string(path).unwrap()
}

impl Setup {
    /// The config with `example/` models served by the harness `claude`,
    /// its program the stand-in, and a host refusing `refuse`.
    fn harnessed(&self, refuse: &[&str]) -> LiveConfig {
        LiveConfig {
            harness: self.harnesses(refuse),
            ..self.config()
        }
    }

    /// `[harness.claude]` serving the `example/` models with the stand-in,
    /// on a host refusing `refuse`.
    fn harnesses(&self, refuse: &[&str]) -> Harnesses {
        Harnesses {
            table: [(
                "claude".to_string(),
                Harness {
                    program: p(&self.bin("claude")).to_string(),
                    models: vec!["example/".to_string()],
                    carries_env: true,
                },
            )]
            .into(),
            idle_secs: 30,
            tool_idle_secs: 30,
            refuse: refuse.iter().map(ToString::to_string).collect(),
            session_log: Default::default(),
        }
    }

    fn job_dir(&self, key: &str) -> PathBuf {
        self.root.join("state").join(key)
    }
}

/// The stand-in's `claude.pre` for a send test: the recorded stream up to
/// its result, then one message line read from standard input into
/// `claude.read` and replayed as the model given it, then the result.
fn reading_one_message(setup: &Setup) {
    let stream = recorded("clean-end.stdout");
    let (result, before): (Vec<&str>, Vec<&str>) = stream
        .lines()
        .partition(|line| line.contains("\"type\":\"result\""));
    fs::write(setup.bin("claude.before"), before.join("\n") + "\n").unwrap();
    fs::write(setup.bin("claude.after"), result.join("\n") + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\n\
         IFS= read -r m\n\
         printf '%s\\n' \"$m\" > \"$dir/claude.read\"\n\
         printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n\
         cat \"$dir/claude.after\"\n\
         exit 0\n",
    )
    .unwrap();
}

/// The stand-in's `claude.pre` for a send test that reads two messages, each
/// into `claude.read` and replayed, before the result.
fn reading_two_messages(setup: &Setup) {
    reading_one_message(setup);
    let pre = fs::read_to_string(setup.bin("claude.pre")).unwrap();
    let again = "IFS= read -r m\n\
                 printf '%s\\n' \"$m\" >> \"$dir/claude.read\"\n\
                 printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n";
    // The first message is read after the stream before the result.
    fs::write(
        setup.bin("claude.pre"),
        pre.replace("> \"$dir/claude.read\"\n", ">> \"$dir/claude.read\"\n")
            .replace(
                "cat \"$dir/claude.after\"",
                &format!("{again}cat \"$dir/claude.after\""),
            ),
    )
    .unwrap();
}

fn member_is_zombie(pid: u32) -> bool {
    let out = crate::testing::command("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().starts_with('Z')
}

/// A stand-in formatter for the format tests: every run of spaces in
/// `lib.rs` becomes one. Its check mode, the check's guard, fails while any
/// run is left.
const STAND_IN_FORMAT: &str = "perl -pi -e 's/  +/ /g' lib.rs";
const STAND_IN_FORMAT_CHECK: &str = "! grep -q '  ' lib.rs";

/// The lane for a format test, with a git identity of its own so a job's
/// commit and its amend can be made, and a `claude.pre` that leaves `lib.rs`
/// badly formatted, then runs `then` in the worktree.
fn format_lane(setup: &Setup, then: &str) -> PathBuf {
    let lane = setup.repo();
    run_git(&lane, &["config", "user.name", "yard test"]);
    run_git(
        &lane,
        &["config", "user.email", "yard-test@example.invalid"],
    );
    fs::write(
        setup.bin("claude.pre"),
        format!("printf 'pub fn   widget()   -> u8 {{ 3 }}\\n' > lib.rs\n{then}\n"),
    )
    .unwrap();
    fs::write(setup.bin("claude.text"), "\"built\"").unwrap();
    lane
}
