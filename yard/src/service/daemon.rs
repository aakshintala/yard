//! Starting `yardd`: its socket, its checks, and the threads it runs.

use crate::StoreConfig;
use crate::ports::github::reader::reading;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use clap::Parser;

use crate::config::{Config, ConfigError};
use crate::dispatcher::Dispatcher;
use crate::ports::PortError;
use crate::ports::clock::{Clock, SystemClock};
use crate::ports::github::live::TokenCache;
use crate::store::{Store, StoreError};

use tokens::LaneTokens;

use super::*;

/// How often the local hosts' reserver asks whether the deploy has ended.
const CONFIRM_POLL: Duration = Duration::from_secs(1);

/// The longest thread name Linux keeps, in bytes.
const THREAD_NAME: usize = 15;

/// Start a thread of `yardd` under `name`, which `top -H`, `perf` and
/// `/proc/<pid>/task/*/comm` show: without one they all read `yardd`, and
/// nothing says which loop is busy (t-1748). Panics when the host refuses a
/// thread, as `std::thread::spawn` does.
pub(crate) fn named_thread<T: Send + 'static>(
    name: &str,
    run: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    debug_assert!(name.len() <= THREAD_NAME, "{name} is cut on Linux");
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(run)
        .unwrap_or_else(|error| panic!("start the {name} thread: {error}"))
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
    #[error("[service] socket_group {0}: no such group")]
    SocketGroup(String),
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
    #[error("review trust is on, and {0}")]
    ReviewTrust(String),
    #[error(
        "the configured pipelines would park {} open ticket(s) pipeline_changed; start with \
         --accept-pipeline-parks to park them, or change the config first:\n{}",
        .0.len(),
        .0.join("\n")
    )]
    PipelineParks(Vec<String>),
    #[error("{0}")]
    TimeZone(String),
    #[error("{0}")]
    Key(String),
    #[error("the yard binary: {0}")]
    Exe(std::io::Error),
    #[error("this install cannot run a ticket (see `yard doctor`):\n{0}")]
    Install(String),
    #[error("{0}")]
    RoleAccount(String),
    #[error("{0}")]
    QuickCheck(String),
}

/// Bind the CLI's socket. A socket file nobody answers on is left from a
/// yardd that died, and is replaced; one that answers is another yardd.
/// The socket is readable and writable by its owner and group, so lanes
/// running as another user in the group can reach it. With `group` (the
/// config's `[service] socket_group`), that group is the socket's.
pub fn bind(path: &Path, group: Option<&str>) -> Result<UnixListener, ServiceError> {
    let gid = match group {
        None => None,
        Some(name) => Some(
            crate::accounts::group(name)
                .ok_or_else(|| ServiceError::SocketGroup(name.to_string()))?,
        ),
    };
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(ServiceError::Running(path.to_path_buf()));
        }
        std::fs::remove_file(path).map_err(|source| ServiceError::Socket {
            path: path.to_path_buf(),
            source,
        })?;
    }
    bind_new(path, gid)
}

/// The bytes a Unix socket address holds, its terminating NUL included, on
/// the smallest of the systems yardd runs on (macOS).
#[cfg(not(target_os = "linux"))]
pub(super) const SUN_PATH: usize = 104;

/// Bind the socket at `path`, where nothing may be. It is bound in a private
/// 0700 directory, given its mode, and linked into place, so it never
/// appears with the umask's mode, and a link fails where another yardd's
/// socket appeared meanwhile. On Linux it is bound through the directory's
/// `/proc/self/fd` entry, so the staging adds nothing to the address's
/// length. With `gid` the socket is given that group before it is linked
/// into place. A directory made for the socket is 0750, or 0711 with
/// `gid`: a member of the group passes through to the socket's path, and
/// nobody lists it.
pub(super) fn bind_new(path: &Path, gid: Option<u32>) -> Result<UnixListener, ServiceError> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let error = |source| ServiceError::Socket {
        path: path.to_path_buf(),
        source,
    };
    let dir = path.parent().unwrap_or(Path::new(""));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(if gid.is_some() { 0o711 } else { 0o750 })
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
            std::os::unix::fs::chown(path, None, gid)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
            return Ok(listener);
        }
        let listener = UnixListener::bind(&at)?;
        drop(handle);
        std::os::unix::fs::chown(&staged, None, gid)?;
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

/// What `yardd.service`'s `SetCredential=` gives a key whose file is not in
/// the credentials directory.
const NO_KEY: &[u8] = b"not-connected";

/// Refuse to start where a pass could not run: a directory yardd writes
/// that it cannot, or a brief it cannot read.
/// Read each App's key once, so a `key_credential` that systemd did not
/// load, or that cannot sign, stops yardd at startup instead of failing the
/// first pass. The key is dropped at once: it is read again for each signature. Returns the
/// Apps whose key was read: none with no `[github]`.
pub(super) fn load_keys(config: &Config) -> Result<Vec<String>, String> {
    let dir = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    load_keys_in(config, dir.as_deref())
}

/// [`load_keys`] with `dir` as `$CREDENTIALS_DIRECTORY`.
pub(super) fn load_keys_in(config: &Config, dir: Option<&Path>) -> Result<Vec<String>, String> {
    let mut loaded = Vec::new();
    let Some(github) = &config.github else {
        return Ok(loaded);
    };
    for (name, app) in [("agents", &github.agents), ("reviewer", &github.reviewer)] {
        let Some(credential) = &app.key_credential else {
            continue;
        };
        let path = app
            .key_file_in(dir)
            .map_err(|why| format!("[github.{name}] {why}"))?;
        let key = std::fs::read(&path)
            .map_err(|error| format!("[github.{name}] key {}: {error}", path.display()))?;
        if key.trim_ascii() == NO_KEY {
            return Err(format!(
                "[github.{name}] the key file is missing: put {credential} in {}. \
                 (key_credential {credential} reads not-connected, which yardd.service \
                 sets when that file is not there)",
                crate::cli::check_perms::CREDENTIALS
            ));
        }
        crate::ports::github::live::check_key(&key)
            .map_err(|why| format!("[github.{name}] key {}: {why}", path.display()))?;
        loaded.push(name.to_string());
    }
    if super::outside::key_in(config, dir).is_some() {
        loaded.push("outside".into());
    }
    Ok(loaded)
}

pub(super) fn check_install(config: &Config) -> Result<(), ServiceError> {
    if let Some(failures) = crate::cli::doctor::failures(&crate::cli::doctor::start_checks(config))
    {
        return Err(ServiceError::Install(failures));
    }
    // Unlike doctor, this runs as yardd on startup and reload, so the
    // directories are created by the account that will write into them.
    for (name, dir) in crate::cli::doctor::placed_activation_dirs(config) {
        std::fs::create_dir_all(&dir).map_err(|error| {
            ServiceError::Install(format!(
                "role {name} .activations: {}: {error}",
                dir.display()
            ))
        })?;
    }
    Ok(())
}

/// The build cap the config gives `host`, before any set in the store.
pub(super) fn configured_build_cap(config: &Config) -> Result<u32, ServiceError> {
    let host = &config.service.host;
    match config.hosts.get(host) {
        Some(caps) => Ok(caps.builds),
        None => Err(ServiceError::UnknownHost(host.clone())),
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "yardd",
    version = env!("YARD_VERSION"),
    about = "The yard service: owns the database, serves the CLI, launches passes"
)]
pub(super) struct Args {
    /// The config file.
    #[arg(long, env = "YARD_CONFIG")]
    config: PathBuf,
    /// Start though the configured pipelines would park open tickets
    /// `pipeline_changed`: each parks on its next pass, for a role to place
    /// with `yard ticket place` (`docs/design/pipeline.md`).
    #[arg(long)]
    accept_pipeline_parks: bool,
}

/// The open tickets the configured pipelines would park `pipeline_changed`,
/// one line each: `yardd` starts on none unless told to accept them.
pub fn pipeline_parks(config: &Config, store: &Store) -> Result<Vec<String>, ServiceError> {
    let parks = crate::conductor::pipeline_load::would_park(store, &|ticket| {
        config.shape(ticket).pipeline
    })?;
    Ok(parks.iter().map(|park| park.line()).collect())
}

/// The slot holds kept in the store the config names.
pub(super) struct StoreHolds {
    config: Config,
    /// Where a worker host's connection is found, to expire a hold on it.
    shared: std::sync::Weak<Shared>,
    /// The keys of the holds a worker is being asked to expire.
    expiring: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
}

/// Record `hold` as expired, with what expiring it `left`, and drop it;
/// whether that was kept. The slot and its directory name stay held until its
/// host confirms the expiry (D-848-5): `None` (the host did not answer or
/// could not set the directory aside) keeps the hold, and so does a guard
/// that kept the slot's lock and could not be stopped (`busy`). A hold not
/// recorded stays kept too, so the next sweep tries again.
fn record_expired(
    config: &Config,
    hold: &crate::store::SlotHold,
    left: Option<&crate::ports::job_runner::slots::Expired>,
) -> bool {
    let Some(left) = left.filter(|left| !left.busy) else {
        return false;
    };
    let aside = left
        .set_aside
        .as_ref()
        .map(|path| path.display().to_string());
    let recorded = Store::open_configured(config, Arc::new(SystemClock)).and_then(|store| {
        store.slot_expired(hold, Some(left.survivors.as_slice()), aside.as_deref())
    });
    if let Err(error) = &recorded {
        eprintln!(
            "yardd: recording the expired slot hold {}: {error}",
            hold.key
        );
    }
    recorded.is_ok()
}

impl gate::HoldLedger for StoreHolds {
    fn kept(&self, hold: &crate::store::SlotHold) -> Result<(), String> {
        Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.keep_slot_hold(hold))
            .map_err(|error| error.to_string())
    }

    fn claimed(&self, key: &str, pid: Option<u32>) -> Result<(), String> {
        Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.claim_slot_hold(key, pid.map(i64::from)))
            .map_err(|error| error.to_string())
    }

    fn dropped(&self, key: &str) {
        let dropped = Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.drop_slot_hold(key));
        if let Err(error) = dropped {
            eprintln!("yardd: dropping the slot hold {key}: {error}");
        }
    }
    fn holds(&self, host: &str) -> Vec<crate::store::SlotHold> {
        match Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.slot_holds(host))
        {
            Ok(holds) => holds,
            Err(error) => {
                eprintln!("yardd: reading the slot holds of {host}: {error}");
                Vec::new()
            }
        }
    }

    fn waited(&self, key: &str, waited_ms: i64) {
        let noted = Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.note_build_wait(key, waited_ms));
        if let Err(error) = noted {
            eprintln!("yardd: recording the wait of {key}: {error}");
        }
    }

    fn stops(&self, ticket: crate::types::TicketId) -> Option<i64> {
        Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.last_stop_change(ticket))
            .map_err(|error| eprintln!("yardd: reading the parks of {ticket}: {error}"))
            .ok()
    }

    fn left_merge(&self, ticket: crate::types::TicketId) -> Option<i64> {
        Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.last_merge_leave(ticket))
            .map_err(|error| eprintln!("yardd: reading whether {ticket} left merge: {error}"))
            .ok()
    }

    fn passed(&self, hold: &crate::store::SlotHold, now_ms: i64) -> bool {
        super::slot::deadline_passed(&self.config, hold, now_ms, now_ms)
    }

    fn runs(&self, hold: &crate::store::SlotHold) -> bool {
        super::slot::build_runs(&self.config, hold)
    }

    fn expired(&self, hold: &crate::store::SlotHold) -> bool {
        // A role session's hold has no slot directory, and its command is
        // another account's, which its own guard stops at its timeout.
        if hold.repo.is_empty() {
            let none = crate::ports::job_runner::slots::Expired {
                set_aside: None,
                survivors: Vec::new(),
                busy: false,
            };
            return record_expired(&self.config, hold, Some(&none));
        }
        if self.runs_here(&hold.host) {
            let left = super::slot::expire_here(&self.config, hold);
            return record_expired(&self.config, hold, left.as_ref());
        }
        // A worker answers on a connection its own thread reads: ask from
        // another, and free the slot once the expiry is recorded.
        let expiring = self.expiring.clone();
        if !expiring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(hold.key.clone())
        {
            return false;
        }
        let (config, hold, shared) = (self.config.clone(), hold.clone(), self.shared.clone());
        named_thread("hold-expiry", move || {
            let work = shared.upgrade().map(|shared| shared.work.clone());
            let _cpu = work.as_ref().map(|work| work.cpu_span("slot hold expiry"));
            let left = shared
                .upgrade()
                .and_then(|shared| super::slot::expire_on_worker(&shared, &hold.host, &hold));
            if record_expired(&config, &hold, left.as_ref())
                && let Some(shared) = shared.upgrade()
            {
                shared
                    .slots(&hold.host)
                    .free_key_reason(&hold.key, "past deadline");
            }
            expiring
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&hold.key);
        });
        false
    }

    fn check_on_worker(&self, hold: &crate::store::SlotHold) {
        let key = format!("check {}", hold.key);
        if !self
            .expiring
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.clone())
        {
            return;
        }
        let (config, hold, shared) = (self.config.clone(), hold.clone(), self.shared.clone());
        let expiring = self.expiring.clone();
        named_thread("hold-check", move || {
            let work = shared.upgrade().map(|shared| shared.work.clone());
            let _cpu = work.as_ref().map(|work| work.cpu_span("slot hold check"));
            if let Some(shared) = shared.upgrade() {
                drop_if_unlisted(&config, &shared, &hold);
            }
            expiring
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
        });
    }

    fn ended(&self, keys: &[String]) -> Vec<String> {
        let Some(shared) = self.shared.upgrade() else {
            return Vec::new();
        };
        match Store::open_configured(&self.config, Arc::new(SystemClock))
            .and_then(|store| store.ended_jobs(keys))
        {
            Ok(ended) => ended
                .into_iter()
                .filter(|(_, ticket)| ticket.is_none_or(|ticket| !shared.starts.under_way(ticket)))
                .map(|(key, _)| key)
                .collect(),
            Err(error) => {
                eprintln!("yardd: reading which jobs that hold a slot have ended: {error}");
                Vec::new()
            }
        }
    }

    /// A configured host with no worker: yardd's own processes. The review
    /// worker is not one.
    fn runs_here(&self, host: &str) -> bool {
        super::slot::runs_here(&self.config, host)
    }
}

/// Ask `hold`'s runner ([`super::slot::guards_of`]) which guards run, and drop the hold when its guard is
/// not named: the question goes out after the claim, so a running guard is in
/// the answer. A worker that cannot say (not connected, an error, no
/// listing) leaves the hold for the next sweep.
pub(crate) fn drop_if_unlisted(config: &Config, shared: &Shared, hold: &crate::store::SlotHold) {
    if shared.lock().awaiting.contains(&hold.host) {
        return;
    }
    let Ok(listed) = super::slot::guards_of(config, shared, hold) else {
        return;
    };
    if listed.contains(&hold.key) {
        return;
    }
    let dropped = Store::open_configured(config, Arc::new(SystemClock))
        .and_then(|store| store.drop_slot_hold(&hold.key));
    match dropped {
        Ok(()) => shared
            .slots(&hold.host)
            .free_key_reason(&hold.key, "guard not listed"),
        Err(error) => eprintln!("yardd: dropping the slot hold {}: {error}", hold.key),
    }
}

/// The state `yardd` starts with: its keys and, from `store`, a pause given
/// before a restart, which still holds: nothing launches until `yard resume`.
pub fn started(
    config: &Config,
    store: &Store,
    keys: Vec<String>,
) -> Result<Arc<Shared>, ServiceError> {
    let shared = Arc::new(Shared::new(configured_build_cap(config)?));
    shared.keep_holds(Arc::new(StoreHolds {
        config: config.clone(),
        shared: Arc::downgrade(&shared),
        expiring: Arc::default(),
    }));
    shared.read_local_gauges();
    shared.lock().keys = keys;
    shared.lock().restore_pause(store)?;
    // No wait of an earlier run is still open.
    store.waiters_reset()?;
    // Every role is present for `[alerts] present_minutes` from now.
    store.service_started()?;
    // The roles may have changed while yardd was down.
    store.free_role_ids(&config.role_names())?;
    Ok(shared)
}

/// Start the thread that reserves the local hosts' jobs once the deploy that
/// kept [`reserve_at_start`] from it ends; none is started when no local host
/// waits on one.
fn start_reserver(config: &Config, yard: &Path, shared: &Arc<Shared>) {
    let waits = config
        .hosts
        .keys()
        .any(|host| !config.remote(host) && shared.lock().awaiting.contains(host));
    if !waits {
        return;
    }
    let (config, yard, shared) = (config.clone(), yard.to_path_buf(), shared.clone());
    named_thread("reserver", move || {
        loop {
            let cpu = shared.work.cpu_span("local job reservation");
            let done = Store::open_configured(&config, Arc::new(SystemClock))
                .map_err(ServiceError::from)
                .and_then(|store| {
                    super::pass::reserve_confirmed(&config, &store, &shared, &|| {
                        let live = live_ports(&config, &yard, None, &TokenCache::default())?;
                        Ok(Box::new(live.jobs))
                    })
                });
            match done {
                Ok(true) => break,
                Ok(false) => {}
                Err(error) => eprintln!("yardd: reserving the local jobs: {error}"),
            }
            drop(cpu);
            std::thread::sleep(CONFIRM_POLL);
        }
        shared.wake.raise();
    });
}

/// Run `yardd` until it is killed: bind the socket, start the dispatcher
/// and serve the CLI. Work in flight survives a kill, since each pass
/// derives its position afresh.
#[allow(clippy::large_stack_frames)] // the stored-settings read grew the frame past the lint; it runs once on a big thread stack
pub fn main() -> Result<(), ServiceError> {
    let args = Args::parse();
    let (config, file) = Config::load_with_file(&args.config)?;
    config
        .check_mac_home_here()
        .map_err(ServiceError::RoleAccount)?;
    // SAFETY: geteuid has no preconditions.
    config
        .check_daemon_role_uid(unsafe { libc::geteuid() })
        .map_err(ServiceError::RoleAccount)?;
    // Before any thread starts: it sets the process's time zone.
    crate::store::cards::set_process_zone(
        config
            .console
            .as_ref()
            .and_then(|console| console.time_zone.as_deref()),
    )
    .map_err(ServiceError::TimeZone)?;
    // `yardd`'s own git, and anything it starts, find their programs on
    // `[jobs] path` and on nothing of the PATH it was started with
    // (settings.md, "What a check runs with"). Jobs and checks are given
    // it explicitly as well.
    // SAFETY: called from `main` before a thread starts, so nothing else
    // reads or writes the environment while it changes.
    unsafe { std::env::set_var("PATH", &config.jobs.path) };
    Store::own(&config.database)?;
    // Before the copy a migration makes, which may need the space.
    rehearse::clear_left(&config.database);
    quick_check::at_start(&config.database, SystemClock.now()).map_err(ServiceError::QuickCheck)?;
    check_install(&config)?;
    let keys = load_keys(&config).map_err(ServiceError::Key)?;
    let yard = std::env::current_exe().map_err(ServiceError::Exe)?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let store = Store::open_marking_migration(&config, clock.clone())?;
    quick_check::alert_earlier(&store, &config.database, clock.now())?;
    workers::check_tokens(&config, &store).map_err(ServiceError::WorkerToken)?;
    if store.review_trusted()?
        && let Some(why) = config.review_trust_refusal()
    {
        return Err(ServiceError::ReviewTrust(why));
    }
    let parks = pipeline_parks(&config, &store)?;
    if !parks.is_empty() {
        if !args.accept_pipeline_parks {
            return Err(ServiceError::PipelineParks(parks));
        }
        for park in &parks {
            eprintln!("yardd: will park pipeline_changed: {park}");
        }
    }
    // A stored value the file no longer allows is ignored, and yardd starts
    // (`docs/design/settings.md`); the file alone was checked by its load.
    crate::settings::at_start(&config, &store)?;
    let shared = started(&config, &store, keys)?;
    // A host whose jobs run in a worker is reserved once its worker first
    // registers; until then nothing launches there. Startup never waits on it.
    reserve_at_start(&config, &store, &shared, &|| {
        let live = live_ports(&config, &yard, None, &TokenCache::default())?;
        Ok(Box::new(live.jobs))
    })?;
    drop(store);
    start_reserver(&config, &yard, &shared);
    // The one config in force, which every component reads at each use and
    // `yard config reload` replaces (`docs/design/settings.md`).
    let current = crate::config::Live::loaded(config.clone(), file);
    super::outside::start(&current, &shared);
    let workers = shared.workers.clone();
    // The deployer runs whether or not `[tools]` is in the file now: it looks
    // at the config in force each time round, so a reload that adds or drops
    // the section starts or ends its work with no restart.
    start_deployer(&current, &yard, &shared);
    let lanes: Arc<dyn Lanes> = Arc::new(LiveLanes {
        config: current.clone(),
        yard: yard.clone(),
        workers: workers.clone(),
        tokens: shared.tokens.clone(),
        lane_tokens: LaneTokens::default(),
    });
    let listener = bind(
        &config.service.socket,
        config.service.socket_group.as_deref(),
    )?;
    start_listeners(&current, &yard, &clock, &shared, &lanes)?;
    // Decisions, notes and subject posts reach running sessions
    // (`docs/design/harness.md` section 2).
    let deliverer = crate::sends::Deliverer {
        config: current.clone(),
        clock: clock.clone(),
        lanes: lanes.clone(),
        busy: Default::default(),
        work: shared.work.clone(),
    };
    named_thread("deliverer", move || deliverer.run());
    start_pusher(&current, &clock, &shared)?;
    start_deploys(&current, &args.config, &clock, &shared);
    start_machines(&current, &clock, &shared, &lanes);
    super::skills::start(&current, &yard, &clock, &shared);
    let dispatcher = Dispatcher::new(&current, clock.clone(), lanes.clone(), shared.clone())?;
    named_thread("dispatcher", move || dispatcher.run());
    let server = server::Server {
        config: current,
        clock,
        lanes,
        shared,
        request_timeout: server::REQUEST_TIMEOUT,
        response_timeout: server::RESPONSE_TIMEOUT,
    };
    server.serve(listener);
    Ok(())
}

/// Start the sender of notifications to the owner's devices, on a thread of
/// its own so a push service that never answers delays nothing else: its own
/// function so `main`'s frame stays small (t-470).
pub(super) fn start_pusher(
    current: &crate::config::Live,
    clock: &Arc<dyn Clock>,
    shared: &Arc<Shared>,
) -> Result<(), ServiceError> {
    let config = current.get();
    let transport: Arc<dyn crate::push::Transport> =
        Arc::new(crate::push::Live::new(crate::push::SEND_LIMIT));
    #[cfg(feature = "app-live-tests")]
    let transport = crate::push::app_live::transport(transport);
    let pusher = crate::push::Pusher::new(
        (*config).clone(),
        clock.clone(),
        shared.push.clone(),
        transport,
        &Store::open_configured(&config, clock.clone())?,
    )?
    .following(current.clone());
    let work = shared.work.clone();
    named_thread("pusher", move || pusher.run(&work));
    Ok(())
}

/// Start the pass over rented machines, on a thread of its own since a
/// service may take long to answer. Off until renting is turned on.
fn start_machines(
    current: &crate::config::Live,
    clock: &Arc<dyn Clock>,
    shared: &Arc<Shared>,
    lanes: &Arc<dyn Lanes>,
) {
    use super::machines::{asks::READY, watcher::Watcher};
    if !READY {
        return;
    }
    let watcher = Arc::new(Watcher::new(
        current.clone(),
        clock.clone(),
        shared.clone(),
        lanes.clone(),
        Box::new(|config, name| Some(Arc::new(super::rental_for(config, name)?))),
        Box::new(|config| Some(Arc::new(super::private_network(config)?))),
    ));
    named_thread("machines", move || watcher.run());
}

/// Start the engine that runs a deploy of yard itself, on a thread of its
/// own since a step waits minutes for the hosts: its own function so
/// `main`'s frame stays small (t-470).
pub(super) fn start_deploys(
    current: &crate::config::Live,
    config: &Path,
    clock: &Arc<dyn Clock>,
    shared: &Arc<Shared>,
) {
    let engine = crate::service::deploy::Engine::new(
        current.clone(),
        config.to_path_buf(),
        clock.clone(),
        shared.clone(),
    );
    named_thread("deploys", move || engine.run());
}

/// Start the deployer, which pins worker builds and deploys tools: its own
/// function so `main`'s frame stays small (t-470).
pub(super) fn start_deployer(current: &crate::config::Live, yard: &Path, shared: &Arc<Shared>) {
    shared.workers.set_pinning(current.get().tools.is_some());
    let (read_config, read_yard, read_tokens) =
        (current.clone(), yard.to_path_buf(), shared.tokens.clone());
    let deployer = tools::Deployer::new(current, shared.workers.clone()).with_pr_text(Box::new(
        move |repo, pr, sha| {
            let live = live_ports(&read_config.get(), &read_yard, Some(repo), &read_tokens).ok()?;
            let _reading = reading("service::deploy_pr_text");
            let text = crate::ports::github::GitHub::merged_pr(
                &live.code_host,
                repo,
                &crate::types::CommitSha(sha.to_string()),
                pr.map(crate::types::PrNumber),
            )
            .ok()??;
            Some((text.title, text.body))
        },
    ));
    let work = shared.work.clone();
    named_thread("tools", move || deployer.run(&work));
}

/// Start the worker listener and the console, when the config asks for
/// them: their own function so `main`'s frame stays small (t-470).
pub(super) fn start_listeners(
    current: &crate::config::Live,
    yard: &Path,
    clock: &Arc<dyn Clock>,
    shared: &Arc<Shared>,
    lanes: &Arc<dyn Lanes>,
) -> Result<(), ServiceError> {
    let config = current.get();
    if let Some(addr) = config.service.worker_listen {
        let tcp = std::net::TcpListener::bind(addr)
            .map_err(|source| ServiceError::WorkerListen { addr, source })?;
        let workers = workers::Listener {
            config: current.clone(),
            yard: yard.to_path_buf(),
            shared: shared.clone(),

            silence: workers::SILENCE,

            register_timeout: workers::REGISTER_TIMEOUT,
        };
        named_thread("workers", move || workers.serve(tcp));
    }
    if let Some(console) = &config.console {
        let addr = console.listen;
        console::relying_party(console).map_err(ServiceError::Passkey)?;
        let tcp = console::bind(addr).map_err(|source| ServiceError::Console { addr, source })?;
        // The restart suite (t-934) reads this line to know the port is yardd's.
        eprintln!("yardd: console listening on {addr}");
        let console = console::Console {
            config: current.clone(),
            clock: clock.clone(),
            shared: shared.clone(),
            lanes: lanes.clone(),
            timeout: Duration::from_secs(5),
        };
        named_thread("console", move || console.serve(tcp));
    }
    Ok(())
}

/// The hosts that run a worker, in config order: those with a worker
/// connected, and those not connected.
pub(crate) fn workers_up(config: &Config, shared: &Shared) -> (Vec<String>, Vec<String>) {
    let (mut up, mut down) = (Vec::new(), Vec::new());
    for (name, host) in &config.hosts {
        if host.worker_token.is_none() {
            continue;
        }
        match shared.workers.get(name).is_some() {
            true => up.push(name.clone()),
            false => down.push(name.clone()),
        }
    }
    (up, down)
}

/// Send `restart` to the worker of each of `hosts`, in order, and return the
/// hosts it did not reach. The worker re-execs itself; its jobs outlive it
/// (worker.md, section 5).
pub(crate) fn restart_workers(shared: &Shared, hosts: &[String]) -> Vec<String> {
    let mut missed = Vec::new();
    for name in hosts {
        let sent = shared
            .workers
            .get(name)
            .map(|c| c.send(&crate::worker::protocol::Message::Restart));
        if !matches!(sent, Some(Ok(()))) {
            eprintln!("yardd: restart workers: the worker on {name} was not reached");
            missed.push(name.clone());
        }
    }
    missed
}

/// What a restart-workers press says: the hosts whose workers were sent
/// `restart` (`restarted`), those with no worker connected (`down`), and those
/// whose worker dropped before the message went (`missed`).
pub(crate) fn restart_text(restarted: &[String], down: &[String], missed: &[String]) -> String {
    let mut text = match restarted.is_empty() && missed.is_empty() {
        true => "No worker is connected".to_string(),
        false if restarted.is_empty() => "No worker was restarted".to_string(),
        false => format!("Restarted the workers on {}", restarted.join(", ")),
    };
    if !missed.is_empty() {
        text += &format!("; not reached: {}", missed.join(", "));
    }
    if !down.is_empty() {
        let sep = if restarted.is_empty() && missed.is_empty() {
            ": "
        } else {
            "; not connected: "
        };
        text += &format!("{sep}{}", down.join(", "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::slots::Expired;
    use crate::store::SlotHold;

    #[test]
    fn a_thread_of_yardd_carries_its_name() {
        let name = named_thread("dispatcher", || {
            std::thread::current().name().map(str::to_string)
        });
        assert_eq!(name.join().unwrap().as_deref(), Some("dispatcher"));
    }

    /// A worker that did not answer at expiry (disconnected), or whose guard
    /// still held the slot's lock, leaves the hold, so the slot and its
    /// directory name stay taken until the worker confirms the set-aside
    /// (D-848-5); an answer records it and frees the hold.
    #[test]
    fn an_expired_hold_stays_until_its_host_confirms_the_set_aside() {
        let root = crate::testing::TempDir::new("daemon", "record-expired");
        let db = root.join("yard.db");
        let text = crate::config::testing::full(&db.display().to_string());
        let config = Config::parse(&text, &root).unwrap();
        let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
        let id = crate::store::testing::ticket(&store, "t", &[]).id;
        let hold = SlotHold {
            key: format!("t-{}-build-1.slot.x", id.0),
            host: config.service.host.clone(),
            ticket: Some(id.0),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: Some(1),
            claim_by_ms: None,
            guard_pid: Some(77),
            started_ms: Some(1),
        };
        store.keep_slot_hold(&hold).unwrap();
        let kept = || store.slot_holds(&hold.host).unwrap().len();

        assert!(!record_expired(&config, &hold, None), "the host was silent");
        assert_eq!(kept(), 1);
        let busy = Expired {
            survivors: Vec::new(),
            set_aside: None,
            busy: true,
        };
        assert!(!record_expired(&config, &hold, Some(&busy)));
        assert_eq!(kept(), 1);
        let aside = Expired {
            survivors: vec![78],
            set_aside: Some(root.join("slot-1.expired-x-77")),
            busy: false,
        };
        assert!(record_expired(&config, &hold, Some(&aside)));
        assert_eq!(kept(), 0);
    }
}
