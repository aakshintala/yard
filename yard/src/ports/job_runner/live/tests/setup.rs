//! The harness every live runner test shares: [`Setup`], a test's own root
//! with the stand-in `claude` ([`FAKE_CLAUDE`]) in its `bin` and the config
//! that names it; [`wait_for_file`] and its [`DirWatch`]; [`run_git`]; and the
//! helpers more than one test file uses.
//!
//! Holds: the shared harness of `live/tests/`, no tests.
//!
//! Edit it for: a helper a second test file needs.

use super::*;

/// A stand-in `claude`. Run `<n>` counts itself in `claude.count` and
/// writes beside itself its argv (`claude-<n>.argv`), its
/// `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN` (`claude-<n>.env`), its first
/// stdin line, or as many as `claude.lines` says (`claude-<n>.stdin`), its `YARD_ACTIVATION`, `YARD_TOKEN`,
/// `YARD_URL`, `YARD_CONFIG` and `RUST_TEST_THREADS` (`run-<n>.activation`,
/// `.token`, `.url`, `.config`, `.threads`; `unset` when unset) and its directory (`run-<n>.cwd`). It
/// runs `claude.pre` when there is one. While a `hold` file exists it writes
/// its pid to `run-started` and waits for a `release` file. It prints
/// `claude.stdout` when there is one, else a result line of session
/// `session-<n>` whose text is `claude.text` (a JSON string), prints
/// `claude.stderr`, holds while `claude.hold` exists, and exits with
/// `claude.exit` (default 0).
pub(super) const FAKE_CLAUDE: &str = r#"#!/bin/sh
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
printf '%s' "${BASH_MAX_OUTPUT_LENGTH-unset}" > "$dir/run-$n.output"
printf '%s' "${FORCE_PROMPT_CACHING_5M-unset}" > "$dir/run-$n.cache5m"
printf '%s' "${YARD_URL-unset}" > "$dir/run-$n.url"
printf '%s' "${YARD_CONFIG-unset}" > "$dir/run-$n.config"
printf '%s' "${RUST_TEST_THREADS-unset}" > "$dir/run-$n.threads"
pwd > "$dir/run-$n.cwd"
head -n "$(cat "$dir/claude.lines" 2>/dev/null || echo 1)" > "$dir/claude-$n.stdin"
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

pub(super) struct Setup {
    pub(super) root: PathBuf,
}

impl Setup {
    pub(super) fn new(name: &str) -> Setup {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        Setup::at(crate::testing::temp_path(&format!("live-{n}-{name}")))
    }

    pub(super) fn at(root: PathBuf) -> Setup {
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

    pub(super) fn config(&self) -> LiveConfig {
        let model = |name: &str, effort: Option<&str>| Model {
            harness: None,
            model: name.to_string(),
            effort: effort.map(str::to_string),
            family: name.to_string(),
            provider: format!("model:{name}"),
            quota_key: None,
            equal: false,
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
            check_split: None,
            check_tests: None,
            format: None,
            base_branch: "main".to_string(),
            clones: self.root.join("clones"),
            worktrees: self.root.join("worktrees"),
            check_tmp: self.root.join("tmp"),
            check_timeout: Duration::from_secs(30),
            base_timeout: Duration::from_secs(30),
            failed_test_pattern: None,
            passed_test_pattern: None,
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
            sender_uid: None,
            cache_max_gb: None,
            measure_build: false,
            test_threads: 4,
        }
    }

    /// A clone of a bare remote whose `main` has one commit, and a lane
    /// worktree on `yard/t-3` made from `origin/main`, laid out as the git
    /// adapter has them. Returns the lane's path.
    pub(super) fn repo(&self) -> PathBuf {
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
    pub(super) fn advance_main(&self) -> String {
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
    pub(super) fn script(&self, name: &str, body: &str) -> String {
        let path = self.root.join(name);
        fs::write(&path, body).unwrap();
        format!("sh {}", p(&path))
    }

    /// Name `wrapper` as the worktree's rustc wrapper, and put a stub
    /// `sccache` on the path that records its arguments and `TMPDIR` to
    /// `sccache.log`.
    pub(super) fn rustc_wrapper(&self, wrapper: &str) {
        self.cargo_config("worktree", "config.toml", wrapper);
        self.stub(&self.bin("sccache"));
    }

    /// Write `<dir>/.cargo/<file>` under the root, naming `wrapper`.
    pub(super) fn cargo_config(&self, dir: &str, file: &str, wrapper: &str) {
        let cargo = self.root.join(dir).join(".cargo");
        fs::create_dir_all(&cargo).unwrap();
        let config = format!("[build]\nrustc-wrapper = \"{wrapper}\"\n");
        fs::write(cargo.join(file), config).unwrap();
    }

    /// An executable at `path` that records its arguments and `TMPDIR` to
    /// `sccache.log`.
    pub(super) fn stub(&self, path: &Path) {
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
    pub(super) fn check_log(&self, check: &str) -> Option<String> {
        let mut config = self.config();
        config.check = check.to_string();
        let runner = LiveJobRunner::new(config);
        let job = runner
            .start("t-3-check-1-1", &self.spec(JobKind::Check))
            .unwrap();
        assert_eq!(runner.wait(&job).unwrap(), JobState::Succeeded);
        fs::read_to_string(self.root.join("sccache.log")).ok()
    }

    pub(super) fn runner(&self) -> LiveJobRunner {
        LiveJobRunner::new(self.config())
    }

    pub(super) fn bin(&self, name: &str) -> PathBuf {
        self.root.join("bin").join(name)
    }

    /// What the stand-in harness gives from now on: a result whose text is
    /// `text` with the status line appended. Returns that text.
    pub(super) fn record(&self, status: &str, text: &str) -> String {
        let text = format!("{text}\n\nSTATUS: {status}");
        self.result_text(&text);
        text
    }

    /// What the stand-in harness gives from now on: a result whose text is
    /// `text` as it is.
    pub(super) fn result_text(&self, text: &str) {
        let _ = fs::remove_file(self.bin("claude.stdout"));
        fs::write(
            self.bin("claude.text"),
            Value::String(text.to_string()).to_string(),
        )
        .unwrap();
    }

    /// How many times the harness was started.
    pub(super) fn runs(&self) -> usize {
        fs::read_to_string(self.bin("claude.count")).map_or(0, |n| n.trim().parse().unwrap())
    }

    pub(super) fn spec(&self, kind: JobKind) -> JobSpec {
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
            edit: false,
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
            family_preference: None,
            builder: None,
            tier: Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        }
    }

    /// The config with `example/` models served by the harness `claude`,
    /// its program the stand-in, and a host refusing `refuse`.
    pub(super) fn harnessed(&self, refuse: &[&str]) -> LiveConfig {
        LiveConfig {
            harness: self.harnesses(refuse),
            ..self.config()
        }
    }

    /// `[harness.claude]` serving the `example/` models with the stand-in,
    /// on a host refusing `refuse`.
    pub(super) fn harnesses(&self, refuse: &[&str]) -> Harnesses {
        Harnesses {
            table: [(
                "claude".to_string(),
                Harness {
                    program: p(&self.bin("claude")).to_string(),
                    models: vec!["example/".to_string()],
                    carries_env: true,
                    cache_ttl_minutes: None,
                },
            )]
            .into(),
            idle_secs: 30,
            tool_idle_secs: 30,
            refuse: refuse.iter().map(ToString::to_string).collect(),
            session_log: Default::default(),
        }
    }

    pub(super) fn job_dir(&self, key: &str) -> PathBuf {
        self.root.join("state").join(key)
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// A watch on a directory, taken before the caller looks, so an entry made
/// after it is never missed. `wait` blocks in the kernel, with no sleeping.
pub(super) struct DirWatch {
    dir: PathBuf,
    queue: std::os::fd::OwnedFd,
    #[cfg(not(target_os = "linux"))]
    _dir: fs::File,
}

#[cfg(target_os = "linux")]
impl DirWatch {
    pub(super) fn new(dir: &Path) -> DirWatch {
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
    pub(super) fn wait(&self, timeout: Duration) -> bool {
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
    pub(super) fn new(dir: &Path) -> DirWatch {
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
    pub(super) fn wait(&self, timeout: Duration) -> bool {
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
pub(super) fn wait_for_file(path: &Path) {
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
pub(super) const MINUTE: Duration = Duration::from_secs(60);

pub(super) fn p(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Run `git -C dir args` with a fixed identity, returning trimmed stdout.
pub(super) fn run_git(dir: &Path, args: &[&str]) -> String {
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

/// SIGKILL the supervisor of job `key`, and only it: what it started runs on
/// in its own process group.
pub(super) fn kill_supervisor(setup: &Setup, key: &str) {
    let lock = fs::read_to_string(setup.root.join(format!("state/{key}/lock"))).unwrap();
    let pid = lock.split(' ').next().unwrap();
    crate::testing::command("kill")
        .args(["-KILL", pid])
        .status()
        .unwrap();
}

/// An entry of `family` named `model`.
pub(super) fn entry(model: &str, family: &str) -> Model {
    Model {
        harness: None,
        model: model.to_string(),
        effort: None,
        family: family.to_string(),
        provider: format!("p-{family}"),
        quota_key: None,
        equal: false,
    }
}

/// A check script that fails `first` the first time it runs in this
/// worktree and `again` every time after, printing its arguments.
pub(super) fn flaky_check(setup: &Setup, first: &[&str], again: &[&str]) -> String {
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
pub(super) fn rerun_log(setup: &Setup, key: &str) -> String {
    fs::read_to_string(setup.root.join(format!("state/{key}-rerun/stdout"))).unwrap()
}

/// Every file under `dir`, read as bytes, holds no `needle`.
pub(super) fn nowhere_under(dir: &Path, needle: &str) -> bool {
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

/// A recorded Claude Code stream of the harness crate.
pub(super) fn recorded(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("harness/tests/streams")
        .join(name);
    fs::read_to_string(path).unwrap()
}

/// Whether the process `pid` runs and is not a zombie.
pub(super) fn running(pid: &str) -> bool {
    process_start(pid.trim().parse().unwrap()).is_some()
}

/// `log` of a check without the note the supervisor appends off Linux for an
/// unrelated orphan of the user whose environment it could not read: the
/// blank line before the note, and the note alone on the last line. Any other
/// text stays, the note for processes the check started that still run too.
pub(super) fn without_unread_note(log: &str) -> &str {
    const START: &str = "yard: could not tell whether processes [";
    const END: &str =
        "] belong to the check: they began while it ran and their environment is hidden";
    let body = log.strip_suffix('\n').unwrap_or(log);
    let Some((head, last)) = body.rsplit_once('\n') else {
        return log;
    };
    let Some(pids) = last
        .strip_prefix(START)
        .and_then(|rest| rest.strip_suffix(END))
    else {
        return log;
    };
    let listed = !pids.is_empty()
        && pids
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == ' ');
    if listed && (head.is_empty() || head.ends_with('\n')) {
        &log[..head.len()]
    } else {
        log
    }
}
