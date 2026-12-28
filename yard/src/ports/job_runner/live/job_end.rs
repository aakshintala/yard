//! The end of a supervised model job (t-1757): kill what the job started,
//! wherever it went, and leave alone the harness's shared per-user hub and
//! what runs below it (`docs/design/worker.md`, section 7).
//!
//! A check has nothing to spare, so its end uses its group, session, cgroup
//! and tree as they are (`super::super::supervise`). A model job may have
//! started Fiber's hub, which runs other jobs' sessions, so here every
//! process is told from the hub's before it is killed.
//!
//! Holds: the job's inherited mark, a Fiber session's mark, finding hub processes, sorting what a
//! job started, the kills, and the watch that runs while the harness does.
//!
//! Edit it for: what the end of a model job kills, spares or names.

use super::*;

/// How long the end of a model job keeps killing.
const JOB_END_WAIT: Duration = Duration::from_secs(2);

/// How often a running job reaps its ended orphans.
const WATCH_EVERY: Duration = Duration::from_millis(200);

/// How often a running Linux job looks for a hub to unmark.
const HUB_WATCH_EVERY: Duration = Duration::from_secs(2);

/// A scan is due only after two seconds have passed since the previous one.
fn hub_watch_due(last: Instant, now: Instant) -> bool {
    now.duration_since(last) >= HUB_WATCH_EVERY
}

/// Whether this process leads its own session, as a supervisor does. Only
/// then is everything below it and in its session the job's: a test that
/// runs a job in its own process has others there.
pub(in crate::ports::job_runner) fn leads_session() -> bool {
    // SAFETY: getsid and getpid take plain integers and touch no memory.
    unsafe { libc::getsid(0) == libc::getpid() }
}

/// Mark this supervisor, and so everything the job in `dir` starts, with a
/// soft `RLIMIT_LOCKS` of the job's own. Linux enforces no such limit, and a
/// process keeps it through `setsid`, a cleared environment and the loss of
/// its parent. A hub has it taken off ([`unmark_hubs`]), so what the hub
/// starts after that does not carry it. Not set where there is no such
/// limit, or a hard limit is below it.
pub(in crate::ports::job_runner) fn mark_started(dir: &Path) {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: rlimit is plain integers, and both calls only read or
        // write the one passed.
        unsafe {
            let mut limit: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_LOCKS, &mut limit) == 0 {
                limit.rlim_cur = mark_of(dir);
                libc::setrlimit(libc::RLIMIT_LOCKS, &limit);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = dir;
}

/// The limit that marks what the job in `dir` started.
#[cfg(target_os = "linux")]
fn mark_of(dir: &Path) -> libc::rlim_t {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    dir.hash(&mut hasher);
    // High enough to be no real limit, and below "unlimited".
    (hasher.finish() >> 2) | (1 << 62)
}

/// The soft and hard `RLIMIT_LOCKS` of `pid`.
#[cfg(target_os = "linux")]
fn locks_limit(pid: i32) -> Option<libc::rlimit> {
    // SAFETY: rlimit is plain integers; prlimit sets nothing when the new
    // limit is null and writes only the old one.
    unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        let read = libc::prlimit(pid, libc::RLIMIT_LOCKS, std::ptr::null(), &mut limit);
        (read == 0).then_some(limit)
    }
}

/// Whether `pid` carries the mark of the job in `dir`.
#[cfg(target_os = "linux")]
fn carries(pid: i32, dir: &Path) -> bool {
    locks_limit(pid).is_some_and(|limit| limit.rlim_cur == mark_of(dir))
}

#[cfg(not(target_os = "linux"))]
fn carries(_pid: i32, _dir: &Path) -> bool {
    false
}

/// Take the job's mark off each of `hubs` and everything below it, never off
/// this process `me` or what is below it.
fn unmark_hubs(table: &[Row], me: i32, hubs: &[i32], dir: &Path) {
    let without_me: Vec<Row> = table.iter().filter(|row| row.0 != me).copied().collect();
    for &hub in hubs.iter().filter(|hub| **hub != me) {
        for pid in [vec![hub], descendants(&without_me, hub)].concat() {
            if !carries(pid, dir) {
                continue;
            }
            #[cfg(target_os = "linux")]
            if let Some(mut limit) = locks_limit(pid) {
                limit.rlim_cur = limit.rlim_max;
                // SAFETY: prlimit reads the new limit and writes nothing
                // when the old one is null.
                unsafe {
                    libc::prlimit(pid, libc::RLIMIT_LOCKS, &limit, std::ptr::null_mut());
                }
            }
        }
    }
}

/// Take the job's mark off a hub among what runs below this supervisor. A
/// look that fails is left to the next one, and to the job's end.
fn unmark_started_hubs(dir: &Path) {
    let me = std::process::id() as i32;
    if let Ok(table) = table()
        && let Ok(hubs) = hubs_among(&descendants(&table, me))
    {
        unmark_hubs(&table, me, &hubs, dir);
    }
}

/// Watches a model job while its harness runs: reaps the orphans it leaves
/// to this process, so none stays a zombie that `kill(pid, 0)` still finds,
/// and periodically takes the job's mark off a hub that listens.
pub(in crate::ports::job_runner) struct Reaper(Arc<Mutex<bool>>);

impl Reaper {
    /// Reaping holds the handle's spawn lock so a retry cannot start with
    /// a pid that this pass mistakes for an orphan.
    pub(crate) fn start(dir: PathBuf, harness: harness::Handle) -> Reaper {
        let over = Arc::new(Mutex::new(false));
        let shared = Arc::clone(&over);
        thread::spawn(move || {
            let mut last_hub_watch = Instant::now();
            loop {
                thread::sleep(WATCH_EVERY);
                let over = shared.lock().unwrap_or_else(PoisonError::into_inner);
                if *over {
                    return;
                }
                let running = harness.with_harness_pid(|pid| {
                    if let Some(pid) = pid {
                        reap_orphans(pid);
                    }
                    pid.is_some()
                });
                if running
                    && cfg!(target_os = "linux")
                    && hub_watch_due(last_hub_watch, Instant::now())
                {
                    last_hub_watch = Instant::now();
                    unmark_started_hubs(&dir);
                }
            }
        });
        Reaper(over)
    }

    /// No pass runs once this returns, so a command started after it keeps
    /// its status for whoever waits for it.
    pub(crate) fn stop(self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    }
}

/// Kill what the model job in `dir` started: every process marked with its
/// [`CHECK_ID`] and, when the job's own supervisor asks (`own`), every
/// process below this one and in its session. A hub and what is below it
/// are spared. `ran` is how long the job ran, to name the orphans whose
/// environment the host hides. `worktree` is the job's, for [`sort`]. Returns the line for the job's log that names
/// what was not ended, if anything.
pub(in crate::ports::job_runner) fn end_started(
    dir: &Path,
    own: bool,
    ran: Option<Duration>,
    worktree: Option<&Path>,
) -> Option<String> {
    end_with(dir, CHECK_ID, own, ran, worktree, hubs_among).unwrap_or_else(|error| {
        Some(format!(
            "could not look for processes the job started: {error}"
        ))
    })
}

/// The variable a Fiber session's commands carry: the dir of the job that
/// started the session (t-1762). They run below the shared hub, so nothing
/// else ties them to a job, and `resume` cannot change a session's
/// environment, so it names the session's first job, not the one running.
pub(in crate::ports::job_runner) const FIBER_MARK: &str = "YARD_FIBER_SESSION";

/// The file in the job dir holding the value of its session's [`FIBER_MARK`].
const FIBER_RECORD: &str = "fiber-session-mark";

/// Record the mark of the session the Fiber job in `dir` runs, and return
/// it: `dir` for a new session, and for one that goes on from the job in
/// `from`, that job's record. `None` when that job has none: its session was
/// started before sessions had a mark.
pub(in crate::ports::job_runner) fn record_fiber_mark(
    dir: &Path,
    from: Option<&Path>,
) -> io::Result<Option<String>> {
    let mark = match from {
        None => Some(dir.to_string_lossy().into_owned()),
        Some(from) => fiber_mark(from)?,
    };
    if let Some(mark) = &mark {
        supervise::write_atomic(&dir.join(FIBER_RECORD), mark)?;
    }
    Ok(mark)
}

/// The mark on record for the job in `dir`, if any.
fn fiber_mark(dir: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(dir.join(FIBER_RECORD)) {
        Ok(mark) => Ok(Some(mark).filter(|mark| !mark.is_empty())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Kill what carries the mark of the session the Fiber job in `dir` ran, and
/// nothing else: never by tree, cgroup or process session, which are the
/// hub's. Does nothing for a job with no mark on record. Returns the line
/// for the job's log, as [`end_started`] does.
///
/// Every job of one session shares its mark, so call it only for the job
/// the session last ran.
pub(in crate::ports::job_runner) fn end_fiber(dir: &Path) -> Option<String> {
    let mark = match fiber_mark(dir) {
        Ok(mark) => mark?,
        Err(error) => return Some(format!("could not read the Fiber session's mark: {error}")),
    };
    end_with(Path::new(&mark), FIBER_MARK, false, None, None, hubs_among).unwrap_or_else(|error| {
        Some(format!(
            "could not look for processes the Fiber session started: {error}"
        ))
    })
}

/// [`end_started`] and [`end_fiber`]: `mark_name` is the variable whose
/// value `dir` marks what to end.
fn end_with(
    dir: &Path,
    mark_name: &str,
    own: bool,
    ran: Option<Duration>,
    worktree: Option<&Path>,
    find_hubs: impl Fn(&[i32]) -> Result<Vec<i32>, String>,
) -> Result<Option<String>, PortError> {
    use std::os::unix::ffi::OsStrExt;
    let mut mark = format!("{mark_name}=").into_bytes();
    mark.extend_from_slice(dir.as_os_str().as_bytes());
    let me = std::process::id() as i32;
    let deadline = Instant::now() + JOB_END_WAIT;
    let worktree = worktree.and_then(|dir| fs::canonicalize(dir).ok());
    let inside = |pid: i32| {
        let cwd = fs::read_link(format!("/proc/{pid}/cwd"));
        cwd.is_ok_and(|cwd| worktree.as_ref().is_some_and(|dir| cwd.starts_with(dir)))
    };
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
        // Looked for on each pass: a hub can begin to listen between two.
        let hubs = match find_hubs(&found.all(me)) {
            Ok(hubs) => hubs,
            Err(error) => {
                return Ok(Some(format!(
                    "processes {:?} the job started were left running: \
                     could not tell them from Fiber's shared hub: {error}",
                    found.all(me)
                )));
            }
        };
        if mark_name == CHECK_ID {
            unmark_hubs(&table, me, &hubs, dir);
        }
        // A Fiber session's mark is its own, so all that carries it is the
        // session's, whenever it began.
        let known = |pid| {
            mark_name == FIBER_MARK
                || carries(pid, dir)
                || hubs.iter().all(|&hub| began_before(pid, hub))
        };
        let sorted = sort(&table, me, &found, &hubs, known, inside);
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
    /// The hubs and what is below them.
    spared: Vec<i32>,
}

/// Sort what a job started into what its end kills and what it leaves.
///
/// Every hub and everything below it are spared, but never this process `me`
/// or what is below it: a supervisor can itself run below a hub.
///
/// When the job itself started a hub, a command that detached from one of
/// the hub's sessions, maybe another job's, is handed to this supervisor as
/// the job's own orphans are. A process is then the job's for certain when it
/// is in the supervisor's session and no hub is, when it carries the job's
/// mark or began before every hub (`known`), when it works in the job's
/// worktree (`inside`) and nothing
/// below a hub does, or when it is below one that is. The rest are left and
/// named.
fn sort(
    table: &[Row],
    me: i32,
    found: &Found,
    hubs: &[i32],
    known: impl Fn(i32) -> bool,
    inside: impl Fn(i32) -> bool,
) -> Sorted {
    let mut all = found.all(me);
    let hubs: Vec<i32> = hubs.iter().copied().filter(|hub| *hub != me).collect();
    if hubs.is_empty() {
        return Sorted {
            kill: all,
            ..Sorted::default()
        };
    }
    // The walk stops at this process: its row is left out.
    let without_me: Vec<Row> = table.iter().filter(|row| row.0 != me).copied().collect();
    let below: Vec<i32> = hubs
        .iter()
        .flat_map(|&hub| descendants(&without_me, hub))
        .collect();
    // A session in the hub that works in this worktree may have left
    // commands there too.
    let worktree_tells = !below.iter().any(|&pid| inside(pid));
    let spared = [&below[..], &hubs[..]].concat();
    let started_hub = hubs.iter().any(|hub| all.contains(hub));
    all.retain(|pid| !spared.contains(pid));
    if !started_hub {
        return Sorted {
            kill: all,
            unsure: Vec::new(),
            spared,
        };
    }
    let session_tells = !hubs.iter().any(|hub| found.session.contains(hub));
    let mut certain: Vec<i32> = Vec::new();
    for &pid in &all {
        if (session_tells && found.session.contains(&pid))
            || known(pid)
            || (worktree_tells && inside(pid))
        {
            certain.push(pid);
            certain.extend(descendants(&without_me, pid));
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

/// Those of `pids` that listen on a socket named as Fiber names its hub's,
/// `<FIBER_HOME>/run/hub`, whatever `FIBER_HOME` they were started with.
#[cfg(target_os = "linux")]
fn hubs_among(pids: &[i32]) -> Result<Vec<i32>, String> {
    let sockets =
        fs::read_to_string("/proc/net/unix").map_err(|e| format!("/proc/net/unix: {e}"))?;
    // The fourth field marks a listening socket, the seventh is its inode.
    let listening: Vec<std::ffi::OsString> = sockets
        .lines()
        .filter(|line| line.ends_with("/run/hub"))
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.nth(3)? == "00010000").then_some(())?;
            Some(format!("socket:[{}]", fields.nth(2)?).into())
        })
        .collect();
    let holds = |pid: &i32| {
        let fds = fs::read_dir(format!("/proc/{pid}/fd"));
        fds.into_iter().flatten().flatten().any(|fd| {
            fs::read_link(fd.path())
                .is_ok_and(|to| listening.iter().any(|name| name == to.as_os_str()))
        })
    };
    Ok(pids.iter().copied().filter(holds).collect())
}

/// From `lsof`, where there is no `/proc`.
#[cfg(not(target_os = "linux"))]
fn hubs_among(pids: &[i32]) -> Result<Vec<i32>, String> {
    let list: Vec<String> = pids.iter().map(i32::to_string).collect();
    // It exits 1 when a process has gone or holds no such socket, so only
    // its output is read.
    let out = Command::new("/usr/sbin/lsof")
        .args(["-nP", "-w", "-a", "-U", "-Fpn", "-p", &list.join(",")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("lsof: {error}"))?;
    let mut hubs = Vec::new();
    let mut pid = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(number) = line.strip_prefix('p') {
            pid = number.parse::<i32>().ok();
        } else if line.starts_with('n') && line.ends_with("/run/hub") {
            hubs.extend(pid);
        }
    }
    hubs.dedup();
    Ok(hubs)
}

/// Whether `pid` certainly began before `hub`. Never known off Linux.
#[cfg(target_os = "linux")]
fn began_before(pid: i32, hub: i32) -> bool {
    // Field 22 of `/proc/<pid>/stat`, clock ticks since boot; the fields
    // after the command's closing parenthesis begin with the third.
    let ticks = |pid: i32| -> Option<u64> {
        let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = text.rsplit_once(')')?;
        rest.split_whitespace().nth(19)?.parse().ok()
    };
    ticks(pid)
        .zip(ticks(hub))
        .is_some_and(|(pid, hub)| pid < hub)
}

#[cfg(not(target_os = "linux"))]
fn began_before(_pid: i32, _hub: i32) -> bool {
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

    #[test]
    fn hub_scans_are_due_no_sooner_than_two_seconds() {
        let last = Instant::now();
        assert!(!hub_watch_due(last, last + Duration::from_millis(200)));
        assert!(!hub_watch_due(last, last + Duration::from_millis(1999)));
        assert!(hub_watch_due(last, last + Duration::from_secs(2)));
    }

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
        let sorted = sort(
            &table,
            ME,
            &found(&[ME, 21], &[21, 22]),
            &[],
            |_| false,
            |_| false,
        );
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
        let sorted = sort(&table, ME, &found, &[30], |pid| pid == 22, |_| false);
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
        let sorted = sort(&table, ME, &found, &[30], |_| false, |_| false);
        assert!(sorted.kill.is_empty());
        assert_eq!(sorted.unsure, [21]);
    }

    /// An orphan working in the job's worktree is the job's, unless a
    /// session in the hub works there too.
    #[test]
    fn an_orphan_in_the_jobs_worktree_is_the_jobs_unless_the_hub_works_there() {
        let table = [
            (ME, 1, false),
            (24, ME, false),
            (25, ME, false),
            (30, ME, false),
            (32, 30, false),
        ];
        let found = found(&[ME], &[24, 25, 30, 32]);
        let sorted = sort(&table, ME, &found, &[30], |_| false, |pid| pid != 25);
        assert!(sorted.kill.is_empty());
        let sorted = sort(
            &table,
            ME,
            &found,
            &[30],
            |_| false,
            |pid| pid == 24 || pid == 30,
        );
        assert_eq!(sorted.kill, [24]);
        assert_eq!(sorted.unsure, [25]);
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
        let sorted = sort(&table, ME, &found(&[], &[21]), &[30], |_| false, |_| false);
        assert_eq!(sorted.kill, [21]);
        assert!(sorted.unsure.is_empty());
        assert!(!sorted.spared.contains(&ME) && !sorted.spared.contains(&21));
    }

    /// Each socket is held by a child of its own: other tests run hubs in this
    /// process.
    #[test]
    fn a_hub_is_the_process_that_listens_on_a_run_hub_socket() {
        let dir = crate::testing::TempDir::new("job-end", "hub");
        fs::create_dir(dir.path().join("run")).unwrap();
        let listens_on = |name: &str| {
            let path = dir.path().join(name);
            let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
            crate::testing::command("sleep")
                .arg("300")
                .stdin(std::os::fd::OwnedFd::from(listener))
                .spawn()
                .unwrap()
        };
        let mut children = [listens_on("other"), listens_on("run/hub")];
        let pids = children.each_ref().map(|child| child.id() as i32);
        let hubs = hubs_among(&pids);
        for child in &mut children {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert_eq!(hubs, Ok(vec![pids[1]]));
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
        let no_answer = |_: &[i32]| Err("no answer".into());
        let left = end_with(dir.path(), CHECK_ID, false, None, None, no_answer).unwrap();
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

    /// A hub that carries the session's mark, as one a command of the session
    /// started does, is not ended.
    #[test]
    fn a_hub_with_the_fiber_sessions_mark_is_spared() {
        let dir = crate::testing::TempDir::new("job-end", "marked-hub");
        let mut child = crate::testing::command("sleep")
            .arg("300")
            .env(FIBER_MARK, dir.path())
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let asked = std::cell::RefCell::new(Vec::new());
        let hub = |pids: &[i32]| {
            asked.borrow_mut().extend_from_slice(pids);
            Ok(vec![pid])
        };
        let left = end_with(dir.path(), FIBER_MARK, false, None, None, hub);
        let ran = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        assert!(ran, "the hub was killed");
        assert_eq!(left.unwrap(), None);
        if cfg!(target_os = "linux") {
            assert_eq!(*asked.borrow(), [pid]);
        }
    }

    /// A command that carries the session's mark is the session's, begun
    /// after a hub the session started or not.
    #[test]
    fn a_marked_command_begun_after_a_marked_hub_is_ended() {
        let dir = crate::testing::TempDir::new("job-end", "after-hub");
        let spawn = || {
            let child = crate::testing::command("sleep")
                .arg("300")
                .env(FIBER_MARK, dir.path())
                .spawn()
                .unwrap();
            // The mark is there once the child has replaced this program's image.
            let mark = format!("{FIBER_MARK}={}", dir.path().display());
            let environ = format!("/proc/{}/environ", child.id());
            let until = Instant::now() + Duration::from_secs(30);
            while cfg!(target_os = "linux")
                && !String::from_utf8_lossy(&fs::read(&environ).unwrap_or_default()).contains(&mark)
                && Instant::now() < until
            {
                thread::sleep(Duration::from_millis(10));
            }
            child
        };
        let mut hub = spawn();
        // A later start tick than the hub's.
        thread::sleep(Duration::from_millis(50));
        let mut command = spawn();
        let pid = hub.id() as i32;
        let finds = |_: &[i32]| Ok(vec![pid]);
        let left = end_with(dir.path(), FIBER_MARK, false, None, None, finds);
        let command_ran = command.try_wait().unwrap().is_none();
        let hub_ran = hub.try_wait().unwrap().is_none();
        for child in [&mut hub, &mut command] {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert!(hub_ran, "the hub was killed");
        assert_eq!(left.unwrap(), None);
        if cfg!(target_os = "linux") {
            assert!(!command_ran, "the session's command was left");
        }
    }
}
