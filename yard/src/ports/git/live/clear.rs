//! [`crate::ports::git::Git::clear_build`]: an idle worktree's `park_clean`
//! directories deleted (`docs/design/repos.md`, section 5), each only when
//! it is plainly build output: a real directory inside the worktree that
//! cargo tagged and git tracks nothing under.

use std::fs;
use std::path::{Component, Path};

use super::{LiveGit, failed};
use crate::ports::PortError;
use crate::ports::git::ClearedPath;

impl LiveGit {
    /// Each of `paths` under the worktree at `root` deleted or skipped. A
    /// path that does not exist is left out. With none given, every tagged
    /// `target` directory at any depth is deleted, as before `park_clean`.
    pub(super) fn clear_paths(
        &self,
        root: &Path,
        paths: Option<&[String]>,
    ) -> Result<Vec<ClearedPath>, PortError> {
        let Some(paths) = paths else {
            let mut cleared = Vec::new();
            self.remove_build_dirs(root, root, &mut cleared)
                .map_err(|error| failed(format!("cannot clear {}: {error}", root.display())))?;
            return Ok(cleared);
        };
        let real_root = fs::canonicalize(root)
            .map_err(|error| failed(format!("{}: {error}", root.display())))?;
        let mut cleared = Vec::new();
        for path in paths {
            let skip = |why: &str| ClearedPath {
                path: path.clone(),
                bytes: 0,
                skipped: Some(why.to_string()),
            };
            let plain = Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(name) if name != ".git"));
            if path.is_empty() || !plain {
                cleared.push(skip("not a plain path inside the worktree"));
                continue;
            }
            let dir = root.join(path);
            let meta = match fs::symlink_metadata(&dir) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    cleared.push(skip(&format!("cannot read it: {error}")));
                    continue;
                }
            };
            if meta.file_type().is_symlink() || !meta.is_dir() {
                cleared.push(skip("not a directory (a symlink or a file)"));
                continue;
            }
            // Resolving to exactly where it is listed rules out a symlinked
            // parent, whose tracked files git indexes under another name.
            if !fs::canonicalize(&dir).is_ok_and(|real| real == real_root.join(path)) {
                cleared.push(skip("resolves elsewhere than where it is listed"));
                continue;
            }
            if !dir.join("CACHEDIR.TAG").is_file() {
                cleared.push(skip("holds no CACHEDIR.TAG at its top"));
                continue;
            }
            let literal = format!(":(literal){path}");
            match self.git(root, &["ls-files", "--", &literal]) {
                Ok(tracked) if tracked.trim().is_empty() => {}
                Ok(_) => {
                    cleared.push(skip("holds tracked files"));
                    continue;
                }
                Err(error) => {
                    cleared.push(skip(&format!("cannot read the index: {error}")));
                    continue;
                }
            }
            let before = crate::gauges::free_bytes(root).unwrap_or(0);
            if let Err(error) = fs::remove_dir_all(&dir) {
                cleared.push(skip(&format!("cannot clear it: {error}")));
                continue;
            }
            let after = crate::gauges::free_bytes(root).unwrap_or(0);
            cleared.push(ClearedPath {
                path: path.clone(),
                bytes: after.saturating_sub(before),
                skipped: None,
            });
        }
        Ok(cleared)
    }

    /// Delete each build directory under `dir`: a directory named `target`
    /// holding a `CACHEDIR.TAG` and no tracked file, each pushed on `cleared`
    /// by its path under `root` with the bytes it freed (one holding tracked
    /// files is pushed skipped). Symlinks are not followed and `.git` is not
    /// entered, so nothing outside the worktree, and no source, goes.
    fn remove_build_dirs(
        &self,
        root: &Path,
        dir: &Path,
        cleared: &mut Vec<ClearedPath>,
    ) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() || entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            if entry.file_name() != "target" || !path.join("CACHEDIR.TAG").is_file() {
                self.remove_build_dirs(root, &path, cleared)?;
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .display()
                .to_string();
            let tracked = self.git(root, &["ls-files", "--", &format!(":(literal){rel}")]);
            if !tracked.is_ok_and(|out| out.trim().is_empty()) {
                let skipped = Some("holds tracked files, or the index is unreadable".to_string());
                cleared.push(ClearedPath {
                    path: rel,
                    bytes: 0,
                    skipped,
                });
                continue;
            }
            let before = crate::gauges::free_bytes(root).unwrap_or(0);
            fs::remove_dir_all(&path)?;
            let after = crate::gauges::free_bytes(root).unwrap_or(0);
            let bytes = after.saturating_sub(before);
            cleared.push(ClearedPath {
                path: rel,
                bytes,
                skipped: None,
            });
        }
        Ok(())
    }
}
