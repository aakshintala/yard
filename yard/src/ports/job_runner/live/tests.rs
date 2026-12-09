//! The live runner against a fake `delegate`: a shell script each test
//! writes and puts on the `PATH` the runner is given, so the bare name
//! `delegate` is looked up as it is in use. `run` prints `job-<n>` and keeps
//! its arguments, and its `YARD_TOKEN` (or `unset`) in `run-<n>.token`,
//! its `YARD_URL` in `run-<n>.url` and its `YARD_CONFIG` in `run-<n>.config`. `watch` prints the test's `record.json`, or exits 1 while a
//! `<id>.running` file exists. Per job, a `<id>.exit1` file makes `watch` exit
//! 1 every time, `<id>.flaky` makes it exit 1 once, and `<id>.exit2` makes it
//! fail with exit 2. `status` prints `<id>: RUNNING` while it runs, otherwise
//! `<id>: CANCELLED` once cancelled, otherwise `<id>: ` and the contents of
//! `state`. While a `hold` file exists, `run` writes its pid to `run-started`
//! and waits for a `release` file before it prints; with `hold-after` it does
//! the same after it prints. `cancel` creates `<id>.cancelled` and ends the
//! job's `<id>.running`, unless `<id>.stuck` exists.
//!
//! The text of every record ends, as a real model's does, with the
//! `STATUS: <status>` line `delegate` tells the model to end with.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use super::*;
use crate::ports::job_runner::MergeConflict;
use crate::store::{Cause, Finding, FindingState, TicketKind};
use crate::types::{CommitSha, ReviewId, TicketId, Tier};

const FAKE_DELEGATE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
case "$1" in
run|resume)
    n=$(cat "$dir/count" 2>/dev/null || echo 0)
    n=$((n + 1))
    echo "$n" > "$dir/count"
    echo "$1" > "$dir/run-$n.cmd"
    shift
    echo "$@" > "$dir/run-$n.args"
    echo "$YARD_ACTIVATION" > "$dir/run-$n.activation"
    printf '%s' "${YARD_TOKEN-unset}" > "$dir/run-$n.token"
    printf '%s' "${YARD_URL-unset}" > "$dir/run-$n.url"
    printf '%s' "${YARD_CONFIG-unset}" > "$dir/run-$n.config"
    hold() {
        echo $$ > "$dir/run-started.tmp" && mv "$dir/run-started.tmp" "$dir/run-started"
        while [ ! -f "$dir/release" ] && [ -d "$dir" ]; do sleep 0.01; done
    }
    if [ -f "$dir/hold" ]; then hold; fi
    echo "job-$n"
    if [ -f "$dir/hold-after" ]; then hold; fi
    ;;
cancel)
    : > "$dir/$2.cancelled"
    if [ ! -f "$dir/$2.stuck" ]; then rm -f "$dir/$2.running"; fi
    ;;
watch)
    echo "$@" > "$dir/watch.args"
    if [ -f "$dir/$2.running" ]; then
        echo "{\"status\":\"RUNNING\",\"progress\":{\"tokensSoFar\":$(cat "$dir/$2.tokens" 2>/dev/null || echo null)}}"
        exit 1
    fi
    if [ -f "$dir/$2.exit2" ]; then echo "delegate: unknown job" >&2; exit 2; fi
    if [ -f "$dir/$2.exit1" ]; then cat "$dir/record.json"; exit 1; fi
    if [ -f "$dir/$2.flaky" ]; then rm "$dir/$2.flaky"; cat "$dir/record.json"; exit 1; fi
    cat "$dir/record.json"
    ;;
status)
    if [ -f "$dir/$2.running" ]; then echo "$2: RUNNING"; exit 0; fi
    if [ -f "$dir/$2.cancelled" ]; then echo "$2: CANCELLED"; exit 0; fi
    echo "$2: $(cat "$dir/state")"
    ;;
*) exit 2 ;;
esac
"#;

struct Setup {
    root: PathBuf,
}

impl Setup {
    fn new(name: &str) -> Setup {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("yard-live-{}-{n}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        crate::testing::remove_at_exit(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("worktree")).unwrap();
        let delegate = root.join("bin/delegate");
        fs::write(&delegate, FAKE_DELEGATE).unwrap();
        fs::set_permissions(&delegate, fs::Permissions::from_mode(0o755)).unwrap();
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
        // The fake first, then the real `PATH` for the check's own commands.
        let real = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(self.root.join("bin")).chain(std::env::split_paths(&real)),
        );
        LiveConfig {
            yard: yard_binary(),
            delegate: PathBuf::from("delegate"),
            path: Some(path.unwrap()),
            check_env: Vec::new(),
            state: self.root.join("state"),
            briefs: Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs"),
            models,
            check: "true".to_string(),
            check_tests: None,
            base_branch: "main".to_string(),
            clones: self.root.join("clones"),
            worktrees: self.root.join("worktrees"),
            check_tmp: self.root.join("tmp"),
            check_timeout: Duration::from_secs(30),
            base_timeout: Duration::from_secs(30),
            failed_test_pattern: None,
            job_timeout: None,
            lease: None,
            harness: Harnesses::default(),
            credential_config: None,
            url: None,
            token: None,
            api_url: None,
            own_uid_sends: false,
            send_dir: None,
            cache_max_gb: None,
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

    /// What the fake `delegate watch` prints from now on: a record whose
    /// text is `text` with the status line appended. Returns that text.
    fn record(&self, status: &str, text: &str) -> String {
        let text = format!("{text}\n\nSTATUS: {status}");
        let record = serde_json::json!({
            "status": status,
            "result": {
                "status": status,
                "text": text,
                "usage": {"inputTokens": 1000, "outputTokens": 200, "cacheReadTokens": 50},
            },
        });
        fs::write(self.bin("record.json"), record.to_string()).unwrap();
        fs::write(self.bin("state"), status).unwrap();
        text
    }

    fn runs(&self) -> usize {
        fs::read_to_string(self.bin("count")).map_or(0, |n| n.trim().parse().unwrap())
    }

    fn spec(&self, kind: JobKind) -> JobSpec {
        let finding = Finding {
            id: FindingId(7),
            review: ReviewId(1),
            body: "The widget drops its fourth item.".to_string(),
            state: FindingState::Open,
            cause: Cause::TestGap,
        };
        JobSpec {
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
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
            slot: None,
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The `yard` binary, which runs the supervisor. `cargo test` builds it
/// beside the test binary's `deps` dir.
fn yard_binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let yard = exe.parent().unwrap().parent().unwrap().join("yard");
    assert!(
        yard.exists(),
        "{} is not built: run `cargo test`",
        yard.display()
    );
    yard
}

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

/// Wait for `path` to appear, failing the test after a deadline. It blocks
/// on a watch of the nearest directory above it, taken before each look.
fn wait_for_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let watch = DirWatch::new(&nearest_dir(path));
        if path.exists() {
            return;
        }
        // A directory made since the watch was taken needs a watch of its own.
        if nearest_dir(path) != watch.dir {
            continue;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "{} never appeared", path.display());
        watch.wait(left);
    }
}

/// An entry made after the watch is taken wakes it; with none, it times out.
#[test]
fn a_dir_watch_wakes_for_an_entry_made_after_it_was_taken() {
    let setup = Setup::new("dir-watch");
    let watch = DirWatch::new(&setup.root);
    assert!(!watch.wait(Duration::from_millis(20)));

    fs::write(setup.root.join("made"), "").unwrap();

    assert!(watch.wait(MINUTE));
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

const MINUTE: Duration = Duration::from_secs(60);

fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Run `git -C dir args` with a fixed identity, returning trimmed stdout.
fn run_git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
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

#[test]
fn an_activation_job_runs_its_brief_on_the_roles_model_with_yard_activation_set() {
    let setup = Setup::new("activation");
    let runner = setup.runner();
    let text = setup.record("DONE", "Closed the topic.");
    let spec = JobSpec {
        head: None,
        kind: JobKind::Activation,
        brief: "## How an activation works\n\nThe brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let key = "t-0-activation-1000-9";
    let job = runner.start(key, &spec).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    let prompt = setup.root.join(format!("state/{key}/prompt.md"));
    assert_eq!(fs::read_to_string(&prompt).unwrap(), spec.brief);
    let args = fs::read_to_string(setup.bin("run-1.args")).unwrap();
    assert!(
        args.starts_with("--model example/role:high --cwd "),
        "{args}"
    );
    let activation = fs::read_to_string(setup.bin("run-1.activation")).unwrap();
    assert_eq!(activation, "9\n");
    let token = fs::read_to_string(setup.bin("run-1.token")).unwrap();
    assert_eq!(token, "role-token-for-9");
}

#[test]
fn a_review_job_runs_through_delegate_and_its_findings_block_is_parsed() {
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
    // Once `delegate run` has ended, the whole wait goes to `delegate watch`.
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    // The wait asks `delegate watch` for at most its own timeout.
    let watched = fs::read_to_string(setup.bin("watch.args")).unwrap();
    assert_eq!(watched, "watch job-1 --timeout 60\n");
    let result = runner.result(&job).unwrap();
    let findings = vec![
        ("a.rs:1: wrong".to_string(), Cause::Implementation),
        ("a.rs:2: untested".to_string(), Cause::TestGap),
    ];
    assert_eq!(result.output, JobOutput::Review { findings });
    assert_eq!(result.tokens, Some(1200));
    assert_eq!(fs::read_to_string(&result.log).unwrap(), text);

    // The model and effort come from config; the prompt is the review brief
    // filled with the ticket.
    let state = setup.root.join("state");
    let prompt = state.join("t-3-review-1-1/prompt.md");
    let args = fs::read_to_string(setup.bin("run-1.args")).unwrap();
    let worktree = setup.root.join("worktree");
    let expected = format!(
        "--model example/reviewer:medium --cwd {} --prompt-file {}\n",
        worktree.display(),
        prompt.display()
    );
    assert_eq!(args, expected);
    let prompt = fs::read_to_string(prompt).unwrap();
    assert!(prompt.starts_with("# Review t-3\n"));
    assert!(prompt.contains("It should hold three items."));
    assert!(!prompt.contains("{{"));
}

/// A verify that leaves a finding open carries the host's reading, which
/// differs by host: the output with it cleared, after checking it was taken.
fn without_reading(mut output: JobOutput) -> JobOutput {
    if let JobOutput::Verify { open, reading, .. } = &mut output
        && !open.is_empty()
    {
        assert!(reading.take().is_some(), "an open finding takes a reading");
    }
    output
}

#[test]
fn a_verify_job_lists_the_findings_in_its_prompt_and_returns_the_open_ids() {
    let setup = Setup::new("verify");
    let runner = setup.runner();
    setup.record("DONE", "```yard-verify\n{\"open\": [7]}\n```");

    let job = runner
        .start("t-3-verify-1-1", &setup.spec(JobKind::Verify))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let open = vec![FindingId(7)];
    assert_eq!(
        without_reading(runner.result(&job).unwrap().output),
        JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open,
            new: vec![],
            surveyor: vec![],
            preexisting: vec![],
            causes: Vec::new(),
            elsewhere: Vec::new(),
        }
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(result.output, JobOutput::None);
    let kept = fs::read_to_string(&result.log).unwrap();
    assert_eq!(kept, text);
}

#[test]
fn a_review_whose_output_does_not_parse_fails_with_the_raw_text_kept() {
    for text in [
        "No findings, looks good.",
        "```yard-review\n{\"findings\": \"none\"}\n```",
        "```yard-review\n{\"findings\": [], \"approve\": true}\n```",
        // A bare string, a missing cause, or a cause a review may not give.
        "```yard-review\n{\"findings\": [\"a.rs:1: wrong\"]}\n```",
        "```yard-review\n{\"findings\": [{\"text\": \"a.rs:1: wrong\"}]}\n```",
        "```yard-review\n{\"findings\": [{\"text\": \"a.rs:1\", \"cause\": \"older\"}]}\n```",
        "```yard-review\n{\"findings\": [{\"text\": \"a.rs:1\", \"cause\": \"environment\"}]}\n```",
    ] {
        let setup = Setup::new("unparseable");
        let runner = setup.runner();
        let text = setup.record("DONE", text);
        let job = runner
            .start("t-3-review-1-1", &setup.spec(JobKind::Review))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Failed)
        );
        // Done with no block that parses: the conductor's `no_block` retry.
        let result = runner.result(&job).unwrap();
        assert!(
            matches!(result.output, JobOutput::NoBlock { .. }),
            "{:?}",
            result.output
        );
        assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
    }
}

/// review-rounds.md section 2a: a diagnosis ends with one `yard-diagnosis`
/// block. A confirmed cause needs a file, a line and a reproduction; a cause
/// not found needs what it ruled out. Anything else is no output.
#[test]
fn a_diagnosis_block_is_read_with_the_checks_of_its_verdict() {
    let diagnose = |block: &str| {
        let text = format!("Found it.\n```yard-diagnosis\n{block}\n```\nSTATUS: DONE\n");
        parse(JobKind::Diagnose, &text, &[])
    };
    assert_eq!(
        diagnose(
            "{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"src/widget.rs\", \"line\": 42, \
             \"test\": \"widget::drops_fourth_item\", \"command\": null, \"local\": true, \
             \"ci_job\": null}"
        ),
        Ok(JobOutput::Diagnosis(Diagnosis::Confirmed {
            file: "src/widget.rs".to_string(),
            line: 42,
            test: Some("widget::drops_fourth_item".to_string()),
            command: None,
            local: true,
            ci_job: None,
        }))
    );
    assert_eq!(
        diagnose("{\"verdict\": \"CAUSE NOT FOUND\", \"ruled_out\": [\"the parser: passes\"]}"),
        Ok(JobOutput::Diagnosis(Diagnosis::NotFound {
            ruled_out: vec!["the parser: passes".to_string()],
        }))
    );
    for block in [
        // No reproduction: both null, or both absent.
        "{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"a.rs\", \"line\": 1, \"test\": null, \
         \"command\": null, \"local\": true, \"ci_job\": null}",
        "{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"a.rs\", \"line\": 1, \"local\": true}",
        // No file, or no line.
        "{\"verdict\": \"CAUSE CONFIRMED\", \"line\": 1, \"test\": \"t\", \"local\": true}",
        "{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"a.rs\", \"test\": \"t\", \"local\": true}",
        // No answer to whether it fails where the local check runs: absent
        // or null is not `true`.
        "{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"a.rs\", \"line\": 1, \"test\": \"t\"}",
        "{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"a.rs\", \"line\": 1, \"test\": \"t\", \
         \"local\": null}",
        // Nothing ruled out.
        "{\"verdict\": \"CAUSE NOT FOUND\", \"ruled_out\": []}",
        "{\"verdict\": \"CAUSE NOT FOUND\"}",
        // A verdict of another form.
        "{\"verdict\": \"confirmed\", \"file\": \"a.rs\", \"line\": 1, \"test\": \"t\"}",
    ] {
        assert!(
            matches!(diagnose(block), Err(Unparsed::NoBlock(_))),
            "{block}: {:?}",
            diagnose(block)
        );
    }
    // A worker sends the output to yardd as JSON: it reads back the same.
    let Ok(output) = diagnose("{\"verdict\": \"CAUSE NOT FOUND\", \"ruled_out\": [\"x\"]}") else {
        panic!("parses");
    };
    let json = serde_json::to_string(&output).unwrap();
    assert_eq!(serde_json::from_str::<JobOutput>(&json).unwrap(), output);
    // A diagnosis with no block at all is no output either.
    assert!(parse_output(JobKind::Diagnose, "The cause is in a.rs.", &[]).is_none());
}

/// A diagnosis job that ends done with a confirmed block with no
/// reproduction fails: the conductor parks it `job_failed` after its one
/// `no_block` retry.
#[test]
fn a_diagnosis_with_no_reproduction_fails_the_job() {
    let setup = Setup::new("diagnosis-no-repro");
    let runner = setup.runner();
    setup.record(
        "DONE",
        "```yard-diagnosis\n{\"verdict\": \"CAUSE CONFIRMED\", \"file\": \"a.rs\", \
         \"line\": 1, \"test\": null, \"command\": null, \"local\": true, \"ci_job\": null}\n```",
    );
    let job = runner
        .start("t-3-diagnose-1-1", &setup.spec(JobKind::Diagnose))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let result = runner.result(&job).unwrap();
    assert!(
        matches!(&result.output, JobOutput::NoBlock { error } if error.contains("reproduction")),
        "{:?}",
        result.output
    );
}

#[test]
fn a_job_still_running_when_the_wait_times_out_is_none() {
    let setup = Setup::new("running");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    fs::write(setup.bin("job-1.running"), "").unwrap();
    // `delegate run` has printed the id: the wait reaches `delegate watch`.
    wait_for_file(&setup.root.join("state/t-3-build-1-1/exit"));

    assert_eq!(
        runner.wait_for(&job, Duration::from_millis(10)).unwrap(),
        None
    );
    let watched = fs::read_to_string(setup.bin("watch.args")).unwrap();
    assert_eq!(watched, "watch job-1 --timeout 1\n");

    fs::remove_file(setup.bin("job-1.running")).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
}

/// An activation's cap counts the tokens a running job has used so far
/// (roles.md section 3): the live runner reads them from `delegate watch`.
#[test]
fn a_running_job_reports_its_tokens_so_far_and_an_ended_one_its_total() {
    let setup = Setup::new("running-tokens");
    let runner = setup.runner();
    setup.record("DONE", "Done.");
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    fs::write(setup.bin("job-1.running"), "").unwrap();
    wait_for_file(&setup.root.join("state/t-3-build-1-1/exit"));

    // No figure yet: none, not zero.
    assert_eq!(runner.reported_tokens(&job).unwrap(), None);
    fs::write(setup.bin("job-1.tokens"), "30584").unwrap();
    assert_eq!(runner.reported_tokens(&job).unwrap(), Some(30_584));

    // Ended: the record's input plus output.
    fs::remove_file(setup.bin("job-1.running")).unwrap();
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
        runner.wait_for(&started, MINUTE).unwrap(),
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
        runner.wait_for(&job, MINUTE).unwrap(),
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
        runner.wait_for(&job, MINUTE).unwrap(),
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
    assert_eq!(started, format!("--start-server {}\n", tmp.display()));
    assert!(!tmp.join(key).exists());
    assert!(tmp.is_dir());
}

/// No test that runs a live check reaches the machine's sccache. The tests
/// that run one, here and outside this module, run again as a child of this
/// test binary, with the machine's wrapper a stub `sccache` that logs its
/// arguments: named by `RUSTC_WRAPPER`, by the `HOME`'s cargo config, and
/// first on `PATH`. The stub is never asked to start the shared server. The
/// tests here that start a server on purpose use stubs of their own, which log
/// under their own roots, not to this test's log.
#[test]
fn no_live_check_test_starts_the_machines_sccache_server() {
    let setup = Setup::new("no-test-sccache");
    let home = setup.root.join("home");
    let stub = setup.root.join("stub/sccache");
    setup.stub(&stub);
    fs::create_dir_all(home.join(".cargo")).unwrap();
    fs::write(
        home.join(".cargo/config.toml"),
        format!(
            "[build]\nrustc-wrapper = {:?}\n",
            stub.display().to_string()
        ),
    )
    .unwrap();
    let real = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(stub.parent().unwrap().to_path_buf()).chain(std::env::split_paths(&real)),
    )
    .unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "cli::tests::run_wires_the_live_adapters_from_the_config",
            "worker::tests::",
            "ports::job_runner::live::tests::",
            "--skip",
            "no_live_check_test_starts_the_machines_sccache_server",
        ])
        .env("PATH", path)
        .env("HOME", &home)
        .env("RUSTC_WRAPPER", &stub)
        .env_remove("CARGO_HOME")
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("test cli::tests::run_wires_the_live_adapters_from_the_config ... ok"),
        "{stdout}"
    );
    let log = fs::read_to_string(setup.root.join("sccache.log")).unwrap_or_default();
    assert!(!log.contains("--start-server"), "{log}");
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
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let exit = fs::read_to_string(setup.root.join(format!("state/{key}/exit"))).unwrap();
    assert_eq!(exit, "timeout");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("yard: the check timed out after 0.2 s"));
    assert!(!setup.root.join("tmp").join(key).exists());
}

/// Contract test: every `delegate` record field this adapter reads, checked
/// against the record shape `delegate` documents. A field `delegate` renames
/// or drops shows up here.
#[test]
fn the_record_fields_read_are_these_and_the_documented_record_has_them() {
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
            "/result/backend",
            "/result/durationMs",
            "/progress/tokensSoFar"
        ]
    );
    let documented = r#"{"status":"DONE","result":{"status":"DONE","text":"Renamed the helper in 4 files.\n\nSTATUS: DONE","sessionId":"7c1e0a52-3b9f-4e0c-9a55-0d6f1b2c8e41","backend":"cursor","model":"model-id","usage":{"inputTokens":18234,"outputTokens":1207,"cacheReadTokens":9100,"cacheWriteTokens":0},"costUsd":0.0148,"costEstimated":true,"durationMs":84213,"jobId":"d2f4a8e6-51c7-4b3a-8f90-6e1a7c3b5d02"},"supervisorPid":48213}"#;
    // A job still running has the `progress` part, an ended one the `result`.
    let running = r#"{"status":"RUNNING","progress":{"lastTool":"bash","tokensSoFar":30584,"elapsedMs":60185,"phase":"running_tool"}}"#;
    let record: Value = serde_json::from_str(documented).unwrap();
    let progress: Value = serde_json::from_str(running).unwrap();
    for field in RECORD_FIELDS {
        let part = if field == PROGRESS_TOKENS {
            &progress
        } else {
            &record
        };
        assert!(part.pointer(field).is_some(), "{field} is missing");
    }

    // Those fields alone are enough for a whole result.
    let setup = Setup::new("contract");
    let only = r#"{"status":"DONE","result":{"text":"STATUS: DONE","usage":{"inputTokens":3,"outputTokens":4}}}"#;
    fs::write(setup.bin("record.json"), only).unwrap();
    let runner = setup.runner();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let result = runner.result(&job).unwrap();
    assert_eq!(result.tokens, Some(7));
    // A record with only input and output leaves the rest unknown.
    assert_eq!(
        result.usage,
        Usage {
            input_tokens: Some(3),
            output_tokens: Some(4),
            ..Usage::default()
        }
    );

    // The documented record gives all six.
    fs::write(setup.bin("record.json"), documented).unwrap();
    let job = runner
        .start("t-3-build-1-2", &setup.spec(JobKind::Build))
        .unwrap();
    runner.wait_for(&job, MINUTE).unwrap();
    assert_eq!(
        runner.result(&job).unwrap().usage,
        Usage {
            input_tokens: Some(18_234),
            output_tokens: Some(1_207),
            cache_read_tokens: Some(9_100),
            cache_write_tokens: Some(0),
            cost_usd: Some(0.0148),
            cost_estimated: Some(true),
            cost_per_session: Some(false),
            duration_ms: Some(84_213),
            ..Usage::default()
        }
    );

    // Claude Code reports a resumed session's cost so far (P-467).
    let claude = documented.replace(r#""backend":"cursor""#, r#""backend":"claude""#);
    fs::write(setup.bin("record.json"), claude).unwrap();
    let job = runner
        .start("t-3-build-1-3", &setup.spec(JobKind::Build))
        .unwrap();
    runner.wait_for(&job, MINUTE).unwrap();
    assert_eq!(
        runner.result(&job).unwrap().usage.cost_per_session,
        Some(true)
    );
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
        let sent = [FindingId(12), FindingId(14)];
        if kind == JobKind::Diagnose {
            continue;
        }
        assert!(parse_output(kind, &brief, &sent).is_some(), "{kind}");
    }
    // The diagnosis brief shows both verdicts: each example parses alone.
    let brief = fs::read_to_string(briefs.join("diagnose.md")).unwrap();
    let open = format!("```{DIAGNOSIS_BLOCK}\n");
    let examples: Vec<&str> = brief
        .match_indices(&open)
        .map(|(at, _)| &brief[at..])
        .collect();
    assert_eq!(examples.len(), 2);
    for example in examples {
        let end = open.len() + example[open.len()..].find("```").unwrap() + 3;
        let output = parse_output(JobKind::Diagnose, &example[..end], &[]);
        assert!(matches!(output, Some(JobOutput::Diagnosis(_))), "{example}");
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

/// Both review briefs compare against the repo's own base branch.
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
            prompt.contains("against `origin/develop`"),
            "{kind}: {prompt}"
        );
        assert!(!prompt.contains("{{"), "{kind}: {prompt}");
    }
}

/// A check's failed tests are read with the repo's `failed_test_pattern`.
#[test]
fn a_check_reads_its_failed_tests_with_the_repos_pattern() {
    let setup = Setup::new("failed-pattern");
    let runner = LiveJobRunner::new(LiveConfig {
        failed_test_pattern: Some(r"^\s*FAIL \[[^\]]*\] (?:\S+ )?(\S+)$".to_string()),
        ..setup.config()
    });
    let dir = setup.root.join("state").join("t-3-check-1-1");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("stdout"),
        "        PASS [   0.003s] widgets store::a\n        FAIL [   0.004s] widgets store::b\n",
    )
    .unwrap();
    assert_eq!(runner.check_failed("t-3-check-1-1").unwrap(), ["store::b"]);
}

/// The question pass runs after every claim and usually finds nothing, so its
/// brief, as `prepare` assembles it, stays short around the ticket: under 360
/// words for a `task`, which gets the two more checks and the description
/// check again, and under 220 for a `bug` or `sweep`. The description check
/// (`docs/design/descriptions.md`, section 3) is about 90 of them.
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
        let words = prompt.replace(ticket, "").split_whitespace().count();
        assert!(words < limit, "{kind:?}: {words} words");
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

/// A merge repair is a rare job with one narrow instruction: its brief
/// stays under 120 words around the ticket and names every placeholder. The
/// two `STATUS: BLOCKED` lines every status brief carries are not counted.
#[test]
fn the_merge_brief_is_short_and_names_main_and_the_files() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/merge.md");
    let brief = fs::read_to_string(path).unwrap();
    for placeholder in ["{{brief}}", "{{main}}", "{{files}}", "{{ticket}}"] {
        assert!(brief.contains(placeholder), "{placeholder}");
    }
    assert!(brief.contains("Do not delegate further."));
    let own: String = brief
        .lines()
        .filter(|line| !line.contains("STATUS: BLOCKED "))
        .collect::<Vec<_>>()
        .join("\n");
    let words = own
        .replace("{{brief}}", "")
        .replace("{{docs}}", "")
        .split_whitespace()
        .count();
    assert!(words < 120, "{words} words");
}

/// A job that builds runs each build through `yard slot run`, so it holds
/// a build slot only while it builds (repos.md section 3).
#[test]
fn the_build_fix_and_merge_briefs_name_yard_slot_run() {
    for brief in ["build", "fix", "merge"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("briefs/{brief}.md"));
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("`yard slot run --"), "{brief}");
    }
}

/// The first real run: `delegate` gave a review's text as the block, a
/// newline and `STATUS: DONE`, with no newline after it. Every kind that ends
/// in a block reads that shape.
#[test]
fn every_block_kind_reads_a_status_line_with_no_trailing_newline() {
    let sent = [FindingId(7)];
    for (kind, block, output) in [
        (
            JobKind::Review,
            "```yard-review\n{\"findings\": []}\n```",
            JobOutput::Review { findings: vec![] },
        ),
        (
            JobKind::Behaviour,
            "```yard-review\n{\"findings\": []}\n```",
            JobOutput::Review { findings: vec![] },
        ),
        (
            JobKind::Questions,
            "DESCRIPTION: ok\n```yard-questions\n{\"questions\": []}\n```",
            JobOutput::Questions {
                questions: vec![],
                description: Description::Ok,
                warning: None,
            },
        ),
        (
            JobKind::Verify,
            "```yard-verify\n{\"open\": [7]}\n```",
            JobOutput::Verify {
                quotes: Vec::new(),
                reading: None,
                open: vec![FindingId(7)],
                new: vec![],
                surveyor: vec![],
                preexisting: vec![],
                causes: Vec::new(),
                elsewhere: Vec::new(),
            },
        ),
    ] {
        let text = format!("Read it.\n\n{block}\nSTATUS: DONE");
        assert_eq!(parse_output(kind, &text, &sent), Some(output), "{kind}");
    }
}

/// A question pass's `DESCRIPTION:` line, on the line before its block,
/// reads as one of four tokens. The whitespace around each part is trimmed,
/// so `problem, after` reads as `problem,after`. A missing line or any other
/// token reads as `ok` with a warning, and the job still parses.
#[test]
fn the_description_line_reads_four_tokens_and_anything_else_is_ok_with_a_warning() {
    let block = "```yard-questions\n{\"questions\": []}\n```\nSTATUS: DONE";
    let read = |line: &str| {
        let text = format!("Read the ticket.\n\n{line}{block}");
        match parse_output(JobKind::Questions, &text, &[]) {
            Some(JobOutput::Questions {
                description,
                warning,
                ..
            }) => (description, warning),
            other => panic!("{line:?}: {other:?}"),
        }
    };
    for (line, expected) in [
        ("DESCRIPTION: ok\n", Description::Ok),
        ("DESCRIPTION: problem\n", Description::Problem),
        ("DESCRIPTION: after\n", Description::After),
        ("DESCRIPTION: problem,after\n", Description::Both),
        // Trimmed around each token.
        ("DESCRIPTION:  problem, after \n", Description::Both),
    ] {
        assert_eq!(read(line), (expected, None), "{line:?}");
    }
    for line in [
        "",
        "DESCRIPTION: fine\n",
        "DESCRIPTION: after,problem\n",
        "DESCRIPTION: problem\nSomething else.\n",
        // Not on the line just before the block.
        "DESCRIPTION: problem\n\n",
        "DESCRIPTION: problem\n\n\n",
    ] {
        let (description, warning) = read(line);
        assert_eq!(description, Description::Ok, "{line:?}");
        let warning = warning.unwrap_or_else(|| panic!("{line:?}: no warning"));
        assert!(warning.contains("DESCRIPTION:"), "{warning}");
    }
}

/// Both question briefs carry the description check of
/// `docs/design/descriptions.md` section 3 word for word, and the brief
/// asks for the `DESCRIPTION:` line before the block.
#[test]
fn the_question_briefs_carry_the_description_check_word_for_word() {
    let doc = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/design/descriptions.md");
    let doc = fs::read_to_string(doc).unwrap();
    let check = doc
        .lines()
        .find_map(|line| line.strip_prefix("> Does the ticket say"))
        .map(|rest| format!("Does the ticket say{rest}"))
        .unwrap();
    for name in ["questions.md", TASK_QUESTIONS_BRIEF] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("briefs")
            .join(name);
        let brief = fs::read_to_string(path).unwrap();
        assert!(brief.contains(&check), "{name}");
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/questions.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains("DESCRIPTION: ok\n```yard-questions\n"));
}

/// A verify job may only report the findings it was sent. An id it was not
/// sent fails the job, and the raw text stays in its log.
#[test]
fn a_verify_naming_a_finding_it_was_not_sent_fails_and_keeps_the_text() {
    for (text, expected) in [
        ("```yard-verify\n{\"open\": [999]}\n```", JobState::Failed),
        (
            "```yard-verify\n{\"open\": [7, 999]}\n```",
            JobState::Failed,
        ),
        ("```yard-verify\n{\"open\": []}\n```", JobState::Succeeded),
    ] {
        let setup = Setup::new("verify-unknown");
        let text = setup.record("DONE", text);
        let key = "t-3-verify-1-1";
        let job = setup
            .runner()
            .start(key, &setup.spec(JobKind::Verify))
            .unwrap();
        // A new runner reads the findings sent from the job dir.
        let runner = setup.runner();
        assert_eq!(runner.find(key).unwrap(), Some(job.clone()));

        assert_eq!(runner.wait_for(&job, MINUTE).unwrap(), Some(expected));
        let result = runner.result(&job).unwrap();
        assert_eq!(fs::read_to_string(&result.log).unwrap(), text);
        if expected == JobState::Failed {
            assert_eq!(result.output, JobOutput::None);
        }
    }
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
    let shell = ["PWD", "OLDPWD", "SHLVL", "_", "CARGO_PKG_NAME", "TMPDIR"];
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

/// `delegate watch` exits 1 on a timeout, and that alone does not mean the
/// job runs: its state decides.
#[test]
fn a_watch_that_exits_1_is_read_through_the_jobs_state() {
    let setup = Setup::new("watch-exit");
    let runner = setup.runner();
    setup.record("ERROR", "The supervisor died.");
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();

    // Exit 1 and the job still runs.
    fs::write(setup.bin("job-1.running"), "").unwrap();
    assert_eq!(runner.wait_for(&job, MINUTE).unwrap(), None);
    fs::remove_file(setup.bin("job-1.running")).unwrap();

    // Exit 1 and the job has ended in between: watched again, which returns
    // the record, and the job failed.
    fs::write(setup.bin("job-1.flaky"), "").unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );

    // Exit 1 every time though the job ended: an error, not a wait forever.
    fs::write(setup.bin("job-1.exit1"), "").unwrap();
    let error = runner.wait(&job).unwrap_err().to_string();
    assert_eq!(
        error,
        "job_runner: delegate watch job-1: exit Some(1) though the job is ERROR"
    );
    fs::remove_file(setup.bin("job-1.exit1")).unwrap();

    // Any other exit code is an error carrying delegate's message.
    fs::write(setup.bin("job-1.exit2"), "").unwrap();
    let error = runner.wait_for(&job, MINUTE).unwrap_err().to_string();
    assert_eq!(
        error,
        "job_runner: delegate watch job-1: delegate: unknown job"
    );
}

/// A second supervisor for a job dir another one holds exits at once.
fn second_supervisor_is_refused(setup: &Setup, key: &str) {
    let dir = setup.root.join("state").join(key);
    let marker = setup.root.join("second-ran");
    let status = Command::new(yard_binary())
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
        runner.wait_for(&job, MINUTE).unwrap(),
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
    Command::new("kill").args(["-KILL", pid]).status().unwrap();
}

/// Whether the process `pid` runs and is not a zombie.
fn running(pid: &str) -> bool {
    process_start(pid.trim().parse().unwrap()).is_some()
}

/// `wait_gone` blocks while the process runs and returns once it ends.
#[test]
fn wait_gone_returns_only_once_the_process_has_ended() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    assert!(!super::wait_gone(pid, Duration::from_millis(50)).unwrap());

    drop(child.stdin.take());
    assert!(super::wait_gone(pid, MINUTE).unwrap());
    child.wait().unwrap();
    assert!(super::wait_gone(pid, MINUTE).unwrap());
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
    let status = Command::new(yard_binary())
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

/// Finding 2: the supervisor of a model job dies after `delegate run`
/// printed the job id. Recovery cancels that `delegate` job and reports
/// failure only once `delegate` says it has stopped.
#[test]
fn a_model_job_whose_supervisor_died_is_cancelled_before_it_is_reported_failed() {
    let setup = Setup::new("model-supervisor-killed");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("hold-after"), "").unwrap();
    fs::write(setup.bin("job-1.running"), "").unwrap();
    fs::write(setup.bin("job-1.stuck"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    kill_supervisor(&setup, key);

    // `delegate cancel` leaves the job running: no failure is reported, and
    // nothing is recorded that would let another job start.
    let error = runner.wait_for(&job, MINUTE).unwrap_err().to_string();
    assert_eq!(
        error,
        "job_runner: delegate job job-1 still runs after cancel"
    );
    let exit = setup.root.join(format!("state/{key}/exit"));
    assert!(!exit.exists());

    fs::remove_file(setup.bin("job-1.stuck")).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(setup.bin("job-1.cancelled").exists());
    assert_eq!(fs::read_to_string(&exit).unwrap(), "lost");
}

/// Finding 3: a job dir that already exists keeps its inputs. A start with
/// another spec, here after a runner died between writing the inputs and
/// launching the supervisor, only reads them.
#[test]
fn an_existing_job_dirs_inputs_are_never_rewritten() {
    let setup = Setup::new("inputs-kept");
    setup.record("DONE", "```yard-verify\n{\"open\": [7]}\n```");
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
    // The job runs with the inputs first written: 7 may be reported open.
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let open = vec![FindingId(7)];
    assert_eq!(
        without_reading(runner.result(&job).unwrap().output),
        JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open,
            new: vec![],
            surveyor: vec![],
            preexisting: vec![],
            causes: Vec::new(),
            elsewhere: Vec::new(),
        }
    );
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
        let status = Command::new(yard_binary())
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

/// Finding 4: when the temp dir still cannot be removed, here because the
/// check locked the dir that holds it, the job fails and says why.
#[test]
fn a_temp_dir_that_cannot_be_removed_fails_the_check() {
    let setup = Setup::new("check-tmp-stuck");
    let mut config = setup.config();
    config.check = "chmod 555 \"$TMPDIR/..\"".to_string();
    let key = "t-3-check-1-1";
    let runner = LiveJobRunner::new(config);
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    let state = runner.wait(&job).unwrap();
    let tmp_root = setup.root.join("tmp");
    fs::set_permissions(&tmp_root, fs::Permissions::from_mode(0o755)).unwrap();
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
    for (record, state, tokens) in cases {
        let setup = Setup::new("tokens");
        fs::write(setup.bin("record.json"), record).unwrap();
        fs::write(setup.bin("state"), "DONE").unwrap();
        let runner = setup.runner();
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(state),
            "{record}"
        );
        let result = runner.result(&job).unwrap();
        assert_eq!(result.tokens, tokens, "{record}");
        assert_eq!(fs::read_to_string(&result.log).unwrap(), "ok");
    }
}

/// Contract test: `delegate`'s documented `watch` exit codes and `status`
/// line, as the adapter reads them.
#[test]
fn the_documented_watch_exit_codes_and_status_line_are_the_ones_read() {
    let usage = "delegate watch <jobId>... [--timeout S]  (exit 1: timed out; jobs still RUNNING; exit 2: refusing to watch a job this process runs inside)";
    assert!(usage.contains(&format!(
        "exit {WATCH_TIMED_OUT}: timed out; jobs still RUNNING"
    )));
    assert_eq!(RUNNING, "RUNNING");

    // `status` prints `<id>: <STATE>` and may add detail after it, or a note
    // line before it.
    let setup = Setup::new("status-line");
    let runner = setup.runner();
    for (line, state) in [
        ("job-1: RUNNING", "RUNNING"),
        ("job-1: DONE (caller=yard; 2 files changed)", "DONE"),
        (
            "uncommitted complete tree: commit and run the gate; do not resume\njob-1: ERROR (boom)",
            "ERROR",
        ),
    ] {
        let script = format!("#!/bin/sh\ncat <<'EOF'\n{line}\nEOF\n");
        fs::write(setup.bin("delegate"), script).unwrap();
        assert_eq!(runner.job_state("job-1").unwrap(), state);
    }
}

/// Finding 5: only one block, and only as the last thing in the output,
/// counts. An example block followed by another conclusion, two blocks, or
/// text after the block is no output, so the job fails.
#[test]
fn only_a_single_block_at_the_end_of_the_output_is_accepted() {
    let sent = [FindingId(7)];
    let review = |text: &str| parse_output(JobKind::Review, text, &sent);
    let verify = |text: &str| parse_output(JobKind::Verify, text, &sent);
    let approve = Some(JobOutput::Review { findings: vec![] });
    let closed = Some(JobOutput::Verify {
        quotes: Vec::new(),
        reading: None,
        open: vec![],
        new: vec![],
        surveyor: vec![],
        preexisting: vec![],
        causes: Vec::new(),
        elsewhere: Vec::new(),
    });

    assert_eq!(
        review("Fine.\n```yard-review\n{\"findings\": []}\n```\n \n"),
        approve
    );
    assert_eq!(verify("```yard-verify\n{\"open\": []}\n```"), closed);
    // The block, blank lines, then the one status line `delegate` asks for.
    assert_eq!(
        review("Fine.\n```yard-review\n{\"findings\": []}\n```\n\nSTATUS: DONE\n"),
        approve
    );
    assert_eq!(
        verify("```yard-verify\n{\"open\": []}\n```\nSTATUS: DONE_WITH_CONCERNS"),
        closed
    );
    for text in [
        // An empty example, then a different conclusion.
        "The form is:\n```yard-review\n{\"findings\": []}\n```\nBut a.rs:1 is wrong.",
        // An example, then the real block.
        "```yard-review\n{\"findings\": []}\n```\n```yard-review\n{\"findings\": []}\n```",
        "```yard-review\n{\"findings\": []}\n```\n```text\nmore\n```",
        // Two blocks, then the status line.
        "```yard-review\n{\"findings\": []}\n```\n```yard-review\n{\"findings\": []}\n```\n\nSTATUS: DONE",
        // Text after the status line.
        "```yard-review\n{\"findings\": []}\n```\n\nSTATUS: DONE\nBut a.rs:1 is wrong.",
        // Two status lines, text before the status line, or a status line
        // that is not one word.
        "```yard-review\n{\"findings\": []}\n```\nSTATUS: DONE\nSTATUS: DONE",
        "```yard-review\n{\"findings\": []}\n```\nAlso a.rs:1.\nSTATUS: DONE",
        "```yard-review\n{\"findings\": []}\n```\nSTATUS: done, mostly",
    ] {
        assert_eq!(review(text), None, "{text}");
    }
    for text in [
        "```yard-verify\n{\"open\": []}\n```\nActually 7 is still open.",
        "```yard-verify\n{\"open\": []}\n```\n```yard-verify\n{\"open\": [7]}\n```",
        "```yard-verify\n{\"open\": []}\n```\n```yard-verify\n{\"open\": [7]}\n```\nSTATUS: DONE",
        "```yard-verify\n{\"open\": []}\n```\nSTATUS: DONE\n7 is still open.",
    ] {
        assert_eq!(verify(text), None, "{text}");
    }
}

/// Findings 6 and 7: a `DONE` record with no string text, or output that is
/// not JSON, is a failed job with the raw output kept; and a failed job with
/// valid usage keeps its token count.
#[test]
fn a_record_with_no_text_or_not_json_fails_and_keeps_the_raw_output() {
    for (record, tokens) in [
        (
            r#"{"status":"DONE","result":{"usage":{"inputTokens":3,"outputTokens":4}}}"#,
            Some(7),
        ),
        (
            r#"{"status":"DONE","result":{"text":42,"usage":{"inputTokens":3,"outputTokens":4}}}"#,
            Some(7),
        ),
        ("delegate: corrupt record <<", None),
    ] {
        let setup = Setup::new("bad-record");
        fs::write(setup.bin("record.json"), record).unwrap();
        fs::write(setup.bin("state"), "DONE").unwrap();
        let runner = setup.runner();
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Failed, "{record}");
        let result = runner.result(&job).unwrap();
        assert_eq!(result.output, JobOutput::None);
        assert_eq!(result.tokens, tokens, "{record}");
        assert_eq!(fs::read_to_string(&result.log).unwrap(), record);
    }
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

/// A verify may add findings and hold open ones for surveyor; a held finding
/// must be one it leaves open. A question pass lists its questions.
#[test]
fn a_verify_adds_findings_and_holds_undecided_ones_for_surveyor() {
    let sent = [FindingId(7), FindingId(8)];
    let verify = |text: &str| parse_output(JobKind::Verify, text, &sent);
    let block =
        "```yard-verify\n{\"open\": [7], \"new\": [\"a.rs:3: leaks\"], \"surveyor\": [7]}\n```";
    assert_eq!(
        verify(block),
        Some(JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![FindingId(7)],
            new: vec!["a.rs:3: leaks".to_string()],
            surveyor: vec![FindingId(7)],
            preexisting: vec![],
            causes: Vec::new(),
            elsewhere: Vec::new(),
        })
    );
    assert_eq!(
        verify("```yard-verify\n{\"open\": [7], \"surveyor\": [8]}\n```"),
        None
    );
    let questions = "DESCRIPTION: problem\n```yard-questions\n{\"questions\": [\"Which flag?\"]}\n```\nSTATUS: DONE";
    assert_eq!(
        parse_output(JobKind::Questions, questions, &[]),
        Some(JobOutput::Questions {
            questions: vec!["Which flag?".to_string()],
            description: Description::Problem,
            warning: None,
        })
    );
    let behaviour = "```yard-review\n{\"findings\": []}\n```";
    assert_eq!(
        parse_output(JobKind::Behaviour, behaviour, &[]),
        Some(JobOutput::Review { findings: vec![] })
    );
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
    let mut config = setup.harnessed(Via::Delegate, &["claude"]);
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

/// A verify may close a finding as older than the change; it must be one it
/// was sent, and not also left open.
#[test]
fn a_verify_names_preexisting_findings_it_was_sent_and_closes() {
    let sent = [FindingId(7), FindingId(8)];
    let verify = |text: &str| parse_output(JobKind::Verify, text, &sent);
    assert_eq!(
        verify("```yard-verify\n{\"open\": [8], \"preexisting\": [7]}\n```"),
        Some(JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![FindingId(8)],
            new: vec![],
            surveyor: vec![],
            preexisting: vec![FindingId(7)],
            causes: Vec::new(),
            elsewhere: Vec::new(),
        })
    );
    assert_eq!(
        verify("```yard-verify\n{\"open\": [], \"preexisting\": [9]}\n```"),
        None
    );
    assert_eq!(
        verify("```yard-verify\n{\"open\": [7], \"preexisting\": [7]}\n```"),
        None
    );
}

/// A verify may change the cause of a finding it was sent and name defects
/// seen elsewhere; both fields may be left out. A cause for a finding it was
/// not sent, a cause a verify may not give, or a cause on a pre-existing
/// finding fails the parse.
#[test]
fn a_verify_changes_causes_of_findings_it_was_sent_and_names_defects_elsewhere() {
    let sent = [FindingId(7), FindingId(8)];
    let verify = |text: &str| parse_output(JobKind::Verify, text, &sent);
    assert_eq!(
        verify(
            "```yard-verify\n{\"open\": [7, 8], \"causes\": {\"8\": \"test_gap\", \"7\": \
             \"environment\"}, \"elsewhere\": [\"src/a.rs:3: leaks\"]}\n```"
        ),
        Some(JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![FindingId(7), FindingId(8)],
            new: vec![],
            surveyor: vec![],
            preexisting: vec![],
            causes: vec![
                (FindingId(7), Cause::Environment),
                (FindingId(8), Cause::TestGap)
            ],
            elsewhere: vec!["src/a.rs:3: leaks".to_string()],
        })
    );
    let refused = [
        "{\"open\": [], \"causes\": {\"9\": \"test_gap\"}}",
        "{\"open\": [], \"causes\": {\"7\": \"regression\"}}",
        "{\"open\": [], \"causes\": {\"7\": \"older\"}}",
        "{\"open\": [], \"causes\": {\"7\": \"disputed\"}}",
        "{\"open\": [], \"causes\": {\"7\": \"mixed\"}}",
        "{\"open\": [8], \"preexisting\": [7], \"causes\": {\"7\": \"test_gap\"}}",
    ];
    for block in refused {
        assert_eq!(
            verify(&format!("```yard-verify\n{block}\n```")),
            None,
            "{block}"
        );
    }
}

/// A verify quotes, per finding it keeps open, the line that still shows it
/// and why the fix's test does not cover it (D-203-1). A quote for a finding
/// it was not sent, or one with no line, fails the parse.
#[test]
fn a_verify_quotes_the_line_that_still_shows_a_finding_it_keeps_open() {
    let sent = [FindingId(7)];
    let verify = |text: &str| parse_output(JobKind::Verify, text, &sent);
    let JobOutput::Verify { quotes, .. } = verify(
        "```yard-verify\n{\"open\": [7], \"quotes\": {\"7\": {\"file\": \"src/a.rs\", \
         \"line\": \"  let n = s.split(',');\", \"why\": \"split_test passes one field\"}}}\n```",
    )
    .unwrap() else {
        panic!("not a verify");
    };
    assert_eq!(
        quotes,
        [(
            FindingId(7),
            Quote {
                file: "src/a.rs".to_string(),
                line: "  let n = s.split(',');".to_string(),
                why: "split_test passes one field".to_string(),
            }
        )]
    );
    let refused = [
        "{\"open\": [], \"quotes\": {\"9\": {\"file\": \"a\", \"line\": \"b\"}}}",
        "{\"open\": [7], \"quotes\": {\"7\": {\"file\": \"a\"}}}",
    ];
    for block in refused {
        assert_eq!(
            verify(&format!("```yard-verify\n{block}\n```")),
            None,
            "{block}"
        );
    }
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

#[test]
fn stopping_a_model_job_cancels_its_delegate_job_after_delegate_run_ended() {
    let setup = Setup::new("stop-model");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("job-1.running"), "").unwrap();
    let key = "t-3-build-1-1";
    let runner = setup.runner();
    runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let exit = setup.root.join(format!("state/{key}/exit"));
    wait_for_file(&exit);

    runner.stop(key).unwrap();

    assert!(setup.bin("job-1.cancelled").exists());
    assert_eq!(fs::read_to_string(exit).unwrap().trim(), "0");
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
    let text = "```yard-review\n{\"findings\": [{\"text\": \"a.rs:1: wrong\", \
        \"cause\": \"implementation\"}]}\n```\n";
    setup.record("DONE_WITH_CONCERNS", text);

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );

    for status in ["BLOCKED", "NEEDS_CONTEXT", "ERROR"] {
        let record = serde_json::json!({ "status": status, "result": { "text": text } });
        assert_eq!(
            record_state(JobKind::Review, Some(&record), &[]),
            JobState::Failed,
            "{status}"
        );
    }
}

/// A questions job that asks ends `NEEDS_CONTEXT`: with one block holding at
/// least one question it succeeded and its questions are used, so the ticket
/// parks `questions`. No block, two, or an empty list fail (`job_failed`).
#[test]
fn a_questions_job_that_ends_needing_context_with_its_questions_succeeded() {
    let one = "```yard-questions\n{\"questions\": [\"Refuse or drop?\"]}\n```\n";
    let setup = Setup::new("questions-context");
    let mut config = setup.config();
    let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
    config
        .models
        .insert((JobKind::Questions, Tier::Normal), reviewer);
    let runner = LiveJobRunner::new(config);
    setup.record("NEEDS_CONTEXT", one);
    let key = "t-3-questions-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Questions)).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    let JobOutput::Questions { questions, .. } = runner.result(&job).unwrap().output else {
        panic!("expected questions");
    };
    assert_eq!(questions, ["Refuse or drop?"]);

    let record = |status: &str, text: &str| serde_json::json!({ "status": status, "result": { "text": format!("{text}\nSTATUS: {status}") } });
    let empty = "```yard-questions\n{\"questions\": []}\n```\n";
    let two = format!("{one}{one}");
    for (status, text, state) in [
        ("NEEDS_CONTEXT", one, JobState::Succeeded),
        ("NEEDS_CONTEXT", "I lack context.\n", JobState::Failed),
        ("NEEDS_CONTEXT", two.as_str(), JobState::Failed),
        ("NEEDS_CONTEXT", empty, JobState::Failed),
        ("DONE", empty, JobState::Succeeded),
        ("BLOCKED", one, JobState::Failed),
        ("ERROR", one, JobState::Failed),
    ] {
        assert_eq!(
            record_state(JobKind::Questions, Some(&record(status, text)), &[]),
            state,
            "{status}: {text}"
        );
    }
    // A failed one gives no output and no `no_block` retry: it parks
    // `job_failed` at once.
    assert_eq!(
        no_block(
            JobKind::Questions,
            Some(&record("NEEDS_CONTEXT", "none\n")),
            &[]
        ),
        None
    );
    // Every other kind is unchanged: a review that needs context fails.
    let review = "```yard-review\n{\"findings\": []}\n```\n";
    assert_eq!(
        record_state(JobKind::Review, Some(&record("NEEDS_CONTEXT", review)), &[]),
        JobState::Failed
    );
}

/// The conductor over the live runner and a record the harness wrote: a
/// questions job ending `NEEDS_CONTEXT` with one block holding a question
/// parks `questions` with that question; with no block, two, or an empty
/// list it parks `job_failed`. `BLOCKED` parks `job_failed` whatever it holds.
#[test]
fn a_questions_job_ending_needing_context_parks_by_what_it_wrote() {
    use crate::conductor::{Conductor, Config, Outcome, ParkReason, Step};
    use crate::ports::clock::fake::FakeClock;
    use crate::ports::git::fake::FakeGit;
    use crate::ports::github::fake::FakeGitHub;
    use crate::store::{NewTicket, Store};
    use crate::types::Timestamp;
    use std::sync::Arc;

    let one = "```yard-questions\n{\"questions\": [\"Refuse or drop?\"]}\n```\n";
    let two = format!("{one}{one}");
    let empty = "```yard-questions\n{\"questions\": []}\n```\n";
    let cases = [
        ("NEEDS_CONTEXT", one, Some(ParkReason::Questions)),
        ("NEEDS_CONTEXT", "I lack context.\n", None),
        ("NEEDS_CONTEXT", two.as_str(), None),
        ("NEEDS_CONTEXT", empty, None),
        ("BLOCKED", one, None),
    ];
    for (n, (status, text, parks)) in cases.into_iter().enumerate() {
        let setup = Setup::new(&format!("questions-park-{n}"));
        let mut config = setup.config();
        let reviewer = config.models[&(JobKind::Review, Tier::Normal)].clone();
        config
            .models
            .insert((JobKind::Questions, Tier::Normal), reviewer);
        let runner = LiveJobRunner::new(config);
        setup.record(status, text);

        let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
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
        let (github, git) = (FakeGitHub::new(), FakeGit::new());
        let conductor = Conductor {
            store: &store,
            github: &github,
            jobs: &runner,
            git: &git,
            config: Config {
                quota: Default::default(),
                holder: "lane-a".to_string(),
                host: "test-host".to_string(),
                lease: Duration::from_secs(600),
                passes: setup.root.join("passes"),
                deep_paths: Vec::new(),
                ci_start: Duration::from_secs(900),
                required_checks: Vec::new(),
                main_checks: Vec::new(),
                waits: Default::default(),
                environment_hints: Vec::new(),
                docs: Default::default(),
                merge: Default::default(),
                receipt_days: 0,
            },
        };
        let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
            panic!("{status}: {text}: expected a park");
        };
        let events = store.events(ticket).unwrap();
        let record: Vec<&str> = events.iter().map(|event| event.name.as_str()).collect();
        assert_eq!(report.step, Step::Questions, "{status}: {text}");
        match parks {
            Some(reason) => {
                assert_eq!(report.reason, reason, "{status}: {text}");
                assert!(report.seen.contains("Refuse or drop?"), "{}", report.seen);
                assert!(record.contains(&"questions.done"), "{record:?}");
            }
            None => {
                assert_eq!(report.reason, ParkReason::JobFailed, "{status}: {text}");
                assert!(!record.contains(&"questions.done"), "{record:?}");
            }
        }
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
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string(), "widgets::b".to_string()],
            failed_on_base: vec!["widgets::b".to_string()],
            exit: "exit 101".to_string(),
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
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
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
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: Vec::new(),
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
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
    let base = setup.root.join(format!("state/{key}-base"));
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "timeout");
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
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
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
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
        runner.wait_for(&job, MINUTE).unwrap(),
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
        }
    );
}

#[test]
fn an_order_carries_its_repos_timeouts_to_the_runner() {
    let setup = Setup::new("order-timeouts");
    let order = CheckOrder {
        check: "true".to_string(),
        check_tests: None,
        base_branch: "develop".to_string(),
        check_timeout_ms: 5_400_000,
        check_env: Vec::new(),
        base_timeout_ms: Some(600_000),
        failed_test_pattern: None,
        cache_max_gb: None,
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
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    // The check fails and its base run starts, and runs on.
    let base = setup.root.join(format!("state/{key}-base"));
    let deadline = Instant::now() + MINUTE;
    while !base.join("lock").exists() {
        assert!(Instant::now() < deadline, "the base run never started");
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
    }

    runner.stop(key).unwrap();
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: vec!["widgets::a".to_string()],
            exit: "exit 101".to_string(),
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
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "exit 101".to_string(),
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
        head: None,
        token: None,
        worktree: lane,
        ..setup.spec(JobKind::Check)
    };
    let job = runner.start(key, &spec).unwrap();
    let base = setup.root.join(format!("state/{key}-base"));
    let deadline = Instant::now() + MINUTE;
    while !base.join("lock").exists() {
        assert!(Instant::now() < deadline, "the base run never started");
        assert_eq!(
            runner.wait_for(&job, Duration::from_millis(20)).unwrap(),
            None
        );
    }

    // The restarted runner has `check_tests` unset.
    config.check_tests = None;
    let restarted = LiveJobRunner::new(config);
    assert_eq!(
        restarted.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(base.join("exit")).unwrap(), "stopped");
    assert!(!base.join("checkout").exists());
    let clone = setup.root.join("clones/example/widgets");
    assert!(!run_git(&clone, &["worktree", "list"]).contains("checkout"));
}

#[test]
fn a_check_that_times_out_after_naming_failing_tests_skips_the_base_and_says_it_timed_out() {
    let setup = Setup::new("check-timeout-base");
    let lane = setup.repo();
    let mut config = setup.config();
    config.check = setup.script(
        "check.sh",
        "echo 'test widgets::a ... FAILED'\n\
         if [ \"$(git rev-parse --abbrev-ref HEAD)\" = HEAD ]; then exit 101; fi\n\
         sleep 30 & wait\n",
    );
    config.check_timeout = Duration::from_secs(1);
    config.check_tests = Some(config.check.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let spec = JobSpec {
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
    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "timeout");
    // The conductor parks a timeout, so a base run would only delay it.
    assert!(!setup.root.join(format!("state/{key}-base")).exists());
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::Check {
            failed: vec!["widgets::a".to_string()],
            failed_on_base: Vec::new(),
            exit: "timeout".to_string(),
        }
    );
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
    let first = first.recv_timeout(MINUTE);
    drop(held);
    assert_eq!(
        first
            .expect("the wait blocked on the base's clone lock")
            .unwrap(),
        None
    );
    assert_eq!(
        last.recv_timeout(MINUTE)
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

#[test]
fn a_repair_brief_names_the_failed_tests_and_quotes_the_last_200_lines_of_the_check() {
    let setup = Setup::new("repair");
    let log = setup.root.join("state/t-3-check-1-1/stdout");
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    let lines: Vec<String> = (1..=250).map(|n| format!("line {n}")).collect();
    fs::write(&log, lines.join("\n")).unwrap();
    let spec = JobSpec {
        head: None,
        token: None,
        repair: Some(CheckFailure {
            tests: vec!["widgets::holds_three".to_string()],
            log: log.display().to_string(),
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

#[test]
fn a_fix_job_sent_a_conflicted_merge_gets_the_merge_brief_with_main_and_the_files() {
    let setup = Setup::new("merge");
    let spec = JobSpec {
        head: None,
        token: None,
        conflict: Some(MergeConflict {
            main: CommitSha("abc123".to_string()),
            files: vec!["src/lib.rs".to_string(), "README.md".to_string()],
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
    assert!(prompt.contains("```yard-review"));
}

/// The format the merge review brief shows must be one the parser takes: a
/// reviewer who copies it records its finding instead of failing the job.
#[test]
fn the_merge_review_brief_example_parses_and_names_the_spec_gap_cause() {
    let setup = Setup::new("review-merge-format");
    let brief = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/review-merge.md"),
    )
    .unwrap();
    assert!(brief.contains("`spec_gap`") && brief.contains("`UNDECIDED:`"));
    let example = brief
        .split("```yard-review\n")
        .nth(1)
        .and_then(|rest| rest.split("\n```").next())
        .unwrap();
    let runner = setup.runner();
    setup.record("DONE", &format!("```yard-review\n{example}\n```"));
    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
    let JobOutput::Review { findings } = runner.result(&job).unwrap().output else {
        panic!("not a review");
    };
    assert_eq!(findings.len(), 1);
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
            head: None,
            token: None,
            repair: Some(CheckFailure {
                tests: vec!["widgets::holds_three".to_string()],
                log: log.display().to_string(),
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

/// #181: a model job whose `delegate` job never ends is cancelled at the
/// timeout its order carries and fails, so the conductor parks the ticket. A
/// worker's runner sets no timeout of its own and still holds the job to the
/// order's.
#[test]
fn a_model_job_past_its_timeout_is_cancelled_and_fails() {
    let setup = Setup::new("job-timeout");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("job-1.running"), "").unwrap();
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let order = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(order.job_timeout_ms, Some(60_000));
    let worker = setup.runner();
    let key = "t-3-build-1-1";
    let job = worker.launch(key, &order).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));

    // Within the limit it runs on.
    let short = Duration::from_millis(10);
    assert_eq!(worker.wait_for(&job, short).unwrap(), None);
    assert!(!setup.bin("job-1.cancelled").exists());

    started_ago(&setup, key, 2 * MINUTE);
    assert_eq!(
        worker.wait_for(&job, short).unwrap(),
        Some(JobState::Failed)
    );
    assert!(setup.bin("job-1.cancelled").exists());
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
        super::wait_gone(pid, MINUTE).unwrap(),
        "the supervisor did not end"
    );
    started_ago(&setup, key, 2 * MINUTE);

    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert!(!setup.bin("job-1.cancelled").exists());
}

/// Review finding: the supervisor holds the job to its limit with no waiter
/// at all, as while the conductor is down.
#[test]
fn the_supervisor_cancels_a_model_job_past_its_limit_with_nobody_waiting() {
    let setup = Setup::new("job-timeout-unwatched");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("job-1.running"), "").unwrap();
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert!(!setup.root.join(format!("state/{key}/timeout")).exists());

    started_ago(&setup, key, 2 * MINUTE);

    wait_for_file(&setup.bin("job-1.cancelled"));
    assert!(setup.root.join(format!("state/{key}/timeout")).exists());
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("ran past its timeout of 60 s"), "{log}");
}

/// A pinned job runs its version's `delegate`, but the supervisor holds it to
/// its timeout with the host's own: a version that is gone, or whose
/// `delegate` cannot watch or cancel, never decides when the job stops
/// (`docs/design/worker.md`, section 9).
#[test]
fn a_pinned_jobs_timeout_cancels_it_with_the_hosts_delegate_not_its_versions() {
    let setup = Setup::new("pinned-timeout");
    setup.record("DONE", "Done.");
    fs::write(setup.bin("job-1.running"), "").unwrap();
    // A version whose `delegate` starts the job like the live one and can
    // do nothing else.
    let version = setup.root.join("tools/v1");
    fs::create_dir_all(version.join("bin")).unwrap();
    let pinned = version.join("bin/delegate");
    fs::write(
        &pinned,
        format!(
            "#!/bin/sh\ncase \"$1\" in run|resume) exec {} \"$@\" ;; esac\n\
             : > {}/used-$1\nexit 2\n",
            p(&setup.bin("delegate")),
            p(&version),
        ),
    )
    .unwrap();
    fs::set_permissions(&pinned, fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let mut order = LiveJobRunner::new(config)
        .prepare(&setup.spec(JobKind::Build))
        .unwrap();
    order.tools = Some(OrderTools {
        dir: version.clone(),
        skills: Vec::new(),
    });
    let runner = setup.runner();
    let key = "t-3-build-1-1";
    runner.launch(key, &order).unwrap();
    wait_for_file(&setup.root.join(format!("state/{key}/exit")));
    assert!(setup.bin("run-1.args").exists(), "the pinned delegate ran");

    started_ago(&setup, key, 2 * MINUTE);
    wait_for_file(&setup.bin("job-1.cancelled"));
    assert!(!version.join("used-cancel").exists());
    assert!(!version.join("used-watch").exists());
}

/// #181: a `delegate run` that hangs before it prints a job id is killed at
/// the timeout, and the job fails with the timeout in its log.
#[test]
fn a_model_job_whose_delegate_run_hangs_past_its_timeout_is_killed_and_fails() {
    let setup = Setup::new("run-timeout");
    fs::write(setup.bin("hold"), "").unwrap();
    let mut config = setup.config();
    config.job_timeout = Some(MINUTE);
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_file(&setup.bin("run-started"));
    let run = fs::read_to_string(setup.bin("run-started")).unwrap();
    started_ago(&setup, key, 2 * MINUTE);

    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert!(!running(run.trim()));
    let exit = setup.root.join(format!("state/{key}/exit"));
    assert_eq!(fs::read_to_string(exit).unwrap(), "timeout");
    let log = fs::read_to_string(runner.result(&job).unwrap().log).unwrap();
    assert!(log.contains("ran past its timeout of 60 s"), "{log}");
}

/// H2: the `no_block` retry resumes the first job's `delegate` session with
/// the short ask, as a new job under its own key. A job with no session to
/// resume fails the resume before any job dir exists, so the fresh start under
/// that key runs `delegate run`.
#[test]
fn a_resume_runs_delegate_resume_on_the_first_jobs_session() {
    let setup = Setup::new("resume");
    let runner = setup.runner();
    setup.record("DONE", "I read the diff and found nothing.\n");
    let spec = setup.spec(JobKind::Review);

    let first = runner.start("t-3-review-1-1", &spec).unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert!(runner.can_resume(&first));

    let block = "```yard-review\n{\"findings\": []}\n```\n";
    setup.record("DONE", block);
    let second = runner
        .resume("t-3-review-1-2", &first, &spec, "Reply with the block.")
        .unwrap();
    assert_eq!(second, JobHandle("t-3-review-1-2".to_string()));
    wait_for_file(&setup.root.join("state/t-3-review-1-2/exit"));
    assert_eq!(
        fs::read_to_string(setup.bin("run-2.cmd")).unwrap(),
        "resume\n"
    );
    let prompt = setup.root.join("state/t-3-review-1-2/prompt.md");
    let args = fs::read_to_string(setup.bin("run-2.args")).unwrap();
    assert_eq!(
        args,
        format!(
            "job-1 --model example/reviewer:medium --prompt-file {}\n",
            prompt.display()
        )
    );
    assert_eq!(fs::read_to_string(prompt).unwrap(), "Reply with the block.");
    assert_eq!(
        runner.wait_for(&second, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(
        runner.result(&second).unwrap().output,
        JobOutput::Review {
            findings: Vec::new()
        }
    );

    // A job that never started has no session: the resume fails and leaves no
    // job dir, so a start under the same key is a fresh `delegate run`.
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
    assert_eq!(fs::read_to_string(setup.bin("run-3.cmd")).unwrap(), "run\n");
}

/// O6: a build or fix that ends blocked on a red main says what fails there; a block
/// for another reason, or the line not last, is an ordinary failure.
#[test]
fn a_build_that_ends_blocked_on_a_red_main_says_what_fails() {
    let setup = Setup::new("main-red");
    let runner = setup.runner();
    setup.record("BLOCKED", "unused");
    let text = "The check fails as main does.\n\nSTATUS: BLOCKED main_red: ci fails on main\n";
    let record = serde_json::json!({
        "status": "BLOCKED",
        "result": { "status": "BLOCKED", "text": text },
    });
    fs::write(setup.bin("record.json"), record.to_string()).unwrap();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    wait_for_file(&setup.root.join("state/t-3-build-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(
        runner.result(&job).unwrap().output,
        JobOutput::MainRed {
            what: "ci fails on main".to_string()
        }
    );
    assert_eq!(main_red("STATUS: BLOCKED no tool\n"), None);
    assert_eq!(main_red("STATUS: BLOCKED main_red: x\nmore\n"), None);
}

/// H2: a job that ended done with no block, or one that does not parse,
/// failed only in delivering it, and its result says so. A block that parses
/// but names a finding not sent, or one twice, or a status other than done,
/// is an ordinary failure.
#[test]
fn a_done_job_with_no_block_fails_with_the_parse_error() {
    let setup = Setup::new("no-block");
    let runner = setup.runner();
    setup.record("DONE", "I read the diff and found nothing.\n");

    let job = runner
        .start("t-3-review-1-1", &setup.spec(JobKind::Review))
        .unwrap();
    wait_for_file(&setup.root.join("state/t-3-review-1-1/exit"));
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::NoBlock { error } = runner.result(&job).unwrap().output else {
        panic!("expected no block");
    };
    assert!(error.contains("yard-review"), "{error}");

    let record = |status: &str, text: &str| serde_json::json!({ "status": status, "result": { "text": text } });
    let sent = [FindingId(7)];
    let malformed = record("DONE", "```yard-review\n{\"findings\": \"one\"}\n```\n");
    let error = no_block(JobKind::Review, Some(&malformed), &sent).unwrap();
    assert!(error.contains("does not parse"), "{error}");
    let lost = serde_json::json!({ "status": "DONE" });
    assert!(no_block(JobKind::Verify, Some(&lost), &sent).is_some());

    let blocked = record("BLOCKED", "no block");
    assert_eq!(no_block(JobKind::Review, Some(&blocked), &sent), None);
    let concerns = record("DONE_WITH_CONCERNS", "no block");
    assert_eq!(no_block(JobKind::Review, Some(&concerns), &sent), None);
    let unsent = record("DONE", "```yard-verify\n{\"open\": [9]}\n```\n");
    assert_eq!(no_block(JobKind::Verify, Some(&unsent), &sent), None);
    let twice = record("DONE", "```yard-verify\n{\"open\": [7, 7]}\n```\n");
    assert_eq!(no_block(JobKind::Verify, Some(&twice), &sent), None);
    assert_eq!(
        record_state(JobKind::Verify, Some(&twice), &sent),
        JobState::Failed
    );
    let build = record("DONE", "no block");
    assert_eq!(no_block(JobKind::Build, Some(&build), &sent), None);
}

/// A reviewer now reports an unsettled behaviour as a `spec_gap` finding with
/// no `UNDECIDED:` prefix. Until RR4 the fix and verify briefs treat it as an
/// undecided finding, so a fix proposes a doc line and a verify holds a
/// user-visible one for surveyor.
#[test]
fn the_fix_and_verify_briefs_treat_a_spec_gap_finding_as_undecided() {
    for name in ["fix.md", "verify.md"] {
        let brief = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("briefs")
                .join(name),
        )
        .unwrap();
        assert!(
            brief.contains("UNDECIDED") && brief.contains("`spec_gap`"),
            "{name}"
        );
    }
}

/// parks.md section 2: each status brief carries both `STATUS: BLOCKED`
/// forms word for word. The build brief ends through `yard job end` instead.
#[test]
fn the_status_briefs_carry_both_blocked_forms() {
    let environment = "end with `STATUS: BLOCKED environment: <what failed, with the command and its last error line>`.";
    let denied = "End with `STATUS: BLOCKED denied: <the exact command> | cwd: <the directory it ran in> | refused by: <the refusal line, word for word>`.";
    for name in ["fix", "merge", "check-repair", "diagnose"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("briefs/{name}.md"));
        let brief = fs::read_to_string(path).unwrap();
        assert!(brief.contains(environment), "{name}");
        assert!(brief.contains(denied), "{name}");
    }
}

/// `docs/design/pipeline.md`, P2: the build brief ends through `yard job
/// end` with its three outcomes and asks for no `STATUS:` line.
#[test]
fn the_build_brief_ends_through_the_tool() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/build.md");
    let brief = fs::read_to_string(path).unwrap();
    assert!(brief.contains("`yard job end <outcome> --form <file>`"));
    for outcome in ["`done`", "`question`", "`blocked`"] {
        assert!(brief.contains(outcome), "{outcome}");
    }
    for field in ["`changed`", "`check`", "`left_out`", "`weakened`"] {
        assert!(brief.contains(field), "{field}");
    }
    assert!(!brief.contains("STATUS:"));
}

/// A failed job whose last line is a `STATUS: BLOCKED denied:` form gives a
/// `blocked` output; a plain `STATUS: BLOCKED` gives none, as before.
#[test]
fn a_blocked_form_gives_a_blocked_output_and_a_plain_blocked_line_none() {
    let setup = Setup::new("blocked-form");
    let runner = setup.runner();
    setup.record("BLOCKED", "");
    // The model's own last line, as it wrote it.
    let text =
        "Tried to push.\nSTATUS: BLOCKED denied: git push | cwd: /lane | refused by: no pushes";
    let record = serde_json::json!({
        "status": "BLOCKED",
        "result": {"status": "BLOCKED", "text": text},
    });
    fs::write(setup.bin("record.json"), record.to_string()).unwrap();
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let JobOutput::Blocked(blocked) = runner.result(&job).unwrap().output else {
        panic!("expected a blocked output");
    };
    assert_eq!(blocked.command.as_deref(), Some("git push"));

    let setup = Setup::new("blocked-plain");
    let runner = setup.runner();
    setup.record("BLOCKED", "The tests need a database.");
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(runner.result(&job).unwrap().output, JobOutput::None);
}

/// An `environment` result carries the reading of the host that ran the job,
/// taken where the result is read (a worker reads its own); a `denied` one
/// carries none.
#[test]
fn an_environment_result_carries_the_reading_of_the_host_that_ran_it() {
    for (line, reading) in [
        ("STATUS: BLOCKED environment: cargo killed: signal 9", true),
        (
            "STATUS: BLOCKED denied: git push | cwd: /lane | refused by: no",
            false,
        ),
    ] {
        let setup = Setup::new("blocked-reading");
        let runner = setup.runner();
        setup.record("BLOCKED", "");
        let record = serde_json::json!({
            "status": "BLOCKED",
            "result": {"status": "BLOCKED", "text": format!("Stopped.\n{line}")},
        });
        fs::write(setup.bin("record.json"), record.to_string()).unwrap();
        let job = runner
            .start("t-3-build-1-1", &setup.spec(JobKind::Build))
            .unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
            Some(JobState::Failed)
        );
        let JobOutput::Blocked(blocked) = runner.result(&job).unwrap().output else {
            panic!("expected a blocked output");
        };
        match reading {
            true => {
                let read = blocked.reading.unwrap();
                assert!(read.starts_with("available memory"), "{read}");
                assert!(read.contains("free disk"), "{read}");
            }
            false => assert_eq!(blocked.reading, None),
        }
    }
}

/// A verify that leaves a finding open carries the reading of the host that
/// ran it, whether or not it names a cause: after an `environment` unpark the
/// replacement verify omits the cause the finding keeps. One that leaves
/// none open carries none.
#[test]
fn a_verify_that_leaves_a_finding_open_carries_the_host_reading() {
    for (block, reading) in [
        (
            "{\"open\": [7], \"causes\": {\"7\": \"environment\"}}",
            true,
        ),
        ("{\"open\": [7], \"causes\": {}}", true),
        ("{\"open\": [], \"causes\": {}}", false),
    ] {
        let setup = Setup::new("verify-reading");
        let runner = setup.runner();
        let block = format!("```yard-verify\n{block}\n```");
        setup.record("DONE", &block);
        let job = runner
            .start("t-3-verify-1-1", &setup.spec(JobKind::Verify))
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
        let JobOutput::Verify { reading: read, .. } = runner.result(&job).unwrap().output else {
            panic!("expected a verify output");
        };
        match reading {
            true => assert!(read.unwrap().contains("free disk")),
            false => assert_eq!(read, None),
        }
    }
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
    setup.record(
        "DONE",
        "Looked.\n\n```yard-review\n{\"findings\": []}\n```\n",
    );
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
    let out = Command::new(&exe)
        .args(["--exact", child.as_str(), "--test-threads=1"])
        .env(YARD_CONFIG_CHILD, "1")
        .env("YARD_CONFIG", "/etc/yard/yard.toml")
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
    if std::env::var_os(YARD_CONFIG_CHILD).is_none() {
        return;
    }
    assert_eq!(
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
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
        }),
        ..setup.spec(JobKind::Activation)
    };
    let job = runner.start("t-0-activation-1000-9", &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
        kind: JobKind::Activation,
        brief: "The brief.\n".to_string(),
        activation: Some(super::super::ActivationJob {
            id: 9,
            model: "example/role:high".to_string(),
            timeout_ms: 60_000,
            token: "role-token-for-9".to_string(),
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
            head: None,
            token: token.map(|token| LaneToken(token.to_string())),
            worktree: lane,
            ..setup.spec(JobKind::Check)
        };
        let job = runner.start(key, &spec).unwrap();
        assert_eq!(
            runner.wait_for(&job, MINUTE).unwrap(),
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
/// and could fail to authenticate; the wait fails and says why. A check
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
        let waited = restarted.wait_for(&job, MINUTE);
        let base = setup.root.join("state").join(base_key(key));
        match lost {
            true => {
                let error = waited.unwrap_err().to_string();
                assert!(error.contains("lost in a restart"), "{error}");
                assert!(!base.join("lock").exists());
            }
            false => {
                assert_eq!(waited.unwrap(), Some(JobState::Failed));
                assert!(base.join("lock").exists());
            }
        }
    }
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

/// A stand-in `claude`: writes its argv, its first stdin line and the job env beside
/// itself, runs `claude.pre` when there is one, prints `claude.stdout` and `claude.stderr`, holds while `claude.hold`
/// exists, and exits with `claude.exit` (default 0).
const FAKE_CLAUDE: &str = r#"#!/bin/sh
dir=$(dirname "$0")
n=$(( $(cat "$dir/claude.count" 2>/dev/null || echo 0) + 1 ))
echo $n > "$dir/claude.count"
printf '%s\n' "$@" > "$dir/claude-$n.argv"
printf '%s %s' "$DELEGATE_JOB_ID" "$DELEGATE_JOB_CHAIN" > "$dir/claude-$n.env"
head -n 1 > "$dir/claude-$n.stdin"
[ -f "$dir/claude.pre" ] && . "$dir/claude.pre"
[ -f "$dir/claude.stdout" ] && cat "$dir/claude.stdout"
[ -f "$dir/claude.stderr" ] && cat "$dir/claude.stderr" >&2
while [ -f "$dir/claude.hold" ]; do sleep 0.05; done
exit $(cat "$dir/claude.exit" 2>/dev/null || echo 0)
"#;

/// A recorded Claude Code stream of the harness crate.
fn recorded(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("harness/tests/streams")
        .join(name);
    fs::read_to_string(path).unwrap()
}

impl Setup {
    /// The config with `example/` models served by a harness `claude`
    /// taking `via`, its program the stand-in, and a host refusing
    /// `refuse`.
    fn harnessed(&self, via: Via, refuse: &[&str]) -> LiveConfig {
        let program = self.bin("claude");
        fs::write(&program, FAKE_CLAUDE).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = self.config();
        config.harness = Harnesses {
            table: [(
                "claude".to_string(),
                Harness {
                    program: p(&program).to_string(),
                    models: vec!["example/".to_string()],
                    via,
                    carries_env: true,
                },
            )]
            .into(),
            idle_secs: 30,
            tool_idle_secs: 30,
            refuse: refuse.iter().map(ToString::to_string).collect(),
            session_log: Default::default(),
        };
        config
    }

    fn job_dir(&self, key: &str) -> PathBuf {
        self.root.join("state").join(key)
    }
}

/// A host that refuses a harness starts no job on it, on either path, and
/// its pick passes the harness's entries over.
#[test]
fn a_refused_harness_runs_no_job_on_either_path() {
    for via in [Via::Delegate, Via::Builtin] {
        let setup = Setup::new("refused");
        let runner = LiveJobRunner::new(setup.harnessed(via, &["claude"]));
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
        assert!(!setup.bin("claude.count").exists());

        // An order prepared where nothing is refused is refused at launch.
        let order = LiveJobRunner::new(setup.harnessed(via, &[]))
            .prepare(&spec)
            .unwrap();
        assert_eq!(order.harness.as_ref().unwrap().builtin, via == Via::Builtin);
        let error = runner.launch("t-3-build-1-2", &order).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("this host refuses harness claude"),
            "{error}"
        );
        assert!(!setup.job_dir("t-3-build-1-2").exists());
        assert!(!setup.bin("claude.count").exists());
        assert_eq!(setup.runs(), 0);
    }
}

/// Refusing another harness leaves this one's jobs alone, and a check
/// never has a harness to refuse.
#[test]
fn a_host_refusing_another_harness_runs_this_one() {
    let setup = Setup::new("other");
    setup.record("DONE", "built");
    let runner = LiveJobRunner::new(setup.harnessed(Via::Delegate, &["codex"]));
    let job = runner
        .start("t-3-build-1-1", &setup.spec(JobKind::Build))
        .unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 1);
}

/// `yard supervise` holds a builtin harness itself: delegate is never run,
/// and the job dir gets the session, the events and the record.
#[test]
fn a_builtin_job_is_held_by_the_supervisor() {
    let setup = Setup::new("builtin");
    fs::write(setup.bin("claude.stdout"), recorded("clean-end.stdout")).unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Succeeded)
    );
    assert_eq!(setup.runs(), 0, "delegate ran");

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
        runner.wait_for(&next, MINUTE).unwrap(),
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

/// The harness's own error message is kept in `stderr` and nowhere else
/// in the job dir.
#[test]
fn a_harness_error_is_kept_to_stderr() {
    let setup = Setup::new("harness-error");
    fs::write(setup.bin("claude.stdout"), recorded("harness-error.stdout")).unwrap();
    fs::write(setup.bin("claude.stderr"), recorded("harness-error.stderr")).unwrap();
    fs::write(setup.bin("claude.exit"), "1").unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
    let home = std::env::var("HOME").unwrap();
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
    let mut config = setup.harnessed(Via::Builtin, &[]);
    config.harness.session_log.remove = vec![r"corp-\d+".to_string()];
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let mut spec = setup.spec(JobKind::Build);
    spec.token = Some(LaneToken(lane.clone()));
    let job = runner.start(key, &spec).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let spec = setup.spec(JobKind::Review);
    let order = runner.prepare(&spec).unwrap();
    let harness = order.harness.unwrap();
    assert_eq!(harness.model, "example/reviewer");
    assert_eq!(harness.effort.as_deref(), Some("medium"));
    let job = runner.start("t-3-review-1-1", &spec).unwrap();
    runner.wait_for(&job, MINUTE).unwrap();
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
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    let until = Instant::now() + MINUTE;
    while builtin::tokens_so_far(&dir).is_none() {
        assert!(Instant::now() < until, "no usage");
        thread::sleep(Duration::from_millis(20));
    }
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
        Some(JobState::Failed)
    );
    let stderr = fs::read_to_string(setup.job_dir(key).join("stderr")).unwrap();
    assert!(stderr.contains("could not be written"), "{stderr}");
    assert!(!runner.can_resume(&job));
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
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    let until = Instant::now() + MINUTE;
    while !dir.join("session").exists() {
        assert!(Instant::now() < until, "no session");
        thread::sleep(Duration::from_millis(20));
    }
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
    let values = super::check_env_values(entries.into_iter(), Some(&path));
    assert_eq!(
        values,
        [
            ("PATH", OsString::from("/pinned")),
            ("CARGO_BUILD_JOBS", OsString::from("2"))
        ]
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

/// Wait until the job's supervisor has its `ctl` and the session has begun.
fn wait_for_session(dir: &Path) {
    let until = Instant::now() + MINUTE;
    while !dir.join("session").exists() || !dir.join("ctl").exists() {
        assert!(
            Instant::now() < until,
            "no session: {:?}",
            fs::read_to_string(dir.join("supervise.log"))
        );
        thread::sleep(Duration::from_millis(20));
    }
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
    let runner = LiveJobRunner::new(setup.harnessed(Via::Builtin, &[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_for_session(&dir);

    let refused = runner.send(&job, DECISION);
    assert!(refused.is_err(), "{refused:?}");
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
    let mut config = setup.harnessed(Via::Builtin, &[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, MINUTE).unwrap(),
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
    let mut config = setup.harnessed(Via::Builtin, &[]);
    config.own_uid_sends = true;
    let sends = setup.root.join("sends");
    config.send_dir = Some(sends.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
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
        runner.wait_for(&job, MINUTE).unwrap(),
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
    let mut config = setup.harnessed(Via::Builtin, &[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config).with_send_mid_run(false);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Ended);
    runner.stop(key).unwrap();
    runner.wait_for(&job, MINUTE).unwrap();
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
        head: Some(CommitSha("0".repeat(40))),
        worktree: lane,
        slot: Some(1),
        ..setup.spec(JobKind::Check)
    };
    assert!(runner.start("t-3-check-1-1", &spec).is_err());
    assert!(!ran.exists());
}
