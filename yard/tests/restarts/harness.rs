//! The restart suite's harness: a real `yardd` on a scratch root, killed
//! with SIGKILL and started again on the same root, and lanes that run real
//! `yard slot run` commands under it. Its log is kept across restarts so a
//! case can count how often one error line repeats.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use yard::ports::clock::SystemClock;
use yard::ports::job_runner::JobKind;
use yard::store::{NewTicket, SlotHold, Store, TicketKind};
use yard::types::Tier;

use super::hermetic;

/// The host yardd runs passes and builds on, from `yard.example.toml`.
pub const HOST: &str = "lane-host";
/// The repo each lane's ticket is of.
pub const REPO: &str = "example/widgets";

/// A `yardd` on its own root, started and killed as a case says. The
/// process is killed when the value drops.
pub struct Yard {
    /// More `[console]` lines, after `listen`; written by the next
    /// [`Yard::edit_config`].
    pub console: String,
    pub root: hermetic::TempDir,
    pub config: yard::config::Config,
    /// The config text without its `[console]` listen address.
    text: String,
    listen: String,
    /// Every address a start tried, in order.
    pub tried: Vec<String>,
    url: String,
    /// The worker listener's address and the worker's config, which names it:
    /// set by [`Yard::worker_at`].
    worker: Option<(String, PathBuf)>,
    /// Whether any start of this yardd came up.
    came_up: bool,
    daemon: Option<Child>,
    /// Where the log of the current start begins, in bytes.
    started_at: u64,
    lanes: std::cell::Cell<u32>,
    /// The process whose run the builds are for. A freer whose owner is gone
    /// ends, as a run killed part way leaves none to drop its freer.
    pub owner: u32,
}

/// One lane: a claimed ticket with a running build job, the lane's token
/// issued for it and its git worktree under the config's `worktrees`.
pub struct Lane {
    pub job: String,
    pub token: String,
    pub worktree: PathBuf,
}

/// A `yard slot run` a lane started: its process, and the files its command
/// touches when it starts and waits for before it ends.
pub struct Build {
    pub job: String,
    pub child: super::freer_support::GuardedChild,
    pub started: PathBuf,
    pub release: PathBuf,
    /// Written by the guard once yardd has answered its record of the
    /// command's group.
    pub acked: PathBuf,
}

impl Build {
    /// Whether its command has started.
    pub fn started(&self) -> bool {
        self.child.observe_guard();
        self.started.exists()
    }

    /// Whether its guard has recorded the command's process group, in its
    /// guard file and with yardd: from then on a kill of yardd leaves the
    /// build running (before it, the guard stops a command nobody recorded).
    pub fn recorded(&self, yard: &Yard) -> bool {
        self.acked.exists() && self.recorded_in_store(yard)
    }

    fn recorded_in_store(&self, yard: &Yard) -> bool {
        let pids = self.guard_pids(yard);
        let prefix = format!("{}.slot.", self.job);
        pids.len() == 2
            && yard.holds().iter().any(|hold| {
                hold.key.starts_with(&prefix) && hold.guard_pid == Some(i64::from(pids[1]))
            })
    }

    /// What `yard slot run` wrote to its stderr.
    pub fn stderr(&self) -> String {
        fs::read_to_string(self.release.with_extension("err")).unwrap_or_default()
    }

    /// Let its command end.
    pub fn release(&self) {
        fs::write(&self.release, "").unwrap();
    }

    /// Wait for `yard slot run` to exit, at most `within`; its exit code.
    pub fn exit_within(&mut self, within: Duration) -> Option<i32> {
        let deadline = Instant::now() + within;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status.code().unwrap_or(-1));
            }
            if Instant::now() > deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The guard's pids, its own then its command's group, from the guard
    /// file it writes; empty before it writes one.
    pub fn guard_pids(&self, yard: &Yard) -> Vec<i32> {
        let guards = yard.config.worktrees.join(".guards");
        let prefix = format!("{}.slot.", self.job);
        let Ok(entries) = fs::read_dir(guards) else {
            return Vec::new();
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let text = fs::read_to_string(entry.path()).unwrap_or_default();
                // Each line is a pid, then the process's start time (t-848).
                return text
                    .lines()
                    .filter_map(|line| line.split_whitespace().next()?.parse().ok())
                    .collect();
            }
        }
        Vec::new()
    }
}

impl Drop for Build {
    fn drop(&mut self) {
        // Capture the guard before asking the caller to leave. GuardedChild
        // then waits for the handoff and cleans up its recorded freer.
        self.child.observe_guard();
        let _ = fs::write(&self.release, "");
    }
}

impl Yard {
    /// A single-host yardd's root, with `builds` build slots on its host and
    /// `edit` applied to its config text; not started.
    pub fn new(name: &str, builds: u32, edit: impl FnOnce(String) -> String) -> Yard {
        let root = hermetic::TempDir::new("rs", name);
        for sub in ["clones", "worktrees", "jobs", "tmp", "backups", "run"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        hermetic::no_rustc_wrapper(&root);
        let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
        // One host that runs in yardd: no worker, so no worker token and no
        // listener for one, as yardd_start.rs. A tick a second, and a second
        // before a pass that waited runs again (a minute in production), so
        // a case sees each restart's passes; its lanes disk is not guarded.
        // No repo is configured, so yardd syncs none from GitHub: each
        // lane's repo is one yardd knows only from its tickets, and its
        // builds take the defaults' check settings.
        let example = include_str!("../../yard.example.toml");
        let repo = example.find("[repos.\"example/widgets\"]").unwrap();
        let hosts = example.find("[hosts.lane-host]").unwrap();
        let text = [&example[..repo], "[repos]\n\n", &example[hosts..]]
            .concat()
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
            .replace("tick_secs = 30", "tick_secs = 1")
            .replace("wait_secs = 60", "wait_secs = 1")
            .replace("builds = 1\n", &format!("builds = {builds}\n"))
            .replace(
                "# [[hosts.lane-host.disks]]\n# path = \"/var\"\n# min_free_gb = 10\n",
                "[[hosts.lane-host.disks]]\npath = \"worktrees\"\nmin_free_gb = 0\n",
            )
            .replace(
                "briefs = \"briefs\"",
                &format!("briefs = {:?}", briefs.display().to_string()),
            );
        let text = edit(text);
        let listen = free_address();
        let (config, url) = Self::write_config(&root, &text, &listen, "");
        Yard {
            console: String::new(),
            root,
            config,
            text,
            tried: vec![listen.clone()],
            listen,
            url,
            worker: None,
            came_up: false,
            daemon: None,
            started_at: 0,
            lanes: std::cell::Cell::new(0),
            owner: std::process::id(),
        }
    }

    /// Write `yard.toml` with `listen` as the console's address.
    fn write_config(
        root: &hermetic::TempDir,
        text: &str,
        listen: &str,
        console: &str,
    ) -> (yard::config::Config, String) {
        let text = format!("{text}\n[console]\nlisten = \"{listen}\"\n{console}");
        fs::write(root.join("yard.toml"), &text).unwrap();
        let config = yard::config::Config::load(&root.join("yard.toml")).unwrap();
        let url = config.job_api_url().unwrap();
        (config, url)
    }

    /// Apply `edit` to the config text and write it again: for what needs
    /// the root's paths, which exist only once [`Yard::new`] made it.
    pub fn edit_config(&mut self, edit: impl FnOnce(String) -> String) {
        self.text = edit(std::mem::take(&mut self.text));
        (self.config, self.url) =
            Self::write_config(&self.root, &self.text, &self.listen, &self.console);
    }

    /// Say that the config text's `worker_listen` is `address`, and that the
    /// worker's `config` names it as `yardd`: a first start that fails moves
    /// both.
    pub fn worker_at(&mut self, address: String, config: PathBuf) {
        self.worker = Some((address, config));
    }

    /// Move the worker listener to a new address, in yardd's config text and
    /// in the worker's config. The caller writes `yard.toml` after.
    fn move_worker(&mut self) {
        let Some((address, config)) = &mut self.worker else {
            return;
        };
        let new = free_address();
        let (from, to) = (format!("{address:?}"), format!("{new:?}"));
        self.text = self.text.replace(
            &format!("worker_listen = {from}"),
            &format!("worker_listen = {to}"),
        );
        let worker = fs::read_to_string(&*config).unwrap();
        let worker = worker.replace(&format!("yardd = {from}"), &format!("yardd = {to}"));
        fs::write(&*config, worker).unwrap();
        *address = new;
    }

    /// yardd's log: its stderr, across every start.
    pub fn log_path(&self) -> PathBuf {
        self.root.join("yardd.log")
    }

    /// Start yardd and wait until its API listens.
    pub fn start(&mut self) {
        self.start_with(&[]);
    }

    /// [`Yard::start`] with `env` set on yardd.
    ///
    /// The address is picked by bind-and-drop, so another process may take it
    /// before yardd binds it. A start whose yardd exits, or whose yardd does
    /// not log that it listens on the address, picks a new address and
    /// starts again, up to 5 tries; then it fails naming the addresses tried.
    /// Until a start has come up, each new try also moves the worker listener
    /// ([`Yard::worker_at`]). After that it stays: a running worker knows it.
    /// So a case starts its worker only after yardd's first start.
    pub fn start_with(&mut self, env: &[(&str, &std::path::Path)]) {
        assert!(self.daemon.is_none(), "yardd already runs");
        let mut last = String::new();
        for attempt in 0..5 {
            if attempt > 0 {
                self.listen = free_address();
                self.tried.push(self.listen.clone());
                if !self.came_up {
                    self.move_worker();
                }
                (self.config, self.url) =
                    Self::write_config(&self.root, &self.text, &self.listen, &self.console);
            }
            match self.try_start(env) {
                Ok(()) => {
                    self.came_up = true;
                    return;
                }
                Err(why) => last = why,
            }
        }
        panic!(
            "yardd did not start in 5 tries, on {:?}: {last}",
            self.tried
        );
    }

    /// One start of yardd on the current address; the error is why it did
    /// not come up on it.
    fn try_start(&mut self, env: &[(&str, &std::path::Path)]) -> Result<(), String> {
        let log = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path())
            .unwrap();
        self.started_at = log.metadata().unwrap().len();
        let mut command = hermetic::command(env!("CARGO_BIN_EXE_yardd"));
        command.env(
            "YARD_TEST_START_SPACING_MS",
            super::START_SPACING.as_millis().to_string(),
        );
        for (name, value) in env {
            command.env(name, value);
        }
        let child = command
            .arg("--config")
            .arg(self.root.join("yard.toml"))
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemon = Some(child);
        let deadline = Instant::now() + Duration::from_secs(60);
        let line = format!("yardd: console listening on {}", self.listen);
        loop {
            if let Some(status) = self.daemon.as_mut().unwrap().try_wait().unwrap() {
                self.daemon = None;
                return Err(format!("yardd exited at start ({status}):\n{}", self.log()));
            }
            // This yardd's own line says it holds the address: an answer
            // from another service on it does not count.
            if self.log_since_start().contains(&line)
                && std::net::TcpStream::connect(&self.listen).is_ok()
            {
                return Ok(());
            }
            assert!(Instant::now() < deadline, "yardd's API never listened");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Kill yardd with SIGKILL, as a crash or an OOM kill would, and reap it.
    pub fn kill(&mut self) {
        let mut child = self.daemon.take().expect("yardd is not running");
        let _ = child.kill();
        let _ = child.wait();
    }

    /// The address yardd's console listens on.
    pub fn listen(&self) -> &str {
        &self.listen
    }

    /// Whether yardd still runs; a case asserts it did not exit by itself.
    pub fn alive(&mut self) -> bool {
        self.daemon
            .as_mut()
            .is_some_and(|child| child.try_wait().unwrap().is_none())
    }

    pub fn store(&self) -> Store {
        Store::open(&self.config.database, Arc::new(SystemClock)).unwrap()
    }

    /// The holds the store keeps for the host.
    pub fn holds(&self) -> Vec<SlotHold> {
        self.store().slot_holds(HOST).unwrap()
    }

    /// A new lane: a claimed ticket whose build job runs, with a token
    /// issued for it and a git worktree where `yard slot run` finds its
    /// lane.
    pub fn lane(&self) -> Lane {
        let n = self.lanes.get() + 1;
        self.lanes.set(n);
        let store = self.store();
        let ticket = store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: REPO.to_string(),
                title: format!("Build widget {}", n),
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
        let run = store.start_run(ticket, HOST).unwrap();
        let job = store.new_job(run, ticket, JobKind::Build).unwrap();
        let token = format!("yard_lane_restarts{:016}", n);
        store
            .issue_job_token(
                ticket,
                &holder,
                &yard::service::actor::hash(&token),
                &job.key,
            )
            .unwrap();
        let worktree = self.config.worktrees.join(REPO).join(ticket.to_string());
        fs::create_dir_all(&worktree).unwrap();
        // Its job dir is locked, as a supervisor that runs it locks it, so
        // yardd's restart finds the job running and keeps it.
        let dir = self.config.jobs.state.join(&job.key);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lock"), "").unwrap();
        let init = hermetic::command(hermetic::git())
            .args(["init", "-q", "-b", "main"])
            .current_dir(&worktree)
            .status()
            .unwrap();
        assert!(init.success());
        Lane {
            job: job.key,
            token,
            worktree,
        }
    }

    /// Start `yard slot run` in `lane`'s worktree, with no cap on its wait,
    /// for a command that touches a file as it starts and runs until it is
    /// released.
    pub fn build(&self, lane: &Lane) -> Build {
        self.build_with_socket(lane, false)
    }

    pub fn build_with_socket(&self, lane: &Lane, socket: bool) -> Build {
        let marks = self.root.join("run");
        let started = marks.join(format!("{}.started", lane.job));
        let release = marks.join(format!("{}.release", lane.job));
        let acked = marks.join(format!("{}.acked", lane.job));
        let script = format!(
            "touch '{}'; while [ ! -e '{}' ]; do sleep 0.1; done",
            started.display(),
            release.display()
        );
        static NEXT_FREER_FILE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT_FREER_FILE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let freer_file = marks.join(format!("{}-{n}.freer", lane.job));
        let mut command = hermetic::command(env!("CARGO_BIN_EXE_yard"));
        command.env("YARD_TEST_FREER_PID", &freer_file);
        command.env("YARD_TEST_OWNER_PID", self.owner.to_string());
        // The config names the root, so the freer can see the root's removal.
        command.env("YARD_CONFIG", self.root.join("yard.toml"));
        if !socket {
            command.env("YARD_URL", &self.url);
        }
        let child = command
            .env("YARD_TEST_GUARD_ACKED", &acked)
            .args(["slot", "run", "--job", &lane.job, "--max-wait", "0", "--"])
            .args(["sh", "-c", &script])
            .current_dir(&lane.worktree)
            .env("YARD_TOKEN", &lane.token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(marks.join(format!("{}.err", lane.job))).unwrap())
            .spawn()
            .unwrap();
        Build {
            job: lane.job.clone(),
            child: super::freer_support::GuardedChild::new(
                child,
                freer_file,
                self.config.worktrees.join(".guards"),
                &lane.job,
            ),
            started,
            release,
            acked,
        }
    }

    /// Wait until `done` holds, at most `within`, checking `invariant` on
    /// every look; whether `done` came.
    pub fn wait_for(
        &self,
        within: Duration,
        mut done: impl FnMut() -> bool,
        mut invariant: impl FnMut(),
    ) -> bool {
        let deadline = Instant::now() + within;
        loop {
            invariant();
            if done() {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// yardd's whole log, every start's.
    /// The log of the current start only.
    fn log_since_start(&self) -> String {
        let log = self.log();
        log.get(self.started_at as usize..)
            .unwrap_or_default()
            .to_string()
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.log_path()).unwrap_or_default()
    }

    /// The most times one line repeats in the log since the current start,
    /// with that line; numbers are read as one, so a line that differs only
    /// by a time or a count is the same line.
    pub fn most_repeated_since_start(&self) -> (usize, String) {
        let file = fs::File::open(self.log_path()).unwrap();
        let mut reader = BufReader::new(file);
        std::io::Seek::seek(&mut reader, std::io::SeekFrom::Start(self.started_at)).unwrap();
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for line in reader.lines().map_while(Result::ok) {
            let shape: String = line
                .chars()
                .map(|c| if c.is_ascii_digit() { '#' } else { c })
                .collect();
            *counts.entry(shape).or_default() += 1;
        }
        counts
            .into_iter()
            .map(|(line, count)| (count, line))
            .max()
            .unwrap_or_default()
    }
}

impl Drop for Yard {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// An address on loopback no one listens on now. Another process may take it
/// before yardd does; `Yard::start_with` tries another then.
pub fn free_address() -> String {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    format!("127.0.0.1:{port}")
}
