//! One attempt: spawn the harness in its own process group, pump its pipes,
//! apply the idle, tool idle and deadline windows, and stop it on request.
//!
//! Adapted from aakshintala/delegate `src/backends/mod.rs` (`start_child`,
//! `killer`, `pump`) and the watchdog of `src/job.rs` at commit
//! d49f502d038d0eb01c0abac6388e2f7387591f8e. As there, any output on
//! stdout or stderr is a sign of life, and the tool idle window applies
//! while the model's last action was a tool call.

use crate::claude::{self, Parser, Session};
use crate::{Driver, Ended, Event, Handle, Outcome, Spec};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Only a tail of stderr is kept.
const STDERR_KEEP: usize = 64 * 1024;

/// How often the windows and the stop flag are checked.
const TICK: Duration = Duration::from_millis(200);

enum Pipe {
    Line(String),
    Stderr,
}

pub(crate) fn attempt(spec: &Spec, handle: &Handle, on: &mut dyn FnMut(&Event)) -> Outcome {
    let Driver::Claude = spec.driver;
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
        .args(claude::argv(&spec.model, session, &spec.prompt))
        .current_dir(&spec.cwd)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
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
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let out_tx = tx.clone();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if out_tx.send(Pipe::Line(line)).is_err() {
                break;
            }
        }
    });
    let err_reader = std::thread::spawn(move || {
        let mut stderr = stderr;
        let mut kept: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            kept.extend_from_slice(&buf[..n]);
            if kept.len() > STDERR_KEEP {
                kept.drain(..kept.len() - STDERR_KEEP);
            }
            let _ = tx.send(Pipe::Stderr);
        }
        String::from_utf8_lossy(&kept).into_owned()
    });

    let mut last = Instant::now();
    let mut ended = Ended::Exited;
    let mut killed: Option<Instant> = None;
    loop {
        match rx.recv_timeout(TICK) {
            Ok(Pipe::Line(line)) => {
                last = Instant::now();
                for ev in parser.line(&line) {
                    on(&ev);
                }
            }
            Ok(Pipe::Stderr) => last = Instant::now(),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        match killed {
            None => {
                let window = if parser.in_tool() {
                    (spec.tool_idle, Ended::ToolIdle)
                } else {
                    (spec.idle, Ended::Idle)
                };
                let why = if handle.stopping() {
                    Some(Ended::Stopped)
                } else if spec.deadline.is_some_and(|d| now >= d) {
                    Some(Ended::TimedOut)
                } else if now.duration_since(last) >= window.0 {
                    Some(window.1)
                } else {
                    None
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
    let _ = reader.join();
    // The group may outlive its leader: anything it started goes too. The
    // leader is not reaped yet, so its id still names this group.
    if killed.is_some() {
        signal(pid, libc::SIGKILL);
    }
    let clean = child.wait().map(|s| s.success()).unwrap_or(false);
    let stderr = err_reader.join().unwrap_or_default();
    let mut out = parser.finish(clean, stderr, Some(&launched));
    out.ended = ended;
    out
}

/// A signal to the whole group. Callers send it before the leader is
/// reaped, so the id cannot have been reused.
fn signal(pid: libc::pid_t, sig: libc::c_int) {
    unsafe { libc::kill(-pid, sig) };
}

/// A random version 4 UUID, from the system's random device.
fn random_uuid() -> String {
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
    #[test]
    fn uuids_are_version_4() {
        let id = super::random_uuid();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert_ne!(id, super::random_uuid());
    }
}
