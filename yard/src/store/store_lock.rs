//! The store's one writer, enforced (t-745). `yardd` takes an exclusive
//! advisory lock on a file beside the database for its lifetime. Any other
//! process that opens the store through [`Store::open_configured`] (the
//! `--direct` path, for one) tries that lock without blocking and refuses
//! while `yardd` holds it, and holds a shared lock of its own for as long as
//! its store is open, so `yardd` cannot start beside it. The lock is a `flock` on `<store>.lock`, a file of
//! its own: it is independent of SQLite's locks on the database, and the
//! kernel drops it when `yardd` dies, so a crash leaves nothing to clean up.
//!
//! `yardd` opens the store itself many times, so a process that holds the
//! lock is let through (`docs/contracts.md`, Rules 1).

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{Store, StoreError};

/// The lock files this process holds; a held `File` keeps its `flock`.
static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());

fn lock_path(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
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
        let lock = lock_path(db);
        let fail = |source| StoreError::OwnerLock {
            path: lock.clone(),
            source,
        };
        let mut held = held();
        if held.iter().any(|(path, _)| *path == lock) {
            return Ok(());
        }
        if let Some(dir) = lock.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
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
    let lock = lock_path(db);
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
#[cfg(test)]
pub(crate) fn held_elsewhere(db: &Path, pid: u32) -> File {
    let lock = lock_path(db);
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
