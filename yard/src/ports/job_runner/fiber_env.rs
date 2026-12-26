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
//! Holds: the record, the symlink, and its removal.
//!
//! Edit it for: how a resumed Fiber session finds its job's files.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use super::supervise::write_atomic;

/// The file in the job dir naming its session's conversation path.
const RECORD: &str = "fiber-session-env";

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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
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
    fn a_session_with_no_record_gets_no_path() {
        let root = crate::testing::TempDir::new("fiber-env", "none");
        let (first, second) = (root.join("job1"), root.join("job2"));
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        assert_eq!(lead_to(&second, Some(&first)).unwrap(), None);
        assert_eq!(session_path(&second).unwrap(), None);
    }
}
