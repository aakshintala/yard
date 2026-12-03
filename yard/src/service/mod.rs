//! `yardd`: the one process that writes the database. It serves the CLI on a
//! Unix socket ([`server`]), runs the [`crate::dispatcher`], which launches
//! conductor passes from the ready list, and makes the backups.
//!
//! The service schedules passes and reimplements no step: a pass is
//! [`crate::conductor::Conductor::run`] with two wrappers around its ports,
//! the build cap ([`gate`]) and the merge hold ([`hold`]).

pub mod actor;
pub mod authz;
pub mod console;
pub mod gate;
pub mod hold;
mod lines;
pub mod owner;
pub mod server;
pub mod tokens;
pub mod workers;

use std::collections::{BTreeSet, HashMap};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use clap::Parser;
use serde::Serialize;

use crate::cli::live_ports;
use crate::conductor::{self, Conductor, ConductorError, Report};
use crate::config::{Config, ConfigError};
use crate::dispatcher::{self, Dispatcher};
use crate::ports::PortError;
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::git::Git;
use crate::ports::git::remote::RemoteGit;
use crate::ports::github::{BaseCi, GitHub};
use crate::ports::job_runner::JobRunner;
use crate::ports::job_runner::live::LiveJobRunner;
use crate::ports::job_runner::remote::{RemoteJobRunner, Workers};
use crate::store::{EventRow, Store, StoreError};
use crate::types::TicketId;

use gate::{BuildSlots, Gated};
use hold::HoldMerges;

/// The name passes on `host` hold their claims under. `yard run` uses the
/// same one, so a pass run by hand and one `yardd` runs share the claim and
/// the host's pass lock.
pub fn holder(host: &str) -> String {
    format!("run@{host}")
}

/// What the dispatcher, the server and the passes share in memory.
pub struct Shared {
    state: Mutex<State>,
    /// Held across one admission's store reads, so admissions do not race
    /// each other while `state` stays free for everyone else.
    admission: Mutex<()>,
    pub slots: BuildSlots,
    /// `yard wait` requests being answered now.
    pub waits: AtomicUsize,
}

/// The service's state. It is not stored: a restart resumes launching and
/// rereads main's CI.
#[derive(Debug, Clone, Default, Serialize)]
pub struct State {
    /// Launching is paused: no pass starts until it is resumed.
    pub paused: bool,
    /// Repos whose main is red: nothing new launches there and merges wait.
    pub red: BTreeSet<String>,
    /// Tickets with a pass running in this process.
    pub running: BTreeSet<TicketId>,
    /// When a ticket whose last pass ended in a wait or an error may run
    /// again, on the clock's monotonic reading: a wall clock step neither
    /// delays nor hastens it.
    #[serde(skip)]
    pub not_before: HashMap<TicketId, Duration>,
    /// How many passes in a row over a ticket ended in an error, counted
    /// since the ticket's latest `unparked`, by its event seq.
    #[serde(skip)]
    pub errors: HashMap<TicketId, (i64, u32)>,
    /// Hosts whose jobs run in a worker that has not registered since yardd
    /// started: their unfinished jobs are not yet reserved, so no pass
    /// launches there.
    #[serde(skip)]
    pub awaiting: BTreeSet<String>,
    /// Tickets yardd stopped whose jobs it could not stop: tried again each
    /// tick while the ticket stays stopped.
    #[serde(skip)]
    pub unstopped: BTreeSet<TicketId>,
}

impl Shared {
    pub fn new(build_cap: u32) -> Shared {
        Shared {
            state: Mutex::new(State::default()),
            admission: Mutex::new(()),
            slots: BuildSlots::new(build_cap),
            waits: AtomicUsize::new(0),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The lock one admission holds from its first check to its insert.
    pub fn admission(&self) -> MutexGuard<'_, ()> {
        self.admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the service runs passes and reads main through. The live one wires
/// the real adapters from the config; tests use the fakes.
pub trait Lanes: Send + Sync {
    /// Run one conductor pass over the ticket on this host, through
    /// [`run_pass`].
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError>;

    /// CI on the head of the repo's base branch.
    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError>;

    /// Stop the ticket's unfinished jobs on this host through [`stop_jobs`],
    /// after yardd stopped the ticket. Lanes that start no job of their own
    /// have none to stop.
    fn stop_jobs(&self, _ticket: TicketId, _shared: &Shared) -> Result<(), ServiceError> {
        Ok(())
    }

    /// Stop the ticket's job started under `key` on this host, through the
    /// runner its passes use, and return once it no longer runs.
    fn stop_job(&self, ticket: TicketId, key: &str) -> Result<(), ConductorError> {
        let _ = ticket;
        Err(ConductorError::Port(PortError::Failed {
            port: "job_runner",
            message: format!("this yardd runs no jobs, so cannot stop {key}"),
        }))
    }

    /// `yard adopt`: [`crate::conductor::adopt`] with this host's git and
    /// GitHub for the ticket's repo.
    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
    ) -> Result<Vec<EventRow>, ConductorError>;
}

/// The ports one pass runs with.
pub struct Ports<'a> {
    pub store: &'a Store,
    pub github: &'a dyn GitHub,
    pub jobs: &'a dyn JobRunner,
    pub git: &'a dyn Git,
}

/// One conductor pass over `ticket` on the service's host, its builds and
/// checks under the build cap and its merge held while main is red.
pub fn run_pass(
    ports: Ports<'_>,
    config: &Config,
    shared: &Shared,
    ticket: TicketId,
) -> Result<Report, ConductorError> {
    let host = &config.service.host;
    let held_by = holder(host);
    let github = HoldMerges {
        github: ports.github,
        shared,
        wait: Duration::from_secs(config.service.wait_secs),
    };
    let jobs = Gated {
        jobs: ports.jobs,
        slots: &shared.slots,
        store: ports.store,
        holder: &held_by,
        lease: config.lease(),
        queue: config.lease() / 2,
        retry: Duration::from_secs(config.service.wait_secs),
    };
    let repo = ports.store.ticket(ticket)?.repo;
    let (deep_paths, ci_start, required_checks) = match config.repos.get(&repo) {
        Some(repo) => (
            repo.deep_paths.clone(),
            repo.ci_start(),
            repo.required_checks.clone(),
        ),
        None => (
            Vec::new(),
            crate::config::Repo::default_ci_start(),
            Vec::new(),
        ),
    };
    let conductor = Conductor {
        store: ports.store,
        github: &github,
        jobs: &jobs,
        git: ports.git,
        config: conductor::Config {
            holder: held_by.clone(),
            host: host.clone(),
            lease: config.lease(),
            passes: config.jobs.state.join("passes"),
            deep_paths,
            ci_start,
            required_checks,
        },
    };
    conductor.run(ticket)
}

/// Hold a build slot for each build or check on `host` that the store shows
/// unfinished and the runner has a job for, before anything new is admitted.
/// yardd does this at start, so a job a killed yardd left running counts
/// against the cap.
///
/// A row the runner has no job for holds no slot. The runner spawns a
/// supervisor before the supervisor takes its lock, and `find` sees only the
/// lock, so yardd may have died in that window and the supervisor may still
/// arrive. Each such row is therefore stopped by key first: `stop` takes the
/// job's lock itself when none exists, so a late supervisor exits without
/// running, and one that won the race is stopped. The row is then ended as not
/// started, unfenced, since yardd holds no claim yet and serves nothing; the
/// conductor's next pass starts a fresh job.
///
/// A row whose ticket is stopped (a park or a spend stop with no release
/// after it) holds no slot either: no pass waits on it, so the slot would
/// never free. It is stopped and ended, as [`stop_jobs`] does.
pub fn reserve_unfinished(
    store: &Store,
    host: &str,
    slots: &BuildSlots,
    jobs: &dyn JobRunner,
) -> Result<(), ServiceError> {
    for job in store.unfinished_jobs_on(host)? {
        if dispatcher::stopped(&store.events(job.ticket)?).is_some() {
            jobs.stop(&job.key)?;
            store.end_job_unfenced(&job.key, STOPPED)?;
        } else if let Some(handle) = jobs.find(&job.key)? {
            if gate::takes_a_slot(job.kind) {
                slots.reserve(&job.key, Some(&handle));
            }
        } else {
            jobs.stop(&job.key)?;
            store.end_job_unfenced(
                &job.key,
                "not started: yardd restarted before the job began",
            )?;
        }
    }
    Ok(())
}

/// The log of a job yardd stopped because its ticket was stopped.
const STOPPED: &str = "stopped: yardd stopped the ticket; yard unpark lets it run";

/// Stop and end every unfinished job of `ticket` on `host`, freeing each
/// one's build slot. yardd calls this once it has stopped the ticket itself
/// (a `pass_failed` park or a spend stop): no pass waits on those jobs until
/// a release, so nothing else would end them or free their slots. Each is
/// ended `failed`, unfenced, since yardd holds no claim; the next pass after
/// a release starts the step's job afresh.
pub fn stop_jobs(
    store: &Store,
    host: &str,
    slots: &BuildSlots,
    jobs: &dyn JobRunner,
    ticket: TicketId,
) -> Result<(), ServiceError> {
    for job in store.unfinished_jobs_on(host)? {
        if job.ticket == ticket {
            slots.stop(jobs, &job.key)?;
            store.end_job_unfenced(&job.key, STOPPED)?;
        }
    }
    Ok(())
}

/// The real adapters, built per pass for the ticket's repo.
pub struct LiveLanes {
    pub config: Config,
    /// The `yard` binary the job runner starts supervisors with.
    pub yard: PathBuf,
    /// The workers' connections. A host with a `worker_token` runs its jobs
    /// through its worker; any other host in this process.
    pub workers: Arc<Workers>,
}

impl Lanes for LiveLanes {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config, &self.yard, Some(&repo))?;
        let host = &self.config.service.host;
        let remote = self
            .config
            .hosts
            .get(host)
            .is_some_and(|host| host.worker_token.is_some());
        let github = live.github;
        let (remote_jobs, remote_git);
        let (jobs, git): (&dyn JobRunner, &dyn Git) = match remote {
            true => {
                remote_git = RemoteGit {
                    workers: self.workers.clone(),
                    host: host.clone(),
                    main: live.git.main.clone(),
                };
                remote_jobs = RemoteJobRunner {
                    workers: self.workers.clone(),
                    host: host.clone(),
                    policy: live.jobs,
                };
                (&remote_jobs, &remote_git)
            }
            false => (&live.jobs, &live.git),
        };
        let ports = Ports {
            store: &store,
            github: &github,
            jobs,
            git,
        };
        run_pass(ports, &self.config, shared, ticket)
    }

    fn stop_jobs(&self, ticket: TicketId, shared: &Shared) -> Result<(), ServiceError> {
        let store = Store::open(&self.config.database, Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let jobs = self.jobs(live_ports(&self.config, &self.yard, Some(&repo))?.jobs);
        let host = &self.config.service.host;
        stop_jobs(&store, host, &shared.slots, &*jobs, ticket)
    }

    fn main_ci(&self, repo: &str) -> Result<BaseCi, ConductorError> {
        let live = live_ports(&self.config, &self.yard, Some(repo))?;
        Ok(live.github.base_ci(repo)?)
    }

    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
    ) -> Result<Vec<EventRow>, ConductorError> {
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config, &self.yard, Some(&repo))?;
        crate::conductor::adopt(&store, &live.git, &live.github, ticket, by, note)
    }

    fn stop_job(&self, ticket: TicketId, key: &str) -> Result<(), ConductorError> {
        let store = Store::open_configured(&self.config, Arc::new(SystemClock))?;
        let repo = store.ticket(ticket)?.repo;
        let live = live_ports(&self.config, &self.yard, Some(&repo))?;
        Ok(self.jobs(live.jobs).stop(key)?)
    }
}

impl LiveLanes {
    /// The host's job runner: its worker's when it has a `worker_token`,
    /// otherwise `live`, in this process.
    fn jobs(&self, live: LiveJobRunner) -> Box<dyn JobRunner> {
        let host = &self.config.service.host;
        let remote = self
            .config
            .hosts
            .get(host)
            .is_some_and(|host| host.worker_token.is_some());
        match remote {
            true => Box::new(RemoteJobRunner {
                workers: self.workers.clone(),
                host: host.clone(),
                policy: live,
            }),
            false => Box::new(live),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
    #[error("host {0}, named in [service], is not in [hosts]")]
    UnknownHost(String),
    #[error("socket {path}: {source}")]
    Socket {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("socket {0}: another yardd is serving it")]
    Running(PathBuf),
    #[error("{0}")]
    Passkey(String),
    #[error("console {addr}: {source}")]
    Console {
        addr: std::net::SocketAddr,
        source: std::io::Error,
    },
    #[error("worker listen {addr}: {source}")]
    WorkerListen {
        addr: std::net::SocketAddr,
        source: std::io::Error,
    },
    #[error("{0}")]
    WorkerToken(String),
    #[error("the yard binary: {0}")]
    Exe(std::io::Error),
    #[error("this install cannot run a ticket (see `yard doctor`):\n{0}")]
    Install(String),
}

/// Bind the CLI's socket. A socket file nobody answers on is left from a
/// yardd that died, and is replaced; one that answers is another yardd.
/// The socket is readable and writable by its owner and group, so lanes
/// running as another user in the group can reach it.
pub fn bind(path: &Path) -> Result<UnixListener, ServiceError> {
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(ServiceError::Running(path.to_path_buf()));
        }
        std::fs::remove_file(path).map_err(|source| ServiceError::Socket {
            path: path.to_path_buf(),
            source,
        })?;
    }
    bind_new(path)
}

/// The bytes a Unix socket address holds, its terminating NUL included, on
/// the smallest of the systems yardd runs on (macOS).
#[cfg(not(target_os = "linux"))]
const SUN_PATH: usize = 104;

/// Bind the socket at `path`, where nothing may be. It is bound in a private
/// 0700 directory, given its mode, and linked into place, so it never
/// appears with the umask's mode, and a link fails where another yardd's
/// socket appeared meanwhile. On Linux it is bound through the directory's
/// `/proc/self/fd` entry, so the staging adds nothing to the address's
/// length. A directory made for the socket is 0750.
fn bind_new(path: &Path) -> Result<UnixListener, ServiceError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let error = |source| ServiceError::Socket {
        path: path.to_path_buf(),
        source,
    };
    let dir = path.parent().unwrap_or(Path::new(""));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o750)
        .create(dir)
        .map_err(error)?;
    static BINDS: AtomicUsize = AtomicUsize::new(0);
    let bind = BINDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let private = dir.join(format!(".yardd-{}-{bind}", std::process::id()));
    let _ = std::fs::remove_dir_all(&private);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&private)
        .map_err(error)?;
    let staged = private.join("s");
    let bound = std::fs::File::open(&private).and_then(|handle| {
        #[cfg(target_os = "linux")]
        let at = {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!("/proc/self/fd/{}/s", handle.as_raw_fd()))
        };
        // Elsewhere the staged path is longer than `path`. Where it will not
        // fit an address, bind `path` itself and set its mode after, as
        // before staging: the umask's mode shows briefly, and a socket that
        // appeared meanwhile makes the bind fail.
        #[cfg(not(target_os = "linux"))]
        let at = staged.clone();
        #[cfg(not(target_os = "linux"))]
        if at.as_os_str().len() >= SUN_PATH {
            let listener = UnixListener::bind(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
            return Ok(listener);
        }
        let listener = UnixListener::bind(&at)?;
        drop(handle);
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o660))?;
        std::fs::hard_link(&staged, path)?;
        Ok(listener)
    });
    let _ = std::fs::remove_dir_all(&private);
    match bound {
        Err(source) if source.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(ServiceError::Running(path.to_path_buf()))
        }
        bound => bound.map_err(error),
    }
}

/// Refuse to start where a pass could not run: a directory yardd writes
/// that it cannot, or a brief it cannot read.
fn check_install(config: &Config) -> Result<(), ServiceError> {
    match crate::cli::doctor::failures(&crate::cli::doctor::start_checks(config)) {
        Some(failures) => Err(ServiceError::Install(failures)),
        None => Ok(()),
    }
}

/// The build cap the config gives `host`, before any set in the store.
fn configured_build_cap(config: &Config) -> Result<u32, ServiceError> {
    let host = &config.service.host;
    match config.hosts.get(host) {
        Some(caps) => Ok(caps.builds),
        None => Err(ServiceError::UnknownHost(host.clone())),
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "yardd",
    version,
    about = "The yard service: owns the database, serves the CLI, launches passes"
)]
struct Args {
    /// The config file.
    #[arg(long, env = "YARD_CONFIG")]
    config: PathBuf,
}

/// Run `yardd` until it is killed: bind the socket, start the dispatcher
/// and serve the CLI. Work in flight survives a kill, since each pass
/// derives its position afresh.
pub fn main() -> Result<(), ServiceError> {
    let args = Args::parse();
    let config = Config::load(&args.config)?;
    check_install(&config)?;
    workers::check_tokens(&config).map_err(ServiceError::WorkerToken)?;
    let yard = std::env::current_exe().map_err(ServiceError::Exe)?;
    let shared = Arc::new(Shared::new(configured_build_cap(&config)?));
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let store = Store::open_configured(&config, clock.clone())?;
    // A host whose jobs run in a worker is reserved once its worker first
    // registers; until then nothing launches there. Startup never waits on it.
    let host = &config.service.host;
    match config.hosts.get(host).and_then(|h| h.worker_token.as_ref()) {
        Some(_) => {
            shared.lock().awaiting.insert(host.clone());
        }
        None => {
            let live = live_ports(&config, &yard, None)?;
            reserve_unfinished(&store, host, &shared.slots, &live.jobs)?;
        }
    }
    drop(store);
    let workers = Arc::new(Workers::default());
    let lanes: Arc<dyn Lanes> = Arc::new(LiveLanes {
        config: config.clone(),
        yard: yard.clone(),
        workers: workers.clone(),
    });
    let listener = bind(&config.service.socket)?;
    if let Some(addr) = config.service.worker_listen {
        let tcp = std::net::TcpListener::bind(addr)
            .map_err(|source| ServiceError::WorkerListen { addr, source })?;
        let workers = workers::Listener {
            config: config.clone(),
            yard,
            shared: shared.clone(),
            workers,
            silence: workers::SILENCE,
        };
        std::thread::spawn(move || workers.serve(tcp));
    }
    if let Some(console) = &config.console {
        let addr = console.listen;
        console::relying_party(console).map_err(ServiceError::Passkey)?;
        let tcp = console::bind(addr).map_err(|source| ServiceError::Console { addr, source })?;
        let console = console::Console {
            config: config.clone(),
            clock: clock.clone(),
            shared: shared.clone(),
            timeout: Duration::from_secs(5),
        };
        std::thread::spawn(move || console.serve(tcp));
    }
    let dispatcher = Dispatcher::new(config.clone(), clock.clone(), lanes.clone(), shared.clone())?;
    std::thread::spawn(move || dispatcher.run());
    let server = server::Server {
        config,
        clock,
        lanes,
        shared,
    };
    server.serve(listener);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-bind-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn yardd_will_not_start_without_its_briefs() {
        let dir = temp_dir("briefs");
        let text = crate::config::testing::text("yard.db");
        let config = Config::parse(&text, &dir).unwrap();
        let error = check_install(&config).unwrap_err().to_string();
        assert!(error.contains("[jobs] briefs review.md: "), "{error}");
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = text.replacen("\"briefs\"", &format!("{briefs:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        assert!(check_install(&config).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An install that kept the old example's `briefs = "briefs"` reads it
    /// against `/etc/yard`, where no briefs are. The upgrade steps rewrite it
    /// to the installed briefs, and yardd then starts (#183).
    #[test]
    fn the_upgrade_points_an_old_relative_briefs_path_at_the_installed_briefs() {
        let installed = "/usr/local/share/yard/briefs";
        let install_md = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/INSTALL.md"),
        )
        .unwrap();
        let upgrade = install_md
            .split("\n## ")
            .find(|section| section.starts_with("Upgrade"))
            .expect("INSTALL.md has an Upgrade section");
        let line = upgrade
            .lines()
            .find(|line| line.contains("sed -i") && line.contains("/etc/yard/yard.toml"))
            .expect("Upgrade rewrites the briefs path in /etc/yard/yard.toml");
        let script = line.split('\'').nth(1).expect("a quoted sed script");

        // `dir` stands in for /etc/yard; the old value fails the start check.
        let dir = temp_dir("upgrade");
        let old = crate::config::testing::text("yard.db");
        assert!(old.contains("\nbriefs = \"briefs\"\n"));
        let config = Config::parse(&old, &dir).unwrap();
        assert!(check_install(&config).is_err());

        // The upgrade's own sed script, run as written.
        let sed = |text: &str| {
            use std::io::Write;
            let mut sed = std::process::Command::new("sed")
                .args(["-e", script])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            sed.stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
            let output = sed.wait_with_output().unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap()
        };
        let upgraded = sed(&old);
        let config = Config::parse(&upgraded, &dir).unwrap();
        assert_eq!(config.jobs.briefs, PathBuf::from(installed));

        // With the briefs installed there (the crate's briefs stand in),
        // yardd starts.
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = upgraded.replacen(&format!("{installed:?}"), &format!("{briefs:?}"), 1);
        let config = Config::parse(&text, &dir).unwrap();
        check_install(&config).unwrap();

        // A config already pointing elsewhere is left as it is.
        assert_eq!(sed(&text), text);

        // Valid TOML spellings of the old value are rewritten too, with the
        // comment kept.
        let rewritten = format!("briefs = {installed:?}");
        for spelling in [
            "briefs = \"briefs\" # local note",
            "  briefs = \"briefs\"",
            "\tbriefs=\"briefs\"\t",
            "briefs = 'briefs'",
        ] {
            let variant = old.replacen("briefs = \"briefs\"", spelling, 1);
            assert_ne!(variant, old);
            let out = sed(&variant);
            assert!(out.contains(&format!("\n{rewritten}")), "{spelling:?}");
            assert!(!out.contains("'briefs'") && !out.contains("\"briefs\""));
            let config = Config::parse(&out, &dir).unwrap();
            assert_eq!(config.jobs.briefs, PathBuf::from(installed), "{spelling:?}");
        }
        assert!(
            sed(&old.replacen("briefs = \"briefs\"", "briefs = \"briefs\" # n", 1)).contains("# n")
        );

        // Only the `[jobs]` table: a `briefs = "briefs"` line elsewhere, such
        // as in a multi-line check command, is not touched.
        let elsewhere =
            "[repos.\"o/r\"]\ncheck = \"\"\"\ncat > f <<EOF\nbriefs = \"briefs\"\nEOF\n\"\"\"\n";
        let moved = format!(
            "{}\n{elsewhere}",
            text.replacen("briefs = ", "briefs = \"/x\" #", 1)
        );
        assert_eq!(sed(&moved), moved);
        let tail = format!("{text}\n{elsewhere}");
        assert!(sed(&tail).ends_with(elsewhere));
        // An indented table header still ends `[jobs]`.
        let indented = "[jobs]\nstate = \"s\"\n  [repos.\"o/r\"]\n  check = \"\"\"\n  cat > f <<EOF\nbriefs = \"briefs\"\nEOF\n\"\"\"\n";
        assert_eq!(sed(indented), indented);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_appearing_after_the_check_is_not_replaced() {
        let dir = temp_dir("race");
        let socket = dir.join("yardd.sock");
        let first = bind(&socket).unwrap();
        // The second yardd passed its check before the first bound.
        assert!(matches!(bind_new(&socket), Err(ServiceError::Running(_))));
        let _client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
        first.set_nonblocking(true).unwrap();
        assert!(first.accept().is_ok(), "the first yardd lost its socket");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_socket_path_near_the_address_limit_still_binds() {
        // A short base, whatever `TMPDIR` is, leaves room to pad.
        let dir = PathBuf::from(format!("/tmp/yard-bind-{}-long", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // sun_path holds 108 bytes on Linux and 104 on macOS, its
        // terminating NUL included.
        let longest = if cfg!(target_os = "linux") { 107 } else { 103 };
        let name = "yardd.sock";
        let pad = longest - dir.as_os_str().len() - 2 - name.len();
        let socket = dir.join("d".repeat(pad)).join(name);
        assert_eq!(socket.as_os_str().len(), longest);
        let _listener = bind(&socket).unwrap();
        std::os::unix::net::UnixStream::connect(&socket).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
