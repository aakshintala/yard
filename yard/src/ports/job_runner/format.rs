//! The end of an author job: its repo's `format` command, run by the job's
//! supervisor in the worktree once the model's session has ended, before yard
//! commits the change (pipeline.md section 1: a formatter that writes is the
//! author job's work). The check keeps the formatter's check mode as a guard.
//!
//! A job that committed its work itself and left nothing uncommitted gets
//! what the formatter changed amended into that commit: no review or record
//! has named that head yet, since yard records it only after the job ends.
//! Otherwise the formatter's changes stay in the worktree beside the job's,
//! and yard's own commit of the job's work takes them.
//!
//! Nothing here fails the job. A formatter that cannot run, fails or outlasts
//! [`FORMAT_TIMEOUT`], or an amend that fails, gives one line for the job's
//! log ([`FORMAT_NOTE`]), and the check's formatter check then fails as it
//! would have, for the repair to see.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::live::CHECK_ID;

/// The file in a job dir holding the one line a failed format run left,
/// which the job's log ends with.
pub(crate) const FORMAT_NOTE: &str = "format";

/// How long the format command may run before it is killed.
pub(crate) const FORMAT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// How long one git command here may run before it is killed.
const GIT_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// The worktree's head now, if git can tell. Read before the model's
/// session starts, so [`run`] knows whether the job made a commit.
pub(crate) fn head(worktree: &Path) -> Option<String> {
    let output = git(worktree, &["rev-parse", "--verify", "HEAD"]).ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Run `command` with `/bin/sh -c` in `worktree`, then amend the job's own
/// commit when the job made one (the head is no longer `started`) and left
/// nothing uncommitted. `mark` is the job dir the command carries as
/// [`CHECK_ID`], so what it starts is ended with the job (t-1959); `None`
/// leaves it unset. `None` as the result when all went well; otherwise the
/// one line the job's log ends with.
pub(crate) fn run(
    command: &str,
    worktree: &Path,
    started: Option<&str>,
    timeout: Duration,
    mark: Option<&Path>,
) -> Option<String> {
    let committed = started.is_some_and(|started| head(worktree).as_deref() != Some(started));
    let clean = match status(worktree) {
        Ok(status) => status.is_empty(),
        Err(error) => return Some(note(command, &format!("git status: {error}"))),
    };
    if let Err(error) = shell(command, worktree, timeout, mark) {
        return Some(note(command, &error));
    }
    if !(committed && clean) {
        return None;
    }
    match status(worktree) {
        Ok(status) if status.is_empty() => None,
        Ok(_) => amend(worktree).err().map(|error| {
            note(
                command,
                &format!("its changes could not be amended into the job's commit: {error}"),
            )
        }),
        Err(error) => Some(note(command, &format!("git status: {error}"))),
    }
}

/// Write `line` to the job dir's [`FORMAT_NOTE`].
pub(crate) fn keep_note(dir: &Path, line: &str) -> io::Result<()> {
    super::supervise::write_atomic(&dir.join(FORMAT_NOTE), &format!("{line}\n"))
}

/// The job dir's [`FORMAT_NOTE`], if a format run left one.
pub(crate) fn read_note(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join(FORMAT_NOTE))
        .ok()
        .map(|line| line.trim_end().to_string())
        .filter(|line| !line.is_empty())
}

fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

fn note(command: &str, why: &str) -> String {
    let (command, why) = (one_line(command), one_line(why));
    format!(
        "yard: the repo's format command `{command}` failed, so the change is committed as the job left it: {why}"
    )
}

/// Run `command` to its end, or kill its group at `timeout`. An error says
/// how it ended and the last line of its output.
fn shell(
    command: &str,
    worktree: &Path,
    timeout: Duration,
    mark: Option<&Path>,
) -> Result<(), String> {
    let mut sh = Command::new("/bin/sh");
    sh.args(["-c", command]).current_dir(worktree);
    // macOS finds a detached child only by this mark (worker.md, section 7).
    match mark {
        Some(dir) => sh.env(CHECK_ID, dir),
        None => sh.env_remove(CHECK_ID),
    };
    let output = bounded(sh, timeout).map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(());
    }
    let ended = match output.status.code() {
        Some(code) => format!("exit {code}"),
        None => "killed by a signal".to_string(),
    };
    let last = [&output.stderr, &output.stdout]
        .into_iter()
        .filter_map(|text| last_line(text))
        .next();
    Err(match last {
        Some(last) => format!("{ended}: {last}"),
        None => ended,
    })
}

/// Run `command` in its own process group with its output in unlinked temp
/// files, not pipes, so a descendant that outlives it and keeps them open
/// is never waited for. At `timeout` the group is killed.
fn bounded(mut command: Command, timeout: Duration) -> io::Result<Output> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let capture = || -> io::Result<File> {
        let path = std::env::temp_dir().join(format!(
            "yard-format-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        let _ = fs::remove_file(&path);
        Ok(file)
    };
    let (stdout, stderr) = (capture()?, capture()?);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout.try_clone()?)
        .stderr(stderr.try_clone()?)
        .process_group(0)
        .spawn()?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{}", child.id())])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("it ran past {} s and was killed", timeout.as_secs()),
                ));
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    let read = |mut file: File| {
        let mut bytes = Vec::new();
        let _ = file.seek(SeekFrom::Start(0));
        let _ = file.read_to_end(&mut bytes);
        bytes
    };
    Ok(Output {
        status,
        stdout: read(stdout),
        stderr: read(stderr),
    })
}

fn last_line(text: &[u8]) -> Option<String> {
    String::from_utf8_lossy(text)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_string)
}

fn git(worktree: &Path, args: &[&str]) -> io::Result<Output> {
    let mut git = Command::new("git");
    git.args(["-c", "core.fsync=committed", "-c", "core.fsyncMethod=batch"])
        .args(args)
        .current_dir(worktree);
    bounded(git, GIT_TIMEOUT)
}

/// What `git status --porcelain` prints: empty for a clean worktree.
fn status(worktree: &Path) -> Result<String, String> {
    let output = git(worktree, &["status", "--porcelain"]).map_err(|error| error.to_string())?;
    match output.status.success() {
        true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        false => Err(last_line(&output.stderr).unwrap_or_else(|| "failed".to_string())),
    }
}

fn amend(worktree: &Path) -> Result<(), String> {
    for args in [
        &["add", "--all"][..],
        &["commit", "--quiet", "--amend", "--no-edit"][..],
    ] {
        let output = git(worktree, args).map_err(|error| error.to_string())?;
        if !output.status.success() {
            let why = last_line(&output.stderr).unwrap_or_else(|| "failed".to_string());
            return Err(format!("git {}: {why}", args.join(" ")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempDir;

    /// Names the file a `format_probe` child writes to; set only on that child.
    const PROBE: &str = "YARD_TEST_FORMAT_PROBE";

    /// A repo with one commit holding `lib.rs`, badly formatted.
    fn repo(name: &str) -> TempDir {
        let dir = TempDir::new("format", name);
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &["config", "user.name", "yard test"][..],
            &["config", "user.email", "yard@example.invalid"][..],
        ] {
            assert!(git(&dir, args).unwrap().status.success());
        }
        fs::write(dir.join("lib.rs"), "fn main() {}\n").unwrap();
        commit(&dir, "base");
        dir
    }

    fn commit(dir: &Path, message: &str) {
        assert!(git(dir, &["add", "--all"]).unwrap().status.success());
        let output = git(dir, &["commit", "--quiet", "-m", message]).unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    fn sh(dir: &Path, args: &[&str]) -> String {
        String::from_utf8(git(dir, args).unwrap().stdout)
            .unwrap()
            .trim()
            .to_string()
    }

    /// A stand-in formatter: every run of spaces in `lib.rs` becomes one.
    const FORMAT: &str = "perl -pi -e 's/  +/ /g' lib.rs";

    #[test]
    fn an_uncommitted_change_is_formatted_in_the_worktree() {
        let dir = repo("uncommitted");
        let started = head(&dir);
        fs::write(dir.join("lib.rs"), "fn   main()   {}\n").unwrap();
        assert_eq!(
            run(FORMAT, &dir, started.as_deref(), FORMAT_TIMEOUT, None),
            None
        );
        assert_eq!(
            fs::read_to_string(dir.join("lib.rs")).unwrap(),
            "fn main() {}\n"
        );
        assert_eq!(
            head(&dir),
            started,
            "nothing is committed here: yard commits it"
        );
    }

    #[test]
    fn the_jobs_own_commit_is_amended_with_the_formatting() {
        let dir = repo("committed");
        let started = head(&dir);
        fs::write(dir.join("lib.rs"), "fn   main()   { let  x = 1; }\n").unwrap();
        commit(&dir, "t-1: the job's change");
        let jobs = head(&dir);
        assert_eq!(
            run(FORMAT, &dir, started.as_deref(), FORMAT_TIMEOUT, None),
            None
        );
        assert_eq!(
            sh(&dir, &["status", "--porcelain"]),
            "",
            "nothing is left to commit"
        );
        assert_ne!(head(&dir), jobs, "the job's commit was amended");
        assert_eq!(
            sh(&dir, &["rev-parse", "HEAD~1"]),
            started.unwrap(),
            "one commit, not two"
        );
        assert_eq!(
            sh(&dir, &["log", "-1", "--format=%s"]),
            "t-1: the job's change"
        );
        assert_eq!(
            sh(&dir, &["show", "HEAD:lib.rs"]),
            "fn main() { let x = 1; }"
        );
    }

    #[test]
    fn a_job_that_committed_and_left_more_is_not_amended() {
        let dir = repo("committed-and-more");
        let started = head(&dir);
        fs::write(dir.join("lib.rs"), "fn   main()   {}\n").unwrap();
        commit(&dir, "t-1: part");
        let jobs = head(&dir);
        fs::write(dir.join("other.rs"), "more\n").unwrap();
        assert_eq!(
            run(FORMAT, &dir, started.as_deref(), FORMAT_TIMEOUT, None),
            None
        );
        assert_eq!(head(&dir), jobs);
        assert_eq!(
            fs::read_to_string(dir.join("lib.rs")).unwrap(),
            "fn main() {}\n"
        );
    }

    #[test]
    fn a_failed_format_gives_one_line_and_changes_nothing() {
        let dir = repo("failed");
        let started = head(&dir);
        fs::write(dir.join("lib.rs"), "fn   main()   {}\n").unwrap();
        let command = "echo 'error: expected item' >&2; exit 1";
        let line = run(command, &dir, started.as_deref(), FORMAT_TIMEOUT, None).unwrap();
        assert_eq!(
            line,
            format!(
                "yard: the repo's format command `{command}` failed, so the change is committed as the job left it: exit 1: error: expected item"
            )
        );
        assert_eq!(line.lines().count(), 1);
        assert_eq!(
            fs::read_to_string(dir.join("lib.rs")).unwrap(),
            "fn   main()   {}\n"
        );
    }

    #[test]
    fn a_format_past_its_timeout_is_killed() {
        let dir = repo("timeout");
        let line = run(
            "sleep 30",
            &dir,
            head(&dir).as_deref(),
            Duration::from_millis(200),
            None,
        )
        .unwrap();
        assert!(line.ends_with("it ran past 0 s and was killed"), "{line}");
    }

    #[test]
    fn a_background_child_holding_the_output_does_not_outlast_the_timeout() {
        let dir = repo("background");
        let began = Instant::now();
        let line = run(
            "sleep 30 &\nexit 3",
            &dir,
            head(&dir).as_deref(),
            Duration::from_millis(500),
            None,
        )
        .unwrap();
        assert!(began.elapsed() < Duration::from_secs(10), "{line}");
        assert_eq!(line.lines().count(), 1, "{line}");
        assert!(line.contains("sleep 30 & / exit 3"), "{line}");
    }

    /// t-1959: a format command given no mark sees `YARD_CHECK_ID` unset, even
    /// when the supervisor itself inherited one. The inherited value is given
    /// to a child process only, so the parallel tests keep their environment.
    #[test]
    fn an_unmarked_format_command_has_no_inherited_mark() {
        let scratch = TempDir::new("format", "inherited-mark-out");
        let out = scratch.join("probe");
        let exe = std::env::current_exe().unwrap();
        let module = module_path!().split_once("::").unwrap().1;
        let child = crate::testing::command(exe)
            .args([
                "--exact",
                &format!("{module}::format_probe"),
                "--test-threads=1",
            ])
            .env(PROBE, &out)
            .env(CHECK_ID, "/inherited-mark")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert_eq!(fs::read_to_string(out).unwrap(), "unset");
    }

    /// Runs only as the child of the test above: it returns at once unless
    /// `YARD_TEST_FORMAT_PROBE` names the file to write the formatter's view to.
    #[test]
    fn format_probe() {
        // hermetic: the parent test sets it on this child process only.
        let Some(out) = std::env::var_os(PROBE) else {
            return;
        };
        let dir = repo("format-probe");
        let started = head(&dir);
        let command = format!(
            "if [ -n \"${{YARD_CHECK_ID+x}}\" ]; then printf set; else printf unset; fi > '{}'",
            Path::new(&out).display()
        );
        let _ = run(&command, &dir, started.as_deref(), FORMAT_TIMEOUT, None);
    }

    #[test]
    fn the_note_is_kept_and_read_back_from_the_job_dir() {
        let dir = TempDir::new("format", "note");
        assert_eq!(read_note(&dir), None);
        keep_note(&dir, "yard: the format failed").unwrap();
        assert_eq!(read_note(&dir).as_deref(), Some("yard: the format failed"));
    }
}
