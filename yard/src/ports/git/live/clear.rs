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
    /// path that does not exist is left out.
    pub(super) fn clear_paths(
        &self,
        root: &Path,
        paths: &[String],
    ) -> Result<Vec<ClearedPath>, PortError> {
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
            if !fs::canonicalize(&dir).is_ok_and(|real| real.starts_with(&real_root)) {
                cleared.push(skip("resolves outside the worktree"));
                continue;
            }
            if !dir.join("CACHEDIR.TAG").is_file() {
                cleared.push(skip("holds no CACHEDIR.TAG at its top"));
                continue;
            }
            if !self.git(root, &["ls-files", "--", path])?.trim().is_empty() {
                cleared.push(skip("holds tracked files"));
                continue;
            }
            let before = crate::gauges::free_bytes(root).unwrap_or(0);
            fs::remove_dir_all(&dir)
                .map_err(|error| failed(format!("cannot clear {}: {error}", dir.display())))?;
            let after = crate::gauges::free_bytes(root).unwrap_or(0);
            cleared.push(ClearedPath {
                path: path.clone(),
                bytes: after.saturating_sub(before),
                skipped: None,
            });
        }
        Ok(cleared)
    }
}
