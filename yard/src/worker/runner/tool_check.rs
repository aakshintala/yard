//! A target account's activation check of a harness's tool
//! (role-machines.md section 7): one run at a time per tool, as this
//! runner's account, with the command its own protected config names. What a
//! run left is kept on disk, so a lost link or a restart of `yardd` or of this
//! runner finds the same run again.
//!
//! Edit for: how a target's check is started, watched, ended and reported.

use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::role::{SIGN_IN_NAME, SignIn};
use super::{Answer, Runner, failed, supervise, tool};
use crate::ports::PortError;
use crate::worker::protocol::TargetCheck;

/// A check still running after this is killed (the local check's limit).
const LIMIT_MS: i64 = 3600 * 1000;
/// How often a running check is looked at when nobody asks.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// A report longer than this is no report: it would not fit a reply.
const REPORT_MAX: u64 = 256 * 1024;
/// The lock that keeps two asks apart.
const LOCK: &str = "tool-check";

/// The last run of a tool's check, as kept in its `.run` file. It is written
/// before the check starts, so a runner that dies in between has not lost it.
#[derive(Serialize, Deserialize)]
struct Run {
    /// yardd's name for the attempt.
    run: String,
    started_ms: i64,
    ended: Option<Ended>,
}

#[derive(Serialize, Deserialize)]
struct Ended {
    /// Why the run's report does not count, when it does not.
    failure: Option<String>,
}

/// Where one tool's run is kept.
struct Files {
    run: PathBuf,
    /// Locked by the check itself for as long as it lives, and holding its
    /// process id.
    alive: PathBuf,
    report: PathBuf,
    log: PathBuf,
}

/// What an ask names.
pub(super) struct Ask {
    pub(super) harness: String,
    pub(super) program: String,
    pub(super) version: String,
    pub(super) run: String,
}

impl Files {
    fn of(state: &Path, tool: &str) -> Files {
        let file = |kind: &str| state.join("tool-check").join(format!("{tool}.{kind}"));
        Files {
            run: file("run"),
            alive: file("alive"),
            report: file("json"),
            log: file("log"),
        }
    }

    fn read(&self) -> Result<Option<Run>, String> {
        match fs::read_to_string(&self.run) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|error| format!("the last check's record is unreadable: {error}")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn write(&self, run: &Run) -> Result<(), String> {
        let text = serde_json::to_string(run).map_err(|error| error.to_string())?;
        supervise::write_atomic(&self.run, &text).map_err(|error| error.to_string())
    }

    /// The report, or `None` when there is none that can be read whole.
    fn said(&self) -> Option<String> {
        let mut text = String::new();
        let file = File::open(&self.report).ok()?;
        file.take(REPORT_MAX + 1).read_to_string(&mut text).ok()?;
        (text.len() as u64 <= REPORT_MAX).then_some(text)
    }

    /// Whether a check still runs, and its process id once it has written it.
    fn running(&self) -> Result<Option<Option<libc::pid_t>>, String> {
        let mut file = match File::open(&self.alive) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        match file.try_lock_shared() {
            Ok(()) => return Ok(None),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(fs::TryLockError::Error(error)) => return Err(error.to_string()),
        }
        let mut pid = [0; size_of::<libc::pid_t>()];
        if file.read_exact(&mut pid).is_err() {
            return Ok(Some(None));
        }
        let pid = libc::pid_t::from_ne_bytes(pid);
        // SAFETY: signal 0 only asks whether the process is there.
        if unsafe { libc::kill(pid, 0) } != 0 {
            // The check is gone and something it started kept the lock.
            stop(pid);
            return Ok(None);
        }
        Ok(Some(Some(pid)))
    }

    /// The last run, after noting its end when it is over or past its limit.
    fn settle(&self) -> Result<Option<Run>, String> {
        let Some(mut run) = self.read()? else {
            return Ok(None);
        };
        if run.ended.is_some() {
            return Ok(Some(run));
        }
        let late = now_ms() - run.started_ms >= LIMIT_MS;
        let failure = match self.running()? {
            None => None,
            Some(Some(pid)) if late => {
                stop(pid);
                Some("the check timed out".to_string())
            }
            Some(_) => return Ok(Some(run)),
        };
        run.ended = Some(Ended { failure });
        self.write(&run)?;
        Ok(Some(run))
    }

    /// Start `check` as the attempt `ask` names, unless an earlier check still
    /// holds the lock.
    fn start(
        &self,
        check: &[String],
        file: &Path,
        (home, path): (&Path, &str),
        sign_in: Option<SignIn>,
        ask: &Ask,
    ) -> Result<(), String> {
        let text = |error: std::io::Error| error.to_string();
        if let Some(dir) = self.run.parent() {
            fs::create_dir_all(dir).map_err(text)?;
        }
        let alive = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.alive)
            .map_err(text)?;
        match alive.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(()),
            Err(fs::TryLockError::Error(error)) => return Err(text(error)),
        }
        alive.set_len(0).map_err(text)?;
        let report = File::create(&self.report).map_err(text)?;
        let log = File::create(&self.log).map_err(text)?;
        let mut run = Run {
            run: ask.run.clone(),
            started_ms: now_ms(),
            ended: None,
        };
        self.write(&run)?;
        let (program, args) = check.split_first().ok_or("activation_check is empty")?;
        let mut command = Command::new(program);
        command
            .args(args)
            .arg(&ask.harness)
            .arg("--program")
            .arg(file)
            .env_clear()
            .env("HOME", home)
            .env("PATH", path)
            .current_dir(home)
            .stdin(Stdio::null())
            .stdout(report)
            .stderr(log)
            .process_group(0)
            .envs(sign_in.map(|sign_in| (SIGN_IN_NAME, sign_in.token)));
        let fd = alive.as_raw_fd();
        // SAFETY: only async-signal-safe calls, on a descriptor open across
        // the fork. The check keeps it, and with it the lock, for its life;
        // it names itself there before it runs, so no crash of this runner
        // leaves a check that cannot be found.
        unsafe {
            command.pre_exec(move || {
                let pid = libc::getpid().to_ne_bytes();
                if libc::write(fd, pid.as_ptr().cast(), pid.len()) != pid.len() as isize
                    || libc::fcntl(fd, libc::F_SETFD, 0) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        match command.spawn() {
            // Reaped as it ends: its end is read from the lock.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(error) => {
                run.ended = Some(Ended {
                    failure: Some(format!("the check did not start: {error}")),
                });
                self.write(&run)?;
            }
        }
        Ok(())
    }
}

/// Kill the check that leads group `pid`, and what it started.
fn stop(pid: libc::pid_t) {
    if pid > 1 {
        // SAFETY: signals only the group the check was started to lead.
        unsafe { libc::killpg(pid, libc::SIGKILL) };
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl Runner {
    /// What became of the attempt `ask.run` names, starting it when no check
    /// of the tool runs and none of that name has. An attempt is started at
    /// most once, however often it is asked for.
    pub(super) fn tool_check(&self, ask: &Ask) -> Result<Answer, PortError> {
        let state = self
            .locked(LOCK, || self.check_state(ask))?
            .map_err(failed)?;
        serde_json::to_value(state)
            .map(Answer::Value)
            .map_err(|error| failed(error.to_string()))
    }

    fn check_state(&self, ask: &Ask) -> Result<TargetCheck, String> {
        let target = self
            .config
            .role
            .as_ref()
            .and_then(|role| role.target.as_ref());
        let target = target.ok_or("runner has no target role mapping")?;
        if harness::Driver::named(&ask.harness).is_none() {
            return Err(format!("{} is no known tool", ask.harness));
        }
        let files = Files::of(&self.config.state, &ask.harness);
        if let Some(run) = files.settle()? {
            match run.ended {
                None => return Ok(TargetCheck::Running),
                Some(Ended { failure }) if run.run == ask.run => {
                    let report = failure.is_none().then(|| files.said()).flatten();
                    return Ok(TargetCheck::Ended { failure, report });
                }
                Some(_) => {}
            }
        }
        if target.activation_check.is_empty() {
            return Ok(TargetCheck::Unset);
        }
        let path = &self.config.path;
        let file = tool::find(&ask.program, path)
            .ok_or_else(|| format!("{} is not installed", ask.harness))?;
        let installed = tool::version(&ask.harness, &file, path);
        if installed.as_ref() != Some(&ask.version) {
            return Err(format!(
                "{} {} is not installed now",
                ask.harness, ask.version
            ));
        }
        // The check starts from an empty environment, as a session does.
        let sign_in = self.sign_in()?.filter(|_| ask.harness == "claude");
        files.start(
            &target.activation_check,
            &file,
            (&target.home, path),
            sign_in,
            ask,
        )?;
        Ok(TargetCheck::Running)
    }

    /// Hold each running check to its time limit, those an earlier runner
    /// started too, while nobody asks.
    pub(super) fn watch_tool_checks(self: &Arc<Runner>) {
        let targeted = self
            .config
            .role
            .as_ref()
            .is_some_and(|role| role.target.is_some());
        if !targeted {
            return;
        }
        let runner = self.clone();
        std::thread::spawn(move || {
            while !runner.stopping.load(Ordering::SeqCst) {
                let dir = runner.config.state.join("tool-check");
                let runs = fs::read_dir(dir).into_iter().flatten().flatten();
                for file in runs.map(|entry| entry.path()) {
                    let tool = file.file_stem().and_then(|name| name.to_str());
                    if let Some(tool) =
                        tool.filter(|_| file.extension().is_some_and(|e| e == "run"))
                    {
                        let files = Files::of(&runner.config.state, tool);
                        let settled = runner.locked(LOCK, || files.settle());
                        if let Err(error) = settled.unwrap_or_else(|e| Err(e.to_string())) {
                            eprintln!("yard runner: the activation check of {tool}: {error}");
                        }
                    }
                }
                std::thread::sleep(WATCH_EVERY);
            }
        });
    }
}
