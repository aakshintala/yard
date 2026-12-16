//! Processes and sessions: whether a supervisor still runs, waiting for a
//! pid to go, and killing a process group or a whole session.

use super::*;

/// Whether the process a `lock` file names, `<pid> <start time>`, still runs:
/// a pid that is gone, or that something else has since taken, does not.
/// A pid with no process at all is known gone without running `ps`.
pub(crate) fn alive(lock: &str) -> bool {
    #[cfg(test)]
    ALIVE_ASKS.with(|asks| asks.set(asks.get() + 1));
    let (pid, start) = lock.split_once(' ').unwrap_or((lock, ""));
    let Ok(pid) = pid.parse::<u32>() else {
        return false;
    };
    // SAFETY: kill takes plain integers and touches no memory; signal 0
    // only asks whether the pid exists.
    let gone = unsafe { kill(pid as i32, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    !gone && !start.is_empty() && process_start(pid).as_deref() == Some(start)
}

/// What the host says of a process's start time.
#[derive(Debug, PartialEq)]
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
    let text = String::from_utf8_lossy(&out.stdout);
    let text = text.trim();
    if text.is_empty() {
        return match out.status.success() {
            true => Start::Unreadable,
            false => Start::Gone,
        };
    }
    match text.split_once(' ') {
        Some((state, _)) if state.starts_with('Z') => Start::Gone,
        Some((_, start)) if out.status.success() && !start.trim().is_empty() => {
            Start::At(start.trim().to_string())
        }
        _ => Start::Unreadable,
    }
}

/// Whether the supervisor a `lock` file names, `<pid> <start time>`, still
/// holds its job, as a listing of the job dirs reads it: [`alive`], except
/// that where the start time cannot be had, from the lock (the host gave none
/// to its supervisor) or from the host now, the pid alone decides.
pub(crate) fn lock_held(lock: &str) -> bool {
    lock_held_with(lock, read_start)
}

pub(super) fn lock_held_with(lock: &str, start_of: impl Fn(u32) -> Start) -> bool {
    let (pid, start) = lock.split_once(' ').unwrap_or((lock, ""));
    let Ok(pid) = pid.trim().parse::<u32>() else {
        return false;
    };
    // SAFETY: kill takes plain integers and touches no memory; signal 0
    // only asks whether the pid exists.
    let gone = unsafe { kill(pid as i32, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    if gone {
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
