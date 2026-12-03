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

use crate::config::Config;
use crate::ports::git::live::LiveGit;
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::live::{MERGE_BRIEF, REPAIR_BRIEF};

/// One thing checked and what is wrong with it, if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub problem: Option<String>,
}

impl Check {
    fn new(name: impl Into<String>, result: Result<(), String>) -> Check {
        Check {
            name: name.into(),
            problem: result.err(),
        }
    }
}

/// The brief files `prepare` reads: one per model job kind, the check
/// repair section and the merge repair brief.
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
    files.extend([REPAIR_BRIEF, MERGE_BRIEF].map(str::to_string));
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
    for file in brief_files() {
        let path = config.jobs.briefs.join(&file);
        let read = fs::read_to_string(&path)
            .map(drop)
            .map_err(|error| format!("{}: {error}", path.display()));
        checks.push(Check::new(format!("[jobs] briefs {file}"), read));
    }
    checks
}

/// Every check: [`start_checks`], the App key files, each repo's clone and
/// the programs `delegate` and the check start, looked up on the jobs'
/// `PATH`.
pub fn all_checks(config: &Config) -> Vec<Check> {
    let mut checks = start_checks(config);
    for (table, app) in [
        ("[github.agents]", &config.github.agents),
        ("[github.reviewer]", &config.github.reviewer),
    ] {
        // Opened, never read: yardd reads the key only to sign.
        let open = fs::File::open(&app.key_path)
            .map(drop)
            .map_err(|error| format!("{}: {error}", app.key_path.display()));
        checks.push(Check::new(format!("{table} key_path"), open));
    }
    let mut git = LiveGit::new(&config.clones, &config.worktrees);
    git.timeout = Duration::from_secs(30);
    let path = jobs_path(config);
    let delegate = config.jobs.delegate.as_os_str().to_os_string();
    checks.push(Check::new("[jobs] delegate", on_path(&delegate, &path)));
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

/// The `PATH` jobs run with: `[jobs] path`, else this process's own.
fn jobs_path(config: &Config) -> OsString {
    match &config.jobs.path {
        Some(path) => path.into(),
        None => std::env::var_os("PATH").unwrap_or_default(),
    }
}

/// The program each simple command in a shell line starts: the first word
/// after any `&&`, `||`, `;` or `|`, past `NAME=value` assignments.
fn programs(line: &str) -> Vec<String> {
    line.split(['&', '|', ';'])
        .filter_map(|command| {
            command
                .split_whitespace()
                .find(|word| !word.contains('='))
                .map(str::to_string)
        })
        .collect()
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
            None => writeln!(out, "ok   {}", check.name),
            Some(problem) => writeln!(out, "FAIL {}: {problem}", check.name),
        };
    }
    u8::from(checks.iter().any(|check| check.problem.is_some()))
}

#[cfg(test)]
mod tests;
