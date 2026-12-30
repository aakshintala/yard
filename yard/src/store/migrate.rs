//! The migration runner and its backups: applying `migrations/` in name
//! order at open, folding the records a squash replaced, and the copy of the
//! database written before a migration changes it. Also the steps of a
//! migration that are not SQL: what it does in Rust, in its transaction,
//! after its SQL file has run. And the marker file `yardd` keeps beside the
//! store while its start migrates it.
//!
//! Edit it for: A migration whose data change SQL cannot say: add an arm to
//! [`data_step`] named by the migration, or, for one that reads through the
//! store, call it from `migrate_with`. A change to how migrations are
//! applied, refused or backed up. The schema itself lives in `migrations/`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

use super::{
    MIGRATIONS, Store, StoreError, baseline, blocks, commitments, compress_copy,
    pre_migration_copy_time, ticket_state, wal,
};
use crate::config::Config;
use crate::ports::clock::Clock;
use crate::types::Timestamp;

/// The marker's name, beside the store file. The deploy helper looks for this
/// exact name and is never updated with `yardd`.
const MARKER: &str = "migrating";

/// Whether opening the store at `path` would migrate it. Read-only, and before
/// any writable open, which would switch a store in rollback-journal mode to
/// WAL for good.
pub(super) fn pending_at(path: &Path) -> Result<bool, StoreError> {
    if !path.metadata().is_ok_and(|meta| meta.len() > 0) {
        return Ok(false);
    }
    let peek = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    peek.busy_timeout(wal::BUSY_WAIT)?;
    migration_pending(&peek, MIGRATIONS, &baseline::squashes())
}

/// Whether a start of `yardd` on the store at `path` fills kept ticket state
/// ([`ticket_state::fill_due`]).
fn fill_at(path: &Path) -> Result<bool, StoreError> {
    if !path.metadata().is_ok_and(|meta| meta.len() > 0) {
        return Ok(false);
    }
    let peek = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    peek.busy_timeout(wal::BUSY_WAIT)?;
    ticket_state::fill_due(&peek)
}

/// Run `open` with the marker beside `database` when a migration is pending
/// or ticket state is to be filled, and leave no marker, not even an earlier
/// start's, however it ends.
pub(super) fn marking<T>(
    database: &Path,
    open: impl FnOnce() -> Result<T, StoreError>,
) -> Result<T, StoreError> {
    let marker: PathBuf = database.with_file_name(MARKER);
    let failed = |source| StoreError::MigrationMarker {
        path: marker.clone(),
        source,
    };
    if pending_at(database)? || fill_at(database)? {
        std::fs::File::create(&marker).map_err(failed)?;
    }
    let opened = open();
    let removed = match std::fs::remove_file(&marker) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(failed(error)),
        _ => Ok(()),
    };
    let opened = opened?;
    removed?;
    Ok(opened)
}

impl Store {
    /// [`Store::open_configured`] as `yardd` starts: while it runs a pending
    /// migration, or fills the kept ticket state again because another version
    /// of the fold kept it, the file `migrating` stands beside the store, so
    /// that the deploy helper waits for it and not for a `yardd` that hangs
    /// (`docs/design/worker.md`, section 9a). Called before the socket opens.
    /// Only this open fills the state: a command's leaves it as it is.
    pub(crate) fn open_marking_migration(
        config: &Config,
        clock: Arc<dyn Clock>,
    ) -> Result<Store, StoreError> {
        marking(&config.database, || {
            Store::open_configured_then(config, clock, |store| {
                let started = std::time::Instant::now();
                let filled = store.fill_states()?;
                if filled > 0 {
                    eprintln!(
                        "yardd: filled the kept state of {filled} tickets in {} ms",
                        started.elapsed().as_millis()
                    );
                }
                Ok(())
            })
        })
    }

    pub(super) fn migrate(&self) -> Result<(), StoreError> {
        self.migrate_with(MIGRATIONS)
    }

    /// Fold the records of the migrations the baseline replaced into one of
    /// it, then apply in name order each migration not recorded, each in its
    /// own transaction with its record. A recorded name not in `migrations` is
    /// refused.
    pub(super) fn migrate_with(&self, migrations: &[(&str, &str)]) -> Result<(), StoreError> {
        // Most opens find nothing to do: see that without the write lock,
        // which every open would otherwise queue for once per migration.
        if self.migrated(migrations)? {
            return Ok(());
        }
        self.fold(migrations, &baseline::squashes())?;
        for (name, sql) in migrations {
            let tx = self.transaction()?;
            // Checked under the write lock in every transaction, so a newer
            // build that commits between two of ours is seen before we apply
            // anything more.
            refuse_unknown(&tx, migrations)?;
            let applied: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM migrations WHERE name = ?1)",
                [name],
                |row| row.get(0),
            )?;
            if !applied {
                tx.execute_batch(sql)?;
                data_step(&tx, name, self.now())?;
                tx.execute(
                    "INSERT INTO migrations (name, applied_at) VALUES (?1, ?2)",
                    rusqlite::params![name, self.now().0],
                )?;
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// Whether every one of `migrations` is recorded and no other is, read
    /// in one deferred transaction, which takes no write lock.
    fn migrated(&self, migrations: &[(&str, &str)]) -> Result<bool, StoreError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
            [],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
        let recorded: i64 =
            tx.query_row("SELECT COUNT(*) FROM migrations", [], |row| row.get(0))?;
        // Equal counts with none unknown means each known name is recorded.
        // A baseline of an earlier squash still has folding to do.
        let squashed: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM migrations WHERE name = ?1)",
            [baseline::BASELINE],
            |row| row.get(0),
        )?;
        Ok(
            usize::try_from(recorded).is_ok_and(|count| count == migrations.len())
                && refuse_unknown(&tx, migrations).is_ok()
                && (!squashed || baseline::generation(&tx)? >= baseline::squashes().len()),
        )
    }

    /// Create the `migrations` table when it is missing, and fold the records
    /// of the migrations `squashes` replaced into one of the baseline. A store
    /// with tables and no `migrations` table predates recording migrations by
    /// name, so is older than the baseline: refused.
    fn fold(&self, migrations: &[(&str, &str)], squashes: &[Vec<&str>]) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        let tracked: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
            [],
            |row| row.get(0),
        )?;
        if !tracked {
            let tables: i64 =
                tx.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))?;
            if tables > 0 {
                return Err(StoreError::BeforeBaseline(
                    "it does not record its migrations by name".to_string(),
                ));
            }
            tx.execute_batch(
                "CREATE TABLE migrations (
                     name TEXT PRIMARY KEY,
                     applied_at INTEGER NOT NULL
                 ) STRICT",
            )?;
        }
        // A store from a newer build is refused before anything is folded.
        let known = |name: &str| {
            migrations.iter().any(|(known, _)| *known == name)
                || squashes.iter().flatten().any(|replaced| *replaced == name)
        };
        let unknown = {
            let mut statement = tx.prepare("SELECT name FROM migrations ORDER BY name")?;
            let recorded: Vec<String> = statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            recorded.into_iter().find(|name| !known(name))
        };
        if let Some(unknown) = unknown {
            return Err(StoreError::UnknownMigration(unknown));
        }
        baseline::fold(&tx, squashes)?;
        tx.commit()?;
        Ok(())
    }
}

/// Whether opening `conn` would migrate it: a `migrations` table with no
/// record (an initialization cut short) counts, as does pending work.
pub(super) fn migration_pending(
    conn: &Connection,
    migrations: &[(&str, &str)],
    squashes: &[Vec<&str>],
) -> Result<bool, StoreError> {
    let tracked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
        [],
        |row| row.get(0),
    )?;
    if !tracked {
        return Ok(false);
    }
    let empty: bool =
        conn.query_row("SELECT NOT EXISTS (SELECT 1 FROM migrations)", [], |row| {
            row.get(0)
        })?;
    Ok(empty || copy_name(conn, migrations, squashes)?.is_some())
}

/// The name of the last applied migration when opening would change the
/// stored schema, else `None`: a fresh store has nothing to copy, and one
/// with no `migrations` table is refused unchanged.
pub(super) fn copy_name(
    conn: &Connection,
    migrations: &[(&str, &str)],
    squashes: &[Vec<&str>],
) -> Result<Option<String>, StoreError> {
    let tracked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'migrations')",
        [],
        |row| row.get(0),
    )?;
    if !tracked {
        return Ok(None);
    }
    let last = {
        let mut statement = conn.prepare("SELECT name FROM migrations ORDER BY name")?;
        let recorded: Vec<String> = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        // Folding is a change too: a recorded replaced name, or the baseline
        // of an earlier squash, is pending work.
        let folding = recorded
            .iter()
            .any(|done| squashes.iter().flatten().any(|name| name == done))
            || (recorded.iter().any(|done| done == baseline::BASELINE)
                && baseline::generation(conn)? < squashes.len());
        let pending = folding
            || migrations
                .iter()
                .any(|(name, _)| !recorded.iter().any(|done| done == name));
        match recorded.last() {
            Some(last) if pending => last.clone(),
            _ => return Ok(None),
        }
    };
    Ok(Some(last))
}

/// Whether the backup at `path` reads whole: `PRAGMA quick_check` through a
/// read-only connection, so the check writes nothing to it. The error says
/// what failed, or the first problem the check reports.
pub(crate) fn check_backup(path: &std::path::Path) -> Result<(), String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let conn = rusqlite::Connection::open_with_flags(path, flags)
        .map_err(|error| format!("the backup does not open: {error}"))?;
    let answer: String = conn
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .map_err(|error| format!("the backup does not read: {error}"))?;
    match answer.as_str() {
        "ok" => Ok(()),
        problem => Err(format!("the backup fails its check: {problem}")),
    }
}

/// Write `dir/yard-before-<name from [`copy_name`]>-<UTC time>.db.zst`
/// when there is one. A name is never reused, and a later copy never sorts
/// before an earlier one: the time is `now` or, when a copy already in `dir`
/// is as new as that (two attempts in one second, or a wall clock stepped
/// back), the second after the newest copy. The copy is written under a
/// `.partial` name, compressed and renamed once whole (`backup_copy`), so one a
/// crash cut short is never taken for a backup; leftovers of that kind are
/// removed first.
pub(super) fn back_up_before_migrating(
    conn: &Connection,
    migrations: &[(&str, &str)],
    dir: &Path,
    now: Timestamp,
) -> Result<(), StoreError> {
    back_up_before_folding(conn, migrations, &baseline::squashes(), dir, now)
}

/// [`back_up_before_migrating`] for the squashes `squashes` lists.
pub(super) fn back_up_before_folding(
    conn: &Connection,
    migrations: &[(&str, &str)],
    squashes: &[Vec<&str>],
    dir: &Path,
    now: Timestamp,
) -> Result<(), StoreError> {
    let Some(last) = copy_name(conn, migrations, squashes)? else {
        return Ok(());
    };
    let error = |source| StoreError::PreMigrationBackup {
        path: dir.to_path_buf(),
        source,
    };
    std::fs::create_dir_all(dir).map_err(error)?;
    let mut newest = None;
    for entry in std::fs::read_dir(dir).map_err(error)? {
        let entry = entry.map_err(error)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("yard-before-") && name.ends_with(".partial") {
            std::fs::remove_file(entry.path()).map_err(error)?;
        }
        newest = newest.max(pre_migration_copy_time(&name));
    }
    let at = match newest {
        Some(newest) if newest.0 / 1_000 >= now.0.div_euclid(1_000) => Timestamp(newest.0 + 1_000),
        _ => now,
    };
    let partial = dir.join(format!(
        "yard-before-{last}-{}.db.partial",
        commitments::file_stamp(at)
    ));
    let copied = conn
        .execute("VACUUM INTO ?1", [partial.to_string_lossy()])
        .map_err(StoreError::from);
    let packed = copied.and_then(|_| compress_copy(&partial).map_err(error));
    if packed.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    packed.map(drop)
}

/// Err naming a recorded migration that `migrations` does not list.
fn refuse_unknown(conn: &Connection, migrations: &[(&str, &str)]) -> Result<(), StoreError> {
    let mut statement = conn.prepare("SELECT name FROM migrations ORDER BY name")?;
    let recorded: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    match recorded
        .into_iter()
        .find(|name| !migrations.iter().any(|(known, _)| known == name))
    {
        Some(unknown) => Err(StoreError::UnknownMigration(unknown)),
        None => Ok(()),
    }
}

/// The part of a migration SQL cannot say, run in its transaction right
/// after its SQL: by the migration's name.
pub(super) fn data_step(
    tx: &Transaction<'_>,
    name: &str,
    now: Timestamp,
) -> Result<(), StoreError> {
    match name {
        baseline::BASELINE => {
            baseline::set_generation(tx, baseline::squashes().len())?;
            blocks::start_record(tx, now)
        }
        "202612300000_ticket_state" => ticket_state::start_version(tx),
        _ => Ok(()),
    }
}
