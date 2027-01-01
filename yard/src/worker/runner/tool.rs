//! Whether a harness's program is there and signed in, as the user this
//! process runs as: a role's runner answers `yard doctor` with it, and the
//! doctor runs it itself for a role with no runner. Edited for what that
//! probe looks at.

use std::fs::File;
use std::io::{Read, Seek};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::role::{SIGN_IN_NAME, SignIn};
use crate::worker::protocol::ToolReport;

/// How long `--version` may take.
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a login status command may take.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Whether `program` is found on `path` (itself when it has a `/`), its
/// version, and whether `harness`'s own status command says it is signed in. It starts no
/// model, and nothing the command prints is read. `signed_in` is `None` when
/// the tool has no way to ask, or the command did not finish. With `models`,
/// this user's Fiber home is checked for a role that runs on them. `sign_in`
/// is the token Claude Code's sessions here are given, if any.
pub(crate) fn probe(
    harness: &str,
    program: &str,
    path: &str,
    models: &[String],
    sign_in: Option<&SignIn>,
) -> ToolReport {
    let sign_in = sign_in.filter(|_| harness == "claude");
    let Some(file) = find(program, path) else {
        return ToolReport {
            found: false,
            signed_in: None,
            login_unread: false,
            version: None,
            home: None,
            sign_in_made: None,
        };
    };
    let asks = harness::Driver::named(harness).and_then(harness::Driver::login_status_args);
    let signed_in = asks.and_then(|args| succeeds(&file, args, path, sign_in));
    ToolReport {
        found: true,
        signed_in,
        login_unread: asks.is_some() && signed_in.is_none(),
        version: version(harness, &file, path),
        home: (!models.is_empty()).then(|| fiber_home(models)),
        sign_in_made: sign_in.and_then(|sign_in| sign_in.made.clone()),
    }
}

fn fiber_home(models: &[String]) -> Result<(), String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or("this user has no HOME")?;
    (models.iter()).try_for_each(|model| harness::fiber::check_role_home(&home, model))
}

pub(super) fn find(program: &str, path: &str) -> Option<PathBuf> {
    let runs = |file: &Path| {
        let Ok(c_path) = std::ffi::CString::new(file.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: `c_path` is a NUL-terminated string that outlives the call.
        let allowed = unsafe { libc::access(c_path.as_ptr(), libc::X_OK) } == 0;
        allowed && file.is_file()
    };
    if program.contains('/') {
        return Some(PathBuf::from(program)).filter(|file| runs(file));
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(program))
        .find(|file| runs(file))
}

fn succeeds(program: &Path, args: &[&str], path: &str, sign_in: Option<&SignIn>) -> Option<bool> {
    let mut command = Command::new(program);
    command.args(args).env("PATH", path).stdout(Stdio::null());
    command.envs(sign_in.map(|sign_in| (SIGN_IN_NAME, &sign_in.token)));
    run(command, LOGIN_TIMEOUT).map(|status| status.success())
}

/// The first line `program --version` prints, as the activation check reads
/// it. It writes to a file with no name, so what it starts cannot keep a
/// pipe open.
pub(super) fn version(harness: &str, program: &Path, path: &str) -> Option<String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("yard-version-{}-{next}", std::process::id());
    let file = std::env::temp_dir().join(name);
    let mut out = File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&file)
        .ok()?;
    std::fs::remove_file(&file).ok()?;
    let mut command = Command::new(program);
    if let Some(driver) = harness::Driver::named(harness) {
        harness::env::clean(driver, &mut command);
        if driver == harness::Driver::Grok {
            command.arg("--no-auto-update");
        }
    }
    command
        .arg("--version")
        .env("PATH", path)
        .stdout(out.try_clone().ok()?);
    if !run(command, VERSION_TIMEOUT)?.success() {
        return None;
    }
    let mut said = String::new();
    out.rewind().ok()?;
    out.read_to_string(&mut said).ok()?;
    let line = said.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// The status `command` ends with, or `None` when it did not start or had to
/// be killed.
fn run(mut command: Command, limit: Duration) -> Option<ExitStatus> {
    let mut child = command
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        // Its own process group, so a timeout reaches what it started.
        .process_group(0)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                // SAFETY: kill on our own child's process group.
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::net::UnixListener;

    /// The probe reads this process's HOME, so it is asked in a child:
    /// changing the environment here would race other tests.
    #[test]
    fn the_probe_checks_the_fiber_home_for_every_model() {
        // hermetic: this marker is set for the child launched just below.
        if std::env::var_os("YARD_TEST_PROBE_HOME").is_some() {
            let said = |models: &[&str]| {
                let models: Vec<String> = models.iter().map(|m| m.to_string()).collect();
                probe("fiber", "true", "/usr/bin:/bin", &models, None).home
            };
            assert_eq!(said(&[]), None);
            let served = ["fiber/opencode-go/m", "fiber/opencode-go/n"];
            assert_eq!(said(&served), Some(Ok(())));
            let second = said(&["fiber/opencode-go/m", "fiber/codex/m"]);
            let error = second.unwrap().unwrap_err();
            assert!(error.contains("extensions/opencode"), "{error}");
            return;
        }
        // A short path, for the socket's sake.
        let home = PathBuf::from(format!("/tmp/yp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let extension = home.join(".fiber/extensions/opencode");
        fs::create_dir_all(extension.join("providers")).unwrap();
        fs::write(
            extension.join("extension.json"),
            r#"{"name":"github.com/aakshintala/fiber/providers/opencode",
                "providers":{"opencode-go":[]}}"#,
        )
        .unwrap();
        fs::create_dir_all(home.join(".fiber/credentials/opencode-go")).unwrap();
        fs::write(home.join(".fiber/credentials/opencode-go/label"), "").unwrap();
        fs::create_dir_all(home.join(".fiber/run")).unwrap();
        let _hub = UnixListener::bind(home.join(".fiber/run/hub")).unwrap();
        let result = crate::testing::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "worker::runner::tool::tests::the_probe_checks_the_fiber_home_for_every_model",
            ])
            .env("YARD_TEST_PROBE_HOME", "1")
            .env("HOME", &home)
            .output()
            .unwrap();
        let _ = fs::remove_dir_all(&home);
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success(), "{out}");
        assert!(out.contains("1 passed"), "{out}");
    }
}
