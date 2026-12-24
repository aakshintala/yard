//! The end of a supervised model job (t-1757): kill what the job started,
//! wherever it went, and leave alone the harness's shared per-user hub and
//! what runs below it (`docs/design/worker.md`, section 7).
//!
//! A check has nothing to spare, so its end uses its group, session, cgroup
//! and tree as they are (`super::super::supervise`). A model job may have
//! started Fiber's hub, which runs other jobs' sessions, so here every
//! process is told from the hub's before it is killed.
//!
//! Holds: finding the hub's process, sorting what a job started, the kills,
//! and the reaper that runs while the harness does.
//!
//! Edit it for: what the end of a model job kills, spares or names.

use super::*;

/// How long the end of a model job keeps killing.
const JOB_END_WAIT: Duration = Duration::from_secs(2);

/// How long the hub's socket has to take a connection.
const HUB_WAIT: Duration = Duration::from_secs(2);

/// How often an adopted orphan that ended is reaped while the harness runs.
const REAP_EVERY: Duration = Duration::from_secs(1);

/// Whether this process leads its own session, as a supervisor does. Only
/// then is everything below it and in its session the job's: a test that
/// runs a job in its own process has others there.
pub(in crate::ports::job_runner) fn leads_session() -> bool {
    // SAFETY: getsid and getpid take plain integers and touch no memory.
    unsafe { libc::getsid(0) == libc::getpid() }
}

/// Reaps the orphans a model job leaves to this process while its harness
/// runs, so none stays a zombie that `kill(pid, 0)` still finds.
pub(in crate::ports::job_runner) struct Reaper(Arc<Mutex<bool>>);

impl Reaper {
    /// `harness` gives the running harness's pid, whose status its driver
    /// reads, or `None` while there is none: nothing is reaped then.
    pub fn start(harness: impl Fn() -> Option<u32> + Send + 'static) -> Reaper {
        let over = Arc::new(Mutex::new(false));
        let shared = Arc::clone(&over);
        thread::spawn(move || {
            loop {
                thread::sleep(REAP_EVERY);
                let over = shared.lock().unwrap_or_else(PoisonError::into_inner);
                if *over {
                    return;
                }
                if let Some(pid) = harness() {
                    reap_orphans(pid);
                }
            }
        });
        Reaper(over)
    }

    /// No pass runs once this returns, so a command started after it keeps
    /// its status for whoever waits for it.
    pub fn stop(self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

/// Kill what the model job in `dir` started: every process marked with its
/// [`CHECK_ID`] and, when the job's own supervisor asks (`own`), every
/// process below this one and in its session. The hub and what is below it
/// are spared. `ran` is how long the job ran, to name the orphans whose
/// environment the host hides. Returns the line for the job's log that names
/// what was not ended, if anything.
pub(in crate::ports::job_runner) fn end_started(
    dir: &Path,
    own: bool,
    ran: Option<Duration>,
) -> Option<String> {
    let hub = || match harness::fiber::default_socket() {
        Ok(path) => hub_at(&path),
        // No hub can listen where Fiber itself finds no path for one.
        Err(_) => Ok(None),
    };
    end_with(dir, own, ran, hub).unwrap_or_else(|error| {
        Some(format!(
            "could not look for processes the job started: {error}"
        ))
    })
}

fn end_with(
    dir: &Path,
    own: bool,
    ran: Option<Duration>,
    find_hub: impl Fn() -> Result<Option<i32>, String>,
) -> Result<Option<String>, PortError> {
    use std::os::unix::ffi::OsStrExt;
    let mut mark = format!("{CHECK_ID}=").into_bytes();
    mark.extend_from_slice(dir.as_os_str().as_bytes());
    let me = std::process::id() as i32;
    let deadline = Instant::now() + JOB_END_WAIT;
    // Looked for once, and only when the job left something.
    let mut hub = None;
    loop {
        let (marked, unread) = marked(&mark, ran)?;
        let table = table()?;
        let session = match own {
            true => session_members(me)?,
            false => Vec::new(),
        };
        let mut found = Found {
            session,
            others: marked,
        };
        if own {
            found.others.extend(descendants(&table, me));
        }
        if found.none_but(me) {
            return Ok(note(&[], &[], &unread));
        }
        let hub = match hub.get_or_insert_with(&find_hub) {
            Ok(hub) => *hub,
            Err(error) => {
                return Ok(Some(format!(
                    "processes {:?} the job started were left running: \
                     could not tell them from Fiber's shared hub: {error}",
                    found.all(me)
                )));
            }
        };
        let sorted = sort(&table, me, &found, hub, |pid| began_before(pid, hub));
        if sorted.kill.is_empty() || Instant::now() >= deadline {
            let unread: Vec<i32> = unread
                .into_iter()
                .filter(|pid| !sorted.spared.contains(pid))
                .collect();
            return Ok(note(&sorted.kill, &sorted.unsure, &unread));
        }
        for pid in sorted.kill {
            // SAFETY: kill takes plain integers and touches no memory.
            unsafe { libc::kill(pid, SIGKILL) };
        }
        thread::sleep(POLL / 4);
    }
}

/// The live processes a look found.
struct Found {
    /// Those in the supervisor's own session.
    session: Vec<i32>,
    /// Those below the supervisor or carrying the job's mark.
    others: Vec<i32>,
}

impl Found {
    fn all(&self, me: i32) -> Vec<i32> {
        let mut all: Vec<i32> = [&self.session[..], &self.others[..]].concat();
        all.retain(|pid| *pid != me);
        all.sort_unstable();
        all.dedup();
        all
    }

    fn none_but(&self, me: i32) -> bool {
        self.all(me).is_empty()
    }
}

#[derive(Debug, Default, PartialEq)]
struct Sorted {
    kill: Vec<i32>,
    /// Neither killed nor known to be the hub's: see [`sort`].
    unsure: Vec<i32>,
    /// The hub and what is below it.
    spared: Vec<i32>,
}

/// Sort what a job started into what its end kills and what it leaves.
///
/// The hub and everything below it are spared, but never this process `me`
/// or what is below it: a supervisor can itself run below a hub.
///
/// When the job itself started the hub, a command that detached from one of
/// the hub's sessions, maybe another job's, is handed to this supervisor as
/// the job's own orphans are. A process is then the job's for certain when it
/// is in the supervisor's session and the hub is not, when it began before
/// the hub (`older`), or when it is below one that is. The rest are left and
/// named.
fn sort(
    table: &[Row],
    me: i32,
    found: &Found,
    hub: Option<i32>,
    older: impl Fn(i32) -> bool,
) -> Sorted {
    let mut all = found.all(me);
    let Some(hub) = hub.filter(|hub| *hub != me) else {
        return Sorted {
            kill: all,
            ..Sorted::default()
        };
    };
    // The walk stops at this process: its row is left out.
    let without_me: Vec<Row> = table.iter().filter(|row| row.0 != me).copied().collect();
    let mut spared = descendants(&without_me, hub);
    spared.push(hub);
    let started_hub = all.contains(&hub);
    all.retain(|pid| !spared.contains(pid));
    if !started_hub {
        return Sorted {
            kill: all,
            unsure: Vec::new(),
            spared,
        };
    }
    let in_session = |pid: &i32| !found.session.contains(&hub) && found.session.contains(pid);
    let mut certain: Vec<i32> = Vec::new();
    for pid in &all {
        if in_session(pid) || older(*pid) {
            certain.push(*pid);
            certain.extend(descendants(&without_me, *pid));
        }
    }
    let (kill, unsure) = all.into_iter().partition(|pid| certain.contains(pid));
    Sorted {
        kill,
        unsure,
        spared,
    }
}

/// The line a model job's log carries for what its end left, if any.
fn note(running: &[i32], unsure: &[i32], unread: &[i32]) -> Option<String> {
    let mut parts = Vec::new();
    if !running.is_empty() {
        parts.push(format!("processes {running:?} the job started still run"));
    }
    if !unsure.is_empty() {
        parts.push(format!(
            "processes {unsure:?} were left running: the job started Fiber's shared hub, \
             and they may belong to another job's session in it"
        ));
    }
    if !unread.is_empty() {
        parts.push(format!(
            "could not tell whether processes {unread:?} belong to the job: \
             they began while it ran and their environment is hidden"
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// The process that listens on the hub's socket at `path`: `None` when no
/// hub runs, an error when one may and its process cannot be told.
fn hub_at(path: &Path) -> Result<Option<i32>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let to = path.to_path_buf();
    // A connection to a socket whose queue is full blocks without a limit.
    thread::spawn(move || {
        let _ = tx.send(std::os::unix::net::UnixStream::connect(to).map(|hub| peer_pid(&hub)));
    });
    match rx.recv_timeout(HUB_WAIT) {
        Ok(Ok(Some(pid))) if pid_exists(pid as u32) => Ok(Some(pid)),
        Ok(Ok(_)) => Err("its socket does not name a running process".to_string()),
        Ok(Err(error))
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Ok(Err(error)) => Err(format!("its socket: {error}")),
        Err(_) => Err("its socket took no connection".to_string()),
    }
}

/// The process at the other end of `stream`: for a connection to a socket,
/// the one that listens on it.
#[cfg(target_os = "linux")]
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for the call and `len` is its size.
    let got = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    (got == 0 && cred.pid > 0).then_some(cred.pid)
}

#[cfg(target_os = "macos")]
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `pid` and `len` are valid for the call and `len` is its size.
    let got = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    (got == 0 && pid > 0).then_some(pid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn peer_pid(_stream: &std::os::unix::net::UnixStream) -> Option<i32> {
    None
}

/// Whether `pid` certainly began before `hub`. Never known off Linux.
#[cfg(target_os = "linux")]
fn began_before(pid: i32, hub: Option<i32>) -> bool {
    // Field 22 of `/proc/<pid>/stat`, clock ticks since boot; the fields
    // after the command's closing parenthesis begin with the third.
    let ticks = |pid: i32| -> Option<u64> {
        let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = text.rsplit_once(')')?;
        rest.split_whitespace().nth(19)?.parse().ok()
    };
    ticks(pid)
        .zip(hub.and_then(ticks))
        .is_some_and(|(pid, hub)| pid < hub)
}

#[cfg(not(target_os = "linux"))]
fn began_before(_pid: i32, _hub: Option<i32>) -> bool {
    false
}

/// The host's process table.
#[cfg(target_os = "linux")]
fn table() -> Result<Vec<Row>, PortError> {
    process_table()
}

/// From `ps`, where there is no `/proc`: the `ps` itself, gone by now, is
/// left out.
#[cfg(not(target_os = "linux"))]
fn table() -> Result<Vec<Row>, PortError> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,stat="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| failed(format!("ps: {error}")))?;
    if !out.status.success() {
        return Err(failed(format!("ps: {}", out.status)));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let rows = text.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let pid: i32 = fields.next()?.parse().ok()?;
        let ppid = fields.next()?.parse().ok()?;
        Some((pid, ppid, fields.next()?.starts_with('Z')))
    });
    Ok(rows.filter(|row| pid_exists(row.0 as u32)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: i32 = 20;

    fn found(session: &[i32], others: &[i32]) -> Found {
        Found {
            session: session.to_vec(),
            others: others.to_vec(),
        }
    }

    #[test]
    fn with_no_hub_all_but_the_supervisor_is_killed() {
        let table = [(ME, 1, false), (21, ME, false), (22, 21, false)];
        let sorted = sort(&table, ME, &found(&[ME, 21], &[21, 22]), None, |_| false);
        assert_eq!(sorted.kill, [21, 22]);
        assert!(sorted.unsure.is_empty());
    }

    /// The job started the hub (30): the hub and its session's command live,
    /// what is the job's for certain dies, and an orphan that may have come
    /// from the hub is neither.
    #[test]
    fn a_hub_the_job_started_is_spared_with_all_below_it() {
        let table = [
            (ME, 1, false),
            (21, ME, false), // in the supervisor's session
            (22, ME, false), // began before the hub
            (23, 22, false), // its child, begun after
            (24, ME, false), // an orphan begun after the hub
            (30, ME, false), // the hub
            (31, 30, true),  // a zombie of it
            (32, 31, false), // a command below
        ];
        let found = found(&[ME, 21], &[21, 22, 23, 24, 30, 32]);
        let sorted = sort(&table, ME, &found, Some(30), |pid| pid == 22);
        assert_eq!(sorted.kill, [21, 22, 23]);
        assert_eq!(sorted.unsure, [24]);
        let mut spared = sorted.spared;
        spared.sort_unstable();
        assert_eq!(spared, [30, 32]);
    }

    /// Being in the supervisor's session says nothing when the hub is there
    /// too: its sessions' commands may be.
    #[test]
    fn a_hub_in_the_supervisors_session_is_spared() {
        let table = [(ME, 1, false), (21, ME, false), (30, ME, false)];
        let found = found(&[ME, 21, 30], &[21, 30]);
        let sorted = sort(&table, ME, &found, Some(30), |_| false);
        assert!(sorted.kill.is_empty());
        assert_eq!(sorted.unsure, [21]);
    }

    /// A supervisor that itself runs below a hub still ends what it started.
    #[test]
    fn a_hub_above_the_supervisor_spares_none_of_the_jobs_processes() {
        let table = [
            (30, 1, false),
            (ME, 30, false),
            (21, ME, false),
            (33, 30, false),
        ];
        let sorted = sort(&table, ME, &found(&[], &[21]), Some(30), |_| false);
        assert_eq!(sorted.kill, [21]);
        assert!(sorted.unsure.is_empty());
        assert!(!sorted.spared.contains(&ME) && !sorted.spared.contains(&21));
    }

    #[test]
    fn the_hub_is_the_process_that_listens_and_a_dead_socket_is_no_hub() {
        let dir = crate::testing::TempDir::new("job-end", "hub");
        let path = dir.path().join("hub");
        assert_eq!(hub_at(&path), Ok(None));
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        assert_eq!(hub_at(&path), Ok(Some(std::process::id() as i32)));
        drop(listener);
        assert_eq!(hub_at(&path), Ok(None));
    }

    /// When the hub cannot be told, nothing is killed and the log says what
    /// was left.
    #[test]
    fn an_unknown_hub_leaves_the_jobs_processes_and_names_them() {
        let dir = crate::testing::TempDir::new("job-end", "unknown-hub");
        let mut child = crate::testing::command("/bin/sh")
            .args(["-c", "read line"])
            .env(CHECK_ID, dir.path())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        // The mark is there once the child has replaced this program's image.
        let environ = || fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
        let until = Instant::now() + Duration::from_secs(30);
        while cfg!(target_os = "linux")
            && !String::from_utf8_lossy(&environ()).contains(CHECK_ID)
            && Instant::now() < until
        {
            thread::sleep(Duration::from_millis(10));
        }
        let left = end_with(dir.path(), false, None, || Err("no answer".into())).unwrap();
        let ran = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        if cfg!(target_os = "linux") {
            let left = left.expect("a note");
            assert!(left.contains(&pid.to_string()), "{left}");
            assert!(left.contains("no answer"), "{left}");
        }
        assert!(ran, "the child was killed");
    }
}
