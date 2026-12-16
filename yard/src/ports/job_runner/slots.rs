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
    /// A command the slot's last holder left running, past its deadline, has
    /// its directory set aside first (D-848-1).
    pub fn make(&self, cap_gb: Option<u64>) -> io::Result<bool> {
        expire_slot(&self.slot_dir, None, false)?;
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

/// `<slot_dir>.group`: the process group and job of the command running in
/// a slot directory, written by its guard, so the next build in the slot can
/// tell whether it was left running.
fn group_file(slot_dir: &Path) -> PathBuf {
    beside(slot_dir, ".group")
}

/// `dir` with `suffix` added to its name.
fn beside(dir: &Path, suffix: &str) -> PathBuf {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    dir.with_file_name(name)
}

/// Whether a process or process group `pid` (negative for a group) exists.
fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only asks whether the process or group exists.
    let sent = unsafe { libc::kill(pid, 0) };
    sent == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Record that `group`, the process group of `job`'s command, builds in
/// `slot_dir`.
pub fn mark_group(slot_dir: &Path, group: u32, job: &str) -> io::Result<()> {
    fs::write(group_file(slot_dir), format!("{group} {job}"))
}

/// Remove `slot_dir`'s group file, when it still names `group`: a later
/// build's is left alone.
pub fn unmark_group(slot_dir: &Path, group: u32) {
    let file = group_file(slot_dir);
    let mine = fs::read_to_string(&file)
        .is_ok_and(|text| text.split_whitespace().next() == Some(&group.to_string()));
    if mine {
        let _ = fs::remove_file(file);
    }
}

/// What expiring a slot's command left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Expired {
    /// The pids of its process group still alive after a kill.
    pub survivors: Vec<i64>,
    /// Where its build directory was set aside, when a survivor may still
    /// write to it.
    pub set_aside: Option<PathBuf>,
}

/// Expire the command that last built in `slot_dir`: the group its group
/// file names, else `held`, the group and job the persisted hold names. With
/// `kill`, the group is sent SIGKILL first (a slot's next build does not
/// kill: a group id read from a stale file may since name another group).
/// When a process of the group is left, the directory is renamed beside
/// itself as `slot-<n>.expired-<job>-<group>`, so the slot's next build
/// starts in a fresh one; [`sweep_set_aside`] removes it once the group is
/// gone (D-848-1).
///
/// The group file stays until the group is gone or the directory is set
/// aside; when the rename fails with a survivor alive it is written if it was
/// not there, and the error returned, so the slot's next build, which
/// retries the rename, never starts in a directory a survivor writes to.
pub fn expire_slot(slot_dir: &Path, held: Option<(u32, &str)>, kill: bool) -> io::Result<Expired> {
    let file = group_file(slot_dir);
    let text = fs::read_to_string(&file).unwrap_or_default();
    let mut words = text.split_whitespace();
    let named = words.next().and_then(|word| word.parse::<u32>().ok());
    let marked_job = words.next();
    let job = marked_job.or(held.map(|(_, job)| job)).unwrap_or("unknown");
    let mut left = Expired {
        survivors: Vec::new(),
        set_aside: None,
    };
    let Some(group) = named
        .or(held.map(|(group, _)| group))
        .and_then(|group| libc::pid_t::try_from(group).ok())
    else {
        let _ = fs::remove_file(&file);
        return Ok(left);
    };
    let aside = beside(slot_dir, &format!(".expired-{job}-{group}"));
    if group <= 1 || !alive(-group) {
        let _ = fs::remove_file(&file);
        return Ok(left);
    }
    if kill {
        // SAFETY: SIGKILL to the process group yard started for the command.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        for _ in 0..20 {
            if !alive(-group) {
                let _ = fs::remove_file(&file);
                return Ok(left);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    left.survivors = group_pids(group);
    if slot_dir.is_dir()
        && let Err(error) = fs::rename(slot_dir, &aside)
    {
        if marked_job.is_none() {
            let _ = fs::write(&file, format!("{group} {job}"));
        }
        return Err(error);
    }
    let _ = fs::remove_file(&file);
    left.set_aside = aside.is_dir().then_some(aside);
    Ok(left)
}

/// The pids in process group `group`; the group's own id when they cannot
/// be listed.
fn group_pids(group: libc::pid_t) -> Vec<i64> {
    let listed = std::process::Command::new("pgrep")
        .args(["-g", &group.to_string()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let pids: Vec<i64> = listed
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .filter_map(|pid| pid.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    match pids.is_empty() {
        true => vec![i64::from(group)],
        false => pids,
    }
}

/// Remove each set-aside slot directory under the caches in `worktrees`
/// whose process group is gone; the directories removed.
pub fn sweep_set_aside(worktrees: &Path) -> Vec<PathBuf> {
    let read = |path: &Path| -> Vec<PathBuf> {
        fs::read_dir(path)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default()
    };
    let mut removed = Vec::new();
    for owner in read(&worktrees.join(".cache")) {
        for repo in read(&owner) {
            for dir in read(&repo) {
                let name = dir.file_name().unwrap_or_default().to_string_lossy();
                if !name.starts_with("slot-") || !name.contains(".expired-") {
                    continue;
                }
                let group = name
                    .rsplit_once('-')
                    .and_then(|(_, group)| group.parse::<libc::pid_t>().ok());
                let gone = group.is_none_or(|group| group <= 1 || !alive(-group));
                if gone && fs::remove_dir_all(&dir).is_ok() {
                    removed.push(dir);
                }
            }
        }
    }
    removed
}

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

/// The keys of the guards on this host still running: those of the guard
/// files under `worktrees` with one pid alive as a process or a process
/// group, and those of `yard slot-guard` processes found in the host's process
/// list (a guard the executable before the guard files started has no file).
/// A file whose pids are all gone is left by a guard that was killed; it is
/// removed. A file that cannot be read is kept and its guard counted as
/// running: nothing says its pids are gone. An error is a guard directory
/// that cannot be listed, or a process list that cannot be read (no `/proc`,
/// as on a Mac, and no `ps`): neither is the same as holding no guard, and
/// the caller reports the guards as unknown.
pub fn running_guards(worktrees: &Path) -> io::Result<Vec<String>> {
    let mut keys = guard_files_running(worktrees)?;
    keys.extend(guards_by_command_line()?);
    keys.sort();
    keys.dedup();
    Ok(keys)
}

pub fn guard_files_running(worktrees: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(guards_dir(worktrees)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut keys = Vec::new();
    for entry in entries.flatten() {
        let key = entry.file_name().to_string_lossy().into_owned();
        if key.starts_with('.') {
            continue;
        }
        let text = match fs::read_to_string(entry.path()) {
            Ok(text) => text,
            // Freed between the listing and the read.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                keys.push(key);
                continue;
            }
        };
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
    // read_dir has no order; the tests and logs want one.
    keys.sort();
    Ok(keys)
}

/// The slot keys of the `yard slot-guard <key> ...` processes on this host:
/// from `/proc` where there is one, else from `ps`. Each is a guard, whatever
/// executable started it.
fn guards_by_command_line() -> io::Result<Vec<String>> {
    if let Some(keys) = guards_in_proc(Path::new("/proc")) {
        return Ok(keys);
    }
    let listed = std::process::Command::new("ps")
        .args(["-Ao", "args="])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()?;
    if !listed.status.success() {
        return Err(io::Error::other("ps could not list the processes"));
    }
    Ok(guards_in_ps(&String::from_utf8_lossy(&listed.stdout)))
}

/// The guard keys in `ps -o args=` output: a line whose second word is
/// `slot-guard` and whose third is a key.
fn guards_in_ps(listed: &str) -> Vec<String> {
    listed
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(1);
            let (verb, key) = (words.next()?, words.next()?);
            (verb == "slot-guard" && !key.starts_with('-')).then(|| key.to_string())
        })
        .collect()
}

/// The slot keys of the `yard slot-guard <key> ...` processes under `proc`,
/// a `/proc`; `None` when it cannot be listed.
fn guards_in_proc(proc: &Path) -> Option<Vec<String>> {
    let entries = fs::read_dir(proc).ok()?;
    let keys = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().parse::<u32>().is_ok())
        .filter_map(|entry| {
            let line = fs::read(entry.path().join("cmdline")).ok()?;
            let mut args = line.split(|byte| *byte == 0);
            let (_exe, verb, key) = (args.next()?, args.next()?, args.next()?);
            let key = std::str::from_utf8(key).ok()?;
            (verb == b"slot-guard" && !key.starts_with('-') && !key.is_empty())
                .then(|| key.to_string())
        })
        .collect();
    Some(keys)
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
        assert_eq!(
            guard_files_running(&root).unwrap(),
            ["job.slot.1-1", "job.slot.1-3"]
        );
        // The dead one's file is gone; a freed guard's file is removed.
        assert!(!root.join(".guards/job.slot.1-2").exists());
        unmark_guard(&root, "job.slot.1-1");
        assert_eq!(guard_files_running(&root).unwrap(), ["job.slot.1-3"]);
    }

    #[test]
    fn a_guard_file_that_cannot_be_read_counts_as_running_and_is_kept() {
        let root = crate::testing::TempDir::new("slots", "unreadable");
        mark_guard(&root, "job.slot.1-1", &[999_999_999]).unwrap();
        // A directory in a file's place: reading it fails, as a transient
        // read error does.
        fs::create_dir_all(root.join(".guards/job.slot.1-4")).unwrap();
        assert_eq!(guard_files_running(&root).unwrap(), ["job.slot.1-4"]);
        assert!(root.join(".guards/job.slot.1-4").exists());
    }

    #[test]
    fn a_guard_directory_that_cannot_be_listed_is_an_error_and_no_directory_is_none() {
        let root = crate::testing::TempDir::new("slots", "unlisted");
        assert_eq!(guard_files_running(&root).unwrap(), Vec::<String>::new());
        // `.guards` is a file: listing it fails for a reason other than
        // there being no guards.
        fs::write(root.join(".guards"), "").unwrap();
        assert!(guard_files_running(&root).is_err());
    }

    #[test]
    fn a_guard_the_old_executable_started_is_found_by_its_command_line() {
        let proc = crate::testing::TempDir::new("slots", "proc");
        let process = |pid: &str, args: &[&str]| {
            fs::create_dir_all(proc.join(pid)).unwrap();
            fs::write(proc.join(pid).join("cmdline"), args.join("\0")).unwrap();
        };
        process(
            "11",
            &["/usr/bin/yard", "slot-guard", "job.slot.1-1", "60", "x"],
        );
        // The freer is not a guard; nor is anything else.
        process(
            "12",
            &["/usr/bin/yard", "slot-guard", "--free", "job.slot.1-2"],
        );
        process("13", &["/usr/bin/yard", "status"]);
        fs::create_dir_all(proc.join("self")).unwrap();
        assert_eq!(guards_in_proc(&proc).unwrap(), ["job.slot.1-1"]);
        // No `/proc` (a Mac): the scan says it could not look.
        assert_eq!(guards_in_proc(&proc.join("none")), None);
    }

    #[test]
    fn a_guard_the_old_executable_started_is_found_in_the_ps_listing() {
        let listed = "/sbin/launchd\n\
            /usr/bin/yard slot-guard job.slot.1-1 60 x\n\
              /usr/bin/yard slot-guard --free job.slot.1-2\n\
            /usr/bin/yard status\n\
            vim slot-guard\n";
        assert_eq!(guards_in_ps(listed), ["job.slot.1-1"]);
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

    /// A command left running in a slot past its hold's deadline (D-848-1):
    /// the slot's next build sets its directory aside and starts in a fresh
    /// one, and the set-aside directory goes once its group has exited.
    #[test]
    fn a_survivor_s_directory_is_set_aside_and_removed_once_it_exits() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slots", "set-aside");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut survivor = crate::testing::command("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = survivor.id();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();

        paths.make(None).unwrap();
        assert!(
            !paths.slot_dir.join("old").exists(),
            "the next build reused it"
        );
        let aside = paths
            .cache
            .join(format!("slot-1.expired-t-1-build-1-{group}"));
        assert!(aside.join("old").exists());
        assert!(
            sweep_set_aside(&root).is_empty(),
            "removed while its group ran"
        );

        survivor.kill().unwrap();
        survivor.wait().unwrap();
        assert_eq!(sweep_set_aside(&root), vec![aside.clone()]);
        assert!(!aside.exists());
        assert!(paths.slot_dir.is_dir());
    }

    /// A slot whose last command's group is gone keeps its directory: the
    /// next build starts warm.
    #[test]
    fn a_slot_whose_group_is_gone_keeps_its_directory() {
        let root = crate::testing::TempDir::new("slots", "group-gone");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        mark_group(&paths.slot_dir, i32::MAX as u32, "t-1-build-1").unwrap();
        paths.make(None).unwrap();
        assert!(paths.slot_dir.join("old").exists());
        assert!(!group_file(&paths.slot_dir).exists());
    }

    /// A hold carried from before the group file existed names its group and
    /// job only in the store: the survivor's directory is still set aside.
    #[test]
    fn a_survivor_named_only_by_the_hold_is_set_aside() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slots", "hold-only");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut survivor = crate::testing::command("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = survivor.id();
        assert!(!group_file(&paths.slot_dir).exists());

        let left = expire_slot(&paths.slot_dir, Some((group, "t-1-build-1")), false).unwrap();
        let aside = paths
            .cache
            .join(format!("slot-1.expired-t-1-build-1-{group}"));
        assert_eq!(left.set_aside, Some(aside.clone()));
        assert!(left.survivors.contains(&i64::from(group)));
        assert!(aside.join("old").exists());
        assert!(!paths.slot_dir.exists());
        survivor.kill().unwrap();
        survivor.wait().unwrap();
    }

    /// A rename that fails leaves the group file, and the slot's next build
    /// fails too, rather than start in a directory a survivor writes to.
    #[test]
    fn a_failed_set_aside_keeps_the_marker_and_the_next_build_fails() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slots", "rename-fails");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let mut survivor = crate::testing::command("sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = survivor.id();
        // A non-empty directory in the way makes the rename fail.
        let aside = paths
            .cache
            .join(format!("slot-1.expired-t-1-build-1-{group}"));
        fs::create_dir_all(&aside).unwrap();
        fs::write(aside.join("blocker"), "x").unwrap();

        assert!(expire_slot(&paths.slot_dir, Some((group, "t-1-build-1")), false).is_err());
        assert_eq!(
            fs::read_to_string(group_file(&paths.slot_dir)).unwrap(),
            format!("{group} t-1-build-1")
        );
        assert!(paths.make(None).is_err());

        fs::remove_dir_all(&aside).unwrap();
        paths.make(None).unwrap();
        assert!(aside.is_dir());
        survivor.kill().unwrap();
        survivor.wait().unwrap();
    }

    /// A survivor's open files follow the renamed directory: what it writes
    /// through them lands in the set-aside directory, not the fresh one.
    #[test]
    fn a_survivor_s_open_file_is_written_in_the_set_aside_directory() {
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slots", "open-file");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let log = paths.slot_dir.join("log");
        let mut survivor = crate::testing::command("sh")
            .arg("-c")
            .arg(format!(
                "exec 3>{}; while :; do echo x >&3; sleep 0.05; done",
                log.display()
            ))
            .process_group(0)
            .spawn()
            .unwrap();
        let group = survivor.id();
        while fs::metadata(&log).is_err() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        paths.make(None).unwrap();

        let aside_log = paths
            .cache
            .join(format!("slot-1.expired-t-1-build-1-{group}"))
            .join("log");
        let before = fs::metadata(&aside_log).unwrap().len();
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(fs::metadata(&aside_log).unwrap().len() > before);
        assert!(!log.exists(), "the survivor wrote into the fresh directory");
        survivor.kill().unwrap();
        survivor.wait().unwrap();
    }
}
