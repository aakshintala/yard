//! The nightly push of a backup off the host (contracts.md, the store,
//! "Off-host push").
//!
//! At an hourly backup the dispatcher asks [`due`] which destinations of
//! `[service] backup_push` take the new copy, and runs [`push`] for them on
//! its own thread. Each destination gets the post files `files/` lacks
//! first, then the copy in `daily/` (and on a Sunday, UTC, in `weekly/`), so
//! the newest copy never names a file not there. Then its `daily/` and
//! `weekly/` are pruned. A destination also in `backup_push_hourly` takes
//! every hourly copy in `hourly/`. The daily and hourly copies each record a
//! `backup_pushed` event, which [`nightly`] and [`trouble`] read for
//! `GET /api/system`.
//!
//! Holds: The off-host push of a copy to each `backup_push` destination with
//! `rsync` or `rclone`, which destinations are due, and the nightly row and
//! trouble read from `backup_pushed` events.
//!
//! Edit it for: Destinations, the push's layout and pruning, its deadline.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::service::work_log::WorkLog;
use crate::store::{BackupPushed, Store, hourly_copy_time};
use crate::types::Timestamp;

const HOUR_MS: i64 = 60 * 60 * 1000;
/// A push that worked everywhere is due again this long after.
pub(crate) const EVERY_MS: i64 = 24 * HOUR_MS;
/// No push that worked anywhere for this long is trouble.
pub(crate) const STALE_MS: i64 = 25 * HOUR_MS;
/// How many copies each destination's `hourly/` keeps.
const HOURLY_KEEP: usize = 6;

/// What one push keeps and how long it may take: `[service]
/// backup_push_days`, `backup_push_weeks` and `backup_push_secs`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) days: usize,
    pub(crate) weeks: usize,
    pub(crate) each: Duration,
}

impl Limits {
    pub(crate) fn of(service: &crate::config::Service) -> Limits {
        Limits {
            days: service.backup_push_days,
            weeks: service.backup_push_weeks,
            each: Duration::from_secs(service.backup_push_secs),
        }
    }
}

/// Where a `backup_push` entry sends the copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Destination {
    /// `rclone:<remote>:<dir>`: `<remote>:<dir>`, through `rclone`.
    Rclone(String),
    /// `<host>:<dir>`: `rsync` over SSH, the rest through `ssh`.
    Ssh { host: String, dir: String },
    /// A path with no `:`: a directory on this host, through `rsync`.
    Local(PathBuf),
}

impl Destination {
    pub(crate) fn parse(entry: &str) -> Destination {
        if let Some(rest) = entry.strip_prefix("rclone:") {
            return Destination::Rclone(rest.trim_end_matches('/').to_string());
        }
        match entry.split_once(':') {
            Some((host, dir)) if !host.contains('/') => Destination::Ssh {
                host: host.to_string(),
                dir: dir.trim_end_matches('/').to_string(),
            },
            _ => Destination::Local(PathBuf::from(entry)),
        }
    }
}

/// The destinations due a push at `now`, in config order: one with no
/// push or whose last push failed, and one whose last push worked 24 hours
/// ago or more. A destination that stays down never holds back another.
pub(crate) fn due(pushes: &[BackupPushed], destinations: &[String], now: Timestamp) -> Vec<String> {
    let last = |destination: &String| {
        pushes
            .iter()
            .rev()
            .find(|p| !p.hourly && p.destination == *destination)
    };
    destinations
        .iter()
        .filter(|destination| match last(destination) {
            None => true,
            Some(p) => !p.ok || now.0 - p.at.0 >= EVERY_MS,
        })
        .cloned()
        .collect()
}

/// Whether `at` falls on a Sunday, UTC. 1970-01-01 was a Thursday.
pub(crate) fn sunday(at: Timestamp) -> bool {
    (at.0.div_euclid(24 * HOUR_MS) + 4).rem_euclid(7) == 0
}

/// Push `copy` (a `yard-<ms>.db.zst`) and the post files in `files`: to
/// `daily/` of each of `daily` and to `hourly/` of each of `hourly`,
/// recording one `backup_pushed` for each as it ends, `at` as its time, and
/// return those rows. The destinations run beside each other, and so do the
/// daily and hourly copies of one, so none waits for or uses up the time of
/// another: each destination ends within `limits.each`. A push that errs or
/// runs past it counts as failed; so does one that cannot be recorded, since
/// it will not count.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push(
    store: &Store,
    daily: &[String],
    hourly: &[String],
    copy: &Path,
    files: &Path,
    at: Timestamp,
    limits: Limits,
    work: &WorkLog,
) -> Vec<BackupPushed> {
    let file = file_name(copy);
    let file = file.as_str();
    let others = daily.iter().filter(|d| !hourly.contains(d));
    let (ended, results) = std::sync::mpsc::channel();
    let mut rows: Vec<(usize, BackupPushed)> = std::thread::scope(|scope| {
        for (place, destination) in hourly.iter().chain(others).enumerate() {
            let to = Remote {
                destination: Destination::parse(destination),
                deadline: Instant::now() + limits.each,
                seconds: limits.each.as_secs(),
            };
            let ended = ended.clone();
            scope.spawn(move || {
                let _cpu = work.cpu_span("backup push destination");
                let sent = to.send_files(files);
                let report = |is_hourly: bool, pushed: Result<(), String>| {
                    // The receiver outlives every sender.
                    let _ = ended.send((place * 2 + usize::from(!is_hourly), destination, pushed));
                };
                std::thread::scope(|both| {
                    if hourly.contains(destination) {
                        both.spawn(|| {
                            let _cpu = work.cpu_span("backup push destination");
                            let pushed = sent.clone().and_then(|()| to.push_hourly(copy, file));
                            report(true, pushed);
                        });
                    }
                    if daily.contains(destination) {
                        let pushed = sent
                            .clone()
                            .and_then(|()| to.push_daily(copy, file, at, limits));
                        report(false, pushed);
                    }
                });
            });
        }
        drop(ended);
        // Recorded here, on the thread with the store, as each ends.
        results
            .iter()
            .map(|(order, destination, pushed)| {
                let is_hourly = order % 2 == 0;
                let row = recorded(store, destination, file, is_hourly, at, pushed);
                (order, row)
            })
            .collect()
    });
    rows.sort_by_key(|(order, _)| *order);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Record a failed push of `copy` to each of `daily` and `hourly`, none of
/// which was sent anything, for the reason `why`; the rows, as [`push`]
/// returns them.
pub(crate) fn not_sent(
    store: &Store,
    daily: &[String],
    hourly: &[String],
    copy: &Path,
    at: Timestamp,
    why: &str,
) -> Vec<BackupPushed> {
    let file = file_name(copy);
    let hourly = hourly.iter().map(|destination| (destination, true));
    hourly
        .chain(daily.iter().map(|destination| (destination, false)))
        .map(|(destination, hourly)| {
            let why = Err(why.to_string());
            recorded(store, destination, &file, hourly, at, why)
        })
        .collect()
}

fn file_name(copy: &Path) -> String {
    copy.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Record how one destination's push ended; its row, which says it failed
/// when the record could not be written.
fn recorded(
    store: &Store,
    destination: &str,
    file: &str,
    hourly: bool,
    at: Timestamp,
    pushed: Result<(), String>,
) -> BackupPushed {
    if let Err(error) = &pushed {
        eprintln!("yardd: pushing the backup to {destination}: {error}");
    }
    let mut row = BackupPushed {
        destination: destination.to_string(),
        file: file.to_string(),
        ok: pushed.is_ok(),
        error: pushed.err(),
        at,
        hourly,
    };
    if let Err(error) = store.record_backup_pushed(&row) {
        eprintln!("yardd: recording the backup push to {destination}: {error}");
        row.ok = false;
        row.error = Some(match row.error {
            None => format!("the copy was sent, but the push could not be recorded: {error}"),
            Some(why) => format!("{why} (and this could not be recorded: {error})"),
        });
    }
    row
}

/// One destination, for the length of one push.
struct Remote {
    destination: Destination,
    deadline: Instant,
    seconds: u64,
}

impl Remote {
    /// The files first, so a database never names a file not yet there.
    fn send_files(&self, files: &Path) -> Result<(), String> {
        self.mkdir("files")?;
        if files.is_dir() {
            self.add_files(files)?;
        }
        Ok(())
    }

    fn push_daily(
        &self,
        copy: &Path,
        file: &str,
        at: Timestamp,
        limits: Limits,
    ) -> Result<(), String> {
        for sub in ["daily", "weekly"] {
            self.mkdir(sub)?;
        }
        self.put(copy, "daily", file)?;
        if sunday(at) {
            self.put(copy, "weekly", file)?;
        }
        self.prune("daily", file, limits.days)?;
        self.prune("weekly", file, limits.weeks)
    }

    fn push_hourly(&self, copy: &Path, file: &str) -> Result<(), String> {
        self.mkdir("hourly")?;
        self.put(copy, "hourly", file)?;
        self.prune("hourly", file, HOURLY_KEEP)
    }

    /// `sub` under the destination, as its tools name it.
    fn at(&self, sub: &str) -> String {
        match &self.destination {
            Destination::Rclone(dir) => format!("{dir}/{sub}"),
            Destination::Ssh { host, dir } => format!("{host}:{dir}/{sub}"),
            Destination::Local(dir) => dir.join(sub).to_string_lossy().into_owned(),
        }
    }

    /// `sub` under the destination as a path on its host, for `ssh`.
    fn remote_path(dir: &str, sub: &str) -> String {
        quote(&format!("{dir}/{sub}"))
    }

    fn mkdir(&self, sub: &str) -> Result<(), String> {
        match &self.destination {
            Destination::Rclone(_) => {
                self.run(Command::new("rclone").arg("mkdir").arg(self.at(sub)))
            }
            Destination::Ssh { host, dir } => {
                let line = format!("mkdir -p {}", Self::remote_path(dir, sub));
                let host = host.clone();
                self.run(ssh(&host).arg(line))
            }
            Destination::Local(dir) => std::fs::create_dir_all(dir.join(sub))
                .map(|()| String::new())
                .map_err(|e| format!("{sub}: {e}")),
        }
        .map(drop)
    }

    /// Copy `copy` to `sub/name.partial`, then rename it `sub/name`.
    fn put(&self, copy: &Path, sub: &str, name: &str) -> Result<(), String> {
        let partial = format!("{}/{name}.partial", self.at(sub));
        let whole = format!("{}/{name}", self.at(sub));
        #[cfg(test)]
        if tests::STALL.holds(&partial) {
            let mut hang = crate::testing::command("sleep");
            return self.run(hang.arg("60")).map(drop);
        }
        match &self.destination {
            Destination::Rclone(_) => {
                self.run(Command::new("rclone").arg("copyto").arg(copy).arg(&partial))?;
                self.run(
                    Command::new("rclone")
                        .arg("moveto")
                        .arg(&partial)
                        .arg(&whole),
                )?;
            }
            Destination::Ssh { host, dir } => {
                let host = host.clone();
                let line = format!(
                    "mv -f {} {}",
                    Self::remote_path(dir, &format!("{sub}/{name}.partial")),
                    Self::remote_path(dir, &format!("{sub}/{name}")),
                );
                self.run(Command::new("rsync").arg("-t").arg(copy).arg(&partial))?;
                self.run(ssh(&host).arg(line))?;
            }
            Destination::Local(_) => {
                self.run(Command::new("rsync").arg("-t").arg(copy).arg(&partial))?;
                std::fs::rename(&partial, &whole).map_err(|e| format!("{whole}: {e}"))?;
            }
        }
        Ok(())
    }

    /// Check source paths at an rsync destination before and after copying.
    /// A directory must not replace an existing file, and every source file
    /// must be present as a regular file before the database is published.
    fn check_files(&self, files: &Path, after: bool) -> Result<(), String> {
        let mut pending = vec![PathBuf::new()];
        let mut checks = Vec::new();
        while let Some(relative) = pending.pop() {
            if Instant::now() >= self.deadline {
                return Err(format!("checking files: stopped past {} s", self.seconds));
            }
            let entries = std::fs::read_dir(files.join(&relative))
                .map_err(|e| format!("checking files: {e}"))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("checking files: {e}"))?;
                let path = relative.join(entry.file_name());
                let kind = entry
                    .file_type()
                    .map_err(|e| format!("checking files: {e}"))?;
                if kind.is_dir() {
                    pending.push(path.clone());
                } else if !kind.is_file() {
                    return Err(format!("unsupported attachment: {}", path.display()));
                }
                checks.push((path, kind.is_dir()));
            }
        }
        for chunk in checks.chunks(64) {
            match &self.destination {
                Destination::Local(dir) => {
                    for (path, is_dir) in chunk {
                        let target = dir.join("files").join(path);
                        match std::fs::symlink_metadata(&target) {
                            Ok(meta)
                                if !meta.file_type().is_symlink()
                                    && (if *is_dir {
                                        meta.is_dir()
                                    } else {
                                        meta.is_file()
                                    }) => {}
                            Err(e) if !after && e.kind() == std::io::ErrorKind::NotFound => {}
                            _ => {
                                return Err(format!(
                                    "attachment missing or conflicting: {}",
                                    target.display()
                                ));
                            }
                        }
                    }
                }
                Destination::Ssh { host, dir } => {
                    let mut line = String::new();
                    for (path, is_dir) in chunk {
                        let path = path.to_str().ok_or("attachment path is not UTF-8")?;
                        let target = Self::remote_path(dir, &format!("files/{path}"));
                        let valid = if *is_dir { "-d" } else { "-f" };
                        if after {
                            line.push_str(&format!(
                                "test ! -L {target} && test {valid} {target} || exit 1; "
                            ));
                        } else {
                            line.push_str(&format!("test ! -L {target} && {{ test ! -e {target} || test {valid} {target}; }} || exit 1; "));
                        }
                    }
                    self.run(ssh(host).arg(line))?;
                }
                Destination::Rclone(_) => unreachable!(),
            }
        }
        Ok(())
    }

    /// Copy the post files `files/` lacks; none is replaced or deleted.
    /// The tools write each under a temporary name and rename it whole.
    fn add_files(&self, files: &Path) -> Result<(), String> {
        let from = format!("{}/", files.to_string_lossy());
        let to = format!("{}/", self.at("files"));
        match &self.destination {
            Destination::Rclone(_) => self.run(
                Command::new("rclone")
                    .args(["copy", "--ignore-existing"])
                    .arg(&from)
                    .arg(&to),
            ),
            Destination::Ssh { .. } | Destination::Local(_) => {
                self.check_files(files, false)?;
                #[cfg(test)]
                let program = if tests::OMIT_FILE_COPY.holds(&self.at("files")) {
                    "true"
                } else {
                    "rsync"
                };
                #[cfg(not(test))]
                let program = "rsync";
                self.run(
                    Command::new(program)
                        .args(["-rt", "--ignore-existing"])
                        .arg(&from)
                        .arg(&to),
                )?;
                self.check_files(files, true)?;
                Ok(String::new())
            }
        }
        .map(drop)
    }

    /// Delete the oldest copies in `sub` beyond `keep`, never `pushed`.
    fn prune(&self, sub: &str, pushed: &str, keep: usize) -> Result<(), String> {
        let names = self.list(sub)?;
        let present = usize::from(names.iter().any(|name| name == pushed));
        let partials: Vec<String> = names
            .iter()
            .filter(|name| name.ends_with(".partial"))
            .cloned()
            .collect();
        let mut copies: Vec<(i64, String)> = names
            .into_iter()
            .filter(|name| name != pushed)
            .filter_map(|name| Some((hourly_copy_time(&name)?, name)))
            .collect();
        copies.sort();
        // A push stopped part way leaves its `.partial`; none is in flight
        // now, so each goes.
        for name in partials {
            self.remove(sub, &name)?;
        }
        let extra = copies.len().saturating_sub(keep.saturating_sub(present));
        for (_, name) in copies.into_iter().take(extra) {
            self.remove(sub, &name)?;
        }
        Ok(())
    }

    fn list(&self, sub: &str) -> Result<Vec<String>, String> {
        let out = match &self.destination {
            Destination::Rclone(_) => self.run(
                Command::new("rclone")
                    .args(["lsf", "--files-only"])
                    .arg(self.at(sub)),
            )?,
            Destination::Ssh { host, dir } => {
                let line = format!("ls -1 {}", Self::remote_path(dir, sub));
                let host = host.clone();
                self.run(ssh(&host).arg(line))?
            }
            Destination::Local(dir) => {
                let read = std::fs::read_dir(dir.join(sub)).map_err(|e| format!("{sub}: {e}"))?;
                return Ok(read
                    .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                    .collect());
            }
        };
        Ok(out.lines().map(str::to_string).collect())
    }

    fn remove(&self, sub: &str, name: &str) -> Result<(), String> {
        match &self.destination {
            Destination::Rclone(_) => {
                let path = format!("{}/{name}", self.at(sub));
                self.run(Command::new("rclone").arg("deletefile").arg(path))
            }
            Destination::Ssh { host, dir } => {
                let line = format!("rm -f {}", Self::remote_path(dir, &format!("{sub}/{name}")));
                let host = host.clone();
                self.run(ssh(&host).arg(line))
            }
            Destination::Local(dir) => std::fs::remove_file(dir.join(sub).join(name))
                .map(|()| String::new())
                .map_err(|e| format!("{sub}/{name}: {e}")),
        }
        .map(drop)
    }

    /// Run `command` to the deadline; its stdout, or why it failed.
    fn run(&self, command: &mut Command) -> Result<String, String> {
        run_until(command, self.deadline, self.seconds)
    }
}

/// `ssh` to `host` with no prompt: the keys the user already has.
fn ssh(host: &str) -> Command {
    let mut command = Command::new("ssh");
    command.args(["-o", "BatchMode=yes", host]);
    command
}

/// `text` single-quoted for a POSIX shell.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Run `command`, killing it at `deadline`; its stdout when it exits 0,
/// else what it printed to stderr or that it was stopped.
pub(crate) fn run_until(
    command: &mut Command,
    deadline: Instant,
    seconds: u64,
) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    use std::os::unix::process::CommandExt;
    // Its own process group, so the deadline stops what it started too.
    let mut child = command
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    let stdout = drain(&mut child, true);
    let stderr = drain(&mut child, false);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                // SAFETY: signalling the group this child leads.
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{program}: stopped past {seconds} s"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("{program}: {e}")),
        }
    };
    // A descendant that outlives the command and holds a pipe is stopped
    // with its group, and the reads wait no longer than the deadline.
    let readers = [&stdout, &stderr];
    while readers.iter().any(|r| !r.is_finished()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    // SAFETY: signalling the group this child led.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
    let (stdout, stderr) = (
        finished(stdout, deadline).ok_or_else(|| format!("{program}: stopped past {seconds} s"))?,
        finished(stderr, deadline).unwrap_or_default(),
    );
    if status.success() {
        Ok(stdout)
    } else {
        let said = stderr.trim();
        let said = said.lines().last().unwrap_or("");
        Err(format!("{program}: {status}: {said}"))
    }
}

/// What a reader read, or `None` when it is still blocked a moment past
/// the deadline.
fn finished(reader: std::thread::JoinHandle<String>, deadline: Instant) -> Option<String> {
    let limit = deadline.max(Instant::now()) + Duration::from_millis(500);
    while !reader.is_finished() {
        if Instant::now() >= limit {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    reader.join().ok()
}

/// Read one of `child`'s pipes on its own thread, so a full pipe never
/// stalls it.
fn drain(child: &mut Child, stdout: bool) -> std::thread::JoinHandle<String> {
    let pipe: Option<Box<dyn Read + Send>> = if stdout {
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>)
    } else {
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>)
    };
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    })
}

/// `backup.nightly_at` and `backup.nightly_ok` of `GET /api/system`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Nightly {
    /// The oldest of each destination's last push that worked; `None`
    /// while a destination has none.
    pub(crate) at: Option<Timestamp>,
    /// Whether every destination's last push worked; `None` before any.
    pub(crate) ok: Option<bool>,
}

pub(crate) fn nightly(pushes: &[BackupPushed], destinations: &[String]) -> Nightly {
    let pushes: Vec<&BackupPushed> = pushes.iter().filter(|p| !p.hourly).collect();
    if destinations.is_empty() || pushes.is_empty() {
        return Nightly::default();
    }
    let last_ok = |destination: &String| {
        pushes
            .iter()
            .rev()
            .find(|p| p.destination == *destination && p.ok)
            .map(|p| p.at)
    };
    let at = destinations
        .iter()
        .map(last_ok)
        .collect::<Option<Vec<_>>>()
        .and_then(|ats| ats.into_iter().min());
    let ok = destinations.iter().all(|destination| {
        pushes
            .iter()
            .rev()
            .find(|p| p.destination == *destination)
            .is_some_and(|p| p.ok)
    });
    Nightly { at, ok: Some(ok) }
}

/// The push's trouble on Home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Trouble {
    /// Destinations whose last push failed, and the earliest failure
    /// since each one's last push that worked.
    pub(crate) failing: Option<(usize, Timestamp)>,
    /// Since when no push has worked anywhere, once that is 25 hours: the
    /// newest that worked, or the first push when none ever has.
    pub(crate) stale: Option<Timestamp>,
}

pub(crate) fn trouble(
    pushes: &[BackupPushed],
    destinations: &[String],
    hourly: &[String],
    now: Timestamp,
) -> Trouble {
    let mut failing = 0;
    let mut since: Option<Timestamp> = None;
    for destination in destinations {
        // The daily and the hourly pushes each fail and recover on their own.
        let first = [false, true]
            .into_iter()
            .filter(|of_hourly| !of_hourly || hourly.contains(destination))
            .filter_map(|of_hourly| {
                pushes
                    .iter()
                    .rev()
                    .filter(|p| p.destination == *destination && p.hourly == of_hourly)
                    .take_while(|p| !p.ok)
                    .last()
                    .map(|p| p.at)
            })
            .min();
        if let Some(first) = first {
            failing += 1;
            since = Some(since.map_or(first, |s| s.min(first)));
        }
    }
    let daily = || pushes.iter().filter(|p| !p.hourly);
    let stale = daily()
        .filter(|p| p.ok)
        .map(|p| p.at)
        .max()
        .or_else(|| daily().next().map(|p| p.at))
        .filter(|at| now.0 - at.0 >= STALE_MS);
    Trouble {
        failing: since.map(|since| (failing, since)),
        stale,
    }
}

#[cfg(test)]
mod tests;
