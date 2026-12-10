//! What an install needs before a ticket can run. `yardd` refuses to start
//! on the first two groups (paths it writes, the briefs); `yard doctor`
//! checks those and the rest: the App keys, each repo's clone, and the
//! programs jobs run.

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
    MERGE_BRIEF, MERGE_REVIEW_BRIEF, REPAIR_BRIEF, TASK_QUESTIONS_BRIEF,
};

/// One thing checked and what is wrong with it, if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub problem: Option<String>,
    /// What a check that passed could not see for itself.
    pub note: Option<String>,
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
/// when some host runs jobs in process and the config names none, since
/// every such job would then be refused; not applicable when every host has
/// a worker.
fn job_api_check(config: &Config) -> Check {
    let name = "network API address for jobs in process";
    if !config.runs_in_process() {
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

/// The brief files `prepare` reads: one per model job kind, the check
/// repair section and the merge repair brief, and the activation preamble
/// `yard activation brief` reads.
pub fn brief_files() -> Vec<String> {
    let kinds = [
        JobKind::Diagnose,
        JobKind::Build,
        JobKind::Questions,
        JobKind::Review,
        JobKind::Behaviour,
        JobKind::Fix,
        JobKind::Verify,
    ];
    let mut files: Vec<String> = kinds.iter().map(|kind| format!("{kind}.md")).collect();
    files.extend(
        [
            REPAIR_BRIEF,
            MERGE_BRIEF,
            MERGE_REVIEW_BRIEF,
            TASK_QUESTIONS_BRIEF,
            crate::brief::PREAMBLE_FILE,
            crate::brief::TRIAGE_FILE,
            crate::improve::PREAMBLE_FILE,
            crate::standup::BRIEF_FILE,
        ]
        .map(str::to_string),
    );
    files
}

/// The checks `yardd` will not start without: every directory it writes
/// is writable by this process, and every brief is readable.
pub fn start_checks(config: &Config) -> Vec<Check> {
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
    // The database itself, when it is there already.
    if config.database.exists() {
        let open = OpenOptions::new().write(true).open(&config.database);
        let open = open
            .map(drop)
            .map_err(|error| format!("{}: {error}", config.database.display()));
        checks[0].problem = checks[0].problem.take().or(open.err());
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

/// Every check: [`start_checks`], the App key files, each repo's clone and
/// the programs each harness and the check start, looked up on the jobs'
/// `PATH`.
pub fn all_checks(config: &Config) -> Vec<Check> {
    let mut checks = start_checks(config);
    let loaded = || yardd_keys(config);
    for (name, app) in [
        ("agents", &config.github.agents),
        ("reviewer", &config.github.reviewer),
    ] {
        checks.push(key_check(name, app, &loaded));
    }
    let signed = config.console.as_ref().is_some_and(|c| c.signed_writes);
    checks.push(Check::new(
        format!("[console] signed_writes = {signed}"),
        Ok(()),
    ));
    checks.push(job_api_check(config));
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
    checks.extend(auto_merge_live(config));
    for (name, repo) in &config.repos {
        let clone = git.check_clone(name).map_err(|error| error.to_string());
        checks.push(Check::new(format!("clone {name}"), clone));
        let mut commands = vec![("check", &repo.check)];
        commands.extend(
            repo.check_tests
                .as_ref()
                .map(|tests| ("check_tests", tests)),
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

/// The auto-merge check of each configured repo, read with the agents App's
/// key when this process can read it; with the key only in `yardd`'s
/// credentials, or no store yet, each repo's line says it cannot check.
fn auto_merge_live(config: &Config) -> Vec<Check> {
    let readable = config.github.agents.key_path.is_some() && config.database.exists();
    let tokens = crate::ports::github::live::TokenCache::default();
    let mut adapters = Vec::new();
    for (name, repo) in &config.repos {
        let github = match readable {
            true => crate::cli::live_github(config, &repo.base_branch, &tokens)
                .map_err(|error| error.to_string()),
            false => Err("the agents App's key is yardd's to read".to_string()),
        };
        adapters.push((name.clone(), github));
    }
    let mut checks = Vec::new();
    for (name, github) in &adapters {
        match github {
            Ok(github) => checks.extend(auto_merge_checks(&[(name.clone(), github)])),
            Err(why) => checks.push(Check {
                note: Some(format!("cannot check: {why}")),
                ..Check::new(auto_merge_name(name), Ok(()))
            }),
        }
    }
    checks
}

fn auto_merge_name(repo: &str) -> String {
    format!("{repo} auto-merge off")
}

/// One line per repo: a repo that allows GitHub's auto-merge fails, since
/// GitHub could merge on a `yard/review` status `yardd` did not act on, and
/// `yard review trust-on` is refused while one does (identities.md, the
/// amendment of 2026-12-06). A repo whose setting cannot be read says so.
pub fn auto_merge_checks(repos: &[(String, &dyn crate::ports::github::GitHub)]) -> Vec<Check> {
    repos
        .iter()
        .map(|(repo, github)| match github.allows_auto_merge(repo) {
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
        })
        .collect()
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
        Some(file) => harness::version(&file.to_string_lossy())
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

/// The `PATH` jobs run with: `[jobs] path`, else this process's own.
fn jobs_path(config: &Config) -> OsString {
    match &config.jobs.path {
        Some(path) => path.into(),
        None => std::env::var_os("PATH").unwrap_or_default(),
    }
}

/// A shell word with its quoting removed, and whether any of it was quoted
/// or escaped: only an unquoted word can be a keyword, as `"if"` names a
/// command.
type Word = (String, bool);

/// The program each simple command in a shell line starts: the first word
/// after any `&&`, `||`, `;` or `|` outside quotes and not escaped with a
/// backslash, past `NAME=value` assignments, with its quoting removed.
fn programs(line: &str) -> Vec<String> {
    let mut programs = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let mut quote = None;
    let mut escaped = false;
    // A final `;` ends the last command.
    for c in line.chars().chain([';']) {
        if escaped {
            escaped = false;
            let word = word.get_or_insert_default();
            word.0.push(c);
            word.1 = true;
            continue;
        }
        match (quote, c) {
            (None | Some('"'), '\\') => escaped = true,
            (Some(open), c) if c == open => quote = None,
            (Some(_), c) => word.get_or_insert_default().0.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default().1 = true;
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, '&' | '|' | ';') => {
                words.extend(word.take());
                programs.extend(program(&words));
                words.clear();
            }
            (None, c) => word.get_or_insert_default().0.push(c),
        }
    }
    programs
}

/// The program a simple command's words start, if any. Leading
/// assignments and the keywords that precede a command (`if`, `then`, `do`,
/// `!`, ...) are dropped and the next word taken; `time` also takes its
/// `-p` and `--`. A command that is only a closing keyword, only
/// assignments, or a `for` or `case` head starts none.
fn program(words: &[Word]) -> Option<String> {
    const LEADING: [&str; 10] = [
        "if", "then", "elif", "else", "while", "until", "do", "!", "time", "{",
    ];
    let mut rest = words.iter();
    let first = loop {
        let (word, quoted) = rest.next()?;
        let keyword = !quoted && LEADING.contains(&word.as_str());
        if !quoted && word == "time" {
            let mut flags = rest.clone().peekable();
            while flags
                .next_if(|(w, quoted)| !quoted && (w == "-p" || w == "--"))
                .is_some()
            {
                rest.next();
            }
        } else if !(keyword || assignment(word)) {
            break (word, *quoted);
        }
    };
    let (name, quoted) = first;
    let closing = !quoted && ["fi", "done", "esac", "}"].contains(&name.as_str());
    match name.as_str() {
        "for" | "case" if !quoted => None,
        _ if closing && rest.next().is_none() => None,
        _ => Some(name.clone()),
    }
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

/// Whether an App key file is a regular file this process can open and no
/// other user can read or write. Opened, never read: yardd reads it only to
/// sign.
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

/// The App keys the running `yardd` loaded, from its status.
fn yardd_keys(config: &Config) -> Result<Vec<String>, String> {
    let request = crate::service::server::Request {
        command: crate::cli::Command::Status {
            role: None,
            doing: None,
            waiting: Vec::new(),
        },
        stdin: String::new(),
        token: None,
    };
    let output = crate::service::server::ask(&config.service.socket, &request)
        .map_err(|_| "yardd is not answering".to_string())?;
    serde_json::from_value(output.value["keys"].clone())
        .map_err(|error| format!("yardd's status names no keys: {error}"))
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
pub fn failures(checks: &[Check]) -> Option<String> {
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
}

/// `yard doctor`: print every check, `ok` or `FAIL` with its reason, and
/// return 1 when any failed. Run it as the user yardd runs as.
pub fn cli(args: impl IntoIterator<Item = OsString>) -> u8 {
    let args = Args::parse_from(args);
    let mut out = std::io::stdout();
    let config = match Config::load(&args.config) {
        Ok(config) => config,
        Err(error) => {
            let _ = writeln!(out, "FAIL config: {error}");
            return 1;
        }
    };
    let checks = all_checks(&config);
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
    u8::from(checks.iter().any(|check| check.problem.is_some()))
}

#[cfg(test)]
mod tests;
