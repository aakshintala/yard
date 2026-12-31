//! The store's one writer, enforced (t-745). `yardd` takes an exclusive
//! advisory lock on a file beside the database for its lifetime. Any other
//! process that opens the store through `Store::open_configured` (the
//! `--direct` path, for one) tries that lock without blocking and refuses
//! while `yardd` holds it, and holds a shared lock of its own for as long as
//! its store is open, so `yardd` cannot start beside it. The lock is a `flock` on `<store>.lock`, a file of
//! its own: it is independent of SQLite's locks on the database, and the
//! kernel drops it when `yardd` dies, so a crash leaves nothing to clean up.
//!
//! The lock is named after the file the database path resolves to, not the
//! path as configured, so two names for one file take one lock (t-784): the
//! parent directory is canonicalized and the file name appended, and a file
//! name that is a symlink is followed to its target, resolved the same way.
//! SQLite's unix VFS follows the same symlinks, so the lock and its `-wal`
//! and `-shm` agree on the file. The name is always a path, never a device
//! and inode, so it does not change once the file is created.
//!
//! `yardd` opens the store itself many times, so a process that holds the
//! lock is let through (`docs/contracts.md`, Rules 1).
//!
//! Holds: The store's owner lock. `Store::own` (`yardd` takes it before it
//! touches the store; the kernel drops it when `yardd` dies) and
//! `Store::open_configured`, which in a process that does not hold the lock
//! refuses while `yardd` owns it, else keeps a shared lock on it for as long as
//! the returned `Store` lives, so `yardd` cannot start beside a writer that
//! opened first. A process that holds the lock is let through, because `yardd`
//! opens the store many times itself.
//!
//! Edit it for: A change to who may open the store. `Store::open` takes no
//! lock, for tests.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{Store, StoreError};

/// The lock files this process holds; a held `File` keeps its `flock`.
static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());

/// `path` with `.lock` appended to its file name.
fn with_lock(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// The directory `path` sits in, `.` for a bare file name.
fn parent_of(path: &Path) -> &Path {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}

/// The file `db` names: its parent directory canonicalized plus its file
/// name, with a symlinked file name followed to its target, which is
/// resolved the same way. A directory that does not exist yet leaves `db`
/// as given: there is no file to resolve, and SQLite reports the missing
/// directory itself. A symlink whose target's directory does not exist is
/// refused, naming both paths.
fn resolve(db: &Path) -> Result<PathBuf, StoreError> {
    let fail = |source| StoreError::OwnerLock {
        path: with_lock(db),
        source,
    };
    let Some(name) = db.file_name() else {
        return Ok(db.to_path_buf());
    };
    let mut file = match parent_of(db).canonicalize() {
        Ok(dir) => dir.join(name),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(db.to_path_buf()),
        Err(source) => return Err(fail(source)),
    };
    // As many links as Linux follows before it gives up with ELOOP.
    for hop in 0..=40 {
        let target = match std::fs::read_link(&file) {
            // A 41st link is the one Linux refuses.
            Ok(_) if hop == 40 => break,
            Ok(target) => parent_of(&file).join(target),
            // Not a symlink, or no file yet: this is the file.
            Err(e) if matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::NotFound) => {
                return Ok(file);
            }
            Err(source) => return Err(fail(source)),
        };
        let Some(name) = target.file_name().map(ToOwned::to_owned) else {
            return target.canonicalize().map_err(fail);
        };
        file = match parent_of(&target).canonicalize() {
            Ok(dir) => dir.join(name),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(fail(std::io::Error::new(
                    ErrorKind::NotFound,
                    format!(
                        "{} is a symlink to {}, whose directory does not exist",
                        db.display(),
                        target.display()
                    ),
                )));
            }
            Err(source) => return Err(fail(source)),
        };
    }
    Err(fail(std::io::Error::other(format!(
        "{} is a chain of too many symlinks",
        db.display()
    ))))
}

/// The owner lock for the database at `db`: `<file>.lock` beside the file
/// `db` resolves to.
fn lock_path(db: &Path) -> Result<PathBuf, StoreError> {
    resolve(db).map(|file| with_lock(&file))
}

fn flock(file: &File, op: libc::c_int) -> std::io::Result<()> {
    // SAFETY: `flock` takes a descriptor `file` keeps open for the call.
    if unsafe { libc::flock(file.as_raw_fd(), op) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// The pid `yardd` wrote into the lock file, when it is readable.
fn owner_pid(lock: &Path) -> Option<u32> {
    let mut text = String::new();
    File::open(lock).ok()?.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

fn held() -> std::sync::MutexGuard<'static, Vec<(PathBuf, File)>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Store {
    /// Take the store's owner lock for the life of this process. Fails with
    /// [`StoreError::Owned`] while another process holds it: a second
    /// `yardd` on the same store. Taking it again in the same process is a
    /// no-op.
    pub fn own(db: &Path) -> Result<(), StoreError> {
        // The directory first, so a store not yet created resolves too.
        std::fs::create_dir_all(parent_of(db)).map_err(|source| StoreError::OwnerLock {
            path: with_lock(db),
            source,
        })?;
        let lock = lock_path(db)?;
        let fail = |source| StoreError::OwnerLock {
            path: lock.clone(),
            source,
        };
        let mut held = held();
        if held.iter().any(|(path, _)| *path == lock) {
            return Ok(());
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
            .map_err(fail)?;
        match flock(&file, libc::LOCK_EX | libc::LOCK_NB) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                // Blocked by a writer that is not an owner (a `--direct`
                // command holds a shared lock) or by another owner: a shared
                // try tells them apart.
                return Err(match flock(&file, libc::LOCK_SH | libc::LOCK_NB) {
                    Ok(()) => StoreError::OpenElsewhere {
                        path: db.to_path_buf(),
                    },
                    Err(_) => StoreError::Owned {
                        path: db.to_path_buf(),
                        pid: owner_pid(&lock),
                    },
                });
            }
            Err(e) => return Err(fail(e)),
        }
        file.set_len(0).map_err(fail)?;
        write!(file, "{}", std::process::id()).map_err(fail)?;
        held.push((lock, file));
        Ok(())
    }
}

/// A shared `flock` on the owner lock, held for as long as the writable
/// [`Store`] it came with. While it is held, `yardd` cannot take the
/// exclusive lock, so it cannot start beside a `--direct` command that is
/// still writing; dropping the `Store` releases it.
#[derive(Debug)]
pub(super) struct Share(#[allow(dead_code)] File);

/// Join the store at `db` as a writer other than `yardd`: refuse while
/// another process owns it, else take a shared, non-blocking `flock` on the
/// owner lock, creating the lock file when no `yardd` has yet, and return it
/// to be kept with the store. A process that holds the owner lock itself
/// needs none. Taken before SQLite opens, so no writable connection exists
/// without it.
pub(super) fn share(db: &Path) -> Result<Option<Share>, StoreError> {
    let lock = lock_path(db)?;
    if held().iter().any(|(path, _)| *path == lock) {
        return Ok(None);
    }
    let file = match File::open(&lock) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)
        {
            Ok(file) => file,
            // No directory for the store: SQLite reports that, with its own words.
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(StoreError::OwnerLock { path: lock, source }),
        },
        Err(source) => return Err(StoreError::OwnerLock { path: lock, source }),
    };
    match flock(&file, libc::LOCK_SH | libc::LOCK_NB) {
        Ok(()) => Ok(Some(Share(file))),
        Err(e) if e.kind() == ErrorKind::WouldBlock => Err(StoreError::Owned {
            path: db.to_path_buf(),
            pid: owner_pid(&lock),
        }),
        Err(source) => Err(StoreError::OwnerLock { path: lock, source }),
    }
}

/// Stand in for another process that owns the store at `db`: lock its lock
/// file through a descriptor of its own (a `flock` conflicts across
/// descriptors, even in one process) and write `pid` into it. Dropping the
/// returned file releases the lock.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub fn held_elsewhere(db: &Path, pid: u32) -> File {
    let lock = lock_path(db).unwrap();
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(&lock)
        .unwrap();
    flock(&file, libc::LOCK_EX | libc::LOCK_NB).unwrap();
    write!(file, "{pid}").unwrap();
    file
}

#[cfg(test)]
mod tests;
