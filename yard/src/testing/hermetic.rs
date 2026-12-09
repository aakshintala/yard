//! What keeps a test from reading the host: its child processes, its temp
//! dirs and the `yard` binary it runs. The library's tests reach this through
//! `crate::testing`; an integration test includes the file itself:
//!
//! ```ignore
//! #[path = "../src/testing/hermetic.rs"]
//! mod hermetic;
//! ```
//!
//! A test starts a child with [`command`], never `Command::new`: the child
//! gets an empty environment and only what [`command`] sets, plus what the
//! test names. A test makes scratch paths with [`TempDir`] or [`temp_path`],
//! never under `std::env::temp_dir()`: those sit under one short root per
//! test process, so a Unix socket in them fits the 104 bytes macOS allows
//! whatever the host's `TMPDIR` is. `crate::testing`'s own tests fail on test
//! code that goes around these.
//!
//! This file is the one place test code reads the host's environment: to find
//! a tool a test names ([`path_with`]), to read a switch a host opts into
//! ([`opt_in`]) and to build the `yard` binary ([`yard_binary`]).

#![allow(dead_code)]

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// The `PATH` a child gets when the test names no tool: the system's own.
pub(crate) const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Every variable [`command`] sets. A child sees these and what its test
/// adds, nothing from the host.
pub(crate) const BASE_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "LC_ALL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_CONFIG_GLOBAL",
    "GIT_TERMINAL_PROMPT",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
];

/// A child process for a test: `program` with an empty environment but for
/// [`BASE_ENV`]. `PATH` is [`SYSTEM_PATH`], so a tool from elsewhere, such
/// as `node` or `cargo`, runs only when the test passes
/// `.env("PATH", path_with(&["node"]))`. `HOME` and `TMPDIR` are dirs under
/// this process's [`temp_root`]. git reads no system or global config, never
/// prompts, and commits as a fixed test identity. A test sets anything else
/// the child needs with `.env`, such as a token or a git setting.
pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", SYSTEM_PATH)
        .env("HOME", made(temp_root().join("home")))
        .env("TMPDIR", made(temp_root().join("tmp")))
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "yard test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "yard test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    command
}

/// [`SYSTEM_PATH`] after the dir of each of `tools` on the host's `PATH`.
/// Panics when a tool is not found there: a test that may run without it
/// checks [`find_tool`] first.
pub(crate) fn path_with(tools: &[&str]) -> OsString {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for tool in tools {
        let found = find_tool(tool).unwrap_or_else(|| panic!("{tool} is not on PATH"));
        let dir = found.parent().unwrap().to_path_buf();
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    let system = std::env::split_paths(SYSTEM_PATH);
    std::env::join_paths(dirs.into_iter().chain(system)).unwrap()
}

/// The host's `name`, for a test the host opts into or tunes, such as one that
/// needs a second user or replays one seed. The test runs, or is skipped with
/// a line saying so, whether `name` is set or not.
pub(crate) fn opt_in(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Where `tool` is on the host's `PATH`, if it is.
pub(crate) fn find_tool(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(tool))
        .find(|candidate| candidate.is_file())
}

/// This test process's own short scratch root, `/tmp/yard-<pid>`, private to
/// its user and removed as the process exits. `/tmp`, not the host's
/// `TMPDIR`: on macOS that is a path under `/var/folders` long enough to push
/// a socket past the 104-byte `sockaddr_un` limit.
pub(crate) fn temp_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        use std::os::unix::fs::DirBuilderExt;
        let pid = std::process::id();
        for attempt in 0u32.. {
            // A dir left by a crashed process of the same pid, maybe another
            // user's, is skipped, never reused.
            let name = match attempt {
                0 => format!("yard-{pid}"),
                n => format!("yard-{pid}-{n}"),
            };
            let root = Path::new("/tmp").join(name);
            match std::fs::DirBuilder::new().mode(0o700).create(&root) {
                Ok(()) => {
                    remove_at_exit(&root);
                    return root;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create {}: {e}", root.display()),
            }
        }
        unreachable!()
    })
}

/// A fresh path under [`temp_root`] for a test's file or dir, not yet made:
/// `<n>-<name>`, where the counter keeps two tests that pick the same name
/// apart. It goes with the root as the process exits; a test that wants it
/// gone sooner removes it, or holds a [`TempDir`] instead.
pub(crate) fn temp_path(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    // A long name would undo the short root.
    let name: String = name.chars().take(40).collect();
    temp_root().join(format!("{n}-{name}"))
}

fn made(dir: PathBuf) -> PathBuf {
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every path a guard made, or a test named, in this process, removed again
/// as the process exits: a thread a test left running can write into its dir
/// after the guard dropped, and the dir must not outlive the test binary
/// either.
static MADE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Remove `path`, a dir or a file, as the process exits, if it is still
/// there: for a test whose path a guard cannot hold, as when a helper hands
/// back only the path, or a file a store writes beside its database.
pub(crate) fn remove_at_exit(path: &Path) {
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if made.is_empty() {
        // SAFETY: `remove_made` is an `extern "C" fn()` that does not unwind.
        unsafe { libc::atexit(remove_made) };
    }
    made.push(path.to_path_buf());
}

extern "C" fn remove_made() {
    // Wait for the list rather than skip it: a holder only pushes one path,
    // and other threads still run while the process exits, so it lets go.
    let made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    // The newest first: the root, pushed first, goes last.
    for path in made.iter().rev() {
        remove(path);
    }
}

/// Remove `path`, a dir with all it holds or a file. A test that panicked
/// before it gave back a dir's write bit leaves a dir its own user cannot
/// empty: give every dir under `path` back its owner's bits, and try again.
pub(crate) fn remove(path: &Path) {
    if std::fs::symlink_metadata(path).is_err() {
        return;
    }
    if std::fs::remove_dir_all(path).is_ok() || std::fs::remove_file(path).is_ok() {
        return;
    }
    let_owner_in(path);
    let _ = std::fs::remove_dir_all(path);
}

/// Set rwx for the owner on `dir` and every dir under it, following no link.
fn let_owner_in(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode() | 0o700;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode));
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let_owner_in(&entry.path());
    }
}

/// A test's scratch directory under [`temp_root`], removed with all it holds
/// when the guard drops: when the test ends, whether it passed or panicked.
#[derive(Debug)]
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    /// A fresh, empty `<n>-<prefix>-<name>` under [`temp_root`].
    pub(crate) fn new(prefix: &str, name: &str) -> TempDir {
        let dir = temp_path(&format!("{prefix}-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for TempDir {
    fn as_ref(&self) -> &OsStr {
        self.0.as_os_str()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Names the built `yard` binary for a test process another test runs.
pub(crate) const YARD_TEST_BINARY: &str = "YARD_TEST_BINARY";

/// The `yard` binary, which runs the job supervisor. An integration test has
/// it from cargo. A plain `cargo test` also builds it beside the test
/// binary's `deps` dir, but `cargo test --lib` does not, so the first call in
/// a library test process builds it with the same profile and target dir,
/// which also keeps an old one from standing in. A test process run by
/// another test, whose cargo may not work, is handed the binary its parent
/// built in [`YARD_TEST_BINARY`] and builds nothing.
pub(crate) fn yard_binary() -> PathBuf {
    if let Some(built) = option_env!("CARGO_BIN_EXE_yard") {
        return PathBuf::from(built);
    }
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if let Some(built) = std::env::var_os(YARD_TEST_BINARY) {
                return PathBuf::from(built);
            }
            let exe = std::env::current_exe().unwrap();
            let profile_dir = exe.parent().unwrap().parent().unwrap();
            let yard = profile_dir.join("yard");
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            // The one child here that keeps the host's environment: cargo
            // needs its own toolchain and caches.
            let mut build = Command::new(cargo);
            build
                .args(["build", "--quiet", "--bin", "yard"])
                .current_dir(env!("CARGO_MANIFEST_DIR"));
            // `target/debug` is the dev profile; any other dir is named for
            // its profile. A `--target` build sits one level deeper, in
            // `<target dir>/<triple>/<profile>`, so the triple is passed on
            // and the target dir is the one holding the CACHEDIR.TAG.
            let profile = profile_dir.file_name().unwrap().to_str().unwrap();
            if profile != "debug" {
                build.args(["--profile", profile]);
            }
            let parent = profile_dir.parent().unwrap();
            if parent.join("CACHEDIR.TAG").exists() {
                build.arg("--target-dir").arg(parent);
            } else if let Some(root) = parent.parent().filter(|r| r.join("CACHEDIR.TAG").exists()) {
                build.arg("--target").arg(parent.file_name().unwrap());
                build.arg("--target-dir").arg(root);
            }
            let status = build.status().expect("run cargo to build the yard binary");
            assert!(
                status.success(),
                "building the yard binary failed: {status}"
            );
            assert!(yard.exists(), "{} is not built", yard.display());
            yard
        })
        .clone()
}
