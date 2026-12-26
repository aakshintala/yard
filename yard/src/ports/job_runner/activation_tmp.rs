//! An activation's temp dir on disk: the path its session is given, and its
//! removal (`docs/design/roles.md`, section 7).
//!
//! Each activation has a dir of its own. A harness that runs its sessions
//! outside the supervisor (`carries_env = false`: Fiber) gives a session its
//! environment once, when it starts, and a resumed session keeps the
//! `TMPDIR` it started with. So the job dir's [`RECORD`] names the path the
//! conversation started with, and an activation that resumes it makes that
//! path a symlink to its own dir. The dir the path once was went with the
//! activation that started the conversation.
//!
//! Holds: the path of a conversation's `TMPDIR`, the symlink at it, and the
//! removal of both.
//!
//! Edit it for: how a resumed session finds its activation's own temp dir,
//! or what goes when an activation ends.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use super::supervise::{remove_tree, write_atomic};

/// The file in the job dir naming the `TMPDIR` the activation's session was
/// started with.
const RECORD: &str = "session-tmpdir";

/// The path the session of the job in `dir` was started with, when recorded.
pub(super) fn session_path(dir: &Path) -> io::Result<Option<PathBuf>> {
    match fs::read_to_string(dir.join(RECORD)) {
        Ok(text) => Ok(Some(PathBuf::from(text))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The `TMPDIR` to give the session of the activation in job dir `dir`,
/// whose own temp dir is `own`: `own` for a new session. For one that goes on
/// from the job in `from`, the path it was started with, which leads to `own`
/// from now on. The path is recorded before it is made, so whoever ends the
/// job finds it.
pub(super) fn lead_session_to(dir: &Path, from: Option<&Path>, own: &str) -> io::Result<String> {
    let path = match from {
        None => own.to_string(),
        Some(from) => session_path(from)?
            .and_then(|path| path.into_os_string().into_string().ok())
            .ok_or_else(|| {
                io::Error::other("the resumed session's temp dir is not on record".to_string())
            })?,
    };
    write_atomic(&dir.join(RECORD), &path)?;
    if path != own {
        let link = Path::new(&path);
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent)?;
        }
        remove_tree(link)?;
        std::os::unix::fs::symlink(own, link)?;
    }
    Ok(path)
}

/// Remove the temp dir `own` of the activation in job dir `dir`, and the
/// symlink that leads its resumed session there. A symlink that leads
/// elsewhere, at either path, is a later activation's and stays.
pub(super) fn remove(dir: &Path, own: &Path) -> io::Result<()> {
    if let Some(path) = session_path(dir)?
        && path != own
        && is_link(&path)?
        && fs::read_link(&path)? == own
    {
        fs::remove_file(&path)?;
    }
    match is_link(own)? {
        true => Ok(()),
        false => remove_tree(own),
    }
    .or_else(|error| match error.kind() {
        // Its parent is no dir, so nothing was ever made there.
        ErrorKind::NotADirectory if !own.parent().is_some_and(Path::is_dir) => Ok(()),
        _ => Err(error),
    })
}

/// Whether a symlink is at `path`; nothing there is no symlink.
fn is_link(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_symlink()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumed_session_path_leads_to_new_directory() {
        let root = crate::testing::TempDir::new("activation-tmp", "resume");
        let first = root.join("job1");
        let second = root.join("job2");
        let old = root.join("tmp1");
        let new = root.join("tmp2");
        for path in [&first, &second, &old, &new] {
            fs::create_dir_all(path).unwrap();
        }
        lead_session_to(&first, None, old.to_str().unwrap()).unwrap();
        remove(&first, &old).unwrap();
        assert_eq!(
            lead_session_to(&second, Some(&first), new.to_str().unwrap()).unwrap(),
            old.to_str().unwrap()
        );
        fs::write(old.join("marker"), "new").unwrap();
        assert_eq!(fs::read_to_string(new.join("marker")).unwrap(), "new");
        assert_eq!(session_path(&second).unwrap(), Some(old));
    }

    #[test]
    fn remove_cleans_both_resumed_path_and_own_directory() {
        let root = crate::testing::TempDir::new("activation-tmp", "remove");
        let first = root.join("job1");
        let second = root.join("job2");
        let old = root.join("tmp1");
        let new = root.join("tmp2");
        for path in [&first, &second, &old, &new] {
            fs::create_dir_all(path).unwrap();
        }
        lead_session_to(&first, None, old.to_str().unwrap()).unwrap();
        remove(&first, &old).unwrap();
        lead_session_to(&second, Some(&first), new.to_str().unwrap()).unwrap();
        remove(&second, &new).unwrap();
        assert!(fs::symlink_metadata(old).is_err());
        assert!(!new.exists());
    }

    #[test]
    fn session_without_a_record_has_no_path_and_cannot_be_resumed() {
        let root = crate::testing::TempDir::new("activation-tmp", "missing");
        let old = root.join("old");
        let new = root.join("new");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        assert_eq!(session_path(&old).unwrap(), None);
        let error =
            lead_session_to(&new, Some(&old), root.join("tmp").to_str().unwrap()).unwrap_err();
        assert!(error.to_string().contains("not on record"), "{error}");
        assert_eq!(session_path(&new).unwrap(), None);
    }
}
