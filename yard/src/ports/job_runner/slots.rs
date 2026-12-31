//! A build slot's directories (repos.md section 3): its checkout, the repo's
//! cache and the slot's own directory in it, and the `check_env`
//! placeholders that name them.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The placeholders a `check_env` value may hold.
pub(crate) const PLACEHOLDERS: [&str; 3] = ["{slot}", "{cache}", "{slot_dir}"];

/// Where a build in slot `slot` of a repo runs and keeps its output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SlotPaths {
    pub(crate) slot: u32,
    /// `<worktrees>/.slots/<owner>/<name>/<slot>`: the conductor's check
    /// runs here.
    pub(crate) checkout: PathBuf,
    /// `<worktrees>/.cache/<owner>/<name>`: `{cache}`, shared by the
    /// repo's slots on the host.
    pub(crate) cache: PathBuf,
    /// `{cache}/slot-<slot>`: `{slot_dir}`, the slot's own directory.
    pub(crate) slot_dir: PathBuf,
}

/// A process that made a slot directory keeps it from the sweeps for as long
/// as it holds these paths and lives.
impl Drop for SlotPaths {
    fn drop(&mut self) {
        if user_of(&self.slot_dir).is_some_and(|(pid, _)| pid == std::process::id()) {
            let _ = fs::remove_file(running_file(&self.slot_dir));
        }
    }
}

/// The repo a lane worktree at `<worktrees>/<owner>/<name>/<ticket>` belongs
/// to, as `<owner>/<name>`.
pub(crate) fn repo_of(worktrees: &Path, lane: &Path) -> Option<PathBuf> {
    let relative = lane.strip_prefix(worktrees).ok()?.parent()?;
    (relative.components().count() == 2).then(|| relative.to_path_buf())
}

/// The repo `repo`'s cache on a host whose worktrees are under `worktrees`.
pub(crate) fn cache_of(worktrees: &Path, repo: &Path) -> PathBuf {
    worktrees.join(".cache").join(repo)
}

impl SlotPaths {
    /// The paths of slot `slot` for the repo `repo` (`<owner>/<name>`).
    pub(crate) fn new(worktrees: &Path, repo: &Path, slot: u32) -> SlotPaths {
        let cache = cache_of(worktrees, repo);
        SlotPaths {
            slot,
            checkout: worktrees.join(".slots").join(repo).join(slot.to_string()),
            slot_dir: current_dir(&cache, slot),
            cache,
        }
    }

    /// The paths of test slot `slot` for the repo `repo`: a checkout of its
    /// own, `<worktrees>/.slots/<owner>/<name>/test-<slot>`, kept and reset
    /// for each check's tests like a build slot's, and `{slot_dir}`
    /// `{cache}/test-<slot>` (ci-throughput.md section 5). A test slot
    /// builds nothing, so no size cap or copy-back guards it.
    pub(crate) fn test(worktrees: &Path, repo: &Path, slot: u32) -> SlotPaths {
        let cache = cache_of(worktrees, repo);
        let name = format!("test-{slot}");
        SlotPaths {
            slot,
            checkout: worktrees.join(".slots").join(repo).join(&name),
            slot_dir: cache.join(&name),
            cache,
        }
    }

    /// Make `{cache}` and `{slot_dir}`, first removing a `{slot_dir}` whose
    /// size is over `cap_gb`, so the build that follows starts cold in an
    /// empty one. Returns whether it was removed.
    /// A command the slot's last holder left running, past its deadline, has
    /// its directory set aside first, and `slot_dir` then names a new path
    /// (D-848-1). Waits for a guard that is copying its build back.
    pub(crate) fn make(&mut self, cap_gb: Option<u64>) -> io::Result<bool> {
        self.make_waiting(cap_gb, MAKE_LOCK_WAIT)
    }

    /// Name `pid`, a process that goes on to build in the made directory, as
    /// the one keeping it, in place of this process.
    pub(crate) fn hand_to(&self, pid: u32) -> io::Result<()> {
        write_user(&self.slot_dir, pid)
    }

    /// [`SlotPaths::make`], waiting at most `wait` for the slot's lock.
    fn make_waiting(&mut self, cap_gb: Option<u64>, wait: std::time::Duration) -> io::Result<bool> {
        let Some(_lock) = lock_slot(&self.cache, self.slot, wait)? else {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "the slot's previous guard is still copying its build back",
            ));
        };
        expire_locked(&self.cache, self.slot, None, false, false)?;
        self.slot_dir = current_dir(&self.cache, self.slot);
        let over = match cap_gb {
            Some(cap) if self.slot_dir.exists() => dir_size(&self.slot_dir) > cap * GB,
            _ => false,
        };
        if over {
            fs::remove_dir_all(&self.slot_dir)?;
        }
        fs::create_dir_all(&self.slot_dir)?;
        // Until the build's guard names its group, the directory is this
        // build's: an expiry of an earlier holder that arrives late finds
        // a marker that is not its own and leaves the directory alone.
        fs::write(group_file(&self.slot_dir), format!("0 - {}", now_ms()))?;
        // Written under the slot's lock, which a sweep removes under.
        write_user(&self.slot_dir, std::process::id())?;
        note_use(&self.slot_dir);
        Ok(over)
    }
}

/// How long a build waits for the slot's previous guard to finish copying
/// back before it fails.
const MAKE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// How long yardd waits for a guard that is copying back, when it expires
/// the guard's hold: past that the hold is kept until the next tick.
pub(crate) const EXPIRE_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// `<worktrees>/.slot-state/<owner>/<name>/slot-<n>.gen`: how many times slot
/// `slot`'s directory has been set aside, so the build after a set-aside runs
/// at a new path. It is the host's own state, beside `.guards`, not part of
/// `{cache}`: `yard cache clear` removes the cache and leaves the count, so a
/// survivor that reopens an old pathname never meets a later build (D-848-5).
fn generation_file(cache: &Path, slot: u32) -> PathBuf {
    let name = format!("slot-{slot}.gen");
    let repo = cache.file_name().zip(cache.parent());
    let root = repo
        .and_then(|(_, owner)| owner.file_name().zip(owner.parent()))
        .filter(|(_, caches)| caches.file_name().is_some_and(|dir| dir == ".cache"))
        .and_then(|(owner, caches)| Some((owner, caches.parent()?)));
    match (repo, root) {
        (Some((repo, _)), Some((owner, worktrees))) => worktrees
            .join(".slot-state")
            .join(owner)
            .join(repo)
            .join(name),
        // A cache that is not under a worktrees root: beside it.
        _ => beside(cache, ".state").join(name),
    }
}

/// The directory slot `slot` builds in now: `slot-<n>`, then `slot-<n>.g<k>`
/// after its `k`th set-aside, so a survivor of an earlier build, which
/// still holds that build's pathnames, never meets the next build's files.
fn current_dir(cache: &Path, slot: u32) -> PathBuf {
    match generation(cache, slot) {
        0 => cache.join(format!("slot-{slot}")),
        k => cache.join(format!("slot-{slot}.g{k}")),
    }
}

fn generation(cache: &Path, slot: u32) -> u32 {
    fs::read_to_string(generation_file(cache, slot))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// The slot's lock: held by a guard while it copies its build back, and by
/// whoever expires or remakes the slot, so the two never overlap.
pub struct SlotLock {
    _file: fs::File,
    /// The lock file, once its holder named itself in it.
    noted: Option<PathBuf>,
}

impl SlotLock {
    /// Name this process in the lock file, with its start identity: a copy-back
    /// that runs past its hold's deadline is stopped by it (D-848-5). A holder
    /// that could not name itself must not copy back: expiry cannot stop it,
    /// and at the deadline sets the directory aside under it.
    pub(crate) fn note_holder(&mut self, cache: &Path, slot: u32) -> io::Result<()> {
        let path = lock_path(cache, slot);
        write_holder(&path, std::process::id())?;
        self.noted = Some(path);
        Ok(())
    }
}

impl Drop for SlotLock {
    fn drop(&mut self) {
        if let Some(path) = &self.noted {
            let _ = fs::write(path, "");
        }
    }
}

fn lock_path(cache: &Path, slot: u32) -> PathBuf {
    cache.join(format!("slot-{slot}.lock"))
}

/// Write `<pid> <identity>` into the lock file at `path`.
fn write_holder(path: &Path, pid: u32) -> io::Result<()> {
    let identity = libc::pid_t::try_from(pid)
        .ok()
        .and_then(process_identity)
        .ok_or_else(|| io::Error::other("the holder's start time cannot be read"))?;
    fs::write(path, format!("{pid} {identity}"))
}

/// Take slot `slot`'s lock, waiting up to `wait`; `None` when another holds it
/// that long.
pub fn lock_slot(
    cache: &Path,
    slot: u32,
    wait: std::time::Duration,
) -> io::Result<Option<SlotLock>> {
    use std::os::fd::AsRawFd;
    fs::create_dir_all(cache)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path(cache, slot))?;
    let until = std::time::Instant::now() + wait;
    loop {
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Some(SlotLock {
                _file: file,
                noted: None,
            }));
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::WouldBlock {
            return Err(error);
        }
        if std::time::Instant::now() >= until {
            return Ok(None);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// SIGKILL the guard that holds slot `slot`'s lock while it copies back, the
/// holder the lock file names, once its start time says it is that process:
/// its process group when it leads one (a guard does), else the process. Whether
/// anything was signalled. `theirs` is asked after the note is read and just
/// before the signal: whether the slot still belongs to the command being
/// expired, since a later build's guard names itself the same way.
fn stop_copying_guard(cache: &Path, slot: u32, theirs: impl Fn() -> bool) -> bool {
    let Ok(text) = fs::read_to_string(lock_path(cache, slot)) else {
        return false;
    };
    let mut words = text.split_whitespace();
    let (Some(pid), Some(recorded)) = (
        words.next().and_then(|pid| pid.parse::<libc::pid_t>().ok()),
        words.next(),
    ) else {
        return false;
    };
    if pid <= 1 || process_identity(pid).as_deref() != Some(recorded) || !theirs() {
        return false;
    }
    // SAFETY: getpgid and kill take plain integers; the pid's start time was
    // checked above, and a group is signalled only when this pid leads it.
    let target = unsafe {
        match libc::getpgid(pid) == pid {
            true => -pid,
            false => pid,
        }
    };
    // SAFETY: as above.
    unsafe { libc::kill(target, libc::SIGKILL) };
    for _ in 0..20 {
        if !alive(target) || process_identity(pid).is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    true
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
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
/// `slot_dir`, and when the command started: a group id read back later
/// names this command only while its leader is no younger than that.
pub(crate) fn mark_group(slot_dir: &Path, group: u32, job: &str) -> io::Result<()> {
    let leader = process_identity(group.try_into().unwrap_or(0))
        .map_or(String::new(), |identity| format!(" {identity}"));
    fs::write(
        group_file(slot_dir),
        format!("{group} {job} {}{leader}", now_ms()),
    )
}

/// The identity of the group leader that [`mark_group`] recorded in
/// `slot_dir`'s group file, when it could be read then.
fn read_identity(slot_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(group_file(slot_dir)).ok()?;
    text.split_whitespace().nth(3).map(str::to_string)
}

/// What a group file says: the group, its job, and when the command started.
/// A group of 0 names no command: the slot was made, nothing runs in it yet.
fn read_marker(slot_dir: &Path) -> Option<(u32, String, Option<i64>)> {
    let text = fs::read_to_string(group_file(slot_dir)).ok()?;
    let mut words = text.split_whitespace();
    let group = words.next()?.parse().ok()?;
    let job = words.next().unwrap_or("-").to_string();
    Some((group, job, words.next().and_then(|ms| ms.parse().ok())))
}

/// Whether `slot_dir`'s group file names `group` as the group of `job`'s
/// command.
pub(crate) fn marked_by(slot_dir: &Path, group: u32, job: &str) -> bool {
    read_marker(slot_dir)
        .is_some_and(|(marked, marked_job, _)| marked == group && marked_job == job)
}

/// Remove `slot_dir`'s group file, when it still names `group`: a later
/// build's is left alone.
pub(crate) fn unmark_group(slot_dir: &Path, group: u32) {
    note_use(slot_dir);
    if read_marker(slot_dir).is_some_and(|(marked, ..)| marked == group) {
        let _ = fs::remove_file(group_file(slot_dir));
    }
}

/// What expiring a slot's command left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Expired {
    /// The pids of its process group still alive after a kill.
    pub(crate) survivors: Vec<i64>,
    /// Where its build directory was set aside, when a survivor may still
    /// write to it.
    pub(crate) set_aside: Option<PathBuf>,
    /// The slot's guard was copying its build back and kept the slot's
    /// lock: nothing was touched, and the hold is expired at a later tick.
    #[serde(default)]
    pub(crate) busy: bool,
}

/// The command a persisted hold names: its process group (none when the hold
/// never recorded one), its job, and when it started.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held<'a> {
    pub(crate) group: Option<u32>,
    pub(crate) job: &'a str,
    pub(crate) started_ms: Option<i64>,
}

/// A token naming when process `pid` started, which no later process of the
/// same pid shares: the start time in clock ticks since boot from
/// `/proc/<pid>/stat` (field 22) on Linux, else `ps`'s `lstart`, with its
/// blanks as `_`. `None` when there is no such process (a zombie is one).
pub(crate) fn process_identity(pid: libc::pid_t) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        // The command name, in parentheses, may hold blanks: count after it.
        let after = stat.rsplit_once(')')?.1;
        return after
            .split_whitespace()
            .nth(19)
            .map(|ticks| format!("t{ticks}"));
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let words: Vec<&str> = text.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join("_"))
}

/// Whether process group `group` is the command whose leader's identity was
/// recorded as `identity` and still runs: the group has a member and its
/// leader is there with that very start time. A leader that is gone, or
/// started at another time, means the original command is gone and the id
/// belongs to something else (D-848-4). With no identity recorded (a group
/// file of an earlier release, or a hold that never had one) nothing tells
/// the command from a later process of that id: it is taken as gone, and no
/// signal is sent.
fn is_the_command(group: libc::pid_t, identity: Option<&str>) -> bool {
    if group <= 1 || !alive(-group) {
        return false;
    }
    match (identity, process_identity(group)) {
        (Some(recorded), Some(now)) => now == recorded,
        _ => false,
    }
}

/// Expire the command that last built in slot `slot` of the cache `cache`: the
/// group `held`, the one the persisted hold names, else the group its group
/// file names (a slot's next build passes no `held`, and does not kill: a group
/// id read from a stale file may since name another group). With `kill`, the
/// group is sent SIGKILL first, once its leader's start time says it is still
/// the command that started. A holder whose slot a later build has taken
/// (its group file names another command) is killed but its directory, which
/// belongs to the later build, is left alone.
///
/// When a process of the group is left, the directory is renamed beside
/// itself as `slot-<n>.expired-<job>-<group>`, and the slot's next build
/// runs at a new path (`slot-<n>.g<k>`), so a survivor that opens the old
/// pathname again never meets it; [`sweep_set_aside`] removes the set-aside
/// directory once the group is gone (D-848-1).
///
/// The group file stays until the group is gone or the directory is set
/// aside; when the rename fails with a survivor alive it is written if it was
/// not there, and the error returned, so the slot's next build, which
/// retries the rename, never starts in a directory a survivor writes to.
///
/// A guard that is copying back holds the slot's lock; the copy ends at the
/// hold's deadline (D-848-5). Expiry does not wait for it: it stops that guard,
/// its process group with it, once the lock file's note and its start time say
/// who it is, and the directory is then set aside whether or not a command
/// survived, because the copy was cut short. A lock whose holder is not a
/// guard that named itself is waited for up to `wait`. When it does not come
/// free, with `kill` (at the deadline) the slot is expired without the lock:
/// the holder cannot be told or stopped, so the directory is set aside under
/// it, as for a cut copy-back, and the slot freed (D-848-5 (1)); without
/// `kill`, `busy` is set and nothing is touched.
pub(crate) fn expire_slot(
    cache: &Path,
    slot: u32,
    held: Option<Held<'_>>,
    kill: bool,
    wait: std::time::Duration,
) -> io::Result<Expired> {
    let mut cut = false;
    // The guard to stop is this hold's own: a later build's group marker, or
    // none, means the slot is no longer the hold's and nothing is signalled
    // (D-848-8). The marker is read after the lock note, which a build writes
    // after its marker.
    let theirs = || {
        held.is_none_or(|held| {
            read_marker(&current_dir(cache, slot))
                .is_some_and(|(group, job, _)| held.group == Some(group) && job == held.job)
        })
    };
    let lock = match lock_slot(cache, slot, std::time::Duration::ZERO)? {
        Some(lock) => Some(lock),
        None if kill && stop_copying_guard(cache, slot, theirs) => {
            cut = true;
            lock_slot(cache, slot, wait)?
        }
        None => match lock_slot(cache, slot, wait)? {
            Some(lock) => Some(lock),
            // The deadline holds even against a holder that never named
            // itself: its copy, if it is one, is cut by the set-aside.
            None if kill => {
                cut = true;
                // The hung holder keeps its flock on the old file: unlink it,
                // so the slot's next build locks a new one instead of waiting
                // on a holder that never ends.
                let _ = fs::remove_file(lock_path(cache, slot));
                lock_slot(cache, slot, std::time::Duration::ZERO)?
            }
            None => {
                return Ok(Expired {
                    survivors: Vec::new(),
                    set_aside: None,
                    busy: true,
                });
            }
        },
    };
    let _lock = lock;
    expire_locked(cache, slot, held, kill, cut)
}

fn expire_locked(
    cache: &Path,
    slot: u32,
    held: Option<Held<'_>>,
    kill: bool,
    cut: bool,
) -> io::Result<Expired> {
    let slot_dir = current_dir(cache, slot);
    let file = group_file(&slot_dir);
    let marker = read_marker(&slot_dir);
    let mut left = Expired {
        survivors: Vec::new(),
        set_aside: None,
        busy: false,
    };
    // A hold with no group recorded owns no marker: slot runs of one job
    // share its name, so a marker naming the job may be a later run's, which
    // is left alone (D-848-8).
    if held.is_some_and(|held| held.group.is_none()) {
        return Ok(left);
    }
    // Whose command, and whether the directory is that command's.
    let (group, job, started_ms, own_dir) = match (held, &marker) {
        (Some(held), Some((marked, marked_job, _)))
            if Some(*marked) != held.group || marked_job != held.job =>
        {
            (
                held.group.unwrap_or(0),
                held.job.to_string(),
                held.started_ms,
                false,
            )
        }
        (Some(held), marker) => {
            let started = marker
                .as_ref()
                .and_then(|(_, _, started)| *started)
                .or(held.started_ms);
            (held.group.unwrap_or(0), held.job.to_string(), started, true)
        }
        (None, Some((marked, marked_job, started))) if *marked > 1 => {
            (*marked, marked_job.clone(), *started, true)
        }
        // A copy-back that was cut short names no command, and its directory
        // is set aside all the same.
        (None, _) if cut => (0, "-".to_string(), None, true),
        (None, _) => {
            let _ = fs::remove_file(&file);
            return Ok(left);
        }
    };
    let forget = || {
        if own_dir {
            let _ = fs::remove_file(&file);
        }
    };
    let Ok(group) = libc::pid_t::try_from(group) else {
        forget();
        return Ok(left);
    };
    // The identity the group file recorded, when it is this command's.
    let identity = marker
        .as_ref()
        .filter(|(marked, marked_job, _)| {
            libc::pid_t::try_from(*marked) == Ok(group) && *marked_job == job
        })
        .and_then(|_| read_identity(&slot_dir));
    let command = is_the_command(group, identity.as_deref());
    // A group with a member and no identity recorded may be the command or
    // another process of that id: never signalled, and its directory is set
    // aside, so no later build runs beside it (D-848-5).
    let unnamed = own_dir && identity.is_none() && group > 1 && alive(-group);
    if !command && !unnamed && !cut {
        forget();
        return Ok(left);
    }
    if kill && command {
        // SAFETY: SIGKILL to the process group yard started for the command,
        // its leader's start time checked above.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        for _ in 0..20 {
            if !alive(-group) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    if group > 1 && alive(-group) {
        left.survivors = group_pids(group);
    }
    if left.survivors.is_empty() && !cut {
        forget();
        return Ok(left);
    }
    if !own_dir {
        // A later build's directory: the holder's own was set aside when
        // that build was made.
        left.set_aside = set_aside_of(cache, &job, group);
        return Ok(left);
    }
    let aside = beside(&slot_dir, &format!(".expired-{job}-{group}"));
    let moved = slot_dir.is_dir();
    if moved && let Err(error) = fs::rename(&slot_dir, &aside) {
        if marker.is_none() {
            let started = started_ms.map_or(String::new(), |ms| format!(" {ms}"));
            let _ = fs::write(&file, format!("{group} {job}{started}"));
        }
        return Err(error);
    }
    if let Err(error) = bump_generation(cache, slot) {
        if moved {
            let _ = fs::rename(&aside, &slot_dir);
        }
        return Err(error);
    }
    let _ = fs::remove_file(&file);
    left.set_aside = (moved && aside.is_dir()).then_some(aside);
    Ok(left)
}

/// Move slot `slot` on to its next directory.
fn bump_generation(cache: &Path, slot: u32) -> io::Result<()> {
    let next = generation(cache, slot) + 1;
    let file = generation_file(cache, slot);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = beside(&file, ".new");
    fs::write(&temp, next.to_string())?;
    fs::rename(temp, file)
}

/// The set-aside directory of `job`'s command `group` under `cache`.
fn set_aside_of(cache: &Path, job: &str, group: libc::pid_t) -> Option<PathBuf> {
    let tail = format!(".expired-{job}-{group}");
    fs::read_dir(cache)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().ends_with(&tail))
        })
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

/// How long after its last build a slot directory is removed.
const UNUSED_AFTER: std::time::Duration = std::time::Duration::from_secs(3 * 24 * 60 * 60);

/// `<slot_dir>.running`: the pid and [`process_identity`] of the process
/// using the slot directory, from the moment it is made. It is the host's own
/// record, so a sweep needs no hold list newer than the one it was sent.
fn running_file(slot_dir: &Path) -> PathBuf {
    beside(slot_dir, ".running")
}

/// Record `pid` as the process using `slot_dir`; one already gone is not.
/// The record is replaced by rename: a sweep reading it meanwhile, under a
/// lock the writer may not hold, sees the old user or the new one.
fn write_user(slot_dir: &Path, pid: u32) -> io::Result<()> {
    let Some(identity) = libc::pid_t::try_from(pid).ok().and_then(process_identity) else {
        return Ok(());
    };
    let file = running_file(slot_dir);
    let temp = beside(&file, &format!(".new-{pid}"));
    fs::write(&temp, format!("{pid} {identity}"))?;
    fs::rename(temp, file)
}

fn user_of(slot_dir: &Path) -> Option<(u32, String)> {
    let text = fs::read_to_string(running_file(slot_dir)).ok()?;
    let (pid, identity) = text.split_once(' ')?;
    Some((pid.parse().ok()?, identity.to_string()))
}

/// Whether the process recorded as using `slot_dir` still runs.
fn in_use(slot_dir: &Path) -> bool {
    user_of(slot_dir).is_some_and(|(pid, identity)| {
        libc::pid_t::try_from(pid).ok().and_then(process_identity) == Some(identity)
    })
}

/// `<slot_dir>.used`: rewritten when a build starts and ends in the slot
/// directory, whose own modification time a build's deeper writes leave alone.
fn note_use(slot_dir: &Path) {
    let file = beside(slot_dir, ".used");
    if let Err(error) = fs::write(&file, now_ms().to_string()) {
        eprintln!("yard: noting the use of {}: {error}", slot_dir.display());
    }
}

/// How long since a build last used `slot_dir`: since the newest of the
/// directory's, its use note's and its group file's modification times.
fn unused_for(slot_dir: &Path) -> std::time::Duration {
    [
        slot_dir.to_path_buf(),
        beside(slot_dir, ".used"),
        group_file(slot_dir),
    ]
    .iter()
    .filter_map(|path| fs::metadata(path).and_then(|meta| meta.modified()).ok())
    .filter_map(|at| at.elapsed().ok())
    .min()
    .unwrap_or_default()
}

/// Each directory under each repo's cache in `worktrees`, with its repo as
/// `<owner>/<name>` and its file name.
fn cache_dirs(worktrees: &Path) -> Vec<(PathBuf, String, String)> {
    let read = |path: &Path| -> Vec<PathBuf> {
        fs::read_dir(path)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default()
    };
    let name = |path: &Path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    let mut dirs = Vec::new();
    for owner in read(&worktrees.join(".cache")) {
        for repo in read(&owner) {
            let repo_name = format!("{}/{}", name(&owner), name(&repo));
            for dir in read(&repo).into_iter().filter(|dir| dir.is_dir()) {
                let dir_name = name(&dir);
                dirs.push((dir, repo_name.clone(), dir_name));
            }
        }
    }
    dirs
}

/// The slot of a build directory named `slot-<n>` or `slot-<n>.g<k>`; `None`
/// for any other name, a set-aside directory's and a test slot's included.
fn slot_of(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("slot-")?;
    let (slot, generation) = match rest.split_once(".g") {
        Some((slot, generation)) => (slot, Some(generation)),
        None => (rest, None),
    };
    generation
        .is_none_or(|k| k.parse::<u32>().is_ok())
        .then(|| slot.parse().ok())?
}

/// Remove slot `slot`'s directory `dir` if, under the slot's lock, no process
/// is using it, no command its group file names is running and `unwanted` still says so. A slot whose
/// lock is taken is left. Whether it was removed.
fn remove_idle(dir: &Path, slot: u32, unwanted: impl FnOnce() -> bool) -> bool {
    let Some(cache) = dir.parent() else {
        return false;
    };
    let aside = beside(dir, ".expired-unused-0");
    {
        let Ok(Some(_lock)) = lock_slot(cache, slot, std::time::Duration::ZERO) else {
            return false;
        };
        let running = read_marker(dir).is_some_and(|(group, ..)| {
            libc::pid_t::try_from(group).is_ok_and(|group| group > 1 && alive(-group))
        });
        // Renamed under the lock and deleted outside it, so a build taking
        // the slot does not wait for the delete. An interrupted delete is
        // finished by the next set-aside sweep.
        if in_use(dir) || running || !unwanted() || fs::rename(dir, &aside).is_err() {
            return false;
        }
        let _ = fs::remove_file(group_file(dir));
        let _ = fs::remove_file(beside(dir, ".used"));
        let _ = fs::remove_file(running_file(dir));
    }
    fs::remove_dir_all(&aside)
        .inspect_err(|error| eprintln!("yard: removing {}: {error}", aside.display()))
        .is_ok()
}

/// Remove, under the caches in `worktrees`, each set-aside slot directory
/// whose process group is gone and each slot directory no build has used for
/// [`UNUSED_AFTER`]; the directories removed.
pub(crate) fn sweep_set_aside(worktrees: &Path) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for (dir, _, name) in cache_dirs(worktrees) {
        let gone = if name.starts_with("slot-") && name.contains(".expired-") {
            let group = name
                .rsplit_once('-')
                .and_then(|(_, group)| group.parse::<libc::pid_t>().ok());
            group.is_none_or(|group| group <= 1 || !alive(-group))
                && fs::remove_dir_all(&dir).is_ok()
        } else {
            slot_of(&name).is_some_and(|slot| {
                unused_for(&dir) > UNUSED_AFTER
                    && remove_idle(&dir, slot, || unused_for(&dir) > UNUSED_AFTER)
            })
        };
        if gone {
            removed.push(dir);
        }
    }
    removed
}

/// Remove each slot directory under the caches in `worktrees` that is over its
/// repo's cap in `caps` (GB, by `<owner>/<name>`) and whose slot no build
/// holds, as `held` says when asked under the slot's lock; the directories
/// removed.
pub(crate) fn sweep_over_cap(
    worktrees: &Path,
    caps: &BTreeMap<String, u64>,
    held: &dyn Fn(&str, u32) -> bool,
) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    for (dir, repo, name) in cache_dirs(worktrees) {
        let (Some(slot), Some(cap)) = (slot_of(&name), caps.get(&repo)) else {
            continue;
        };
        if !held(&repo, slot)
            && dir_size(&dir) > cap.saturating_mul(GB)
            && remove_idle(&dir, slot, || !held(&repo, slot))
        {
            removed.push(dir);
        }
    }
    removed
}

/// One slot directory under a repo's cache and its size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SlotDirSize {
    /// `<owner>/<name>`.
    pub(crate) repo: String,
    /// The directory's name: `slot-<n>`.
    pub(crate) dir: String,
    pub(crate) gb: f64,
}

/// Each slot directory under the caches in `worktrees`.
pub(crate) fn slot_dirs(worktrees: &Path) -> Vec<SlotDirSize> {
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
pub(crate) fn clear_cache(worktrees: &Path, repo: &Path) -> io::Result<bool> {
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
/// command's process group too once it runs, with its leader's identity
/// ([`process_identity`]) so a pid that is later someone else's is not taken
/// for the command.
pub(crate) fn mark_guard(worktrees: &Path, key: &str, pids: &[u32]) -> io::Result<()> {
    write_guard(worktrees, key, pids, false)
}

/// [`mark_guard`] for a guard that has begun to copy its build back: it
/// keeps the hold while it lives, though its command's group is empty.
pub(crate) fn mark_guard_copying(worktrees: &Path, key: &str, pids: &[u32]) -> io::Result<()> {
    write_guard(worktrees, key, pids, true)
}

fn write_guard(worktrees: &Path, key: &str, pids: &[u32], copying: bool) -> io::Result<()> {
    let dir = guards_dir(worktrees);
    fs::create_dir_all(&dir)?;
    // A pid with the start time of the process that held it then.
    let named = |pid: &u32| {
        let identity = process_identity(libc::pid_t::try_from(*pid).unwrap_or(0))
            .map_or(String::new(), |identity| format!(" {identity}"));
        format!("{pid}{identity}")
    };
    let mut lines: Vec<String> = pids.iter().take(2).map(named).collect();
    if copying {
        lines.push("copy".to_string());
    }
    let temp = dir.join(format!(".{key}.{}", std::process::id()));
    fs::write(&temp, lines.join("\n"))?;
    fs::rename(temp, dir.join(key))
}

/// Remove the guard file of `key`, as its guard frees the slot.
pub(crate) fn unmark_guard(worktrees: &Path, key: &str) {
    let _ = fs::remove_file(guards_dir(worktrees).join(key));
}

/// Whether the build a guard file describes runs: before its command starts,
/// while its guard lives; after, while the command's group has a member and
/// its leader is the one recorded, or, once the guard has begun to copy the
/// build back, while the guard lives. A guard that is hung with its command
/// gone, outside a copy-back, does not keep the hold (D-848-4). A pid or group
/// with no start time recorded (a file of the previous release, or one whose
/// process could not be read) is never taken to be running: nothing tells it
/// from another process of that id (D-848-5).
fn guard_file_runs(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let guard = lines.next().and_then(pid_and_identity);
    let guard_alive = guard.is_some_and(|(pid, identity)| {
        pid > 0 && (alive(pid) || alive(-pid)) && is_started_as(pid, identity)
    });
    let copying = text.lines().any(|line| line.trim() == "copy");
    let Some(command) = lines.next().filter(|line| *line != "copy") else {
        return guard_alive;
    };
    // The leader must be there and the one that started the command: a group
    // id whose leader is gone names no command, whatever else runs under it.
    let command_runs = pid_and_identity(command).is_some_and(|(group, identity)| {
        group > 1 && alive(-group) && is_started_as(group, identity)
    });
    command_runs || (copying && guard_alive)
}

/// A guard file line: a pid and, when it was read, its start time.
fn pid_and_identity(line: &str) -> Option<(libc::pid_t, Option<&str>)> {
    let mut words = line.split_whitespace();
    Some((words.next()?.parse().ok()?, words.next()))
}

/// Whether process `pid` started as `recorded` says; false when none was.
fn is_started_as(pid: libc::pid_t, recorded: Option<&str>) -> bool {
    recorded.is_some_and(|recorded| process_identity(pid).as_deref() == Some(recorded))
}

/// Whether the guard file of `key` says its build runs; `None` when there is
/// none. A file that cannot be read is taken to run.
pub(crate) fn guard_state(worktrees: &Path, key: &str) -> Option<bool> {
    match fs::read_to_string(guards_dir(worktrees).join(key)) {
        Ok(text) => Some(guard_file_runs(&text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(true),
    }
}

/// The keys of the guards on this host still running: those of the guard
/// files under `worktrees` that [`guard_file_runs`] says run. A guard removes
/// its file once it has copied its build back, and one hung after its command
/// ended, outside a copy-back, is not named: the hold is not kept for it.
/// A file whose pids are all gone is left by a guard that was killed; it is
/// removed. A file that cannot be read is kept and its guard counted as
/// running: nothing says its pids are gone. An error is a guard directory
/// that cannot be listed: not the same as holding no guard, and the caller
/// reports the guards as unknown.
pub(crate) fn running_guards(worktrees: &Path) -> io::Result<Vec<String>> {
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
        match guard_file_runs(&text) {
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

/// The bytes of the files under `path`, symlinks not followed; 0 when it
/// cannot be read.
pub(crate) fn dir_size(path: &Path) -> u64 {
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
pub(crate) fn size_gb(path: &Path) -> f64 {
    (dir_size(path) as f64 / GB as f64 * 10.0).round() / 10.0
}

/// `check_env` with the placeholders filled for `slot`. With `None`, every
/// entry that uses one is left out: a build that keeps its output in the
/// lane's worktree (`job_build_dir = "worktree"`) only takes the slot.
pub(crate) fn fill_check_env(entries: &[String], slot: Option<&SlotPaths>) -> Vec<String> {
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

    /// A guard file counts while its command's group has the leader it
    /// recorded, or while the guard itself copies the build back (D-848-4):
    /// a live guard whose command is over does not.
    #[test]
    fn a_guard_file_is_running_while_its_command_or_its_copy_back_is() {
        let root = crate::testing::TempDir::new("slots", "guards");
        let mut command = spawn_group_on_pipe("exec cat > /dev/null");
        let group = command.id();
        let me = std::process::id();
        // Before its command starts, a guard alone counts.
        mark_guard(&root, "job.slot.1-1", &[me]).unwrap();
        // A pid past any real one stands for a guard that was killed.
        mark_guard(&root, "job.slot.1-2", &[999_999_999]).unwrap();
        // The command runs, whether or not its guard lives.
        mark_guard(&root, "job.slot.1-3", &[999_999_999, group]).unwrap();
        // The guard lives, hung, and the command's group is empty.
        mark_guard(&root, "job.slot.1-5", &[me, i32::MAX as u32]).unwrap();
        // The guard copies the build back: it keeps the hold.
        mark_guard_copying(&root, "job.slot.1-6", &[me, i32::MAX as u32]).unwrap();
        // The group lives but its leader is not the one recorded.
        fs::write(
            root.join(".guards/job.slot.1-7"),
            format!("{me}\n{group} WRONG"),
        )
        .unwrap();
        assert_eq!(
            running_guards(&root).unwrap(),
            ["job.slot.1-1", "job.slot.1-3", "job.slot.1-6"]
        );
        // A file that does not count is removed, as a freed guard's is.
        for gone in ["job.slot.1-2", "job.slot.1-5", "job.slot.1-7"] {
            assert!(!root.join(".guards").join(gone).exists(), "{gone}");
        }
        assert_eq!(guard_state(&root, "job.slot.1-3"), Some(true));
        assert_eq!(guard_state(&root, "job.slot.1-5"), None);
        unmark_guard(&root, "job.slot.1-1");
        assert_eq!(
            running_guards(&root).unwrap(),
            ["job.slot.1-3", "job.slot.1-6"]
        );

        // The command exits: its guard, still alive, no longer counts.
        drop(command.stdin.take());
        command.wait().unwrap();
        assert_eq!(running_guards(&root).unwrap(), ["job.slot.1-6"]);
    }

    /// A guard file of the earlier release names the command's group but no
    /// leader identity. It still needs the leader: a group whose leader is
    /// gone, with a member left, names no command, so the hold is not kept
    /// (D-848-4); a group with its leader is the command.
    #[test]
    fn a_guard_file_with_no_recorded_identity_still_needs_its_leader() {
        let root = crate::testing::TempDir::new("slots", "legacy-file");
        let me = std::process::id();
        // The leader starts a member that holds the pipe, exits and is reaped.
        let mut headless = spawn_group_on_pipe("exec 3<&0; cat <&3 >/dev/null & exit 0");
        let headless_group = headless.id();
        let headless_pipe = headless.stdin.take();
        headless.wait().unwrap();
        assert!(alive(-(headless_group as libc::pid_t)));
        let mut led = spawn_group_on_pipe("exec cat > /dev/null");
        let led_group = led.id();
        let guards = root.join(".guards");
        fs::create_dir_all(&guards).unwrap();
        fs::write(
            guards.join("job.slot.1-1"),
            format!("{me}\n{headless_group}"),
        )
        .unwrap();
        // The same two pids, in a file of the previous release, with a live
        // leader: no start time to compare, so not taken to run.
        fs::write(guards.join("job.slot.1-3"), format!("{me}\n{led_group}")).unwrap();
        mark_guard(&root, "job.slot.1-2", &[me, led_group]).unwrap();

        assert_eq!(guard_state(&root, "job.slot.1-1"), Some(false));
        assert_eq!(guard_state(&root, "job.slot.1-2"), Some(true));
        assert_eq!(guard_state(&root, "job.slot.1-3"), Some(false));
        assert_eq!(running_guards(&root).unwrap(), ["job.slot.1-2"]);
        drop(headless_pipe);
        drop(led.stdin.take());
        led.wait().unwrap();
        until("the member exits", || {
            !alive(-(headless_group as libc::pid_t))
        });
    }

    #[test]
    fn a_guard_file_that_cannot_be_read_counts_as_running_and_is_kept() {
        let root = crate::testing::TempDir::new("slots", "unreadable");
        mark_guard(&root, "job.slot.1-1", &[999_999_999]).unwrap();
        // A directory in a file's place: reading it fails, as a transient
        // read error does.
        fs::create_dir_all(root.join(".guards/job.slot.1-4")).unwrap();
        assert_eq!(running_guards(&root).unwrap(), ["job.slot.1-4"]);
        assert!(root.join(".guards/job.slot.1-4").exists());
    }

    #[test]
    fn a_guard_directory_that_cannot_be_listed_is_an_error_and_no_directory_is_none() {
        let root = crate::testing::TempDir::new("slots", "unlisted");
        assert_eq!(running_guards(&root).unwrap(), Vec::<String>::new());
        // `.guards` is a file: listing it fails for a reason other than
        // there being no guards.
        fs::write(root.join(".guards"), "").unwrap();
        assert!(running_guards(&root).is_err());
    }

    #[test]
    fn a_slot_directory_over_the_cap_is_removed_and_the_cache_kept() {
        let root = crate::testing::TempDir::new("slots", "cap");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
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
    fn the_sweep_removes_a_slot_directory_over_its_cap_and_keeps_one_under() {
        let root = crate::testing::TempDir::new("slots", "sweep-cap");
        let repo = Path::new("o/r");
        let dirs: Vec<PathBuf> = [(1, "over"), (2, "")]
            .map(|(slot, content)| {
                let dir = SlotPaths::new(&root, repo, slot).slot_dir.clone();
                fs::create_dir_all(&dir).unwrap();
                if !content.is_empty() {
                    fs::write(dir.join("artifact"), content).unwrap();
                }
                dir
            })
            .into();
        let caps = BTreeMap::from([("o/r".to_string(), 0)]);
        assert_eq!(
            sweep_over_cap(&root, &caps, &|_, _| false),
            [dirs[0].clone()]
        );
        assert!(!dirs[0].exists() && dirs[1].exists());
    }

    #[test]
    fn a_held_slot_directory_is_never_removed() {
        let root = crate::testing::TempDir::new("slots", "sweep-held");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        fs::create_dir_all(&paths.slot_dir).unwrap();
        fs::write(paths.slot_dir.join("artifact"), "over").unwrap();
        let old = std::time::SystemTime::now() - 2 * UNUSED_AFTER;
        let age = || {
            let times = fs::FileTimes::new().set_modified(old);
            fs::File::open(&paths.slot_dir)
                .unwrap()
                .set_times(times)
                .unwrap();
        };
        let caps = BTreeMap::from([("o/r".to_string(), 0)]);
        let kept = |held: bool| {
            age();
            assert!(sweep_over_cap(&root, &caps, &|_, _| held).is_empty());
            assert!(paths.slot_dir.exists());
        };
        // Held in yardd's ledger.
        kept(true);
        // Its guard is copying back: it has the slot's lock.
        let lock = lock_slot(&paths.cache, 1, std::time::Duration::ZERO)
            .unwrap()
            .unwrap();
        kept(false);
        assert!(sweep_set_aside(&root).is_empty());
        drop(lock);
        // Its command runs, as the group file says.
        // SAFETY: getpgrp takes nothing and only reads this process's group.
        let group = unsafe { libc::getpgrp() }.try_into().unwrap();
        mark_group(&paths.slot_dir, group, "1").unwrap();
        kept(false);
        assert!(sweep_set_aside(&root).is_empty());
        assert!(paths.slot_dir.exists());
    }

    /// Make `path`, if there, look last written `ago` ago.
    fn backdate(path: &Path, ago: std::time::Duration) {
        if let Ok(file) = fs::File::open(path) {
            let at = std::time::SystemTime::now() - ago;
            file.set_times(fs::FileTimes::new().set_modified(at))
                .unwrap();
        }
    }

    fn age(dir: &Path) {
        for path in [dir.to_path_buf(), beside(dir, ".used"), group_file(dir)] {
            backdate(&path, 2 * UNUSED_AFTER);
        }
    }

    /// From the making of its directory to the end of the process that made
    /// it, with no command group running: preparation and copy-back.
    #[test]
    fn a_directory_in_use_is_kept_by_both_sweeps_however_old() {
        let root = crate::testing::TempDir::new("slots", "sweep-in-use");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let dir = paths.slot_dir.clone();
        fs::write(dir.join("artifact"), "over").unwrap();
        // A hold made long ago, unknown to a worker's list of holds.
        fs::write(group_file(&dir), "0 - 0").unwrap();
        age(&dir);
        let caps = BTreeMap::from([("o/r".to_string(), 0)]);
        assert!(sweep_over_cap(&root, &caps, &|_, _| false).is_empty());
        assert!(sweep_set_aside(&root).is_empty());
        assert!(dir.exists());
        drop(paths);
        assert_eq!(sweep_over_cap(&root, &caps, &|_, _| false), [dir]);
    }

    #[test]
    fn handing_a_directory_on_never_leaves_its_record_half_written() {
        let root = crate::testing::TempDir::new("slots", "hand-over");
        let mut paths = SlotPaths::test(&root, Path::new("owner/repo"), 1);
        paths.make(None).unwrap();
        let record = running_file(&paths.slot_dir);
        let before = fs::read_to_string(&record).unwrap();
        // A sweep that opened the record just before the hand-over.
        let mut reader = fs::File::open(&record).unwrap();
        let mut next = crate::testing::command("sleep").arg("30").spawn().unwrap();

        paths.hand_to(next.id()).unwrap();
        let mut read = String::new();
        std::io::Read::read_to_string(&mut reader, &mut read).unwrap();
        next.kill().unwrap();
        next.wait().unwrap();

        assert_eq!(read, before);
    }

    #[test]
    fn a_build_that_starts_or_ends_keeps_its_directory_for_three_days() {
        let root = crate::testing::TempDir::new("slots", "sweep-used");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        let dir = paths.slot_dir.clone();
        fs::create_dir_all(&dir).unwrap();
        age(&dir);
        // Its start, on a directory last built in long ago.
        paths.make(None).unwrap();
        drop(paths);
        backdate(&dir, 2 * UNUSED_AFTER);
        backdate(&group_file(&dir), 2 * UNUSED_AFTER);
        assert!(sweep_set_aside(&root).is_empty());
        // Its end, after a build longer than three days.
        age(&dir);
        unmark_group(&dir, 1);
        backdate(&dir, 2 * UNUSED_AFTER);
        backdate(&group_file(&dir), 2 * UNUSED_AFTER);
        assert!(sweep_set_aside(&root).is_empty());
        assert!(dir.exists());
    }

    #[test]
    fn maintenance_removes_a_slot_cache_unused_for_three_days() {
        let root = crate::testing::TempDir::new("slots", "stale-cache");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        fs::create_dir_all(&paths.slot_dir).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(4 * 24 * 60 * 60);
        fs::File::open(&paths.slot_dir)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old))
            .unwrap();
        sweep_set_aside(&root);
        assert!(
            !paths.slot_dir.exists(),
            "unused slot cache survived maintenance"
        );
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

    /// A command in its own process group, running `script`.
    fn spawn_group(script: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        crate::testing::command("sh")
            .arg("-c")
            .arg(script)
            .process_group(0)
            .spawn()
            .unwrap()
    }

    /// [`spawn_group`] with its stdin a pipe the caller closes to release it.
    fn spawn_group_on_pipe(script: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        crate::testing::command("sh")
            .arg("-c")
            .arg(script)
            .stdin(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap()
    }

    /// Wait for `child` as its guard would, so a killed command leaves no
    /// zombie to count as a survivor.
    fn reaper(mut child: std::process::Child) -> std::thread::JoinHandle<std::process::ExitStatus> {
        std::thread::spawn(move || child.wait().unwrap())
    }

    fn stop(mut child: std::process::Child) {
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// Wait until `done` holds; fails after a generous bound.
    fn until(what: &str, done: impl Fn() -> bool) {
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !done() {
            assert!(std::time::Instant::now() < limit, "timed out: {what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    const SHORT: std::time::Duration = std::time::Duration::from_millis(100);

    fn aside_of(paths: &SlotPaths, dir: &str, group: u32) -> PathBuf {
        paths
            .cache
            .join(format!("{dir}.expired-t-1-build-1-{group}"))
    }

    /// A command left running in a slot past its hold's deadline (D-848-1):
    /// the slot's next build sets its directory aside and starts in a fresh
    /// one, and the set-aside directory goes once its group has exited.
    #[test]
    fn a_survivor_s_directory_is_set_aside_and_removed_once_it_exits() {
        let root = crate::testing::TempDir::new("slots", "set-aside");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let first = paths.slot_dir.clone();
        fs::write(first.join("old"), "built").unwrap();
        // The survivor is one process (`cat` replaces the shell) held on a
        // pipe the test owns: it lives until the pipe closes, then exits, and
        // the test waits on it, so no process is left in its group.
        let mut survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let group = survivor.id();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();

        paths.make(None).unwrap();
        assert_ne!(paths.slot_dir, first, "the next build reused the path");
        assert!(!paths.slot_dir.join("old").exists());
        let aside = aside_of(&paths, "slot-1", group);
        assert!(aside.join("old").exists());
        assert!(
            sweep_set_aside(&root).is_empty(),
            "removed while its group ran"
        );

        drop(survivor.stdin.take());
        survivor.wait().unwrap();
        assert_eq!(sweep_set_aside(&root), vec![aside.clone()]);
        assert!(!aside.exists());
        assert!(paths.slot_dir.is_dir());
        // The build after keeps the new path: it is warm, not set aside.
        let second = paths.slot_dir.clone();
        paths.make(None).unwrap();
        assert_eq!(paths.slot_dir, second);
        assert_eq!(SlotPaths::new(&root, Path::new("o/r"), 1).slot_dir, second);
    }

    /// A slot whose last command's group is gone keeps its directory: the
    /// next build starts warm.
    #[test]
    fn a_slot_whose_group_is_gone_keeps_its_directory() {
        let root = crate::testing::TempDir::new("slots", "group-gone");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        mark_group(&paths.slot_dir, i32::MAX as u32, "t-1-build-1").unwrap();
        let before = paths.slot_dir.clone();
        paths.make(None).unwrap();
        assert_eq!(paths.slot_dir, before);
        assert!(paths.slot_dir.join("old").exists());
        // The new build's directory is marked as made, naming no command.
        assert_eq!(read_marker(&paths.slot_dir).unwrap().0, 0);
    }

    /// A command nothing recorded the leader's start for (a hold carried from
    /// before the group file, a `job_build_dir = "worktree"` command, a
    /// marker of an earlier release, a leader that could not be read) cannot
    /// be told from a later process of its group id: an expiry signals
    /// nothing, and sets its directory aside, so no build starts beside
    /// whatever lives under that id (D-848-5).
    #[test]
    fn a_command_with_no_recorded_identity_is_set_aside_and_not_signalled_at_expiry() {
        let root = crate::testing::TempDir::new("slots", "hold-only");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::remove_file(group_file(&paths.slot_dir)).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let group = survivor.id();
        let held = Held {
            group: Some(group),
            job: "t-1-build-1",
            started_ms: Some(now_ms()),
        };

        // No marker at all.
        let left = expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        let aside = aside_of(&paths, "slot-1", group);
        assert_eq!(left.set_aside, Some(aside.clone()));
        assert!(left.survivors.contains(&i64::from(group)), "{left:?}");
        assert!(
            survivor.try_wait().unwrap().is_none(),
            "the group was killed"
        );
        assert!(alive(-(group as libc::pid_t)), "the group was signalled");
        assert!(aside.join("old").exists());
        assert!(!paths.slot_dir.exists());

        // A marker of an earlier release: group, job and start, no identity.
        paths.make(None).unwrap();
        assert!(
            paths.slot_dir.ends_with("slot-1.g1"),
            "{:?}",
            paths.slot_dir
        );
        fs::write(paths.slot_dir.join("old"), "built again").unwrap();
        fs::write(
            group_file(&paths.slot_dir),
            format!("{group} t-1-build-1 {}", now_ms()),
        )
        .unwrap();
        let left = expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        assert!(left.set_aside.is_some(), "{left:?}");
        assert!(
            survivor.try_wait().unwrap().is_none(),
            "the group was killed"
        );
        assert!(alive(-(group as libc::pid_t)), "the group was signalled");
        assert!(!paths.slot_dir.exists());
        drop(survivor.stdin.take());
        survivor.wait().unwrap();
    }

    /// A survivor a hold names, whose leader's identity the marker recorded
    /// when the command started, is set aside as before (D-848-1).
    #[test]
    fn a_survivor_whose_identity_was_recorded_is_set_aside_by_the_hold() {
        let root = crate::testing::TempDir::new("slots", "hold-identity");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let group = survivor.id();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();

        let held = Held {
            group: Some(group),
            job: "t-1-build-1",
            started_ms: Some(now_ms()),
        };
        let left = expire_slot(&paths.cache, 1, Some(held), false, SHORT).unwrap();
        let aside = aside_of(&paths, "slot-1", group);
        assert_eq!(left.set_aside, Some(aside.clone()));
        assert!(left.survivors.contains(&i64::from(group)));
        assert!(aside.join("old").exists());
        assert!(!paths.slot_dir.exists());
        assert_ne!(
            SlotPaths::new(&root, Path::new("o/r"), 1).slot_dir,
            paths.slot_dir
        );
        stop(survivor);
    }

    /// A rename that fails leaves the group file, and the slot's next build
    /// fails too, rather than start in a directory a survivor writes to.
    #[test]
    fn a_failed_set_aside_keeps_the_marker_and_the_next_build_fails() {
        let root = crate::testing::TempDir::new("slots", "rename-fails");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let first = paths.slot_dir.clone();
        let survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let group = survivor.id();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        // A non-empty directory in the way makes the rename fail.
        let aside = aside_of(&paths, "slot-1", group);
        fs::create_dir_all(&aside).unwrap();
        fs::write(aside.join("blocker"), "x").unwrap();

        let held = Held {
            group: Some(group),
            job: "t-1-build-1",
            started_ms: None,
        };
        assert!(expire_slot(&paths.cache, 1, Some(held), false, SHORT).is_err());
        assert!(marked_by(&first, group, "t-1-build-1"));
        assert!(paths.make(None).is_err());
        assert_eq!(SlotPaths::new(&root, Path::new("o/r"), 1).slot_dir, first);

        fs::remove_dir_all(&aside).unwrap();
        paths.make(None).unwrap();
        assert!(aside.is_dir());
        stop(survivor);
    }

    /// A survivor's open files follow the renamed directory: what it writes
    /// through them lands in the set-aside directory, not the fresh one.
    #[test]
    fn a_survivor_s_open_file_is_written_in_the_set_aside_directory() {
        let root = crate::testing::TempDir::new("slots", "open-file");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let log = paths.slot_dir.join("log");
        let survivor = spawn_group(&format!(
            "exec 3>{}; while :; do echo x >&3; sleep 0.05; done",
            log.display()
        ));
        let group = survivor.id();
        until("the survivor opens its log", || fs::metadata(&log).is_ok());
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        paths.make(None).unwrap();

        let aside_log = aside_of(&paths, "slot-1", group).join("log");
        let before = fs::metadata(&aside_log).unwrap().len();
        until("the survivor writes again", || {
            fs::metadata(&aside_log).is_ok_and(|meta| meta.len() > before)
        });
        assert!(!log.exists(), "the survivor wrote into the fresh directory");
        stop(survivor);
    }

    /// A survivor that opens a file by the pathname it was given (a
    /// `CARGO_TARGET_DIR`) after the next build started meets no file of
    /// that build: the build runs at another path (D-848-1).
    #[test]
    fn a_survivor_opening_the_old_pathname_never_writes_into_the_next_build() {
        let root = crate::testing::TempDir::new("slots", "reopen");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let old = paths.slot_dir.clone();
        let flag = root.join("go");
        let survivor = spawn_group(&format!(
            "while [ ! -e {flag} ]; do sleep 0.02; done; \
             while :; do mkdir -p {old}; echo x >> {old}/new; sleep 0.02; done",
            flag = flag.display(),
            old = old.display()
        ));
        let group = survivor.id();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();

        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("mine"), "next build").unwrap();
        fs::write(&flag, "").unwrap();
        until("the survivor writes by the old pathname", || {
            old.join("new").exists()
        });
        assert_ne!(paths.slot_dir, old);
        assert!(!paths.slot_dir.join("new").exists());
        assert!(paths.slot_dir.join("mine").exists());
        stop(survivor);
    }

    /// An expiry that arrives after the holder freed its slot and a later
    /// build took it leaves the later build and its directory alone (the
    /// marker names another command); the holder's group, whose leader's
    /// identity the freed marker no longer holds, is not signalled either.
    #[test]
    fn a_late_expiry_of_an_earlier_holder_leaves_the_next_build_alone() {
        let root = crate::testing::TempDir::new("slots", "late-expiry");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let mut a = spawn_group_on_pipe("exec cat > /dev/null");
        let a_group = a.id();
        let started = Some(now_ms());
        mark_group(&paths.slot_dir, a_group, "t-1-build-1").unwrap();
        // A frees its slot; B makes it and starts its command.
        unmark_group(&paths.slot_dir, a_group);
        paths.make(None).unwrap();
        let mut b = spawn_group_on_pipe("exec cat > /dev/null");
        let b_group = b.id();
        let held = Held {
            group: Some(a_group),
            job: "t-1-build-1",
            started_ms: started,
        };

        // Before B names its group, the directory is B's already.
        let left = expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        assert!(left.survivors.is_empty() && left.set_aside.is_none());
        assert!(paths.slot_dir.is_dir(), "B's fresh directory was set aside");
        assert!(a.try_wait().unwrap().is_none(), "A's group was signalled");

        // After, B's marker is not A's either.
        mark_group(&paths.slot_dir, b_group, "t-2-build-1").unwrap();
        expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        assert!(b.try_wait().unwrap().is_none(), "B's group was killed");
        assert!(marked_by(&paths.slot_dir, b_group, "t-2-build-1"));
        assert!(paths.slot_dir.is_dir());
        stop(a);
        stop(b);
    }

    /// A group id read from a stale marker, once another command has it, is
    /// the original command gone when the marker recorded the leader's start:
    /// the other is not signalled and its directory is not set aside. A
    /// marker that recorded none (D-848-5) cannot say, so the other is not
    /// signalled either, and the directory is set aside.
    #[test]
    fn a_group_id_another_command_now_holds_is_not_killed() {
        let root = crate::testing::TempDir::new("slots", "recycled");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut other = spawn_group_on_pipe("exec cat > /dev/null");
        let group = other.id();
        let an_hour_ago = now_ms() - 3_600_000;

        // The marker recorded a leader that started an hour before this
        // group's leader did.
        fs::write(
            group_file(&paths.slot_dir),
            format!("{group} t-1-build-1 {an_hour_ago} t1"),
        )
        .unwrap();
        let left = expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(left.survivors.is_empty() && left.set_aside.is_none());
        assert!(other.try_wait().unwrap().is_none(), "the other was killed");
        assert!(paths.slot_dir.join("old").exists());
        assert!(!group_file(&paths.slot_dir).exists());

        // A marker with no identity whose group id the other holds: it is
        // not signalled, and the directory is set aside.
        fs::write(
            group_file(&paths.slot_dir),
            format!("{group} t-1-build-1 {an_hour_ago}"),
        )
        .unwrap();
        let left = expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(left.set_aside.is_some(), "{left:?}");
        assert!(other.try_wait().unwrap().is_none(), "the other was killed");
        assert!(alive(-(group as libc::pid_t)), "the other was signalled");
        assert!(!paths.slot_dir.exists());
        stop(other);
    }

    /// At the deadline expiry frees the slot even when the lock holder never
    /// named itself (its identity note failed): D-848-5 (1).
    #[test]
    fn an_unnamed_copy_back_does_not_keep_the_slot_past_the_deadline() {
        let root = crate::testing::TempDir::new("slots", "unnamed");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let mut survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let _keep = survivor.stdin.take();
        let group = survivor.id();
        let _done = reaper(survivor);
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        let held = Held {
            group: Some(group),
            job: "t-1-build-1",
            started_ms: Some(now_ms()),
        };
        let _lock = lock_slot(&paths.cache, 1, SHORT).unwrap().unwrap();
        let left = expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        assert!(
            !left.busy,
            "expiry kept the slot past its deadline: {left:?}"
        );
    }

    /// A holder of the slot's lock keeps the slot from the next build, which
    /// waits for it; but not past the deadline when it never named itself
    /// (D-848-5 (1)): the expiry kills the command and sets the directory
    /// aside under the lock, and the next build starts in a fresh one.
    #[test]
    fn an_unnamed_lock_holder_keeps_the_next_build_out_but_not_the_expiry() {
        let root = crate::testing::TempDir::new("slots", "locked");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let _keep = survivor.stdin.take();
        let group = survivor.id();
        let done = reaper(survivor);
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        let held = Held {
            group: Some(group),
            job: "t-1-build-1",
            started_ms: Some(now_ms()),
        };

        let first = paths.slot_dir.clone();
        let lock = lock_slot(&paths.cache, 1, SHORT).unwrap().unwrap();
        assert_eq!(
            paths.make_waiting(None, SHORT).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );

        let left = expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        assert!(!left.busy && left.survivors.is_empty(), "{left:?}");
        let status = done.join().unwrap();
        assert!(!status.success(), "{status:?} {left:?}");
        let aside = left.set_aside.clone().expect("the directory was kept");
        assert!(aside.join("old").exists());
        assert!(!first.exists());
        // The hung holder still has its lock: the next build is not kept out.
        paths.make_waiting(None, SHORT).unwrap();
        assert_ne!(paths.slot_dir, first);
        assert!(!paths.slot_dir.join("old").exists());
        drop(lock);
    }

    /// A guard that copies back past the hold's deadline loses the slot at
    /// it (D-848-5): expiry stops the guard its lock file names, once its start
    /// time matches, sets the directory aside though no command is left, and
    /// the next build starts in a fresh one. The guard's death ends its job
    /// failed, so no partial copy is reported as done.
    #[test]
    fn a_copy_back_still_running_at_the_deadline_loses_the_slot() {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slots", "cut-copy");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("partial"), "half copied").unwrap();
        let first = paths.slot_dir.clone();
        // The guard stands for a child that holds the lock's descriptor and
        // never lets go, in a group of its own as a guard is.
        let lock = lock_slot(&paths.cache, 1, SHORT).unwrap().unwrap();
        let fd = lock._file.as_raw_fd();
        let mut command = crate::testing::command("sh");
        command
            .arg("-c")
            .arg("exec cat > /dev/null")
            .stdin(std::process::Stdio::piped())
            .process_group(0);
        // SAFETY: only fcntl on a descriptor the child inherited.
        unsafe {
            command.pre_exec(move || {
                libc::fcntl(fd, libc::F_SETFD, 0);
                Ok(())
            });
        }
        let mut guard = command.spawn().unwrap();
        let _pipe = guard.stdin.take();
        write_holder(&lock_path(&paths.cache, 1), guard.id()).unwrap();
        let guard_group = guard.id() as libc::pid_t;
        let done = reaper(guard);
        drop(lock);
        assert_eq!(
            paths.make_waiting(None, SHORT).unwrap_err().kind(),
            io::ErrorKind::WouldBlock,
            "the guard does not hold the lock"
        );

        // The command is gone; the copy-back is not.
        let left = expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(!left.busy, "{left:?}");
        let aside = left.set_aside.clone().expect("the directory was kept");
        assert!(aside.join("partial").exists());
        let status = done.join().unwrap();
        assert!(
            !status.success(),
            "the copy-back was not cut short: {status:?}"
        );
        assert!(!alive(-guard_group));

        paths.make(None).unwrap();
        assert_ne!(paths.slot_dir, first);
        assert!(!paths.slot_dir.join("partial").exists());
    }

    /// Hold A, arriving late while a later build B holds the slot and its
    /// guard copies back under a named lock, is expired with `a_group`: it
    /// signals nothing, and B's copy completes.
    fn late_expiry_leaves_the_next_build_alone(a_group: Option<u32>, b_job: &str) {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let root = crate::testing::TempDir::new("slots", "late-copy");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        mark_group(&paths.slot_dir, 4_000_000, "t-1-build-1").unwrap();
        let held = Held {
            group: a_group,
            job: "t-1-build-1",
            started_ms: Some(now_ms()),
        };
        // A frees its slot; B takes it, runs its command and copies back.
        unmark_group(&paths.slot_dir, 4_000_000);
        paths.make(None).unwrap();
        mark_group(&paths.slot_dir, 4_000_001, b_job).unwrap();
        let lock = lock_slot(&paths.cache, 1, SHORT).unwrap().unwrap();
        let fd = lock._file.as_raw_fd();
        let mut command = crate::testing::command("sh");
        command
            .arg("-c")
            .arg("cat > /dev/null")
            .stdin(std::process::Stdio::piped())
            .process_group(0);
        // SAFETY: only fcntl on a descriptor the child inherited.
        unsafe {
            command.pre_exec(move || {
                libc::fcntl(fd, libc::F_SETFD, 0);
                Ok(())
            });
        }
        let mut guard = command.spawn().unwrap();
        let pipe = guard.stdin.take();
        write_holder(&lock_path(&paths.cache, 1), guard.id()).unwrap();
        let guard_group = guard.id() as libc::pid_t;
        drop(lock);

        // A's deadline frees A's hold, and touches nothing of B's.
        let left = expire_slot(&paths.cache, 1, Some(held), true, SHORT).unwrap();
        assert!(!left.busy && left.set_aside.is_none(), "{left:?}");
        assert!(alive(-guard_group), "B's guard was signalled");
        assert!(guard.try_wait().unwrap().is_none());
        assert!(paths.slot_dir.is_dir(), "B's directory was set aside");

        // B's copy ends on its own.
        drop(pipe);
        assert!(guard.wait().unwrap().success(), "B's copy was cut short");
    }

    /// A late expiry for hold A, arriving while a later build B holds the slot
    /// and its guard copies back under a named lock, signals nothing: the
    /// slot's group marker names B, not A (D-848-8). B's copy completes.
    #[test]
    fn a_late_expiry_does_not_stop_the_next_builds_copy_back() {
        late_expiry_leaves_the_next_build_alone(Some(4_000_000), "t-2-build-1");
    }

    /// The same when A's hold never recorded a group (F-4447), whether B is
    /// another job's run or a later run of A's own job (F-4459): a hold with
    /// no group owns no marker, so B's guard is not signalled.
    #[test]
    fn a_late_expiry_of_a_hold_with_no_group_does_not_stop_the_next_builds_copy_back() {
        late_expiry_leaves_the_next_build_alone(None, "t-2-build-1");
        late_expiry_leaves_the_next_build_alone(None, "t-1-build-1");
    }

    /// A guard names itself in the lock file while it holds the lock, with
    /// its start time, and clears the note when it lets go, so a later expiry
    /// never signals a pid that is no longer the guard.
    #[test]
    fn a_lock_holder_names_itself_and_clears_the_note_on_release() {
        let root = crate::testing::TempDir::new("slots", "note");
        let paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        fs::create_dir_all(&paths.cache).unwrap();
        let mut lock = lock_slot(&paths.cache, 1, SHORT).unwrap().unwrap();
        lock.note_holder(&paths.cache, 1).unwrap();
        let me = std::process::id();
        let identity = process_identity(me as libc::pid_t).unwrap();
        assert_eq!(
            fs::read_to_string(lock_path(&paths.cache, 1)).unwrap(),
            format!("{me} {identity}")
        );
        drop(lock);
        assert_eq!(fs::read_to_string(lock_path(&paths.cache, 1)).unwrap(), "");
        assert!(!stop_copying_guard(&paths.cache, 1, || true));
    }

    /// A lock file that names a process which is not the one that wrote it
    /// (its pid recycled) is not signalled: the wait applies, then the
    /// directory is set aside under the lock, as for a holder that never
    /// named itself (D-848-5 (1)).
    #[test]
    fn a_lock_note_whose_pid_is_now_another_process_signals_nothing() {
        let root = crate::testing::TempDir::new("slots", "stale-note");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let other = spawn_group_on_pipe("exec cat > /dev/null");
        let lock = lock_slot(&paths.cache, 1, SHORT).unwrap().unwrap();
        fs::write(
            lock_path(&paths.cache, 1),
            format!("{} t1-wrong-start", other.id()),
        )
        .unwrap();
        let first = paths.slot_dir.clone();
        let left = expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(!left.busy && left.set_aside.is_some(), "{left:?}");
        assert!(!first.exists());
        assert!(
            alive(-(other.id() as libc::pid_t)),
            "the other was signalled"
        );
        drop(lock);
        stop(other);
    }

    /// The generation that names a slot's next directory survives
    /// `yard cache clear` (D-848-5): after an expiry sets a survivor's
    /// directory aside and the cache is cleared, the next build is still not
    /// at the pathname the survivor writes to.
    #[test]
    fn expire_then_cache_clear_then_the_next_build_does_not_reuse_the_old_path() {
        let root = crate::testing::TempDir::new("slots", "clear-after-expire");
        let repo = Path::new("o/r");
        let mut paths = SlotPaths::new(&root, repo, 1);
        paths.make(None).unwrap();
        let first = paths.slot_dir.clone();
        let survivor = spawn_group_on_pipe("exec cat > /dev/null");
        let group = survivor.id();
        mark_group(&first, group, "t-1-build-1").unwrap();
        let held = Held {
            group: Some(group),
            job: "t-1-build-1",
            started_ms: Some(now_ms()),
        };
        let left = expire_slot(&paths.cache, 1, Some(held), false, SHORT).unwrap();
        assert!(left.set_aside.is_some(), "{left:?}");

        assert!(clear_cache(&root, repo).unwrap());
        let mut next = SlotPaths::new(&root, repo, 1);
        next.make(None).unwrap();
        assert_ne!(next.slot_dir, first, "the cleared slot reused the old path");
        stop(survivor);
    }

    /// A guard whose file is gone has finished its copy back: a guard hung
    /// afterwards, freeing the slot, is not named, and its hold is not kept.
    #[test]
    fn a_guard_hung_after_its_copy_back_is_not_named_as_running() {
        let root = crate::testing::TempDir::new("slots", "hung");
        mark_guard(&root, "job.slot.1-1", &[std::process::id()]).unwrap();
        assert_eq!(running_guards(&root).unwrap(), ["job.slot.1-1"]);
        // This test's process is the hung guard: alive, with no file.
        unmark_guard(&root, "job.slot.1-1");
        assert!(running_guards(&root).unwrap().is_empty());
    }

    /// The group id in a marker names the leader it started with. A group
    /// whose leader started otherwise is another command: it is not
    /// signalled, and the marker is forgotten (D-848-4).
    #[test]
    fn a_marker_whose_group_id_now_belongs_to_another_command_signals_nothing() {
        let root = crate::testing::TempDir::new("slots", "identity");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        fs::write(paths.slot_dir.join("old"), "built").unwrap();
        let mut other = spawn_group_on_pipe("exec cat > /dev/null");
        let group = other.id();
        // The marker is recent, so the timestamps alone would not tell.
        fs::write(
            group_file(&paths.slot_dir),
            format!("{group} t-1-build-1 {} WRONG", now_ms()),
        )
        .unwrap();
        let left = expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(left.survivors.is_empty() && left.set_aside.is_none());
        assert!(other.try_wait().unwrap().is_none(), "the other was killed");
        assert!(paths.slot_dir.join("old").exists());
        assert!(!group_file(&paths.slot_dir).exists());
        drop(other.stdin.take());
        other.wait().unwrap();
    }

    /// The recorded identity is the one the leader has: the command is
    /// killed, and a survivor of another start is not.
    #[test]
    fn a_marker_with_the_leader_s_identity_is_killed_at_expiry() {
        let root = crate::testing::TempDir::new("slots", "identity-match");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        let mut command = spawn_group_on_pipe("exec cat > /dev/null");
        let _keep = command.stdin.take();
        let group = command.id();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        assert!(read_identity(&paths.slot_dir).is_some());
        let done = reaper(command);
        expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(!done.join().unwrap().success());
    }

    /// A group whose leader has exited but which still has a member is not
    /// the command a marker names: nothing is signalled.
    #[test]
    fn a_group_whose_leader_is_gone_is_not_signalled() {
        let root = crate::testing::TempDir::new("slots", "no-leader");
        let mut paths = SlotPaths::new(&root, Path::new("o/r"), 1);
        paths.make(None).unwrap();
        // The leader starts a member that holds the pipe, then exits and is
        // reaped; the member keeps the group.
        let mut leader = spawn_group_on_pipe("exec 3<&0; cat <&3 >/dev/null & exit 0");
        let group = leader.id();
        let pipe = leader.stdin.take();
        mark_group(&paths.slot_dir, group, "t-1-build-1").unwrap();
        leader.wait().unwrap();
        assert!(alive(-(group as libc::pid_t)));
        assert!(process_identity(group as libc::pid_t).is_none());

        let left = expire_slot(&paths.cache, 1, None, true, SHORT).unwrap();
        assert!(left.survivors.is_empty() && left.set_aside.is_none());
        assert!(alive(-(group as libc::pid_t)), "the member was killed");
        drop(pipe);
        until("the member exits", || !alive(-(group as libc::pid_t)));
    }
}
