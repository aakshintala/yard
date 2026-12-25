//! A check's own cgroup (Linux, D-755-1): the command is started inside it, so
//! everything it starts, however it detaches or clears its environment, is
//! listed in it or in a cgroup made inside it, and its end kills all of those
//! and removes the cgroups. It needs the runner's unit to
//! delegate its cgroup (`Delegate=yes`); without that, or off Linux, there is
//! none and the other kills (group, session, descendants, mark) are all the
//! check gets.

use std::ffi::{CString, OsStr};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;

/// The cgroup2 mount.
const ROOT: &str = "/sys/fs/cgroup";

/// The cgroup the check's processes sit in: a child of this process's own
/// cgroup, named by the job dir so a runner that recovers a dead supervisor's
/// check finds it again.
#[derive(Debug, Clone)]
pub(in crate::ports::job_runner) struct CheckCgroup {
    path: PathBuf,
}

/// The directory this process's own cgroup is, when the host has cgroup2.
fn own_cgroup() -> Option<PathBuf> {
    let text = fs::read_to_string("/proc/self/cgroup").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix("0::"))?;
    Some(Path::new(ROOT).join(line.trim_start_matches('/')))
}

/// Fake cgroup bases by job dir, standing in for this process's own cgroup
/// in the tests of what a check's end writes.
#[cfg(test)]
static FAKES: std::sync::Mutex<Vec<(std::ffi::OsString, PathBuf)>> =
    std::sync::Mutex::new(Vec::new());

/// The cgroup the one for the check whose job dir is `dir` is a child of.
fn base(_dir: &OsStr) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some((_, base)) = FAKES.lock().unwrap().iter().find(|(at, _)| at == _dir) {
        return Some(base.clone());
    }
    own_cgroup()
}

/// Let this user list and enter the directory again, where a check took
/// that away: what is below it could not be seen, killed or removed.
fn open_up(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        let mode = metadata.permissions().mode();
        if mode & 0o700 != 0o700 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o700));
        }
    }
}

/// The name of the cgroup for the check whose job dir is `dir`.
fn name(dir: &OsStr) -> String {
    // FNV-1a: a short name that is the same in every process that asks.
    let hash = dir.as_bytes().iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    });
    format!("yard-check-{hash:016x}")
}

impl CheckCgroup {
    /// Make the cgroup for the check whose job dir is `dir` under this
    /// process's own, or `None` when the host will not let it (not Linux, no
    /// cgroup2, a unit that does not delegate).
    pub(in crate::ports::job_runner) fn make(dir: &OsStr) -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        Self::make_under(&own_cgroup()?, dir)
    }

    /// The cgroup a recovering runner finds for `dir`, if one is left.
    pub(in crate::ports::job_runner) fn find(dir: &OsStr) -> Option<Self> {
        let path = base(dir)?.join(name(dir));
        path.is_dir().then_some(Self { path })
    }

    /// A fake cgroup for `dir` under `base`, which [`Self::find`] then finds
    /// in this test process.
    #[cfg(test)]
    pub(in crate::ports::job_runner) fn fake(base: &Path, dir: &OsStr) -> Self {
        let mut fakes = FAKES.lock().unwrap();
        fakes.push((dir.to_os_string(), base.to_path_buf()));
        drop(fakes);
        Self::make_under(base, dir).unwrap()
    }

    fn make_under(base: &Path, dir: &OsStr) -> Option<Self> {
        let path = base.join(name(dir));
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
        Some(Self { path })
    }

    /// Arrange for the command to move into the cgroup as it starts, before
    /// it runs anything, so nothing it starts is outside.
    pub(in crate::ports::job_runner) fn enter(&self, command: &mut Command) {
        use std::os::unix::process::CommandExt;
        let Ok(procs) = CString::new(self.path.join("cgroup.procs").as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: the closure runs between fork and exec and only calls
        // open, write and close on buffers made before the fork. A failure
        // is ignored: the command runs outside the cgroup, as on a host
        // with none.
        unsafe {
            command.pre_exec(move || {
                let fd = libc::open(procs.as_ptr(), libc::O_WRONLY);
                if fd >= 0 {
                    libc::write(fd, b"0".as_ptr().cast(), 1);
                    libc::close(fd);
                }
                Ok(())
            });
        }
    }

    /// The cgroup and every one below it, each after those inside it: the
    /// order they can be removed in.
    fn tree(&self) -> Vec<PathBuf> {
        fn walk(path: &Path, found: &mut Vec<PathBuf>) {
            open_up(path);
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    walk(&entry.path(), found);
                }
            }
            found.push(path.to_path_buf());
        }
        let mut found = Vec::new();
        walk(&self.path, &mut found);
        found
    }

    /// The pids the cgroup and every one below it list.
    fn members(&self) -> Vec<i32> {
        let mut pids = Vec::new();
        for path in self.tree() {
            let text = fs::read_to_string(path.join("cgroup.procs")).unwrap_or_default();
            pids.extend(text.lines().filter_map(|l| l.trim().parse::<i32>().ok()));
        }
        pids
    }

    /// Remove the cgroups below this one, deepest first, then this one, and
    /// say whether it is gone.
    fn remove(&self) -> bool {
        for path in self.tree() {
            let _ = fs::remove_dir(path);
        }
        !self.path.exists()
    }

    /// Kill everything in the cgroup and those below it, again until they
    /// list none or `wait` has passed, and reap what this process adopted.
    /// When none is left, remove them all, tried again until `wait` has
    /// passed. Returns the pids still listed; [`Self::kept_note`] then names
    /// the cgroups that stayed.
    pub(in crate::ports::job_runner) fn kill(&self, wait: Duration) -> Vec<i32> {
        let deadline = Instant::now() + wait;
        loop {
            // Every member at once, those of the cgroups below included,
            // where the kernel has the file. It is never created.
            if let Ok(mut file) = fs::OpenOptions::new()
                .write(true)
                .open(self.path.join("cgroup.kill"))
            {
                let _ = file.write_all(b"1");
            }
            for pid in self.members() {
                // SAFETY: kill and waitpid take plain integers; the status
                // pointer is null. Only a child of this process is reaped.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG);
                }
            }
            let left = self.members();
            if (left.is_empty() && self.remove()) || Instant::now() >= deadline {
                return left;
            }
            thread::sleep(POLL / 4);
        }
    }

    /// The line the check's log carries for the cgroups that are still there
    /// after [`Self::kill`], if any.
    pub(in crate::ports::job_runner) fn kept_note(&self) -> Option<String> {
        if !self.path.exists() {
            return None;
        }
        Some(format!("could not remove the cgroups {:?}", self.tree()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    /// Where a fake cgroup's `cgroup.procs` is written by the command as it
    /// starts, as the kernel would, and what the kill does with its list.
    #[test]
    fn a_cgroup_lists_what_entered_it_and_its_kill_ends_it() {
        let root = crate::testing::temp_path("yard-cg");
        fs::create_dir_all(&root).unwrap();
        let cg = CheckCgroup::make_under(&root, OsStr::new("/jobs/a")).unwrap();
        assert_ne!(name(OsStr::new("/jobs/a")), name(OsStr::new("/jobs/b")));
        // The kernel has the file in a real cgroup; here it is made first.
        fs::write(cg.path.join("cgroup.procs"), "").unwrap();
        // A command with a cleared environment, which only the cgroup lists.
        let mut command = crate::testing::command("sleep");
        command.arg("300").process_group(0);
        cg.enter(&mut command);
        let mut child = command.spawn().unwrap();
        // A plain file keeps what the command wrote: the `0` it wrote for
        // itself, where the kernel would list its pid.
        let until = Instant::now() + Duration::from_secs(10);
        while cg.members() != vec![0] && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(cg.members(), vec![0], "the command never entered");
        fs::write(cg.path.join("cgroup.procs"), child.id().to_string()).unwrap();
        // The fake cgroup keeps its list, so only the real kill is shown:
        // the child dies, and the list is what is left.
        let left = cg.kill(Duration::from_millis(300));
        assert_eq!(left, vec![child.id() as i32]);
        // The kill reaped it, as it does a child it adopted: nothing is left.
        let _ = child.wait();
        // SAFETY: kill takes plain integers; signal 0 only asks.
        assert_ne!(unsafe { libc::kill(child.id() as i32, 0) }, 0, "not killed");
        fs::remove_dir_all(&root).unwrap();
    }

    /// A check that made cgroups of its own: its end removes those too.
    /// Plain empty directories stand in, which `remove_dir` refuses while
    /// they hold another, as the kernel does a cgroup with a child.
    #[test]
    fn a_kill_removes_the_cgroups_made_inside_its_own() {
        let root = crate::testing::temp_path("yard-cg-nested");
        fs::create_dir_all(&root).unwrap();
        let cg = CheckCgroup::make_under(&root, OsStr::new("/jobs/a")).unwrap();
        fs::create_dir_all(cg.path.join("inner").join("innermost")).unwrap();
        let left = cg.kill(Duration::from_millis(300));
        let stayed = cg.path.exists();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(left, Vec::<i32>::new());
        assert!(!stayed, "the check's cgroup and those inside it stayed");
    }

    /// A process only a cgroup two levels down lists is killed, and returned
    /// while it stays listed; the cgroups that stay with it are named.
    #[test]
    fn a_kill_ends_and_returns_what_only_a_nested_cgroup_lists() {
        let root = crate::testing::temp_path("yard-cg-nested-pid");
        fs::create_dir_all(&root).unwrap();
        let cg = CheckCgroup::make_under(&root, OsStr::new("/jobs/a")).unwrap();
        let innermost = cg.path.join("inner").join("innermost");
        fs::create_dir_all(&innermost).unwrap();
        let mut child = crate::testing::command("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        // A plain file keeps its list, as a process that will not end does.
        fs::write(innermost.join("cgroup.procs"), pid.to_string()).unwrap();
        let left = cg.kill(Duration::from_millis(300));
        // SAFETY: kill takes plain integers; signal 0 only asks.
        let killed = unsafe { libc::kill(pid, 0) } != 0;
        let _ = child.kill();
        let _ = child.wait();
        let note = cg.kept_note().unwrap_or_default();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(left, vec![pid]);
        assert!(killed, "not killed");
        assert!(note.contains(innermost.to_str().unwrap()), "{note}");
        assert_eq!(cg.kept_note(), None);
    }

    /// A cgroup the check took the permissions from is still walked: what
    /// the one below it lists is killed and counted, and it is named.
    #[test]
    fn a_kill_sees_into_a_nested_cgroup_made_unreadable() {
        let root = crate::testing::temp_path("yard-cg-unreadable");
        fs::create_dir_all(&root).unwrap();
        let cg = CheckCgroup::make_under(&root, OsStr::new("/jobs/a")).unwrap();
        let inner = cg.path.join("inner");
        let innermost = inner.join("innermost");
        fs::create_dir_all(&innermost).unwrap();
        let mut child = crate::testing::command("sleep")
            .arg("300")
            .process_group(0)
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        fs::write(innermost.join("cgroup.procs"), pid.to_string()).unwrap();
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o000)).unwrap();
        let left = cg.kill(Duration::from_millis(300));
        let note = cg.kept_note().unwrap_or_default();
        let _ = child.kill();
        let _ = child.wait();
        open_up(&inner);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(left, vec![pid]);
        assert!(note.contains(innermost.to_str().unwrap()), "{note}");
    }
}
