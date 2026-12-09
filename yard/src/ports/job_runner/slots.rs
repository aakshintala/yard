//! A build slot's directories (repos.md section 3): its checkout, the repo's
//! cache and the slot's own directory in it, and the `check_env`
//! placeholders that name them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The placeholders a `check_env` value may hold.
pub const PLACEHOLDERS: [&str; 3] = ["{slot}", "{cache}", "{slot_dir}"];

/// Where a build in slot `slot` of a repo runs and keeps its output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotPaths {
    pub slot: u32,
    /// `<worktrees>/.slots/<owner>/<name>/<slot>`: the conductor's check
    /// runs here.
    pub checkout: PathBuf,
    /// `<worktrees>/.cache/<owner>/<name>`: `{cache}`, shared by the
    /// repo's slots on the host.
    pub cache: PathBuf,
    /// `{cache}/slot-<slot>`: `{slot_dir}`, the slot's own directory.
    pub slot_dir: PathBuf,
}

/// The repo a lane worktree at `<worktrees>/<owner>/<name>/<ticket>` belongs
/// to, as `<owner>/<name>`.
pub fn repo_of(worktrees: &Path, lane: &Path) -> Option<PathBuf> {
    let relative = lane.strip_prefix(worktrees).ok()?.parent()?;
    (relative.components().count() == 2).then(|| relative.to_path_buf())
}

/// The repo `repo`'s cache on a host whose worktrees are under `worktrees`.
pub fn cache_of(worktrees: &Path, repo: &Path) -> PathBuf {
    worktrees.join(".cache").join(repo)
}

impl SlotPaths {
    /// The paths of slot `slot` for the repo `repo` (`<owner>/<name>`).
    pub fn new(worktrees: &Path, repo: &Path, slot: u32) -> SlotPaths {
        let cache = cache_of(worktrees, repo);
        SlotPaths {
            slot,
            checkout: worktrees.join(".slots").join(repo).join(slot.to_string()),
            slot_dir: cache.join(format!("slot-{slot}")),
            cache,
        }
    }

    /// Make `{cache}` and `{slot_dir}`, first removing a `{slot_dir}` whose
    /// size is over `cap_gb`, so the build that follows starts cold in an
    /// empty one. Returns whether it was removed.
    pub fn make(&self, cap_gb: Option<u64>) -> io::Result<bool> {
        let over = match cap_gb {
            Some(cap) if self.slot_dir.exists() => dir_size(&self.slot_dir) > cap * GB,
            _ => false,
        };
        if over {
            fs::remove_dir_all(&self.slot_dir)?;
        }
        fs::create_dir_all(&self.slot_dir)?;
        Ok(over)
    }
}

const GB: u64 = 1 << 30;

/// The bytes of the files under `path`, symlinks not followed; 0 when it
/// cannot be read.
pub fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .map(|entries| entries.flatten().map(|entry| dir_size(&entry.path())).sum())
        .unwrap_or(0)
}

/// The size of `path` in GB, to one decimal place.
pub fn size_gb(path: &Path) -> f64 {
    (dir_size(path) as f64 / GB as f64 * 10.0).round() / 10.0
}

/// `check_env` with the placeholders filled for `slot`. With `None`, every
/// entry that uses one is left out: a build that keeps its output in the
/// lane's worktree (`job_build_dir = "worktree"`) only takes the slot.
pub fn fill_check_env(entries: &[String], slot: Option<&SlotPaths>) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| match slot {
            Some(paths) => Some(
                entry
                    .replace("{slot_dir}", &paths.slot_dir.to_string_lossy())
                    .replace("{cache}", &paths.cache.to_string_lossy())
                    .replace("{slot}", &paths.slot.to_string()),
            ),
            None => (!PLACEHOLDERS.iter().any(|held| entry.contains(held))).then(|| entry.clone()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_for_a_slot_and_left_out_without_one() {
        let paths = SlotPaths::new(Path::new("/w"), Path::new("o/r"), 2);
        let env = [
            "CARGO_TARGET_DIR={slot_dir}/target".to_string(),
            "SHARED={cache}/registry".to_string(),
            "N={slot}".to_string(),
            "CARGO_INCREMENTAL=0".to_string(),
            "HOME".to_string(),
        ];
        assert_eq!(
            fill_check_env(&env, Some(&paths)),
            [
                "CARGO_TARGET_DIR=/w/.cache/o/r/slot-2/target",
                "SHARED=/w/.cache/o/r/registry",
                "N=2",
                "CARGO_INCREMENTAL=0",
                "HOME",
            ]
        );
        assert_eq!(fill_check_env(&env, None), ["CARGO_INCREMENTAL=0", "HOME"]);
        assert_eq!(paths.checkout, Path::new("/w/.slots/o/r/2"));
    }

    #[test]
    fn a_slot_directory_over_the_cap_is_removed_and_the_cache_kept() {
        let root = std::env::temp_dir().join(format!("yard-slots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        crate::testing::remove_at_exit(&root);
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        fs::create_dir_all(paths.slot_dir.join("target")).unwrap();
        fs::write(paths.slot_dir.join("target/big"), vec![0u8; 2048]).unwrap();
        fs::write(paths.cache.join("shared"), "kept").unwrap();
        // Under the cap: kept.
        assert!(!paths.make(Some(1)).unwrap());
        assert!(paths.slot_dir.join("target/big").exists());
        // Over a cap of 0 GB: removed whole, and made again empty.
        assert!(paths.make(Some(0)).unwrap());
        assert!(paths.slot_dir.is_dir());
        assert!(!paths.slot_dir.join("target").exists());
        assert!(paths.cache.join("shared").exists());
    }

    #[test]
    fn the_repo_is_read_from_a_lane_path() {
        let w = Path::new("/w");
        assert_eq!(
            repo_of(w, Path::new("/w/o/r/t-1")),
            Some(PathBuf::from("o/r"))
        );
        assert_eq!(repo_of(w, Path::new("/elsewhere/o/r/t-1")), None);
    }
}
