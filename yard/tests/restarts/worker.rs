//! The restart suite's worker kit (t-980): a real `yardd` that has a worker
//! host, a real `yard runner` and `yard worker` on that host, and a job a
//! real `yard supervise` runs in the worker's state dir. Each is killed with
//! SIGKILL and started again as a case says. Edit it for: what a case with a
//! worker process needs to set up or look at.

use std::fs;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use yard::ports::job_runner::JobKind;
use yard::store::{NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier};

use super::harness::{HOST, REPO, Yard, free_address};
use super::hermetic;

/// The token the host's file holds: at least 32 bytes.
const TOKEN: &str = "restart-suite-worker-token-0123456789abcdef";

/// How long a case waits for a worker to register.
pub const REGISTER_WITHIN: Duration = Duration::from_secs(60);

/// A yardd with the example's one host run by a worker, and that worker's
/// processes. Every process is killed when the value drops.
pub struct Rig {
    pub yard: Yard,
    dir: PathBuf,
    config: PathBuf,
    runner: Option<Child>,
    runner_binary: Option<PathBuf>,
    worker: Option<Child>,
    jobs: u32,
    /// Whether the worker is told yardd's network API, so that its jobs
    /// reach yardd as `yard job end` does.
    url: bool,
}

/// One job on the worker host: its supervisor runs a command that notes each
/// run in `runs` and ends when `release` appears.
pub struct Job {
    pub ticket: TicketId,
    pub dir: PathBuf,
    pub runs: PathBuf,
    pub release: PathBuf,
    command: PathBuf,
    supervisor: Child,
}

impl Job {
    /// How many times its command started.
    pub fn runs(&self) -> usize {
        fs::read_to_string(&self.runs).map_or(0, |text| text.lines().count())
    }

    /// Let its command end.
    pub fn release(&self) {
        fs::write(&self.release, "").unwrap();
    }

    /// What the supervisor wrote to `exit`, once it ended.
    pub fn exit(&self) -> Option<String> {
        fs::read_to_string(self.dir.join("exit"))
            .ok()
            .map(|text| text.trim().to_string())
    }

    /// The supervisor's pid, from its lock: it detaches from the process
    /// that started it, so the child handle is not its own.
    fn supervisor_pid(&self) -> Option<i32> {
        fs::read_to_string(self.dir.join("lock"))
            .ok()?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    }

    /// Whether the supervisor still runs.
    pub fn supervised(&mut self) -> bool {
        // SAFETY: signal 0 only tests that the process exists.
        self.supervisor_pid()
            .is_some_and(|pid| unsafe { libc::kill(pid, 0) } == 0)
    }

    /// Kill the supervisor and its command with SIGKILL: the job's dir is left
    /// with no `exit`, as when the host loses a job.
    pub fn kill_supervisor(&mut self) {
        let pids = [
            self.supervisor_pid(),
            fs::read_to_string(&self.command)
                .ok()
                .and_then(|text| text.trim().parse::<i32>().ok()),
        ];
        for pid in pids.into_iter().flatten() {
            // SAFETY: a signal to a process this case started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = self.supervisor.wait();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = fs::write(&self.release, "");
        let _ = self.supervisor.wait();
    }
}

impl Rig {
    /// A yardd root with a worker host, not started, and the worker's
    /// directories and config.
    pub fn new(name: &str) -> Rig {
        let listen = free_address();
        let address = listen.clone();
        let yard = Yard::new(name, 2, move |text| {
            text.replacen(
                "[hosts.lane-host]\n",
                "[hosts.lane-host]\nworker_token = \"keys/lane-host.token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                &format!("[service]\nworker_listen = \"{address}\"\n"),
                1,
            )
        });
        fs::create_dir_all(yard.root.join("keys")).unwrap();
        fs::write(yard.root.join("keys/lane-host.token"), format!("{TOKEN}\n")).unwrap();
        let dir = yard.root.join("worker");
        for sub in ["state", "tmp", "clones", "worktrees", "bare"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        // A bare root below a directory others can write is refused.
        for (path, mode) in [
            (&dir, 0o755),
            (&dir.join("state"), 0o755),
            (&dir.join("bare"), 0o700),
        ] {
            fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        }
        let config = dir.join("worker.toml");
        // A short socket path: a Unix socket's is limited.
        let socket = format!("/tmp/yr-{}-{}.sock", std::process::id(), name);
        let text = format!(
            "yardd = {listen:?}\nhost = {HOST:?}\ntoken_file = {:?}\nyard = {:?}\nstate = {:?}\n\
             check_tmp = {:?}\nclones = {:?}\nworktrees = {:?}\npath = {:?}\nrunner = {socket:?}\n\
             bare = {:?}\n",
            yard.root.join("keys/lane-host.token"),
            env!("CARGO_BIN_EXE_yard"),
            dir.join("state"),
            dir.join("tmp"),
            dir.join("clones"),
            dir.join("worktrees"),
            "/usr/bin:/bin",
            dir.join("bare"),
        );
        fs::write(&config, text).unwrap();
        Rig {
            yard,
            dir,
            config,
            runner: None,
            runner_binary: None,
            worker: None,
            jobs: 0,
            url: false,
        }
    }

    fn spawn(&self, what: &str) -> Child {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(format!("{what}.log")))
            .unwrap();
        // The worker commits as the identity the host's git config names.
        let gitconfig = self.dir.join("gitconfig");
        fs::write(
            &gitconfig,
            "[user]\n\tname = yard worker\n\temail = worker@example.invalid\n",
        )
        .unwrap();
        let binary = if what == "runner" {
            self.runner_binary
                .as_deref()
                .unwrap_or(std::path::Path::new(env!("CARGO_BIN_EXE_yard")))
        } else {
            std::path::Path::new(env!("CARGO_BIN_EXE_yard"))
        };
        let mut command = hermetic::command(binary);
        if what == "runner" && self.runner_binary.is_some() {
            command.arg("runner").arg("--watch-binary").arg(binary);
        } else {
            command.arg(what);
        }
        command
            .env("GIT_CONFIG_GLOBAL", &gitconfig)
            .arg("--config")
            .arg(&self.config)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap()
    }

    /// Opt in exactly as the Mac plist does, from a deploy-writable copy.
    pub fn watch_runner(&mut self) {
        assert!(self.runner.is_none());
        let path = self.dir.join("yard-daemon");
        fs::copy(env!("CARGO_BIN_EXE_yard"), &path).unwrap();
        self.runner_binary = Some(path);
    }

    pub fn runner_binary(&self) -> &std::path::Path {
        self.runner_binary.as_deref().unwrap()
    }

    /// A second executable copy with a different compiled-in build stamp.
    /// Equal-length replacement avoids rebuilding the whole crate in a test.
    pub fn deploy_runner(&self) -> String {
        let old = yard::worker::protocol::BUILD.as_bytes();
        let new = if old.iter().all(|b| *b == b'a') {
            b'b'
        } else {
            b'a'
        };
        let mut bytes = fs::read(env!("CARGO_BIN_EXE_yard")).unwrap();
        let mut hits = 0;
        for i in 0..=bytes.len() - old.len() {
            if &bytes[i..i + old.len()] == old {
                bytes[i..i + old.len()].fill(new);
                hits += 1;
            }
        }
        assert!(hits > 0, "no compiled build stamp");
        let next = self.dir.join("yard-next");
        fs::write(&next, bytes).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&next, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(next, self.runner_binary()).unwrap();
        String::from_utf8(vec![new; old.len()]).unwrap()
    }

    /// Stand in for KeepAlive: reap the runner only after it exits itself.
    pub fn wait_runner_exit(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.runner.as_mut().unwrap().try_wait().unwrap() {
                assert!(status.success(), "{}", self.log("runner"));
                self.runner.take();
                break;
            }
            assert!(
                Instant::now() < deadline,
                "runner did not exit: {}",
                self.log("runner")
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn start_runner(&mut self) {
        assert!(self.runner.is_none(), "the runner already runs");
        self.write_url();
        self.runner = Some(self.spawn("runner"));
        let socket = self.socket();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !std::path::Path::new(&socket).exists() {
            assert!(
                Instant::now() < deadline,
                "the runner never bound its socket\n{}",
                self.log("runner")
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn socket(&self) -> String {
        let text = fs::read_to_string(&self.config).unwrap();
        let line = text.lines().find(|l| l.starts_with("runner = ")).unwrap();
        line["runner = ".len()..].trim_matches('"').to_string()
    }

    /// The worker's directory: its config, state, clones and bare roots.
    pub fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    /// Tell the worker yardd's network API from its next start on, at the
    /// address yardd listens on then.
    pub fn with_url(&mut self) {
        self.url = true;
    }

    pub fn start_worker(&mut self) {
        assert!(self.worker.is_none(), "the worker already runs");
        self.write_url();
        self.worker = Some(self.spawn("worker"));
    }

    /// With [`Rig::with_url`], write yardd's address now as `worker.toml`'s
    /// `url`, which the worker and the runner each read at their start: the
    /// runner gives it to every job it starts as `YARD_URL`.
    fn write_url(&self) {
        if !self.url {
            return;
        }
        let text = fs::read_to_string(&self.config).unwrap();
        let mut kept: String = text
            .lines()
            .filter(|line| !line.starts_with("url = "))
            .map(|line| format!("{line}\n"))
            .collect();
        kept.push_str(&format!("url = \"http://{}\"\n", self.yard.listen()));
        fs::write(&self.config, kept).unwrap();
    }

    /// Kill the worker with SIGKILL and reap it.
    pub fn kill_worker(&mut self) {
        let mut child = self.worker.take().expect("the worker is not running");
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Kill the runner with SIGKILL and reap it.
    pub fn kill_runner(&mut self) {
        let mut child = self.runner.take().expect("the runner is not running");
        let _ = child.kill();
        let _ = child.wait();
    }

    pub fn alive(&mut self) -> (bool, bool) {
        let up = |child: &mut Option<Child>| {
            child
                .as_mut()
                .is_some_and(|child| child.try_wait().unwrap().is_none())
        };
        (up(&mut self.runner), up(&mut self.worker))
    }

    /// What `what` (`runner` or `worker`) wrote to its stderr.
    pub fn log(&self, what: &str) -> String {
        fs::read_to_string(self.dir.join(format!("{what}.log"))).unwrap_or_default()
    }

    /// Whether yardd has a worker for the host connected now.
    pub fn registered(&self) -> bool {
        self.yard
            .store()
            .host_worker(HOST)
            .unwrap()
            .is_some_and(|worker| worker.down_at.is_none())
    }

    /// Wait for the worker to register, at most [`REGISTER_WITHIN`].
    pub fn wait_registered(&self) {
        let seen = self
            .yard
            .wait_for(REGISTER_WITHIN, || self.registered(), || {});
        assert!(
            seen,
            "the worker never registered\nyardd:\n{}\nworker:\n{}\nrunner:\n{}",
            self.yard.log(),
            self.log("worker"),
            self.log("runner")
        );
    }

    /// Wait for the host's worker to be gone from yardd's record.
    pub fn wait_unregistered(&self) {
        let seen = self
            .yard
            .wait_for(Duration::from_secs(30), || !self.registered(), || {});
        assert!(seen, "yardd never saw the worker go\n{}", self.yard.log());
    }

    /// Mark the host's worker as gone in yardd's record, so that a later
    /// `registered` is a registration with the yardd now running.
    pub fn mark_unregistered(&self) {
        self.yard.store().worker_gone(HOST, 1).unwrap();
    }

    /// A claimed ticket with an unfinished job of `kind` on the worker host,
    /// whose supervisor runs in the worker's state dir.
    pub fn job(&mut self, kind: JobKind) -> Job {
        self.jobs += 1;
        let n = self.jobs;
        let store: Store = self.yard.store();
        let ticket = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: REPO.to_string(),
                title: format!("Build widget {n}"),
                body: "It should hold three items.".to_string(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id;
        let holder = format!("run@{HOST}");
        store
            .claim(ticket, &holder, Duration::from_secs(3600))
            .unwrap();
        // Placed on the host, or a register would stop the job as one of a
        // ticket that is not there.
        store
            .append_event(ticket, "placed", &serde_json::json!({ "host": HOST }))
            .unwrap();
        let run = store.start_run(ticket, HOST).unwrap();
        let job = store.new_job(run, ticket, kind).unwrap();
        store.set_job_handle(job.id, &job.key).unwrap();
        let dir = self.dir.join("state").join(&job.key);
        fs::create_dir_all(&dir).unwrap();
        let name = format!("{kind:?}").to_lowercase();
        fs::write(dir.join("kind"), name).unwrap();
        fs::write(dir.join("findings"), "").unwrap();
        fs::write(dir.join("prompt.md"), "Do the work.").unwrap();
        let marks = self.dir.join(format!("{}.marks", job.key));
        fs::create_dir_all(&marks).unwrap();
        let runs = marks.join("runs");
        let release = marks.join("release");
        let command = marks.join("command.pid");
        let script = format!(
            "echo $$ > '{}'; echo run >> '{}'; while [ ! -e '{}' ]; do sleep 0.1; done",
            command.display(),
            runs.display(),
            release.display()
        );
        let cwd = self.dir.join("worktrees");
        let supervisor = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .arg("supervise")
            .arg("--dir")
            .arg(&dir)
            .arg("--cwd")
            .arg(&cwd)
            .args(["--", "sh", "-c", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now() + Duration::from_secs(30);
        while !(dir.join("lock").exists() && runs.exists()) {
            assert!(Instant::now() < started, "the supervisor never started");
            std::thread::sleep(Duration::from_millis(50));
        }
        Job {
            ticket,
            dir,
            runs,
            release,
            command,
            supervisor,
        }
    }

    /// The jobs the store has on `ticket`.
    pub fn jobs_of(&self, ticket: TicketId) -> Vec<yard::store::Job> {
        self.yard.store().jobs(ticket).unwrap()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for child in [self.worker.take(), self.runner.take()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .iter_mut()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_file(self.socket());
    }
}
