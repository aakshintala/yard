//! The hourly backup of the store, and the nightly push that follows it
//! (contracts.md, the store).
//!
//! Holds: The hourly backup: writing, gzipping and pruning copies in
//! `backup_dir`, and starting the nightly push.
//!
//! Edit it for: The backup schedule, its copies' names and pruning.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{DAY_MS, DispatchError, Dispatcher};
use crate::service::backup_push;
use crate::store::{PRE_MIGRATION_KEEP, Store};
use crate::types::Timestamp;

impl Dispatcher {
    /// Write a backup when none was tried in this run of the service or the
    /// next is due, then delete the oldest beyond `backup_keep`, and start
    /// the nightly push when one is due. The schedule runs on the monotonic
    /// clock, read after the attempt ends: `backup_secs` after a backup
    /// written, `backup_retry_secs` after one that failed, however long the
    /// failing one took. A failure alerts the owner, once a UTC day. The name
    /// carries the wall clock, so after the wall clock steps back the new
    /// backup sorts first, and the prune never deletes it.
    pub(super) fn backup(&mut self, now: Timestamp) -> Result<(), DispatchError> {
        if let Some(written) = self.backup_by(now, Self::write_backup)? {
            self.start_push(now, written);
        }
        Ok(())
    }

    /// [`Dispatcher::backup`] with the attempt `write` makes, and no push:
    /// the copy written, or `None` when none was due.
    pub(super) fn backup_by(
        &mut self,
        now: Timestamp,
        write: impl FnOnce(&Self, Timestamp) -> Result<PathBuf, DispatchError>,
    ) -> Result<Option<PathBuf>, DispatchError> {
        if self
            .next_backup
            .is_some_and(|next| self.clock.monotonic() < next)
        {
            return Ok(None);
        }
        let written = write(self, now);
        let service = &self.config.service;
        let wait = match written {
            Ok(_) => service.backup_secs,
            Err(_) => service.backup_retry_secs,
        };
        self.next_backup = Some(self.clock.monotonic() + Duration::from_secs(wait));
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
        written.map(Some)
    }

    /// Write one gzipped backup, check it opens and reads whole, and prune.
    pub(super) fn write_backup(&self, now: Timestamp) -> Result<PathBuf, DispatchError> {
        let service = &self.config.service;
        let dir = &service.backup_dir;
        let error = |source| DispatchError::Backup {
            path: dir.clone(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(error)?;
        // An hourly copy cut short leaves its `.partial`; only this thread
        // writes them, so none is in flight.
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
        // While a push reads `files/` it is left as it is: the sync waits for
        // the next hourly backup, so a pushed copy's files are all there.
        if self.push.as_ref().is_none_or(|push| push.is_finished()) {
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
        // The backup may have left `files/` unsynced while the last push ran;
        // that push is over, so bring `files/` up to the copy before it is read.
        let files = self.config.service.backup_dir.join("files");
        let synced = self
            .store
            .files_dir()
            .map_err(|error| error.to_string())
            .and_then(|live| crate::store::sync_files(&live, &files).map_err(|e| e.to_string()));
        if let Err(error) = synced {
            eprintln!("yardd: syncing the backup's files before the push: {error}");
            return;
        }
        let file = self.file.clone();
        let clock = self.clock.clone();
        let limits = backup_push::Limits::of(&self.config.service);
        self.push = Some(std::thread::spawn(move || {
            match Store::open_configured(&file, clock) {
                Ok(store) => backup_push::push(&store, &due, &copy, &files, now, limits),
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
