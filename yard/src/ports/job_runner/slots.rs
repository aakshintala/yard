//! A build slot's directories (repos.md section 3): its checkout, the repo's
//! cache and the slot's own directory in it, and the `check_env`
//! placeholders that name them.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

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

/// One slot directory under a repo's cache and its size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotDirSize {
    /// `<owner>/<name>`.
    pub repo: String,
    /// The directory's name: `slot-<n>`.
    pub dir: String,
    pub gb: f64,
}

/// Each slot directory under the caches in `worktrees`.
pub fn slot_dirs(worktrees: &Path) -> Vec<SlotDirSize> {
    let read = |path: &Path| -> Vec<PathBuf> {
        let mut entries: Vec<PathBuf> = fs::read_dir(path)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        entries.sort();
        entries
    };
    fn name(path: &Path) -> std::borrow::Cow<'_, str> {
        path.file_name().unwrap_or_default().to_string_lossy()
    }
    let mut dirs = Vec::new();
    for owner in read(&worktrees.join(".cache")) {
        for repo in read(&owner) {
            for dir in read(&repo) {
                if name(&dir).starts_with("slot-") && dir.is_dir() {
                    dirs.push(SlotDirSize {
                        repo: format!("{}/{}", name(&owner), name(&repo)),
                        dir: name(&dir).into_owned(),
                        gb: size_gb(&dir),
                    });
                }
            }
        }
    }
    dirs
}

/// Remove `repo`'s whole `{cache}` under `worktrees`; whether there was one.
/// `repo` is `<owner>/<name>` and nothing else: it names a directory below
/// the cache root.
pub fn clear_cache(worktrees: &Path, repo: &Path) -> io::Result<bool> {
    let plain = repo
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if !plain || repo.components().count() != 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not <owner>/<name>", repo.display()),
        ));
    }
    match fs::remove_dir_all(cache_of(worktrees, repo)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// `<worktrees>/.guards`: a file per running `yard slot-guard`, named by its
/// slot's key and holding its pids, so the host's worker (or yardd, on its
/// own host) can say which guards still run after yardd restarts.
fn guards_dir(worktrees: &Path) -> PathBuf {
    worktrees.join(".guards")
}

/// Record that the guard of `key` runs as `pids`: its own pid, then the
/// command's process group too once it runs.
pub fn mark_guard(worktrees: &Path, key: &str, pids: &[u32]) -> io::Result<()> {
    let dir = guards_dir(worktrees);
    fs::create_dir_all(&dir)?;
    let text: Vec<String> = pids.iter().map(u32::to_string).collect();
    let temp = dir.join(format!(".{key}.{}", std::process::id()));
    fs::write(&temp, text.join("\n"))?;
    fs::rename(temp, dir.join(key))
}

/// Remove the guard file of `key`, as its guard frees the slot.
pub fn unmark_guard(worktrees: &Path, key: &str) {
    let _ = fs::remove_file(guards_dir(worktrees).join(key));
}

/// The keys of the guards under `worktrees` still running: one of a guard
/// file's pids is alive as a process or as a process group. A file whose
/// pids are all gone is left by a guard that was killed; it is removed.
pub fn running_guards(worktrees: &Path) -> Vec<String> {
    let alive = |pid: libc::pid_t| {
        // SAFETY: signal 0 only asks whether the process or group exists.
        let sent = unsafe { libc::kill(pid, 0) };
        sent == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    };
    let Ok(entries) = fs::read_dir(guards_dir(worktrees)) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for entry in entries.flatten() {
        let key = entry.file_name().to_string_lossy().into_owned();
        if key.starts_with('.') {
            continue;
        }
        let text = fs::read_to_string(entry.path()).unwrap_or_default();
        let runs = text
            .split_whitespace()
            .filter_map(|pid| pid.parse::<libc::pid_t>().ok())
            .any(|pid| pid > 0 && (alive(pid) || alive(-pid)));
        match runs {
            true => keys.push(key),
            false => {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    keys.sort();
    keys
}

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
    fn a_guard_file_is_running_while_one_of_its_pids_lives() {
        let root = crate::testing::TempDir::new("slots", "guards");
        mark_guard(&root, "job.slot.1-1", &[std::process::id()]).unwrap();
        // A pid past any real one stands for a guard that was killed.
        mark_guard(&root, "job.slot.1-2", &[999_999_999]).unwrap();
        mark_guard(&root, "job.slot.1-3", &[999_999_999, std::process::id()]).unwrap();
        assert_eq!(running_guards(&root), ["job.slot.1-1", "job.slot.1-3"]);
        // The dead one's file is gone; a freed guard's file is removed.
        assert!(!root.join(".guards/job.slot.1-2").exists());
        unmark_guard(&root, "job.slot.1-1");
        assert_eq!(running_guards(&root), ["job.slot.1-3"]);
    }

    #[test]
    fn a_slot_directory_over_the_cap_is_removed_and_the_cache_kept() {
        let root = crate::testing::TempDir::new("slots", "cap");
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
    fn slot_directories_are_listed_and_a_repo_cache_is_removed_whole() {
        let root = crate::testing::TempDir::new("slots", "dirs");
        let repo = Path::new("o/r");
        let paths = SlotPaths::new(&root, repo, 2);
        fs::create_dir_all(&paths.slot_dir).unwrap();
        fs::write(paths.slot_dir.join("big"), vec![0u8; 4096]).unwrap();
        fs::create_dir_all(paths.cache.join("registry")).unwrap();
        let dirs = slot_dirs(&root);
        assert_eq!(dirs.len(), 1, "{dirs:?}");
        assert_eq!(
            (dirs[0].repo.as_str(), dirs[0].dir.as_str()),
            ("o/r", "slot-2")
        );
        assert!(clear_cache(&root, repo).unwrap());
        assert!(!paths.cache.exists());
        assert!(!clear_cache(&root, repo).unwrap());
        // A name that leaves the cache root is refused, and nothing goes.
        fs::create_dir_all(root.join("keep")).unwrap();
        assert!(clear_cache(&root, Path::new("../keep")).is_err());
        assert!(clear_cache(&root, Path::new("o")).is_err());
        assert!(root.join("keep").exists());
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
