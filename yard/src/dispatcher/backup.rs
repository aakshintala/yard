//! The hourly backup of the store, on its own thread, and the nightly push that follows it
//! (contracts.md, the store).
//!
//! Holds: The hourly backup: writing, compressing and pruning copies in
//! `backup_dir`, and starting the nightly push. The run of the same code for
//! `yard backup now`, and [`BackupRuns`], which keeps the two apart.
//!
//! Edit it for: The backup schedule, its copies' names and pruning, what runs
//! beside what.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{DAY_MS, DispatchError, Dispatcher, said};
use crate::config::{Config, Service};
use crate::ports::clock::Clock;
use crate::service::backup_push;
use crate::store::{BackupPushed, PRE_MIGRATION_KEEP, Store};
use crate::types::Timestamp;

/// The backups and pushes running now. The schedule's copy and push run
/// beside each other; `yard backup now` runs only while nothing else does,
/// and nothing starts while it runs.
#[derive(Debug, Clone, Default)]
pub struct BackupRuns(Arc<Mutex<Counts>>);

#[derive(Debug, Default)]
struct Counts {
    scheduled: usize,
    asked: bool,
}

/// One run, over when this is dropped.
#[derive(Debug)]
pub struct BackupRun {
    runs: BackupRuns,
    asked: bool,
}

impl BackupRuns {
    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start a copy or a push of the schedule's, unless `yard backup now`
    /// is running.
    pub fn scheduled(&self) -> Option<BackupRun> {
        let mut counts = self.counts();
        if counts.asked {
            return None;
        }
        counts.scheduled += 1;
        Some(BackupRun {
            runs: self.clone(),
            asked: false,
        })
    }

    /// Start `yard backup now`, unless any backup or push is running.
    pub fn asked(&self) -> Option<BackupRun> {
        let mut counts = self.counts();
        if counts.asked || counts.scheduled > 0 {
            return None;
        }
        counts.asked = true;
        Some(BackupRun {
            runs: self.clone(),
            asked: true,
        })
    }
}

impl Drop for BackupRun {
    fn drop(&mut self) {
        let mut counts = self.runs.counts();
        match self.asked {
            true => counts.asked = false,
            false => counts.scheduled -= 1,
        }
    }
}

/// What `yard backup now` made: the copy, and each destination's push.
pub(crate) struct Made {
    pub(crate) copy: PathBuf,
    pub(crate) pushes: Vec<BackupPushed>,
}

/// Why `yard backup now` made nothing.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NowError {
    #[error("a backup or push is running, so no second one was started: try again once it ends")]
    Running,
    #[error("the backup failed: {0}")]
    Backup(#[from] DispatchError),
}

/// Make a backup on this thread, as the hourly one is made, and push it to
/// every destination, due or not.
pub(crate) fn now(
    config: &Config,
    clock: Arc<dyn Clock>,
    runs: &BackupRuns,
) -> Result<Made, NowError> {
    let _run = runs.asked().ok_or(NowError::Running)?;
    let destinations = &config.service.backup_push;
    let copier = Copier {
        store: Store::open_configured(config, clock.clone()).map_err(DispatchError::from)?,
        service: config.service.clone(),
        // With a destination set, the copy leaves `files/` to the push below,
        // so a sync that fails is each destination's failure, on its record.
        push_busy: Arc::new(AtomicBool::new(!destinations.is_empty())),
        #[cfg(test)]
        before_sync: None,
    };
    let copy = copier.write(clock.now())?;
    let pushes = match destinations.is_empty() {
        true => Vec::new(),
        false => sync_and_push(
            &copier.store,
            &config.service,
            destinations,
            &copy,
            clock.now(),
        ),
    };
    Ok(Made { copy, pushes })
}

/// Bring the backup's `files/` up to the live one, then push `copy` and it to
/// `destinations`. When `files/` cannot be brought up, nothing is sent, as
/// the copy would lack attachments, and each destination's push failed.
fn sync_and_push(
    store: &Store,
    service: &Service,
    destinations: &[String],
    copy: &Path,
    at: Timestamp,
) -> Vec<BackupPushed> {
    let files = service.backup_dir.join("files");
    let synced = store
        .files_dir()
        .map_err(|error| error.to_string())
        .and_then(|live| crate::store::sync_files(&live, &files).map_err(|e| e.to_string()))
        .map_err(|error| format!("syncing the backup's files before the push: {error}"));
    match synced {
        Ok(()) => {
            let limits = backup_push::Limits::of(service);
            backup_push::push(store, destinations, copy, &files, at, limits)
        }
        Err(why) => backup_push::not_sent(store, destinations, copy, at, &why),
    }
}

/// The hourly copy on its own thread: what it returns, with the monotonic
/// reading when it ended, and the wall clock of the tick that started it.
pub(super) struct Running {
    pub(super) handle: JoinHandle<(Result<PathBuf, DispatchError>, Duration)>,
    now: Timestamp,
}

/// What the hourly copy works with on its own thread: a store connection of
/// its own, so the dispatcher's stays free for the tick.
pub(super) struct Copier {
    store: Store,
    service: Service,
    /// Whether the push thread is running; read when `files/` is to be synced.
    push_busy: Arc<AtomicBool>,
    /// A test's pause just before the sync decides.
    #[cfg(test)]
    before_sync: Option<Box<dyn Fn() + Send>>,
}

/// A test's stand-in for the copy `tick` starts.
#[cfg(test)]
pub(super) type TestWrite =
    Arc<dyn Fn(&Copier, Timestamp) -> Result<PathBuf, DispatchError> + Send + Sync>;

impl Dispatcher {
    /// Start a backup when none was tried in this run of the service or the
    /// next is due and none is running; when the one running has ended, take
    /// its result, delete the oldest beyond `backup_keep`, and start the
    /// nightly push when one is due. The copy runs on its own thread, so the
    /// tick never waits for it (t-1092). The schedule runs on the monotonic
    /// clock, read when the attempt ends: `backup_secs` after a backup
    /// written, `backup_retry_secs` after one that failed, however long the
    /// failing one took. A failure alerts the owner, once a UTC day. The name
    /// carries the wall clock, so after the wall clock steps back the new
    /// backup sorts first, and the prune never deletes it.
    pub(super) fn backup(&mut self, now: Timestamp) -> Result<(), DispatchError> {
        #[cfg(test)]
        if let Some(write) = self.backup_write.clone() {
            return self.backup_with(now, move |copier, at| write(copier, at));
        }
        self.backup_with(now, Copier::write)
    }

    fn backup_with(
        &mut self,
        now: Timestamp,
        write: impl FnOnce(&Copier, Timestamp) -> Result<PathBuf, DispatchError> + Send + 'static,
    ) -> Result<(), DispatchError> {
        if let Some(written) = self.backup_by(now, write)? {
            self.start_push(now, written);
        }
        Ok(())
    }

    /// [`Dispatcher::backup`] with the attempt `write` makes, and no push:
    /// the copy a backup that ended since the last call wrote, or `None`
    /// when none ended. A due backup starts here on its own thread; while
    /// one runs, no other starts.
    pub(super) fn backup_by(
        &mut self,
        now: Timestamp,
        write: impl FnOnce(&Copier, Timestamp) -> Result<PathBuf, DispatchError> + Send + 'static,
    ) -> Result<Option<PathBuf>, DispatchError> {
        let ended = self.end_backup(false);
        // A tick that takes a copy starts no other: its push starts first,
        // so the next copy never syncs `files/` under it.
        // While `yard backup now` runs, a due backup waits for a later tick.
        if ended.is_none()
            && self.backup.is_none()
            && self
                .next_backup
                .is_none_or(|next| self.clock.monotonic() >= next)
            && let Some(run) = self.shared.backups.scheduled()
        {
            self.start_backup(now, run, write);
        }
        ended.transpose()
    }

    /// Wait for the backup running to end and take it as a tick would: a
    /// copy written starts its push; a failure is returned.
    pub fn finish_backup(&mut self) -> Result<(), DispatchError> {
        let now = self.clock.now();
        if let Some(written) = self.end_backup(true).transpose()? {
            self.start_push(now, written);
        }
        Ok(())
    }

    /// Start `write` on its own thread, with a store connection of its own.
    fn start_backup(
        &mut self,
        now: Timestamp,
        run: BackupRun,
        write: impl FnOnce(&Copier, Timestamp) -> Result<PathBuf, DispatchError> + Send + 'static,
    ) {
        let file = self.file.clone();
        let clock = self.clock.clone();
        let service = self.config.service.clone();
        let push_busy = self.push_busy.clone();
        let handle = crate::service::named_thread("backup", move || {
            let written = Store::open_configured(&file, clock.clone())
                .map_err(DispatchError::from)
                .and_then(|store| {
                    let copier = Copier {
                        store,
                        service,
                        push_busy,
                        #[cfg(test)]
                        before_sync: None,
                    };
                    write(&copier, now)
                });
            drop(run);
            (written, clock.monotonic())
        });
        self.backup = Some(Running { handle, now });
    }

    /// Take the result of the backup running, once it has ended, or, with
    /// `wait`, once it ends: set when the next is due and alert the owner on
    /// a failure. `None` when none was started, or without `wait` while one
    /// runs.
    pub(super) fn end_backup(&mut self, wait: bool) -> Option<Result<PathBuf, DispatchError>> {
        if !wait && !self.backup.as_ref()?.handle.is_finished() {
            return None;
        }
        let Running { handle, now } = self.backup.take()?;
        let (written, ended) = handle.join().unwrap_or_else(|panic| {
            let error = DispatchError::Backup {
                path: self.config.service.backup_dir.clone(),
                source: std::io::Error::other(format!(
                    "the backup thread panicked: {}",
                    said(&*panic)
                )),
            };
            (Err(error), self.clock.monotonic())
        });
        let service = &self.config.service;
        let wait = match written {
            Ok(_) => service.backup_secs,
            Err(_) => service.backup_retry_secs,
        };
        self.next_backup = Some(ended + Duration::from_secs(wait));
        if let Err(error) = &written {
            let day = crate::store::format_at(Timestamp(now.0 - now.0.rem_euclid(DAY_MS)));
            let key = format!("the store's backup on {}", &day[..10]);
            let body = format!(
                "{key} (UTC) failed: {error}. yardd tries again every {} s and alerts once a day.",
                service.backup_retry_secs
            );
            if let Err(error) = self.store.alert_owner_once(None, &key, &body) {
                eprintln!("yardd: alerting {key}: {error}");
            }
        }
        Some(written)
    }

    /// Write one compressed backup on this thread, with a store connection of
    /// its own, as the backup's thread does.
    #[cfg(test)]
    pub(super) fn write_backup(&self, now: Timestamp) -> Result<PathBuf, DispatchError> {
        self.write_backup_pausing(now, None)
    }

    /// [`Dispatcher::write_backup`] running `pause` just before the copy
    /// decides whether to sync `files/`.
    #[cfg(test)]
    pub(super) fn write_backup_pausing(
        &self,
        now: Timestamp,
        pause: Option<Box<dyn Fn() + Send>>,
    ) -> Result<PathBuf, DispatchError> {
        let copier = Copier {
            store: Store::open_configured(&self.file, self.clock.clone())?,
            service: self.config.service.clone(),
            push_busy: self.push_busy.clone(),
            before_sync: pause,
        };
        copier.write(now)
    }
}

impl Copier {
    /// Write one compressed backup, check it opens and reads whole, and prune.
    pub(super) fn write(&self, now: Timestamp) -> Result<PathBuf, DispatchError> {
        let service = &self.service;
        let dir = &service.backup_dir;
        let error = |source| DispatchError::Backup {
            path: dir.clone(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(error)?;
        // An hourly copy cut short leaves its `.partial`; only one backup
        // runs at a time, so none is in flight.
        for entry in std::fs::read_dir(dir).map_err(error)? {
            let path = entry.map_err(error)?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            if name.is_some_and(|name| {
                name.starts_with("yard-")
                    && !name.starts_with("yard-before-")
                    && name.ends_with(".partial")
            }) {
                std::fs::remove_file(&path).map_err(error)?;
            }
        }
        // After the wall clock steps back, `now` can name a backup kept from
        // before the step: the new one never takes its name.
        let mut at = now.0;
        while crate::store::COPY_SUFFIXES
            .iter()
            .any(|suffix| dir.join(format!("yard-{at}{suffix}")).exists())
        {
            at += 1;
        }
        let partial = dir.join(format!("yard-{at}.db.partial"));
        self.store.backup_into(&partial)?;
        // A copy that does not read whole is no backup: it goes, so the
        // prune never keeps it in place of a good one.
        if let Err(source) = crate::store::check_backup(&partial) {
            let _ = std::fs::remove_file(&partial);
            return Err(DispatchError::Backup {
                path: partial,
                source: std::io::Error::other(source),
            });
        }
        // A copy that fails to compress is a failed backup; nothing is left.
        let written =
            crate::store::compress_copy(&partial).map_err(|source| DispatchError::Backup {
                path: partial.clone(),
                source,
            })?;
        // One `files/` beside the copies, synced after each (D-318-1 part 2).
        // While a push reads `files/` it is left as it is: the push thread
        // syncs before it reads, so a pushed copy's files are all there.
        #[cfg(test)]
        if let Some(pause) = &self.before_sync {
            pause();
        }
        if !self.push_busy.load(Ordering::SeqCst) {
            crate::store::sync_files(&self.store.files_dir()?, &dir.join("files"))?;
        }
        // The hourly copies, whatever their ending, to `backup_keep`;
        // the one just written is kept whatever its name.
        let hourly = copies(dir, crate::store::hourly_copy_time).map_err(error)?;
        let hourly: Vec<_> = hourly.into_iter().filter(|(_, p)| *p != written).collect();
        prune(hourly, service.backup_keep.saturating_sub(1)).map_err(error)?;
        // The copies taken before migrating, `yard-before-<migration>-<UTC
        // time>` and a copy suffix, are kept to the newest 3 of their own.
        let before = copies(dir, crate::store::pre_migration_copy_time).map_err(error)?;
        prune(before, PRE_MIGRATION_KEEP).map_err(error)?;
        Ok(written)
    }
}

impl Dispatcher {
    /// Push `copy` to the destinations due one, on its own thread, unless
    /// the last push or `yard backup now` is still running: then the next
    /// hourly backup does.
    pub(super) fn start_push(&mut self, now: Timestamp, copy: PathBuf) {
        let destinations = self.config.service.backup_push.clone();
        if destinations.is_empty() {
            return;
        }
        if self.push.as_ref().is_some_and(|push| !push.is_finished()) {
            return;
        }
        if let Some(done) = self.push.take() {
            let _ = done.join();
        }
        let due = match self.store.backup_pushes(&destinations) {
            Ok(pushes) => backup_push::due(&pushes, &destinations, now),
            Err(error) => {
                eprintln!("yardd: reading the backup pushes: {error}");
                return;
            }
        };
        if due.is_empty() {
            return;
        }
        let Some(run) = self.shared.backups.scheduled() else {
            return;
        };
        let file = self.file.clone();
        let clock = self.clock.clone();
        let service = self.config.service.clone();
        let busy = self.push_busy.clone();
        busy.store(true, Ordering::SeqCst);
        self.push = Some(crate::service::named_thread("backup-push", move || {
            let _run = run;
            let _clear = ClearOnDrop(busy);
            match Store::open_configured(&file, clock) {
                Ok(store) => {
                    // The backup may have left `files/` unsynced while the
                    // last push ran; it is brought up to the copy before it
                    // is read, here and not on the tick's thread.
                    sync_and_push(&store, &service, &due, &copy, now);
                }
                Err(error) => eprintln!("yardd: opening the store to push the backup: {error}"),
            }
        }));
    }
}

/// The copies in `dir` whose names `time` reads, oldest first.
fn copies<T: Ord>(
    dir: &Path,
    time: impl Fn(&str) -> Option<T>,
) -> std::io::Result<Vec<(T, PathBuf)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if let Some(at) = path.file_name().and_then(|name| time(name.to_str()?)) {
            found.push((at, path));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// Delete the oldest of `copies` beyond `keep`.
fn prune<T>(copies: Vec<(T, PathBuf)>, keep: usize) -> std::io::Result<()> {
    let extra = copies.len().saturating_sub(keep);
    for (_, path) in copies.into_iter().take(extra) {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

/// Clears the flag when the push thread ends, however it ends.
struct ClearOnDrop(Arc<AtomicBool>);

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
