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
use crate::types::{CommitSha, FindingId, ReviewId, TicketId, Tier};

mod browser_to_ci;
mod every_job;
mod measure;
mod merge_generated;
mod pasted_text;
mod sccache;
mod test_report;
mod threads;
mod witness;
mod worktree_build;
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
            quota_key: None,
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
            measure_build: false,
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

/// An entry made after the watch is taken wakes it; with none, it times out.
#[test]
fn a_dir_watch_wakes_for_an_entry_made_after_it_was_taken() {
    let setup = Setup::new("dir-watch");
    let watch = DirWatch::new(&setup.root);
    assert!(!watch.wait(Duration::from_millis(20)));

    fs::write(setup.root.join("made"), "").unwrap();

    assert!(watch.wait(wait::bound()));
}

/// A file in a directory that does not exist yet is waited for too.
#[test]
fn wait_for_file_finds_a_file_in_a_directory_made_later() {
    let setup = Setup::new("wait-nested");
    let path = setup.root.join("later/deeper/file");
    let made = path.clone();
    let (ready, go) = mpsc::channel::<()>();
    let maker = thread::spawn(move || {
        go.recv().unwrap();
        fs::create_dir_all(made.parent().unwrap()).unwrap();
        fs::write(&made, "").unwrap();
    });
    ready.send(()).unwrap();
    wait_for_file(&path);
    maker.join().unwrap();
}

/// A job timeout and a start time the job-timeout tests set: time is their subject.
const MINUTE: Duration = Duration::from_secs(60);

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Run `git -C dir args` with a fixed identity, returning trimmed stdout.
fn run_git(dir: &Path, args: &[&str]) -> String {
    let output = crate::testing::command(crate::testing::git())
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

/// D-474-1: without `yard job end` (a `--direct` run), a review, verify or
/// diagnose gives no result, so the conductor starts none; yardd's runner,
/// whose jobs run the tool, reads every kind.
#[test]
fn a_runner_without_the_tool_reads_no_review_verify_or_diagnose() {
    let setup = Setup::new("reads-result");
    let direct = setup.runner();
    for kind in [
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Verify,
        JobKind::Diagnose,
    ] {
        assert!(!direct.reads_result(kind), "{kind:?}");
        assert!(setup.runner().through_tool().reads_result(kind), "{kind:?}");
    }
    for kind in [
        JobKind::Build,
        JobKind::Fix,
        JobKind::Check,
        JobKind::Questions,
    ] {
        assert!(direct.reads_result(kind), "{kind:?}");
    }
}

#[test]
fn an_activation_job_runs_its_brief_on_the_roles_model_with_yard_activation_set() {
    let setup = Setup::new("activation");
    let runner = setup.runner();
    let text = setup.record("DONE", "Closed the topic.");
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 120_000,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let key = "t-0-activation-1000-9";
    let job = runner.start(key, &spec).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    let prompt = setup.root.join(format!("state/{key}/prompt.md"));
    assert_eq!(fs::read_to_string(&prompt).unwrap(), spec.brief);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--model\nexample/role\n--permission-mode\nauto\n--effort\nhigh\n"),
        "{argv}"
    );
    let activation = fs::read_to_string(setup.bin("run-1.activation")).unwrap();
    assert_eq!(activation, "9\n");
    let token = fs::read_to_string(setup.bin("run-1.token")).unwrap();
    assert_eq!(token, "role-token-for-9");
    // The harness compacts at the role's window (roles.md section 10).
    let window = fs::read_to_string(setup.bin("run-1.window")).unwrap();
    assert_eq!(window, "120000");
}

/// A helper job (`docs/design/harness.md`, section 1) runs its prompt on
/// the model its activation chose, with `YARD_ACTIVATION` and
/// `YARD_DELEGATED=1`, and with no `YARD_TOKEN`: not the host's lane token,
/// and not one its order's environment names.
#[test]
fn a_helper_job_runs_delegated_with_its_activation_and_no_token() {
    let setup = Setup::new("helper");
    let mut config = setup.config();
    config.token = Some("host-lane-token".to_string());
    let runner = LiveJobRunner::new(config);
    let text = setup.record("DONE", "The diff renames one field.");
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Helper,
        brief: "Read the diff and say what it renames.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/reader".to_string(),
            timeout_ms: 60_000,
            token: String::new(),
            compact_window_tokens: 0,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Helper)
    };
    let mut order = runner.prepare(&spec).unwrap();
    assert_eq!(order.env, helper_env(9));
    assert_eq!(order.token, None);
    // An order that names a token anyway does not pass it on.
    order
        .env
        .push(("YARD_TOKEN".to_string(), "smuggled".to_string()));
    let key = "t-0-helper-1000-4";
    let job = runner.launch(key, &order).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/reader\n"), "{argv}");
    let read = |name: &str| fs::read_to_string(setup.bin(name)).unwrap();
    assert_eq!(read("run-1.activation"), "9\n");
    assert_eq!(read("run-1.delegated"), "1");
    assert_eq!(read("run-1.token"), "unset");
    // It ends with no `yard job end`: no job key is set for one.
    assert_eq!(read("run-1.job"), "unset");
}

#[test]
fn a_review_job_runs_in_its_harness_and_its_text_gives_no_findings() {
    let setup = Setup::new("review");
    let runner = setup.runner();
    let text = "Looked at it.\n\n```yard-review\n{\"findings\": [\
        {\"text\": \"a.rs:1: wrong\", \"cause\": \"implementation\"}, \
        {\"text\": \"a.rs:2: untested\", \"cause\": \"test_gap\"}]}\n```\n";
    let text = setup.record("DONE", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    assert_eq!(job, JobHandle("t-3-review-1-1".to_string()));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    // Its findings are in its `yard job end` form, never in its text.
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    assert_eq!(result.tokens, Some(1200));
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);

    // The model and effort come from config; the prompt is the review brief
    // filled with the ticket.
    let state = setup.root.join("state");
    let prompt = state.join("t-3-review-1-1/prompt.md");
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--model\nexample/reviewer\n--permission-mode\nauto\n--effort\nmedium\n"),
        "{argv}"
    );
    let cwd = fs::read_to_string(setup.bin("run-1.cwd")).unwrap();
    let worktree = setup.root.join("worktree").canonicalize().unwrap();
    assert_eq!(Path::new(cwd.trim()).canonicalize().unwrap(), worktree);
    let prompt = fs::read_to_string(prompt).unwrap();
    assert!(prompt.starts_with("# Review t-3\n"));
    assert!(prompt.contains("It should hold three items."));
    assert!(!prompt.contains("{{"));
}

/// `docs/design/pipeline.md`, P4: a verify's open ids are in its form, not
/// its text; the runner gives the reading of the host that ran it.
#[test]
fn a_verify_job_lists_the_findings_in_its_prompt_and_returns_its_host_reading() {
    let setup = Setup::new("verify");
    let runner = setup.runner();
    setup.record("DONE", "Checked it.");

    let job = runner
        .start("t-3-verify-1-1", &setup.spec(JobKind::Verify))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(
        matches!(
            runner.result(&job).unwrap().output,
            JobOutput::Reading { ref reading } if !reading.is_empty()
        ),
        "a verify that ended well carries the host's reading"
    );
    let prompt = fs::read_to_string(setup.root.join("state/t-3-verify-1-1/prompt.md")).unwrap();
    assert!(prompt.contains("- [7] (test_gap) The widget drops its fourth item.\n"));
}

#[test]
fn a_finding_that_quotes_a_placeholder_reaches_the_job_as_written() {
    let setup = Setup::new("quoted-placeholder");
    let runner = setup.runner();
    let mut spec = setup.spec(JobKind::Verify);
    spec.findings[0].body = "The brief shows `{{docs}}` and `{{ticket}}` unfilled.".to_string();
    spec.docs = "## Repo docs\n\n- `AGENTS.md`\n".to_string();
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(
        prompt.contains("- [7] (test_gap) The brief shows `{{docs}}` and `{{ticket}}` unfilled.\n"),
        "{prompt}"
    );
    spec.docs = String::new();
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(prompt.contains("shows `{{docs}}` and"), "{prompt}");
}

#[test]
fn a_job_delegate_does_not_call_done_fails_and_keeps_its_text() {
    let setup = Setup::new("failure");
    let runner = setup.runner();
    let text = setup.record("BLOCKED", "The tests need a database.");

    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    let kept = fs::read_to_string(&result.log).unwrap();
    assert_eq!(kept, text);
}

#[test]
fn a_job_still_running_when_the_wait_times_out_is_none() {
    let setup = Setup::new("running");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    // The harness has started and holds.
    wait_for_file(&setup.bin("claude-1.stdin"));

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );

    fs::remove_file(setup.bin("claude.hold")).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// An activation's cap counts the tokens a running job has used so far
/// (roles.md section 3): the live runner reads them from the usage events
/// its supervisor has written.
#[test]
fn a_running_job_reports_its_tokens_so_far_and_an_ended_one_its_total() {
    let setup = Setup::new("running-tokens");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    // A turn that reports its usage, then the harness holds until `go`.
    fs::write(
        setup.bin("claude.pre"),
        r#"while [ ! -f "$dir/turn" ]; do sleep 0.02; done
printf '%s\n' '{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":30000,"output_tokens":584}}}'
while [ ! -f "$dir/go" ]; do sleep 0.02; done
"#,
    )
    .unwrap();
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("claude-1.stdin"));

    // No figure yet: none, not zero.
    assert_eq!(runner.reported_tokens(&job).unwrap(), None);
    fs::write(setup.bin("turn"), "").unwrap();
    wait_until("a token figure", || {
        runner.reported_tokens(&job).unwrap().is_some()
    });
    assert_eq!(runner.reported_tokens(&job).unwrap(), Some(30_584));

    // Ended: the record's input plus output.
    fs::write(setup.bin("go"), "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.reported_tokens(&job).unwrap(), Some(1_200));
}

#[test]
fn a_job_started_before_a_crash_is_found_by_its_key_and_not_started_twice() {
    let setup = Setup::new("crash");
    setup.record("DONE", "Done.");
    let key = "t-3-build-1-1";
    let started = setup
        .runner()
        .start(key, &setup.spec(JobKind::Build))
        .unwrap();
    // The process that started it is gone; a new one knows only the key.
    let runner = setup.runner();

    assert_eq!(runner.find(key).unwrap(), Some(started.clone()));
    assert_eq!(runner.find("t-3-build-1-2").unwrap(), None);
    assert_eq!(
        runner.start(key, &setup.spec(JobKind::Build)).unwrap(),
        started
    );
    assert_eq!(
        runner.wait_for(&started, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

#[test]
fn a_kind_with_no_model_configured_does_not_start() {
    let setup = Setup::new("no-model");
    let error = setup
        .runner()
        .start("t-3-fix-1-1", &setup.spec(JobKind::Fix))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "job_runner: no model configured for fix jobs at tier normal"
    );
    assert_eq!(setup.runs(), 0);
}

#[test]
fn a_key_that_is_not_a_plain_name_is_refused() {
    let setup = Setup::new("bad-key");
    let error = setup.runner().find("../t-3").unwrap_err();
    assert_eq!(
        error.to_string(),
        "job_runner: not a usable job key: \"../t-3\""
    );
}

#[test]
fn the_check_runs_in_the_worktree_with_its_own_temp_dir_which_is_removed_after() {
    let setup = Setup::new("check");
    let mut config = setup.config();
    config.check = "pwd; echo \"$TMPDIR\"; test -d \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    let log = fs::read_to_string(&result.log).unwrap();
    let tmp = setup.root.join("tmp").join(key);
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(Path::new(lines[0]).ends_with("worktree"));
    assert_eq!(lines[1], tmp.display().to_string());
    assert!(!tmp.exists());
    assert_eq!(setup.runs(), 0);

    // An ended check is found by its key, and a new runner reads how it ended.
    let runner = setup.runner();
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// A check whose rustc wrapper is sccache starts the shared server first,
/// under the parent of every run's `TMPDIR`, so the server's temp dir is still
/// there once the run's own is removed.
#[test]
fn a_check_starts_sccache_with_a_temp_dir_that_outlives_the_run() {
    let setup = Setup::new("check-sccache");
    setup.rustc_wrapper("sccache");
    let mut config = setup.config();
    config.check = "echo \"$TMPDIR\"".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";

    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let tmp = setup.root.join("tmp");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(log.trim(), tmp.join(key).display().to_string());
    let started = fs::read_to_string(setup.root.join("sccache.log")).unwrap();
    let shown = tmp.display();
    assert_eq!(
        started,
        format!("--start-server {shown}\n--show-stats {shown}\n")
    );
    assert!(!tmp.join(key).exists());
    assert!(tmp.is_dir());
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

/// The nearest cargo config decides: a worktree naming another wrapper starts
/// no sccache server.
#[test]
fn a_check_whose_rustc_wrapper_is_not_sccache_starts_no_server() {
    let setup = Setup::new("check-no-sccache");
    setup.rustc_wrapper("ccache");
    let runner = setup.runner();
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!setup.root.join("sccache.log").exists());
}

/// The check's shell may `cd` before it runs cargo, so a `.cargo` below the
/// worktree root counts too.
#[test]
fn a_check_that_changes_directory_to_an_sccache_config_starts_the_server() {
    let setup = Setup::new("check-sccache-subdir");
    setup.cargo_config("worktree/yard", "config.toml", "sccache");
    setup.stub(&setup.bin("sccache"));
    let started = setup.check_log("cd yard && true").unwrap();
    assert!(started.starts_with("--start-server "));
}

/// Cargo reads `.cargo/config` and ignores `config.toml` beside it.
#[test]
fn a_check_follows_the_cargo_config_file_cargo_reads() {
    let setup = Setup::new("check-sccache-config-file");
    setup.cargo_config("worktree", "config", "sccache");
    setup.cargo_config("worktree", "config.toml", "");
    setup.stub(&setup.bin("sccache"));
    assert!(setup.check_log("true").is_some());

    let setup = Setup::new("check-sccache-config-toml-ignored");
    setup.cargo_config("worktree", "config", "");
    setup.cargo_config("worktree", "config.toml", "sccache");
    setup.stub(&setup.bin("sccache"));
    assert!(setup.check_log("true").is_none());
}

/// A relative wrapper path in a config file is relative to the directory above
/// that config's `.cargo`, not to the check's directory.
#[test]
fn a_check_resolves_a_relative_wrapper_against_its_config() {
    let setup = Setup::new("check-sccache-relative");
    setup.cargo_config(".", "config.toml", "tools/sccache");
    setup.stub(&setup.root.join("tools/sccache"));
    let started = setup.check_log("true").unwrap();
    assert!(started.starts_with("--start-server "));
}

#[test]
fn a_failing_check_fails() {
    let setup = Setup::new("check-fails");
    let mut config = setup.config();
    config.check = "echo broken; exit 3".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let exit = fs::read_to_string(setup.root.join("state/t-3-check-1-1/exit")).unwrap();
    assert_eq!(exit, "exit 3");
}

#[test]
fn a_check_that_outlasts_its_timeout_is_killed_and_fails() {
    let setup = Setup::new("check-timeout");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_timeout = Duration::from_millis(200);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();

    // A short wait while the check runs says it still runs.
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// A wait asks the host whether the supervisor lives at once, then at most
/// once a second however often it polls (D26). The times are given, so
/// nothing here waits or depends on the clock.
#[test]
fn a_wait_asks_whether_the_supervisor_lives_once_a_second() {
    let mut ask = super::AskAlive::default();
    // A two-second wait polling every 20 ms.
    let asks = (0..=100)
        .filter(|poll| ask.due(super::POLL * *poll))
        .count();
    assert_eq!(asks, 3, "at 0 s, 1 s and 2 s");
    // A wait that starts later is asked at once, whatever the last wait did.
    assert!(super::AskAlive::default().due(Duration::ZERO));
    assert!(!ask.due(Duration::from_secs(2) + super::LIVENESS / 2));
}

/// A wait on a check that is held running sees it run, and asks the host
/// about its supervisor only once in a wait that polls many times: at most
/// twice even when the test thread stalls past a second mid-wait. The check
/// is released by a file, not by a time.
#[test]
fn a_wait_on_a_held_check_sees_it_run_and_asks_the_host_once() {
    let setup = Setup::new("check-held");
    let release = setup.root.join("release");
    let mut config = setup.config();
    config.check = format!("while [ ! -e {} ]; do sleep 0.01; done", release.display());
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    let before = super::ALIVE_ASKS.with(|asks| asks.get());
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(100)).unwrap(),
        None,
        "the check is held, so the wait ends still running"
    );
    let asks = super::ALIVE_ASKS.with(|asks| asks.get()) - before;
    assert!((1..=2).contains(&asks), "{asks} liveness asks in one wait");
    fs::write(&release, "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// Contract test: every record field this adapter reads is one the
/// supervisor writes to `record.json`, and the usage it reads is the
/// harness's.
#[test]
fn the_record_fields_read_are_these_and_the_supervisors_record_has_them() {
    assert_eq!(
        RECORD_FIELDS,
        [
            "/status",
            "/result/text",
            "/result/usage/inputTokens",
            "/result/usage/outputTokens",
            "/result/usage/cacheReadTokens",
            "/result/usage/cacheWriteTokens",
            "/result/costUsd",
            "/result/costEstimated",
        ]
    );
    let setup = Setup::new("contract");
    let line = serde_json::json!({
        "type": "result", "is_error": false, "session_id": "s-1",
        "result": "Renamed the helper in 4 files.\n\nSTATUS: DONE",
        "total_cost_usd": 0.0148,
        "usage": {"input_tokens": 18_234, "output_tokens": 1_207,
                  "cache_read_input_tokens": 9_100, "cache_creation_input_tokens": 0},
    });
    fs::write(setup.bin("claude.stdout"), format!("{line}\n")).unwrap();
    let runner = setup.runner();
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let record: Value =
        serde_json::from_str(&fs::read_to_string(setup.job_dir(key).join("record.json")).unwrap())
            .unwrap();
    for field in RECORD_FIELDS {
        assert!(record.pointer(field).is_some(), "{field} is missing");
    }
    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(19_441));
    let usage = result.usage;
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.cost_usd,
            usage.harness.as_deref(),
        ),
        (
            Some(18_234),
            Some(1_207),
            Some(9_100),
            Some(0),
            Some(0.0148),
            Some("claude")
        )
    );
    // `delegate`'s own fields are no longer read.
    assert_eq!((usage.cost_per_session, usage.duration_ms), (None, None));
}

#[test]
fn each_model_job_kind_has_a_brief_and_the_examples_in_them_parse() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for kind in [
        JobKind::Diagnose,
        JobKind::Build,
        JobKind::Questions,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{kind}.md"))).unwrap();
        assert!(brief.contains("{{brief}}"), "{kind}");
        assert!(brief.contains("Do not delegate further."), "{kind}");
        // A reviewer's example is its `yard job end` form, which the form's
        // own checks take.
        if crate::store::node_of(kind).is_some_and(|node| matches!(node, "review" | "verify")) {
            let example = brief.split("```json\n").nth(1).unwrap();
            let example = example.split("\n```").next().unwrap();
            let form: serde_json::Value = serde_json::from_str(example).unwrap();
            let sent = [FindingId(12), FindingId(14)];
            let node = crate::store::node_of(kind).unwrap();
            let faults = crate::store::reviewer_forms::faults(node, "findings", &form, &sent);
            assert!(faults.is_empty(), "{kind}: {faults:?}");
            assert!(!brief.contains("STATUS:"), "{kind}");
        }
    }
}

/// `docs/design/pipeline.md`, P3: every author brief ends through `yard job
/// end` with its three outcomes, asks for no `STATUS:` line, and each JSON
/// example in it passes its node's form for `done`.
#[test]
fn every_author_brief_ends_through_the_tool_and_its_examples_pass_its_form() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for (name, node) in [
        ("build", "build"),
        ("fix", "fix"),
        ("diagnose", "diagnose"),
        ("questions", "questions"),
        ("merge", "merge"),
    ] {
        let brief = fs::read_to_string(briefs.join(format!("{name}.md"))).unwrap();
        // The questions pass only answers: its form goes on stdin, so it
        // writes no file.
        let end = match name {
            "questions" => "`yard job end <outcome> --form - <<'EOF'`",
            _ => "`yard job end <outcome> --form <file>`",
        };
        assert!(brief.contains(end), "{name}");
        for outcome in ["`done`", "`question`", "`blocked`", "`checked`"] {
            assert!(brief.contains(outcome), "{name}: {outcome}");
        }
        for kind in ["`environment`", "`denied`", "`other`"] {
            assert!(brief.contains(kind), "{name}: {kind}");
        }
        assert!(!brief.contains("STATUS:"), "{name}");
        assert!(!brief.contains("EVIDENCE"), "{name}");
        let examples: Vec<&str> = brief
            .split("```json\n")
            .skip(1)
            .map(|rest| &rest[..rest.find("```").unwrap()])
            .collect();
        assert!(examples.len() <= 2, "{name}");
        for example in examples {
            let checked = crate::store::validate(node, "done", example.trim());
            assert!(checked.is_ok(), "{name}: {example}: {checked:?}");
        }
    }
    for (name, brief) in [
        (
            REPAIR_BRIEF,
            fs::read_to_string(briefs.join(REPAIR_BRIEF)).unwrap(),
        ),
        (
            TASK_QUESTIONS_BRIEF,
            fs::read_to_string(briefs.join(TASK_QUESTIONS_BRIEF)).unwrap(),
        ),
    ] {
        assert!(!brief.contains("STATUS:"), "{name}");
        assert!(!brief.contains("DESCRIPTION:"), "{name}");
    }
}

/// The first sentence of `text` that names `yard job end` and the word
/// "once". A soft-wrapped Markdown line is part of its sentence; a blank
/// line, a list item, a heading or a code fence starts a new one.
fn sentence_with_once_about_job_end(text: &str) -> Option<String> {
    let mut blocks = vec![String::new()];
    for line in text.lines() {
        let trimmed = line.trim_start();
        let starts_block = trimmed.is_empty()
            || trimmed.starts_with(['#', '-', '*', '>'])
            || trimmed.starts_with("```")
            || trimmed
                .split_once(". ")
                .is_some_and(|(n, _)| n.parse::<u32>().is_ok());
        if starts_block {
            blocks.push(String::new());
        }
        let block = blocks.last_mut().unwrap();
        if !block.is_empty() {
            block.push(' ');
        }
        block.push_str(trimmed);
    }
    blocks
        .iter()
        .flat_map(|block| block.split(". "))
        .find(|sentence| {
            sentence.contains("`yard job end")
                && sentence
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|word| word.eq_ignore_ascii_case("once"))
        })
        .map(str::to_string)
}

/// t-507: no brief says "once" about `yard job end`. yard already refuses a
/// second end after `recorded`, and the word led a harness's command
/// reviewer to refuse the agent's first, or a corrected, closing call.
#[test]
fn no_brief_says_once_about_yard_job_end() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for entry in fs::read_dir(&briefs).unwrap() {
        let path = entry.unwrap().path();
        let brief = fs::read_to_string(&path).unwrap();
        assert_eq!(
            sentence_with_once_about_job_end(&brief),
            None,
            "{}",
            path.display()
        );
    }
}

/// The check catches "once" on the same line as `yard job end`, and on the
/// next line of the same sentence, and leaves a separate sentence, list item
/// or paragraph alone.
#[test]
fn the_once_check_follows_sentences_across_soft_line_breaks() {
    let same_line =
        "End by running `yard job end <outcome> --form <file>` once, where it holds JSON.";
    let wrapped =
        "End by running `yard job end <outcome> --form <file>`\nonce, where the file holds JSON.";
    let wrapped_earlier = "End with\n`yard job end`. Then, once\nthe file is ready, stop.";
    for text in [same_line, wrapped] {
        assert!(sentence_with_once_about_job_end(text).is_some(), "{text}");
    }
    let other_sentence = "End with `yard job end`. Run the tests once.";
    let other_paragraph = "End with `yard job end`.\n\nRun the tests once.";
    let other_item = "- End with `yard job end`\n- Run the tests once";
    for text in [wrapped_earlier, other_sentence, other_paragraph, other_item] {
        assert_eq!(sentence_with_once_about_job_end(text), None, "{text}");
    }
}

/// Every brief that carries the ticket names the repo docs: `{{docs}}` is
/// filled with the section the conductor built, and left empty when there
/// is none.
#[test]
fn every_brief_with_the_ticket_fills_the_docs_section() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    for entry in fs::read_dir(&briefs).unwrap() {
        let path = entry.unwrap().path();
        let brief = fs::read_to_string(&path).unwrap();
        if brief.contains("{{brief}}") {
            assert!(brief.contains("{{docs}}"), "{}", path.display());
        }
    }

    let setup = Setup::new("docs");
    let runner = LiveJobRunner::new(setup.config());
    let docs = "## Repo docs\n\nRead these files of the repo before you start:\n\n- `AGENTS.md`\n";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        docs: docs.to_string(),
        ..setup.spec(JobKind::Build)
    };
    let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
    assert!(prompt.contains(&format!("{docs}\n## Ticket\n")), "{prompt}");
    let prompt = runner
        .prepare(&setup.spec(JobKind::Build))
        .unwrap()
        .prompt
        .unwrap();
    assert!(
        !prompt.contains("{{") && !prompt.contains("Repo docs"),
        "{prompt}"
    );
}

/// Both review briefs read the diff against the repo's own base branch.
#[test]
fn a_review_for_a_repo_on_develop_names_origin_develop() {
    let setup = Setup::new("base-branch");
    let mut config = LiveConfig {
        base_branch: "develop".to_string(),
        ..setup.config()
    };
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);
    for kind in [JobKind::Review, JobKind::Behaviour] {
        let prompt = runner.prepare(&setup.spec(kind)).unwrap().prompt.unwrap();
        assert!(
            prompt.contains("`git diff origin/develop...HEAD`"),
            "{kind}: {prompt}"
        );
        assert!(!prompt.contains("{{"), "{kind}: {prompt}");
    }
}

/// A review of a branch behind main (t-506): the diff its brief names is
/// run on a branch whose main gained a config key after the branch's base.
/// The key is not in that diff; the two-end diff against main's tip, which
/// the brief used to name, shows it as removed.
#[test]
fn a_review_of_a_branch_behind_main_does_not_see_mains_later_key_as_removed() {
    let setup = Setup::new("review-merge-base");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);

    let repo = crate::testing::temp_path("review-behind-main");
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = crate::testing::command(crate::testing::git())
            .current_dir(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let commit = |file: &str, text: &str, message: &str| {
        std::fs::write(repo.join(file), text).unwrap();
        git(&["add", file]);
        git(&["commit", "--quiet", "-m", message]);
    };
    git(&["init", "--quiet", "-b", "main"]);
    commit("worker.toml", "path = \"/bin\"\n", "base");
    git(&["checkout", "--quiet", "-b", "branch"]);
    commit("feature.txt", "the branch's change\n", "branch");
    git(&["checkout", "--quiet", "main"]);
    commit(
        "worker.toml",
        "path = \"/bin\"\ntest_threads = 2\n",
        "main moves",
    );
    git(&["update-ref", "refs/remotes/origin/main", "main"]);
    git(&["checkout", "--quiet", "branch"]);

    // The tip-of-main diff reads main's key as the branch's removal.
    assert!(git(&["diff", "origin/main", "HEAD"]).contains("-test_threads = 2"));

    for kind in [JobKind::Review, JobKind::Behaviour] {
        let prompt = runner.prepare(&setup.spec(kind)).unwrap().prompt.unwrap();
        let named: Vec<&str> = prompt
            .split('`')
            .skip(1)
            .step_by(2)
            .filter(|span| span.starts_with("git diff "))
            .collect();
        assert_eq!(named.len(), 1, "{kind}: the diff the brief names: {prompt}");
        let args: Vec<&str> = named[0].split_whitespace().skip(1).collect();
        let diff = git(&args);
        assert!(diff.contains("+the branch's change"), "{kind}: {diff}");
        assert!(!diff.contains("test_threads"), "{kind}: {diff}");
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// A check's failed tests are read with the repo's `failed_test_pattern`.
#[test]
fn a_check_reads_its_failed_tests_with_the_repos_pattern() {
    let setup = Setup::new("failed-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        failed_test_pattern: Some(TestPatterns::One(
            r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string(),
        )),
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "        PASS [   0.003s] widgets store::a\n        FAIL [   0.004s] widgets store::b\n",
    )
    .unwrap();
    let (failed, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert_eq!(failed, ["store::b"]);
    assert!(running.is_empty());
}

/// A check killed at its timeout names the tests still running then, read
/// with the repo's `running_test_pattern`; one that ended on its own names
/// none, whatever its log says.
#[test]
fn a_timed_out_check_reads_its_running_tests_with_the_repos_pattern() {
    let setup = Setup::new("running-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        running_test_pattern: Some(r"^SLOW (\S+)$".to_string()),
        test_report: None,
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "test store::a ... FAILED\nSLOW store::b\ntest store::c has been running for over 60 seconds\n",
    )
    .unwrap();
    fs::write(dir.join("exit"), "exit 101").unwrap();
    let (_, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert!(running.is_empty());
    fs::write(dir.join("exit"), "timeout").unwrap();
    let (failed, running) = runner.check_named("t-3-check-1-1").unwrap();
    assert_eq!(failed, ["store::a"]);
    assert_eq!(running, ["store::b"]);
}

/// The question pass runs after every claim and usually finds nothing, so its
/// brief, as `prepare` assembles it, stays short around the ticket: under 360
/// words for a `task`, which gets the two more checks and the description
/// check again, and under 220 for a `bug` or `sweep`. The description check
/// (`docs/design/descriptions.md`, section 3) is about 90 of them. The
/// `## How to end` section, the form every author brief ends with, is counted
/// on its own: under 280 words.
#[test]
fn the_question_brief_is_short() {
    for (kind, limit) in [
        (TicketKind::Task, 360),
        (TicketKind::Bug, 220),
        (TicketKind::Sweep, 220),
    ] {
        let prompt = question_prompt(kind);
        let ticket = "Add the widget\n\nIt should hold three items.";
        assert!(prompt.contains(ticket), "{prompt}");
        let prompt = prompt.replace(ticket, "");
        let (body, end) = prompt
            .split_once("## How to end")
            .expect("the question brief ends through the tool");
        let words = body.split_whitespace().count();
        assert!(words < limit, "{kind:?}: {words} words");
        let words = end.split_whitespace().count();
        assert!(words < 280, "{kind:?}: how to end: {words} words");
    }
}

/// Only a `task` ticket's question brief asks for the two more checks.
#[test]
fn only_a_task_question_brief_holds_the_two_more_checks() {
    let section =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/questions-task.md"))
            .unwrap();
    assert!(question_prompt(TicketKind::Task).contains(section.trim_end()));
    for kind in [TicketKind::Bug, TicketKind::Sweep] {
        assert!(
            !question_prompt(kind).contains("Two more checks"),
            "{kind:?}"
        );
    }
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

/// t-553: a merge repair runs fmt and clippy and the tests of the files the
/// conflict touched, not the whole suite, and leaves main's own failures to
/// main.
#[test]
fn the_merge_brief_runs_the_check_and_the_touched_files_tests() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/merge.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "Run the repo's check (fmt and clippy) and the tests for the files the conflict touched, through `yard slot run --`. A failure in code identical to main's is main's, not yours: name it in `traps` and finish."
    ));
    assert!(!brief.contains("until it passes"));
    assert!(!brief.contains("committed and the check passes."));
    assert!(brief.contains(
        "the check (fmt and clippy) and the tests for the files the conflict touched pass, or fail only in code identical to main's, named in `traps`."
    ));
}

/// t-553: `reproduce.local` means reproduced on the job's own host, and
/// `ci_job` names the CI job whose environment it fails in.
#[test]
fn the_diagnose_brief_reads_local_as_reproduced_here() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/diagnose.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "`local` (`true` when the failure reproduces on the host you ran on) and `ci_job` (when `local` is `false`, the CI job in this repo's workflow files whose environment it fails in, or `null` when none does)"
    ));
    assert!(!brief.contains("local check runs"));
}

/// t-553: the reviewer reads the tests the author's `check` names against
/// the diff, and a missing or weak test for a claim is a finding.
#[test]
fn the_review_brief_checks_the_named_tests_against_the_diff() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains(
        "The author's `check` names the tests it ran: read each against the diff. A claim with no test, or with a test that would pass on broken code, is a `test_gap` finding."
    ));
}

/// A check names the checkout it runs in as its worktree, for the form check
/// of a `yard job end` it runs.
#[test]
fn the_check_is_told_its_worktree() {
    let setup = Setup::new("check-worktree");
    let mut config = setup.config();
    config.check = "pwd; echo \"$YARD_WORKTREE\"".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(Path::new(lines[1]).ends_with("worktree"), "{log}");
    // `/tmp` is a link on macOS: compare the directories, not the spellings.
    assert_eq!(
        fs::canonicalize(lines[0]).unwrap(),
        fs::canonicalize(lines[1]).unwrap(),
        "{log}"
    );
}

/// The same as `the_check_is_told_its_worktree`, with the root behind a link
/// as `/tmp` is on macOS.
#[test]
fn the_check_worktree_compares_equal_behind_a_link() {
    let base = crate::testing::temp_path("live-link-base");
    let _ = fs::remove_dir_all(&base);
    crate::testing::remove_at_exit(&base);
    fs::create_dir_all(base.join("real")).unwrap();
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
    let setup = Setup::at(base.join("link/root"));
    let mut config = setup.config();
    config.check = "pwd; echo \"$YARD_WORKTREE\"".to_string();
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert_eq!(lines[0], lines[1], "{log}");
}

/// The check gets an explicit environment: the built-in names, the names in
/// config, and its own `TMPDIR`. A variable of this process that is on
/// neither list, such as the ones cargo sets for tests, is not passed.
#[test]
fn the_check_does_not_inherit_the_runners_environment() {
    let setup = Setup::new("check-env");
    let mut config = setup.config();
    config.check = "env".to_string();
    config.check_env = vec!["CARGO_PKG_NAME".to_string()];
    let runner = LiveJobRunner::new(config);
    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let names: Vec<&str> = log
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|l| l.0)
        .collect();
    // hermetic: cargo sets it for every test process; the check must not see it.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(!names.contains(&"CARGO_MANIFEST_DIR"), "{names:?}");
    assert!(names.contains(&"CARGO_PKG_NAME"), "{names:?}");
    assert!(names.contains(&"TMPDIR"), "{names:?}");
    assert!(names.contains(&"PATH"), "{names:?}");
    let listed = ["PATH", "HOME", "USER", "LANG", "CARGO_HOME", "RUSTUP_HOME"];
    // What every git process yard starts gets (identities.md, ticket 7).
    let git = [
        "GIT_CONFIG_NOSYSTEM",
        "GIT_CONFIG_GLOBAL",
        "GIT_ALLOW_PROTOCOL",
    ];
    let shell = [
        "PWD",
        "OLDPWD",
        "SHLVL",
        "_",
        "CARGO_PKG_NAME",
        "TMPDIR",
        "YARD_WORKTREE",
        "YARD_CHECK_ID",
    ];
    for name in names {
        assert!(
            listed.contains(&name) || shell.contains(&name) || git.contains(&name),
            "{name}"
        );
    }
}

/// A check runs with a cleared environment, yet git in the lane's worktree
/// still reaches `yard credential` with the client config.
#[test]
fn a_check_reaches_the_credential_helper_with_its_config() {
    let setup = Setup::new("check-credential");
    let lane = setup.repo();
    let config = setup.root.join("yard.toml");
    let mut git = LiveGit::new(setup.root.join("clones"), setup.root.join("worktrees"));
    git.credential_config = Some(config.clone());
    crate::ports::git::Git::worktree(&git, "example/widgets", TicketId(3)).unwrap();
    // A `yard` that answers only when given a config, as the real one does.
    let yard = setup.bin("yard");
    fs::write(
        &yard,
        "#!/bin/sh\ncat >/dev/null\n[ \"$1\" = --config ] || { echo 'no config' >&2; exit 2; }\n\
         echo \"config=$2\" >&2\nprintf 'username=x-access-token\\npassword=tok\\n'\n",
    )
    .unwrap();
    fs::set_permissions(&yard, fs::Permissions::from_mode(0o755)).unwrap();

    let mut live = setup.config();
    live.check = "printf 'protocol=https\\nhost=github.com\\npath=example/widgets.git\\n\\n' \
                  | GIT_TERMINAL_PROMPT=0 git credential fill"
        .to_string();
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert!(log.contains("password=tok"), "{log}");
    assert!(
        log.contains(&format!("config={}", config.display())),
        "{log}"
    );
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

/// Finding 1: the runner dies after `delegate run` started a job and before
/// its id is recorded. A retry finds the job by its key and starts no second.
#[test]
fn a_runner_dying_before_the_job_id_is_recorded_does_not_start_a_second_job() {
    let setup = Setup::new("id-crash");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let job = setup
        .runner()
        .start(key, &setup.spec(JobKind::Build))
        .unwrap();
    // `delegate run` has begun and printed no id; the runner that started it
    // is gone.
    wait_for_file(&setup.bin("run-started"));
    assert!(!setup.root.join(format!("state/{key}/exit")).exists());

    let runner = setup.runner();
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(runner.start(key, &setup.spec(JobKind::Build)).unwrap(), job);
    second_supervisor_is_refused(&setup, key);
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);

    fs::write(setup.bin("release"), "").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// Findings 2 and 4: the runner dies after the check was spawned and before
/// anything of it was recorded. A retry starts no second check, and a new
/// runner reports the check's success from the exit file.
#[test]
fn a_check_whose_runner_died_runs_once_and_its_success_is_recovered() {
    let setup = Setup::new("check-recover");
    let mut config = setup.config();
    let (started, ready) = (setup.root.join("started"), setup.root.join("ready"));
    let release = setup.root.join("release");
    config.check = format!(
        "echo x >> {}; : > {}; while [ ! -f {} ] && [ -d {} ]; do sleep 0.01; done",
        started.display(),
        ready.display(),
        release.display(),
        setup.root.display()
    );
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config.clone())
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    wait_for_file(&ready);

    let runner = LiveJobRunner::new(config);
    assert_eq!(runner.find(key).unwrap(), Some(job.clone()));
    assert_eq!(runner.start(key, &setup.spec(JobKind::Check)).unwrap(), job);
    second_supervisor_is_refused(&setup, key);
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
    assert!(setup.root.join("tmp").join(key).exists());

    fs::write(&release, "").unwrap();
    let runner = setup.runner();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "0");
    assert_eq!(fs::read_to_string(&started).unwrap(), "x\n");
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Finding 3: with no runner waiting, the supervisor still kills a check
/// that outlasts its timeout and removes its temp dir.
#[test]
fn a_check_times_out_and_its_temp_dir_goes_with_no_runner_waiting() {
    let setup = Setup::new("check-timeout-alone");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_timeout = Duration::from_millis(200);
    let key = "t-3-check-1-1";
    let job = LiveJobRunner::new(config)
        .start(key, &setup.spec(JobKind::Check))
        .unwrap();
    // The runner is gone at once; nothing waits on the job.
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);
    assert_eq!(fs::read_to_string(&exit).unwrap(), "timeout");
    assert!(!setup.root.join("tmp").join(key).exists());
    let runner = setup.runner();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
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

/// `wait_gone` blocks while the process runs and returns once it ends.
#[test]
fn wait_gone_returns_only_once_the_process_has_ended() {
    let mut child = crate::testing::command("/bin/sh")
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(!super::wait_gone(pid, Duration::from_millis(50)).unwrap());

    drop(child.stdin.take());
    assert!(super::wait_gone(pid, wait::bound()).unwrap());
    child.wait().unwrap();
    assert!(super::wait_gone(pid, wait::bound()).unwrap());
}

/// A supervisor killed before it recorded an exit leaves a failed job, and
/// `delegate run`, which it started, does not outlive the recovery.
#[test]
fn a_job_whose_supervisor_died_without_an_exit_is_lost() {
    let setup = Setup::new("supervisor-killed");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let run = fs::read_to_string(setup.bin("run-started")).unwrap();
    kill_supervisor(&setup, key);
    assert!(running(&run));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert!(!running(&run));
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "lost");
    assert_eq!(runner.start(key, &setup.spec(JobKind::Build)).unwrap(), job);
    assert_eq!(setup.runs(), 1);
    // D-883-1: its result says it was lost, so yardd counts no failure.
    assert!(runner.recorded_lost(&job));
}

/// D-883-1: a job with no `exit` file whose supervisor still runs has not
/// finished: the wait gives nothing yet and `find` still gives its handle,
/// so yardd's pass waits and does not take it as lost.
#[test]
fn a_job_with_no_exit_while_its_supervisor_runs_is_not_finished() {
    let setup = Setup::new("no-exit-running");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    assert!(!setup.job_dir(key).join("exit").exists());
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
    assert_eq!(runner.find(key).unwrap(), Some(job));
    runner.stop(key).unwrap();
}

/// t-456: a job whose supervisor died before it wrote `record.json` takes
/// its usage from the usage lines of its session log, priced at its model,
/// and is recorded under its order's harness. That each runner writes such
/// lines from its recorded stream is `tests/job_cost.rs`.
#[test]
fn a_lost_job_takes_its_usage_from_its_session_log() {
    let name = "claude";
    let setup = Setup::new("lost-usage");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    // The order as yardd would write it for a priced model on `name`.
    let dir = setup.job_dir(key);
    let mut order: Order =
        serde_json::from_str(&fs::read_to_string(dir.join(ORDER)).unwrap()).unwrap();
    let picked = order.harness.as_mut().unwrap();
    picked.name = name.to_string();
    picked.model = "claude-sonnet-5-5".to_string();
    fs::write(dir.join(ORDER), serde_json::to_string(&order).unwrap()).unwrap();
    let line = |input, output| {
        serde_json::json!({"kind": "usage", "at": 1, "input": input, "output": output,
            "cache_read": 1_000_000, "cache_write": 0})
        .to_string()
    };
    fs::write(
        dir.join(builtin::EVENTS),
        format!("{}\n{}\n", line(400_000, 50_000), line(600_000, 50_000)),
    )
    .unwrap();

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(1_100_000), "{name}");
    let usage = result.usage;
    assert_eq!(usage.harness.as_deref(), Some(name));
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens
        ),
        (Some(1_000_000), Some(100_000), Some(2_000_000))
    );
    // $2 input, $1 output, $0.40 cache reads, per million at Sonnet's price.
    assert_eq!(usage.cost_usd, Some(3.4), "{name}");
    assert_eq!(usage.cost_source(), "estimated");
}

/// t-456: a job that reported no usage has no cost, says so, and still
/// names the runner its order picked.
#[test]
fn a_lost_job_with_no_usage_names_its_runner_and_no_cost() {
    let setup = Setup::new("lost-no-usage");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let _ = fs::remove_file(setup.job_dir(key).join(builtin::EVENTS));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let usage = runner.result(&job).unwrap().usage;
    assert_eq!(usage.harness.as_deref(), Some("claude"));
    assert_eq!(usage.cost_usd, None);
    assert_eq!(usage.cost_source(), "none");
}

/// A model job's supervisor killed before it removed the token file: while
/// the file cannot be removed the job is not recorded ended and is not an
/// error either, only still running; a wait already blocked on it retries
/// the removal by itself, and once it works the job is `lost` and the file
/// is gone.
#[test]
fn a_lost_job_whose_token_file_cannot_be_removed_is_not_recorded_ended() {
    let setup = Setup::new("lost-token-held");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(300)).unwrap(),
        None
    );
    assert!(!dir.join("exit").exists());

    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| runner.wait(&job));
        let failed = super::builtin::failed_removals(&dir);
        wait_until("a retried removal", || {
            super::builtin::failed_removals(&dir) > failed
        });
        fs::remove_dir_all(&token).unwrap();
        fs::write(&token, "yard_lane_left").unwrap();
        assert_eq!(waiting.join().unwrap().unwrap(), JobState::Failed);
    });
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    assert!(!token.exists());
}

/// Once a supervisor is found dead, a token file that cannot be removed is
/// tried again at every poll, not once a [`super::LIVENESS`]: only the
/// probe of the supervisor is throttled.
#[test]
fn a_dead_supervisors_token_removal_is_retried_every_poll() {
    let setup = Setup::new("lost-token-polls");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();

    // No clock: the wait runs until the removal has failed `RETRIES` more
    // times, and counts its own asks of the host. A removal tried once a
    // [`super::LIVENESS`] would follow an ask each time, so its asks would
    // reach the removals; tried at every poll, only the first poll asks.
    const RETRIES: u64 = 6;
    let first = super::builtin::failed_removals(&dir);
    let (state, asks) = std::thread::scope(|scope| {
        let waiting = scope.spawn(|| {
            let before = super::ALIVE_ASKS.with(|asks| asks.get());
            let state = runner.wait(&job);
            (state, super::ALIVE_ASKS.with(|asks| asks.get()) - before)
        });
        wait_until("the removal retried", || {
            super::builtin::failed_removals(&dir) >= first + RETRIES
        });
        // Let the wait end: the removal works once the directory is gone.
        fs::remove_dir_all(&token).unwrap();
        fs::write(&token, "yard_lane_left").unwrap();
        waiting.join().unwrap()
    });
    assert_eq!(state.unwrap(), JobState::Failed);
    let tries = super::builtin::failed_removals(&dir) - first;
    assert!(
        (asks as u64) < tries,
        "{asks} liveness asks for {tries} removals"
    );
}

/// A token file the supervisor could not remove when its run ended holds
/// the job: each wait tries the removal again and reads the job as still
/// running, not as an error, and the job is taken as ended, with the end the
/// supervisor recorded, only once the file is gone.
#[test]
fn a_token_file_left_at_the_end_is_removed_on_a_later_wait_before_the_job_ends() {
    let setup = Setup::new("token-retry");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let dir = setup.root.join(format!("state/{key}"));
    let token = dir.join(super::builtin::TOKEN_FILE);
    fs::create_dir_all(token.join("held")).unwrap();
    fs::write(setup.bin("release"), "").unwrap();
    wait_for_file(&dir.join("exit"));

    for _ in 0..2 {
        let failed = super::builtin::failed_removals(&dir);
        assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);
        assert!(super::builtin::failed_removals(&dir) > failed);
    }

    fs::remove_dir_all(&token).unwrap();
    fs::write(&token, "yard_lane_left").unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(!token.exists());
}

/// Finding 2: the supervisor of a check is killed mid-check. Recovery kills
/// the check's whole process group, a background child too, before it
/// reports the job failed, and removes the temp dir.
#[test]
fn a_check_whose_supervisor_died_is_killed_before_it_is_reported_failed() {
    let setup = Setup::new("check-supervisor-killed");
    let mut config = setup.config();
    let pids = setup.root.join("pids");
    config.check = format!(
        "sleep 300 & echo \"$$ $!\" > {pids}.tmp && mv {pids}.tmp {pids}; wait",
        pids = pids.display()
    );
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    wait_for_file(&pids);
    let pids = fs::read_to_string(&pids).unwrap();
    let pids: Vec<&str> = pids.split_whitespace().collect();
    kill_supervisor(&setup, key);
    assert!(pids.iter().all(|pid| running(pid)));

    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    for pid in &pids {
        assert!(!running(pid), "{pid} still runs");
    }
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "lost");
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Round 4: the supervisor is killed right after it spawns the check, before
/// anything else about the check could be recorded. It was not started by
/// `command`, so it also takes its own session first. Recovery stops what is
/// left in that session, by the pid in `lock` alone, and reports failure.
#[cfg(debug_assertions)]
#[test]
fn a_supervisor_killed_right_after_the_spawn_leaves_nothing_running() {
    use std::os::unix::process::ExitStatusExt;

    let setup = Setup::new("killed-after-spawn");
    let key = "t-3-check-1-1";
    let dir = setup.root.join("state").join(key);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kind"), "check").unwrap();
    fs::write(dir.join("findings"), "[]").unwrap();
    let status = crate::testing::command(yard_binary())
        .args(["supervise", "--dir"])
        .arg(&dir)
        .args(["--", "/bin/sh", "-c", "sleep 300"])
        .env(super::supervise::DIE_AFTER_SPAWN, "1")
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9));

    let lock = fs::read_to_string(dir.join("lock")).unwrap();
    let sid: i32 = lock.split(' ').next().unwrap().parse().unwrap();
    let in_session = || session_members(sid).unwrap();
    assert!(!in_session().is_empty(), "the check should still run");

    let runner = setup.runner();
    let job = JobHandle(key.to_string());
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(in_session(), Vec::<i32>::new());
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "lost");
    // The result carries it, so the conductor reruns the check.
    let JobOutput::Check { exit, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check's output");
    };
    assert_eq!(exit, "lost");
}

/// Finding 3: a job dir that already exists keeps its inputs. A start with
/// another spec, here after a runner died between writing the inputs and
/// launching the supervisor, only reads them.
#[test]
fn an_existing_job_dirs_inputs_are_never_rewritten() {
    let setup = Setup::new("inputs-kept");
    setup.record("DONE", "Checked it.");
    let key = "t-3-verify-1-1";
    let runner = setup.runner();
    runner
        .write_inputs(key, &setup.spec(JobKind::Verify))
        .unwrap();
    let dir = setup.root.join("state").join(key);
    let prompt = fs::read_to_string(dir.join("prompt.md")).unwrap();

    let mut other = setup.spec(JobKind::Verify);
    other.findings[0].id = FindingId(8);
    other.brief = "Something else.".to_string();
    let job = runner.start(key, &other).unwrap();
    assert_eq!(fs::read_to_string(dir.join("findings")).unwrap(), "[7]");
    assert_eq!(fs::read_to_string(dir.join("prompt.md")).unwrap(), prompt);
    assert_eq!(fs::read_to_string(dir.join("kind")).unwrap(), "verify");
    // The job runs with the inputs first written.
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    // No temp dir is left beside the job dirs.
    let left: Vec<_> = fs::read_dir(setup.root.join("state")).unwrap().collect();
    assert_eq!(left.len(), 1);
}

/// Finding 3: a supervisor started on a job dir without its inputs refuses
/// to run, and takes no lock.
#[test]
fn a_supervisor_refuses_a_job_dir_without_its_inputs() {
    let setup = Setup::new("inputs-missing");
    let dir = setup.root.join("state/t-3-build-1-1");
    let marker = setup.root.join("ran");
    for inputs in [
        &[][..],
        &["kind", "findings"][..],
        &["kind", "prompt.md"][..],
    ] {
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for name in inputs {
            let text = if *name == "kind" { "build" } else { "[]" };
            fs::write(dir.join(name), text).unwrap();
        }
        let status = crate::testing::command(yard_binary())
            .args(["supervise", "--dir"])
            .arg(&dir)
            .args(["--", "/bin/sh", "-c"])
            .arg(format!(": > {}", marker.display()))
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(super::supervise::BROKEN), "{inputs:?}");
        assert!(!marker.exists());
        assert!(!dir.join("lock").exists());
    }
}

/// Finding 4: a check that leaves its temp dir unreadable (mode 000), the
/// dir itself and one inside it, still has it removed and still passes.
#[test]
fn a_temp_dir_the_check_locked_is_still_removed() {
    let setup = Setup::new("check-tmp-locked");
    let mut config = setup.config();
    config.check = "mkdir -p \"$TMPDIR/sub\" && : > \"$TMPDIR/sub/file\" \
        && chmod 000 \"$TMPDIR/sub\" \"$TMPDIR\""
        .to_string();
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert!(!setup.root.join("tmp").join(key).exists());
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

/// The guard unlocks on a panic, which is how a failed `wait` unwinds.
#[test]
fn a_locked_dir_is_unlocked_when_the_test_panics() {
    let setup = Setup::new("unlock-guard");
    let dir = setup.root.join("locked");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let guard = Unlock {
        command: ["chmod", "755"],
        path: dir.clone(),
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard;
        panic!("wait failed");
    }));
    assert!(result.is_err());
    let mode = fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
}

/// Finding 4: when the temp dir still cannot be removed, here because the
/// check locked the dir that holds it, the job fails and says why.
///
/// macOS's immutable flag stops root too. Elsewhere the lock is mode 555,
/// which root ignores, so as root the test skips.
#[test]
fn a_temp_dir_that_cannot_be_removed_fails_the_check() {
    let (lock, unlock) = if cfg!(target_os = "macos") {
        ("chflags uchg \"$TMPDIR/..\"", ["chflags", "nouchg"])
    } else {
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!(
                "skipped: root removes a dir under mode 555, and this platform has no lock that stops root"
            );
            return;
        }
        ("chmod 555 \"$TMPDIR/..\"", ["chmod", "755"])
    };
    let setup = Setup::new("check-tmp-stuck");
    let mut config = setup.config();
    config.check = lock.to_string();
    let key = "t-3-check-1-1";
    let tmp_root = setup.root.join("tmp");
    // Held until the end: unlocks even if `start` or `wait` fails.
    let guard = Unlock {
        command: unlock,
        path: tmp_root.clone(),
    };
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    let state = runner.wait(&job).unwrap();
    drop(guard);
    assert_eq!(state, JobState::Failed);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "cleanup");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let tmp = tmp_root.join(key);
    assert!(
        log.contains(&format!("yard: could not remove {}: ", tmp.display())),
        "{log}"
    );
}

#[test]
fn an_unknown_token_count_is_none_and_a_malformed_one_fails_the_job() {
    let cases = [
        // No usage at all, or only half of it: unknown, the job still counts.
        (
            r#"{"status":"DONE","result":{"text":"ok"}}"#,
            JobState::Succeeded,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":5}}}"#,
            JobState::Succeeded,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":5,"outputTokens":null}}}"#,
            JobState::Succeeded,
            None,
        ),
        // Present and not a whole number: the job failed.
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":"5","outputTokens":2}}}"#,
            JobState::Failed,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":-5,"outputTokens":2}}}"#,
            JobState::Failed,
            None,
        ),
        (
            r#"{"status":"DONE","result":{"text":"ok","usage":{"inputTokens":1.5,"outputTokens":2}}}"#,
            JobState::Failed,
            None,
        ),
    ];
    // Read as the runner reads the record its supervisor kept.
    for (record, state, tokens) in cases {
        let record: Value = serde_json::from_str(record).unwrap();
        assert_eq!(
            record_state(JobKind::Build, Some(&record)),
            state,
            "{record}"
        );
        assert_eq!(super::tokens(&record).ok().flatten(), tokens, "{record}");
    }
}

/// Findings 6 and 7: a `DONE` record with no string text, or no record at
/// all, is a failed job; and a failed job with valid usage keeps its token
/// count.
#[test]
fn a_record_with_no_text_or_none_at_all_fails() {
    for (record, tokens) in [
        (
            r#"{"status":"DONE","result":{"usage":{"inputTokens":3,"outputTokens":4}}}"#,
            Some(7),
        ),
        (
            r#"{"status":"DONE","result":{"text":42,"usage":{"inputTokens":3,"outputTokens":4}}}"#,
            Some(7),
        ),
    ] {
        let record: Value = serde_json::from_str(record).unwrap();
        assert_eq!(
            record_state(JobKind::Build, Some(&record)),
            JobState::Failed
        );
        assert_eq!(super::tokens(&record).ok().flatten(), tokens, "{record}");
    }
    assert_eq!(record_state(JobKind::Build, None), JobState::Failed);

    // A harness that ends with no result line leaves a failed job whose
    // log holds no text.
    let setup = Setup::new("bad-record");
    fs::write(setup.bin("claude.stdout"), "not a stream line\n").unwrap();
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
}

#[test]
fn a_failed_job_keeps_its_token_count() {
    let setup = Setup::new("failed-tokens");
    setup.record("BLOCKED", "Stuck.");
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
    assert_eq!(runner.result(&job).unwrap().tokens, Some(1200));
}

/// The family rules read the families recorded on the ticket's build and
/// fix jobs, not the config's build list now: a config changed since the
/// build neither blocks a review on another family nor lets one through on
/// the family that wrote the change.
#[test]
fn the_family_rules_are_against_the_recorded_authors() {
    let setup = Setup::new("authors");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Build, Tier::Normal), reviewer.clone());
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors = vec!["example/builder".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "example/reviewer:medium");

    let runner = LiveJobRunner::new(setup.config());
    let mut spec = setup.spec(JobKind::Verify);
    spec.authors = vec![reviewer[0].family.clone()];
    let error = runner.prepare(&spec).unwrap_err();
    assert!(
        error.to_string().contains(
            "no entry of the verify list at tier normal is usable: \
             example/reviewer:medium (family example/reviewer wrote the change)"
        ),
        "{error}"
    );

    // Every tier holds the rule: a deep verify on the builder's family is refused.
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Verify, Tier::Deep), builder.clone());
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Verify);
    (spec.tier, spec.authors) = (Tier::Deep, vec![builder[0].family.clone()]);
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen, None);
}

/// An entry of `family` named `model`.
fn entry(model: &str, family: &str) -> Model {
    Model {
        harness: None,
        model: model.to_string(),
        effort: None,
        family: family.to_string(),
        provider: format!("p-{family}"),
        quota_key: None,
    }
}

/// An entry of `family` named `model` whose `harness` is `harness`.
fn harnessed_entry(model: &str, family: &str, harness: &str) -> Model {
    Model {
        harness: Some(harness.to_string()),
        ..entry(model, family)
    }
}

/// move.md section 9: a ticket marked `not-harness:<name>` skips each entry
/// whose `harness` is that name, for every job kind, reviews and verifies
/// included, and the job starts on the entry the pick took. With every
/// entry skipped nothing is chosen, and that is no host's harness gap.
#[test]
fn a_not_harness_mark_skips_that_harnesses_entries_for_every_kind() {
    let setup = Setup::new("not-harness");
    let mut config = setup.config();
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "codex"),
    ];
    for kind in [JobKind::Build, JobKind::Review, JobKind::Verify] {
        config.models.insert((kind, Tier::Normal), list.clone());
    }
    let runner = LiveJobRunner::new(config);
    for kind in [JobKind::Build, JobKind::Review, JobKind::Verify] {
        let mut spec = setup.spec(kind);
        spec.authors.clear();
        assert_eq!(
            runner.pick(&spec).unwrap().chosen.unwrap().model,
            "example/a-1"
        );
        spec.not_harness = vec!["fiber".to_string()];
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen.unwrap().model, "example/b-1", "{kind}");
        assert_eq!(
            pick.skipped,
            [(
                "example/a-1".to_string(),
                "the ticket is marked not-harness:fiber".to_string()
            )]
        );
        assert!(!pick.harness_gap);
        assert_eq!(
            runner.prepare(&spec).unwrap().model.as_deref(),
            Some("example/b-1")
        );
        spec.not_harness = vec!["codex".to_string(), "fiber".to_string()];
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen, None);
        assert_eq!(pick.skipped.len(), 2);
        // The marks leave nothing, and the host refused none: still a gap
        // for a ticket marked for a host (D-164-1).
        assert!(pick.harness_gap);
    }
}

/// A job node's `models` names the step whose list the job walks, in place
/// of the list of its kind.
#[test]
fn a_node_that_names_a_models_list_takes_that_steps_list() {
    let setup = Setup::new("node-models");
    let mut config = setup.config();
    config.models.insert(
        (JobKind::Diagnose, Tier::Normal),
        vec![entry("example/diagnoser", "d")],
    );
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.authors.clear();
    let own = runner.pick(&spec).unwrap().chosen.unwrap().model;
    assert_eq!(own, "example/builder");
    spec.models = Some(JobKind::Diagnose);
    assert_eq!(
        runner.pick(&spec).unwrap().chosen.unwrap().model,
        "example/diagnoser"
    );
}

/// A fix whose build's family has an entry the ticket's marks pass over takes
/// the next entry of another family instead of waiting for the first.
#[test]
fn a_fix_does_not_wait_for_a_build_family_entry_the_marks_pass_over() {
    let setup = Setup::new("not-harness-fix");
    let mut config = setup.config();
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "codex"),
    ];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.authors.clear();
    spec.builder = Some("a".to_string());
    assert_eq!(
        runner.pick(&spec).unwrap().chosen.unwrap().model,
        "example/a-1"
    );
    spec.not_harness = vec!["fiber".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "example/b-1");
    assert!(!pick.harness_gap);
}

/// D-164-1: a host that refuses a harness, with the ticket's marks taking
/// the rest, can run no harness entry of the step; an entry left for
/// another reason (a family rule) is no harness gap.
#[test]
fn a_host_refusal_with_the_marks_taking_the_rest_is_a_harness_gap() {
    let setup = Setup::new("harness-gap");
    let mut config = setup.harnessed(&["claude"]);
    // `example/` is served by `claude`, which this host refuses.
    let list = vec![
        entry("example/a-1", "a"),
        harnessed_entry("other/b-1", "b", "fiber"),
    ];
    config.models.insert((JobKind::Review, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors.clear();
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "other/b-1");
    assert!(!pick.harness_gap);
    spec.not_harness = vec!["fiber".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert!(pick.harness_gap);
    // The family rule, not the harness, takes the entry left.
    spec.not_harness.clear();
    spec.authors = vec!["b".to_string()];
    let pick = runner.pick(&spec).unwrap();
    assert_eq!(pick.chosen, None);
    assert!(!pick.harness_gap);
}

/// A review skips an entry of the build's family and takes the next; the
/// pick names what it passed over and why.
#[test]
fn a_review_skips_an_entry_of_the_builds_family_and_takes_the_next() {
    let setup = Setup::new("pick-review");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b"), entry("c-1", "c")];
    config.models.insert((JobKind::Review, Tier::Normal), list);
    // The stand-in serves these models too.
    let claude = config.harness.table.get_mut("claude").unwrap();
    claude.models.extend(["a-", "b-", "c-"].map(String::from));
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Review);
    spec.authors = vec!["a".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    let chosen = pick.chosen.unwrap();
    assert_eq!(
        (chosen.model.as_str(), chosen.provider.as_str()),
        ("b-1", "p-b")
    );
    assert_eq!(
        pick.skipped,
        [("a-1".to_string(), "family a wrote the change".to_string())]
    );
    assert_eq!(runner.prepare(&spec).unwrap().model.as_deref(), Some("b-1"));
    // With no author recorded the first entry is taken.
    spec.authors.clear();
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "a-1"
    );
}

/// A fix takes the build's family when it is second on the list, and the
/// first entry when the list has none of it.
#[test]
fn a_fix_takes_the_builds_family_when_it_is_second_on_the_list() {
    let setup = Setup::new("pick-fix");
    let mut config = setup.config();
    let list = vec![entry("b-1", "b"), entry("a-1", "a")];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.builder = Some("a".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "a-1");
    assert_eq!(
        pick.skipped,
        [("b-1".to_string(), "not the build's family a".to_string())]
    );
    spec.builder = Some("z".to_string());
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "b-1"
    );
    spec.builder = None;
    assert_eq!(
        JobRunner::pick(&runner, &spec)
            .unwrap()
            .chosen
            .unwrap()
            .model,
        "b-1"
    );
}

/// F-1208, F-1212: the build's family is a preference only while the list
/// has an entry of it that may run. With every entry of it out (or already
/// tried by this job), a fix takes another family's entry that may run.
#[test]
fn a_fix_takes_another_family_when_every_entry_of_the_builds_is_out() {
    let setup = Setup::new("pick-fix-out");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    config.models.insert((JobKind::Fix, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Fix);
    spec.builder = Some("a".to_string());
    let pick = |spec: &JobSpec| {
        JobRunner::pick(&runner, spec)
            .unwrap()
            .chosen
            .map(|chosen| chosen.model)
    };
    // The build's family has room: it is taken, though it is not alone.
    assert_eq!(pick(&spec).as_deref(), Some("a-1"));
    // Its provider is out: the other family runs.
    spec.quota
        .out
        .insert("p-a".to_string(), "p-a depleted".to_string());
    assert_eq!(pick(&spec).as_deref(), Some("b-1"));
    // The same when its entry failed on a limit in this pass, whatever the
    // reading says.
    spec.quota.out.clear();
    spec.quota.tried.insert("a-1".to_string());
    assert_eq!(pick(&spec).as_deref(), Some("b-1"));
    // Both out: no entry, and each says why.
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let none = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(none.chosen, None);
    assert_eq!(
        none.skipped,
        [
            (
                "a-1".to_string(),
                "a-1 hit its limit on this job".to_string()
            ),
            ("b-1".to_string(), "p-b depleted".to_string()),
        ]
    );
}

/// F-1209, F-1213: an entry this job already hit a limit on is not taken
/// again, though its reading no longer says it is out.
#[test]
fn a_quota_retry_never_takes_an_entry_it_has_tried() {
    let setup = Setup::new("pick-tried");
    let mut config = setup.config();
    let list = vec![entry("a-1", "a"), entry("b-1", "b")];
    config.models.insert((JobKind::Build, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.tried.insert("a-1".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "b-1");
    spec.quota.tried.insert("b-1".to_string());
    assert_eq!(JobRunner::pick(&runner, &spec).unwrap().chosen, None);
}

/// F-1240, F-1243: the retry of a job that never reached a model stays on
/// the entry that job ran on, though its provider has since been marked
/// out and an entry before it has come back; an entry the ticket's marks
/// pass over is not kept.
#[test]
fn a_retry_that_never_reached_a_model_stays_on_its_entry() {
    let setup = Setup::new("pick-same");
    let mut config = setup.config();
    let mut marked = entry("a-1", "a");
    marked.harness = Some("claude".to_string());
    let list = vec![entry("a-0", "a"), marked, entry("b-1", "b")];
    config.models.insert((JobKind::Build, Tier::Normal), list);
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Build);
    spec.quota.same = Some("b-1".to_string());
    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted".to_string());
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "b-1");
    // Its own rules still apply: a mark set since moves it along.
    spec.quota.same = Some("a-1".to_string());
    spec.not_harness = vec!["claude".to_string()];
    let pick = JobRunner::pick(&runner, &spec).unwrap();
    assert_eq!(pick.chosen.unwrap().model, "a-0");
}

/// A review or verify job never runs on the family that writes the change.
#[test]
fn a_review_on_the_builder_family_does_not_start() {
    let setup = Setup::new("family");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Behaviour, Tier::Normal), builder);
    let runner = LiveJobRunner::new(config);
    let error = runner
        .start("t-3-behaviour-1-1", &setup.spec(JobKind::Behaviour))
        .unwrap_err();
    assert!(error.to_string().contains("wrote the change"), "{error}");
    assert!(!setup.root.join("state/t-3-behaviour-1-1").exists());
}

#[test]
fn stopping_a_running_check_kills_it_and_records_it_stopped() {
    let setup = Setup::new("stop-check");
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert_eq!(runner.wait_for(&job, Duration::ZERO).unwrap(), None);

    runner.stop(key).unwrap();

    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "stopped");
    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!setup.root.join("tmp").join(key).exists());
    // Stopping again, or a job never started, changes nothing.
    runner.stop(key).unwrap();
    runner.stop("t-3-check-1-2").unwrap();
}

/// Round 3 finding 1: a pass crashed after it started the supervisor and
/// before the supervisor locked. A stop of that job takes the lock itself,
/// so the late supervisor exits LOCKED and never runs the command.
#[test]
fn stopping_a_job_no_supervisor_has_locked_keeps_a_late_one_from_running_it() {
    let setup = Setup::new("stop-unlocked");
    let key = "t-3-check-1-1";
    let runner = setup.runner();
    runner
        .write_inputs(key, &setup.spec(JobKind::Check))
        .unwrap();
    let dir = setup.root.join("state").join(key);
    assert!(!dir.join("lock").exists());

    runner.stop(key).unwrap();

    second_supervisor_is_refused(&setup, key);
    assert_eq!(fs::read_to_string(dir.join("exit")).unwrap(), "stopped");
    let job = runner.find(key).unwrap().unwrap();
    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    // Stopping again reads the stopped lock as no supervisor.
    runner.stop(key).unwrap();
}

/// Seen on a real run: a reviewer with findings ends on `DONE_WITH_CONCERNS`,
/// and `delegate` records that as the job's status.
#[test]
fn a_review_that_ends_with_concerns_succeeded() {
    let setup = Setup::new("review-concerns");
    let runner = setup.runner();
    let text = "Found a.rs:1: wrong.\n";
    setup.record("DONE_WITH_CONCERNS", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    for status in ["BLOCKED", "NEEDS_CONTEXT", "ERROR"] {
        let record = serde_json::json!({ "status": status, "result": { "text": text } });
        assert_eq!(
            record_state(JobKind::Review, Some(&record)),
            JobState::Failed,
            "{status}"
        );
    }
}

#[test]
fn a_failed_check_reruns_its_failing_tests_on_the_base_tip_and_names_those_failing_there() {
    let setup = Setup::new("check-base");
    let lane = setup.repo();
    let tip = setup.advance_main();
    // The branch holds main's head: only then is the base run made.
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"args: $*\"\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n\
         echo \"base at $(git rev-parse HEAD)\"\n\
         echo 'test widgets::b ... FAILED'\n\
         else\n\
         echo 'test widgets::a ... FAILED'\n\
         echo 'test widgets::b ... FAILED'\n\
         fi\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    // From its launch until the wait that starts its base run ends, the
    // check says on disk that its tools are still wanted.
    let wait_file = setup.root.join(format!("state/{key}")).join(BASE_WAIT);
    assert!(wait_file.exists());
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!wait_file.exists(), "the wait ended and its file is left");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );

    // The base run took the tests as `--exact` names, on origin/main's tip.
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(
        log.contains("args: -- --exact widgets::a widgets::b"),
        "{log}"
    );
    assert!(log.contains(&format!("base at {tip}")), "{log}");
    // Its worktree is gone, and so is its entry in the clone.
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    let worktrees = run_git(&clone, &["worktree", "list"]);
    assert!(!worktrees.contains("checkout"), "{worktrees}");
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

#[test]
fn a_failed_test_that_passes_its_rerun_passes_the_check_and_is_named_flaky() {
    let setup = Setup::new("check-rerun-pass");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a", "widgets::b"], &[]);
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    let log = rerun_log(&setup, key);
    assert!(
        log.contains("args: -- --exact widgets::a widgets::b"),
        "{log}"
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

#[test]
fn a_test_that_fails_its_rerun_too_goes_on_alone_to_the_base_run() {
    let setup = Setup::new("check-rerun-again");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = flaky_check(&setup, &["widgets::a", "widgets::b"], &["widgets::b"]);
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check {
        failed,
        flaky,
        exit,
        ..
    } = runner.result(&job).unwrap().output
    else {
        panic!("expected a check");
    };
    assert_eq!(failed, ["widgets::b"]);
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(exit, "exit 101");
    let base = setup.root.join(format!("state/{key}-base/stdout"));
    let log = fs::read_to_string(base).unwrap();
    assert!(log.contains("args: -- --exact widgets::b\n"), "{log}");
}

#[test]
fn a_check_rerun_whole_that_passes_names_no_test_flaky() {
    // One check names its failed test; the other names none. Neither reran
    // the test by name, so neither has one to call flaky: the conductor
    // records the check itself (D-424-2).
    for script in ["echo 'test widgets::a ... FAILED'; exit 101", "exit 101"] {
        let setup = Setup::new("check-rerun-whole");
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            &format!("echo \"args: $*\"\nif [ ! -e .ran ]; then touch .ran; {script}; fi\n"),
        );
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Succeeded),
            "{script}"
        );
        let JobOutput::Check {
            failed,
            flaky,
            exit,
            ..
        } = runner.result(&job).unwrap().output
        else {
            panic!("expected a check");
        };
        assert!(failed.is_empty() && flaky.is_empty(), "{script}");
        assert_eq!(exit, "exit 101");
        assert!(rerun_log(&setup, key).contains("args: \n"), "{script}");
    }
}

/// A rerun by name that passes without running a failed test (a
/// `check_tests` that matches none of it, as one for another directory of
/// the repo does) does not show it passing: it stays failed and the check
/// fails, and only the test the rerun shows passing is flaky (t-864).
#[test]
fn a_rerun_that_passes_without_running_a_failed_test_leaves_it_failed() {
    let setup = Setup::new("check-rerun-none");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101\n",
    );
    config.check_tests = Some(setup.script(
        "check_tests.sh",
        "echo 'running 1 test'; echo 'test widgets::a ... ok'; echo 'running 0 tests'\n",
    ));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(failed, ["widgets::b"]);
}

/// A repo whose runner prints no libtest line (its own `failed_test_pattern`:
/// nextest's `FAIL`, the console's `app.test.js: FAIL <name>`) has no `ok`
/// line to look for: a rerun by name that exits 0 makes each such failure
/// flaky, while a libtest failure beside them that the rerun never ran stays
/// failed (t-864).
#[test]
fn a_rerun_that_passes_makes_a_failure_of_another_runner_flaky() {
    let setup = Setup::new("check-rerun-other-runner");
    let lane = setup.repo();
    let mut config = setup.config();
    config.failed_test_pattern = Some(TestPatterns::Many(vec![
        r"^test (\S+) \.\.\. FAILED$".to_string(),
        r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string(),
        r"^app\.test\.js: FAIL (.+)$".to_string(),
    ]));
    config.check = setup.script(
        "check.sh",
        "echo 'test widgets::a ... FAILED'; echo '        FAIL [   0.004s] widgets store::b'; \
         echo 'app.test.js: FAIL drawing the card'; exit 101\n",
    );
    config.check_tests = Some(setup.script(
        "check_tests.sh",
        "echo 'running 0 tests'; echo '        PASS [   0.004s] widgets store::b'\n",
    ));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(flaky, ["store::b", "drawing the card"]);
    assert_eq!(failed, ["widgets::a"]);
}

/// A whole rerun that fails names flaky only the first run's failed tests
/// its log shows passing: one it never reached, because an earlier command
/// failed first, may still fail.
#[test]
fn a_rerun_that_fails_early_leaves_the_tests_it_never_ran_failed() {
    let setup = Setup::new("check-rerun-early");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... ok'\n\
         echo 'test widgets::c ... FAILED'; exit 101\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert_eq!(flaky, ["widgets::a"]);
    assert_eq!(failed, ["widgets::b", "widgets::c"]);
}

/// A rerun that fails a test the first run did not name leaves it failed
/// beside the first run's own: the base run and the repair deal with both.
#[test]
fn a_rerun_that_fails_a_new_test_besides_the_old_one_names_both() {
    let setup = Setup::new("check-rerun-new");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; exit 101; fi\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::a", "widgets::b"]);
}

/// A rerun that stops at an earlier failing command, whose log only names
/// the first run's failed tests in its error text, shows none of them
/// passing: none is a flake, and all stay in the failed list.
#[test]
fn a_rerun_that_names_a_test_without_a_pass_line_shows_no_flake() {
    let setup = Setup::new("check-rerun-named");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::a ... FAILED'; echo 'test widgets::b ... FAILED'; exit 101; fi\n\
         echo 'lint: skipped widgets::a and widgets::b'; exit 1\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::a", "widgets::b"]);
}

/// A test whose name only begins or ends another test's name in the rerun's
/// log is not shown to have passed.
#[test]
fn a_rerun_log_naming_a_longer_test_does_not_show_a_shorter_one_ran() {
    let setup = Setup::new("check-rerun-prefix");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ ! -e .ran ]; then touch .ran\n\
         echo 'test widgets::b ... FAILED'; echo 'test widgets::bc ... FAILED'; exit 101; fi\n\
         echo 'test widgets::bc ... FAILED'; exit 101\n",
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(flaky.is_empty(), "{flaky:?}");
    assert_eq!(failed, ["widgets::b", "widgets::bc"]);
}

/// A check whose first run and rerun both fail with no test named fails as
/// it did, with its whole rerun on disk.
#[test]
fn a_check_that_fails_its_whole_rerun_too_fails() {
    let setup = Setup::new("check-rerun-whole-fails");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "echo ran; exit 101".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(rerun_log(&setup, key).contains("ran"));
    let JobOutput::Check { failed, flaky, .. } = runner.result(&job).unwrap().output else {
        panic!("expected a check");
    };
    assert!(failed.is_empty() && flaky.is_empty());
}

/// A branch behind main's head is stale (D-241-1): the conductor merges main
/// in and checks again before any base verdict, so the failed check makes no
/// base run and no checkout, and `check_tests` never runs.
#[test]
fn a_failed_check_on_a_branch_behind_main_makes_no_base_run() {
    let setup = Setup::new("check-base-stale");
    let lane = setup.repo();
    setup.advance_main();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"ran in $(git rev-parse --abbrev-ref HEAD)\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(format!("{} -- --exact", config.check));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
    let clone = setup.root.join("clones/example/widgets");
    let worktrees = run_git(&clone, &["worktree", "list"]);
    assert!(!worktrees.contains("checkout"), "{worktrees}");
}

#[test]
fn a_failed_check_that_names_no_test_reports_none_and_runs_no_base() {
    let setup = Setup::new("check-build-error");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "echo 'error[E0425]: cannot find value'; exit 101".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

#[test]
fn a_base_run_is_killed_at_the_base_timeout_and_names_nothing_failing_there() {
    let setup = Setup::new("check-base-timeout");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.base_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!base.join("checkout").exists());
}

#[test]
fn a_base_run_gets_the_base_timeout_not_the_check_timeout() {
    let setup = Setup::new("check-base-longer");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 3; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_timeout = Duration::from_secs(1);
    config.base_timeout = Duration::from_secs(30);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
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

#[test]
fn a_check_launched_from_an_order_is_killed_at_the_orders_check_timeout() {
    let (setup, key, output) =
        run_check_under_order_timeouts("order-check-timeout", "sleep 30 & wait\n", 1_000, 30_000);
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    assert!(matches!(output, JobOutput::Check { .. }));
}

#[test]
fn a_base_run_from_an_order_is_killed_at_the_orders_base_timeout() {
    let (setup, key, output) = run_check_under_order_timeouts(
        "order-base-timeout",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
        30_000,
        1_000,
    );
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            test_report: None,
        }
    );
}

#[test]
fn an_order_carries_its_repos_timeouts_to_the_runner() {
    let setup = Setup::new("order-timeouts");
    let order = CheckOrder {
        builds: Some(5),
        build_threads: None,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "develop".to_string(),
        check_timeout_ms: 5_400_000,
        check_env: Vec::new(),
        base_timeout_ms: Some(600_000),
        failed_test_pattern: None,
        cache_max_gb: None,
        running_test_pattern: None,
        test_report: None,
    };
    let runner = LiveJobRunner::new(setup.config().with_check(&order));
    assert_eq!(runner.check_order(), order);
    // An older order without a base timeout takes the check's.
    let older = CheckOrder {
        base_timeout_ms: None,
        ..order
    };
    let runner = LiveJobRunner::new(setup.config().with_check(&older));
    assert_eq!(runner.check_order().base_timeout_ms, Some(5_400_000));
}

#[test]
fn stopping_a_check_during_its_base_run_stops_that_run_and_removes_its_worktree() {
    let setup = Setup::new("check-base-stop");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    // The check fails and its base run starts, and runs on.
    let base = setup.root.join(format!("state/{key}-base"));
    wait_until("the base run to start", || {
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
        base.join("lock").exists()
    });

    runner.stop(key).unwrap();
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
}

#[test]
fn a_check_with_a_separator_in_an_earlier_command_reruns_its_failing_tests_on_the_base() {
    let setup = Setup::new("check-base-chained");
    let lane = setup.repo();
    let tip = setup.advance_main();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let mut config = setup.config();
    let script = setup.script(
        "check.sh",
        "echo \"args: $*\"\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then\n\
         echo \"base at $(git rev-parse HEAD)\"\n\
         fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    // An earlier command with its own `--`, as `cargo fmt -- --check && cargo test`.
    config.check = format!("echo 'fmt -- --check' && {script} -- --nocapture");
    config.check_tests = Some(format!("{script} -- --exact"));
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    // The base run gets the names after check_tests' own arguments, on the tip.
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(log.contains("args: -- --exact widgets::a"), "{log}");
    assert!(log.contains(&format!("base at {tip}")), "{log}");
}

#[test]
fn a_failed_check_with_no_check_tests_makes_no_base_run_and_names_none_failing_there() {
    let setup = Setup::new("check-no-tests");
    let lane = setup.repo();
    let mut config = setup.config();
    let script = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check = format!("echo 'fmt -- --check' && {script} -- --nocapture");
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
}

/// A restart after `check_tests` was unset finds a base run the old config
/// started. It is stopped and its checkout removed, not left running.
#[test]
fn a_base_run_left_running_when_check_tests_is_unset_is_stopped_on_wait() {
    let setup = Setup::new("check-base-unset");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then sleep 30 & wait; fi\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config.clone());
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let base = setup.root.join(format!("state/{key}-base"));
    wait_until("the base run to start", || {
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
        base.join("lock").exists()
    });

    // The restarted runner has `check_tests` unset.
    config.check_tests = None;
    let restarted = LiveJobRunner::new(config);
    assert_eq!(
        restarted.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
}

/// A check killed at its timeout runs its failed tests and the ones still
/// running at the kill on the base (contracts.md): a pass there leaves both
/// the branch's.
#[test]
fn a_timed_out_check_runs_its_failed_and_still_running_tests_on_the_base() {
    let setup = Setup::new("check-timeout-base");
    let lane = setup.repo();
    let mut config = setup.config();
    let names = setup.root.join("base-names");
    config.check = setup.script(
        "check.sh",
        &format!(
            "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then echo \"$@\" > {}; exit 0; fi\n\
             echo 'test widgets::a ... FAILED'\n\
             echo 'test widgets::b has been running for over 60 seconds'\n\
             sleep 30 & wait\n",
            names.display()
        ),
    );
    config.check_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "timeout");
    assert_eq!(
        fs::read_to_string(&names).unwrap().trim(),
        "widgets::a widgets::b"
    );
    assert!(!setup.root.join(format!("state/{key}-rerun")).exists());
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "timeout".to_string(),
            flaky: Vec::new(),
            running: vec!["widgets::b".to_string()],
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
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

/// A base run killed at its own timeout fails the tests it names as still
/// running there: they are the tests failing on main.
#[test]
fn a_base_run_killed_at_its_timeout_fails_the_tests_still_running_there() {
    let setup = Setup::new("check-timeout-base-hangs");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        ("", "timeout"),
        (
            "test widgets::b has been running for over 60 seconds\n",
            "timeout",
        ),
    );
    assert_eq!(
        result_of_ended_check(&setup, key),
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "timeout".to_string(),
            running: Vec::new(),
            base_timed_out: true,
            token_lost: false,
            flaky: Vec::new(),
            test_report: None,
        }
    );
}

/// The tests a base run killed at its timeout names are the base's whether
/// or not the branch's log named them: one the branch's log lacks is kept.
#[test]
fn a_base_run_killed_at_its_timeout_keeps_the_tests_it_names_the_branch_did_not() {
    let setup = Setup::new("check-timeout-base-other");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        (
            "test widgets::a ... FAILED\n\
             test widgets::b has been running for over 60 seconds\n",
            "timeout",
        ),
        (
            "test widgets::a ... FAILED\n\
             test widgets::c has been running for over 60 seconds\n",
            "timeout",
        ),
    );
    assert_eq!(
        result_of_ended_check(&setup, key),
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string(), "widgets::c".to_string()],
            exit: "timeout".to_string(),
            running: vec!["widgets::b".to_string()],
            base_timed_out: true,
            token_lost: false,
            flaky: Vec::new(),
            test_report: None,
        }
    );
}

/// A test that warned it had run over 60 seconds and then finished is not
/// still running at the kill.
#[test]
fn a_test_that_warned_and_then_finished_is_not_listed_as_running() {
    let setup = Setup::new("check-timeout-finished");
    let key = "t-3-check-1-1";
    ended_check(
        &setup,
        key,
        (
            "test widgets::a has been running for over 60 seconds\n\
             test widgets::b has been running for over 60 seconds\n\
             test widgets::a ... ok\n",
            "timeout",
        ),
        ("", "exit 0"),
    );
    let JobOutput::Check { running, .. } = result_of_ended_check(&setup, key) else {
        panic!("expected a check");
    };
    assert_eq!(running, ["widgets::b"]);
}

/// The base run's start waits on the clone lock, which the test holds. The
/// call that finds the failure returns at once, and the start finishes on
/// the next call after the lock is released.
#[test]
fn a_base_run_that_waits_on_the_clone_lock_does_not_hold_the_wait_past_its_timeout() {
    let setup = Setup::new("check-base-lease");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check_tests = Some(config.check.clone());
    let reader = LiveJobRunner::new(config.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);

    // The clone lock `lock_clone` takes: `.yard-locks` under the clones root.
    let lock_path = setup.root.join("clones/.yard-locks/example/widgets");
    fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.lock().unwrap();

    // The first call runs on its own thread, so a call that blocks fails the
    // test rather than hanging it.
    let (answers, first) = mpsc::channel();
    let (done_tx, last) = mpsc::channel();
    let waiter = thread::spawn(move || {
        answers.send(runner.wait_for(&job, Duration::ZERO)).unwrap();
        done_tx.send(runner.wait(&job)).unwrap();
    });
    let first = first.recv_timeout(wait::bound());
    drop(held);
    assert_eq!(
        first
            .expect("the wait blocked on the base's clone lock")
            .unwrap(),
        None
    );
    assert_eq!(
        last.recv_timeout(wait::bound())
            .expect("the base run never ended")
            .unwrap(),
        JobState::Failed
    );
    waiter.join().unwrap();

    assert_eq!(
        reader.result(&JobHandle(key.to_string())).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    );
}

/// A stop that comes before a base run's start claims the run: the start
/// that follows leaves no checkout and runs nothing.
#[test]
fn a_base_run_started_after_its_check_was_stopped_never_runs() {
    let setup = Setup::new("check-base-stop-first");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    runner.start(key, &spec).unwrap();

    runner.stop(key).unwrap();
    runner
        .start_base(key, &base_key(key), &["widgets::a".to_string()])
        .unwrap();

    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("lock")).unwrap(), STOPPED);
    assert!(!base.join("stdout").exists());
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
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

/// The stop of a check is made on a runner of its own, not the one whose wait
/// began the base run's start: it must still wait for that start, which may
/// be changing the slot's checkout, before the slot is freed.
#[test]
fn a_stop_on_another_runner_waits_for_the_base_start_the_first_began() {
    let setup = Setup::new("check-base-stop-other-runner");
    let started = LiveJobRunner::new(setup.config());
    let stopper = LiveJobRunner::new(setup.config());
    let base = base_key("t-3-check-1-1");
    // A start in progress, as the first runner's wait registered it.
    let running = Arc::new(super::Setup::default());
    super::SETUPS
        .lock()
        .unwrap()
        .insert(started.dir(&base), running.clone());
    let (returned, stopped) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        stopper.await_base_start(&base);
        returned.send(()).unwrap();
    });
    // The waiter says it has reached the wait; until then nothing is known.
    wait_until_waited(&running);
    // The start is still going: the stop has not returned.
    assert!(
        stopped.try_recv().is_err(),
        "the stop returned while the base start ran"
    );
    running.finish(Ok(()));
    stopped.recv().unwrap();
    waiter.join().unwrap();
}

/// The stop of a check waits for the start of its rerun that is readying the
/// slot's checkout, as it does for the base run's: the slot is freed only
/// once that start has ended.
#[test]
fn a_stop_waits_for_a_rerun_start_that_is_readying_the_slots_checkout() {
    let setup = Setup::new("check-rerun-stop-waits");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    runner.start(key, &spec).unwrap();
    let rerun_dir = runner.dir(&rerun_key(key));
    // A rerun start in progress, as `start_rerun` registers it.
    let running = Arc::new(super::Setup::default());
    super::SETUPS
        .lock()
        .unwrap()
        .insert(rerun_dir, running.clone());
    let (returned, stopped) = mpsc::channel();
    let stopper = std::thread::spawn(move || {
        runner.stop(key).unwrap();
        returned.send(()).unwrap();
    });
    wait_until_waited(&running);
    assert!(
        stopped.try_recv().is_err(),
        "the stop returned while the rerun start ran"
    );
    running.finish(Ok(()));
    stopped.recv().unwrap();
    stopper.join().unwrap();
}

/// Two starts of one rerun overlap (the worker's watcher and a result request
/// both wait on the check). The first to end must not finish the entry: the
/// stop waits until the other, which may still be resetting the checkout, has
/// ended too.
#[test]
fn a_stop_waits_for_every_overlapping_rerun_start_not_the_last_registered() {
    let setup = Setup::new("check-rerun-overlap");
    let stopper = LiveJobRunner::new(setup.config());
    let rerun = rerun_key("t-3-check-1-1");
    let dir = stopper.dir(&rerun);
    let first = super::RerunStart::register(dir.clone());
    let second = super::RerunStart::register(dir.clone());
    let entry = super::SETUPS.lock().unwrap().get(&dir).cloned().unwrap();
    let (returned, stopped) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        stopper.await_base_start(&rerun);
        returned.send(()).unwrap();
    });
    wait_until_waited(&entry);
    // The later start ends first, as when it sees the tombstone.
    drop(second);
    assert!(
        !entry.state.lock().unwrap().finished,
        "the entry finished while the first start was still running"
    );
    assert!(stopped.try_recv().is_err());
    drop(first);
    stopped.recv().unwrap();
    waiter.join().unwrap();
    assert!(!super::SETUPS.lock().unwrap().contains_key(&dir));
}

/// A rerun that blocks on the clone's lock while it readies the slot's
/// checkout is registered as a start for that long, so the stop of its check
/// can wait for it; it is dropped from the registry once the start ends.
#[test]
fn a_rerun_is_registered_as_a_start_while_it_readies_the_slots_checkout() {
    let setup = Setup::new("check-rerun-registered");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "mkdir -p \"$CARGO_TARGET_DIR\"\n\
         if [ ! -e \"$CARGO_TARGET_DIR/ran\" ]; then\n\
         touch \"$CARGO_TARGET_DIR/ran\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n\
         fi\n\
         echo 'test widgets::a ... ok'\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head)),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let rerun_dir = runner.dir(&rerun_key(key));
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    // Held, so the rerun cannot get past readying the checkout.
    let lock_path = setup.root.join("clones/.yard-locks/example/widgets");
    fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    let held = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.lock().unwrap();
    let waiter = thread::spawn(move || runner.wait(&job));
    let deadline = Instant::now() + wait::bound();
    while !super::SETUPS.lock().unwrap().contains_key(&rerun_dir) {
        assert!(
            Instant::now() < deadline,
            "the rerun start was never registered"
        );
        thread::sleep(Duration::from_millis(10));
    }
    drop(held);
    assert_eq!(waiter.join().unwrap().unwrap(), JobState::Succeeded);
    assert!(!super::SETUPS.lock().unwrap().contains_key(&rerun_dir));
}

/// A base run whose checkout exists but whose supervisor has not locked
/// yet: the stop of its check takes the run, and the supervisor that
/// arrives late is refused and runs nothing.
#[test]
fn a_late_supervisor_for_a_base_run_stopped_after_its_checkout_is_made_runs_nothing() {
    let setup = Setup::new("check-base-stop-late");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = "sleep 30 & wait".to_string();
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane.clone(),
        ..setup.spec(JobKind::Check)
    };
    runner.start(key, &spec).unwrap();
    let base = base_key(key);
    let dir = setup.root.join("state").join(&base);
    let checkout = dir.join("checkout");
    runner.write_base_inputs(&base).unwrap();
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, "refs/remotes/origin/main")
        .unwrap();

    runner.stop(key).unwrap();
    let shell = ["-c".to_string(), "true".to_string()];
    let late = runner
        .base_command(&base, &dir, &checkout, &shell, &runner.check_order())
        .unwrap();
    runner.spawn_supervisor(&dir, late).unwrap();

    assert_eq!(fs::read_to_string(dir.join("lock")).unwrap(), STOPPED);
    assert!(!dir.join("stdout").exists());
    assert!(!checkout.exists());
}

/// A failed start can leave a job dir with no lock. When the ticket's tier has
/// changed by the retry, the cross-family check runs at the tier the job now
/// launches at, not skipped for the dir that already exists.
#[test]
fn a_left_behind_job_dir_is_checked_at_the_tier_it_launches_at() {
    let setup = Setup::new("left-behind");
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Review, Tier::Deep), builder);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-review-1-1";
    // The inputs of the first start, which failed before it took the lock.
    runner
        .write_inputs(key, &setup.spec(JobKind::Review))
        .unwrap();
    assert!(runner.find(key).unwrap().is_none());

    let deep = JobSpec {
        models: None,
        head: None,
        token: None,
        tier: Tier::Deep,
        repair: None,
        conflict: None,
        merge_review: None,
        ..setup.spec(JobKind::Review)
    };
    let error = runner.start(key, &deep).unwrap_err();
    assert!(error.to_string().contains("wrote the change"), "{error}");
}

/// A start that failed before its supervisor locked leaves a job dir. The
/// retry may carry other check settings: the recorded order runs, so the
/// settings the worker reads back from it match what ran.
#[test]
fn a_retried_check_start_runs_the_order_a_failed_start_left() {
    let setup = Setup::new("stale-order");
    let key = "t-3-check-1-1";
    let spec = setup.spec(JobKind::Check);
    let mut old = setup.config();
    old.check = "exit 1".to_string();
    LiveJobRunner::new(old).write_inputs(key, &spec).unwrap();
    assert!(setup.runner().find(key).unwrap().is_none());

    let mut new = setup.config();
    new.check = "exit 0".to_string();
    let runner = LiveJobRunner::new(new);
    let order = runner.prepare(&spec).unwrap();
    let job = runner.launch(key, &order).unwrap();

    let text = fs::read_to_string(setup.root.join("state").join(key).join(ORDER)).unwrap();
    let kept: Order = serde_json::from_str(&text).unwrap();
    assert_eq!(kept.check.unwrap().check, "exit 1");
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);
}

/// Two runners adding a failed check's base checkout both see it missing;
/// the second to take the clone's lock keeps the first's.
#[test]
fn adding_a_base_worktree_that_is_already_there_keeps_it() {
    let setup = Setup::new("base-twice");
    let lane = setup.repo();
    let runner = setup.runner();
    let checkout = setup.root.join("state/t-3-check-1-1-base/checkout");
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, "refs/remotes/origin/main")
        .unwrap();
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, "refs/remotes/origin/main")
        .unwrap();
    assert!(checkout.exists());
}

/// A check that left an untracked directory with a repository of its own in
/// the slot's checkout does not show it to the next check.
#[test]
fn a_slot_checkout_is_cleaned_of_an_untracked_nested_repository() {
    let setup = Setup::new("slot-nested-repo");
    let lane = setup.repo();
    let runner = setup.runner();
    let checkout = setup.root.join("state/t-3-check-1-1-base/checkout");
    let rev = "refs/remotes/origin/main";
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, rev)
        .unwrap();
    let nested = checkout.join("vendor/inner");
    fs::create_dir_all(&nested).unwrap();
    run_git(&nested, &["init", "--quiet"]);
    fs::write(nested.join("left"), "x").unwrap();
    runner
        .git
        .ready_slot_checkout(&lane, &checkout, rev)
        .unwrap();
    assert!(!checkout.join("vendor").exists());
}

#[test]
fn a_repair_brief_names_the_failed_tests_and_quotes_the_last_200_lines_of_the_check() {
    let setup = Setup::new("repair");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let lines: Vec<String> = (1..=250).map(|n| format!("line {n}")).collect();
    fs::write(&log, lines.join("\n")).unwrap();
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    let runner = setup.runner();
    runner.start("t-3-build-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-build-1-1/prompt.md")).unwrap();
    assert!(prompt.contains("## The local check failed"));
    assert!(prompt.contains("- `widgets::holds_three`\n"));
    assert!(prompt.contains("line 51\n") && prompt.contains("line 250"));
    assert!(!prompt.contains("line 50\n"));
    assert!(prompt.contains(&format!("`{}`", log.display())));
    // The section follows the ticket, inside the build brief.
    assert!(prompt.find("## The local check failed") > prompt.find("## Ticket"));
    assert!(!prompt.contains("{{"));
}

/// The brief of a check killed at its timeout names the failed tests and
/// the ones still running at the kill; one that names neither says it was
/// killed, with the log's tail.
#[test]
fn a_repair_brief_for_a_timed_out_check_names_the_failed_and_the_still_running_tests() {
    let setup = Setup::new("repair-timeout");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(
        &log,
        "test worker::b has been running for over 60 seconds\n",
    )
    .unwrap();
    let prompt = |key: &str, tests: &[&str], running: &[&str]| {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: names(tests),
                log: log.display().to_string(),
                running: Some(names(running)),
            }),
            ..setup.spec(JobKind::Build)
        };
        setup.runner().start(key, &spec).unwrap();
        fs::read_to_string(setup.root.join(format!("state/{key}/prompt.md"))).unwrap()
    };
    let named = prompt("t-3-build-1-1", &["worker::a"], &["worker::b"]);
    assert!(named.contains("- `worker::a`\n"), "{named}");
    assert!(
        named.contains(
            "- `worker::b`: still running when the check was killed at check_timeout_secs\n"
        ),
        "{named}"
    );
    let failed_only = prompt("t-3-build-1-3", &["worker::a"], &[]);
    assert!(failed_only.contains("- `worker::a`\n"), "{failed_only}");
    assert!(
        failed_only.contains(
            "- the check was killed at check_timeout_secs, and its log names no test as still running\n"
        ),
        "{failed_only}"
    );
    let none = prompt("t-3-build-1-2", &[], &[]);
    assert!(
        none.contains("the check was killed at check_timeout_secs"),
        "{none}"
    );
    assert!(none.contains("has been running for over 60 seconds"));
}

#[test]
fn a_fix_job_sent_a_conflicted_merge_gets_the_merge_brief_with_main_and_the_files() {
    let setup = Setup::new("merge");
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/lib.rs".to_string(), "README.md".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    let mut config = setup.config();
    let builder = config.models[&(JobKind::Build, Tier::Normal)].clone();
    config.models.insert((JobKind::Fix, Tier::Normal), builder);
    let runner = LiveJobRunner::new(config);
    runner.start("t-3-fix-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-fix-1-1/prompt.md")).unwrap();
    assert!(
        prompt.contains("# Finish the merge of main into t-3"),
        "{prompt}"
    );
    assert!(prompt.contains("(abc123)"));
    assert!(prompt.contains("- `src/lib.rs`\n- `README.md`\n"));
    assert!(!prompt.contains("Fix review findings"));
    assert!(!prompt.contains("{{"));
}

#[test]
fn the_review_of_a_merge_resolution_gets_the_merge_review_brief_with_its_section() {
    let setup = Setup::new("review-merge");
    let section =
        "This branch (t-3): Widget\n\n- `src/lib.rs`: main moves\n\n```diff\n+{{brief}}\n```";
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        merge_review: Some(section.to_string()),
        ..setup.spec(JobKind::Review)
    };
    let runner = LiveJobRunner::new(setup.config());
    runner.start("t-3-review-1-1", &spec).unwrap();

    let prompt = fs::read_to_string(setup.root.join("state/t-3-review-1-1/prompt.md")).unwrap();
    assert!(
        prompt.contains("# Review the merge of main into t-3"),
        "{prompt}"
    );
    assert!(prompt.contains("this is how a conflict with the base branch was resolved"));
    // The section as given: a placeholder quoted in its diff is left alone.
    assert!(prompt.contains(section), "{prompt}");
    assert!(prompt.contains("yard job end"));
}

/// The form the merge review brief shows must be one `yard job end` takes:
/// a reviewer who copies it records its blocking finding and its note
/// instead of being refused.
#[test]
fn the_merge_review_brief_example_is_a_form_job_end_takes() {
    let brief = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review-merge.md"),
    )
    .unwrap();
    assert!(brief.contains("`spec_gap`") && brief.contains("`UNDECIDED:`"));
    let example = brief
        .split("```json\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .unwrap();
    let form: serde_json::Value = serde_json::from_str(example).unwrap();
    let output = crate::store::reviewer_forms::review_output(&form).unwrap();
    let JobOutput::Review {
        findings, notes, ..
    } = output
    else {
        panic!("{output:?}")
    };
    assert_eq!((findings.len(), notes.len()), (1, 1));
}

/// The log a repair brief quotes comes from the store, where a worker's
/// `finished` put it: `yardd` reads it only inside its own job dirs, so a
/// worker cannot have a key or the store read back to it in a prompt.
#[test]
fn a_repair_brief_never_quotes_a_log_outside_the_job_dirs() {
    let setup = Setup::new("repair-outside");
    let secret = setup.root.join("app-key.pem");
    fs::write(&secret, "SECRET\n").unwrap();
    let jobs = setup.root.join("state/t-3-check-1-1");
    fs::create_dir_all(&jobs).unwrap();
    let link = jobs.join("stdout");
    std::os::unix::fs::symlink(&secret, &link).unwrap();
    let dotted = jobs.join("../../app-key.pem");
    let runner = setup.runner();
    for (n, log) in [&secret, &link, &dotted].into_iter().enumerate() {
        let spec = JobSpec {
            models: None,
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: vec!["widgets::holds_three".to_string()],
                log: log.display().to_string(),
                running: None,
            }),
            ..setup.spec(JobKind::Build)
        };
        let order = runner.prepare(&spec).unwrap();
        let prompt = order.prompt.unwrap();
        assert!(!prompt.contains("SECRET"), "{log:?}: {prompt}");
        assert!(prompt.contains("outside yard's job dirs"), "{n}: {prompt}");
        assert!(prompt.contains("- `widgets::holds_three`\n"));
    }
}

/// `result` replaces `text` with a new file rather than truncating the old
/// one, so a reader that opened it, or a worker's `fetch` of it, never sees
/// it empty or cut short.
#[test]
fn a_second_result_replaces_text_whole_and_leaves_the_first_readable() {
    use std::os::unix::fs::MetadataExt;
    let setup = Setup::new("text-whole");
    setup.record("DONE", "Built.");
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = runner.result(&job).unwrap().log;
    let first = fs::metadata(&log).unwrap().ino();
    let mut open = fs::File::open(&log).unwrap();
    assert_eq!(runner.result(&job).unwrap().log, log);
    assert_ne!(fs::metadata(&log).unwrap().ino(), first);
    let mut text = String::new();
    std::io::Read::read_to_string(&mut open, &mut text).unwrap();
    assert!(text.starts_with("Built."), "{text}");
}

/// Make the job `key` look started `ago`: its supervisor took the lock then.
fn started_ago(setup: &Setup, key: &str, ago: Duration) {
    let lock = setup.root.join(format!("state/{key}/lock"));
    let file = fs::File::open(lock).unwrap();
    file.set_modified(std::time::SystemTime::now() - ago)
        .unwrap();
}

/// #181: a model job whose harness never ends is stopped at the timeout
/// its order carries and fails, so the conductor parks the ticket. A
/// worker's runner sets no timeout of its own and still holds the job to the
/// order's.
#[test]
fn a_model_job_past_its_timeout_is_cancelled_and_fails() {
    let setup = Setup::new("job-timeout");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let order = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(order.job_timeout_ms, Some(60_000));
    let worker = setup.runner();
    let key = "t-3-build-1-1";
    let job = worker.launch(key, &order).unwrap();
    wait_for_file(&setup.bin("claude-1.stdin"));

    // Within the limit it runs on.
    let short = Duration::from_millis(10);
    assert_eq!(worker.wait_for(&job, short).unwrap(), None);
    assert!(!setup.job_dir(key).join("exit").exists());

    started_ago(&setup, key, 2 * MINUTE);
    assert_eq!(
        worker.wait_for(&job, short).unwrap(),
        Some(JobState::Failed)
    );
    assert!(setup.job_dir(key).join("exit").exists());
    assert_eq!(
        worker.wait_for(&job, short).unwrap(),
        Some(JobState::Failed)
    );
    let result = worker.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(log.contains("ran past its timeout of 60 s"), "{log}");
}

/// Verify finding: a job that ended well within its limit keeps its end,
/// however late a waiter first sees it, as after a restart.
#[test]
fn a_model_job_that_ended_within_its_limit_keeps_its_end_however_late_it_is_seen() {
    let setup = Setup::new("job-timeout-ended");
    setup.record("DONE", "Done.");
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    // The supervisor saw the job end within its limit and has gone.
    let lock = fs::read_to_string(setup.root.join(format!("state/{key}/lock"))).unwrap();
    let pid = lock.split_whitespace().next().unwrap().parse().unwrap();
    assert!(
        super::wait_gone(pid, wait::bound()).unwrap(),
        "the supervisor did not end"
    );
    started_ago(&setup, key, 2 * MINUTE);

    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(!setup.job_dir(key).join("timeout").exists());
}

/// Review finding: the supervisor holds the job to its limit with no waiter
/// at all, as while the conductor is down.
#[test]
fn the_supervisor_cancels_a_model_job_past_its_limit_with_nobody_waiting() {
    // Nobody waits: the supervisor stops the held harness at the limit. The
    // limit counts from before the harness runs, so on a loaded host it can
    // pass before the stub writes its stdin, and that job proves nothing
    // about stopping a running harness. Such a job is tried again in a fresh
    // setup (so a late write of the first cannot count for the next), up to a
    // few times; the checks below run only on a job whose harness started.
    let key = "t-3-build-1-1";
    let mut tried = None;
    for _ in 0..4 {
        let setup = Setup::new("job-timeout-unwatched");
        setup.record("DONE", "Done.");
        fs::write(setup.bin("claude.hold"), "").unwrap();
        let mut config = setup.config();
        config.job_timeout = Some(Duration::from_secs(2));
        let runner = LiveJobRunner::new(config);
        let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
        wait_for_file(&setup.job_dir(key).join("exit"));
        if setup.bin("claude-1.stdin").exists() {
            tried = Some((setup, runner, job));
            break;
        }
    }
    let (setup, runner, job) =
        tried.expect("the harness never started before the limit in 4 tries");
    assert!(setup.job_dir(key).join("timeout").exists());
    assert_eq!(
        fs::read_to_string(setup.job_dir(key).join("exit")).unwrap(),
        "timeout"
    );
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("ran past its timeout of 2 s"), "{log}");
}

/// H2: a resume continues the first job's harness session with the prompt
/// it is given, as a new job under its own key. A job with no session to
/// resume fails the resume before any job dir exists, so the fresh start under
/// that key starts a new session.
#[test]
fn a_resume_continues_the_first_jobs_harness_session() {
    let setup = Setup::new("resume");
    let runner = setup.runner();
    setup.record("DONE", "I read the diff and found nothing.\n");
    let spec = setup.spec(JobKind::Review);

    let first = runner.start("t-3-review-1-1", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert!(runner.can_resume(&first));

    setup.record("DONE", "Recorded it.\n");
    let second = runner
        .resume("t-3-review-1-2", &first, &spec, "Reply with the block.")
        .unwrap();
    assert_eq!(second, JobHandle("t-3-review-1-2".to_string()));
    wait_for_file(&setup.root.join("state/t-3-review-1-2/exit"));
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains("--resume\nsession-1\n"), "{argv}");
    assert!(argv.contains("--model\nexample/reviewer\n"), "{argv}");
    let stdin = fs::read_to_string(setup.bin("claude-2.stdin")).unwrap();
    assert!(stdin.contains("Reply with the block."), "{stdin}");
    let prompt = setup.root.join("state/t-3-review-1-2/prompt.md");
    assert_eq!(fs::read_to_string(prompt).unwrap(), "Reply with the block.");
    assert_eq!(
        runner.wait_for(&second, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(runner.result(&second).unwrap().output, JobOutput::None);

    // A job that never started has no session: the resume fails and leaves no
    // job dir, so a start under the same key is a fresh session.
    let gone = JobHandle("t-3-review-1-7".to_string());
    assert!(!runner.can_resume(&gone));
    assert!(
        runner
            .resume("t-3-review-1-8", &gone, &spec, "ask")
            .is_err()
    );
    assert!(!setup.root.join("state/t-3-review-1-8").exists());
    runner.start("t-3-review-1-8", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-8/exit"));
    let argv = fs::read_to_string(setup.bin("claude-3.argv")).unwrap();
    assert!(!argv.contains("--resume"), "{argv}");
    assert!(argv.contains("--session-id\n"), "{argv}");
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

/// A model job gets its lane token as `YARD_TOKEN`, and the job dir never
/// holds it; a job with no token has no `YARD_TOKEN`.
#[test]
fn a_model_job_gets_its_lane_token_in_its_environment_only() {
    let setup = Setup::new("lane-token-model");
    let runner = setup.runner();
    setup.record("DONE", "Looked.\n");
    let mut spec = setup.spec(JobKind::Review);
    spec.token = Some(LaneToken("yard_lane_secret".to_string()));
    let job = runner.start("t-3-review-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-1.token")).unwrap(),
        "yard_lane_secret"
    );
    assert!(nowhere_under(&setup.root.join("state"), "yard_lane_secret"));
    assert!(!format!("{spec:?}").contains("yard_lane_secret"));
    // Nothing in memory keeps a model job's token once it has ended.
    assert!(runner.tokens.lock().unwrap().is_empty());

    let job = runner
        .start("t-3-review-1-2", &setup.spec(JobKind::Review))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-2.token")).unwrap(),
        "unset"
    );
}

/// What [`in_process_job_gets_yard_url_and_no_yard_config`] sets in the
/// child it starts: the `YARD_CONFIG` a `yardd` would have in its own
/// environment.
const YARD_CONFIG_CHILD: &str = "YARD_TEST_RUNNER_YARD_CONFIG_CHILD";

/// A model job and an activation started in process reach `yardd` at its
/// network API (`YARD_URL`) and are never given a `YARD_CONFIG`, though the
/// runner's own environment holds one: with it, the job's `yard` would reach
/// the socket, where `yardd`'s own user is admin. The environment is
/// process-wide and tests run in threads, so the runner runs in a process
/// of its own: this test starts the test binary on
/// [`in_process_jobs_under_a_yard_config`] with `YARD_CONFIG` set.
#[test]
fn in_process_job_gets_yard_url_and_no_yard_config() {
    let exe = std::env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let child = format!("{module}::in_process_jobs_under_a_yard_config");
    let out = crate::testing::command(&exe)
        .args(["--exact", child.as_str(), "--test-threads=1"])
        .env(YARD_CONFIG_CHILD, "1")
        .env("YARD_CONFIG", "/etc/yard/yard.toml")
        .env(
            crate::testing::YARD_TEST_BINARY,
            crate::testing::handed(yard_binary()),
        )
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("1 passed"), "the child ran nothing: {text}");
}

/// The child of the test above. Without [`YARD_CONFIG_CHILD`] it passes at
/// once.
#[test]
fn in_process_jobs_under_a_yard_config() {
    // hermetic: the test above sets both for this child.
    if std::env::var_os(YARD_CONFIG_CHILD).is_none() {
        return;
    }
    assert_eq!(
        // hermetic: set by the test above.
        std::env::var_os("YARD_CONFIG").as_deref(),
        Some(std::ffi::OsStr::new("/etc/yard/yard.toml"))
    );
    let setup = Setup::new("in-process-url");
    let url = "http://127.0.0.1:7878";
    let runner = LiveJobRunner::new(LiveConfig {
        api_url: Some(Ok(url.to_string())),
        ..setup.config()
    });
    setup.record("DONE", "Built.");
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken("yard_lane_inprocess".to_string()));
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);

    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let job = runner.start("t-0-activation-1000-9", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    for (n, token) in [(1, "yard_lane_inprocess"), (2, "role-token-for-9")] {
        let read = |what: &str| fs::read_to_string(setup.bin(&format!("run-{n}.{what}"))).unwrap();
        assert_eq!(read("token"), token);
        assert_eq!(read("url"), url, "run {n}");
        assert_eq!(read("config"), "unset", "run {n}");
    }
}

/// With no address for `yardd`'s network API in the config, a job that
/// carries a token does not start: its `yard` would otherwise reach the
/// socket as admin. The refusal names the settings that are missing, and
/// nothing of the job is left behind. A job with no token starts as before.
#[test]
fn a_job_with_a_token_does_not_start_when_the_config_gives_no_api_address() {
    let setup = Setup::new("no-api-url");
    let runner = LiveJobRunner::new(LiveConfig {
        api_url: Some(Err(crate::config::NO_JOB_API_URL.to_string())),
        ..setup.config()
    });
    setup.record("DONE", "Built.");
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken("yard_lane_nourl".to_string()));
    let error = runner
        .start("t-3-build-1-1", &spec)
        .unwrap_err()
        .to_string();
    assert!(error.contains("[client] url"), "{error}");
    assert!(error.contains("[console] listen"), "{error}");
    assert!(!setup.root.join("state/t-3-build-1-1").exists());
    assert_eq!(setup.runs(), 0);

    let activation = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let error = runner
        .start("t-0-activation-1000-9", &activation)
        .unwrap_err()
        .to_string();
    assert!(error.contains("[console] listen"), "{error}");
    assert_eq!(setup.runs(), 0);

    let job = runner
        .start("t-3-build-1-2", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(setup.runs(), 1);
}

/// A failed check's base run gets the check's lane token, and the order
/// on disk never holds it. A check with no token has none in its base run either.
#[test]
fn a_base_run_gets_the_lane_token_of_its_check_in_its_environment_only() {
    for (name, token) in [
        ("lane-token-base", Some("yard_lane_base")),
        ("lane-token-base-none", None),
    ] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            "echo \"token=${YARD_TOKEN-unset}\"\n\
             echo 'test widgets::a ... FAILED'\n\
             exit 101\n",
        );
        config.check_tests = Some(config.check.clone());
        let runner = LiveJobRunner::new(config);
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: token.map(|token| LaneToken(token.to_string())),
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        let want = format!("token={}", token.unwrap_or("unset"));
        for dir in [key.to_string(), base_key(key)] {
            let log =
                fs::read_to_string(setup.root.join("state").join(dir).join("stdout")).unwrap();
            assert!(log.contains(&want), "{log}");
        }
        let order = fs::read_to_string(setup.root.join("state").join(key).join(ORDER)).unwrap();
        assert!(!order.contains("yard_lane_base"), "{order}");
    }
}

/// A runner that restarted while a check ran has lost the check's lane token,
/// which is never on disk. It starts no base run, which would run with none
/// and could fail to authenticate: the check fails marked `token_lost`, so
/// the conductor runs it again with a fresh token (D-497-1). A check
/// launched with no token has nothing to lose, and its base run starts.
#[test]
fn a_restarted_runner_starts_no_base_run_for_a_check_whose_token_it_lost() {
    for (name, token, lost) in [
        ("lane-token-restart", Some("yard_lane_gone"), true),
        ("lane-token-restart-none", None, false),
    ] {
        let setup = Setup::new(name);
        let lane = setup.repo();
        let mut config = setup.config();
        config.check = setup.script(
            "check.sh",
            "echo 'test widgets::a ... FAILED'
             exit 101
",
        );
        config.check_tests = Some(config.check.clone());
        let key = "t-3-check-1-1";
        let spec = JobSpec {
            models: None,
            head: None,
            token: token.map(|token| LaneToken(token.to_string())),
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = LiveJobRunner::new(config.clone())
            .start(key, &spec)
            .unwrap();
        // A new runner: the first one's memory is gone.
        let restarted = LiveJobRunner::new(config);
        let waited = restarted.wait_for(&job, wait::bound());
        let base = setup.root.join("state").join(base_key(key));
        match lost {
            true => {
                assert_eq!(waited.unwrap(), Some(JobState::Failed));
                assert!(!base.join("lock").exists());
                // The rerun is stopped before it starts, not an error that
                // hides the check's own failure.
                let rerun = setup.root.join("state").join(rerun_key(key));
                assert!(!rerun.join("stdout").exists());
                assert_eq!(
                    fs::read_to_string(rerun.join("exit")).unwrap().trim(),
                    "stopped"
                );
            }
            false => {
                assert_eq!(waited.unwrap(), Some(JobState::Failed));
                assert!(base.join("lock").exists());
            }
        }
        match restarted.result(&job).unwrap().output {
            JobOutput::Check {
                token_lost, failed, ..
            } => {
                assert_eq!(token_lost, lost);
                assert_eq!(failed, vec!["widgets::a".to_string()]);
            }
            other => panic!("{other:?}"),
        }
    }
}

/// t-497: a wait on a failed check whose lane token a restart lost must not
/// be an error. Today `start_base` returns `Err` on every wait, so each pass
/// that waits on the check fails again (D-497-1: recover, never error).
#[test]
fn a_wait_on_a_check_whose_token_a_restart_lost_is_not_an_error() {
    let setup = Setup::new("lane-token-restart-no-error");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script("check.sh", "echo 'test widgets::a ... FAILED'\nexit 101\n");
    config.check_tests = Some(config.check.clone());
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        head: None,
        token: Some(LaneToken("yard_lane_gone".to_string())),
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = LiveJobRunner::new(config.clone())
        .start(key, &spec)
        .unwrap();
    let restarted = LiveJobRunner::new(config);
    for pass in 1..=2 {
        let waited = restarted.wait_for(&job, wait::bound());
        assert!(waited.is_ok(), "pass {pass} errored: {waited:?}");
    }
}

/// A lane's model job runs with the host's `test_threads` as
/// `RUST_TEST_THREADS`, over a value its order brings; a check run by the
/// same runner gets none, so it keeps full parallelism (worker.md section
/// 6c).
#[test]
fn a_model_job_gets_the_hosts_test_threads_and_a_check_does_not() {
    let setup = Setup::new("test-threads");
    let mut config = setup.config();
    config.test_threads = 4;
    config.check = "printf 'threads=%s' \"${RUST_TEST_THREADS-unset}\"".to_string();
    let runner = LiveJobRunner::new(config.clone());
    setup.record("DONE", "Built it.");
    let mut order = runner.prepare(&setup.spec(JobKind::Build)).unwrap();
    order
        .env
        .push(("RUST_TEST_THREADS".to_string(), "11".to_string()));
    let job = runner.launch("t-3-build-1-1", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(fs::read_to_string(setup.bin("run-1.threads")).unwrap(), "4");

    let job = runner
        .start("t-3-check-1-1", &setup.spec(JobKind::Check))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("threads=unset"), "{log}");

    // 0 sets nothing: the order's own value reaches the job.
    config.test_threads = 0;
    let runner = LiveJobRunner::new(config);
    let job = runner.launch("t-3-build-1-2", &order).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    assert_eq!(
        fs::read_to_string(setup.bin("run-2.threads")).unwrap(),
        "11"
    );
}

/// A role's activation is not a lane's job: the host's `test_threads` is
/// not set for it, so the value its order carries (which stands in for
/// whatever the environment gave it) reaches it as it is.
#[test]
fn an_activation_does_not_get_the_hosts_test_threads() {
    let setup = Setup::new("test-threads-activation");
    let mut config = setup.config();
    config.test_threads = 37;
    let runner = LiveJobRunner::new(config);
    setup.record("DONE", "Closed the topic.");
    let spec = JobSpec {
        models: None,
        head: None,
        kind: JobKind::Activation,
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 150_000,
            permission_wait_secs: None,
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    order
        .env
        .push(("RUST_TEST_THREADS".to_string(), "11".to_string()));
    let job = runner.launch("t-0-activation-1000-9", &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        fs::read_to_string(setup.bin("run-1.threads")).unwrap(),
        "11"
    );
}

/// A check runs with a cleared environment, and its lane token is put back
/// in it; the job dir never holds the token.
#[test]
fn a_check_gets_its_lane_token_in_its_environment_only() {
    let setup = Setup::new("lane-token-check");
    let mut config = setup.config();
    config.check = "printf 'token=%s' \"$YARD_TOKEN\"".to_string();
    let runner = LiveJobRunner::new(config);
    let mut spec = setup.spec(JobKind::Check);
    spec.token = Some(LaneToken("yard_lane_check".to_string()));
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("token=yard_lane_check"), "{log}");
    let order = fs::read_to_string(setup.root.join("state/t-3-check-1-1").join(ORDER)).unwrap();
    assert!(!order.contains("yard_lane_check"), "{order}");
}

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

/// A host that refuses a harness starts no job on it, and its pick passes
/// the harness's entries over.
#[test]
fn a_refused_harness_runs_no_job() {
    {
        let setup = Setup::new("refused");
        let runner = LiveJobRunner::new(setup.harnessed(&["claude"]));
        let spec = setup.spec(JobKind::Build);
        let pick = runner.pick(&spec).unwrap();
        assert_eq!(pick.chosen, None);
        assert_eq!(
            pick.skipped,
            vec![(
                "example/builder".to_string(),
                "this host refuses harness claude".to_string()
            )]
        );
        let error = runner.start("t-3-build-1-1", &spec).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert_eq!(setup.runs(), 0);

        // An order prepared where nothing is refused is refused at launch.
        let order = LiveJobRunner::new(setup.harnessed(&[]))
            .prepare(&spec)
            .unwrap();
        assert_eq!(order.harness.as_ref().unwrap().name, "claude");
        let error = runner.launch("t-3-build-1-2", &order).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert!(!setup.job_dir("t-3-build-1-2").exists());
        assert_eq!(setup.runs(), 0);
    }
}

/// Refusing another harness leaves this one's jobs alone, and a check
/// never has a harness to refuse.
#[test]
fn a_host_refusing_another_harness_runs_this_one() {
    let setup = Setup::new("other");
    setup.record("DONE", "built");
    let runner = LiveJobRunner::new(setup.harnessed(&["codex"]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// `yard supervise` holds the harness itself, and the job dir gets the
/// session, the events and the record.
#[test]
fn a_builtin_job_is_held_by_the_supervisor() {
    let setup = Setup::new("builtin");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);

    let env = fs::read_to_string(setup.bin("claude-1.env")).unwrap();
    assert_eq!(env, format!("{key} {key}"));
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/builder\n"), "{argv}");
    assert!(!argv.contains("--effort"), "{argv}");
    let stdin = fs::read_to_string(setup.bin("claude-1.stdin")).unwrap();
    assert!(stdin.contains("STATUS: NEEDS_CONTEXT."), "{stdin}");

    let dir = setup.job_dir(key);
    let session = "4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647";
    assert_eq!(fs::read_to_string(dir.join("session")).unwrap(), session);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let kinds: Vec<String> = events
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["kind"].to_string())
        .collect();
    assert_eq!(
        kinds,
        [
            "\"told\"",
            "\"usage\"",
            "\"tool\"",
            "\"said\"",
            "\"usage\"",
            "\"end\""
        ]
    );
    let lines: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(
        lines[0]["text"]
            .as_str()
            .unwrap()
            .contains("STATUS: NEEDS_CONTEXT.")
    );
    assert_eq!(lines[2]["name"], "Bash");
    assert_eq!(lines[2]["result"], "hello-yard");
    assert_eq!(lines[3]["text"], "hello-yard\n\nSTATUS: DONE");
    assert_eq!(lines[5]["status"], "DONE");

    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(100));
    assert_eq!(
        result.usage,
        Usage {
            input_tokens: Some(4),
            output_tokens: Some(96),
            cache_read_tokens: Some(37_766),
            cache_write_tokens: Some(20_197),
            cost_usd: Some(0.00446546),
            cost_estimated: Some(false),
            session_id: Some(session.to_string()),
            harness: Some("claude".to_string()),
            harness_version: Some("2.1.337".to_string()),
            model_reported: Some("claude-haiku-5-5".to_string()),
            retries: Some(0),
            sends_refused: Some(0),
            // No compaction; the last turn's input, cache read and write.
            compactions: Some(0),
            last_context: Some(30_094),
            ..Usage::default()
        }
    );
    assert!(runner.can_resume(&job));

    // The resume continues the session and counts only its own turns.
    fs::write(setup.bin("claude.stdout"), recorded("resumed.stdout")).unwrap();
    let next = runner
        .resume("t-3-build-1-2", &job, &setup.spec(JobKind::Build), "go on")
        .unwrap();
    assert_eq!(
        runner.wait_for(&next, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let argv = fs::read_to_string(setup.bin("claude-2.argv")).unwrap();
    assert!(argv.contains(&format!("--resume\n{session}\n")), "{argv}");
    let usage = runner.result(&next).unwrap().usage;
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.cost_usd),
        (Some(2), Some(16), Some(0.00043372))
    );
}

/// The idle watchdog kills a harness that went quiet after its closing text
/// began, and the job fails with the note the conductor reads: a handoff
/// recorded before the kill is what then decides the job
/// (`tests/job_end.rs`, which scripts this very note).
#[test]
fn the_idle_watchdog_kills_a_quiet_harness_and_ends_the_job_failed_with_its_note() {
    let setup = Setup::new("idle-watchdog");
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "text", "text": "Writing my closing text."}]}}),
    );
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    // The stand-in then holds, writing nothing, until it is killed.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.idle_secs = 1;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(
        stderr.contains("yard: the harness gave no output for 1 s and was stopped"),
        "{stderr}"
    );
}

/// parks.md section 1: a harness process killed with no result line, while
/// its supervisor survives, is a cut job. One that exits clean with no
/// result line, and one that reported an error, are not.
#[test]
fn a_killed_harness_is_a_cut_job_and_a_reported_error_is_not() {
    let cut_of = |name: &str, stdout: &str, stderr: &str, exit: &str| {
        let setup = Setup::new(name);
        fs::write(setup.bin("claude.stdout"), stdout).unwrap();
        fs::write(setup.bin("claude.stderr"), stderr).unwrap();
        fs::write(setup.bin("claude.exit"), exit).unwrap();
        let runner = LiveJobRunner::new(setup.harnessed(&[]));
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, wait::bound()).unwrap(),
            Some(JobState::Failed)
        );
        runner.result(&job).unwrap().cut
    };
    assert!(cut_of("cut-killed", "not a stream line\n", "", "137"));
    assert!(!cut_of("cut-clean", "not a stream line\n", "", "0"));
    assert!(!cut_of(
        "cut-error",
        &recorded("harness-error.stdout"),
        &recorded("harness-error.stderr"),
        "1"
    ));
}

/// The harness's own error message is kept in `stderr` and nowhere else
/// in the job dir.
#[test]
fn a_harness_error_is_kept_to_stderr() {
    let setup = Setup::new("harness-error");
    fs::write(setup.bin("claude.stdout"), recorded("harness-error.stdout")).unwrap();
    fs::write(setup.bin("claude.stderr"), recorded("harness-error.stderr")).unwrap();
    fs::write(setup.bin("claude.exit"), "1").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let error = "There's an issue with the selected model";
    let dir = setup.job_dir(key);
    let mut seen = Vec::new();
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if text.contains(error) {
            seen.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    // The session log's `end` holds it too, with its secrets removed.
    seen.sort();
    assert_eq!(seen, ["events.jsonl", "stderr"]);
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let end: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(end["kind"], "end");
    assert!(end["text"].as_str().unwrap().contains(error), "{end}");
    let result = runner.result(&job).unwrap();
    assert!(!format!("{result:?}").contains(error));
}

/// The supervisor removes secrets before it writes an event: the lane's
/// token and a GitHub token placed in a tool's input, a tool's result and
/// the model's text are in no file of the job dir, each left a marker and is
/// counted, and the home directory is `~` and counted as nothing.
#[test]
fn a_builtin_jobs_events_are_written_with_secrets_removed() {
    let setup = Setup::new("removed");
    let lane = format!("lane-{}", "q7".repeat(16));
    let github = format!("ghp_{}", "Zx9Yw8".repeat(7));
    // The supervisor removes the home its own environment names: the order
    // gives it this one, not the host's.
    let home = crate::testing::temp_path("removed-home")
        .display()
        .to_string();
    let line = |value: serde_json::Value| value.to_string() + "\n";
    let mut stream = String::new();
    stream += &line(serde_json::json!({"type": "system", "subtype": "init",
        "session_id": "s-1", "model": "m", "claude_code_version": "1"}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m1",
        "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command":
            format!("curl -H 'Authorization: Bearer {lane}' {home}/a {home}/b")}}]}}),
    );
    stream += &line(serde_json::json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "t1", "is_error": false,
         "content": format!("{home}/c\n{github}\n{home}/d {home}/e")}]}}));
    stream += &line(
        serde_json::json!({"type": "assistant", "message": {"id": "m2",
        "content": [{"type": "text", "text": format!("pushed with {github} as corp-4242")}]}}),
    );
    stream += &line(serde_json::json!({"type": "result", "subtype": "success",
        "is_error": false, "result": "done\n\nSTATUS: DONE", "session_id": "s-1",
        "usage": {"input_tokens": 1, "output_tokens": 1}}));
    fs::write(setup.bin("claude.stdout"), stream).unwrap();
    let mut config = setup.harnessed(&[]);
    config.harness.session_log.remove = vec![r"corp-\d+".to_string()];
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken(lane.clone()));
    let mut order = runner.prepare(&spec).unwrap();
    order.env.push(("HOME".to_string(), home.clone()));
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let dir = setup.job_dir(key);
    for entry in fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        assert!(!text.contains(&lane), "{}", path.display());
        assert!(!text.contains(&github[..20]), "{}", path.display());
    }
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let tool = lines.iter().find(|l| l["kind"] == "tool").unwrap();
    assert_eq!(tool["removed"], 2, "{tool}");
    assert!(
        tool["text"]
            .as_str()
            .unwrap()
            .contains("Bearer [removed:secret]"),
        "{tool}"
    );
    assert!(tool["text"].as_str().unwrap().contains("~/a ~/b"), "{tool}");
    assert_eq!(tool["result"], "~/c\n[removed:github]\n~/d ~/e");
    let said = lines.iter().find(|l| l["kind"] == "said").unwrap();
    assert_eq!(
        said["text"],
        "pushed with [removed:github] as [removed:pattern]"
    );
    assert_eq!(said["removed"], 2);
    assert!(!events.contains(&home), "{events}");
}

/// An entry's effort reaches the harness: the model alone is `--model`'s
/// value and the effort is `--effort`'s, and the order carries both.
#[test]
fn a_builtin_job_starts_with_the_entrys_effort() {
    let setup = Setup::new("effort");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = setup.spec(JobKind::Review);
    let order = runner.prepare(&spec).unwrap();
    let harness = order.harness.unwrap();
    assert_eq!(harness.model, "example/reviewer");
    assert_eq!(harness.effort.as_deref(), Some("medium"));
    let job = runner.start("t-3-review-1-1", &spec).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(argv.contains("--model\nexample/reviewer\n"), "{argv}");
    assert!(argv.contains("--effort\nmedium\n"), "{argv}");
}

/// A stopped job fails, and still gives the usage its turns ran up.
#[test]
fn a_stopped_builtin_job_keeps_its_usage() {
    let setup = Setup::new("su");
    let stream = recorded("clean-end.stdout");
    let turns: Vec<&str> = stream
        .lines()
        .filter(|line| line.contains("\"type\":\"assistant\"") || line.contains("\"init\""))
        .collect();
    fs::write(setup.bin("claude.stdout"), turns.join("\n") + "\n").unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_until("usage", || builtin::tokens_so_far(&dir).is_some());
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(result.tokens.unwrap() > 0, "{result:?}");
    assert!(result.usage.output_tokens.unwrap() > 0, "{result:?}");
    assert_eq!(
        result.usage.session_id.as_deref(),
        Some("4aa8b2ac-3012-4e9c-aa62-f2bdd8cde647")
    );
    assert!(result.log.ends_with("stderr"), "{}", result.log);
}

/// A job given a token limit is stopped by its supervisor once its turns
/// reach it, though its harness would run on: it fails, keeps its usage and
/// says why (a summary job's reserve, console-api.md).
#[test]
fn a_builtin_job_that_overruns_its_token_limit_is_stopped_there() {
    let setup = Setup::new("limit");
    let stream = recorded("clean-end.stdout");
    let turns: Vec<&str> = stream
        .lines()
        .filter(|line| line.contains("\"type\":\"assistant\"") || line.contains("\"init\""))
        .collect();
    fs::write(setup.bin("claude.stdout"), turns.join("\n") + "\n").unwrap();
    // The harness holds after its turns: only the limit ends it.
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let spec = JobSpec {
        token_limit: Some(1),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(result.tokens.unwrap() >= 1, "{result:?}");
    let log = fs::read_to_string(&result.log).unwrap();
    assert!(
        log.contains("reaching its limit of 1, and was stopped"),
        "{log}"
    );
}

/// A write the supervisor cannot make fails the job, rather than leaving a
/// success a resume cannot continue.
#[test]
fn a_builtin_job_whose_session_cannot_be_written_fails() {
    let setup = Setup::new("session-unwritable");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    // A directory where the file goes: the write cannot be made.
    let blocker = setup.job_dir(key).join("session");
    fs::write(
        setup.bin("claude.pre"),
        format!("mkdir '{}'\n", blocker.display()),
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("could not be written"), "{stderr}");
    assert!(!runner.can_resume(&job));
}

/// A job dir a `delegate`-era supervisor left holds the delegate job id in
/// `stdout` and no `session`: it is not resumable (harness.md, H10), so the
/// callers start a fresh session, and a forced resume says why.
#[test]
fn a_job_dir_left_by_the_delegate_era_cannot_be_resumed() {
    let setup = Setup::new("legacy-dir");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let key = "t-3-build-1-1";
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(runner.can_resume(&job));
    let dir = setup.job_dir(key);
    fs::remove_file(dir.join("session")).unwrap();
    fs::write(dir.join("stdout"), "job-77\n").unwrap();
    assert!(!runner.can_resume(&job));
    let error = runner.resumable_id(key).unwrap_err().to_string();
    assert!(error.contains("no harness session to resume"), "{error}");
}

/// A stop reaches the supervisor on `ctl`: it stops the harness and
/// records the end.
#[test]
fn a_builtin_job_stops_through_ctl() {
    let setup = Setup::new("ctl-stop");
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.stdout"), init + "\n").unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_until("a session", || dir.join("session").exists());
    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(50)).unwrap(),
        None
    );
    runner.stop(key).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("exit")).unwrap().trim(),
        "stopped"
    );
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(events.contains("\"ended\":\"stopped\""), "{events}");
    assert!(
        fs::read_to_string(dir.join("stderr"))
            .unwrap()
            .contains("the job was stopped")
    );
    assert!(!dir.join("ctl").exists());
}
/// repos.md section 5: a host's `check_env` entry `NAME=value` sets the
/// variable, and as it comes after the repo's it wins; a bare name passes
/// on the worker's own.
#[test]
fn a_check_env_assignment_sets_the_variable_and_a_later_one_overrides_it() {
    let entries = [
        "CARGO_BUILD_JOBS=8",
        "YARD_TEST_UNSET_BY_NO_ONE",
        "PATH",
        "CARGO_BUILD_JOBS=2",
    ];
    let path = OsString::from("/pinned");
    let values = super::check_env_values(entries.into_iter(), &path);
    assert_eq!(
        values,
        [
            ("PATH", OsString::from("/pinned")),
            ("CARGO_BUILD_JOBS", OsString::from("2"))
        ]
    );
}

/// settings.md: `PATH` is `[jobs] path` alone; a `PATH=...` entry does not move it.
#[test]
fn a_check_env_path_assignment_does_not_override_the_jobs_path() {
    let path = OsString::from("/pinned");
    let values = super::check_env_values(["PATH", "PATH=/other/bin"].into_iter(), &path);
    assert_eq!(values, [("PATH", OsString::from("/pinned"))]);
}

/// repos.md section 5: with a build cap the check gets `RUST_TEST_THREADS`
/// and `CARGO_BUILD_JOBS` of the cores over it, rounded down and at least 1;
/// with none, neither. A `check_env` entry naming one, an inherit entry
/// included, keeps it from being set.
#[test]
fn a_check_gets_its_share_of_the_cores_unless_check_env_names_it() {
    let order = |builds: Option<u32>, check_env: &[&str]| CheckOrder {
        builds,
        check: "true".to_string(),
        check_tests: None,
        base_branch: "main".to_string(),
        check_timeout_ms: 1,
        check_env: check_env.iter().map(|entry| entry.to_string()).collect(),
        base_timeout_ms: None,
        failed_test_pattern: None,
        running_test_pattern: None,
        test_report: None,
        cache_max_gb: None,
        build_threads: None,
    };
    let share = |builds, check_env, cores| super::build_share(&order(builds, check_env), cores);
    let both = |n: &str| {
        [
            ("RUST_TEST_THREADS", n.to_string()),
            ("CARGO_BUILD_JOBS", n.to_string()),
        ]
    };
    assert_eq!(share(Some(5), &[], 24), both("4"));
    assert_eq!(share(Some(48), &[], 24), both("1"));
    assert!(share(None, &[], 24).is_empty());
    assert!(share(Some(0), &[], 24).is_empty());
    assert_eq!(
        share(Some(2), &["CI", "CARGO_BUILD_JOBS=12"], 24),
        [("RUST_TEST_THREADS", "12".to_string())]
    );
    assert_eq!(
        share(Some(2), &["RUST_TEST_THREADS"], 24),
        [("CARGO_BUILD_JOBS", "12".to_string())]
    );
}

/// A check started with a build cap runs with both variables in its
/// environment, and a `check_env` value wins over the computed one.
#[test]
fn a_started_check_runs_with_its_share_and_a_check_env_value_wins() {
    let setup = Setup::new("check-share");
    let mut config = setup.config();
    config.check = "env".to_string();
    config.check_env = vec!["CARGO_BUILD_JOBS=3".to_string()];
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        builds: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert_eq!(
        runner.prepare(&spec).unwrap().check.unwrap().builds,
        Some(1)
    );
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);

    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    let cores = std::thread::available_parallelism().unwrap().get();
    let threads = format!("RUST_TEST_THREADS={cores}");
    assert!(log.lines().any(|l| l == threads), "{log}");
    assert!(log.lines().any(|l| l == "CARGO_BUILD_JOBS=3"), "{log}");
}

/// On an in-process host the runner's config carries no cap: a failed
/// check's base rerun takes the cap its order recorded, so it runs with the
/// same share as the check did.
#[test]
fn a_base_rerun_gets_the_share_its_checks_order_recorded() {
    let setup = Setup::new("base-share");
    let lane = setup.repo();
    let seen = setup.root.join("base-env");
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        &format!(
            "if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then env > {}; fi\n\
             echo 'test widgets::a ... FAILED'\n\
             exit 101\n",
            p(&seen)
        ),
    );
    config.check_tests = Some(config.check.clone());
    assert_eq!(config.builds, None);
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: None,
        token: None,
        worktree: lane,
        builds: Some(1),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Failed);

    let env = fs::read_to_string(&seen).unwrap();
    let cores = std::thread::available_parallelism().unwrap().get();
    assert!(
        env.lines()
            .any(|l| l == format!("RUST_TEST_THREADS={cores}")),
        "{env}"
    );
    assert!(
        env.lines()
            .any(|l| l == format!("CARGO_BUILD_JOBS={cores}")),
        "{env}"
    );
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

const DECISION: &str = "[yard] decision P-1 by surveyor, while you work:\n\
                        - P-1 by surveyor: Use the new crate.";

/// harness.md section 2: where the worker and the jobs are different users,
/// the supervisor takes a `send` only from a uid not its own. One from its
/// own uid is closed unanswered and counted, and the session reads nothing.
#[test]
fn a_send_from_the_jobs_own_uid_is_refused_and_counted() {
    let setup = Setup::new("sendown");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    // Whatever reaches standard input before the stop is kept.
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_for_session(&dir);

    let refused = runner.send(&job, DECISION);
    assert!(refused.is_err(), "{refused:?}");
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(1));
}

/// harness.md section 2: where the worker and the jobs are one user, the
/// supervisor is started to take a `send` from its own uid, and a decision
/// reaches the running session before its result.
#[test]
fn on_a_one_user_host_a_decision_reaches_the_running_session() {
    let setup = Setup::new("send1");
    reading_one_message(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    assert_eq!(read["message"]["content"][0]["text"], DECISION);
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(0));
    // The run is over: a later message is not taken.
    assert_eq!(runner.send(&job, "late").unwrap(), harness::Sent::Ended);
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

/// harness.md section 2, "The path": the supervisor also listens on a socket
/// in the send directory, which the worker enters when it cannot enter the
/// job's own directory, and takes a `send` there in the order it was
/// written.
#[test]
fn a_send_through_the_send_socket_reaches_the_session_in_order() {
    let setup = Setup::new("sendsock");
    reading_two_messages(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let sends = setup.root.join("sends");
    config.send_dir = Some(sends.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));
    let socket = sends.join(key);
    assert!(socket.exists(), "no send socket at {}", socket.display());
    assert!(
        !socket.starts_with(setup.job_dir(key)),
        "the send socket is in the job's own directory"
    );

    // Both are accepted before either is answered.
    let first = builtin::post(&socket, "first").unwrap();
    let second = builtin::post(&socket, "second").unwrap();
    assert_eq!(first.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(second.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: Vec<String> = fs::read_to_string(setup.bin("claude.read"))
        .unwrap()
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["message"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(read, ["first", "second"]);
    assert!(!socket.exists(), "the send socket outlives the run");
}

/// `[hosts.<name>] send_mid_run` false: a local runner answers `ended` too,
/// and nothing reaches the session.
#[test]
fn a_local_runner_with_send_mid_run_off_answers_ended() {
    let setup = Setup::new("sendoff");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config).with_send_mid_run(false);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Ended);
    runner.stop(key).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
}

/// A check given a slot runs in that slot's own checkout at the commit it
/// checks, with `{slot_dir}` filled; a later check in the same slot runs in
/// the same path. What a check left in the checkout, a new file and a
/// changed tracked one, is gone for the next, and the slot's build
/// directory, outside the checkout, is kept.
#[test]
fn a_check_runs_in_its_slots_checkout_which_is_cleaned_and_keeps_its_build_directory() {
    let setup = Setup::new("slot-checkout");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "pwd\n\
         git rev-parse HEAD\n\
         echo \"target $CARGO_TARGET_DIR\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         if ! git diff --quiet; then echo 'saw a change'; fi\n\
         if [ -e \"$CARGO_TARGET_DIR/built\" ]; then echo 'build kept'; fi\n\
         mkdir -p \"$CARGO_TARGET_DIR\" && touch \"$CARGO_TARGET_DIR/built\"\n\
         echo left > left.txt\n\
         echo changed >> lib.rs\n",
    );
    let runner = LiveJobRunner::new(config);
    let check = |key: &str, slot: u32| {
        let spec = JobSpec {
            models: None,
            head: Some(CommitSha(head.clone())),
            worktree: lane.clone(),
            slot: Some(slot),
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        fs::read_to_string(runner.result(&job).unwrap().log).unwrap()
    };
    let worktrees = setup.root.join("worktrees");
    let first = check("t-3-check-1-1", 1);
    let second = check("t-3-check-2-1", 2);
    let again = check("t-3-check-3-1", 1);
    let slot = |n: u32| worktrees.join(format!(".slots/example/widgets/{n}"));
    let target = |n: u32| worktrees.join(format!(".cache/example/widgets/slot-{n}/target"));
    let first: Vec<&str> = first.lines().collect();
    assert_eq!(Path::new(first[0]), fs::canonicalize(slot(1)).unwrap());
    assert_eq!(first[1], head);
    assert_eq!(first[2], format!("target {}", target(1).display()));
    assert_eq!(first.len(), 3, "{first:?}");
    let second: Vec<&str> = second.lines().collect();
    assert_eq!(Path::new(second[0]), fs::canonicalize(slot(2)).unwrap());
    let again: Vec<&str> = again.lines().collect();
    assert_eq!(again[0], first[0]);
    assert_eq!(again[1..], [head.as_str(), first[2], "build kept"]);
    // The lane's own worktree is left as it was.
    assert!(!lane.join("left.txt").exists());
}

/// Two checks that run at once, in slots 1 and 2, run in two different
/// checkouts, and a check that later reuses slot 1 runs in slot 1's, not slot
/// 2's. The directories are those the checks' commands saw, read from what
/// they printed.
#[test]
fn two_checks_at_once_run_in_their_slots_own_checkouts() {
    let setup = Setup::new("slot-concurrent");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let up = setup.root.join("up");
    let go = setup.root.join("go");
    fs::create_dir_all(&up).unwrap();
    let mut config = setup.config();
    // Each check says it runs, then waits to be let go: while one waits the
    // other is already running.
    config.check = setup.script(
        "check.sh",
        &format!(
            "pwd\ntouch {up}/$$\nwhile [ ! -e {go} ]; do sleep 0.02; done\n",
            up = up.display(),
            go = go.display()
        ),
    );
    let runner = LiveJobRunner::new(config);
    let start = |key: &str, slot: u32| {
        let spec = JobSpec {
            head: Some(CommitSha(head.clone())),
            worktree: lane.clone(),
            slot: Some(slot),
            ..setup.spec(JobKind::Check)
        };
        runner.start(key, &spec).unwrap()
    };
    let cwd = |job: &JobHandle| {
        assert_eq!(
            runner.wait_for(job, MINUTE).unwrap(),
            Some(JobState::Succeeded)
        );
        let log = fs::read_to_string(runner.result(job).unwrap().log).unwrap();
        PathBuf::from(log.lines().next().expect("the check printed its directory"))
    };
    let first = start("t-3-check-1-1", 1);
    let second = start("t-3-check-2-1", 2);
    wait_until("both checks run at once", || {
        fs::read_dir(&up).unwrap().count() == 2
    });
    fs::write(&go, "").unwrap();
    let (first, second) = (cwd(&first), cwd(&second));
    let again = cwd(&start("t-3-check-3-1", 1));

    let slot = |n: u32| {
        fs::canonicalize(
            setup
                .root
                .join(format!("worktrees/.slots/example/widgets/{n}")),
        )
    };
    assert_ne!(first, second, "both checks ran in one checkout");
    assert_eq!(first, slot(1).unwrap());
    assert_eq!(second, slot(2).unwrap());
    assert_eq!(
        again, first,
        "the reused slot ran in another slot's checkout"
    );
    assert_ne!(again, second);
}

/// A failed check's base run uses the same slot's checkout, at the base
/// branch's tip, and the check's own changes there are gone.
#[test]
fn a_failed_checks_base_run_uses_the_same_slot() {
    let setup = Setup::new("slot-base");
    let lane = setup.repo();
    let tip = setup.advance_main();
    run_git(&lane, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo \"at $(pwd) $(git rev-parse HEAD)\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         echo left > left.txt\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head.clone())),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let checkout = fs::canonicalize(setup.root.join("worktrees/.slots/example/widgets/2")).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(
        log.contains(&format!("at {} {head}", checkout.display())),
        "{log}"
    );
    let base = setup.root.join(format!("state/{key}-base"));
    let log = fs::read_to_string(base.join("stdout")).unwrap();
    assert!(
        log.contains(&format!("at {} {tip}", checkout.display())),
        "{log}"
    );
    assert!(!log.contains("saw left.txt"), "{log}");
}

/// A failed check's rerun runs in the slot's checkout too, made ready again
/// at the commit the check tested, with `{slot_dir}` filled: not in the
/// lane's worktree at its later head, and not in a literal `{slot_dir}`.
#[test]
fn a_failed_checks_rerun_uses_the_same_slot_at_the_commit_it_checked() {
    let setup = Setup::new("slot-rerun");
    let lane = setup.repo();
    let head = run_git(&lane, &["rev-parse", "HEAD"]);
    // The lane moves on after the commit to check was named.
    run_git(
        &lane,
        &["commit", "--quiet", "--allow-empty", "-m", "later"],
    );
    let mut config = setup.config();
    config.check_env = vec!["CARGO_TARGET_DIR={slot_dir}/target".to_string()];
    config.check = setup.script(
        "check.sh",
        "echo \"at $(pwd) $(git rev-parse HEAD) $CARGO_TARGET_DIR\"\n\
         if [ -e left.txt ]; then echo 'saw left.txt'; fi\n\
         echo left > left.txt\n\
         mkdir -p \"$CARGO_TARGET_DIR\"\n\
         if [ ! -e \"$CARGO_TARGET_DIR/ran\" ]; then\n\
         touch \"$CARGO_TARGET_DIR/ran\"\n\
         echo 'test widgets::a ... FAILED'\n\
         exit 101\n\
         fi\n\
         echo 'test widgets::a ... ok'\n",
    );
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha(head.clone())),
        worktree: lane,
        slot: Some(2),
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let worktrees = setup.root.join("worktrees");
    let checkout = fs::canonicalize(worktrees.join(".slots/example/widgets/2")).unwrap();
    let target = worktrees.join(".cache/example/widgets/slot-2/target");
    let log = rerun_log(&setup, key);
    assert!(
        log.contains(&format!(
            "at {} {head} {}",
            checkout.display(),
            target.display()
        )),
        "{log}"
    );
    assert!(!log.contains("saw left.txt"), "{log}");
    assert!(!log.contains("{slot_dir}"), "{log}");
}

/// A check whose checkout cannot be made ready, here because the commit
/// it names does not exist, fails to start and runs nothing.
#[test]
fn a_check_whose_slot_checkout_cannot_be_readied_runs_no_check() {
    let setup = Setup::new("slot-bad-head");
    let lane = setup.repo();
    let mut config = setup.config();
    let ran = setup.root.join("ran");
    config.check = format!("touch {}", ran.display());
    let runner = LiveJobRunner::new(config);
    let spec = JobSpec {
        models: None,
        head: Some(CommitSha("0".repeat(40))),
        worktree: lane,
        slot: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert!(runner.start("t-3-check-1-1", &spec).is_err());
    assert!(!ran.exists());
}

/// An activation on Claude Code gets yard's permission prompt tool. Each
/// call the harness makes is put to the owner by the ask command, its input
/// shown with its secrets removed; `allow` gives the harness the input as
/// it asked it, and `deny` the ruled message with the owner's note. Two
/// prompts are two requests, and the second is asked while the first
/// waits. The MCP client's timeout is above the wait (harness.md, H12). That
/// the wait holds the idle windows is `permission::tests` and the harness's
/// `a_hold_keeps_the_idle_windows_from_firing`, on clocks the tests move.
#[test]
fn an_activation_puts_its_permission_prompts_to_the_owner() {
    let setup = Setup::new("pm");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    let socket = setup.job_dir(key).join(super::super::permission::ASK);
    // The stand-in plays the harness's side of MCP: it starts the server
    // its argv names and makes two calls at once.
    let calls = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"permission","arguments":{"tool_name":"Bash","input":{"command":"echo role-token-for-9"},"tool_use_id":"a"}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"permission","arguments":{"tool_name":"Bash","input":{"command":"rm -rf build"},"tool_use_id":"b"}}}"#,
    ];
    let pre = format!(
        "printf '%s\\n' {} | {} supervise --permission-mcp {} > \"$dir/mcp-$n.out\"\n\
         printf '%s' \"$MCP_TOOL_TIMEOUT\" > \"$dir/run-$n.mcp\"\n",
        calls.map(|call| format!("'{call}'")).join(" "),
        p(&yard_binary()),
        p(&socket),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    // The owner: allows the echo and denies the rm, with a note, each once
    // both requests have been made.
    let asked = setup.root.join("asked");
    fs::create_dir_all(&asked).unwrap();
    let ask = setup.root.join("ask.sh");
    fs::write(
        &ask,
        format!(
            "cat > {0}/$$.json\n\
             while [ \"$(ls {0} | wc -l)\" -lt 2 ]; do sleep 0.05; done\n\
             if grep -q rm {0}/$$.json; then echo '{{\"state\":\"denied\",\"note\":\"not the build\"}}'; \
             else echo '{{\"state\":\"allowed\"}}'; fi\n",
            p(&asked)
        ),
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    let permission = order.permission.as_mut().expect("an activation's order");
    assert_eq!(permission.wait_secs, 600);
    permission.ask = Some(vec!["sh".to_string(), p(&ask).to_string()]);
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(
        argv.contains("--permission-prompt-tool\nmcp__yard__permission\n"),
        "{argv}"
    );
    assert!(argv.contains("--mcp-config\n"), "{argv}");
    let timeout = fs::read_to_string(setup.bin("run-1.mcp")).unwrap();
    assert!(timeout.parse::<u64>().unwrap() > 600_000, "{timeout}");

    let mut requests: Vec<Value> = fs::read_dir(&asked)
        .unwrap()
        .map(|entry| {
            serde_json::from_str(&fs::read_to_string(entry.unwrap().path()).unwrap()).unwrap()
        })
        .collect();
    requests.sort_by_key(|request| request["input"].as_str().unwrap().to_string());
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0]["tool"], "Bash");
    let shown = requests[0]["input"].as_str().unwrap();
    assert!(!shown.contains("role-token-for-9"), "{shown}");
    assert_eq!(requests[0]["removed"], 1);
    assert_eq!(requests[1]["input"], r#"{"command":"rm -rf build"}"#);
    assert_eq!(requests[1]["removed"], 0);

    let out = fs::read_to_string(setup.bin("mcp-1.out")).unwrap();
    let replies: Vec<Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 3, "{out}");
    let answer = |id: i64| -> Value {
        let reply = replies.iter().find(|reply| reply["id"] == id).unwrap();
        let content = &reply["result"]["content"];
        assert_eq!(content.as_array().unwrap().len(), 1, "{reply}");
        assert_eq!(content[0]["type"], "text");
        serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        answer(2),
        serde_json::json!({"behavior": "allow", "updatedInput": {"command": "echo role-token-for-9"}})
    );
    assert_eq!(
        answer(3),
        serde_json::json!({"behavior": "deny", "message": "Denied by the owner: not the build. Do not \
            retry this action in another form or in parts. Say what you could not do."})
    );
    assert!(!setup.job_dir(key).join("ask").exists());
}

/// An expired request and one over the limit are told the ruled message,
/// never the owner's deny.
#[test]
fn an_unanswered_prompt_gets_the_expiry_message() {
    let setup = Setup::new("pmx");
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    let socket = setup.job_dir(key).join(super::super::permission::ASK);
    let call = |id: i64, command: &str| {
        format!(
            r#"'{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"permission","arguments":{{"tool_name":"Bash","input":{{"command":"{command}"}}}}}}}}'"#
        )
    };
    let pre = format!(
        "printf '%s\\n' {} {} | {} supervise --permission-mcp {} > \"$dir/mcp-$n.out\"\n",
        call(1, "expire"),
        call(2, "limit"),
        p(&yard_binary()),
        p(&socket),
    );
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    let ask = setup.root.join("ask.sh");
    fs::write(
        &ask,
        "if grep -q limit; then echo '{\"state\":\"over_limit\"}'; \
         else echo '{\"state\":\"expired\",\"why\":\"timeout\"}'; fi\n",
    )
    .unwrap();
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let mut order = runner.prepare(&spec).unwrap();
    order.permission.as_mut().unwrap().ask = Some(vec!["sh".to_string(), p(&ask).to_string()]);
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.launch(key, &order).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let out = fs::read_to_string(setup.bin("mcp-1.out")).unwrap();
    let message = |id: i64| -> String {
        let reply: Value = out
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|reply| reply["id"] == id)
            .unwrap();
        let answer: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(answer["behavior"], "deny");
        answer["message"].as_str().unwrap().to_string()
    };
    assert_eq!(
        message(1),
        "The owner has not answered in 10 minutes. This is not a refusal. Do not retry it in \
         this session, in this form or another; say what you could not do. It may be asked \
         again in a later session."
    );
    assert_eq!(
        message(2),
        "Too many requests are waiting for the owner; try again later. This is not a refusal. \
         Do not retry it in this session, in this form or another; say what you could not do. \
         It may be asked again in a later session."
    );
}

/// A job dir whose path is too long for the prompt socket does not start
/// the session with no prompt tool: the activation fails, and the harness
/// never runs.
#[test]
fn an_activation_that_cannot_bind_its_prompt_socket_does_not_start() {
    // The test's own root is long, whatever the temp root is: `temp_path`
    // cuts a long name, so the length comes from a dir below it.
    let setup = Setup::at(crate::testing::temp_path("live-long").join("x".repeat(100)));
    let runner = setup.runner();
    setup.record("DONE", "Asked.");
    let key = "t-0-activation-1-9";
    assert!(setup.job_dir(key).join("ask").as_os_str().len() > 120);
    let spec = JobSpec {
        models: None,
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
            compact_window_tokens: 0,
            permission_wait_secs: Some(600),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let order = runner.prepare(&spec).unwrap();
    let job = runner.launch(key, &order).unwrap();
    assert_ne!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(
        !setup.bin("claude-1.argv").exists(),
        "the session started with no way to ask the owner"
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("no permission prompt socket"), "{stderr}");
}

/// A lane job is started with no prompt tool: its order carries no
/// permission, so no request can be made for it (harness.md, H12).
#[test]
fn a_lane_job_gets_no_prompt_tool() {
    let setup = Setup::new("pml");
    let runner = setup.runner();
    setup.record("DONE", "Built.");
    let spec = setup.spec(JobKind::Build);
    assert_eq!(runner.prepare(&spec).unwrap().permission, None);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let argv = fs::read_to_string(setup.bin("claude-1.argv")).unwrap();
    assert!(!argv.contains("--permission-prompt-tool"), "{argv}");
    assert!(!argv.contains("--mcp-config"), "{argv}");
    assert!(!setup.job_dir("t-3-build-1-1").join("ask").exists());
}

#[test]
fn a_check_with_a_command_runs_it_under_the_checks_settings_with_no_base_run() {
    let setup = Setup::new("merge-check-order");
    let mut config = setup.config();
    config.check = "cargo test".to_string();
    config.check_tests = Some("cargo test --".to_string());
    config.check_env = vec!["CARGO_TARGET_DIR".to_string()];
    let runner = LiveJobRunner::new(config);
    let plain = runner.prepare(&setup.spec(JobKind::Check)).unwrap();
    let spec = JobSpec {
        models: None,
        command: Some(crate::ports::job_runner::CheckCommand::new(
            "scripts/merge-check.sh",
        )),
        ..setup.spec(JobKind::Check)
    };

    let order = runner.prepare(&spec).unwrap();

    let check = order.check.unwrap();
    let plain = plain.check.unwrap();
    assert_eq!(check.check, "scripts/merge-check.sh");
    assert_eq!(check.check_tests, None);
    assert_eq!(check.check_timeout_ms, plain.check_timeout_ms);
    assert_eq!(check.check_env, plain.check_env);
    assert_eq!(plain.check, "cargo test");
}

/// t-424: Fiber's command reviewer read a review brief's "do not edit any
/// file" literally and refused the `yard job end` it asks for. Each brief
/// of a job that only answers (the reviews, the questions pass and the
/// verify), as rendered, states the one exception beside the rule, and ends
/// with the form on stdin so no file is written.
#[test]
fn each_review_brief_states_ending_the_job_as_the_one_exception_to_its_rule() {
    let setup = Setup::new("review-exception");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    for kind in [JobKind::Behaviour, JobKind::Questions] {
        config.models.insert((kind, Tier::Normal), reviewer.clone());
    }
    let runner = LiveJobRunner::new(config);
    let review = setup.spec(JobKind::Review);
    let merge = JobSpec {
        models: None,
        merge_review: Some("This branch (t-3): Widget".to_string()),
        ..review.clone()
    };
    for (name, spec) in [
        ("review", review),
        ("behaviour", setup.spec(JobKind::Behaviour)),
        ("merge review", merge),
        ("questions", setup.spec(JobKind::Questions)),
        ("verify", setup.spec(JobKind::Verify)),
    ] {
        let prompt = runner.prepare(&spec).unwrap().prompt.unwrap();
        let rule = prompt
            .lines()
            .find(|line| line.contains("do not edit any file"))
            .unwrap_or_else(|| panic!("{name}: no rule:\n{prompt}"));
        assert!(
            rule.contains("The one exception is ending the job")
                && rule.contains("`yard job end`")
                && rule.contains("`--form -`"),
            "{name}: {rule}"
        );
        let end = prompt.split("## How to end").nth(1).unwrap();
        assert!(
            end.contains("yard job end <outcome> --form - <<'EOF'"),
            "{name}"
        );
        assert!(!end.contains("--form <file>"), "{name}");
    }
}

/// pipeline.md section 4: a node that resumes the lane's session is sent
/// its ask, its own input (the findings) and how to end, with what is new on
/// the ticket in place of the ticket and the repo docs, which the session
/// read already. A repair resumed is sent the failure first, the same way.
#[test]
fn a_resumed_node_is_sent_its_ask_its_input_what_is_new_and_how_to_end() {
    let setup = Setup::new("resumed");
    let mut config = setup.config();
    config.models.insert(
        (JobKind::Fix, Tier::Normal),
        vec![entry("example/builder", "b")],
    );
    let runner = LiveJobRunner::new(config);
    let news = "## Amendments since your last prompt\n\n- D-3-2 by surveyor: NEWS-4c1";
    let mut fix = setup.spec(JobKind::Fix);
    fix.docs = "## Repo docs\n\nDOCS-4c2".to_string();
    fix.lane.news = Some(news.to_string());
    let prompt = runner.prepare(&fix).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# Fix review findings on"), "{prompt}");
    assert!(
        prompt.contains("The widget drops its fourth item."),
        "{prompt}"
    );
    assert!(prompt.contains("NEWS-4c1"), "{prompt}");
    assert!(prompt.contains("from earlier in this session"), "{prompt}");
    assert!(prompt.contains("## How to end"), "{prompt}");
    assert!(prompt.contains("`claims`"), "{prompt}");
    assert!(!prompt.contains("It should hold three items."), "{prompt}");
    assert!(!prompt.contains("DOCS-4c2"), "{prompt}");

    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(&log, "line 1\nTAIL-4c3").unwrap();
    let mut repair = JobSpec {
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
            running: None,
        }),
        ..setup.spec(JobKind::Build)
    };
    repair.lane.news = Some(news.to_string());
    let prompt = runner.prepare(&repair).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("## The local check failed"), "{prompt}");
    assert!(prompt.contains("- `widgets::holds_three`\n"), "{prompt}");
    assert!(prompt.contains("TAIL-4c3"), "{prompt}");
    assert!(prompt.contains("NEWS-4c1"), "{prompt}");
    assert!(prompt.contains("## How to end"), "{prompt}");
    assert!(!prompt.contains("# Build"), "{prompt}");
    assert!(!prompt.contains("It should hold three items."), "{prompt}");
    assert!(!prompt.contains("{{"), "{prompt}");
}

/// pipeline.md section 4: a job of the lane's session runs with its window
/// in the harness's environment, and when the harness compacts the session
/// the supervisor gives it the brief again, word for word.
#[test]
fn a_lane_job_compacts_at_its_window_and_is_given_its_brief_after_a_compaction() {
    let setup = Setup::new("restore");
    let stream = recorded("clean-end.stdout");
    let (result, before): (Vec<&str>, Vec<&str>) = stream
        .lines()
        .partition(|line| line.contains("\"type\":\"result\""));
    let compacted = recorded("compaction.stdout")
        .lines()
        .find(|line| line.contains("\"compact_boundary\""))
        .unwrap()
        .to_string();
    fs::write(
        setup.bin("claude.before"),
        before.join("\n") + "\n" + &compacted + "\n",
    )
    .unwrap();
    fs::write(setup.bin("claude.after"), result.join("\n") + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "printf '%s' \"${CLAUDE_CODE_AUTO_COMPACT_WINDOW-unset}\" > \"$dir/claude.window\"\n\
         printf '%s\\n' \"$@\" > \"$dir/claude.args\"\n\
         cat \"$dir/claude.before\"\n\
         IFS= read -r m\n\
         printf '%s\\n' \"$m\" > \"$dir/claude.read\"\n\
         printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n\
         cat \"$dir/claude.after\"\n\
         exit 0\n",
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let mut spec = setup.spec(JobKind::Build);
    spec.lane.restore = Some("## Ticket t-3\n\nRESTORE-5d1".to_string());
    spec.lane.compact_window_tokens = Some(120_000);
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );

    assert_eq!(
        fs::read_to_string(setup.bin("claude.window")).unwrap(),
        "120000"
    );
    // The harness keeps the session's file for `[jobs] session_keep_days`.
    let args = fs::read_to_string(setup.bin("claude.args")).unwrap();
    let args: Vec<&str> = args.lines().collect();
    let at = args.iter().position(|arg| *arg == "--settings").unwrap();
    assert_eq!(args[at + 1], "{\"cleanupPeriodDays\":60}", "{args:?}");
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    let text = read["message"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("compacted"), "{text}");
    assert!(text.ends_with("## Ticket t-3\n\nRESTORE-5d1"), "{text}");
    // Given mid-run: no extra turn.
    assert_eq!(setup.runs(), 1);
}

/// pipeline.md section 4: a `continue` node's pick takes the session's
/// model ahead of the list's order while it may run, at any effort, and
/// gives the session up only when quota bars it.
#[test]
fn a_continue_node_prefers_the_sessions_model_while_it_has_quota() {
    let setup = Setup::new("session-pick");
    let list = vec![entry("example/a-1", "a"), entry("example/b-1", "b")];
    let mut spec = setup.spec(JobKind::Fix);
    spec.lane.session_model = Some("example/b-1:high".to_string());
    let pick = pick_from(&list, &spec);
    let chosen = pick.chosen.unwrap();
    assert_eq!(chosen.model, "example/b-1");
    assert_eq!(
        pick.skipped,
        [(
            "example/a-1".to_string(),
            "the lane's session runs on example/b-1".to_string()
        )]
    );

    spec.quota
        .out
        .insert("p-b".to_string(), "p-b depleted until 12:00".to_string());
    let pick = pick_from(&list, &spec);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");

    // A session whose model the list does not hold: the list's order.
    spec.quota.out.clear();
    spec.lane.session_model = Some("example/c-1".to_string());
    assert_eq!(pick_from(&list, &spec).chosen.unwrap().model, "example/a-1");
}

/// A timed-out check's group is gone when `kill_group` returns, not only its
/// leader. A member that cannot go yet is forced here: a zombie in the group,
/// whose parent (this test) has not reaped it, stays a member however often it
/// is killed, so `kill_group` must still be waiting after the leader is
/// reaped, and return once the member is reaped.
#[test]
fn kill_group_waits_for_a_member_that_outlives_the_leader() {
    use std::os::unix::process::CommandExt;
    let mut leader = crate::testing::command("sleep")
        .arg("100")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = leader.id();
    let mut member = crate::testing::command("true")
        .process_group(pid as i32)
        .spawn()
        .unwrap();
    // Wait without reaping, so `member` stays a zombie in the group.
    let until = Instant::now() + Duration::from_secs(60);
    while !member_is_zombie(member.id()) {
        assert!(Instant::now() < until, "the member never exited");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(group_alive(pid as i32), "no group to kill");
    let (done, returned) = std::sync::mpsc::channel();
    let killer = thread::spawn(move || {
        kill_group(pid, Some(&mut leader));
        done.send(()).unwrap();
    });
    assert!(
        returned.recv_timeout(Duration::from_millis(1500)).is_err(),
        "kill_group returned while a member of the group remained"
    );
    member.wait().unwrap();
    returned
        .recv_timeout(Duration::from_secs(30))
        .expect("kill_group did not return once the group was empty");
    killer.join().unwrap();
    assert!(!group_alive(pid as i32), "group still alive");
}

fn member_is_zombie(pid: u32) -> bool {
    let out = crate::testing::command("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().starts_with('Z')
}

/// The wait for a group to empty does not give up at `STOP_WAIT`: a member
/// that stays past it must still be waited for.
#[test]
fn wait_until_gone_outlasts_the_stop_wait() {
    let gone_at = Instant::now() + STOP_WAIT + Duration::from_millis(300);
    wait_until_gone(|| Instant::now() < gone_at);
    assert!(
        Instant::now() >= gone_at,
        "returned while a member remained"
    );
}

/// Set by the leader test below for the process it starts under `setsid`.
const LEADER_CHILD: &str = "YARD_TEST_RUNNER_LEADER_CHILD";

/// A session leader ending its session returns at once, not after `STOP_WAIT`.
#[test]
fn end_session_returns_when_only_the_leader_is_left() {
    use std::os::unix::process::CommandExt;
    let module = module_path!().split_once("::").unwrap().1;
    let child = format!("{module}::a_session_leader_ends_its_session");
    let mut command = crate::testing::command(std::env::current_exe().unwrap());
    command
        .args(["--exact", child.as_str(), "--test-threads=1"])
        .env(LEADER_CHILD, "1");
    // SAFETY: setsid is async-signal-safe and touches no memory.
    unsafe { command.pre_exec(|| Ok(()).inspect(|_| _ = libc::setsid())) };
    let out = command.output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the leader counted itself\n{text}");
    assert!(text.contains("1 passed"), "the child ran nothing: {text}");
}

/// The child of the test above. Without [`LEADER_CHILD`] it passes at once.
#[test]
fn a_session_leader_ends_its_session() {
    // hermetic: the test above sets it for this child.
    if std::env::var_os(LEADER_CHILD).is_none() {
        return;
    }
    let mut sleeper = crate::testing::command("sleep").arg("30").spawn().unwrap();
    let start = Instant::now();
    let _ = end_session(std::process::id() as i32, SIGTERM, false, STOP_WAIT);
    let took = start.elapsed();
    let _ = sleeper.wait();
    assert!(took < Duration::from_millis(500), "took {took:?}");
}

/// A timeout kill of a job that exits on TERM ends within 500 ms of a job that
/// ends by itself at the same moment.
#[test]
fn a_timeout_kill_of_a_term_responsive_job_returns_at_once() {
    let run = |name: &str, check: &str, timeout_ms: u64| {
        let setup = Setup::new(name);
        let mut config = setup.config();
        config.check = check.to_string();
        config.check_timeout = Duration::from_millis(timeout_ms);
        let runner = LiveJobRunner::new(config);
        let start = Instant::now();
        let spec = setup.spec(JobKind::Check);
        let job = runner.start("t-3-check-1-1", &spec).unwrap();
        runner.wait_for(&job, wait::bound()).unwrap();
        start.elapsed()
    };
    let by_itself = run("check-ends-itself", "sleep 0.2", 30_000);
    let killed = run("check-timeout-fast", "sleep 30 & wait", 200);
    let extra = killed.saturating_sub(by_itself);
    assert!(extra.as_millis() < 500, "the kill took {extra:?} more");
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

/// t-540: a build job whose change is badly formatted ends with the repo's
/// `format` run in its worktree, so the commit yard makes of its work holds
/// the formatting and the check's formatter check passes on it.
#[test]
fn a_build_jobs_change_is_formatted_before_yard_commits_it() {
    let setup = Setup::new("format-uncommitted");
    let lane = format_lane(&setup, "");
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.check = STAND_IN_FORMAT_CHECK.to_string();
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let order = runner.prepare(&spec).unwrap();
    assert_eq!(order.format.as_deref(), Some(STAND_IN_FORMAT));
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert_eq!(
        log.trim(),
        "built",
        "a format run that went well says nothing"
    );

    // As the conductor does after a build: commit what the job left.
    let git = LiveGit::new(setup.root.join("clones"), setup.root.join("worktrees"));
    let worktree = crate::ports::git::Git::worktree(&git, "example/widgets", TicketId(3)).unwrap();
    crate::ports::git::Git::commit(&git, &worktree, "t-3: Add the widget").unwrap();
    assert_eq!(
        run_git(&lane, &["show", "HEAD:lib.rs"]),
        "pub fn widget() -> u8 { 3 }"
    );

    let check = JobSpec {
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start("t-3-check-1-1", &check).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
}

/// D-540-1: a job that committed its badly formatted change itself has the
/// formatting amended into that commit, so its change stays one commit and
/// nothing is left for yard to commit.
#[test]
fn a_jobs_own_commit_is_amended_with_the_formatting() {
    let setup = Setup::new("format-committed");
    let lane = format_lane(
        &setup,
        "git add lib.rs && git commit --quiet -m 'the widget'",
    );
    let base = run_git(&lane, &["rev-parse", "HEAD"]);
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    assert_eq!(run_git(&lane, &["status", "--porcelain"]), "");
    assert_eq!(run_git(&lane, &["rev-parse", "HEAD~1"]), base);
    assert_eq!(run_git(&lane, &["log", "-1", "--format=%s"]), "the widget");
    assert_eq!(
        run_git(&lane, &["show", "HEAD:lib.rs"]),
        "pub fn widget() -> u8 { 3 }"
    );
}

/// D-540-1: a format command that fails leaves one line in the job's log
/// and the change as the job left it; the job still succeeds.
#[test]
fn a_failed_format_is_one_line_in_the_jobs_log_and_fails_nothing() {
    let setup = Setup::new("format-failed");
    let lane = format_lane(&setup, "");
    let mut live = setup.config();
    live.format = Some("echo 'error: expected item' >&2; exit 1".to_string());
    let runner = LiveJobRunner::new(live);
    let spec = JobSpec {
        worktree: lane.clone(),
        ..setup.spec(JobKind::Build)
    };
    let job = runner.start("t-3-build-1-1", &spec).unwrap();
    let state = runner.wait(&job).unwrap();
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert_eq!(state, JobState::Succeeded, "{log}");
    let last = log.trim_end().lines().next_back().unwrap();
    assert!(
        last.starts_with("yard: the repo's format command")
            && last.ends_with("exit 1: error: expected item"),
        "{log}"
    );
    assert_eq!(
        fs::read_to_string(lane.join("lib.rs")).unwrap(),
        "pub fn   widget()   -> u8 { 3 }\n"
    );
}

/// Only the author's jobs format: a review's order, and a merge repair's,
/// carry no `format`.
#[test]
fn only_build_and_fix_jobs_are_ordered_to_format() {
    let setup = Setup::new("format-kinds");
    let mut live = setup.config();
    live.format = Some(STAND_IN_FORMAT.to_string());
    live.models.insert(
        (JobKind::Fix, Tier::Normal),
        live.models[&(JobKind::Build, Tier::Normal)].clone(),
    );
    let runner = LiveJobRunner::new(live);
    let ordered = |spec: JobSpec| runner.prepare(&spec).unwrap().format;
    assert_eq!(
        ordered(setup.spec(JobKind::Fix)).as_deref(),
        Some(STAND_IN_FORMAT)
    );
    assert_eq!(ordered(setup.spec(JobKind::Review)), None);
    assert_eq!(ordered(setup.spec(JobKind::Check)), None);
    let merge = JobSpec {
        conflict: Some(super::super::MergeConflict {
            main: CommitSha("abc".to_string()),
            files: vec!["lib.rs".to_string()],
            generated: Vec::new(),
        }),
        ..setup.spec(JobKind::Fix)
    };
    assert_eq!(ordered(merge), None);
}

/// repos.md, "A repo's own briefs": a job of a repo whose `briefs` holds a
/// `build.md` gets that file, a repo without one gets `[jobs] briefs`', and
/// an edit to the file reaches the next job's brief with no restart.
#[test]
fn a_repo_with_its_own_build_brief_gets_it_and_an_edit_reaches_the_next_job() {
    let setup = Setup::new("own-briefs");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("build.md"), "# OWN-1 {{ticket}}\n\n{{brief}}\n").unwrap();
    let mut config = setup.config();
    let shared = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&shared, Some(&own));
    config.models.insert(
        (JobKind::Fix, Tier::Normal),
        vec![entry("example/builder", "b")],
    );
    let repo = LiveJobRunner::new(config);
    let other = setup.runner();
    let build = setup.spec(JobKind::Build);

    let prompt = repo.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# OWN-1 t-3"), "{prompt}");
    let prompt = other.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# Build t-3"), "{prompt}");
    // A file the repo's directory lacks is `[jobs] briefs`'.
    let prompt = repo
        .prepare(&setup.spec(JobKind::Fix))
        .unwrap()
        .prompt
        .unwrap();
    assert!(prompt.starts_with("# Fix review findings on"), "{prompt}");

    fs::write(own.join("build.md"), "# OWN-2 {{ticket}}\n").unwrap();
    let prompt = repo.prepare(&build).unwrap().prompt.unwrap();
    assert!(prompt.starts_with("# OWN-2 t-3"), "{prompt}");
}

/// repos.md, "A repo's own briefs": the order of a model job carries the
/// `ending.md` brief unfilled, a repo's own winning, and an edit reaches the
/// next order with no restart; no brief text for it is written in Rust.
#[test]
fn an_order_carries_the_ending_brief_a_repo_may_own() {
    let setup = Setup::new("own-ending");
    let own = setup.root.join("own-briefs");
    fs::create_dir_all(&own).unwrap();
    let shared = fs::read_to_string(setup.config().briefs.shared.join("ending.md")).unwrap();
    let mut config = setup.config();
    let base = config.briefs.shared.clone();
    config.briefs = crate::briefs::Briefs::new(&base, Some(&own));
    let repo = LiveJobRunner::new(config);
    let other = setup.runner();
    let build = setup.spec(JobKind::Build);
    assert_eq!(repo.prepare(&build).unwrap().ending, Some(shared.clone()));
    fs::write(own.join("ending.md"), "OWN-1 {{command}}\n").unwrap();
    assert_eq!(
        repo.prepare(&build).unwrap().ending.as_deref(),
        Some("OWN-1 {{command}}\n")
    );
    assert_eq!(other.prepare(&build).unwrap().ending, Some(shared));
    fs::write(own.join("ending.md"), "OWN-2\n").unwrap();
    assert_eq!(
        repo.prepare(&build).unwrap().ending.as_deref(),
        Some("OWN-2\n")
    );
}

/// t-649: the shipped build and fix briefs name no one repo's tools or
/// paths, and say to run every test in a changed test file; yard's own
/// copies keep its advice with the same rule.
#[test]
fn the_shipped_build_and_fix_briefs_name_no_one_repos_commands() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let rule = "When you change a test file, run every test in that file, not a filtered subset.";
    for name in ["build.md", "fix.md"] {
        let shipped = fs::read_to_string(root.join("briefs").join(name)).unwrap();
        for one_repo in [
            "`cargo test <module>`",
            "`cargo test --test",
            "console/check.sh",
        ] {
            assert!(!shipped.contains(one_repo), "{name}: {one_repo}");
        }
        assert!(!shipped.contains("cargo"), "{name}");
        assert!(shipped.contains(rule), "{name}");
        let yard = fs::read_to_string(root.join("deploy/briefs/yard").join(name)).unwrap();
        assert!(yard.contains("`cargo test <module>`"), "{name}");
        assert!(yard.contains(rule), "{name}");
    }
}

/// A first pick is no fallback because a later entry's harness is refused:
/// only an entry before the one chosen is passed over (models.md, section 3).
#[test]
fn a_refused_entry_after_the_one_chosen_is_not_passed_over() {
    let setup = Setup::new("refused-after");
    let list = vec![
        harnessed_entry("example/a-1", "a", "fiber"),
        harnessed_entry("example/b-1", "b", "claude"),
    ];
    let spec = setup.spec(JobKind::Build);
    let refuses =
        |e: &Model| (e.harness.as_deref() == Some("claude")).then(|| "claude".to_string());
    let pick = pick_refused(&list, &spec, refuses);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
    assert_eq!(pick.skipped, vec![]);

    // The refused entry first is a fallback.
    let list = vec![list[1].clone(), list[0].clone()];
    let pick = pick_refused(&list, &spec, refuses);
    assert_eq!(pick.chosen.unwrap().model, "example/a-1");
    assert_eq!(pick.skipped.len(), 1);
}
