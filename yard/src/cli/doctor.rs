//! What an install needs before a ticket can run. `yardd` refuses to start
//! on the first two groups (paths it writes, the briefs); `yard doctor`
//! checks those and the rest: the App keys, each repo's clone, the
//! programs jobs run, and, asked of this host's runner, the cargo each
//! Rust repo's build gets.
//!
//! Holds: `yard doctor` and the checks `yardd` will not start without. They
//! open no descriptor on the store: `yard config reload` runs them in a running
//! `yardd`, where closing one drops its connections' locks (t-745).
//!
//! Edit it for: What an install must have before a ticket runs.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use clap::Parser;

use crate::config::{Config, Harness};
use crate::ports::git::live::LiveGit;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{
    CODE_REVIEW_BRIEF, ENDING_BRIEF, EVERY_JOB_BRIEF, FIX_AGAIN_BRIEF, HOST_CPU_BRIEF,
    JOB_WORKTREE_BRIEF, MERGE_BRIEF, MERGE_GENERATED_BRIEF, MERGE_REVIEW_BRIEF, REPAIR_BRIEF,
    RESUMED_BRIEF, TASK_QUESTIONS_BRIEF, TESTS_BRIEF,
};

/// One thing checked and what is wrong with it, if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Check {
    pub name: String,
    pub(crate) problem: Option<String>,
    /// What a check that passed could not see for itself.
    pub(crate) note: Option<String>,
}

impl Check {
    fn new(name: impl Into<String>, result: Result<(), String>) -> Check {
        Check {
            name: name.into(),
            problem: result.err(),
            note: None,
        }
    }
}

/// The address a job `yardd` starts as its own child reaches it at: failed
/// when the config names none and some host runs jobs in process or a role
/// is configured, since every such job, a role's activation among them,
/// would then be refused; not applicable otherwise.
fn job_api_check(config: &Config) -> Check {
    let name = "network API address for jobs in process";
    let roles = config.roles.iter().flatten().next().is_some();
    if !roles && !config.runs_in_process() {
        return Check {
            note: Some("not applicable: every host's jobs run in its worker".to_string()),
            ..Check::new(name, Ok(()))
        };
    }
    match config.job_api_url() {
        Ok(url) => Check {
            note: Some(url),
            ..Check::new(name, Ok(()))
        },
        Err(why) => Check::new(name, Err(why)),
    }
}

/// The brief files `prepare` reads: one per model job kind, the merge
/// repair brief, the sections the runner and the conductor add, and the
/// activation and stand-up files `yard activation brief` reads.
pub(crate) fn brief_files() -> Vec<String> {
    let kinds = [
        JobKind::Diagnose,
        JobKind::Plan,
        JobKind::PlanVerify,
        JobKind::Build,
        JobKind::Questions,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ];
    let mut files: Vec<String> = kinds.iter().map(|kind| format!("{kind}.md")).collect();
    files.extend(crate::briefs::METHOD_FILES.map(String::from));
    files.extend(
        [
            MERGE_BRIEF,
            MERGE_GENERATED_BRIEF,
            MERGE_REVIEW_BRIEF,
            TASK_QUESTIONS_BRIEF,
            REPAIR_BRIEF,
            RESUMED_BRIEF,
            ENDING_BRIEF,
            EVERY_JOB_BRIEF,
            HOST_CPU_BRIEF,
            JOB_WORKTREE_BRIEF,
            CODE_REVIEW_BRIEF,
            FIX_AGAIN_BRIEF,
            TESTS_BRIEF,
            crate::conductor::EXISTING_WORK_BRIEF,
            crate::conductor::SLOT_KEPT_BRIEF,
            crate::conductor::FIX_CI_BRIEF,
            crate::conductor::RERUN_FIRST_BRIEF,
            crate::brief::PREAMBLE_FILE,
            crate::briefs::CARDS_FILE,
            "pages.md",
            "guides.md",
            crate::briefs::ROLE_NAMES_FILE,
            crate::briefs::CHEAPER_RUN_FILE,
            crate::briefs::HAND_OVER_MESSAGE_FILE,
            crate::briefs::PICKED_RUN_FILE,
            crate::briefs::REPICK_MESSAGE_FILE,
            crate::briefs::REPICKED_FILE,
            crate::briefs::HANDED_UP_FILE,
            crate::briefs::HANDED_UP_WHY_FILE,
            crate::briefs::HANDED_UP_MESSAGES_FILE,
            crate::briefs::HANDED_UP_OWNER_FILE,
            crate::briefs::OWNER_THREAD_RUN_FILE,
            crate::briefs::THREAD_MOVED_FILE,
            crate::brief::TRIAGE_FILE,
            crate::improve::PREAMBLE_FILE,
            crate::status_note::PREAMBLE_FILE,
            crate::standup::BRIEF_FILE,
            crate::standup::CHAIR_FILE,
            crate::standup::READ_FILE,
        ]
        .map(str::to_string),
    );
    files
}

/// The checks `yardd` will not start without: every directory it writes
/// is writable by this process, and every brief is readable.
pub(crate) fn start_checks(config: &Config) -> Vec<Check> {
    let parent = |path: &Path| path.parent().unwrap_or(Path::new("/")).to_path_buf();
    let dirs: [(&str, PathBuf); 7] = [
        ("database", parent(&config.database)),
        ("clones", config.clones.clone()),
        ("worktrees", config.worktrees.clone()),
        ("[jobs] state", config.jobs.state.clone()),
        ("[jobs] check_tmp", config.jobs.check_tmp.clone()),
        ("[service] socket", parent(&config.service.socket)),
        ("[service] backup_dir", config.service.backup_dir.clone()),
    ];
    let mut checks: Vec<Check> = dirs
        .iter()
        .map(|(key, dir)| Check::new(*key, writable(dir)))
        .collect();
    // The database itself, when it is there already. Asked with `access`,
    // which opens no descriptor: `yard config reload` runs these checks in
    // a running `yardd`, and closing any descriptor of the store drops every
    // lock its SQLite connections hold on it (t-745;
    // sqlite.org/howtocorrupt.html, 2.2).
    if config.database.exists() {
        checks[0].problem = checks[0]
            .problem
            .take()
            .or(may_write(&config.database).err());
    }
    for file in brief_files() {
        let path = config.jobs.briefs.join(&file);
        let read = fs::read_to_string(&path)
            .map(drop)
            .map_err(|error| format!("{}: {error}", path.display()));
        checks.push(Check::new(format!("[jobs] briefs {file}"), read));
    }
    checks
}

/// Whether this process may write `path`, asked of the kernel with no
/// descriptor opened on it.
fn may_write(path: &Path) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|error| format!("{}: {error}", path.display()))?;
    // SAFETY: `name` is a NUL-terminated string that outlives the call.
    match unsafe { libc::access(name.as_ptr(), libc::W_OK) } {
        0 => Ok(()),
        _ => Err(format!(
            "{}: {}",
            path.display(),
            std::io::Error::last_os_error()
        )),
    }
}

/// `files/` against the database (console-api.md, Amendment 2026-12-06
/// (12)): a row whose bytes are gone fails, as after a move that left
/// `files/` behind; hashes no row uses are a note, for `yard file purge`.
/// Both are listed when both are found.
fn files_check(database: &Path) -> Check {
    let (missing, unused) = match crate::store::files_report(database) {
        Ok(report) => report,
        Err(error) => return Check::new("files", Err(error.to_string())),
    };
    let result = match missing.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "{} stored files are missing, their posts show them as missing: {}",
            missing.len(),
            missing.join(" ")
        )),
    };
    let note = (!unused.is_empty()).then(|| {
        format!(
            "{} hashes no file uses, {} bytes; `yard file purge` lists them: {}",
            unused.len(),
            unused.values().sum::<u64>(),
            unused.keys().cloned().collect::<Vec<_>>().join(" ")
        )
    });
    Check {
        note,
        ..Check::new("files", result)
    }
}

/// The note for a host whose `clear_below_gb` is under its lanes disk's
/// `min_free_gb`: it clears at the floor instead, so the lower value has no
/// effect (repos.md section 5; D-438-2).
fn clear_below_check(
    name: String,
    disks: &[crate::gauges::DiskFloor],
    worktrees: &Path,
    clear_below_gb: u64,
) -> Check {
    let floor = disks
        .iter()
        .find(|disk| disk.path == worktrees)
        .map_or(crate::gauges::LANES_DISK_MIN_FREE_GB, |disk| {
            disk.min_free_gb
        });
    clear_below_against(name, clear_below_gb, floor)
}

/// The note when `clear_below_gb` is under the lanes disk's `floor`: it
/// clears at the floor instead, so the lower value has no effect.
fn clear_below_against(name: String, clear_below_gb: u64, floor: u64) -> Check {
    let note = (clear_below_gb < floor).then(|| {
        format!(
            "clear_below_gb of {clear_below_gb} GB is below the lanes disk's {floor} GB floor, \
             so it has no effect: the host clears below {floor} GB"
        )
    });
    Check {
        name,
        problem: None,
        note,
    }
}

/// The check of a worker's host, from the reading yardd holds of it in its
/// status: the value in effect is `[hosts.<name>] clear_below_gb` when `set`,
/// else the worker's `clear_below_gb` in that reading; the floor is the lanes
/// disk's `min_free_gb` the worker reports, not yardd's own config, which
/// does not read it. A reading that is missing or unreadable is not checked,
/// and the note says why; no other floor is substituted.
fn worker_clear_below_check(
    name: String,
    host: &str,
    set: Option<u64>,
    status: &Result<serde_json::Value, String>,
) -> Check {
    let not_checked = |why: String| Check {
        name: name.clone(),
        problem: None,
        note: Some(format!("not checked: {why}")),
    };
    let status = match status {
        Ok(status) => status,
        Err(error) => return not_checked(format!("yardd's status is unavailable: {error}")),
    };
    let entry = status["hosts"]
        .as_array()
        .and_then(|hosts| hosts.iter().find(|entry| entry["name"] == host));
    let Some(entry) = entry else {
        return not_checked(format!("yardd's status names no host {host}"));
    };
    if entry["connected"] != true {
        return not_checked("its worker is not connected".to_string());
    }
    let gauges = &entry["guards"]["gauges"];
    if gauges.is_null() {
        return not_checked(format!("yardd holds no reading from {host}'s worker yet"));
    }
    let reading = match serde_json::from_value::<crate::gauges::Gauges>(gauges.clone()) {
        Ok(reading) => reading,
        Err(error) => {
            return not_checked(format!("yardd's reading of {host} is unreadable: {error}"));
        }
    };
    let Some(lanes) = reading.lanes_disk() else {
        return not_checked(format!("{host}'s reading names no lanes disk"));
    };
    clear_below_against(
        name,
        set.unwrap_or(reading.clear_below_gb),
        lanes.min_free_gb,
    )
}

/// [`clear_below_check`] for each host whose value is in effect here: a
/// host that runs in process, from its `[hosts.<name>]`, and each worker's
/// host, from its reading ([`worker_clear_below_check`]). A worker's host
/// whose `[hosts.<name>]` sets none takes its value from the worker's
/// reading, and `yard doctor --worker`, run on the worker, checks its
/// `worker.toml` alone ([`worker_checks`]).
fn clear_below_checks(config: &Config, status: &Result<serde_json::Value, String>) -> Vec<Check> {
    config
        .hosts
        .iter()
        .map(|(name, host)| {
            let check = format!("[hosts.{name}] clear_below_gb");
            match config.remote(name) {
                true => worker_clear_below_check(check, name, host.clear_below_gb, status),
                false => clear_below_check(
                    check,
                    &host.disks,
                    &config.worktrees,
                    host.clear_below_gb
                        .unwrap_or_else(crate::gauges::default_clear_below_gb),
                ),
            }
        })
        .collect()
}

/// The `clear_below_gb` check for a worker's `worker.toml`.
pub(crate) fn worker_checks(worker: &crate::worker::WorkerConfig) -> Vec<Check> {
    vec![clear_below_check(
        format!("[worker {}] clear_below_gb", worker.host),
        &worker.disks,
        &worker.worktrees,
        worker.clear_below_gb,
    )]
}

/// Every check: [`start_checks`], the App key files, each repo's clone and
/// the programs each harness and the check start, looked up on the jobs'
/// `PATH`.
pub(crate) fn all_checks(config: &Config) -> Vec<Check> {
    let mut checks = start_checks(config);
    checks.extend(rental_checks(config));
    let status = yardd_status(config);
    let loaded = || yardd_keys(&status);
    match &config.github {
        Some(github) => {
            for (name, app) in github.apps() {
                checks.push(key_check(name, app, &loaded));
            }
            checks.extend(one_app_check(config));
            if github.outside.is_some() {
                checks.push(outside_key_check(&loaded));
            }
        }
        None => checks.push(Check {
            note: Some("not connected yet".to_string()),
            ..Check::new("GitHub", Ok(()))
        }),
    }
    let key_set = config
        .console
        .as_ref()
        .is_some_and(|console| console.apns_key_file.is_some());
    checks.push(push_check(key_set, &status));
    let signed = config.console.as_ref().is_some_and(|c| c.signed_writes);
    checks.push(Check::new(
        format!("[console] signed_writes = {signed}"),
        Ok(()),
    ));
    checks.push(job_api_check(config));
    checks.extend(roles::checks(config, Path::new("/etc/yard-update.json")));
    checks.extend(clear_below_checks(config, &status));
    let mut git = LiveGit::new(&config.clones, &config.worktrees);
    git.credential_config = config.source.clone();
    git.credential_socket = true;
    git.timeout = Duration::from_secs(30);
    let path = jobs_path(config);
    for (name, harness) in &config.harness {
        checks.push(harness_check(name, harness, &path));
    }
    if config.database.exists() {
        checks.push(files_check(&config.database));
    }
    let asked = ask_repos(config);
    checks.extend(auto_merge_live(config, &asked));
    checks.extend(grant_checks(config, &asked));
    for (name, repo) in &config.repos {
        if !repo.milestones.is_empty() {
            checks.push(milestones_check(name));
        }
        if repo.pull_requests.draft {
            checks.push(ready_access_check(
                name,
                installation_permissions(config, name),
            ));
        }
        git.main = repo.base_branch.clone();
        let clone = git.check_clone(name).map_err(|error| error.to_string());
        checks.push(Check::new(format!("clone {name}"), clone));
        let mut commands = vec![("check", &repo.check)];
        commands.extend(
            [
                ("check_build", &repo.check_build),
                ("check_test", &repo.check_test),
                ("check_tests", &repo.check_tests),
            ]
            .into_iter()
            .filter_map(|(key, command)| command.as_ref().map(|command| (key, command))),
        );
        for (key, command) in commands {
            for program in programs(command) {
                let found = on_path(&OsString::from(&program), &path);
                checks.push(Check::new(format!("{name} {key}: {program}"), found));
            }
        }
    }
    checks
}

/// Whether the agents App's installation on `repo` may mark its draft PRs
/// ready: GitHub asks for `pull_requests: write`. Yard reports a missing
/// grant and never widens the installation (move.md, "Draft pull
/// requests"). `permissions` is the installation's grant, or why it could
/// not be read: that is a note, not a failure.
fn ready_access_check(
    repo: &str,
    permissions: Result<std::collections::BTreeMap<String, String>, String>,
) -> Check {
    let name = format!("[repos.{repo:?}.pull_requests] draft: marking PRs ready");
    match permissions {
        Ok(permissions) => {
            let granted = permissions.get("pull_requests").map(String::as_str);
            let result = match granted {
                Some("write" | "admin") => Ok(()),
                other => Err(format!(
                    "the agents App's installation has pull_requests: {}; marking a draft                      ready needs write, granted on the App's installation",
                    other.unwrap_or("none")
                )),
            };
            Check::new(name, result)
        }
        Err(why) => Check {
            note: Some(format!("cannot check: {why}")),
            ..Check::new(name, Ok(()))
        },
    }
}

/// The auto-merge check of each configured repo, read through `yardd`,
/// which holds the agents App's key (the CLI need not); with `yardd` not
/// answering, each repo's line says it cannot check.
fn auto_merge_live(config: &Config, asked: &RepoAnswers) -> Vec<Check> {
    config
        .repos
        .keys()
        .map(|name| {
            let answer = repo_answer(asked, name).and_then(|answer| {
                (answer["allows"].as_bool())
                    .ok_or_else(|| answer["error"].as_str().unwrap_or("no answer").to_string())
            });
            auto_merge_check(name, answer)
        })
        .collect()
}

/// The check of what each of yard's Apps was granted on each configured
/// repo, read through `yardd` as [`auto_merge_live`] is.
fn grant_checks(config: &Config, asked: &RepoAnswers) -> Vec<Check> {
    let apps = config.github.iter().flat_map(|github| github.apps());
    let apps: Vec<&str> = apps.map(|(name, _)| name).collect();
    let read = |repo: &str, app: &str| {
        let grants = &repo_answer(asked, repo)?["grants"];
        let error = |value: &serde_json::Value| value.as_str().map(str::to_string);
        serde_json::from_value(grants[app]["Ok"].clone()).map_err(|_| {
            error(&grants[app]["Err"])
                .or_else(|| error(&grants["error"]))
                .unwrap_or_else(|| "yardd gave no answer for it".to_string())
        })
    };
    (config.repos.keys())
        .flat_map(|repo| apps.iter().map(move |app| (repo, app)))
        .map(|(repo, app)| grant_check(repo, app, read(repo, app)))
        .collect()
}

/// Whether the installation of `app` on `repo` holds neither `checks` write
/// nor `administration`: with one a leaked key could write a CI result or
/// change the rule that requires it (identities.md, section 5). A grant that
/// could not be read is a note.
fn grant_check(repo: &str, app: &str, granted: Result<BTreeMap<String, String>, String>) -> Check {
    let name = format!("{repo} {app} App's grant");
    let granted = match granted {
        Ok(granted) => granted,
        Err(why) => {
            return Check {
                note: Some(format!("cannot check: {why}")),
                ..Check::new(name, Ok(()))
            };
        }
    };
    let over: Vec<String> = granted
        .iter()
        .filter(|(permission, level)| match permission.as_str() {
            "checks" => *level != "read",
            "administration" => true,
            _ => false,
        })
        .map(|(permission, level)| format!("{permission} {level}"))
        .collect();
    let result = match over.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "its installation has {}: yard's App is never given checks write or \
             administration; take it away in the App's settings on GitHub",
            over.join(" and ")
        )),
    };
    Check::new(name, result)
}

/// One App with a repo needs review trust on, as `yardd`'s start does. The
/// store is read without migrating it; none yet means trust is off.
fn one_app_check(config: &Config) -> Option<Check> {
    let why = config.needs_review_trust()?;
    let trusted = match config.database.try_exists() {
        Ok(true) => crate::store::Store::open_read_only(
            &config.database,
            std::sync::Arc::new(crate::ports::clock::SystemClock),
        )
        .and_then(|store| store.review_trusted())
        .map_err(|error| error.to_string()),
        Ok(false) => Ok(false),
        Err(error) => Err(error.to_string()),
    };
    let name = "[github] one App: review trust on";
    Some(match trusted {
        Ok(true) => Check::new(name, Ok(())),
        Ok(false) => Check::new(name, Err(why)),
        Err(error) => Check {
            note: Some(format!("cannot check: {error}")),
            ..Check::new(name, Ok(()))
        },
    })
}

/// What `yardd` answered of each configured repo, by its name, or why it
/// gave no answer.
type RepoAnswers = Result<serde_json::Map<String, serde_json::Value>, String>;

fn repo_answer<'a>(asked: &'a RepoAnswers, repo: &str) -> Result<&'a serde_json::Value, String> {
    (asked.as_ref().map_err(Clone::clone)?.get(repo))
        .ok_or_else(|| "yardd gave no answer for it".to_string())
}

/// `yardd`'s answer, per configured repo, to whether it allows auto-merge
/// and what yard's Apps were granted on it.
fn ask_repos(config: &Config) -> RepoAnswers {
    let request = crate::service::server::Request {
        command: crate::cli::Command::Review {
            command: crate::cli::ReviewCommand::AutoMerge,
        },
        stdin: String::new(),
        token: None,
    };
    let output = crate::service::server::ask(&config.service.socket, &request)
        .map_err(|_| "yardd is not answering".to_string())?;
    (output.value["repos"].as_object().cloned())
        .ok_or_else(|| "yardd's answer names no repos".to_string())
}

fn auto_merge_name(repo: &str) -> String {
    format!("{repo} auto-merge off")
}

/// The check line for `repo`, given what was read of its setting.
pub(crate) fn auto_merge_check(repo: &str, read: Result<bool, String>) -> Check {
    match read {
        Ok(false) => Check::new(auto_merge_name(repo), Ok(())),
        Ok(true) => Check::new(
            auto_merge_name(repo),
            Err(format!(
                "{repo} allows auto-merge: GitHub could merge on a yard/review status \
                 yardd did not act on, and `yard review trust-on` is refused; turn it \
                 off in the repo's settings"
            )),
        ),
        Err(error) => Check {
            note: Some(format!("cannot check: {error}")),
            ..Check::new(auto_merge_name(repo), Ok(()))
        },
    }
}

/// The agents App's installation grant on `repo`, read with the App's key.
fn installation_permissions(
    config: &Config,
    repo: &str,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let github = crate::ports::github::live::LiveGitHub::new(
        crate::cli::github_config(config, ""),
        std::sync::Arc::new(crate::ports::clock::SystemClock),
        Box::new(|_| Ok(())),
    );
    github
        .installation_permissions(crate::values::tokens::App::Agents, repo)
        .map_err(|error| error.to_string())
}

/// `[repos.<repo>] milestones` is set: it is no longer read. The store's
/// `milestones` table took it once and orders work now.
fn milestones_check(repo: &str) -> Check {
    Check {
        note: Some(
            "no longer read: the store's milestones table orders work \
             (`yard milestone list`, `yard milestone rank`); remove the key"
                .to_string(),
        ),
        ..Check::new(format!("[repos.{repo:?}] milestones"), Ok(()))
    }
}

/// A harness's program on the jobs' `PATH` and the version it reports. It
/// must be there: `yard supervise` starts it.
fn harness_check(name: &str, harness: &Harness, path: &OsString) -> Check {
    let check = format!("[harness.{name}] {}", harness.program);
    let program = Path::new(&harness.program);
    let found = match program.components().count() > 1 {
        true => Some(program.to_path_buf()),
        false => std::env::split_paths(path)
            .map(|dir| dir.join(program))
            .find(|file| executable(file, path).is_ok()),
    };
    let version = match &found {
        Some(file) => harness::version(
            harness::Driver::named(name).unwrap_or(harness::Driver::Claude),
            &file.to_string_lossy(),
        )
        .map(|version| format!("{}: version {version}", file.display())),
        None => Err(format!("not found on PATH {}", path.to_string_lossy())),
    };
    match version {
        Ok(note) => Check {
            note: Some(note),
            ..Check::new(check, Ok(()))
        },
        Err(why) => Check::new(check, Err(why)),
    }
}

/// The `PATH` jobs run with: `[jobs] path`, never this process's own.
fn jobs_path(config: &Config) -> OsString {
    OsString::from(&config.jobs.path)
}

/// A shell word with its quoting removed. `quoted` is set when any of it was
/// quoted or escaped, so only a plain word can be a keyword (`"if"` names a
/// command). `unknown` is set when a substitution (`$(`, `<(`, `((`, a
/// backtick) is part of it: its text is not read, so no program is named.
#[derive(Default)]
struct Word {
    text: String,
    quoted: bool,
    unknown: bool,
}

impl Word {
    /// The text of a word that is neither quoted nor part of a substitution.
    fn plain(&self) -> Option<&str> {
        (!self.quoted && !self.unknown).then_some(self.text.as_str())
    }
}

/// One piece of a shell line: a word; an unquoted, unescaped `;`, `&` or `|`
/// (`Break`); or a `(` (`Open`) or `)` (`Close`). Each of the last three
/// ends a simple command.
enum Token {
    Word(Word),
    Break,
    Open,
    Close,
}

/// The keywords that may precede a command; the command's program follows.
const LEADING: [&str; 10] = [
    "if", "then", "elif", "else", "while", "until", "do", "!", "time", "{",
];

/// The program each simple command in a shell line starts, with its quoting
/// removed. A command ends at an unquoted, unescaped `&`, `|`, `;`, `(` or
/// `)`, so the commands of a subshell are read. Nothing the shell reads late
/// is named: a `case` is skipped through its `esac`, and a substitution is
/// read by the same rules through the `)` that closes it, leaving its word
/// unknown. An unquoted `#` at a word's start is a comment to the end of the
/// line. A quoted or escaped character stays in its word.
fn programs(line: &str) -> Vec<String> {
    commands(&mut Lexer::new(line), None)
}

/// The programs of the commands the lexer reads. With `depth` set, it reads a
/// substitution's commands and stops at the `)` that closes it: `depth` is
/// how many `(`s inside it are still open.
fn commands(lexer: &mut Lexer<'_>, mut depth: Option<usize>) -> Vec<String> {
    let mut programs = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    while let Some(token) = lexer.next() {
        match token {
            Token::Word(word) if word.plain() == Some("case") && words.iter().all(leading) => {
                skip_case(lexer);
                words.clear();
            }
            Token::Word(word) => words.push(word),
            Token::Close if depth == Some(0) => break,
            end => {
                programs.extend(program(&words));
                words.clear();
                match end {
                    Token::Open => depth = depth.map(|open| open + 1),
                    Token::Close => depth = depth.map(|open| open - 1),
                    _ => {}
                }
            }
        }
    }
    programs.extend(program(&words));
    programs
}

/// Reads a shell line one token at a time. A substitution is read by
/// `commands` as it is reached, so its `case` patterns and comments end
/// nothing but what the shell ends.
struct Lexer<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    /// Tokens read ahead of the one returned next.
    pending: std::collections::VecDeque<Token>,
}

impl<'a> Lexer<'a> {
    fn new(line: &'a str) -> Self {
        Self {
            chars: line.chars().peekable(),
            pending: std::collections::VecDeque::new(),
        }
    }

    /// Queues the word being read, then `token`, and returns the first queued.
    fn emit(&mut self, word: Option<Word>, token: Option<Token>) -> Option<Token> {
        self.pending.extend(word.map(Token::Word));
        self.pending.extend(token);
        self.pending.pop_front()
    }

    /// Reads the commands of a substitution whose `(` is read, with `depth`
    /// more `(`s open inside it, through its closing `)`.
    fn substitution(&mut self, depth: usize) {
        commands(self, Some(depth));
    }

    /// Reads a double-quoted string's text into `word`, its opening `"` read.
    fn double_quoted(&mut self, word: &mut Word) {
        word.quoted = true;
        while let Some(c) = self.chars.next() {
            match c {
                '"' => return,
                '\\' => word.text.extend(self.chars.next()),
                '`' => {
                    self.backtick();
                    word.unknown = true;
                }
                '$' if self.chars.peek() == Some(&'(') => {
                    self.chars.next();
                    self.substitution(0);
                    word.unknown = true;
                }
                c => word.text.push(c),
            }
        }
    }

    /// Skips a backtick substitution's text, its opening backtick read.
    fn backtick(&mut self) {
        while let Some(c) = self.chars.next() {
            match c {
                '\\' => {
                    self.chars.next();
                }
                '`' => return,
                _ => {}
            }
        }
    }
}

impl Iterator for Lexer<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        if let Some(token) = self.pending.pop_front() {
            return Some(token);
        }
        let mut word: Option<Word> = None;
        while let Some(c) = self.chars.next() {
            match c {
                '\\' => {
                    let word = word.get_or_insert_default();
                    word.quoted = true;
                    word.text.extend(self.chars.next());
                }
                '\'' => {
                    let word = word.get_or_insert_default();
                    word.quoted = true;
                    word.text
                        .extend(self.chars.by_ref().take_while(|&c| c != '\''));
                }
                '"' => self.double_quoted(word.get_or_insert_default()),
                '`' => {
                    self.backtick();
                    word.get_or_insert_default().unknown = true;
                }
                '$' | '<' | '>' if self.chars.peek() == Some(&'(') => {
                    self.chars.next();
                    self.substitution(0);
                    word.get_or_insert_default().unknown = true;
                }
                // `((` opens arithmetic, or a subshell that starts with one:
                // the shell decides late, so the command is not named. Its
                // second `(` is the one open inside it.
                '(' if self.chars.peek() == Some(&'(') => {
                    self.chars.next();
                    self.substitution(1);
                    word.get_or_insert_default().unknown = true;
                }
                '#' if word.is_none() => {
                    for c in self.chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                c if c.is_whitespace() => {
                    if word.is_some() {
                        return self.emit(word.take(), None);
                    }
                }
                ';' | '&' | '|' => return self.emit(word.take(), Some(Token::Break)),
                '(' => return self.emit(word.take(), Some(Token::Open)),
                ')' => return self.emit(word.take(), Some(Token::Close)),
                c => word.get_or_insert_default().text.push(c),
            }
        }
        self.emit(word, None)
    }
}

/// Skips the tokens of a `case` command through its `esac`, the `case` read.
/// A `case` nested in it adds one that its own `esac` closes. A `case` or
/// `esac` counts only where a command may start: after a command end, a
/// keyword or `in`, so an `esac` argument does not close it. A pattern's `)`
/// is read here, so it does not close a substitution around the `case`.
fn skip_case(lexer: &mut Lexer<'_>) {
    let mut depth = 1;
    let mut starts = false;
    for token in lexer.by_ref() {
        starts = match token {
            Token::Break | Token::Open | Token::Close => true,
            Token::Word(word) => {
                match word.plain() {
                    Some("case") if starts => depth += 1,
                    Some("esac") if starts => {
                        depth -= 1;
                        if depth == 0 {
                            return;
                        }
                    }
                    _ => {}
                }
                word.plain()
                    .is_some_and(|text| LEADING.contains(&text) || text == "in")
            }
        };
    }
}

/// The program a simple command's words start, if any. Leading assignments
/// and keywords are dropped and the next word taken; `time` also takes its
/// `-p` and `--`. A command that is only a closing keyword, only assignments,
/// starts with a substitution, or is a `for` head starts none.
fn program(words: &[Word]) -> Option<String> {
    let mut rest = words.iter();
    let first = loop {
        let word = rest.next()?;
        if word.plain() == Some("time") {
            let mut flags = rest.clone().peekable();
            while flags
                .next_if(|w| w.plain().is_some_and(|f| f == "-p" || f == "--"))
                .is_some()
            {
                rest.next();
            }
        } else if !leading(word) {
            break word;
        }
    };
    if first.unknown {
        return None;
    }
    let closing = first
        .plain()
        .is_some_and(|name| matches!(name, "fi" | "done" | "esac" | "}"));
    match first.plain() {
        Some("for") => None,
        _ if closing && rest.next().is_none() => None,
        _ => Some(first.text.clone()),
    }
}

/// Whether a word before a command's program is a keyword or an assignment.
fn leading(word: &Word) -> bool {
    word.plain().is_some_and(|text| LEADING.contains(&text)) || assignment(&word.text)
}

/// Whether a shell word is a `NAME=value` assignment.
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Whether `program` names a file this process may execute, as the OS
/// answers `access(X_OK)`: itself when it has a `/`, else in a directory of
/// `path`, as `Command` finds it. A shell builtin does not count: a harness
/// is started directly, not through a shell.
fn executable(program: &Path, path: &OsString) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let runs = |file: &Path| {
        let Ok(c_path) = std::ffi::CString::new(file.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a NUL-terminated string that outlives the call.
        let allowed = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
        allowed && fs::metadata(file).is_ok_and(|meta| meta.is_file())
    };
    let found = match program.components().count() > 1 {
        true => runs(program),
        false => std::env::split_paths(path).any(|dir| runs(&dir.join(program))),
    };
    match found {
        true => Ok(()),
        false => Err(format!(
            "{}: no executable file on PATH {}",
            program.display(),
            path.to_string_lossy()
        )),
    }
}

/// Each worker host's token, as the store holds it, and with `worker`, the
/// worker config of this host: whether its jobs can read the worker's
/// token, and whether the worker can rotate it (identities.md, amendment
/// 2026-12-06).
pub(crate) fn token_checks(
    config: &Config,
    worker: Option<&crate::worker::WorkerConfig>,
) -> Vec<Check> {
    use crate::service::workers::{TokenState, token_state};
    let mut checks = Vec::new();
    // Opened only once yardd has made it, and read-only: opening it as
    // `yardd` does would migrate and write a store that `yardd` may be
    // running on (contracts.md, Rules 1).
    let store = match config.database.exists() {
        true => crate::store::Store::open_read_only(
            &config.database,
            std::sync::Arc::new(crate::ports::clock::SystemClock),
        )
        .map_err(|e| e.to_string()),
        false => Err("yardd has made no store yet".to_string()),
    };
    for name in config.hosts.keys().filter(|name| config.remote(name)) {
        let check = format!("worker token (host {name})");
        let state = store
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|store| token_state(store, name).map_err(|e| e.to_string()));
        checks.push(match state {
            Ok(None) => Check::new(check, Ok(())),
            Ok(Some(state @ TokenState::ExpiresSoon { .. })) => Check {
                note: Some(state.line(name)),
                ..Check::new(check, Ok(()))
            },
            Ok(Some(state)) => Check::new(check, Err(state.line(name))),
            Err(error) => Check {
                note: Some(format!("cannot check: {error}")),
                ..Check::new(check, Ok(()))
            },
        });
    }
    let Some(worker) = worker else {
        return checks;
    };
    use std::os::unix::fs::MetadataExt;
    let owner = |path: &Path| fs::metadata(path).map(|meta| meta.uid());
    let token = &worker.token_file;
    let dir = token.parent().unwrap_or(Path::new("/"));
    let shared = match (owner(token), owner(&worker.runner)) {
        (Ok(worker_uid), Ok(runner_uid)) if worker_uid == runner_uid => Err(
            "jobs on this host can read the worker's token: the worker and the runner \
                 share a user"
                .to_string(),
        ),
        _ => Ok(()),
    };
    checks.push(Check::new("worker and runner users", shared));
    // The worker is the token file's owner (INSTALL.md): it can rotate when
    // that user can create and rename files in the directory, whether it
    // owns the directory or has the mode through the directory's group or
    // everyone.
    let rotates = match owner(token) {
        Ok(worker_uid) if !can_write_dir(dir, worker_uid) => Err(format!(
            "cannot rotate: {} is not the worker's to write",
            dir.display()
        )),
        _ => Ok(()),
    };
    checks.push(Check::new(
        format!("worker token directory {}", dir.display()),
        rotates,
    ));
    checks
}

/// The build tools as a build gets them: one line per configured repo,
/// asked of the runner on `socket`, the process that runs every check and
/// job on this host, as its user and in the repo's clone, so the toolchain
/// the repo pins is the one checked. The line names the user the runner
/// reports, which on the box is the lane user, not the doctor's (D-1067-1).
/// A repo whose clone tracks no `Cargo.toml` is not asked about; one whose
/// clone cannot be read is.
pub(crate) fn runner_cargo_checks(config: &Config, socket: &Path) -> Vec<Check> {
    let mut git = LiveGit::new(&config.clones, &config.worktrees);
    git.timeout = Duration::from_secs(30);
    let mut repos = Vec::new();
    let mut without = Vec::new();
    for (name, repo) in &config.repos {
        git.main = repo.base_branch.clone();
        match git.tracks(name, "Cargo.toml") {
            Ok(false) => without.push(Check {
                note: Some("cargo doesn't apply: git tracks no Cargo.toml".to_string()),
                ..Check::new(name.clone(), Ok(()))
            }),
            Ok(true) | Err(_) => repos.push(name.clone()),
        }
    }
    if !repos.is_empty() {
        without.extend(cargo_checks(&repos, ask_runner_cargo(socket, &repos)));
    }
    without.sort_by(|a, b| a.name.cmp(&b.name));
    without
}

/// The runner's answer to `cargo` for `repos`, or why there is none.
fn ask_runner_cargo(
    socket: &Path,
    repos: &[String],
) -> Result<crate::worker::protocol::CargoReport, String> {
    use crate::worker::protocol::Message;
    let not_answering = |error: &dyn std::fmt::Display| {
        format!(
            "the runner at {} is not answering: {error}",
            socket.display()
        )
    };
    let mut stream =
        std::os::unix::net::UnixStream::connect(socket).map_err(|e| not_answering(&e))?;
    // Each repo's cargo may take its own few minutes when rustup first
    // installs a pinned toolchain.
    let wait = Duration::from_secs(300 * repos.len() as u64 + 30);
    stream
        .set_read_timeout(Some(wait))
        .map_err(|e| not_answering(&e))?;
    let call = Message::Cargo {
        id: 1,
        repos: repos.to_vec(),
    };
    stream
        .write_all(call.line().as_bytes())
        .map_err(|e| not_answering(&e))?;
    let mut reader = std::io::BufReader::new(stream);
    loop {
        match crate::worker::read(&mut reader) {
            Ok(Some(Message::Reply { id: 1, ok })) => {
                return serde_json::from_value(ok)
                    .map_err(|e| format!("the runner at {}: {e}", socket.display()));
            }
            Ok(Some(Message::Error { id: 1, error })) => {
                return Err(format!(
                    "the runner at {}: {}",
                    socket.display(),
                    error.message
                ));
            }
            // An `ended` sent to every connection, or another reply.
            Ok(Some(_)) => continue,
            Ok(None) => return Err(not_answering(&"it closed the connection")),
            Err(error) => return Err(not_answering(&error)),
        }
    }
}

/// The lines for `repos` from the runner's answer: `cargo <version> as
/// <user>`, or a failure with cargo's output; every repo fails, naming the
/// socket, when the runner could not be asked.
fn cargo_checks(
    repos: &[String],
    asked: Result<crate::worker::protocol::CargoReport, String>,
) -> Vec<Check> {
    let report = match asked {
        Ok(report) => report,
        Err(why) => {
            return repos
                .iter()
                .map(|repo| Check::new(repo.clone(), Err(format!("cargo: {why}"))))
                .collect();
        }
    };
    let user = &report.user;
    repos
        .iter()
        .map(|repo| {
            let run = report.repos.iter().find(|run| &run.repo == repo);
            let result = match run {
                None => Err(format!("cargo as {user}: the runner gave no answer for it")),
                Some(run) if run.status == Some(0) => {
                    let version = run.output.lines().next().unwrap_or("").trim();
                    return Check {
                        note: Some(format!("{version} as {user}")),
                        ..Check::new(repo.clone(), Ok(()))
                    };
                }
                Some(run) => Err(match run.status {
                    Some(code) => {
                        format!("cargo --version as {user} exited {code}: {}", run.output)
                    }
                    None => format!("cargo --version as {user}: {}", run.output),
                }),
            };
            Check::new(repo.clone(), result)
        })
        .collect()
}

/// Whether an App key file is a regular file this process can open and no
/// other user can read or write. Opened, never read: yardd reads it only to
/// sign.
/// Where INSTALL.md puts a lane host's worker config.
const INSTALLED_WORKER_CONFIG: &str = "/etc/yard/worker.toml";

/// The worker config named by `YARD_WORKER_CONFIG`, else the installed
/// one's path. In a test neither: the install of the host the tests run on,
/// whose jobs have `YARD_WORKER_CONFIG` set, and its runner must not reach
/// them.
fn host_worker_config() -> (Option<PathBuf>, &'static Path) {
    match cfg!(test) {
        true => (None, Path::new("/nonexistent/yard/worker.toml")),
        false => (
            std::env::var_os("YARD_WORKER_CONFIG")
                .filter(|named| !named.is_empty())
                .map(PathBuf::from),
            Path::new(INSTALLED_WORKER_CONFIG),
        ),
    }
}

/// The worker config the doctor reads: the one named, else the installed one
/// when there is one.
fn worker_config_path<'a>(named: Option<&'a Path>, installed: &'a Path) -> Option<&'a Path> {
    named.or_else(|| installed.exists().then_some(installed))
}

/// The mode INSTALL.md gives a lane host's `worker.toml`: the worker's
/// group reads it, and no other user can, since it may hold the worker's
/// token.
const WORKER_CONFIG_MODE: u32 = 0o640;

/// The worker config's mode and owner, by stat alone, so a user that cannot
/// read the file still checks it. It fails when the group can write it or
/// another user can read or write it; the note names its owner and group.
/// When this user cannot read it, the note says the worker token's and the
/// runner's cargo lines, which need its contents, were not checked.
fn worker_config_check(path: &Path, open: &OpenFn) -> Check {
    use std::os::unix::fs::MetadataExt;
    let name = format!("worker config {}", path.display());
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) => return Check::new(name, Err(format!("{}: {error}", path.display()))),
    };
    let mode = meta.mode() & 0o7777;
    let owner = crate::accounts::user_name(meta.uid()).unwrap_or_else(|| meta.uid().to_string());
    let group = crate::accounts::group_name(meta.gid()).unwrap_or_else(|| meta.gid().to_string());
    let problem = worker_config_problem(mode, meta.uid(), &group)
        .map_err(|problem| format!("{}: {problem}", path.display()));
    let unreadable = refused_to_read(open(path));
    let note = match unreadable {
        false => format!("{owner}:{group} {mode:04o}"),
        true => format!(
            "{owner}:{group} {mode:04o}; not readable by this user, so the worker token's \
             and the runner's cargo lines were not checked"
        ),
    };
    Check {
        note: Some(note),
        ..Check::new(name, problem)
    }
}

/// The group INSTALL.md gives a lane host's `worker.toml`.
const WORKER_CONFIG_GROUP: &str = "yard-worker";

/// How doctor tries to open a file; a test swaps in a refusal.
type OpenFn = dyn Fn(&Path) -> std::io::Result<()>;

fn open_file(path: &Path) -> std::io::Result<()> {
    fs::File::open(path).map(drop)
}

/// Whether opening a file was refused for permission.
fn refused_to_read(opened: std::io::Result<()>) -> bool {
    matches!(opened, Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied)
}

/// Whether a worker config's owner, group and permission bits are the
/// install's: owned by root, group `yard-worker`, the group reads it, the
/// group does not write it and others have nothing.
fn worker_config_problem(mode: u32, uid: u32, group: &str) -> Result<(), String> {
    let wants = format!("wants {WORKER_CONFIG_MODE:04o} (owner root, group {WORKER_CONFIG_GROUP})");
    match (mode & 0o027, mode & 0o040) {
        (0, 0o040) => {}
        (0, _) => {
            return Err(format!(
                "mode {mode:04o} gives the group no read, so the worker cannot start from it; \
                 {wants}"
            ));
        }
        _ => {
            return Err(format!(
                "mode {mode:04o} lets other users read or write it; {wants}"
            ));
        }
    }
    if uid != 0 || group != WORKER_CONFIG_GROUP {
        return Err(format!(
            "owned by uid {uid} group {group}, so a user other than root can read it; {wants}"
        ));
    }
    Ok(())
}

/// Whether the user `uid` can create, rename and remove files in `dir`: write
/// and search permission through the directory's owner, group or others.
pub(crate) fn can_write_dir(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::metadata(dir) else {
        return false;
    };
    if !meta.is_dir() {
        return false;
    }
    let mode = meta.mode();
    match uid {
        0 => true,
        _ if meta.uid() == uid => mode & 0o300 == 0o300,
        _ if groups_of(uid).contains(&meta.gid()) => mode & 0o030 == 0o030,
        _ => mode & 0o003 == 0o003,
    }
}

/// The groups `uid` is in: its primary group and the others the system
/// lists for it. Empty when the user is unknown.
fn groups_of(uid: u32) -> Vec<u32> {
    // SAFETY: getpwuid returns null or a pointer to a passwd entry that
    // stays valid until the next getpw call; it is read at once, and no
    // other thread of this process calls getpw meanwhile in doctor.
    let (name, primary) = unsafe {
        let entry = libc::getpwuid(uid);
        if entry.is_null() {
            return Vec::new();
        }
        ((*entry).pw_name, (*entry).pw_gid)
    };
    let mut count: libc::c_int = 64;
    let mut groups: Vec<libc::gid_t> = vec![0; count as usize];
    // SAFETY: `groups` holds `count` entries, which getgrouplist fills and
    // sets `count` to the number it needs; `name` is a valid C string.
    let found = unsafe {
        libc::getgrouplist(
            name,
            primary as _,
            groups.as_mut_ptr() as *mut _,
            &mut count,
        )
    };
    if found < 0 {
        groups = vec![0; count.max(0) as usize];
        // SAFETY: as above, with the size it asked for.
        unsafe {
            libc::getgrouplist(
                name,
                primary as _,
                groups.as_mut_ptr() as *mut _,
                &mut count,
            )
        };
    }
    groups.truncate(count.max(0) as usize);
    groups.push(primary);
    groups
}

/// The check of one App's key. A `key_path` is checked here. A
/// `key_credential` is readable only by `yardd`'s unit, so `yardd` is asked
/// which keys it loaded; `loaded` answers that, or why it cannot.
fn key_check(
    name: &str,
    app: &crate::config::App,
    loaded: &dyn Fn() -> Result<Vec<String>, String>,
) -> Check {
    let table = format!("[github.{name}]");
    if let Some(path) = &app.key_path {
        return Check::new(format!("{table} key_path"), key_file(path));
    }
    let check = format!("{table} key_credential");
    match loaded() {
        Ok(keys) if keys.iter().any(|key| key == name) => Check::new(check, Ok(())),
        Ok(_) => Check::new(
            check,
            Err("yardd says it did not load this key".to_string()),
        ),
        Err(why) => Check {
            note: Some(format!(
                "cannot check: {why}; systemd loads the key for yardd, which refuses to \
                 start without it"
            )),
            ..Check::new(check, Ok(()))
        },
    }
}

/// Unlike an App key, the outside key never fails doctor.
fn outside_key_check(loaded: &dyn Fn() -> Result<Vec<String>, String>) -> Check {
    let note = match loaded() {
        Ok(keys) if keys.iter().any(|k| k == "outside") => "loaded",
        Ok(_) => "not loaded; manual fallback available",
        Err(_) => "cannot check: yardd is not answering; manual fallback available",
    };
    Check {
        note: Some(note.into()),
        ..Check::new("[github.outside] key_credential (optional)", Ok(()))
    }
}

/// The status the running `yardd` answers, or why there is none.
fn yardd_status(config: &Config) -> Result<serde_json::Value, String> {
    let request = crate::service::server::Request {
        command: crate::cli::Command::Status(crate::cli::StatusArgs {
            role: None,
            doing: None,
            waiting: Vec::new(),
            note: None,
            by: None,
            history: false,
        }),
        stdin: String::new(),
        token: None,
    };
    crate::service::server::ask(&config.service.socket, &request)
        .map(|output| output.value)
        .map_err(|_| "yardd is not answering".to_string())
}

/// The App keys the running `yardd` loaded, from its status.
fn yardd_keys(status: &Result<serde_json::Value, String>) -> Result<Vec<String>, String> {
    let status = status.as_ref().map_err(Clone::clone)?;
    serde_json::from_value(status["keys"].clone())
        .map_err(|error| format!("yardd's status names no keys: {error}"))
}

/// What the running `yardd` says of push to the app: why it is off, and
/// whether its key file was refused (D-1422-1).
struct PushAnswer {
    off: Option<String>,
    key_refused: bool,
}

/// The push answer in the status. An older `yardd` does not give one, and
/// that is an error: the check cannot see.
fn yardd_push(status: &Result<serde_json::Value, String>) -> Result<PushAnswer, String> {
    let status = status.as_ref().map_err(Clone::clone)?;
    let push = &status["push"];
    let unsaid = || "yardd's status does not say whether push to the app is off".to_string();
    let off = match &push["off"] {
        serde_json::Value::Null => None,
        serde_json::Value::String(line) => Some(line.clone()),
        _ => return Err(unsaid()),
    };
    let key_refused = push["key_refused"].as_bool().ok_or_else(unsaid)?;
    Ok(PushAnswer { off, key_refused })
}

/// The check of the push key. Unset, push is off and the check passes. Set
/// and refused by the running `yardd`, the check fails with yardd's reason;
/// set and loaded, it passes. With `yardd` down, or an older one that does
/// not say, it passes and says it cannot check.
fn push_check(key_set: bool, status: &Result<serde_json::Value, String>) -> Check {
    let name = "[console] apns_key_file";
    if !key_set {
        return Check {
            note: Some("push to the app is off: [console] apns_key_file is not set".to_string()),
            ..Check::new(name, Ok(()))
        };
    }
    match yardd_push(status) {
        Ok(PushAnswer {
            key_refused: true,
            off: Some(line),
        }) => Check::new(name, Err(line)),
        Ok(answer) => Check {
            note: answer
                .off
                .map(|line| format!("push to the app is off: {line}")),
            ..Check::new(name, Ok(()))
        },
        Err(why) => Check {
            note: Some(format!("cannot check: {why}")),
            ..Check::new(name, Ok(()))
        },
    }
}

fn rental_checks(config: &Config) -> Vec<Check> {
    let mut checks = Vec::new();
    for (name, rental) in &config.rentals {
        checks.push(rental_key_check(
            &format!("[rentals.{name}]"),
            rental.key_path.as_deref(),
            rental.key_credential.as_deref(),
        ));
    }
    if let Some(network) = &config.network {
        checks.push(rental_key_check(
            "[network]",
            network.key_path.as_deref(),
            network.key_credential.as_deref(),
        ));
    }
    for (name, host) in &config.hosts {
        if host.rented.is_some() {
            checks.push(Check::new(
                format!("[hosts.{name}.rented]"),
                Err("renting is not ready".into()),
            ));
        }
    }
    checks
}

fn rental_key_check(table: &str, path: Option<&Path>, credential: Option<&str>) -> Check {
    let path = path.map(Path::to_path_buf).or_else(|| {
        credential.and_then(|name| {
            std::env::var_os("CREDENTIALS_DIRECTORY")
                .filter(|dir| !dir.is_empty())
                .map(|dir| PathBuf::from(dir).join(name))
        })
    });
    match path {
        Some(path) => Check::new(format!("{table} key"), key_file(&path)),
        None => Check {
            note: Some("cannot check: credential directory is not available to doctor".into()),
            ..Check::new(format!("{table} key"), Ok(()))
        },
    }
}

fn key_file(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let shown = |error: std::io::Error| format!("{}: {error}", path.display());
    let meta = fs::metadata(path).map_err(shown)?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "{}: mode {mode:o} lets other users read it; make it 0600 or 0400, owned by yardd's user",
            path.display()
        ));
    }
    fs::File::open(path).map(drop).map_err(shown)
}

/// Whether `/bin/sh` finds `program` on `path`, as the job will: a builtin
/// counts, a path must be an executable file.
fn on_path(program: &OsString, path: &OsString) -> Result<(), String> {
    let found = Command::new("/bin/sh")
        .args(["-c", "command -v \"$1\" >/dev/null", "sh"])
        .arg(program)
        .env_clear()
        .env("PATH", path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("/bin/sh: {error}"))?;
    match found.success() {
        true => Ok(()),
        false => Err(format!(
            "{} not found on PATH {}",
            program.to_string_lossy(),
            path.to_string_lossy()
        )),
    }
}

/// Whether this process can make files in `dir`, or, if it does not exist
/// yet, in the nearest directory above it that does. Leaves nothing behind.
fn writable(dir: &Path) -> Result<(), String> {
    let mut at = dir;
    while !at.exists() {
        match at.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => at = parent,
            _ => break,
        }
    }
    if !at.is_dir() {
        return Err(format!("{}: not a directory", at.display()));
    }
    let probe = at.join(format!(".yard-probe-{}", std::process::id()));
    let made = OpenOptions::new().write(true).create_new(true).open(&probe);
    match made {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(error) if at == dir => Err(format!("{}: {error}", dir.display())),
        Err(error) => Err(format!(
            "{}: cannot be made in {}: {error}",
            dir.display(),
            at.display()
        )),
    }
}

/// The checks that failed, one per line, for a start error.
pub(crate) fn failures(checks: &[Check]) -> Option<String> {
    let lines: Vec<String> = checks
        .iter()
        .filter_map(|check| {
            let problem = check.problem.as_ref()?;
            Some(format!("{}: {problem}", check.name))
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[derive(Debug, Parser)]
#[command(
    name = "yard doctor",
    about = "Check that an install can run a ticket; exits 1 on any failure"
)]
struct Args {
    /// The config file.
    #[arg(long, env = "YARD_CONFIG")]
    config: PathBuf,
    /// A worker's `worker.toml`, to check its guards too; repeat for each
    /// worker. Run on the host that has the file.
    #[arg(long)]
    worker: Vec<PathBuf>,
    /// This host's worker config, for the worker token's lines and the
    /// runner's cargo lines. Absent, the installed `/etc/yard/worker.toml`
    /// when there is one; else they are left out.
    /// `YARD_WORKER_CONFIG` when the flag is absent.
    #[arg(long)]
    worker_config: Option<PathBuf>,
    /// Inspect one role's machine mapping and runtime holds.
    #[arg(long)]
    role: Option<String>,
    /// Inspect one machine without substituting a local tool probe.
    #[arg(long)]
    host: Option<String>,
}

/// `yard doctor`: print every check, `ok` or `FAIL` with its reason, then
/// `yardd`'s memory, `ok` or `warn`, and return 1 when any check failed. Run it as the user yardd runs as.
pub fn cli(args: impl IntoIterator<Item = OsString>) -> u8 {
    cli_to(args, &mut std::io::stdout(), &open_file)
}

/// `cli`, writing its report to `out`.
#[cfg(test)]
fn run(args: impl IntoIterator<Item = OsString>, out: &mut impl Write) -> u8 {
    cli_to(args, out, &open_file)
}

/// The sleep and restart notes for `config`'s host, from its own commands.
type NotesFn = dyn Fn(&Config) -> Vec<String>;

fn mac_notes(config: &Config) -> Vec<String> {
    sleep::lines(
        cfg!(target_os = "macos"),
        config.database.exists(),
        &sleep::run_command,
    )
}

/// `cli`, writing its report to `out`, opening files with `open`.
fn cli_to(args: impl IntoIterator<Item = OsString>, out: &mut dyn Write, open: &OpenFn) -> u8 {
    report(args, out, open, &mac_notes)
}

/// `cli_to`, printing the notes `notes` gives in place of this host's.
fn report(
    args: impl IntoIterator<Item = OsString>,
    out: &mut dyn Write,
    open: &OpenFn,
    notes: &NotesFn,
) -> u8 {
    let args = Args::parse_from(args);
    let config = match Config::load(&args.config) {
        Ok(config) => config,
        Err(error) => {
            let _ = writeln!(out, "FAIL config: {error}");
            return 1;
        }
    };
    if args.role.is_some() || args.host.is_some() {
        return match role_machines::lines(
            &config,
            &yardd_status(&config),
            args.role.as_deref(),
            args.host.as_deref(),
        ) {
            Ok(lines) => {
                for line in lines {
                    let _ = writeln!(out, "{line}");
                }
                0
            }
            Err(why) => {
                let _ = writeln!(out, "FAIL role machines: {why}");
                1
            }
        };
    }
    // A lane host's unit sets `YARD_WORKER_CONFIG`; a plain `yard doctor`
    // there reads the config the install puts at the same place.
    let (from_env, installed) = host_worker_config();
    let named = args.worker_config.or(from_env);
    let worker_path = worker_config_path(named.as_deref(), installed);
    // Its mode and owner come from a stat, which needs no read: the install's
    // 0640 root:yard-worker file is one the user `yard` cannot read.
    let mode_check = worker_path.map(|path| worker_config_check(path, open));
    let worker = match worker_path.filter(|path| !refused_to_read(open(path))) {
        None => None,
        Some(path) => match crate::worker::WorkerConfig::load(path) {
            Ok(worker) => Some(worker),
            Err(error) => {
                for check in mode_check.iter() {
                    let _ = match &check.problem {
                        None => writeln!(out, "ok   {}", check.name),
                        Some(problem) => writeln!(out, "FAIL {}: {problem}", check.name),
                    };
                }
                let _ = writeln!(out, "FAIL worker config: {error}");
                return 1;
            }
        },
    };
    let mut checks = all_checks(&config);
    checks.extend(mode_check);
    checks.extend(token_checks(&config, worker.as_ref()));
    let lane = worker.as_ref().map(|worker| worker.runner.as_path());
    checks.extend(role_tools::checks(&config, lane));
    // Builds run in this host's runner, as its user: cargo is asked of it.
    if let Some(worker) = &worker {
        checks.extend(runner_cargo_checks(&config, &worker.runner));
    }
    for file in &args.worker {
        match crate::worker::WorkerConfig::load(file) {
            Ok(worker) => checks.extend(worker_checks(&worker)),
            Err(error) => checks.push(Check::new("worker.toml", Err(error.to_string()))),
        }
    }
    for check in &checks {
        let _ = match &check.problem {
            None => match &check.note {
                None => writeln!(out, "ok   {}", check.name),
                Some(note) => writeln!(out, "ok   {}: {note}", check.name),
            },
            Some(problem) => {
                let _ = writeln!(out, "FAIL {}: {problem}", check.name);
                match &check.note {
                    None => Ok(()),
                    Some(note) => writeln!(out, "     {}: {note}", check.name),
                }
            }
        };
    }
    // Notes, not checks: they print here and never change the exit code.
    for line in notes(&config) {
        let _ = writeln!(out, "{line}");
    }
    for line in memory::lines(&yardd_status(&config)) {
        let _ = writeln!(out, "{line}");
    }
    for line in
        role_machines::lines(&config, &yardd_status(&config), None, None).unwrap_or_default()
    {
        let _ = writeln!(out, "{line}");
    }
    u8::from(checks.iter().any(|check| check.problem.is_some()))
}

#[cfg(test)]
mod cargo_tests;
mod memory;
mod role_machines;
mod role_tools;
mod roles;
mod sleep;
#[cfg(test)]
mod tests;
