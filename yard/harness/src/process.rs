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
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Only a tail of stderr is kept.
const STDERR_KEEP: usize = 64 * 1024;

/// How often the windows and the stop flag are checked.
const TICK: Duration = Duration::from_millis(200);

enum Pipe {
    Line(String),
    Stderr,
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    if spec.driver == Driver::Fiber {
        return crate::fiber::attempt(spec, handle, clock, on);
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
    let mut parser = Parser::new(spec.resume.is_some());
    let spawned = Command::new(&spec.program)
        .args(claude::argv(&spec.model, spec.effort.as_deref(), session))
        .args(spec.prompt_tool.iter().flat_map(|tool| tool.args()))
        .args(
            spec.keep_days
                .iter()
                .flat_map(|days| claude::keep_args(*days)),
        )
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .envs(spec.prompt_tool.iter().map(|tool| tool.env()))
        // The prompt goes in on stdin: a brief can be longer than the
        // operating system lets one argument be.
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Its own group, so a stop also ends the commands the model started.
        .process_group(0)
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            let mut out = parser.finish(false, format!("{}: {e}", spec.program), None);
            out.session_id = spec.resume.clone();
            return out;
        }
    };
    let pid = child.id() as libc::pid_t;
    // Standard input stays open while a turn runs: it is the channel a
    // message reaches the session by, one stream-json line each. It closes
    // at a turn's end with nothing waiting, which ends the run.
    let stdin = Arc::new(Mutex::new(child.stdin.take()));
    {
        let stdin = Arc::clone(&stdin);
        let prompt = claude::user_line(&spec.prompt);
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
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let out_tx = tx.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if out_tx.send(Pipe::Line(line)).is_err() {
                break;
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
    let mut killed: Option<Instant> = None;
    let mut exited = false;
    let mut drained = true;
    // False once both pipes have closed. The harness may close them and
    // run on, so the windows and the stop flag are still checked, once a
    // tick, until it exits.
    let mut open = true;
    loop {
        let got = if open {
            rx.recv_timeout(TICK)
        } else {
            std::thread::sleep(TICK);
            Err(mpsc::RecvTimeoutError::Timeout)
        };
        match got {
            Ok(Pipe::Line(line)) => {
                last = clock.now();
                for ev in parser.line(&line) {
                    on(&ev);
                }
                for text in parser.take_given() {
                    if handle.inbox.given(&text) {
                        on(&Event::Told(text));
                    }
                }
                if parser.take_turn_end() && !handle.inbox.turn_ended(parser.may_resume()) {
                    stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
                }
            }
            Ok(Pipe::Stderr) => last = clock.now(),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // The harness has exited and a whole tick passed with
                // nothing left in its pipes: the run is over even if a pipe
                // has not closed.
                if exited && drained {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => open = false,
        }
        if !exited {
            if has_exited(pid) {
                exited = true;
                // One more quiet tick after the exit is seen, so output
                // written just before it is still read.
                drained = false;
                continue;
            }
        } else {
            drained = true;
        }
        let now = clock.now();
        if exited {
            continue;
        }
        // A call waiting on the owner is not idleness.
        if handle.held() {
            last = now;
        }
        match killed {
            None => {
                let window = if parser.in_tool() {
                    (spec.tool_idle, Ended::ToolIdle)
                } else {
                    (spec.idle, Ended::Idle)
                };
                let why = if handle.stopping() {
                    Some(Ended::Stopped)
                } else {
                    expired(now, last, spec.deadline, window)
                };
                if let Some(why) = why {
                    ended = why;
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
    stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
    for ev in parser.flush() {
        on(&ev);
    }
    let clean = child.wait().map(|s| s.success()).unwrap_or(false);
    let stderr = {
        let kept = kept.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&kept).into_owned()
    };
    let mut out = parser.finish(clean, stderr, Some(&launched));
    out.ended = ended;
    out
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
