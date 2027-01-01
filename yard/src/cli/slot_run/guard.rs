//! Slot guard claiming and process supervision. Edit this module when the guard
//! claims a slot, runs its command, or manages its processes.

use super::*;
use crate::ports::job_runner::role::SLOT_GUARDS;

/// The slot-wait cause recorded when preparation runs out of time.
const PREPARE_CAUSE: &str = "prepare";

/// Run `command` in a process group of its own until it exits, `timeout`
/// passes (`None`: no limit) or `caller_gone` says the caller died. Then
/// kill the group, wait until no process of it is left, and call `free`.
/// `started` is called with the group's id as soon as the command runs, so
/// whoever holds the slot for it can tell the group from a guard that died.
/// It says whether the id was recorded; when it was not, the group is killed
/// and gone, the slot is freed and the run is an error: a group nobody
/// recorded could outlive a guard that dies, and its slot be given away.
#[cfg(test)]
pub(crate) fn guard(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    started: impl FnOnce(libc::pid_t) -> bool,
    free: impl FnOnce(),
) -> std::io::Result<Ended> {
    guard_with(command, timeout, caller_gone, started, || {}, |_| free())
}

/// As [`guard`], and calls `over` once the command's run is over, before its
/// group is killed and waited for, so the guard can publish that it is
/// copying back while its command still counts as running: a tick that found
/// the group empty and the guard not yet copying would free the slot under
/// the copy (t-848). `free` is given how the command ended, `None` when it
/// never ran.
pub(crate) fn guard_with(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    started: impl FnOnce(libc::pid_t) -> bool,
    over: impl FnOnce(),
    free: impl FnOnce(Option<Ended>),
) -> std::io::Result<Ended> {
    // Its stdin is the caller's, unless the caller of `guard` set another.
    let mut child = command.process_group(0).spawn();
    let child = match child.as_mut() {
        Ok(child) => child,
        Err(_) => {
            free(None);
            return child.map(|_| Ended::Exited(1));
        }
    };
    let group = libc::pid_t::try_from(child.id()).unwrap_or(0);
    if !started(group) {
        end_group(group, child);
        free(None);
        return Err(std::io::Error::other(
            "the command's process group could not be recorded with yardd: the command was stopped",
        ));
    }
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    let mut over = Some(over);
    let ended = loop {
        // A leader that has exited but is not reaped is still in its group:
        // say the run is over before the reap can empty the group. The exit is
        // seen by this look and nothing else, so no reap comes first.
        match leader_exited(group) {
            Ok(true) => {
                if let Some(over) = over.take() {
                    over();
                }
                break exited(child.wait()?);
            }
            Ok(false) => {}
            // The look failed: the leader's exit is seen by reaping it, which
            // can come before `over` (a window of microseconds, t-848).
            Err(_) => {
                if let Some(status) = child.try_wait()? {
                    break exited(status);
                }
            }
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break Ended::TimedOut;
        }
        match caller_gone.recv_timeout(Duration::from_millis(50)) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => break Ended::CallerGone,
            Err(RecvTimeoutError::Timeout) => {}
        }
    };
    if let Some(over) = over {
        over();
    }
    end_group(group, child);
    free(Some(ended));
    Ok(ended)
}

/// How a command that was not stopped by the guard ended.
fn exited(status: std::process::ExitStatus) -> Ended {
    status.code().map_or(Ended::Signalled, Ended::Exited)
}

/// Whether child `pid` has exited and is not yet reaped: it is looked at
/// without being waited for.
pub(super) fn leader_exited(pid: libc::pid_t) -> std::io::Result<bool> {
    // SAFETY: an all-zero siginfo_t is a valid out-parameter for waitid.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: waitid with WNOHANG | WNOWAIT only reports the child's state.
    let looked = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if looked != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the field is read after waitid filled the struct in.
    #[cfg(target_os = "linux")]
    let who = unsafe { info.si_pid() };
    #[cfg(not(target_os = "linux"))]
    let who = info.si_pid;
    Ok(who != 0)
}

/// Kill every process of `group`, reap `child`, its leader, and wait until
/// the group is gone.
fn end_group(group: libc::pid_t, child: &mut std::process::Child) {
    if group > 0 {
        // SAFETY: kill takes plain integers; a negative pid names the group.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    let _ = child.wait();
    if group <= 0 {
        return;
    }
    // SAFETY: as above; signal 0 only asks whether any process is left.
    while unsafe { libc::kill(-group, 0) } == 0
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    {
        // SAFETY: as above.
        unsafe { libc::kill(-group, libc::SIGKILL) };
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How a guard's claim of its slot ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Claimed {
    Taken,
    /// Refused, or the caller left: the hold, unclaimed, is given back.
    Refused,
    /// Still held for the host's CPU pressure past the caller's cap.
    OutOfTime,
}

/// How long a guard waits between asks while its claim is held for the
/// host's CPU pressure.
const CPU_HELD_PAUSE: Duration = Duration::from_secs(2);

/// The guard's claim: host CPU pressure ([`CPU_HELD`]), no answer at all
/// ([`CliError::Unreachable`]), a locked store, or an unfinished deploy is
/// asked again every `pause` until yardd takes the claim, `gone` says the
/// caller left, or `out_of_time`, given the reason, says the caller's cap has
/// passed. Any other error, such as a refused token, ends it at once.
pub(super) fn claim_waiting(
    pause: Duration,
    gone: &dyn Fn() -> bool,
    out_of_time: &dyn Fn(&str) -> bool,
    remaining: &dyn Fn() -> Option<Duration>,
    mut attempt: impl FnMut() -> Result<(), CliError>,
) -> Claimed {
    loop {
        match attempt() {
            // A claim that goes through after the cap is given back, not run.
            Ok(()) if out_of_time("the claim came after the cap") => return Claimed::OutOfTime,
            Ok(()) => return Claimed::Taken,
            Err(error)
                if matches!(error, CliError::Unreachable(_) | CliError::Deploying(_))
                    || store_locked(&error)
                    || error.to_string().contains(CPU_HELD) =>
            {
                if gone() {
                    return Claimed::Refused;
                }
                if matches!(error, CliError::Deploying(_)) {
                    eprintln!("yard slot-guard: waiting for the deploy: {error}");
                }
                let text = error.to_string();
                let why = match error {
                    CliError::Unreachable(_) => "yardd did not answer the claim",
                    _ => text.find(CPU_HELD).map_or(&text[..], |at| &text[at..]),
                };
                if out_of_time(why) {
                    return Claimed::OutOfTime;
                }
                // Never past the cap: the next ask is the one that ends it.
                std::thread::sleep(remaining().map_or(pause, |left| pause.min(left)));
            }
            Err(error) => {
                eprintln!("yard slot-guard: {error}");
                return Claimed::Refused;
            }
        }
    }
}

/// A detached freer tries for at most a day. A slot's own deadline and the
/// gate's `reap_ended` release a hold even if yardd is down longer.
/// `yard slot-guard <key> <timeout-secs> <config> <slot> <command>...`:
/// started by [`run`], never by hand; `<slot>` is yardd's answer to the take.
/// Claims the slot, makes its directory, runs the command, and frees the slot
/// through yardd with the caller's token, under `<config>` when it names one.
/// `yard slot-guard --free <key> <config>` is the freer it hands off to.
pub fn guard_main(args: &[std::ffi::OsString]) -> i32 {
    if let Some((key, config, peak)) = freer_of(args) {
        return run_freer(key, config, peak, FREER_AGE, record_freer_error);
    }
    #[cfg(target_os = "linux")]
    let exe = PathBuf::from("/proc/self/exe");
    #[cfg(target_os = "macos")]
    let staged = std::env::var_os(STAGED_EXECUTABLE_ENV).map(StagedExecutable::adopt);
    #[cfg(target_os = "macos")]
    let exe = match staged.as_ref() {
        Some(staged) => staged.path(),
        None => match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("yard slot-guard: finding its executable: {error}");
                return 1;
            }
        },
    };
    let [key, timeout, config, taken, command @ ..] = args else {
        eprintln!("yard slot-guard: started without its arguments");
        return 2;
    };
    let Some(program) = command.first() else {
        eprintln!("yard slot-guard: no command");
        return 2;
    };
    // The claim and the slot's directory are still the job's wait.
    let handed = std::env::var(slot_waits::HANDED).ok();
    let waiting = std::cell::RefCell::new(match handed.and_then(|fd| fd.parse().ok()) {
        // SAFETY: `run` named the descriptor it passed for this alone.
        Some(fd) => unsafe { Wait::adopt(fd) },
        None => Wait::start(slot_waits_dir().as_deref()),
    });
    let key = key.to_string_lossy().into_owned();
    let pid = vec!["--pid".to_string(), std::process::id().to_string()];
    let (gone, caller_gone) = mpsc::channel();
    watch_caller(gone);
    let timeout = timeout
        .to_str()
        .and_then(|secs| secs.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs);
    let mut process = Process::new(program);
    process.args(&command[1..]);
    process.env_remove("YARD_SLOT_EXECUTABLE_FD");
    process.env_remove("YARD_SLOT_STAGED_EXECUTABLE");
    // A file naming this guard's pids, so its host's worker can tell a
    // restarted yardd the slot is still in use (repos.md section 3). The
    // guard runs nothing without it: with no file, a restart would drop the
    // hold while the command still runs.
    let worktrees = serde_json::from_str::<Value>(&taken.to_string_lossy())
        .map_err(|error| format!("the slot's answer: {error}"))
        .and_then(|taken| {
            let repo = taken["repo"].as_str().unwrap_or_default().to_string();
            let role = std::env::var_os(SLOT_GUARDS).map(PathBuf::from);
            guard_root(&repo, role, || worktrees_root(&repo))
        });
    let record = |pids: &[u32]| record_guard(&worktrees, &key, pids);
    // The slot's paths, under `job_build_dir` "slot" or "slot_copy", once the
    // environment step has made them: its group file names the command's
    // group, so a build after one left running past its deadline sets the
    // directory aside (D-848-1).
    let slot_paths = std::cell::RefCell::new(None::<SlotPaths>);
    // The cargo target directory in the slot's that the command builds in,
    // once the environment names it: it records the tree after a build that
    // passed (D-1171-1).
    let target = std::cell::RefCell::new(None::<(PathBuf, PathBuf)>);
    let job = key
        .split_once(crate::service::slot::MARK)
        .map_or(key.as_str(), |(job, _)| job)
        .to_string();
    let group_of = std::cell::Cell::new(None::<u32>);
    // The command's peak memory, sampled from its start until its slot is
    // freed (repos.md section 6).
    let sampler = std::cell::RefCell::new(None::<Sampler>);
    // The slot's copy under `job_build_dir = "slot_copy"`, once made.
    let slot_copy = copy::Hold::default();
    let unmark = || {
        if let Ok(worktrees) = &worktrees {
            unmark_guard(worktrees, &key);
        }
    };
    let code = run_guarded(
        &mut process,
        timeout,
        &caller_gone,
        &Steps {
            record: &|| record(&[std::process::id()]),
            // The slot is the command's only once the guard says so: one
            // taken for a caller that has gone is given back, and the command
            // never runs.
            claim: &|| {
                claim_waiting(
                    CPU_HELD_PAUSE,
                    &|| !matches!(caller_gone.try_recv(), Err(mpsc::TryRecvError::Empty)),
                    &|why| out_of_time(taken, why),
                    &|| time_left(taken),
                    || match time_left(taken) {
                        None => slot_call(config, "claim", &key, &pid),
                        // Bounded by the cap: a yardd that never answers the
                        // claim is left behind, and the guard frees the slot
                        // (a late claim then goes through before the free).
                        Some(left) => {
                            let (config, key, pid) =
                                (config.to_os_string(), key.clone(), pid.clone());
                            let (done, answer) = mpsc::channel();
                            std::thread::spawn(move || {
                                let _ = done.send(slot_call(&config, "claim", &key, &pid));
                            });
                            answer
                                .recv_timeout(left + ANSWER_GRACE)
                                .unwrap_or_else(|_| {
                                    Err(CliError::Unreachable(
                                        "yardd did not answer the claim in time".to_string(),
                                    ))
                                })
                        }
                    },
                )
            },
            late: &|| {
                let late = out_of_time(taken, NOT_READY);
                if late {
                    record_prepare_wait(config, &job);
                }
                late
            },
            env: &|| {
                let (env, made, paths) = serde_json::from_str::<Value>(&taken.to_string_lossy())
                    .map_err(|error| CliError::Usage(format!("the slot's answer: {error}")))
                    .and_then(|taken| slot_env(&taken, &worktree_top()?))?;
                if paths.is_some() {
                    target.replace(tree_to_record(&env, made.as_ref(), &worktree_top()?));
                }
                slot_copy.set(made);
                slot_paths.replace(paths);
                Ok(env)
            },
            dir: &|| {
                let cwd = std::env::current_dir().ok()?;
                slot_copy.dir(&cwd)
            },
            // The guard's own pid was recorded before the claim; now the
            // command's group is, so a guard killed meanwhile does not let
            // the slot go while the group runs. A group the file or yardd
            // does not take in time fails the build: the command is stopped,
            // not left to run under the guard's pid alone.
            started: &|group| {
                // The command runs: the wait is over.
                waiting.take();
                let Ok(group) = u32::try_from(group) else {
                    return false;
                };
                if !record(&[std::process::id(), group]) {
                    return false;
                }
                group_of.set(Some(group));
                if let Some(paths) = slot_paths.borrow().as_ref()
                    && let Err(error) = mark_group(&paths.slot_dir, group, &job)
                {
                    // Without the marker a survivor of this group could not be
                    // told from a slot a later build may enter: stop the command.
                    eprintln!("yard slot-guard: recording the group of {key}: {error}");
                    return false;
                }
                sampler.replace(Some(Sampler::watch(group)));
                let (config, key) = (config.to_os_string(), key.clone());
                let recorded = within(GROUP_RECORD_WAIT, move || {
                    let group = vec!["--pid".to_string(), group.to_string()];
                    retried(3, Duration::from_secs(1), || {
                        slot_call(&config, "claim", &key, &group)
                    })
                });
                // The restart suite's signal (t-934): yardd's answer to the
                // group's record has reached the guard, so a kill of yardd
                // from here on is one the guard has heard the claim go
                // through before.
                if recorded && let Some(mark) = std::env::var_os(ACKED_MARK_ENV) {
                    let _ = std::fs::write(mark, "");
                }
                recorded
            },
            // The command is over and its group may be empty before `free`
            // runs: publish the copy-back now, while the group still counts,
            // so no tick frees the hold, and no next build replaces the
            // group marker, before the copy is entered.
            ended: &|| {
                if slot_copy.copies_back()
                    && let (Ok(worktrees), Some(group)) = (&worktrees, group_of.get())
                {
                    let _ = mark_guard_copying(worktrees, &key, &[std::process::id(), group]);
                }
            },
            built: &|code| record_built(target.borrow().as_ref(), code),
            free: &|| {
                // Before the slot is freed: another build may take its copy.
                // The slot's lock is held for it: the slot's expiry waits.
                slot_copy.copy_back(|| match slot_paths.borrow().as_ref() {
                    Some(paths) => {
                        // From here the guard, not the command, keeps the
                        // hold: its command's group is empty (D-848-4).
                        if let (Ok(worktrees), Some(group)) = (&worktrees, group_of.get()) {
                            let _ =
                                mark_guard_copying(worktrees, &key, &[std::process::id(), group]);
                        }
                        enter_copy_back(paths, group_of.get(), &job)
                    }
                    None => Err("the slot's directory was never made".to_string()),
                });
                unmark();
                if let (Some(paths), Some(group)) = (slot_paths.borrow().as_ref(), group_of.get()) {
                    unmark_group(&paths.slot_dir, group);
                }
                let peak = sampler.take().and_then(Sampler::stop);
                free_slot(&key, config, peak, &exe);
            },
        },
    );
    unmark();
    slot_copy.code(code)
}

/// Record that `job`'s run ended with its slot's directory not ready, so a
/// job that stops on it waits for a slot instead of parking. A failure is
/// printed; the run still exits 75.
fn record_prepare_wait(config: &std::ffi::OsStr, job: &str) {
    let (config, job) = (config.to_os_string(), job.to_string());
    // Short: it follows the preparation's limit, inside the tool timeout.
    let recorded = within(Duration::from_secs(5), move || {
        let extra = ["--job".to_string(), job];
        slot_call(&config, "waited", PREPARE_CAUSE, &extra)
            .inspect_err(|error| eprintln!("yard: could not record slot wait: {error}"))
            .is_ok()
    });
    if !recorded {
        eprintln!("yard: the slot wait was not recorded");
    }
}

/// Where the guard of a slot for `repo` records itself: under the lane's
/// worktrees root. A role session's slot has no repo, so its guard records
/// under `role`, its account runner's state folder, wherever it is run from.
pub(super) fn guard_root(
    repo: &str,
    role: Option<PathBuf>,
    worktrees: impl FnOnce() -> Result<PathBuf, CliError>,
) -> Result<PathBuf, String> {
    match repo {
        "" => role.ok_or_else(|| format!("a role session's guard needs {SLOT_GUARDS}")),
        _ => worktrees().map_err(|error| error.to_string()),
    }
}

/// Write the guard file of `key` under `worktrees` (see [`guard_root`]); whether it
/// was written. A guard that cannot write it, or cannot find the root, is not
/// one a restart can tell is running.
pub(super) fn record_guard(worktrees: &Result<PathBuf, String>, key: &str, pids: &[u32]) -> bool {
    let written = worktrees
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|root| mark_guard(root, key, pids).map_err(|error| error.to_string()));
    if let Err(error) = &written {
        eprintln!("yard slot-guard: recording the guard of {key}: {error}");
    }
    written.is_ok()
}

/// The path the guard writes once yardd has answered its record of the
/// command's group; set only by the restart suite (tests/restarts.rs).
const ACKED_MARK_ENV: &str = "YARD_TEST_GUARD_ACKED";

/// How long yardd has to take the command's group: the request has no
/// timeout of its own, and a yardd that accepts it and never answers must not
/// leave the command running unrecorded.
const GROUP_RECORD_WAIT: Duration = Duration::from_secs(30);

/// Whether `work`, run on a thread of its own, returned `true` within `wait`.
/// A call still going at `wait` is left behind and counts as `false`.
pub(super) fn within(wait: Duration, work: impl FnOnce() -> bool + Send + 'static) -> bool {
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    answer.recv_timeout(wait).unwrap_or(false)
}

/// What a guard does around its command, in this order: record itself, claim
/// the slot, make the environment (which makes the slot's directory), and,
/// after the command, free the slot.
pub(super) struct Steps<'a> {
    /// Record the guard itself as running, before anything else; whether it
    /// was recorded.
    pub(super) record: &'a dyn Fn() -> bool,
    pub(super) claim: &'a dyn Fn() -> Claimed,
    pub(super) env: &'a dyn Fn() -> Result<Vec<String>, CliError>,
    /// Where the command runs, asked once the environment is made; `None`:
    /// the caller's directory.
    pub(super) dir: &'a dyn Fn() -> Option<PathBuf>,
    /// The command's process group is running: its id. Whether it was
    /// recorded.
    pub(super) started: &'a dyn Fn(libc::pid_t) -> bool,
    /// The command's run is over, its group not yet gone: the guard says it
    /// is copying back, so no tick finds the group empty and the guard not
    /// copying (t-848).
    pub(super) ended: &'a dyn Fn(),
    /// The command exited 0: the slot's build directory records the tree
    /// it built (D-1171-1), before the slot is freed.
    pub(super) built: &'a dyn Fn(i32),
    pub(super) free: &'a dyn Fn(),
    /// The preparation's limit has passed: asked after the environment is
    /// made, before the command starts.
    pub(super) late: &'a dyn Fn() -> bool,
}

/// Claim the slot, make `command`'s environment, run it under [`guard`] and
/// free the slot; the guard's exit code. The directory is made only once the
/// slot is claimed, and the slot is freed after it, whatever ends the run.
pub(super) fn run_guarded(
    command: &mut Process,
    timeout: Option<Duration>,
    caller_gone: &Receiver<()>,
    steps: &Steps,
) -> i32 {
    // Nothing touches the slot's directory or runs while a restart could not
    // tell this guard is running; the unclaimed hold is given back.
    if !(steps.record)() {
        eprintln!("yard slot-guard: the guard could not be recorded: the command did not run");
        (steps.free)();
        return 1;
    }
    match (steps.claim)() {
        Claimed::Taken => {}
        Claimed::Refused => {
            eprintln!("yard slot-guard: the slot was not claimed: the command did not run");
            return 1;
        }
        // Its place is given up at once, not left to the claim deadline.
        Claimed::OutOfTime => {
            (steps.free)();
            return EXIT_NO_SLOT;
        }
    }
    let env = match (steps.env)() {
        Ok(env) => env,
        Err(error) => {
            eprintln!("yard slot-guard: {error}");
            (steps.free)();
            return 1;
        }
    };
    // The directory's making has its own limit past the cap (t-2282).
    if (steps.late)() {
        (steps.free)();
        return EXIT_NO_SLOT;
    }
    // A caller that died while the directory was made has no use for the run.
    if !matches!(caller_gone.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        (steps.free)();
        return EXIT_CALLER_GONE;
    }
    if let Some(dir) = (steps.dir)() {
        command.current_dir(dir);
    }
    for entry in &env {
        if let Some((name, value)) = entry.split_once('=') {
            command.env(name, value);
        }
    }
    // After the slot environment: a check_env entry naming one of these must
    // not bring it back.
    for name in SLOT_RUN_DROPPED_ENV {
        command.env_remove(name);
    }
    command.env_remove(slot_waits::HANDED);
    match super::guard_with(
        command,
        timeout,
        caller_gone,
        steps.started,
        steps.ended,
        |ended| {
            if let Some(Ended::Exited(code)) = ended {
                (steps.built)(code);
            }
            (steps.free)()
        },
    ) {
        Ok(Ended::TimedOut) => {
            eprintln!("yard: the command ran past the repo's check timeout and was killed");
            EXIT_TIMEOUT
        }
        Ok(ended) => ended.code(),
        Err(error) => {
            eprintln!("yard slot-guard: {error}");
            1
        }
    }
}

/// Send on `gone` once the caller's end of the liveness pipe closes.
fn watch_caller(gone: mpsc::Sender<()>) {
    // SAFETY: the descriptor is the guard's own, passed by `run`; it is owned
    // here from now on, and kept from the command.
    let mut pipe = unsafe {
        libc::fcntl(LIVENESS_FD, libc::F_SETFD, libc::FD_CLOEXEC);
        std::fs::File::from_raw_fd(LIVENESS_FD)
    };
    std::thread::spawn(move || {
        let mut sink = [0u8; 256];
        while pipe.read(&mut sink).is_ok_and(|read| read > 0) {}
        let _ = gone.send(());
    });
}
