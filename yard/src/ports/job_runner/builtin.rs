//! A model job (`docs/design/harness.md`, section 1): `yard supervise
//! --builtin` starts and holds its harness through the `harness` crate.
//!
//! In the job dir, beside what every supervisor writes:
//! - `session`: the harness's session id, written when the stream first
//!   shows it. A resume reads it from the job it continues.
//! - `events.jsonl`: one line per event of the session log
//!   (`docs/design/harness.md`, section 3): `told`, `said`, `tool`,
//!   `compacted`, `call1_usage` (nullable input, cache read and cache write),
//!   `usage` (what each turn of the model added: its first
//!   count, then the growth of a repeat of its message, so the lines sum to
//!   the run's usage) and `end`, with the outcome and the harness's own
//!   message. Each line's secrets are removed before it is written
//!   ([`crate::session_log`]); a line that removed any says how many in
//!   `removed`. The worker sends the lines to `yardd`.
//! - `record.json`: the result (`status`, and `result` with the text,
//!   usage and cost), with the run's harness facts under `/yard`.
//! - `ctl`: a Unix socket the supervisor listens on while the harness runs,
//!   mode 0660 so the worker's group reaches it. A line `stop` stops the
//!   run. A line `send <text>` gives the session a message (the text is a
//!   JSON string) and answers `sent`, `held` or `ended` once it can
//!   (`docs/design/harness.md` section 2). The supervisor
//!   listens on a second socket, `--send-socket`, in a directory the worker
//!   enters when it cannot enter the job's own (`docs/design/worker.md`). A `send` is taken only from a
//!   user other than the supervisor's own, the worker's, unless the
//!   supervisor was started with `--own-uid-sends`, as on a host where the
//!   worker and the jobs are one user. With `--sender-uid <uid>`, as under a
//!   role runner, a `send` is taken from that user alone, its own included
//!   in those refused. A refused one is closed unanswered and counted in the
//!   record's `/yard/sendsRefused`.
//!
//! The harness's own error or limit message goes to `stderr` with secrets
//! removed, as does its final record. Each decoded JSON string is scrubbed.
//! The `end` event also has its secrets removed: unredacted text is never
//! written to the other files.
//!
//! - `token`: on a harness that does not carry the job's environment
//!   (`carries_env = false`), the lane's token, mode 0600, from the start
//!   of the run to its end. The session is told its path, never its value
//!   ([`ending`]).
//! - `fiber-session-env`: on Fiber, the path the session reaches its job's
//!   files through (see `fiber_env.rs`); absent for a session started
//!   without it.
//! - `session-tmpdir`: on such a harness, the `TMPDIR` a model job's
//!   session was started with (see [`super::activation_tmp`]).
//! - `fiber-session-mark`: on Fiber, the mark of the session the job runs,
//!   absent for a session started before sessions had one.
//! - `system.md`: an activation's fixed part, on Claude Code, which appends
//!   it to the system prompt (`Order::system`).
//!
//! An order with a `token_limit` is stopped once its turns' input plus
//! output reach it, and its log ends with [`limit_note`].
//!
//! The harness gets `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN`, set to the
//! job's key: the older ticket tools refuse to run where they are set, while
//! they are installed on a lane host.
//!
//! Once the harness has ended, however it did, everything the job started is
//! killed, what left its group, session and environment included, and what
//! could not be is named in `stderr` ([`super::live::end_started`]). A Fiber
//! job's end closes its session, then kills what carries the session's mark
//! and names in `stderr` what it could not end ([`super::live::end_fiber`],
//! `docs/design/worker.md`, section 7).
//!
//! Holds: `yard supervise --builtin`, which holds every model job with the
//! harness layer.
//!
//! Edit it for: What a builtin job writes (`docs/design/harness.md`).

mod incremental;
mod repeated_error;

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use harness::{Ended, Event, Finished, Handle};
use serde_json::{Value, json};

use super::activation_tmp;
use super::fiber_env;
use super::live::{
    CHECK_ID, FIBER_MARK, ORDER, Order, Reaper, adopt_orphans, end_fiber, end_started,
    leads_session, mark_started, record_fiber_mark,
};
use super::slot_waits;
use super::supervise::{self, LOST, STOPPED, TIMED_OUT};
use crate::session_log;

/// The file the result is kept in.
pub(crate) const RECORD: &str = "record.json";
/// The file the harness's session id is kept in.
pub(crate) const SESSION: &str = "session";
/// The file the run's events are appended to.
pub(crate) const EVENTS: &str = "events.jsonl";
/// The socket the supervisor listens on.
pub(crate) const CTL: &str = "ctl";
/// The file the lane's token is kept in while a job runs on a harness that
/// does not carry its environment.
pub(crate) const TOKEN_FILE: &str = "token";
/// An activation's fixed part, which Claude Code appends to its system
/// prompt (`Order::system`).
pub(crate) const SYSTEM_PROMPT: &str = "system.md";
/// An activation's Claude Code settings, passed with `--settings`
/// (`Order::auto_mode_settings`).
pub(crate) const SETTINGS: &str = "settings.json";
/// Between the stop signal and the kill.
/// The heading where `ending.md`'s job text starts: the text before it is
/// the same for every job and goes before the brief (t-1079).
const ENDING_JOB: &str = "## Ending this job";

const GRACE: Duration = Duration::from_secs(10);

/// An activation's settings file: `settings`, its auto-mode rules, with
/// `cleanupPeriodDays` at `keep_days` when the order keeps its session.
/// Claude Code takes the last `--settings` it is given and drops the
/// others (checked against 2.1.347), so the two go in one file.
pub(super) fn settings_text(settings: &str, keep_days: Option<u64>) -> io::Result<String> {
    let mut value: serde_json::Value = serde_json::from_str(settings)
        .map_err(|e| invalid(format!("the order's auto-mode settings: {e}")))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| invalid("the order's auto-mode settings are not an object".into()))?;
    if let Some(days) = keep_days {
        object.insert("cleanupPeriodDays".into(), days.into());
    }
    Ok(value.to_string())
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Fiber fails a silent model call after 300 s and retries it, but its limit
/// starts at the request, after yard's window has begun, so yard stops the
/// job first. A Fiber job's silence window is this much longer than
/// `idle_secs` (t-2562, P-16505).
const FIBER_IDLE_EXTRA_SECS: u64 = 60;

/// The silence window of a job's harness: `idle_secs`, plus the Fiber extra
/// on Fiber.
fn idle_window(driver: harness::Driver, idle_secs: u64) -> u64 {
    match driver {
        harness::Driver::Fiber => idle_secs + FIBER_IDLE_EXTRA_SECS,
        _ => idle_secs,
    }
}

/// The stderr line of an idle stop, naming the window that ended the job.
fn idle_stop_note(window: u64) -> String {
    format!("\nyard: the harness gave no output for {window} s and was stopped\n")
}

/// Forward a pin without leaking the supervisor's PATH to unpinned jobs.
/// Fiber keeps its initial environment across resumes, so its session link
/// points through the current job's tools link, not directly to a version.
fn pinned_tools_env(
    get: impl Fn(&str) -> Option<String>,
    fiber_mark: Option<&Path>,
) -> io::Result<Vec<(String, String)>> {
    let Some(tools) = get("YARD_TOOLS") else {
        return Ok(Vec::new());
    };
    let original = Path::new(&tools);
    let session_link = fiber_mark.map(|mark| mark.join("fiber-tools"));
    if let Some(link) = &session_link {
        crate::worker::tools::replace_link(original, link)?;
    }
    let effective = session_link.as_deref().unwrap_or(original);
    let mut env = vec![(
        "YARD_TOOLS".into(),
        effective.to_string_lossy().into_owned(),
    )];
    if let Some(path) = get("PATH") {
        let path = if session_link.is_some() {
            let entries = std::env::split_paths(&path).map(|entry| {
                if entry == original.join("bin") {
                    effective.join("bin")
                } else {
                    entry
                }
            });
            std::env::join_paths(entries)
                .map_err(io::Error::other)?
                .to_string_lossy()
                .into_owned()
        } else {
            path
        };
        env.push(("PATH".into(), path));
    }
    if let Some(value) = get("PYTHONDONTWRITEBYTECODE") {
        env.push(("PYTHONDONTWRITEBYTECODE".into(), value));
    }
    Ok(env)
}

/// Run the job in `dir` on its builtin harness and return how it ended, as
/// `exit` records it: `0` when the harness ran to its end (the record
/// says how it went), [`TIMED_OUT`], [`LOST`] or [`STOPPED`].
/// With `lease`, the host's lease file is read every so often, the duration
/// beside it, and a lease that has ended stops the job as [`LOST`].
/// With `own_uid_sends` a `send` on `ctl` is taken from the supervisor's
/// own user too. With `send_socket` the supervisor listens there as well,
/// for a worker that cannot enter the job's directory. With `sender_uid` a
/// `send` on either is taken from that user alone.
pub(crate) fn run(
    dir: &Path,
    lease: Option<(&Path, Duration)>,
    job_timeout: Option<Duration>,
    own_uid_sends: bool,
    send_socket: Option<&Path>,
    sender_uid: Option<u32>,
) -> io::Result<String> {
    let text = fs::read_to_string(dir.join(ORDER))?;
    let order: Order = serde_json::from_str(&text).map_err(|e| invalid(format!("{ORDER}: {e}")))?;
    let picked = order
        .harness
        .as_ref()
        .ok_or_else(|| invalid("the order names no harness".into()))?;
    let driver = harness::Driver::named(&picked.name)
        .ok_or_else(|| invalid(format!("yard has no driver for harness {:?}", picked.name)))?;
    let resume = match &order.resume {
        Some(from) => {
            let path = dir.with_file_name(from).join(SESSION);
            match (fs::read_to_string(&path), &order.resume_session) {
                (Ok(id), _) => Some(id.trim().to_string()),
                (Err(_), Some(id)) => Some(id.clone()),
                (Err(e), None) => return Err(invalid(format!("{}: {e}", path.display()))),
            }
        }
        None => None,
    };
    // The resumed session runs at the model and effort its job was ordered
    // with: each resume switches it to its own order's, or skips the switch
    // when that is the same (t-1165).
    let resume_same_level = order.resume.as_ref().is_some_and(|from| {
        ordered(&dir.with_file_name(from))
            .is_some_and(|was| same_level(was.harness.as_ref(), picked))
    });
    if order.kind == super::JobKind::Activation {
        // Hooks live in the activation worktree rather than in the order.
        // Treat any nonempty hooks object as material that must not be lost.
        let hook_file = order.worktree.join(crate::activations::HOOK_SETTINGS);
        let hooks = match fs::read_to_string(&hook_file) {
            Ok(text) => {
                let settings: Value = serde_json::from_str(&text)
                    .map_err(|e| invalid(format!("activation hooks: {e}")))?;
                settings.get("hooks").is_some_and(|hooks| {
                    hooks.as_object().is_none_or(|entries| !entries.is_empty())
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        driver
            .role_capabilities()
            .check(
                &picked.name,
                harness::RoleMaterial {
                    system_text: order.system.is_some(),
                    rules: order.auto_mode_settings.is_some(),
                    hooks,
                    environment: true,
                },
            )
            .map_err(invalid)?;
        // Capability declarations do not enable a role launch: the driver
        // has to have one.
        if !matches!(
            driver,
            harness::Driver::Claude
                | harness::Driver::Grok
                | harness::Driver::Fiber
                | harness::Driver::Antigravity
        ) {
            return Err(invalid(format!(
                "{} cannot start an activation yet",
                picked.name
            )));
        }
    }
    let fiber_mark = if driver == harness::Driver::Fiber {
        let from = order.resume.as_ref().map(|from| dir.with_file_name(from));
        record_fiber_mark(dir, from.as_deref())?
    } else {
        None
    };
    let mut spec = harness_spec(
        dir,
        &order,
        picked,
        driver,
        fiber_mark.as_deref().map(Path::new),
        resume,
        resume_same_level,
        job_timeout,
    )?;
    // An activation on Claude Code starts with none of the startup
    // material a role does not use, and its fixed part in the system
    // prompt, which Claude Code caches across sessions; another harness
    // gets the fixed part first in its prompt (`docs/design/harness.md`,
    // "An activation's launch").
    if order.kind == super::JobKind::Activation && driver == harness::Driver::Claude {
        let policy = order.policy.clone().unwrap_or_default();
        let system_file = match &order.system {
            _ if policy.system.is_some() => policy.system,
            Some(text) => {
                let path = dir.join(SYSTEM_PROMPT);
                fs::write(&path, text)?;
                Some(path)
            }
            None => None,
        };
        let settings_file = match &order.auto_mode_settings {
            _ if policy.settings.is_some() => {
                spec.keep_days = None;
                policy.settings
            }
            Some(text) => {
                let path = dir.join(SETTINGS);
                fs::write(&path, settings_text(text, order.session_keep_days)?)?;
                // The file holds the retention setting: one `--settings`.
                spec.keep_days = None;
                Some(path)
            }
            None => None,
        };
        spec.startup = Some(harness::Startup {
            one_shot: order.warm_up,
            tools: order.role_tools.clone(),
            system_file,
            settings_file,
        });
    } else {
        if let Some(text) = &order.system {
            spec.prompt = format!("{text}{}", spec.prompt);
        }
        // These role launches take nothing but the fact that they are one.
        let marked = matches!(
            driver,
            harness::Driver::Grok | harness::Driver::Fiber | harness::Driver::Antigravity
        );
        if order.kind == super::JobKind::Activation && marked {
            spec.startup = Some(harness::Startup::default());
        }
    }
    if order.kind == super::JobKind::Activation && driver == harness::Driver::Fiber {
        let from = order.resume.as_ref().map(|from| dir.with_file_name(from));
        let session = fiber_env::lead_to(dir, from.as_deref())?.ok_or_else(|| {
            invalid("the resumed Fiber session has no activation environment".into())
        })?;
        let activation = order
            .env
            .iter()
            .find(|(name, _)| name == "YARD_ACTIVATION")
            .map(|(_, value)| value.as_str());
        fiber_role_env(dir, &session, activation, &|name| std::env::var(name).ok())?;
        spec.env.push((
            "BASH_ENV".into(),
            session.join("role-env").display().to_string(),
        ));
    }
    // A lane's session compacts at its node's window, where the harness
    // takes one (`docs/design/pipeline.md`, section 4): Claude Code in its
    // environment, Fiber in its settings (`compact_tokens` above).
    if let Some(window) = order
        .compact_window_tokens
        .and_then(|tokens| driver.compact_window(tokens))
    {
        spec.env.push(window);
    }
    // What a Fiber session starts is known by this mark at the job's end.
    if let Some(mark) = fiber_mark {
        spec.env.push((FIBER_MARK.into(), mark));
    }
    File::create(dir.join("stdout"))?;
    File::create(dir.join("stderr"))?;
    // In the job's own log, so that a variable it lacks is easy to find.
    let dropped = harness::env::dropped(spec.driver, &spec.env);
    if !dropped.is_empty() {
        let note = format!(
            "yard: environment variables not passed to the harness: {}\n",
            dropped.join(", ")
        );
        supervise::append(&dir.join("stderr"), &note)?;
    }
    let mut events = OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join(EVENTS))?;

    let redactor = redactor(&order, picked)?;
    let mut log = session_log::Writer::new(redactor.clone(), picked.session_log.clone());
    // Only the process that launched this supervisor may ask it to scrub a
    // handoff. The job can reach `ctl`, but cannot forge a Unix peer PID.
    // If the parent is restarted the check fails closed.
    let parent = unsafe { libc::getppid() };

    let handle = Handle::default();
    // A Fiber session runs below the shared hub, out of this process's
    // reach: its driver closes it, and what it started is ended by the
    // session's mark ([`end_fiber`], t-1762). Every other harness runs below
    // this process, which ends all the job started (t-1757).
    let ends_all = driver != harness::Driver::Fiber && leads_session();
    if ends_all {
        adopt_orphans();
        mark_started(dir);
        spec.env
            .push((CHECK_ID.into(), dir.to_string_lossy().into_owned()));
    }
    let lost = Arc::new(AtomicBool::new(false));
    if let Some((lease, every)) = lease {
        let (lease, handle, lost) = (lease.to_path_buf(), handle.clone(), Arc::clone(&lost));
        thread::spawn(move || {
            loop {
                if supervise::lease_past(&lease) {
                    lost.store(true, Ordering::SeqCst);
                    handle.stop();
                    return;
                }
                thread::sleep(every);
            }
        });
    }
    let refused = Arc::new(AtomicU32::new(0));
    let senders = match sender_uid {
        Some(uid) => Senders::Only(uid),
        None if own_uid_sends => Senders::Any,
        None => Senders::Others,
    };
    listen(
        dir,
        &dir.join(CTL),
        &handle,
        senders,
        &refused,
        &redactor,
        parent,
    );
    if let Some(path) = send_socket {
        if let Some(parent) = path.parent() {
            let _ = make_dir(parent);
        }
        listen(dir, path, &handle, senders, &refused, &redactor, parent);
    }

    let session = dir.join(SESSION);
    // The first write that failed, such as for a full disk: the run goes on
    // so its usage is kept, but it does not end as a success, since a
    // resume would find no session or an account short of turns.
    let mut unwritten: Option<io::Error> = None;
    // The compactions the stream showed, and the context the newest turn
    // read: `yardd` stops a compaction `restore` did not record, and does
    // not resume a session past half its window when no hooks run
    // (`docs/design/roles.md`, section 10). The event of a repeated message
    // carries only what grew, so the context is the last turn's whole count
    // from the finished run; one a compaction followed is the context
    // after it.
    let mut compactions = 0u32;
    let mut repeated = repeated_error::RepeatedError::default();
    let mut after_compaction: Option<u64> = None;
    // A session that does not get the job's environment is told in its
    // prompt how to end the job; the token stays in a file it is pointed at.
    let token = dir.join(TOKEN_FILE);
    if !picked.carries_env {
        // The supervisor runs as `yardd supervise` when yardd launched it,
        // and `job end` is a command of the `yard` CLI beside it.
        let yard = crate::ports::git::live::cli_binary(&std::env::current_exe()?);
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        // A new Fiber session is given what its `yard` needs when it
        // starts; a resumed one has it only when its record says so.
        let session = match driver == harness::Driver::Fiber && var("YARD_JOB").is_some() {
            true => {
                let from = order.resume.as_ref().map(|from| dir.with_file_name(from));
                fiber_env::lead_to(dir, from.as_deref())?
            }
            false => None,
        };
        let template = order.ending.as_deref();
        if let Some(Ending { rules, job, env }) =
            ending(dir, &var, &yard, template, session.as_deref())?
        {
            spec.env.extend(env);
            // The static rules go before the brief, so they share its
            // prefix across tickets; the job's own facts and commands go
            // last (t-1079).
            spec.prompt = match rules.is_empty() {
                true => format!("{}\n\n{job}", spec.prompt.trim_end()),
                false => format!("{rules}\n\n{}\n\n{job}", spec.prompt.trim_end()),
            };
        }
    }
    // The foreground rule goes on every harness and comes first: it is the
    // same for every job, so prompts share it as a cached prefix, and the
    // job's own lines, the ending's among them, come after it
    // (`docs/design/harness.md`, section 1; t-1079).
    if let Some(section) = order.every_job.as_deref() {
        spec.prompt = format!("{}\n\n{}", section.trim_end(), spec.prompt);
    }
    // Where the worktree was before the session: a head that moved is a
    // commit the job made, which the format run amends.
    let started = order
        .format
        .as_ref()
        .and_then(|_| super::format::head(&order.worktree));
    // A harness that keeps the person's messages whole through a compaction
    // still holds the ticket: putting it back would pile up a copy each time
    // (`docs/design/harness.md`, section 1).
    let restore = order
        .restore
        .as_deref()
        .filter(|_| !driver.keeps_person_messages())
        .map(restored);
    // The order's token limit: once the turns' input plus output reach it,
    // the run is stopped (a summary job's reserve, console-api.md).
    let mut used = 0u64;
    let mut over_limit = None;
    let began = Instant::now();
    let reaper = ends_all.then(|| {
        let handle = handle.clone();
        Reaper::start(dir.to_path_buf(), handle)
    });
    let finished = harness::run(&spec, &handle, &mut |event| {
        // After a compaction the brief is put back: what a summary may not
        // paraphrase. It is given as any message sent to the run is, and
        // nobody waits for its answer here, in the stream's own thread.
        if let (Event::Compacted { .. }, Some(restore)) = (event, &restore) {
            drop(handle.post(restore));
        }
        repeated.watch(event, now_ms());
        match event {
            Event::Session(id) => {
                if let Err(error) = supervise::write_atomic(&session, id) {
                    unwritten.get_or_insert(error);
                }
            }
            Event::Usage(usage) => {
                after_compaction = None;
                used += usage.input + usage.output;
                if let Some(limit) = order.token_limit
                    && used >= limit
                    && over_limit.is_none()
                {
                    over_limit = Some((used, limit));
                    handle.stop();
                }
            }
            Event::Compacted { after, .. } => {
                compactions += 1;
                after_compaction = Some(*after);
            }
            _ => {}
        }
        if let Some(line) = log.line(event, now_ms())
            && let Err(error) = writeln!(events, "{line}")
        {
            unwritten.get_or_insert(error);
        }
    });
    if let Some(reaper) = reaper {
        reaper.stop();
    }
    // Before the format step, so nothing the job left still writes to its
    // worktree.
    let mut left = match ends_all {
        true => end_started(dir, true, Some(began.elapsed()), Some(&order.worktree)),
        false if driver == harness::Driver::Fiber => end_fiber(dir),
        false => None,
    };
    let turn = &finished.last.last_turn;
    let turn = turn.input + turn.cache_read + turn.cache_write;
    let last_context = after_compaction.or((turn > 0).then_some(turn));
    let _ = fs::remove_file(dir.join(CTL));
    // A token left on disk is noted in stderr. A job dir with an `exit` and
    // a token file has not ended: the runner's wait, the worker's listing,
    // its `fail` and its restart each retry the removal before taking the
    // job as ended.
    let kept = remove_token(dir).err();
    // The path leads to a dir with no token now: a failure is only noted.
    if let Err(error) = fiber_env::release(dir) {
        let note = format!("yard: could not remove the Fiber session's path: {error}\n");
        let _ = supervise::append(&dir.join("stderr"), &note);
    }
    if let Some(path) = send_socket {
        let _ = fs::remove_file(path);
    }

    let lost = lost.load(Ordering::SeqCst);
    let mut errors = finished.last.stderr.clone();
    if let Some(error) = &finished.last.error {
        errors.push_str(&format!("\n{error}\n"));
    }
    let limit = job_timeout.unwrap_or_default();
    let note = match finished.last.ended {
        Ended::Exited => None,
        Ended::Stopped if lost => {
            Some("\nyard: the host's lease with yardd ended, so the job was stopped\n".to_string())
        }
        Ended::Stopped if over_limit.is_some() => {
            over_limit.map(|(used, limit)| format!("\n{}\n", limit_note(used, limit)))
        }
        Ended::Stopped => Some("\nyard: the job was stopped\n".to_string()),
        Ended::Idle => Some(idle_stop_note(spec.idle.as_secs())),
        Ended::ToolIdle => Some(format!(
            "\nyard: a tool gave no output for {} s and the harness was stopped\n",
            picked.tool_idle_secs
        )),
        Ended::TimedOut => {
            let waited = slot_waits::total(&dir.join(slot_waits::DIR));
            Some(format!("\n{}", supervise::timeout_note(limit, waited)))
        }
    };
    if let Some(note) = &note {
        errors.push_str(note);
    }
    if let Some(in_flight) = &finished.last.in_flight {
        let detail = match in_flight {
            harness::InFlight::ToolCall { name } => format!("a tool call `{name}`"),
            harness::InFlight::ModelRequest {
                after_tool: Some(name),
            } => {
                format!("a model request, after the tool call `{name}` completed")
            }
            harness::InFlight::ModelRequest { after_tool: None } => "a model request".into(),
            harness::InFlight::Neither => "neither a model request nor a tool call".into(),
        };
        errors.push_str(&format!("In flight: {detail}.\n"));
    }
    let output_redactor = super::output::Redactor::new(
        session_log::secret_values(order.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .into_iter()
            .chain(order.token.iter().map(|token| token.0.clone())),
    )?;
    // A session that ran to its end, or was stopped idle after it (an idle
    // end writes exit 0 and its handoff decides the job, so yard commits its
    // change as an exited one's), has its change formatted before yard
    // commits it; a failed run leaves one line in the job's log (t-1226).
    if let (Some(command), Ended::Exited | Ended::Idle | Ended::ToolIdle) =
        (&order.format, finished.last.ended)
    {
        if let Some(line) = super::format::run(
            command,
            &order.worktree,
            started.as_deref(),
            super::format::FORMAT_TIMEOUT,
            ends_all.then_some(dir),
        ) {
            let line = output_redactor.text(&line);
            errors.push_str(&format!("\n{line}\n"));
            if let Err(error) = super::format::keep_note(dir, &line) {
                unwritten.get_or_insert(error);
            }
        }
        // What the formatter left goes too, whether or not it failed; the
        // second look also names what the first did, if it still runs.
        if ends_all {
            left = end_started(dir, true, Some(began.elapsed()), Some(&order.worktree));
        }
    }
    if let Some(left) = &left {
        errors.push_str(&format!("\nyard: {left}\n"));
    }
    if let Some(error) = &kept {
        errors.push_str(&format!(
            "\nyard: could not remove {}: {error}\n",
            token.display()
        ));
    }
    supervise::append(&dir.join("stderr"), &output_redactor.text(&errors))?;
    let mut saved_record = record(
        &finished,
        &picked.name,
        refused.load(Ordering::SeqCst),
        compactions,
        last_context,
        repeated.seen_at,
    );
    output_redactor.value(&mut saved_record);
    supervise::write_atomic(&dir.join(RECORD), &saved_record.to_string())?;
    let outcome = json!({"status": finished.status, "ended": ended_name(finished.last.ended),
        "limit": finished.last.limit, "retries": finished.retries});
    let end = log.end(now_ms(), outcome, finished.last.error.as_deref());
    if let Err(error) = writeln!(events, "{end}") {
        unwritten.get_or_insert(error);
    }
    let ended = match finished.last.ended {
        Ended::Stopped if lost => LOST.to_string(),
        Ended::Stopped => STOPPED.to_string(),
        Ended::TimedOut => {
            let waited = slot_waits::total(&dir.join(slot_waits::DIR));
            let note = supervise::timeout_note(limit, waited);
            supervise::write_atomic(&dir.join(TIMED_OUT), &note)?;
            TIMED_OUT.to_string()
        }
        _ => "0".to_string(),
    };
    match unwritten {
        Some(error) if ended == "0" => Err(io::Error::new(
            error.kind(),
            format!("the job's own files could not be written: {error}"),
        )),
        _ => Ok(ended),
    }
}

/// The note a job stopped at its order's token limit ends with.
/// The order in a job's dir, when it is there and reads.
fn ordered(dir: &Path) -> Option<Order> {
    let text = fs::read_to_string(dir.join(ORDER)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Whether a session last run as `was` is already at `now`'s model and
/// effort, so resuming it as `now` needs no switch. An order that names no
/// harness is not known to be.
fn same_level(was: Option<&super::live::HarnessOrder>, now: &super::live::HarnessOrder) -> bool {
    let effort = |e: &Option<String>| e.clone().filter(|e| !e.is_empty());
    was.is_some_and(|was| {
        was.name == now.name && was.model == now.model && effort(&was.effort) == effort(&now.effort)
    })
}

pub(crate) fn limit_note(used: u64, limit: u64) -> String {
    format!("yard: the job used {used} tokens, reaching its limit of {limit}, and was stopped")
}

/// The message that puts a lane's brief back into its session after the
/// harness compacted it.
pub(crate) fn restored(brief: &str) -> String {
    format!(
        "Your context was just compacted. What follows is put back word for word, since a \
         summary may not paraphrase it. Go on with the work where you were.\n\n{}",
        brief.trim()
    )
}

/// Whether a `kind` job reports through a final `STATUS:` line: every job
/// but a role activation and one that ends through `yard job end`, a kind
/// whose form is its result run with the lane's token (`YARD_TOKEN`, read
/// by `var` from the supervisor's environment). Such a job's harness adds
/// no status instruction and reads no line: a clean end with no form
/// recorded is `no_result` whatever the line says, and an activation's end
/// reason comes from the store, its exit and the clock
/// (`docs/design/harness.md`, section 1; roles.md section 3).
fn reports_status(kind: super::JobKind, var: &dyn Fn(&str) -> Option<String>) -> bool {
    if kind == super::JobKind::Activation {
        return false;
    }
    let token = var("YARD_TOKEN").is_some_and(|token| !token.is_empty());
    !(token && crate::conductor::ends_by_form(kind))
}

/// The ending of a job whose session does not get its environment.
#[derive(Debug, PartialEq)]
struct Ending {
    /// The template's text that goes before the brief.
    rules: String,
    /// The job's own text, which goes after it.
    job: String,
    /// What the session's environment is given when it starts.
    env: Vec<(String, String)>,
}

/// What a session that does not get the job's environment is told so it
/// can end its job (`docs/design/harness.md`, section 1): the `yard`
/// program, the job's key (`YARD_JOB`), the one command that ends the job
/// and the one that runs a build in a slot (`yard slot run`). Both need how
/// to reach `yardd` (`YARD_URL`, else `YARD_CONFIG`), the file the lane's
/// token (`YARD_TOKEN`) is written to here, mode 0600, the job's worktree
/// and its slot waits. With `session`, the conversation path of a session
/// that was started with those (`fiber_env.rs`), they are its environment
/// and the commands are plain; without it, the commands set them. `var`
/// reads the supervisor's environment. The token's value is never in the
/// text or the pairs. `template` is the order's `ending` brief
/// (`briefs/ending.md`) with `{{facts}}`, `{{command}}` and `{{build}}`
/// filled in. `None` for a job with no key, such as an activation.
fn ending(
    dir: &Path,
    var: &dyn Fn(&str) -> Option<String>,
    yard: &Path,
    template: Option<&str>,
    session: Option<&Path>,
) -> io::Result<Option<Ending>> {
    let Some(key) = var("YARD_JOB") else {
        return Ok(None);
    };
    let template = template.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the order carries no ending brief for a session without the job's environment",
        )
    })?;
    let mut facts = vec![
        format!("- the `yard` program: `{}`", yard.display()),
        format!("- this job's key: `{key}`"),
    ];
    // What the commands need, and the facts that name it.
    let mut set: Vec<(&str, String)> = Vec::new();
    let mut named = Vec::new();
    let url = var("YARD_URL");
    let socket = url.as_deref() == Some(super::live::SOCKET_URL);
    if let Some(url) = url.filter(|_| !socket) {
        named.push(format!("- yardd's address: `{url}`"));
        set.push(("YARD_URL", url));
    } else if let Some(config) = var("YARD_CONFIG") {
        named.push(format!("- yard's config, which names yardd: `{config}`"));
        set.push(("YARD_CONFIG", config));
        if socket {
            set.push(("YARD_URL", super::live::SOCKET_URL.to_string()));
        }
    }
    if let Some(token) = var("YARD_TOKEN") {
        write_private(&dir.join(TOKEN_FILE), &token)?;
        let file = session.unwrap_or(dir).join(TOKEN_FILE);
        let shown = file.display().to_string();
        named.push(format!("- the file that holds this job's token: `{shown}`"));
        set.push(("YARD_TOKEN_FILE", shown));
    }
    // The form check of `yard job end` needs the job's worktree.
    if let Some(worktree) = var("YARD_WORKTREE") {
        set.push(("YARD_WORKTREE", worktree));
    }
    // Where `slot run` records its waits, which the job's timeout leaves out.
    if let Some(waits) = var(slot_waits::ENV) {
        let waits = match session {
            Some(session) => session.join(slot_waits::DIR).display().to_string(),
            None => waits,
        };
        set.push((slot_waits::ENV, waits));
    }
    if let Some(session) = session.filter(|_| fiber_env::has_slot_file(dir)) {
        set.push((
            fiber_env::SLOT_ENV,
            session.join(fiber_env::SLOT_FILE).display().to_string(),
        ));
    }
    let program = quote(&yard.display().to_string());
    let (yard_with, env) = match session {
        Some(_) => {
            // Empty, so a token the hub's own environment holds is unset.
            set.push(("YARD_TOKEN", String::new()));
            let env = set.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            (program, env)
        }
        None => {
            facts.extend(named);
            let pairs: Vec<String> = set
                .iter()
                .map(|(name, value)| match value.as_str() {
                    super::live::SOCKET_URL => format!("{name}={value}"),
                    _ => format!("{name}={}", quote(value)),
                })
                .collect();
            let with = format!(
                "env -u YARD_CONFIG -u YARD_TOKEN {} {program}",
                pairs.join(" ")
            );
            (with, Vec::new())
        }
    };
    // Which of the template's two wordings holds for this session.
    let about = match session {
        Some(_) => "",
        None => {
            "This session does not get the job's environment, so `yard job end` and \
             `yard slot run` cannot find the job or its token by itself. "
        }
    };
    let command = format!(
        "{yard_with} job end <outcome> --job {} --form - <<'EOF'",
        quote(&key)
    );
    let build = if session.is_some() && fiber_env::has_slot_file(dir) {
        format!("{yard_with} slot run -- <command>")
    } else {
        format!("{yard_with} slot run --job {} -- <command>", quote(&key))
    };
    // The template's text before `## Ending this job` is the same for every
    // job; a template with no such heading, such as a repo's own, is all
    // job text.
    let (rules, job) = template
        .find(ENDING_JOB)
        .map_or(("", template), |at| template.split_at(at));
    let fill = |text: &str| {
        crate::briefs::fill(
            text,
            &[
                ("facts", &facts.join("\n")),
                ("command", &command),
                ("build", &build),
                ("about", about),
            ],
        )
        .trim_end()
        .to_string()
    };
    Ok(Some(Ending {
        rules: fill(rules),
        job: fill(job),
        env,
    }))
}

/// Prepare the private environment sourced by Fiber's noninteractive shells.
/// The hub sees only the conversation path, never either identity value.
fn fiber_role_env(
    dir: &Path,
    session: &Path,
    activation: Option<&str>,
    var: &dyn Fn(&str) -> Option<String>,
) -> io::Result<()> {
    let mut script = String::from(
        "unset YARD_TOKEN YARD_TOKEN_FILE YARD_ACTIVATION YARD_URL YARD_CONFIG\nexport YARD_FIBER_ROLE=1\n",
    );
    if let Some(id) = activation {
        let token = var("YARD_TOKEN")
            .filter(|token| !token.is_empty())
            .ok_or_else(|| invalid("Fiber activation has no token".into()))?;
        write_private(&dir.join(TOKEN_FILE), &token)?;
        let file = quote(&session.join(TOKEN_FILE).display().to_string());
        script.push_str(&format!("[ -s {file} ] || exit 1\nYARD_TOKEN=$(< {file})\nexport YARD_TOKEN\nexport YARD_ACTIVATION={}\n", quote(id)));
    }
    for name in ["YARD_URL", "YARD_CONFIG"] {
        if let Some(value) = var(name).filter(|value| !value.is_empty()) {
            script.push_str(&format!("export {name}={}\n", quote(&value)));
        }
    }
    write_private(&dir.join("role-env"), &script)
}

/// Remove the token file from the job dir `dir`; there being none is not an
/// error.
pub(crate) fn remove_token(dir: &Path) -> io::Result<()> {
    match fs::remove_file(dir.join(TOKEN_FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            #[cfg(test)]
            note_failed_removal(dir);
            Err(error)
        }
        _ => Ok(()),
    }
}

/// How many removals of the token file in `dir` have failed, for a test to
/// wait on a retry it cannot see otherwise.
#[cfg(test)]
pub(crate) fn failed_removals(dir: &Path) -> u64 {
    FAILED_REMOVALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(dir)
        .copied()
        .unwrap_or(0)
}

#[cfg(test)]
fn note_failed_removal(dir: &Path) {
    *FAILED_REMOVALS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(dir.to_path_buf())
        .or_default() += 1;
}

#[cfg(test)]
static FAILED_REMOVALS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, u64>>,
> = std::sync::LazyLock::new(Default::default);

/// `text` quoted for a POSIX shell.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Write `text` to `path`, readable and writable by its owner only. A file
/// left there before is replaced, so the mode is always this one. A write
/// that fails part way removes the file, so no part of `text` stays.
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    write_private_with(path, |file| file.write_all(text.as_bytes()))
}

/// [`write_private`], with `write` filling the new file.
fn write_private_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    write(&mut file).map_err(|error| match fs::remove_file(path) {
        Ok(()) => error,
        Err(removal) => io::Error::new(
            error.kind(),
            format!(
                "{error}, and {} could not be removed: {removal}",
                path.display()
            ),
        ),
    })
}

/// What the session writer and the parent-only handoff scrubber remove secrets with.
fn redactor(
    order: &Order,
    picked: &super::live::HarnessOrder,
) -> io::Result<session_log::Redactor> {
    // `vars` would panic on a value that is not UTF-8: such a one is skipped.
    let own: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let mut secrets = session_log::secret_values(
        own.iter()
            .chain(order.env.iter())
            .map(|(name, value)| (name.as_str(), value.as_str())),
    );
    secrets.extend(super::output::inventory());
    if let Some(token) = &order.token {
        secrets.push(token.0.clone());
    }
    let home = std::env::var("HOME").ok();
    let mut rules = picked.session_log.clone();
    rules.remove.push(r"yard_[a-z]+_[a-z2-7]{52}".into());
    session_log::Redactor::new(&rules, secrets, home)
        .map_err(|_| io::Error::other(crate::values::redact::RemoverFailed))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn ended_name(ended: Ended) -> &'static str {
    match ended {
        Ended::Exited => "exited",
        Ended::Stopped => "stopped",
        Ended::Idle => "idle",
        Ended::ToolIdle => "tool_idle",
        Ended::TimedOut => "timeout",
    }
}

/// The result as `record.json` keeps it. Its text is the final text alone;
/// a Fiber hub connection error is kept separately for the job failure.
fn record(
    finished: &Finished,
    harness: &str,
    sends_refused: u32,
    compactions: u32,
    last_context: Option<u64>,
    repeated_error_at: Option<i64>,
) -> Value {
    let usage = &finished.usage;
    let helper_error = (harness == "fiber" && finished.last.ended == Ended::Exited)
        .then_some(finished.last.error.as_deref())
        .flatten()
        .filter(|error| {
            error.starts_with("cannot connect to hub socket")
                || error.contains("; last reconnect error: cannot connect to hub socket")
        });
    json!({
        "status": finished.status,
        "result": {
            "status": finished.status,
            "text": finished.last.text,
            "usage": {
                "inputTokens": usage.input,
                "outputTokens": usage.output,
                "cacheReadTokens": usage.cache_read,
                "cacheWriteTokens": usage.cache_write,
            },
            "costUsd": finished.cost_usd,
            "costEstimated": finished.cost_estimated,
        },
        "yard": {
            "sessionId": finished.last.session_id,
            "harness": harness,
            "deniedEnding": finished.last.denied_ending,
            "harnessVersion": finished.last.version,
            "modelReported": finished.last.model,
            "retries": finished.retries,
            "sendsRefused": sends_refused,
            "compactions": compactions,
            "lastContext": last_context,
            "repeatedErrorAt": repeated_error_at,
            // Only Claude Code says which messages it took.
            "ownerUnread": (harness == "claude").then_some(finished.last.owner_unread),
            "cut": cut(finished),
            "ended": ended_name(finished.last.ended),
            "inFlight": finished.last.in_flight,
            "cleanExit": finished.last.clean_exit,
            "exitCode": finished.last.exit_code,
            "limit": finished.last.limit,
            "error": finished.last.error.is_some(),
            "helperConnectionError": helper_error,
        },
    })
}

/// How `record`'s harness ended when it did not end well, for a job's
/// `reason` (`docs/design/pipeline.md`, "Why a job failed"): `cut`, `idle`,
/// `tool_idle`, `limit`, `exit <n>`, `signal` or `harness error`. `None`
/// for a clean end, and for a record that predates these fields.
pub(crate) fn failure_in(record: &Value) -> Option<String> {
    let yard = record.get("yard")?;
    let flag = |name: &str| yard.get(name).and_then(Value::as_bool);
    if cut_in(record) {
        return Some("cut".to_string());
    }
    match yard.get("ended").and_then(Value::as_str) {
        Some("exited") | None => {}
        Some(ended) => return Some(ended.to_string()),
    }
    if flag("limit") == Some(true) {
        return Some("limit".to_string());
    }
    if let Some(error) = yard.get("helperConnectionError").and_then(Value::as_str) {
        return Some(format!("helper connection: {error}"));
    }
    if flag("cleanExit") == Some(false) {
        return Some(match yard.get("exitCode").and_then(Value::as_i64) {
            Some(code) => format!("exit {code}"),
            None => "signal".to_string(),
        });
    }
    (flag("error") == Some(true)).then(|| "harness error".to_string())
}

/// Whether the harness's process died with no result of its own: it exited
/// unclean, by itself, and its stream gave no result line (a kill, an
/// out-of-memory stop). An error the harness reported, a limit, a stop and a
/// timeout are not this.
fn cut(finished: &Finished) -> bool {
    let last = &finished.last;
    last.ended == Ended::Exited
        && !last.clean_exit
        && last.error.as_deref() == Some(harness::claude::NO_RESULT)
}

/// Whether `record` says its job's harness process was cut short ([`cut`]).
pub(crate) fn cut_in(record: &Value) -> bool {
    record.pointer("/yard/cut").and_then(Value::as_bool) == Some(true)
}

/// Make `dir` for the send sockets: mode 0750, so the worker's group
/// enters it and no one else does. An existing one is left as it is.
fn make_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o750)
        .create(dir)
}

/// Listen on the socket `path` for the run's life. A connection is read
/// here, in the order it was accepted, so messages are given to the harness
/// in the order they were written; a `send` is then answered on its own
/// thread, once it can be. A socket that cannot be made, such as for a path
/// too long for one, is noted in `supervise.log`: the runner then stops the
/// job by its session, as for a check, and no message reaches it.
fn bind_listener(
    path: &Path,
    mut bind: impl FnMut(&Path) -> io::Result<UnixListener>,
) -> io::Result<UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    static NEXT_SOCKET: AtomicU32 = AtomicU32::new(0);
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("socket has no parent"))?;
    if path.file_name().is_none_or(|name| name.len() < 3) {
        return Err(io::Error::other("socket name is too short"));
    }
    let _ = fs::remove_file(path);
    // Hidden, fixed-width names cannot be mistaken for job keys and do not
    // lengthen even the supervisor's short `ctl` socket path. Never unlink
    // a collision: another supervisor may be publishing there.
    let start = NEXT_SOCKET.fetch_add(1, Ordering::Relaxed) ^ std::process::id();
    for offset in 0..256 {
        let temporary = parent.join(format!(".{:02x}", start.wrapping_add(offset) % 256));
        let listener = match bind(&temporary) {
            Ok(listener) => listener,
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => continue,
            Err(error) => return Err(error),
        };
        let published = fs::set_permissions(&temporary, fs::Permissions::from_mode(0o660))
            .and_then(|()| fs::rename(&temporary, path));
        if published.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        published?;
        return Ok(listener);
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "no temporary socket name available",
    ))
}

fn listen(
    dir: &Path,
    path: &Path,
    handle: &Handle,
    senders: Senders,
    refused: &Arc<AtomicU32>,
    redactor: &session_log::Redactor,
    parent: libc::pid_t,
) {
    let bound = bind_listener(path, |binding| UnixListener::bind(binding));
    let listener = match bound {
        Ok(listener) => listener,
        Err(error) => {
            let note = format!("yard: no socket at {}: {error}\n", path.display());
            let _ = supervise::append(&dir.join("supervise.log"), &note);
            return;
        }
    };
    let (handle, refused, redactor) = (handle.clone(), Arc::clone(refused), redactor.clone());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // A client that connects and says nothing holds the loop only
            // this long.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            serve(stream, &handle, senders, &refused, &redactor, parent);
        }
    });
}

/// Whose `send` a supervisor takes.
#[derive(Clone, Copy)]
enum Senders {
    Any,
    /// Any user but the supervisor's own.
    Others,
    /// The user with this uid alone.
    Only(u32),
}

impl Senders {
    fn take(self, stream: &UnixStream) -> bool {
        use std::os::fd::AsRawFd;
        let peer = crate::worker::runner::peer_ids(stream.as_raw_fd());
        // SAFETY: geteuid cannot fail.
        let own = unsafe { libc::geteuid() };
        self.takes(peer.map(|(uid, _)| uid), own)
    }

    /// Whether a supervisor running as `own` takes a `send` from the user
    /// `peer`, `None` where the kernel will not name one.
    fn takes(self, peer: Option<u32>, own: u32) -> bool {
        match self {
            Senders::Any => true,
            Senders::Others => peer.is_some_and(|peer| peer != own),
            Senders::Only(uid) => peer == Some(uid),
        }
    }
}

/// Authenticate the launcher by kernel credentials, not the job's UID.
/// Unsupported platforms and a supervisor whose parent died fail closed.
#[cfg(target_os = "linux")]
fn peer_pid(stream: &UnixStream) -> Option<libc::pid_t> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: both pointers are valid for getsockopt; getppid has no preconditions.
    let ok = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        ) == 0
    };
    (ok && len as usize == std::mem::size_of::<libc::ucred>()).then_some(cred.pid)
}

#[cfg(target_os = "macos")]
fn peer_pid(stream: &UnixStream) -> Option<libc::pid_t> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: pid and len point to valid writable storage for getsockopt.
    let ok = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        ) == 0
    };
    (ok && len as usize == std::mem::size_of::<libc::pid_t>()).then_some(pid)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_launcher(stream: &UnixStream, parent: libc::pid_t) -> bool {
    // SAFETY: getppid has no preconditions.
    parent > 1 && unsafe { libc::getppid() } == parent && peer_pid(stream) == Some(parent)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn is_launcher(_: &UnixStream, _: libc::pid_t) -> bool {
    false
}

/// One line on a socket, and its answer.
fn serve(
    stream: UnixStream,
    handle: &Handle,
    senders: Senders,
    refused: &AtomicU32,
    redactor: &session_log::Redactor,
    parent: libc::pid_t,
) {
    let mut line = String::new();
    // A job may connect to this socket: cap the request before allocating it.
    // JSON escaping can expand a service request to six times its size.
    if BufReader::new(&stream)
        .take(crate::service::server::MAX_REQUEST * 6 + 4096)
        .read_line(&mut line)
        .is_err()
        || !line.ends_with('\n')
    {
        return;
    }
    let line = line.trim_end();
    let answer = if let Some(form) = line.strip_prefix("scrub-handoff ") {
        if !is_launcher(&stream, parent) {
            return;
        }
        // The JSON remains in memory until the service stores the scrubbed
        // form. Parsing first ensures escaped strings cannot hide a secret.
        let Ok(form) = serde_json::from_str::<String>(form) else {
            return;
        };
        let Ok(clean) = session_log::clean_handoff(redactor, &form) else {
            return;
        };
        if let Ok(reply) = serde_json::to_string(&clean) {
            let _ = writeln!(&stream, "{reply}");
        }
        return;
    } else if line == "stop" {
        // A job can already signal a process of its own user.
        handle.stop();
        "stopping"
    } else if let Some(text) = line.strip_prefix("send ") {
        // A message has a decision's standing: never from a job.
        if !senders.take(&stream) {
            refused.fetch_add(1, Ordering::SeqCst);
            return;
        }
        match serde_json::from_str::<String>(text) {
            Ok(text) => {
                // Accepted here, in order; answered when it can be.
                let posted = handle.post(&text);
                let _ = stream.set_read_timeout(None);
                thread::spawn(move || {
                    let answer = match posted.answer() {
                        harness::Sent::Sent => "sent",
                        harness::Sent::Held => "held",
                        harness::Sent::Ended => "ended",
                    };
                    let _ = writeln!(&stream, "{answer}");
                });
                return;
            }
            Err(_) => "unknown",
        }
    } else {
        "unknown"
    };
    let _ = writeln!(&stream, "{answer}");
}

/// Ask the launching supervisor to scrub a job-end form in memory. Failure
/// must stop the handoff: no other process has the original job's inventory.
pub(crate) fn scrub_handoff(dir: &Path, form: &str) -> io::Result<String> {
    let stream = UnixStream::connect(dir.join(CTL))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let encoded =
        serde_json::to_string(form).map_err(|_| io::Error::other("cannot encode handoff"))?;
    writeln!(&stream, "scrub-handoff {encoded}")?;
    let mut line = String::new();
    BufReader::new(&stream)
        .take(crate::service::server::MAX_REQUEST * 6 + 4096)
        .read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err(io::Error::other("supervisor did not scrub handoff"));
    }
    serde_json::from_str(&line).map_err(|_| io::Error::other("invalid supervisor handoff response"))
}

/// A message written to a supervisor's socket and not yet answered.
pub(crate) struct Posted(Option<UnixStream>);

/// Write the session of a job the message `text` on its supervisor's socket
/// `path`. The message is accepted, after every one posted before it, when
/// this returns; [`Posted::answer`] waits for the word. A job whose
/// supervisor no longer listens has ended.
pub(crate) fn post(path: &Path, text: &str) -> io::Result<Posted> {
    let stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(Posted(None));
        }
        Err(error) => return Err(error),
    };
    let text = serde_json::to_string(text).map_err(io::Error::other)?;
    writeln!(&stream, "send {text}")?;
    Ok(Posted(Some(stream)))
}

impl Posted {
    /// `sent`, `held` or `ended`. Blocks until the supervisor answers, which
    /// for `sent` is when the model was given the message.
    pub(crate) fn answer(self) -> io::Result<harness::Sent> {
        let Some(stream) = self.0 else {
            return Ok(harness::Sent::Ended);
        };
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        match line.trim() {
            "sent" => Ok(harness::Sent::Sent),
            "held" => Ok(harness::Sent::Held),
            "ended" => Ok(harness::Sent::Ended),
            "" => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the supervisor closed the send unanswered: it takes none from this user",
            )),
            other => Err(io::Error::other(format!(
                "the supervisor answered {other:?}"
            ))),
        }
    }
}

/// Give the session of the job in `dir` a message through its `ctl`, and
/// return the answer: `sent`, `held` or `ended`.
pub(crate) fn send(dir: &Path, text: &str) -> io::Result<harness::Sent> {
    post(&dir.join(CTL), text)?.answer()
}

/// Ask the supervisor of the job in `dir` to stop its run. False when it
/// does not answer.
pub(crate) fn stop(dir: &Path) -> bool {
    let Ok(stream) = UnixStream::connect(dir.join(CTL)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if writeln!(&stream, "stop").is_err() {
        return false;
    }
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).is_ok() && line.trim() == "stopping"
}

/// Input plus output over the turns the job has reported so far.
pub(crate) fn tokens_so_far(dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(dir.join(EVENTS)).ok()?;
    let mut total = None;
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if event["kind"] == "usage" {
            let count = |field: &str| event[field].as_u64().unwrap_or(0);
            total = Some(total.unwrap_or(0) + count("input") + count("output"));
        }
    }
    total
}

/// Every count over the turns the job has reported so far, from its
/// `usage` events; `None` when it reported none. What a job whose
/// supervisor died before writing `record.json` used.
pub(crate) fn usage_so_far(dir: &Path) -> Option<harness::Usage> {
    let text = fs::read_to_string(dir.join(EVENTS)).ok()?;
    let mut total: Option<harness::Usage> = None;
    for line in text.lines() {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if event["kind"] == "usage" {
            let count = |field: &str| event[field].as_u64().unwrap_or(0);
            total.get_or_insert_default().add(&harness::Usage {
                input: count("input"),
                output: count("output"),
                cache_read: count("cache_read"),
                cache_write: count("cache_write"),
            });
        }
    }
    total
}

/// The whole lines of the `events.jsonl` in `dir` from line `from` on: at
/// least one, and no more once `max` bytes are read, and whether none
/// follow them. A line still being written, with no newline yet, is left
/// for the next read, unless the job has ended (its `exit` is there, read
/// before the file): nothing more is written, so what the last line has is
/// the line. One that is not JSON keeps its number as an `unreadable`
/// event. No file is no lines.
#[cfg(test)]
pub(crate) fn read_events(dir: &Path, from: u64, max: u64) -> io::Result<(Vec<Value>, bool)> {
    let (lines, eof, _) = read_events_with_partial(dir, from, max)?;
    Ok((lines, eof))
}

/// Read a worker's next batch and report whether the running log ends in a partial line.
pub fn read_events_with_partial(
    dir: &Path,
    from: u64,
    max: u64,
) -> io::Result<(Vec<Value>, bool, bool)> {
    incremental::read(dir, from, max)
}

/// [`read_events`] from the line that starts at byte `at`, or after `skip`
/// lines from there, reading nothing before `at`. Also returns the byte where
/// the first line not returned starts. A file now shorter than `at` has no
/// lines.
pub(crate) fn read_events_at(
    dir: &Path,
    at: u64,
    skip: u64,
    max: u64,
) -> io::Result<(Vec<Value>, bool, u64)> {
    let ended = dir.join("exit").is_file();
    read_lines(dir, at, skip, max, ended)
}

fn read_lines(
    dir: &Path,
    at: u64,
    skip: u64,
    max: u64,
    ended: bool,
) -> io::Result<(Vec<Value>, bool, u64)> {
    let mut text = Vec::new();
    match fs::File::open(dir.join(EVENTS)) {
        Ok(mut file) => {
            file.seek(io::SeekFrom::Start(at))?;
            file.read_to_end(&mut text)?;
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let whole = match ended {
        true => text.len(),
        false => text
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |at| at + 1),
    };
    let mut lines = Vec::new();
    let mut bytes = 0u64;
    let mut next = at;
    let mut skipped = 0;
    for line in text[..whole].split_inclusive(|b| *b == b'\n') {
        if skipped < skip {
            skipped += 1;
            next += line.len() as u64;
            continue;
        }
        if !lines.is_empty() && bytes >= max {
            return Ok((lines, false, next));
        }
        next += line.len() as u64;
        bytes += line.len() as u64;
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        lines.push(
            serde_json::from_slice(line)
                .unwrap_or_else(|_| json!({"kind": "unreadable", "text": ""})),
        );
    }
    Ok((lines, true, next))
}

/// The result `run` kept, when it has written one.
pub(crate) fn read_record(dir: &Path) -> Option<Value> {
    let text = fs::read_to_string(dir.join(RECORD)).ok()?;
    serde_json::from_str(&text).ok()
}

/// The session id the job in `dir` ran, when its stream showed one.
pub(crate) fn session(dir: &Path) -> Option<String> {
    let id = fs::read_to_string(dir.join(SESSION)).ok()?;
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// When the job in `dir` that started at `start` is stopped: a wait for a
/// build slot is not the job's time (D-2137-1).
fn job_deadline(start: Instant, limit: Duration, dir: &Path) -> harness::Deadline {
    let waits = dir.join(slot_waits::DIR);
    harness::Deadline::extended(start + limit, move || {
        slot_waits::allowed(limit, slot_waits::total(&waits)) - limit
    })
}

/// The spec `run` starts the harness with for the job in `dir`. Its idle
/// window is the pick's `idle_secs`, plus a minute for Fiber (t-2562); the
/// stop note is built from that same spec.
#[allow(clippy::too_many_arguments)] // each is an input `run` reads or records first
fn harness_spec(
    dir: &Path,
    order: &Order,
    picked: &super::live::HarnessOrder,
    driver: harness::Driver,
    fiber_mark: Option<&Path>,
    resume: Option<String>,
    resume_same_level: bool,
    job_timeout: Option<Duration>,
) -> io::Result<harness::Spec> {
    let key = dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(harness::Spec {
        driver,
        program: picked.program.clone(),
        cwd: order.worktree.clone(),
        model: picked.model.clone(),
        effort: picked.effort.clone(),
        prompt: fs::read_to_string(dir.join("prompt.md"))?,
        env: {
            let mut env = vec![
                ("DELEGATE_JOB_ID".into(), key.clone()),
                ("DELEGATE_JOB_CHAIN".into(), key),
            ];
            env.extend(pinned_tools_env(
                |name| std::env::var(name).ok(),
                fiber_mark,
            )?);
            // The host's limit (worker.md section 6c) is in the
            // supervisor's environment. A Fiber session does not get that
            // environment, so the driver reads it here.
            if let Ok(threads) = std::env::var("RUST_TEST_THREADS") {
                env.push(("RUST_TEST_THREADS".into(), threads));
            }
            // Fiber starts with an explicit environment. A resumed session
            // keeps its original path, which leads to this job's temp dir.
            if (order.kind == super::JobKind::Activation || driver == harness::Driver::Fiber)
                && let Ok(tmp) = std::env::var("TMPDIR")
            {
                let from = order.resume.as_ref().map(|from| dir.with_file_name(from));
                let old_unrecorded = order.kind != super::JobKind::Activation
                    && from
                        .as_deref()
                        .is_some_and(|from| matches!(activation_tmp::session_path(from), Ok(None)));
                let tmp = if picked.carries_env || old_unrecorded {
                    tmp
                } else {
                    activation_tmp::lead_session_to(dir, from.as_deref(), &tmp)?
                };
                env.push(("TMPDIR".into(), tmp));
            }
            env
        },
        resume,
        idle: Duration::from_secs(idle_window(driver, picked.idle_secs)),
        tool_idle: Duration::from_secs(picked.tool_idle_secs),
        deadline: job_timeout.map(|limit| job_deadline(Instant::now(), limit, dir)),
        grace: GRACE,
        owner_messages: order.owner_messages.clone(),
        keep_days: order.session_keep_days,
        compact_tokens: order.compact_window_tokens,
        resume_same_level,
        status: reports_status(order.kind, &|name| std::env::var(name).ok()),
        startup: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fiber_hub_connection_error_is_the_job_failure() {
        let message = "cannot connect to hub socket: connection refused";
        let finished = Finished {
            last: harness::Outcome {
                error: Some(message.to_string()),
                is_error: Some(true),
                clean_exit: false,
                exit_code: None,
                ..Default::default()
            },
            status: "ERROR",
            usage: Default::default(),
            cost_usd: None,
            cost_estimated: false,
            retries: 0,
        };
        let saved = record(&finished, "fiber", 0, 0, None, None);
        let reason = failure_in(&saved).unwrap();
        assert!(reason.contains(message), "failure reason: {reason}");

        let secret = "sensitive-hub-socket-name";
        let mut with_secret = finished.clone();
        with_secret.last.error = Some(format!("cannot connect to hub socket {secret}"));
        let mut saved = record(&with_secret, "fiber", 0, 0, None, None);
        super::super::output::Redactor::new([secret.to_string()])
            .unwrap()
            .value(&mut saved);
        let reason = failure_in(&saved).unwrap();
        assert!(!reason.contains(secret));
        assert!(reason.contains("cannot connect to hub socket"));

        let other = record(&finished, "claude", 0, 0, None, None);
        assert_eq!(failure_in(&other).as_deref(), Some("signal"));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn launcher_can_scrub_a_handoff_over_the_supervisor_socket() {
        const SOCKET_ENV: &str = "YARD_TEST_SCRUB_SOCKET";
        let secret = "launcher-test-secret-without-a-shape";
        // hermetic: this variable is set only for the child by this test.
        if let Some(path) = std::env::var_os(SOCKET_ENV) {
            let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
            let (stream, _) = listener.accept().unwrap();
            let redactor = session_log::Redactor::new(
                &session_log::LogRules::default(),
                vec![secret.into()],
                None,
            )
            .unwrap();
            // SAFETY: getppid has no preconditions.
            let parent = unsafe { libc::getppid() };
            serve(
                stream,
                &Handle::default(),
                Senders::Any,
                &AtomicU32::new(0),
                &redactor,
                parent,
            );
            return;
        }
        let dir = crate::testing::TempDir::new("builtin", "launcher-scrub");
        let path = dir.join("ctl");
        let mut child = crate::testing::command(std::env::current_exe().unwrap())
            .args(["--exact", "ports::job_runner::builtin::tests::launcher_can_scrub_a_handoff_over_the_supervisor_socket"])
            .env(SOCKET_ENV, &path).stdout(std::process::Stdio::null()).spawn().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !path.exists() && std::time::Instant::now() < deadline {
            assert!(
                child.try_wait().unwrap().is_none(),
                "supervisor exited before listening"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let form = serde_json::json!({"blocked": {"command": secret}}).to_string();
        let clean = scrub_handoff(&dir, &form).unwrap();
        assert!(!clean.contains(secret));
        assert!(clean.contains("[removed:secret]"));
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn job_cannot_use_control_socket_as_a_handoff_redaction_oracle() {
        use std::net::Shutdown;
        let (mut job, supervisor) = UnixStream::pair().unwrap();
        let secret = "job-secret-not-for-the-socket";
        let redactor = session_log::Redactor::new(
            &session_log::LogRules::default(),
            vec![secret.into()],
            None,
        )
        .unwrap();
        let form = serde_json::json!({"blocked": {"command": secret}}).to_string();
        writeln!(
            job,
            "scrub-handoff {}",
            serde_json::to_string(&form).unwrap()
        )
        .unwrap();
        job.shutdown(Shutdown::Write).unwrap();
        // SAFETY: getppid has no preconditions. The peer is this process,
        // not this process's parent, as with a job reaching `ctl`.
        let parent = unsafe { libc::getppid() };
        serve(
            supervisor,
            &Handle::default(),
            Senders::Any,
            &AtomicU32::new(0),
            &redactor,
            parent,
        );
        let mut answer = String::new();
        job.read_to_string(&mut answer).unwrap();
        assert!(answer.is_empty());
    }

    #[test]
    fn fiber_activation_identity_stays_in_private_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testing::TempDir::new("fiber-role", "environment");
        let session = Path::new("/conversation/check");
        let var = |name: &str| match name {
            "YARD_TOKEN" => Some("yard_role_secret".to_string()),
            "YARD_URL" => Some("http://scratch".to_string()),
            _ => None,
        };
        fiber_role_env(&dir, session, Some("A-42"), &var).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join(TOKEN_FILE)).unwrap(),
            "yard_role_secret"
        );
        let script = fs::read_to_string(dir.join("role-env")).unwrap();
        assert!(!script.contains("yard_role_secret"));
        assert!(script.contains("/conversation/check/token"));
        assert!(script.contains("export YARD_ACTIVATION='A-42'"));
        assert!(script.contains("export YARD_URL='http://scratch'"));
        assert_eq!(
            fs::metadata(dir.join("role-env"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert!(fiber_role_env(&dir, session, Some("A-43"), &|_| None).is_err());
    }

    #[test]
    fn fiber_activation_warmup_clears_inherited_identity() {
        let dir = crate::testing::TempDir::new("fiber-role", "warmup");
        fiber_role_env(&dir, Path::new("/conversation/check"), None, &|_| None).unwrap();
        let script = fs::read_to_string(dir.join("role-env")).unwrap();
        assert!(script.starts_with("unset YARD_TOKEN YARD_TOKEN_FILE YARD_ACTIVATION"));
        assert!(!dir.join(TOKEN_FILE).exists());
    }

    #[test]
    fn send_socket_is_not_published_before_it_listens() {
        use std::os::fd::{FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;
        let root = crate::testing::TempDir::new("builtin", "socket-publish");
        let path = root.join("t-0-build-1");
        let listener = bind_listener(&path, |binding| {
            // Pause the bind between the kernel's bind and listen calls.
            let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
            assert!(fd >= 0);
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            use std::os::fd::AsRawFd;
            let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            addr.sun_family = libc::AF_UNIX as _;
            let bytes = binding.as_os_str().as_bytes();
            assert!(bytes.len() < addr.sun_path.len());
            for (slot, byte) in addr.sun_path.iter_mut().zip(bytes) {
                *slot = *byte as _;
            }
            assert_eq!(
                unsafe {
                    libc::bind(
                        fd.as_raw_fd(),
                        &addr as *const _ as *const libc::sockaddr,
                        std::mem::size_of_val(&addr) as _,
                    )
                },
                0
            );
            assert!(
                !path.exists(),
                "sender can see a socket that is not listening"
            );
            assert_eq!(unsafe { libc::listen(fd.as_raw_fd(), 8) }, 0);
            Ok(UnixListener::from(fd))
        })
        .unwrap();
        assert!(UnixStream::connect(&path).is_ok());
        drop(listener);
    }

    #[test]
    fn a_remover_that_cannot_be_built_is_told_apart_from_a_failed_job() {
        let order: Order = serde_json::from_value(json!({
            "kind": "build", "worktree": "/", "findings": [],
            "harness": {"name": "fiber", "program": "never-started", "model": "example/role", "idle_secs": 300, "tool_idle_secs": 1800},
        }))
        .unwrap();
        let mut picked = order.harness.clone().unwrap();
        picked.session_log.remove = vec!["(".to_string()];
        let error = redactor(&order, &picked).err().unwrap();
        assert!(
            error
                .get_ref()
                .is_some_and(|inner| inner.is::<crate::values::redact::RemoverFailed>()),
            "{error}"
        );
    }

    /// t-2562: at the default 300 s, the spec `run` builds for a Fiber job
    /// waits 360 s of silence and the stop note names that window; another
    /// harness keeps 300 s. Built from the spec, not the pick, so a revert
    /// to `picked.idle_secs` in `harness_spec` or in the stop note fails.
    #[test]
    fn a_fiber_job_waits_a_minute_longer_before_an_idle_stop_and_says_so() {
        let root = crate::testing::TempDir::new("builtin", "idle-window");
        let job = root.path().join("t-0-build-1");
        fs::create_dir_all(&job).unwrap();
        fs::write(job.join("prompt.md"), "subject").unwrap();
        for (name, window) in [("fiber", 360), ("claude", 300)] {
            let order: Order = serde_json::from_value(json!({
                "kind": "build", "worktree": root.path(), "findings": [],
                "harness": {"name": name, "program": "never-started", "model": "example/role", "idle_secs": 300, "tool_idle_secs": 1800},
            }))
            .unwrap();
            let picked = order.harness.as_ref().unwrap();
            let driver = harness::Driver::named(&picked.name).unwrap();
            let spec = harness_spec(&job, &order, picked, driver, None, None, false, None).unwrap();
            assert_eq!(spec.idle, Duration::from_secs(window), "{name}");
            assert_eq!(spec.tool_idle, Duration::from_secs(1800), "{name}");
            assert_eq!(
                idle_stop_note(spec.idle.as_secs()),
                format!("\nyard: the harness gave no output for {window} s and was stopped\n"),
            );
        }
    }

    #[test]
    fn pinned_tools_are_forwarded_and_follow_resumes_and_retools() {
        let root = crate::testing::TempDir::new("builtin", "fiber-tools");
        let first = root.join("first");
        let second = root.join("second");
        let v1 = root.join("v1");
        let v2 = root.join("v2");
        for dir in [&first, &second, &v1, &v2] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(v1.join("tool"), "v1").unwrap();
        fs::write(v2.join("tool"), "v2").unwrap();
        let pin1 = first.join("tools");
        let pin2 = second.join("tools");
        std::os::unix::fs::symlink(&v1, &pin1).unwrap();
        std::os::unix::fs::symlink(&v1, &pin2).unwrap();
        let values = |pin: &Path| {
            vec![
                ("YARD_TOOLS", pin.to_string_lossy().into_owned()),
                ("PATH", format!("{}:/usr/bin", pin.join("bin").display())),
                ("PYTHONDONTWRITEBYTECODE", "1".to_string()),
            ]
        };
        let initial = values(&pin1);
        let env = pinned_tools_env(
            |name| {
                initial
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.clone())
            },
            Some(&first),
        )
        .unwrap();
        let alias = first.join("fiber-tools");
        assert!(env.contains(&("YARD_TOOLS".into(), alias.to_string_lossy().into_owned())));
        assert!(env.contains(&(
            "PATH".into(),
            format!("{}:/usr/bin", alias.join("bin").display())
        )));
        assert!(env.contains(&("PYTHONDONTWRITEBYTECODE".into(), "1".into())));
        let resumed = values(&pin2);
        pinned_tools_env(
            |name| {
                resumed
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.clone())
            },
            Some(&first),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(alias.join("tool")).unwrap(), "v1");
        crate::worker::tools::replace_link(&v2, &pin2).unwrap();
        fs::remove_dir_all(&v1).unwrap();
        assert_eq!(fs::read_to_string(alias.join("tool")).unwrap(), "v2");
        let unpinned =
            pinned_tools_env(|name| (name == "PATH").then(|| "/usr/bin".into()), None).unwrap();
        assert!(unpinned.is_empty());
    }

    /// The supervisor's clock, read with no job and no time passing: a wait
    /// recorded after the launch moves it, by at most the limit.
    #[test]
    fn the_supervisors_deadline_leaves_out_slot_waits_up_to_the_limit() {
        let dir = crate::testing::TempDir::new("builtin", "deadline");
        let (start, limit) = (Instant::now(), Duration::from_secs(3600));
        let deadline = job_deadline(start, limit, &dir);
        let plain = start + limit;
        assert_eq!(deadline.instant(plain), plain);
        let waits = dir.join(slot_waits::DIR);
        std::fs::create_dir(&waits).unwrap();
        std::fs::write(waits.join("one"), "1000\n601000\n").unwrap();
        assert_eq!(deadline.instant(plain), plain + Duration::from_secs(600));
        std::fs::write(waits.join("two"), "1000000\n9000000\n").unwrap();
        assert_eq!(deadline.instant(plain), plain + limit);
    }

    /// Three users: the supervisor's own, the one a role runner named and
    /// another role's. `ctl` and the send socket both ask this.
    #[test]
    fn a_named_sender_is_the_only_user_a_supervisor_takes() {
        let (own, named, third) = (1001, 1002, 1003);
        let takes = |peer| Senders::Only(named).takes(peer, own);
        assert!(takes(Some(named)));
        assert!(!takes(Some(own)));
        assert!(!takes(Some(third)));
        assert!(!takes(None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unchanged_running_log_reads_no_bytes_on_second_look() {
        let dir = crate::testing::TempDir::new("builtin", "idle-log-bytes");
        std::fs::write(dir.join(EVENTS), "{\"kind\":\"said\"}\n".repeat(100_000)).unwrap();
        let (lines, _) = read_events(&dir, 0, u64::MAX).unwrap();
        let rchar = || -> u64 {
            std::fs::read_to_string("/proc/thread-self/io")
                .unwrap()
                .lines()
                .find_map(|line| line.strip_prefix("rchar: "))
                .unwrap()
                .parse()
                .unwrap()
        };
        let before = rchar();
        // Other tests may read much more than the idle-log budget in parallel.
        let path = dir.join(EVENTS);
        std::thread::spawn(move || std::fs::read(path).unwrap())
            .join()
            .unwrap();
        let (new, _) = read_events(&dir, lines.len() as u64, u64::MAX).unwrap();
        let bytes = rchar() - before;
        assert!(new.is_empty());
        assert!(bytes < 4096, "idle look read {bytes} bytes");
    }

    /// A line with no newline is left for the next read while the job runs,
    /// and is a line, `unreadable` when it is not JSON, once the job has
    /// ended: nothing more will be written to complete it (D21).
    #[test]
    fn an_unterminated_last_line_is_read_once_the_job_has_ended() {
        let dir = crate::testing::TempDir::new("builtin", "torn-line");
        std::fs::write(dir.join(EVENTS), "{\"kind\":\"said\"}\n{\"kind\":\"sa").unwrap();
        let (lines, eof) = read_events(&dir, 0, 1 << 20).unwrap();
        assert_eq!((lines.len(), eof), (1, true), "while it runs");
        std::fs::write(dir.join("exit"), "lost").unwrap();
        let (lines, eof) = read_events(&dir, 0, 1 << 20).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["kind"], "unreadable");
        assert!(eof);
        let (lines, _) = read_events(&dir, 2, 1 << 20).unwrap();
        assert!(lines.is_empty());
    }

    /// A token write that fails part way leaves no part of the token on
    /// disk.
    #[test]
    fn a_token_write_that_fails_part_way_leaves_no_file() {
        let dir = crate::testing::TempDir::new("builtin", "token-write");
        let path = dir.join(TOKEN_FILE);
        let failed = write_private_with(&path, |file| {
            file.write_all(b"yard_lane_part")?;
            Err(io::Error::other("the disk is full"))
        });
        assert_eq!(failed.unwrap_err().to_string(), "the disk is full");
        assert!(!path.exists());
    }

    /// No token file is not an error; one that cannot be removed is.
    #[test]
    fn removing_the_token_fails_only_when_one_is_left() {
        let dir = crate::testing::TempDir::new("builtin", "token-remove");
        remove_token(&dir).unwrap();
        write_private(&dir.join(TOKEN_FILE), "yard_lane_x").unwrap();
        remove_token(&dir).unwrap();
        assert!(!dir.join(TOKEN_FILE).exists());
        fs::create_dir_all(dir.join(TOKEN_FILE).join("held")).unwrap();
        assert!(remove_token(&dir).is_err());
    }

    /// The ending section is the order's brief with the job's facts filled
    /// in; the token's value is never in it, and a job with no key gets none.
    #[test]
    fn only_a_job_that_ends_through_the_tool_drops_the_status_line() {
        use super::super::JobKind;
        let token = |name: &str| (name == "YARD_TOKEN").then(|| "yard_lane_secret".to_string());
        let none = |_: &str| None;
        for kind in [
            JobKind::Build,
            JobKind::Fix,
            JobKind::Diagnose,
            JobKind::Questions,
            JobKind::Review,
            JobKind::Behaviour,
            JobKind::Verify,
        ] {
            assert!(!reports_status(kind, &token), "{kind:?}");
            assert!(reports_status(kind, &none), "{kind:?}");
        }
        assert!(reports_status(JobKind::Helper, &token));
        // A role activation never does, with a token or without one.
        assert!(!reports_status(JobKind::Activation, &token));
        assert!(!reports_status(JobKind::Activation, &none));
    }

    /// An activation's order, run through `run` with a stand-in harness,
    /// gives its session the prompt as written: no status instruction.
    #[test]
    fn an_activations_prompt_has_no_status_instruction() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::testing::TempDir::new("builtin", "activation-prompt");
        let job = dir.path().join("t-0-activation-1");
        fs::create_dir_all(&job).unwrap();
        let program = dir.path().join("fake-claude");
        fs::write(
            &program,
            // The prompt is one line, and the harness holds stdin open: a
            // `cat` would sit until the idle limit ends it.
            format!("#!/bin/sh\nhead -n 1 > {}/stdin\nexit 0\n", job.display()),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(job.join("prompt.md"), "do the subject").unwrap();
        let order = json!({
            "kind": "activation",
            "worktree": dir.path(),
            "findings": [],
            "harness": {
                "name": "claude",
                "program": program,
                "model": "claude-sonnet-5-5",
                "idle_secs": 30,
                "tool_idle_secs": 30,
            },
        });
        fs::write(job.join(ORDER), order.to_string()).unwrap();
        let _ = run(&job, None, None, false, None, None);
        let sent = fs::read_to_string(job.join("stdin")).unwrap();
        assert!(sent.contains("do the subject"), "{sent}");
        assert!(
            !sent.contains(harness::status::INSTRUCTION.trim()),
            "{sent}"
        );
    }

    #[test]
    fn activations_refuse_unsupported_material_before_starting_a_driver() {
        let root = crate::testing::TempDir::new("builtin", "role-refusal");
        let job = root.path().join("t-0-activation-1");
        fs::create_dir_all(&job).unwrap();
        fs::write(job.join("prompt.md"), "subject").unwrap();
        let hook_dir = root.path().join(".claude");
        fs::create_dir_all(&hook_dir).unwrap();
        for (rules, hooks, expected) in [(true, false, "rules"), (false, true, "hooks")] {
            let path = hook_dir.join("settings.json");
            if hooks {
                fs::write(&path, r#"{"hooks":{"PreCompact":[]}}"#).unwrap();
            } else if path.exists() {
                fs::remove_file(&path).unwrap();
            }
            let order = json!({
                "kind": "activation", "worktree": root.path(), "findings": [],
                "system": "fixed", "auto_mode_settings": rules.then_some("{}"),
                "harness": {"name": "fiber", "program": "never-started", "model": "example/role", "idle_secs": 30, "tool_idle_secs": 30},
            });
            fs::write(job.join(ORDER), order.to_string()).unwrap();
            let error = run(&job, None, None, false, None, None)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("fiber") && error.contains(expected),
                "{error}"
            );
        }
    }

    #[test]
    fn the_ending_section_is_the_orders_brief_filled_in() {
        let dir = crate::testing::TempDir::new("builtin", "ending");
        let template = "FACTS\n{{facts}}\nEND {{command}}\nBUILD {{build}}\n";
        let env = |name: &str| match name {
            "YARD_JOB" => Some("t-1-build-1".to_string()),
            "YARD_URL" => Some("http://yardd".to_string()),
            "YARD_TOKEN" => Some("yard_lane_secret".to_string()),
            "YARD_WORKTREE" => Some("/lane/tree".to_string()),
            _ => None,
        };
        let yard = Path::new("/bin/yard");
        // A template with no `## Ending this job` heading is all job text.
        let Ending {
            rules,
            job: text,
            env: pairs,
        } = ending(&dir, &env, yard, Some(template), None)
            .unwrap()
            .unwrap();
        assert!(pairs.is_empty(), "{pairs:?}");
        assert_eq!(rules, "");
        assert!(
            text.starts_with("FACTS\n- the `yard` program: `/bin/yard`\n"),
            "{text}"
        );
        assert!(text.contains("- this job's key: `t-1-build-1`"), "{text}");
        assert!(
            text.contains("END env -u YARD_CONFIG -u YARD_TOKEN YARD_URL='http://yardd'"),
            "{text}"
        );
        assert!(
            text.contains("job end <outcome> --job 't-1-build-1' --form - <<'EOF'"),
            "{text}"
        );
        assert!(text.contains("BUILD env -u YARD_CONFIG"), "{text}");
        // The worktree reaches the ending's `yard job end` command.
        assert!(
            text.contains("END env -u YARD_CONFIG -u YARD_TOKEN YARD_URL='http://yardd'")
                && text.contains("YARD_WORKTREE='/lane/tree'"),
            "{text}"
        );
        assert!(!text.contains("yard_lane_secret"), "{text}");
        assert!(dir.join(TOKEN_FILE).exists());
        // The text before the heading is rules, filled but job-free, and
        // the heading starts the job text.
        let split = "STATIC\n\n## Ending this job\nEND {{command}}\n";
        let Ending { rules, job, .. } = ending(&dir, &env, yard, Some(split), None)
            .unwrap()
            .unwrap();
        assert_eq!(rules, "STATIC");
        assert!(job.starts_with("## Ending this job\nEND env -u"), "{job}");
        // No key: no section, whatever the order carries.
        assert_eq!(ending(&dir, &|_| None, yard, None, None).unwrap(), None);
        // A key and no brief in the order is an error, not a silent gap.
        let error = ending(&dir, &env, yard, None, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);

        // A session that has the pairs: plain commands, and the pairs name
        // the job's files through the conversation path.
        let conversation = Path::new("/state/.sessions/first");
        // A resumed session created before the job-file pair keeps its keyed command.
        let old = ending(&dir, &env, yard, Some(template), Some(conversation))
            .unwrap()
            .unwrap();
        assert!(
            old.job
                .contains("BUILD '/bin/yard' slot run --job 't-1-build-1' -- <command>"),
            "{}",
            old.job
        );
        assert!(old.env.iter().all(|(name, _)| name != "YARD_SLOT_JOB_FILE"));
        // A new session records that its environment has the slot job file.
        fiber_env::lead_to(&dir, None).unwrap();
        let brief = include_str!("../../../briefs/ending.md");
        let Ending { rules, job, env } = ending(&dir, &env, yard, Some(brief), Some(conversation))
            .unwrap()
            .unwrap();
        for command in [
            "\n'/bin/yard' job end <outcome> --job 't-1-build-1' --form - <<'EOF'",
            "\n'/bin/yard' slot run -- <command>",
        ] {
            assert!(job.contains(command), "{job}");
        }
        for text in [&rules, &job] {
            assert!(
                !text.contains("YARD_") && !text.contains("env -u"),
                "{text}"
            );
            assert!(
                !text.contains("/token") && !text.contains("yardd'"),
                "{text}"
            );
            assert!(
                !text.contains("does not get") && !text.contains("{{"),
                "{text}"
            );
        }
        assert!(
            rules.contains("asks you to end this job yourself"),
            "{rules}"
        );
        let second = dir.with_file_name("t-1-build-2");
        std::fs::create_dir_all(&second).unwrap();
        fiber_env::lead_to(&second, Some(&dir)).unwrap();
        let second_env = |name: &str| match name {
            "YARD_JOB" => Some("t-1-build-2".to_string()),
            "YARD_URL" => Some("http://yardd".to_string()),
            "YARD_TOKEN" => Some("yard_lane_secret".to_string()),
            "YARD_WORKTREE" => Some("/lane/tree".to_string()),
            _ => None,
        };
        let next = ending(&second, &second_env, yard, Some(brief), Some(conversation))
            .unwrap()
            .unwrap();
        assert!(next.job.contains("\n'/bin/yard' slot run -- <command>"));
        assert!(next.job.contains("--job 't-1-build-2'"));
        let pair = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            env,
            [
                pair("YARD_URL", "http://yardd"),
                pair("YARD_TOKEN_FILE", "/state/.sessions/first/token"),
                pair("YARD_WORKTREE", "/lane/tree"),
                pair("YARD_SLOT_JOB_FILE", "/state/.sessions/first/slot-job"),
                pair("YARD_TOKEN", ""),
            ]
        );
    }

    /// t-1165: a resume at its session's last model and effort sends Fiber
    /// no `model` switch, which Fiber refuses for a reviewer's own model; any
    /// other change, or a session whose order is not known, is switched.
    #[test]
    fn a_resume_at_the_sessions_model_and_effort_needs_no_switch() {
        let order = |model: &str, effort: Option<&str>| super::super::live::HarnessOrder {
            name: "fiber".into(),
            program: "fiber".into(),
            model: model.into(),
            effort: effort.map(String::from),
            idle_secs: 60,
            tool_idle_secs: 60,
            session_log: Default::default(),
            carries_env: false,
        };
        let now = order("codex/gpt-6-luna", Some("xhigh"));
        assert!(same_level(Some(&now.clone()), &now));
        assert!(!same_level(
            Some(&order("codex/gpt-6-luna", Some("high"))),
            &now
        ));
        assert!(!same_level(Some(&order("codex/gpt-6-luna", None)), &now));
        assert!(!same_level(
            Some(&order("codex/other", Some("xhigh"))),
            &now
        ));
        assert!(!same_level(None, &now));
        let plain = order("codex/gpt-6-luna", None);
        assert!(same_level(
            Some(&order("codex/gpt-6-luna", Some(""))),
            &plain
        ));
    }
}
