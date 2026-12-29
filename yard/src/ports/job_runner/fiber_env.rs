//! The conversation path of a Fiber session's job files
//! (`docs/design/harness.md`, "One harness refused").
//!
//! A Fiber session is given its environment once, when it starts, and a
//! resumed session keeps it, while the token file and the slot waits are in
//! each job's own dir. So `YARD_TOKEN_FILE` and `YARD_SLOT_WAITS` name them
//! through a symlink that belongs to the conversation, beside the job dirs,
//! and leads to the running job's dir. The job dir's [`RECORD`] names that
//! path and says the session has those pairs; a resume copies it.
//!
//! A job's end can run beside the resume of its session in another process,
//! so the symlink is read, removed and made only under [`lock`].
//!
//! Holds: the record, the symlink, its lock and its removal.
//!
//! Edit it for: how a resumed Fiber session finds its job's files.

use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use super::supervise::write_atomic;

/// The file in the job dir naming its session's conversation path.
const RECORD: &str = "fiber-session-env";
/// Marks sessions started with the slot job-file environment.
const SLOT_RECORD: &str = "fiber-session-slot";
pub(super) const SLOT_FILE: &str = "slot-job";
pub(super) const SLOT_ENV: &str = "YARD_SLOT_JOB_FILE";

pub(super) fn has_slot_file(dir: &Path) -> bool {
    dir.join(SLOT_RECORD).exists()
}

/// The dir beside the job dirs that holds the conversation paths. A job key
/// holds no `.`, so this is never a job dir.
const SESSIONS: &str = ".sessions";

/// The path the session of the job in `dir` was started with, when recorded.
fn session_path(dir: &Path) -> io::Result<Option<PathBuf>> {
    match fs::read_to_string(dir.join(RECORD)) {
        Ok(text) => Ok(Some(PathBuf::from(text))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Hold the lock of the conversation paths beside `path` until the file that
/// comes back is dropped. A job key holds no `.`, so no path takes its name.
fn lock(path: &Path) -> io::Result<fs::File> {
    let parent = path.parent().unwrap_or(path);
    fs::create_dir_all(parent)?;
    let file = fs::File::options()
        .create(true)
        .append(true)
        .open(parent.join(".lock"))?;
    // SAFETY: flock takes a descriptor this function holds open.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(file)
}

/// Lead the conversation path of the session the job in `dir` runs to `dir`,
/// record it there and return it: a path of its own for a new session, and
/// for one that goes on from the job in `from`, that job's. `None` when
/// that job has none: its session was started without the pairs.
pub(super) fn lead_to(dir: &Path, from: Option<&Path>) -> io::Result<Option<PathBuf>> {
    let dir = std::path::absolute(dir)?;
    let path = match from {
        Some(from) => session_path(from)?,
        None => dir
            .parent()
            .zip(dir.file_name())
            .map(|(state, key)| state.join(SESSIONS).join(key)),
    };
    let Some(path) = path else {
        return Ok(None);
    };
    write_atomic(&dir.join(RECORD), &path.to_string_lossy())?;
    if from.is_none_or(has_slot_file) {
        write_atomic(&dir.join(SLOT_RECORD), "")?;
        let key = dir
            .file_name()
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "job directory has no key"))?;
        write_atomic(&dir.join(SLOT_FILE), &key.to_string_lossy())?;
    }
    let _held = lock(&path)?;
    match fs::remove_file(&path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::os::unix::fs::symlink(&dir, &path)?;
    Ok(Some(path))
}

/// Remove the conversation path of the job in `dir` while it still leads to
/// `dir`: one that leads elsewhere is a later job's and stays.
pub(super) fn release(dir: &Path) -> io::Result<()> {
    let dir = std::path::absolute(dir)?;
    let Some(path) = session_path(&dir)? else {
        return Ok(());
    };
    // Or a resume could lead the path elsewhere between the read and the
    // removal, and its link would be the one removed.
    let _held = lock(&path)?;
    match fs::read_link(&path) {
        Ok(target) if target == dir => fs::remove_file(&path),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resumed_sessions_path_reads_the_new_jobs_token() {
        let root = crate::testing::TempDir::new("fiber-env", "resume");
        let (first, second) = (root.join("job1"), root.join("job2"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let path = lead_to(&first, None).unwrap().unwrap();
        release(&first).unwrap();
        assert!(fs::symlink_metadata(&path).is_err());
        // The starting job's dir may be gone once its record is copied.
        assert_eq!(lead_to(&second, Some(&first)).unwrap(), Some(path.clone()));
        fs::remove_dir_all(&first).unwrap();
        fs::write(second.join("token"), "new").unwrap();
        assert_eq!(fs::read_to_string(path.join("token")).unwrap(), "new");
        assert_eq!(fs::read_to_string(path.join(SLOT_FILE)).unwrap(), "job2");
        assert!(has_slot_file(&second));
    }

    #[test]
    fn an_earlier_jobs_late_end_leaves_the_path_alone() {
        let root = crate::testing::TempDir::new("fiber-env", "late");
        let (first, second) = (root.join("job1"), root.join("job2"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let path = lead_to(&first, None).unwrap().unwrap();
        lead_to(&second, Some(&first)).unwrap();
        release(&first).unwrap();
        assert_eq!(fs::read_link(&path).unwrap(), second);
        release(&second).unwrap();
        assert!(fs::symlink_metadata(&path).is_err());
    }

    #[test]
    fn an_end_and_a_resume_wait_while_the_path_is_being_changed() {
        let root = crate::testing::TempDir::new("fiber-env", "lock");
        let (first, second) = (root.join("job1"), root.join("job2"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let path = lead_to(&first, None).unwrap().unwrap();
        let held = lock(&path).unwrap();
        std::thread::scope(|scope| {
            let end = scope.spawn(|| release(&first).unwrap());
            let resume = scope.spawn(|| lead_to(&second, Some(&first)).unwrap());
            // Long enough for either to finish if it did not wait.
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert!(!end.is_finished() && !resume.is_finished());
            assert_eq!(fs::read_link(&path).unwrap(), first);
            drop(held);
        });
        // Whichever went first, the resumed job's link stands.
        assert_eq!(fs::read_link(&path).unwrap(), second);
    }

    #[test]
    fn an_old_record_does_not_gain_a_slot_file() {
        let root = crate::testing::TempDir::new("fiber-env", "old-slot");
        let (first, second) = (root.join("job1"), root.join("job2"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let path = lead_to(&first, None).unwrap().unwrap();
        fs::remove_file(first.join(SLOT_RECORD)).unwrap();
        lead_to(&second, Some(&first)).unwrap();
        assert!(!has_slot_file(&second));
        assert!(!path.join(SLOT_FILE).exists());
    }

    #[test]
    fn a_session_with_no_record_gets_no_path() {
        let root = crate::testing::TempDir::new("fiber-env", "none");
        let (first, second) = (root.join("job1"), root.join("job2"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        assert_eq!(lead_to(&second, Some(&first)).unwrap(), None);
        assert_eq!(session_path(&second).unwrap(), None);
    }
}
