//! Processes and sessions: whether a supervisor still runs, waiting for a
//! pid to go, and killing a process group or a whole session.

use super::*;

/// Whether the process a `lock` file names, `<pid> <start time>`, still runs:
/// a pid that is gone, or that something else has since taken, does not.
/// A pid with no process at all is known gone without running `ps`.
///
/// Where the start time cannot be had, from the lock (the host gave none to
/// its supervisor) or from the host now (`ps` did not run, as when a Mac's
/// open files run out, or its answer was not read), the pid alone decides,
/// as in [`lock_held`]: a wait that read such a supervisor as dead would end
/// its live job `lost` and kill its session (t-1115).
pub(crate) fn alive(lock: &str) -> bool {
    #[cfg(test)]
    ALIVE_ASKS.with(|asks| asks.set(asks.get() + 1));
    lock_held(lock)
}

/// What the host says of a process's start time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Start {
    /// The process runs, and started then.
    At(String),
    /// There is no such process, or it only waits to be reaped.
    Gone,
    /// The host could not say: `ps` did not run or its answer was not read.
    Unreadable,
}

/// The start time of `pid` as the host gives it, telling a process that is
/// gone from a start time that could not be read.
pub(super) fn read_start(pid: u32) -> Start {
    let Ok(out) = Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Start::Unreadable;
    };
    classify_ps(out.status.success(), &out.stdout, pid_exists(pid))
}

/// One process-state look for the live supervisor locks in a jobs listing.
/// Missing or malformed rows remain unreadable, never proof that a live pid died.
pub(crate) fn lock_starts<'a>(locks: impl Iterator<Item = &'a str>) -> HashMap<u32, Start> {
    let pids: HashSet<u32> = locks
        .filter_map(|lock| {
            let (pid, start) = lock.trim().split_once(' ')?;
            let pid = pid.parse().ok()?;
            (!start.trim().is_empty() && pid_exists(pid)).then_some(pid)
        })
        .collect();
    if pids.is_empty() {
        return HashMap::new();
    }
    let list = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let Ok(out) = Command::new("ps")
        .args(["-o", "pid=,stat=,lstart=", "-p", &list])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return HashMap::new();
    };
    let mut starts = HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim();
        let Some(at) = line.find(char::is_whitespace) else {
            continue;
        };
        let Ok(pid) = line[..at].parse::<u32>() else {
            continue;
        };
        if pids.contains(&pid) {
            starts.insert(
                pid,
                classify_ps(out.status.success(), line[at..].trim().as_bytes(), true),
            );
        }
    }
    starts
}

/// Apply a shared look with the same conservative fallback as a single check.
pub(crate) fn lock_held_from(lock: &str, starts: &HashMap<u32, Start>) -> bool {
    lock_held_with(lock, |pid| {
        starts.get(&pid).cloned().unwrap_or(Start::Unreadable)
    })
}

/// Whether `pid` names a process now (signal 0 reaches it, or is refused).
pub(super) fn pid_exists(pid: u32) -> bool {
    // SAFETY: kill takes plain integers and touches no memory; signal 0
    // only asks whether the pid exists.
    let gone = unsafe { kill(pid as i32, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    !gone
}

/// Read what `ps` gave for a pid. A failed `ps` with nothing on stdout is
/// "no such process" only when the pid is indeed gone; for a pid that exists
/// it is a `ps` that could not answer (t-1115), so unreadable, not gone.
pub(super) fn classify_ps(success: bool, stdout: &[u8], exists: bool) -> Start {
    let text = String::from_utf8_lossy(stdout);
    let text = text.trim();
    if text.is_empty() {
        return match success || exists {
            true => Start::Unreadable,
            false => Start::Gone,
        };
    }
    match text.split_once(' ') {
        Some((state, _)) if state.starts_with('Z') => Start::Gone,
        Some((_, start)) if success && !start.trim().is_empty() => {
            Start::At(start.trim().to_string())
        }
        _ => Start::Unreadable,
    }
}

/// Whether the supervisor a `lock` file names, `<pid> <start time>`, still
/// holds its job: the pid must be there and, where both can be had, its start
/// time must match the lock's. Where the start time cannot be had, from the
/// lock or from the host now, the pid alone decides.
pub(crate) fn lock_held(lock: &str) -> bool {
    lock_held_with(lock, read_start)
}

pub(super) fn lock_held_with(lock: &str, start_of: impl Fn(u32) -> Start) -> bool {
    let (pid, start) = lock.split_once(' ').unwrap_or((lock, ""));
    let Ok(pid) = pid.trim().parse::<u32>() else {
        return false;
    };
    if !pid_exists(pid) {
        return false;
    }
    let start = start.trim();
    if start.is_empty() {
        return true;
    }
    match start_of(pid) {
        Start::At(now) => now == start,
        Start::Gone => false,
        Start::Unreadable => true,
    }
}

#[cfg(test)]
mod lock_held_tests {
    use super::*;

    /// A shared look that omits a live supervisor must not lose its job.
    #[test]
    fn a_missing_shared_start_keeps_a_live_supervisor_running() {
        let lock = format!("{} Thu Jan  1 00:00:00 1970", std::process::id());
        assert!(lock_held_from(&lock, &HashMap::new()));
    }

    /// A recorded start time the host cannot now read falls back to the pid.
    #[test]
    fn a_start_time_the_host_cannot_read_falls_back_to_the_pid_test() {
        let me = std::process::id();
        let lock = format!("{me} Thu Jan  1 00:00:00 1970");
        assert!(lock_held_with(&lock, |_| Start::Unreadable));
        assert!(!lock_held_with(&lock, |_| Start::At("other".to_string())));
        assert!(!lock_held_with(&lock, |_| Start::Gone));
        assert!(lock_held_with(&lock, |_| Start::At(
            "Thu Jan  1 00:00:00 1970".to_string()
        )));
    }
}

#[cfg(test)]
mod classify_tests {
    use super::*;

    /// t-1115: a `ps` that fails with no output for a pid that exists did not
    /// answer; it must not read as a gone process.
    #[test]
    fn a_failed_ps_for_a_live_pid_is_unreadable_not_gone_test() {
        assert_eq!(classify_ps(false, b"", true), Start::Unreadable);
        assert_eq!(classify_ps(false, b"", false), Start::Gone);
        assert_eq!(classify_ps(false, b"  \n", true), Start::Unreadable);
        assert_eq!(classify_ps(true, b"Z Thu Jan 1", true), Start::Gone);
        assert_eq!(
            classify_ps(true, b"S Thu Jan  1 00:00:00 1970\n", true),
            Start::At("Thu Jan  1 00:00:00 1970".into())
        );
    }
}

#[cfg(test)]
mod alive_tests {
    use super::*;

    const CHILD: &str = "YARD_ALIVE_UNREADABLE_LOCK";

    /// t-1115: a wait reads a supervisor as dead, and so ends its job `lost`
    /// and kills its session, when `ps` cannot run (a Mac's 256 open files
    /// run out under a reconnect). `lock_held` reads that as alive.
    #[test]
    fn a_supervisor_is_not_dead_because_ps_cannot_run_test() {
        // hermetic: the test below sets it for this child.
        if let Ok(lock) = std::env::var(CHILD) {
            // This process has no `ps` on its PATH.
            assert!(alive(&lock), "alive({lock:?}) read a live pid as dead");
            return;
        }
        let me = std::process::id();
        let lock = format!("{me} {}", process_start(me).expect("ps runs here"));
        assert!(alive(&lock));
        let out = crate::testing::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ports::job_runner::live::process::alive_tests::a_supervisor_is_not_dead_because_ps_cannot_run_test",
                "--nocapture",
            ])
            .env(CHILD, &lock)
            .env("PATH", "")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Block until the process `pid` ends, at most `timeout`: `true` once it has
/// ended (or there was none), `false` when it still runs at the timeout. Any
/// process's end, not only a child's, so a test can wait for a supervisor.
#[doc(hidden)]
pub fn wait_gone(pid: u32, timeout: Duration) -> io::Result<bool> {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    wait_pid(pid, timeout)
}

#[cfg(target_os = "linux")]
pub(super) fn wait_pid(pid: libc::pid_t, timeout: Duration) -> io::Result<bool> {
    // SAFETY: pidfd_open takes plain integers and returns a new fd we own.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ESRCH) => Ok(true),
            _ => Err(error),
        };
    }
    let fd = fd as libc::c_int;
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    // SAFETY: `poll` is one valid pollfd; `fd` is ours and closed once.
    let ready = unsafe { libc::poll(&mut poll, 1, millis) };
    let error = io::Error::last_os_error();
    // SAFETY: as above.
    unsafe { libc::close(fd) };
    match ready {
        0 => Ok(false),
        n if n > 0 => Ok(true),
        _ => Err(error),
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn wait_pid(pid: libc::pid_t, timeout: Duration) -> io::Result<bool> {
    // SAFETY: kqueue takes no arguments and returns a new fd we own.
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: kevent is plain data, valid zeroed.
    let mut change: libc::kevent = unsafe { std::mem::zeroed() };
    change.ident = pid as libc::uintptr_t;
    change.filter = libc::EVFILT_PROC;
    change.flags = libc::EV_ADD | libc::EV_ONESHOT;
    change.fflags = libc::NOTE_EXIT;
    // SAFETY: as above.
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    let wait = libc::timespec {
        tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
        tv_nsec: libc::c_long::from(timeout.subsec_nanos() as i32),
    };
    // SAFETY: one change and room for one event, both valid; `queue` is ours.
    let ready = unsafe { libc::kevent(queue, &change, 1, &mut event, 1, &wait) };
    let error = io::Error::last_os_error();
    // SAFETY: `queue` is ours and closed once.
    unsafe { libc::close(queue) };
    match ready {
        0 => Ok(false),
        // A process already gone cannot be watched: it has ended.
        n if n > 0 && event.flags & libc::EV_ERROR != 0 => match event.data as i32 {
            libc::ESRCH => Ok(true),
            code => Err(io::Error::from_raw_os_error(code)),
        },
        n if n > 0 => Ok(true),
        _ if error.raw_os_error() == Some(libc::ESRCH) => Ok(true),
        _ => Err(error),
    }
}

/// When the process `pid` started, as `ps` prints it, or `None` when there is
/// no such process, or it has ended and only waits to be reaped. With the pid
/// it names one process: a pid another process has since taken has another
/// start time.
pub(crate) fn process_start(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (state, start) = text.trim().split_once(' ')?;
    let start = start.trim();
    (out.status.success() && !state.starts_with('Z') && !start.is_empty())
        .then(|| start.to_string())
}

/// Kill the process group `pid` leads, reap its leader when it is ours, and
/// wait for the group to empty, however long that takes: SIGKILL arrives
/// asynchronously, so members can outlive the leader for a while. When this
/// process leads its own session, as the supervisor does, every other member
/// of that session is killed too, which reaches a descendant that moved to a
/// process group of its own.
pub(in crate::ports::job_runner) fn kill_group(pid: u32, child: Option<&mut std::process::Child>) {
    let group = format!("-{pid}");
    let killed = Command::new("kill")
        .args(["-KILL", "--", &group])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Some(child) = child {
        if !killed.is_ok_and(|status| status.success()) {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
    let me = std::process::id() as i32;
    // SAFETY: getsid takes a plain integer and touches no memory.
    if unsafe { getsid(0) } == me {
        let _ = end_session(me, SIGKILL, true, STOP_WAIT);
    }
    wait_until_gone(|| {
        reap_adopted(pid as i32);
        let alive = group_alive(pid as i32);
        if alive {
            // SAFETY: kill takes plain integers and touches no memory.
            unsafe { kill(-(pid as i32), SIGKILL) };
        }
        alive
    });
}

/// Poll `alive` until it answers `false`. There is no deadline: a member stuck
/// in the kernel still holds the checkout, so the caller, and the slot behind
/// it, stays held until the member is gone rather than count a wait that ran
/// out as a clean exit.
pub(super) fn wait_until_gone(mut alive: impl FnMut() -> bool) {
    while alive() {
        thread::sleep(POLL / 4);
    }
}

/// Whether the process group `pgid` has any member, a dying one included:
/// macOS answers EPERM for a member that is still being torn down.
pub(super) fn group_alive(pgid: i32) -> bool {
    // SAFETY: kill takes plain integers and touches no memory; signal 0 only
    // asks whether the group exists.
    let answer = unsafe { kill(-pgid, 0) };
    answer == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

unsafe extern "C" {
    fn getsid(pid: i32) -> i32;
    fn kill(pid: i32, signal: i32) -> i32;
}

pub(super) const SIGKILL: i32 = 9;
pub(super) const SIGTERM: i32 = 15;

/// The live processes, zombies left out, whose session id is `sid`. `pgrep`
/// has no session option on macOS, so this lists every process with `ps` and
/// asks `getsid` about each; one that ended meanwhile is no member.
pub(super) fn session_members(sid: i32) -> Result<Vec<i32>, PortError> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,stat="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| failed(format!("ps: {error}")))?;
    if !out.status.success() {
        return Err(failed(format!("ps: {}", out.status)));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let live = text.lines().filter_map(|line| {
        let (pid, state) = line.trim().split_once(' ')?;
        let pid: i32 = pid.parse().ok()?;
        (!state.trim_start().starts_with('Z')).then_some(pid)
    });
    // SAFETY: getsid takes a plain integer and touches no memory.
    Ok(live.filter(|pid| unsafe { getsid(*pid) } == sid).collect())
}

/// Send `signal` to every process in the session `sid` and wait up to `wait`
/// for it to empty. With `repeat`, members that appear meanwhile are signalled
/// too, so no process escapes by forking. The caller is never a member here:
/// a supervisor leading `sid` neither signals nor waits on itself, so the wait
/// ends once the session's other processes are gone.
pub(super) fn end_session(
    sid: i32,
    signal: i32,
    repeat: bool,
    wait: Duration,
) -> Result<bool, PortError> {
    let deadline = Instant::now() + wait;
    let me = std::process::id() as i32;
    let mut sent = false;
    loop {
        // A supervisor ending its own session is a member that stays.
        let mut members = session_members(sid)?;
        members.retain(|pid| *pid != me);
        if members.is_empty() {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        if repeat || !sent {
            for pid in members {
                // SAFETY: kill takes plain integers and touches no memory.
                unsafe { kill(pid, signal) };
            }
            sent = true;
        }
        thread::sleep(POLL / 4);
    }
}

/// Stop every process in the session of the supervisor a `lock` file names,
/// `<pid> <start time>`: TERM, a bounded wait, then KILL, and confirm the
/// session is empty. The supervisor's session id is its pid, and no pid is
/// reused while a session of that id has members. So a process now running
/// under that pid with another start time is a stranger and the session is
/// empty; a pid whose process cannot be told from the supervisor is an error.
pub(super) fn stop_session(lock: &str) -> Result<(), PortError> {
    let (sid, start) = lock.trim().split_once(' ').unwrap_or((lock.trim(), ""));
    let sid: i32 = sid
        .parse()
        .ok()
        .filter(|sid| *sid > 1)
        .ok_or_else(|| failed(format!("not a supervisor lock: {lock:?}")))?;
    match process_start(sid as u32) {
        Some(_) if start.is_empty() => {
            return Err(failed(format!(
                "cannot tell process {sid} from the supervisor"
            )));
        }
        Some(now) if now != start => return Ok(()),
        _ => {}
    }
    if end_session(sid, SIGTERM, false, STOP_WAIT)? || end_session(sid, SIGKILL, true, STOP_WAIT)? {
        return Ok(());
    }
    Err(failed(format!("session {sid} outlived SIGKILL")))
}

/// The variable that marks every process a check started (t-755), or a model
/// job under its supervisor (t-1757): the supervisor sets it on the check's
/// command, or the harness, to the job's dir, and
/// every process the check starts inherits it, one that left the check's
/// group and session by `setsid` included.
pub(crate) const CHECK_ID: &str = "YARD_CHECK_ID";

/// What the end of a check could not settle.
#[derive(Debug, Default)]
pub(in crate::ports::job_runner) struct Left {
    /// Processes the check started that still ran after the kills.
    pub(crate) running: Vec<i32>,
    /// Orphans of this user that began while the check ran and whose
    /// environment the host would not show, so they could not be told from
    /// the check's own. Always empty on Linux while orphans are adopted ([`may_be_the_checks`]).
    pub(crate) unread: Vec<i32>,
}

impl Left {
    /// The line the check's log carries for what is left, if any.
    pub(crate) fn note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.running.is_empty() {
            parts.push(format!(
                "processes {:?} the check started still run",
                self.running
            ));
        }
        if !self.unread.is_empty() {
            parts.push(format!(
                "could not tell whether processes {:?} belong to the check: \
                 they began while it ran and their environment is hidden",
                self.unread
            ));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }
}

/// Kill every process of this user, this one aside, whose environment holds
/// [`CHECK_ID`]`=<id>`, again until none is left or `wait` has passed. With
/// `since`, the length of the check's run, it also lists the orphans it could
/// not read. Best effort: it returns what is left, or why it could not look.
pub(in crate::ports::job_runner) fn kill_marked(
    id: &std::ffi::OsStr,
    wait: Duration,
    since: Option<Duration>,
) -> Result<Left, PortError> {
    use std::os::unix::ffi::OsStrExt;
    let mut mark = format!("{CHECK_ID}=").into_bytes();
    mark.extend_from_slice(id.as_bytes());
    let deadline = Instant::now() + wait;
    loop {
        let (marked, unread) = marked(&mark, since)?;
        if marked.is_empty() || Instant::now() >= deadline {
            return Ok(Left {
                running: marked,
                unread,
            });
        }
        for pid in marked {
            // SAFETY: kill takes plain integers and touches no memory.
            unsafe { kill(pid, SIGKILL) };
        }
        thread::sleep(POLL / 4);
    }
}

/// From now on, a process of this one's descendants whose parent ends is
/// handed to this process, not to init (Linux). A check's supervisor sets it
/// before it starts the check, so everything the check started stays in this
/// process's tree, whatever it did to its group, its session or its
/// environment (t-755). No other host has the call.
pub(in crate::ports::job_runner) fn adopt_orphans() {
    #[cfg(target_os = "linux")]
    // SAFETY: prctl with this option takes plain integers.
    unsafe {
        // A host may refuse the call (a seccomp policy): then orphans still
        // go to init and the scan keeps its guess ([`may_be_the_checks`]).
        if libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0 {
            SUBREAPER.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    ADOPTING.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether this process called [`adopt_orphans`]: only then are the ended
/// children found in a group orphans it adopted, and not its own to wait for.
static ADOPTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the host accepted the subreaper call of [`adopt_orphans`].
static SUBREAPER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Reap the ended members of process group `pgid` that this process adopted
/// (Linux, after [`adopt_orphans`]). A group counts as alive while a zombie
/// is in it, and the adopted zombie of an orphan the check left in its group
/// waits for this process to reap it: without this, [`kill_group`] waits for
/// the group to empty for ever (t-755). Only members of the group are reaped,
/// by pid, so no other child's status is taken.
fn reap_adopted(pgid: i32) {
    #[cfg(target_os = "linux")]
    if !ADOPTING.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    #[cfg(target_os = "linux")]
    if let Ok(table) = process_table() {
        let me = std::process::id() as i32;
        for (pid, _, _) in table
            .iter()
            .filter(|(_, ppid, zombie)| *zombie && *ppid == me)
        {
            // SAFETY: getpgid and waitpid take plain integers; the status
            // pointer is null.
            unsafe {
                if libc::getpgid(*pid) == pgid {
                    libc::waitpid(*pid, std::ptr::null_mut(), libc::WNOHANG);
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pgid;
}

/// Reap every ended child this process adopted (Linux, after
/// [`adopt_orphans`]), while the check still runs. An orphan of the check
/// that ends on its own is handed to this process, and without this it stays
/// a zombie until the check ends: `kill(pid, 0)` still finds it, so whoever
/// waits for it to go waits in vain (t-1196). Its own children are left to
/// whoever waits for them: `keep`, the check, whose status the caller reads,
/// and those in this process's own group (the `ps` and `kill` it runs) until
/// seen on two passes. Cheap when nothing ended: one
/// `waitid` that takes no status, and the process table only after it.
pub(in crate::ports::job_runner) fn reap_orphans(keep: u32) {
    #[cfg(target_os = "linux")]
    {
        if !ADOPTING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // SAFETY: siginfo_t is plain data, zero a valid value; waitid with
        // WNOWAIT only fills it and reaps nothing.
        let ended = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            libc::waitid(libc::P_ALL, 0, &mut info, flags) == 0 && info.si_pid() != 0
        };
        if !ended {
            return;
        }
        let Ok(table) = process_table() else {
            return;
        };
        let me = std::process::id() as i32;
        // SAFETY: getpgrp takes nothing and touches no memory.
        let own_group = unsafe { libc::getpgrp() };
        // A zombie in this process's own group may be a `ps` or `kill` whose
        // `Command` wait is about to reap it, or an orphan that joined the
        // group with setpgid: it is reaped once seen on a pass before, since
        // a wait reaps within a pass.
        static SEEN: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let before = std::mem::take(&mut *seen);
        for (pid, _, _) in table
            .iter()
            .filter(|(pid, ppid, zombie)| *zombie && *ppid == me && *pid != keep as i32)
        {
            // SAFETY: getpgid and waitpid take plain integers; the status
            // pointer is null. The pid is an ended child of this process, so
            // nobody else can reap it and it cannot be reused meanwhile.
            unsafe {
                if libc::getpgid(*pid) != own_group || before.contains(pid) {
                    libc::waitpid(*pid, std::ptr::null_mut(), libc::WNOHANG);
                } else {
                    seen.push(*pid);
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = keep;
}

/// Kill every live descendant of this process, again until none is left or
/// `wait` has passed, and return those still running (Linux; elsewhere there
/// is no tree to read, so none).
pub(in crate::ports::job_runner) fn kill_descendants(
    wait: Duration,
) -> Result<Vec<i32>, PortError> {
    let me = std::process::id() as i32;
    let deadline = Instant::now() + wait;
    loop {
        let left = descendants(&process_table()?, me);
        if left.is_empty() || Instant::now() >= deadline {
            return Ok(left);
        }
        for pid in left {
            // SAFETY: kill takes plain integers and touches no memory.
            unsafe { kill(pid, SIGKILL) };
        }
        thread::sleep(POLL / 4);
    }
}

/// Kill the process `root`, everything below it and every group one of them
/// leads, though they ignore signals, are stopped or left `root`'s group.
/// Each is stopped before its children are looked for, so none can start
/// another unseen. Returns the pids it killed; the caller waits for `root`.
/// Without a process table to read (not Linux) only `root` and its group go.
pub(crate) fn kill_tree(root: i32) -> Vec<i32> {
    let mut tree = vec![root];
    // SAFETY: kill and getpgid take plain integers and touch no memory.
    unsafe { kill(root, libc::SIGSTOP) };
    loop {
        let table = process_table().unwrap_or_default();
        let mut new = descendants(&table, root);
        new.retain(|pid| !tree.contains(pid));
        if new.is_empty() {
            break;
        }
        for pid in &new {
            // SAFETY: as above.
            unsafe { kill(*pid, libc::SIGSTOP) };
        }
        tree.extend(new);
    }
    for pid in &tree {
        // SAFETY: as above.
        unsafe {
            if libc::getpgid(*pid) == *pid {
                kill(-*pid, SIGKILL);
            }
            kill(*pid, SIGKILL);
        }
    }
    tree
}

/// One row of the process table: pid, parent pid, and whether the process
/// has ended and only waits to be reaped.
pub(super) type Row = (i32, i32, bool);

/// The live processes below `root` in `table`, children and theirs.
pub(super) fn descendants(table: &[Row], root: i32) -> Vec<i32> {
    let mut found = Vec::new();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for (pid, _, zombie) in table.iter().filter(|row| row.1 == parent) {
            parents.push(*pid);
            if !zombie {
                found.push(*pid);
            }
        }
    }
    found
}

/// `pid ppid zombie` from the text of a `/proc/<pid>/stat`: the command name
/// sits in parentheses and may hold spaces and parentheses itself, so the
/// fields are read after the last `)`.
#[cfg(any(target_os = "linux", test))]
fn parse_stat(text: &str) -> Option<Row> {
    let (head, rest) = text.rsplit_once(')')?;
    let pid = head.split_once(' ')?.0.parse().ok()?;
    let mut fields = rest.split_whitespace();
    let state = fields.next()?;
    let ppid = fields.next()?.parse().ok()?;
    Some((pid, ppid, state.starts_with('Z')))
}

#[cfg(target_os = "linux")]
pub(super) fn process_table() -> Result<Vec<Row>, PortError> {
    let proc = fs::read_dir("/proc").map_err(|error| failed(format!("/proc: {error}")))?;
    Ok(proc
        .filter_map(|entry| fs::read_to_string(entry.ok()?.path().join("stat")).ok())
        .filter_map(|text| parse_stat(&text))
        .collect())
}

#[cfg(not(target_os = "linux"))]
fn process_table() -> Result<Vec<Row>, PortError> {
    Ok(Vec::new())
}

/// The live processes of this user, zombies and this one left out, whose
/// environment holds the entry `mark`; and, with `since`, those whose
/// environment cannot be read that may be the check's ([`may_be_the_checks`]).
pub(super) fn marked(
    mark: &[u8],
    since: Option<Duration>,
) -> Result<(Vec<i32>, Vec<i32>), PortError> {
    let out = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,uid=,stat=,etime="])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| failed(format!("ps: {error}")))?;
    if !out.status.success() {
        return Err(failed(format!("ps: {}", out.status)));
    }
    // SAFETY: getuid takes nothing and touches no memory.
    let me = (unsafe { libc::getuid() }).to_string();
    let own = std::process::id() as i32;
    let text = String::from_utf8_lossy(&out.stdout);
    let adopted = SUBREAPER.load(std::sync::atomic::Ordering::SeqCst);
    Ok(scan(&text, &me, own, mark, since, adopted, environ))
}

/// [`marked`] over the text of a `ps` listing, `environ` reading a process's
/// environment.
fn scan(
    text: &str,
    me: &str,
    own: i32,
    mark: &[u8],
    since: Option<Duration>,
    adopted: bool,
    environ: impl Fn(i32) -> Option<Vec<u8>>,
) -> (Vec<i32>, Vec<i32>) {
    let (mut found, mut unread) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(pid), Some(ppid), Some(uid), Some(state), Some(age)) = (
            fields.next().and_then(|f| f.parse::<i32>().ok()),
            fields.next().and_then(|f| f.parse::<i32>().ok()),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            continue;
        };
        if uid != me || state.starts_with('Z') || pid == own {
            continue;
        }
        match environ(pid) {
            Some(env) if env.split(|b| *b == 0).any(|e| e == mark) => found.push(pid),
            Some(_) => {}
            None if may_be_the_checks(ppid, age, since, adopted) => unread.push(pid),
            None => {}
        }
    }
    (found, unread)
}

/// Whether a process whose environment could not be read may still be one
/// the check left: an orphan of init that began within `since` of now, `ps`
/// giving its parent `ppid` and its age `age`. Never on Linux once the check's
/// supervisor adopts its orphans (`adopted`) ([`adopt_orphans`]), so none of them is
/// handed to init, and an unread environment there is mostly a process that
/// ended between `ps` and the read, often another check's or test's (t-995).
fn may_be_the_checks(ppid: i32, age: &str, since: Option<Duration>, adopted: bool) -> bool {
    if cfg!(target_os = "linux") && adopted {
        return false;
    }
    // One second of slack: `ps` gives the age in whole seconds.
    let young = since
        .zip(etime_secs(age))
        .is_some_and(|(since, age)| age <= since.as_secs() + 1);
    ppid == 1 && young
}

/// The seconds in a `ps` elapsed time, `[[dd-]hh:]mm:ss`.
fn etime_secs(text: &str) -> Option<u64> {
    let (days, clock) = text.split_once('-').unwrap_or(("0", text));
    let mut secs = 0;
    for part in clock.split(':') {
        secs = secs * 60 + part.parse::<u64>().ok()?;
    }
    Some(secs + days.parse::<u64>().ok()? * 86_400)
}

/// The environment `pid` started with, entries split by NULs, or `None`
/// when it cannot be read (gone, or another user's).
#[cfg(target_os = "linux")]
fn environ(pid: i32) -> Option<Vec<u8>> {
    fs::read(format!("/proc/{pid}/environ")).ok()
}

/// The environment in the answer of `KERN_PROCARGS2`: an `int` argument
/// count, the executable's path, NULs, the arguments and then the
/// environment, each NUL ended. For a platform binary the host leaves the
/// environment out; that gives `None`, as does an environment with nothing
/// in it, which the answer cannot tell apart.
#[cfg(any(target_os = "macos", test))]
fn env_part(buffer: &[u8]) -> Option<&[u8]> {
    let argc = i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?);
    let mut rest = &buffer[4..];
    // The path, then the padding after it, then each argument.
    let end = rest.iter().position(|b| *b == 0)?;
    rest = &rest[end..];
    rest = &rest[rest.iter().take_while(|b| **b == 0).count()..];
    for _ in 0..usize::try_from(argc).ok()? {
        let end = rest.iter().position(|b| *b == 0)?;
        rest = &rest[end + 1..];
    }
    rest.iter().any(|b| *b != 0).then_some(rest)
}

/// macOS: `KERN_PROCARGS2`, see [`env_part`].
#[cfg(target_os = "macos")]
fn environ(pid: i32) -> Option<Vec<u8>> {
    let mut max: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
    // SAFETY: `mib` names two levels and `max` has room for the answer.
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            2,
            (&raw mut max).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 || max <= 0 {
        return None;
    }
    let mut buffer = vec![0u8; max as usize];
    let mut size = buffer.len();
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    // SAFETY: `mib` names three levels and `buffer` holds `size` bytes.
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size);
    env_part(&buffer).map(<[u8]>::to_vec)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn environ(_pid: i32) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tree_tests {
    use super::*;

    /// t-755: a descendant found by the tree walk needs no group, session or
    /// environment in common with the check: one reparented to the supervisor
    /// after its parent ended, and its own children, are all there; a zombie,
    /// a process beside the tree and the root itself are not.
    #[test]
    fn the_walk_finds_every_live_descendant_and_nothing_else() {
        let table = [
            (10, 1, false),  // the root's own parent's other child
            (20, 10, false), // the root
            (21, 20, false), // a child
            (22, 21, false), // its child, whatever its session
            (23, 20, true),  // a zombie child
            (24, 1, false),  // unrelated
        ];
        let mut found = descendants(&table, 20);
        found.sort();
        assert_eq!(found, [21, 22]);
        assert!(descendants(&table, 24).is_empty());
    }

    /// A command name with spaces and parentheses does not shift the fields.
    #[test]
    fn a_stat_line_is_read_after_the_last_close_paren() {
        assert_eq!(
            parse_stat("4242 (a b) (c) S 17 4242 4242 0 -1 4194304"),
            Some((4242, 17, false))
        );
        assert_eq!(parse_stat("9 (x) Z 3 9 9 0"), Some((9, 3, true)));
        assert_eq!(parse_stat("garbage"), None);
    }

    /// t-755: the answer of `KERN_PROCARGS2` for a platform binary stops
    /// after its arguments, and reads as an environment that is hidden.
    #[test]
    fn an_answer_with_no_environment_reads_as_hidden() {
        let mut answer = 2i32.to_ne_bytes().to_vec();
        answer.extend_from_slice(b"/bin/sleep\0\0\0sleep\0\x33\x30\x30\0");
        assert_eq!(env_part(&answer), None);
        answer.extend_from_slice(b"A=1\0YARD_CHECK_ID=x\0");
        assert_eq!(env_part(&answer), Some(&b"A=1\0YARD_CHECK_ID=x\0"[..]));
        assert_eq!(env_part(b"xy"), None);
    }

    #[test]
    fn ps_elapsed_times_read_in_seconds() {
        assert_eq!(etime_secs("00:07"), Some(7));
        assert_eq!(etime_secs("02:03"), Some(123));
        assert_eq!(etime_secs("01:02:03"), Some(3723));
        assert_eq!(etime_secs("2-01:02:03"), Some(2 * 86_400 + 3723));
        assert_eq!(etime_secs("x"), None);
    }

    /// t-995: on Linux a young orphan of init whose environment cannot be
    /// read is not the check's (its supervisor adopts the check's orphans):
    /// it is most often another test's process that ended mid-scan. Elsewhere
    /// it may be, and is told; an old one or one with a parent never is.
    #[test]
    fn an_unread_orphan_counts_for_the_check_only_off_linux() {
        let ran = Some(Duration::from_secs(5));
        assert_eq!(
            may_be_the_checks(1, "00:03", ran, true),
            !cfg!(target_os = "linux")
        );
        // Without the subreaper the guess stays on every host.
        assert!(may_be_the_checks(1, "00:03", ran, false));
        assert!(!may_be_the_checks(1, "00:30", ran, true));
        assert!(!may_be_the_checks(42, "00:03", ran, false));
        assert!(!may_be_the_checks(1, "00:03", None, false));
    }

    /// t-995: the scan, given an unrelated young orphan of init whose
    /// environment is unread, lists none as the check's once adopting.
    #[test]
    fn the_scan_leaves_an_unrelated_unread_orphan_out() {
        let ps = "100 1 7 S 00:02\n200 1 7 S 00:02\n300 50 7 S 00:02\n";
        let mark = b"YARD_CHECK_ID=x";
        let env = |pid: i32| (pid == 100).then(|| b"A=1\0YARD_CHECK_ID=x\0".to_vec());
        let ran = Some(Duration::from_secs(5));
        let (found, unread) = scan(ps, "7", 1, mark, ran, true, env);
        assert_eq!(found, vec![100]);
        assert_eq!(
            unread,
            if cfg!(target_os = "linux") {
                vec![]
            } else {
                vec![200]
            }
        );
        let (_, unread) = scan(ps, "7", 1, mark, ran, false, env);
        assert_eq!(unread, vec![200]);
    }

    #[test]
    fn a_left_note_names_both_kinds() {
        assert_eq!(Left::default().note(), None);
        let left = Left {
            running: vec![5],
            unread: vec![6],
        };
        let note = left.note().unwrap();
        assert!(note.contains("[5]") && note.contains("[6]"), "{note}");
    }
}
