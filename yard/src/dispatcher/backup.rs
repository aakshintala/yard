//! The hourly backup of the store, on its own thread, and the nightly push that follows it
//! (contracts.md, the store).
//!
//! Holds: The hourly backup: writing, gzipping and pruning copies in
//! `backup_dir`, and starting the nightly push.
//!
//! Edit it for: The backup schedule, its copies' names and pruning.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{DAY_MS, DispatchError, Dispatcher, said};
use crate::config::Service;
use crate::service::backup_push;
use crate::store::{PRE_MIGRATION_KEEP, Store};
use crate::types::Timestamp;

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
        if ended.is_none()
            && self.backup.is_none()
            && self
                .next_backup
                .is_none_or(|next| self.clock.monotonic() >= next)
        {
            self.start_backup(now, write);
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
        write: impl FnOnce(&Copier, Timestamp) -> Result<PathBuf, DispatchError> + Send + 'static,
    ) {
        let file = self.file.clone();
        let clock = self.clock.clone();
        let service = self.config.service.clone();
        let push_busy = self.push_busy.clone();
        let handle = std::thread::spawn(move || {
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

    /// Write one gzipped backup on this thread, with a store connection of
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
    /// Write one gzipped backup, check it opens and reads whole, and prune.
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
        while [".db", ".db.gz"]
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
        // A copy that fails to gzip is a failed backup; nothing is left.
        let written =
            crate::store::gzip_copy(&partial).map_err(|source| DispatchError::Backup {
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
        // The hourly copies, gzipped or from before gzip, to `backup_keep`;
        // the one just written is kept whatever its name.
        let hourly = copies(dir, crate::store::hourly_copy_time).map_err(error)?;
        let hourly: Vec<_> = hourly.into_iter().filter(|(_, p)| *p != written).collect();
        prune(hourly, service.backup_keep.saturating_sub(1)).map_err(error)?;
        // The copies taken before migrating, `yard-before-<migration>-<UTC
        // time>.db.gz`, are kept to the newest 3 of their own.
        let before = copies(dir, crate::store::pre_migration_copy_time).map_err(error)?;
        prune(before, PRE_MIGRATION_KEEP).map_err(error)?;
        Ok(written)
    }
}

impl Dispatcher {
    /// Push `copy` to the destinations due one, on its own thread, unless
    /// the last push is still running: then the next hourly backup does.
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
        let file = self.file.clone();
        let clock = self.clock.clone();
        let limits = backup_push::Limits::of(&self.config.service);
        let files = self.config.service.backup_dir.join("files");
        let busy = self.push_busy.clone();
        busy.store(true, Ordering::SeqCst);
        self.push = Some(std::thread::spawn(move || {
            let _clear = ClearOnDrop(busy);
            match Store::open_configured(&file, clock) {
                Ok(store) => {
                    // The backup may have left `files/` unsynced while the
                    // last push ran; bring it up to the copy before it is
                    // read, here and not on the tick's thread.
                    let synced = store
                        .files_dir()
                        .map_err(|error| error.to_string())
                        .and_then(|live| {
                            crate::store::sync_files(&live, &files).map_err(|e| e.to_string())
                        });
                    match synced {
                        Ok(()) => backup_push::push(&store, &due, &copy, &files, now, limits),
                        Err(error) => {
                            eprintln!("yardd: syncing the backup's files before the push: {error}")
                        }
                    }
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
