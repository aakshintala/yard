//! One attempt: spawn the harness in its own process group, pump its pipes,
//! apply the idle, tool idle and deadline windows, and stop it on request.
//!
//! Adapted from aakshintala/delegate `src/backends/mod.rs` (`start_child`,
//! `killer`, `pump`) and the watchdog of `src/job.rs` at commit
//! d49f502d038d0eb01c0abac6388e2f7387591f8e. As there, any output on
//! stdout or stderr is a sign of life, and the tool idle window applies
//! while the model's last action was a tool call.

use crate::claude::{self, Parser, Session};
use crate::{Clock, Driver, Ended, Event, Handle, Outcome, Spec};
use std::ffi::{CStr, CString};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Only a tail of stderr is kept.
const STDERR_KEEP: usize = 64 * 1024;

/// How often the windows and the stop flag are checked.
pub(crate) const TICK: Duration = Duration::from_millis(200);

enum Pipe {
    Line(String),
    Unreadable,
    Stderr,
}

/// Why the program did not start: the program, the start folder, the user
/// it ran as, and which of the two paths was refused.
pub(crate) fn spawn_failure(spec: &Spec, error: &std::io::Error) -> String {
    let (program, cwd) = (&spec.program, spec.cwd.display());
    let refused = match can_enter(&spec.cwd) {
        true => format!("the program {program}"),
        false => format!("the start folder {cwd}"),
    };
    format!(
        "cannot start {program} in {cwd} as {}: {refused} was refused: {error}",
        user()
    )
}

fn can_enter(dir: &Path) -> bool {
    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    dir.is_dir() && unsafe { libc::access(path.as_ptr(), libc::X_OK) } == 0
}

/// `user <name>`, or `user id <n>` when the host names no such user.
fn user() -> String {
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0; 16 * 1024];
    let mut found = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call, and the length is the
    // buffer's own.
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            &raw mut entry,
            buffer.as_mut_ptr(),
            buffer.len(),
            &raw mut found,
        )
    };
    if status != 0 || found.is_null() {
        return format!("user id {uid}");
    }
    // SAFETY: a found entry's name is a NUL-terminated string in `buffer`.
    let name = unsafe { CStr::from_ptr(entry.pw_name) };
    format!("user {}", name.to_string_lossy())
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    match spec.driver {
        Driver::Fiber => return crate::fiber::attempt(spec, handle, clock, on),
        Driver::Grok => return crate::grok::attempt(spec, handle, clock, on),
        Driver::Antigravity => return crate::antigravity::attempt(spec, handle, clock, on),
        Driver::Pi => return crate::pi::attempt(spec, handle, clock, on),
        Driver::Claude => {}
    }
    let fresh;
    let session = match spec.resume.as_deref() {
        Some(id) => Session::Resume(id),
        None => {
            fresh = random_uuid();
            Session::Fresh(&fresh)
        }
    };
    let launched = match session {
        Session::Fresh(id) | Session::Resume(id) => id.to_string(),
    };
    let mut parser = Parser::new(spec.resume.is_some()).opening(&spec.prompt, &spec.owner_messages);
    let mut command = Command::new(&spec.program);
    crate::env::clean_for_job(Driver::Claude, &mut command);
    let spawned = handle.spawn(
        command
            .args(claude::argv(&spec.model, spec.effort.as_deref(), session))
            .args(
                // A settings file holds the run's other settings: Claude Code
                // takes the last `--settings` only.
                spec.keep_days
                    .iter()
                    .filter(|_| {
                        (spec.startup.as_ref())
                            .is_none_or(|startup| startup.settings_file.is_none())
                    })
                    .flat_map(|days| claude::keep_args(*days)),
            )
            .args(spec.startup.iter().flat_map(claude::startup_args))
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .envs(
                spec.startup
                    .iter()
                    .flat_map(|_| claude::STARTUP_ENV.iter().copied()),
            )
            // The prompt goes in on stdin: a brief can be longer than the
            // operating system lets one argument be.
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so a stop also ends the commands the model started.
            .process_group(0),
    );
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            let mut out = parser.finish(false, spawn_failure(spec, &e), None);
            out.session_id = spec.resume.clone();
            return out;
        }
    };
    // Standard input stays open while a turn runs: it is the channel a
    // message reaches the session by, one stream-json line each. It closes
    // at a turn's end with nothing waiting, which ends the run.
    let stdin: Stdin = Arc::new(Mutex::new(child.stdin.take()));
    {
        let stdin = Arc::clone(&stdin);
        let prompt = claude::prompt_lines(&spec.prompt, &spec.owner_messages);
        // A thread, so a prompt larger than the pipe never holds the
        // watchdog. It holds the pipe while it writes, so no message is
        // written into the middle of the prompt.
        let (locked, holds) = mpsc::channel();
        std::thread::spawn(move || {
            let mut stdin = stdin.lock().unwrap_or_else(|e| e.into_inner());
            let _ = locked.send(());
            if let Some(pipe) = stdin.as_mut() {
                let _ = pipe
                    .write_all(prompt.as_bytes())
                    .and_then(|()| pipe.flush());
            }
        });
        let _ = holds.recv();
    }
    {
        let stdin = Arc::clone(&stdin);
        handle.inbox.attach(Box::new(move |text| {
            let mut stdin = stdin.lock().unwrap_or_else(|e| e.into_inner());
            let pipe = stdin.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;
            pipe.write_all(claude::user_line(text).as_bytes())?;
            pipe.flush()
        }));
    }
    let watched = watch(child, &mut parser, Some(&stdin), spec, handle, clock, on);
    let mut out = parser.finish(watched.clean, watched.stderr, Some(&launched));
    out.ended = watched.ended;
    out.in_flight = watched.in_flight;
    out.exit_code = watched.code;
    out
}

/// What a harness's stream tells the watchdog besides its events.
pub(crate) trait Stream {
    /// The events one line of stdout gives.
    fn line(&mut self, line: &str) -> Vec<Event>;
    /// Whether the model's last action was a tool call still running.
    fn in_tool(&self) -> bool;
    /// State at a watchdog stop; implementations use only observed stream facts.
    fn in_flight(&self) -> crate::InFlight {
        crate::InFlight::Neither
    }
    /// What is left once the stream has ended.
    fn flush(&mut self) -> Vec<Event>;
    /// The stdout reader could not decode or read a record.
    fn unreadable(&mut self) {}
    /// The kept tail of stderr, each time more of it arrives.
    fn stderr(&mut self, _: &str) {}
    /// The stream showed something the run must be stopped for, now. The
    /// stream's own outcome says why.
    fn halted(&self) -> bool {
        false
    }
    /// Messages the stream showed the session was given.
    fn take_given(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// At a turn's end, whether the session may run on; None otherwise.
    fn take_turn_end(&mut self) -> Option<bool> {
        None
    }
}

impl Stream for Parser {
    fn line(&mut self, line: &str) -> Vec<Event> {
        Parser::line(self, line)
    }
    fn in_tool(&self) -> bool {
        Parser::in_tool(self)
    }
    fn in_flight(&self) -> crate::InFlight {
        Parser::in_flight(self)
    }
    fn flush(&mut self) -> Vec<Event> {
        Parser::flush(self)
    }
    fn take_given(&mut self) -> Vec<String> {
        Parser::take_given(self)
    }
    fn take_turn_end(&mut self) -> Option<bool> {
        Parser::take_turn_end(self).then(|| self.may_resume())
    }
}

/// How the watched process ended.
pub(crate) struct Watched {
    pub(crate) ended: Ended,
    pub in_flight: Option<crate::InFlight>,
    pub(crate) clean: bool,
    /// Its exit code; `None` when a signal ended it.
    pub(crate) code: Option<i32>,
    /// The tail of its stderr.
    pub(crate) stderr: String,
}

/// Standard input held open as a channel to the session.
pub(crate) type Stdin = Arc<Mutex<Option<std::process::ChildStdin>>>;

/// Pump a spawned harness's pipes into `stream`, apply the idle, tool idle
/// and deadline windows and the stop flag, and wait for it to exit. The
/// child leads its own process group. `stdin`, when given, closes at a turn
/// end the inbox has nothing more for, and at the end.
pub(crate) fn watch(
    mut child: std::process::Child,
    stream: &mut dyn Stream,
    stdin: Option<&Stdin>,
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Watched {
    let pid = child.id() as libc::pid_t;
    let close_stdin = || {
        if let Some(stdin) = stdin {
            stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    };
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let out_tx = tx.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) => {
                    if out_tx.send(Pipe::Line(line)).is_err() {
                        break;
                    }
                }
                Err(_) => {
                    let _ = out_tx.send(Pipe::Unreadable);
                    break;
                }
            }
        }
    });
    // Shared rather than returned: a pipe can stay open after the harness
    // exits (another process may hold a copy of its write end), so the
    // readers are never joined.
    let kept = Arc::new(Mutex::new(Vec::<u8>::new()));
    let err_kept = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut stderr = stderr;
        let mut buf = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            let mut kept = err_kept.lock().unwrap_or_else(|e| e.into_inner());
            kept.extend_from_slice(&buf[..n]);
            if kept.len() > STDERR_KEEP {
                let cut = kept.len() - STDERR_KEEP;
                kept.drain(..cut);
            }
            drop(kept);
            let _ = tx.send(Pipe::Stderr);
        }
    });

    let mut last = clock.now();
    let mut ended = Ended::Exited;
    let mut in_flight = None;
    let mut killed: Option<Instant> = None;
    // Bound the drain after observing the leader's exit even if a descendant
    // keeps a pipe busy. Allow a tick for output already in flight.
    let mut exit_seen: Option<Instant> = None;
    // False once both pipes have closed. The harness may close them and
    // run on, so the windows and the stop flag are still checked, once a
    // tick, until it exits.
    let mut open = true;
    loop {
        if exit_seen.is_some_and(|at| at.elapsed() >= TICK) {
            break;
        }
        let got = if open {
            rx.recv_timeout(exit_seen.map_or(TICK, |at| TICK.saturating_sub(at.elapsed())))
        } else {
            std::thread::sleep(TICK);
            Err(mpsc::RecvTimeoutError::Timeout)
        };
        match got {
            Ok(Pipe::Line(line)) => {
                last = clock.now();
                for ev in stream.line(&line) {
                    on(&ev);
                }
                for text in stream.take_given() {
                    if handle.inbox.given(&text) {
                        on(&Event::Told(text));
                    }
                }
                if let Some(may_resume) = stream.take_turn_end()
                    && !handle.inbox.turn_ended(may_resume)
                {
                    close_stdin();
                }
            }
            Ok(Pipe::Unreadable) => stream.unreadable(),
            Ok(Pipe::Stderr) => {
                last = clock.now();
                let tail = kept.lock().unwrap_or_else(|e| e.into_inner()).clone();
                stream.stderr(&String::from_utf8_lossy(&tail));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => open = false,
        }
        // Right after what was read, and before any way out of the loop: a
        // line read as the drain runs out still ends the group.
        if stream.halted() && killed.is_none() {
            killed = Some(clock.now());
            // Asked first, as at a stop: the program ends what it started.
            signal(pid, libc::SIGTERM);
        }
        if exit_seen.is_none() && has_exited(pid) {
            exit_seen = Some(Instant::now());
        }
        let now = clock.now();
        if exit_seen.is_some() {
            continue;
        }
        // A call waiting on the owner is not idleness.
        if handle.held() {
            last = now;
        }
        match killed {
            None => {
                let window = if stream.in_tool() {
                    (spec.tool_idle, Ended::ToolIdle)
                } else {
                    (spec.idle, Ended::Idle)
                };
                let why = if handle.stopping() {
                    Some(Ended::Stopped)
                } else {
                    let deadline = spec.deadline.as_ref().map(|d| d.instant(now));
                    expired(now, last, deadline, window)
                };
                if let Some(why) = why {
                    ended = why;
                    if matches!(why, Ended::Idle | Ended::ToolIdle) {
                        in_flight = Some(stream.in_flight());
                    }
                    killed = Some(now);
                    signal(pid, libc::SIGTERM);
                }
            }
            Some(at) if now.duration_since(at) >= spec.grace => {
                signal(pid, libc::SIGKILL);
                killed = Some(now + Duration::from_secs(3600));
            }
            Some(_) => {}
        }
    }
    // The group may outlive its leader: anything it started goes too. The
    // leader is not reaped yet, so its id still names this group.
    if killed.is_some() {
        signal(pid, libc::SIGKILL);
    }
    close_stdin();
    for ev in stream.flush() {
        on(&ev);
    }
    let status = child.wait().ok();
    *handle.harness.lock().unwrap_or_else(|e| e.into_inner()) = 0;
    let clean = status.is_some_and(|s| s.success());
    let code = status.and_then(|s| s.code());
    let stderr = {
        let kept = kept.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&kept).into_owned()
    };
    Watched {
        ended,
        in_flight,
        clean,
        code,
        stderr,
    }
}

/// Which window, if any, has run out at `now`: the deadline first, then the
/// idle window, each at its limit exactly.
pub(crate) fn expired(
    now: Instant,
    last: Instant,
    deadline: Option<Instant>,
    window: (Duration, Ended),
) -> Option<Ended> {
    if deadline.is_some_and(|d| now >= d) {
        Some(Ended::TimedOut)
    } else if now.duration_since(last) >= window.0 {
        Some(window.1)
    } else {
        None
    }
}

/// Whether the leader has exited, leaving it unreaped so its id still names
/// its group.
fn has_exited(pid: libc::pid_t) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    r == 0 && unsafe { info.si_pid() } != 0
}

/// A signal to the whole group. Callers send it before the leader is
/// reaped, so the id cannot have been reused.
fn signal(pid: libc::pid_t, sig: libc::c_int) {
    unsafe { libc::kill(-pid, sig) };
}

/// A random version 4 UUID, from the system's random device.
pub(crate) fn random_uuid() -> String {
    let mut b = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One tick before a limit does not fire; the tick at it does.
    #[test]
    fn a_window_fires_at_its_limit_and_not_before() {
        let t0 = Instant::now();
        let tick = Duration::from_millis(200);
        let window = (Duration::from_secs(10), Ended::ToolIdle);
        let at = t0 + window.0;
        assert_eq!(expired(at - tick, t0, None, window), None);
        assert_eq!(expired(at, t0, None, window), Some(Ended::ToolIdle));
        let deadline = Some(t0 + Duration::from_secs(5));
        let quiet = (Duration::from_secs(600), Ended::Idle);
        assert_eq!(
            expired(t0 + Duration::from_secs(5) - tick, t0, deadline, quiet),
            None
        );
        assert_eq!(
            expired(t0 + Duration::from_secs(5), t0, deadline, quiet),
            Some(Ended::TimedOut)
        );
    }

    #[test]
    fn uuids_are_version_4() {
        let id = super::random_uuid();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, super::random_uuid());
    }
}
