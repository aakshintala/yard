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
//! whatever the host's `TMPDIR` is. `scripts/hermetic.sh` fails on test code
//! that goes around these, and its header has the rule; the lane check, PR
//! CI and `crate::testing`'s own tests run it.
//!
//! This file is the one place test code reads the host's environment: to find
//! a tool a test names ([`path_with`]), to read a switch a host opts into
//! ([`opt_in`]) and to build the `yard` binary ([`yard_binary`]).

#![allow(dead_code)]

#[path = "build_env_allow.rs"]
mod build_env_allow;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// The `PATH` a child gets when the test names no tool: the system's own.
pub const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Every variable [`command`] sets. A child sees these and what its test
/// adds, nothing from the host.
pub const BASE_ENV: &[&str] = &[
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
/// `.env("PATH", path_with(&["node"]))`. `HOME` is a new, empty dir of this
/// child alone under [`temp_root`]: what one child writes there, no other
/// child, in this test or another, sees. `TMPDIR` is [`child_tmp`], one dir
/// every child of this test process shares: on macOS `/usr/bin/git` is the
/// `xcrun` shim, which takes about 59 ms a call with a new `TMPDIR` and about
/// 12 ms with one it has seen. Nothing a test relies on is written there; a
/// test whose child needs a private temp dir makes its own [`TempDir`] and
/// passes it with `.env("TMPDIR", &dir)`. git reads no system or global
/// config, never prompts, and commits as a fixed test identity. A test sets
/// anything else the child needs with `.env`, such as a token or a git
/// setting.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", SYSTEM_PATH)
        .env("HOME", made(temp_path("child-home")))
        .env("TMPDIR", child_tmp())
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

/// git's own binary, for a test that runs git itself: `git` in the dir
/// `git --exec-path` names, found once per process, or plain `git` when
/// none is there. On macOS `/usr/bin/git` is the `xcrun` shim, which finds
/// the toolchain again on every call; the binary it runs does not.
pub fn git() -> &'static Path {
    static GIT: OnceLock<PathBuf> = OnceLock::new();
    GIT.get_or_init(|| {
        let output = command("git").arg("--exec-path").output();
        let dir = output
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());
        dir.map(|dir| Path::new(&dir).join("git"))
            .filter(|git| git.is_file())
            .unwrap_or_else(|| PathBuf::from("git"))
    })
}

/// The `TMPDIR` every [`command`] child of this test process shares, made
/// once under [`temp_root`] and removed with it.
pub fn child_tmp() -> &'static Path {
    static TMP: OnceLock<PathBuf> = OnceLock::new();
    TMP.get_or_init(|| made(temp_path("child-tmp")))
}

/// [`SYSTEM_PATH`] after the dir of each of `tools` on the host's `PATH`.
/// Panics when a tool is not found there: a test that may run without it
/// checks [`find_tool`] first.
pub fn path_with(tools: &[&str]) -> OsString {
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
pub fn opt_in(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Where `tool` is on the host's `PATH`, if it is.
pub fn find_tool(tool: &str) -> Option<PathBuf> {
    find_in(&std::env::var_os("PATH")?, tool)
}

/// The first file named `tool` that can run, in the dirs of `path`: as a shell
/// finds it, a file without an execute bit does not count.
pub fn find_in(path: &OsStr, tool: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .map(|dir| dir.join(tool))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

/// This test process's own short scratch root, `/tmp/yard-<pid>`, private to
/// its user and removed as the process exits. `/tmp`, not the host's
/// `TMPDIR`: on macOS that is a path under `/var/folders` long enough to push
/// a socket past the 104-byte `sockaddr_un` limit.
pub fn temp_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| make_root("yard", 0o700))
}

/// The root for a test that runs a second user's process in its fixtures,
/// `/tmp/yard-share-<pid>`: another user can pass through it to a dir a test
/// made there and opened up, but cannot list it. Every other test's fixtures
/// are under [`temp_root`], which only this process's user can enter.
pub fn shared_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| make_root("yard-share", 0o711))
}

/// `/tmp/<prefix>-<pid>` with `mode`, removed as the process exits.
fn make_root(prefix: &str, mode: u32) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let pid = std::process::id();
    for attempt in 0u32.. {
        // A dir left by a crashed process of the same pid, maybe another
        // user's, is skipped, never reused.
        let name = match attempt {
            0 => format!("{prefix}-{pid}"),
            n => format!("{prefix}-{pid}-{n}"),
        };
        let root = Path::new("/tmp").join(name);
        match std::fs::DirBuilder::new().mode(mode).create(&root) {
            Ok(()) => {
                // `mkdir` applies the umask to `mode`.
                set_mode(&root, mode);
                remove_at_exit(&root);
                return root;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create {}: {e}", root.display()),
        }
    }
    unreachable!()
}

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A fresh path under [`temp_root`] for a test's file or dir, not yet made:
/// `<n>-<name>`, where the counter keeps two tests that pick the same name
/// apart. It goes with the root as the process exits; a test that wants it
/// gone sooner removes it, or holds a [`TempDir`] instead.
pub fn temp_path(name: &str) -> PathBuf {
    unique_path(temp_root(), name)
}

/// Write a cargo config with an empty rustc wrapper into `root`. Every cargo
/// config search from a directory under `root` stops there, so no job a test
/// runs there finds the machine's sccache and starts the shared server under
/// a `TMPDIR` the test deletes.
pub fn no_rustc_wrapper(root: &Path) {
    std::fs::create_dir_all(root.join(".cargo")).unwrap();
    std::fs::write(
        root.join(".cargo/config.toml"),
        "[build]\nrustc-wrapper = \"\"\n",
    )
    .unwrap();
}

/// [`temp_path`] under [`shared_root`], for the fixtures of a test that runs
/// another user's process in them.
pub fn shared_path(name: &str) -> PathBuf {
    unique_path(shared_root(), name)
}

fn unique_path(root: &Path, name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    // A long name would undo the short root.
    let name: String = name.chars().take(40).collect();
    root.join(format!("{n}-{name}"))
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
pub fn remove_at_exit(path: &Path) {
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
pub fn remove(path: &Path) {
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
pub struct TempDir(PathBuf);

impl TempDir {
    /// A fresh, empty `<n>-<prefix>-<name>` under [`temp_root`].
    pub fn new(prefix: &str, name: &str) -> TempDir {
        TempDir::at(temp_path(&format!("{prefix}-{name}")))
    }

    /// As [`TempDir::new`], under [`shared_root`].
    pub fn shared(prefix: &str, name: &str) -> TempDir {
        TempDir::at(shared_path(&format!("{prefix}-{name}")))
    }

    fn at(dir: PathBuf) -> TempDir {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> &Path {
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
pub const YARD_TEST_BINARY: &str = "YARD_TEST_BINARY";

/// Set by a host whose test run has already built `yard` beside the test
/// binaries, as `cargo nextest run` and `cargo test` do for the integration
/// tests: a library test then runs that binary and builds nothing. Under
/// cargo-nextest every test is its own process, so without it each test that
/// needs the binary would start its own cargo build. CI sets it; a host that
/// sets it without that build runs whatever binary is there.
pub const YARD_TEST_BINARY_BUILT: &str = "YARD_TEST_BINARY_BUILT";

/// What a test sets [`YARD_TEST_BINARY`] to for a child test process: the
/// binary, with this process's id before it. The child trusts the value only
/// when that id is its parent's, so a host that sets the variable itself, with
/// a stale path or none, never stands in for the build.
pub fn handed(binary: impl AsRef<Path>) -> OsString {
    let mut value = OsString::from(format!("{}:", std::process::id()));
    value.push(binary.as_ref());
    value
}

/// The binary a parent test process [`handed`] to this one, if it did.
fn handed_to_me() -> Option<PathBuf> {
    // SAFETY: getppid takes no arguments and cannot fail.
    let parent = unsafe { libc::getppid() } as u32;
    handed_by(&std::env::var_os(YARD_TEST_BINARY)?, parent)
}

/// The binary in `value` when it was [`handed`] by process `parent`.
pub fn handed_by(value: &OsStr, parent: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = value.as_bytes();
    let colon = bytes.iter().position(|&b| b == b':')?;
    (bytes[..colon] == *parent.to_string().as_bytes())
        .then(|| PathBuf::from(OsStr::from_bytes(&bytes[colon + 1..])))
}

/// Cargo's binary path captured in the crate that includes this source.
pub fn compiled_yard_binary() -> Option<&'static str> {
    option_env!("CARGO_BIN_EXE_yard")
}

/// The `yard` binary, which runs the job supervisor. An integration test has
/// it from cargo. A plain `cargo test` also builds it beside the test
/// binary's `deps` dir, but `cargo test --lib` does not, so the first call in
/// a library test process builds it with the same profile and target dir,
/// which also keeps an old one from standing in. A test process run by
/// another test, whose cargo may not work, is handed the binary its parent
/// built, through [`handed`], and builds nothing.
/// A host that set [`YARD_TEST_BINARY_BUILT`] has built it already, and
/// nothing is built either.
pub fn yard_binary() -> PathBuf {
    if let Some(built) = compiled_yard_binary() {
        return PathBuf::from(built);
    }
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            if let Some(built) = handed_to_me() {
                return built;
            }
            let exe = std::env::current_exe().unwrap();
            let yard = exe.parent().unwrap().parent().unwrap().join("yard");
            if opt_in(YARD_TEST_BINARY_BUILT).is_none() {
                build_yard(&yard);
            }
            yard
        })
        .clone()
}

/// Build the `yard` binary into the target dir that holds `yard`, as
/// `target/debug/yard` lies in `target`. Cargo runs on every first call in a
/// process (a no-op when the binary is current), so a stale one never stands
/// in.
fn build_yard(yard: &Path) {
    build_yard_with(OsStr::new(env!("CARGO")), yard);
}

/// The cargo arguments that put `yard` at the path it is wanted at: the
/// target dir, the profile, and the target triple when `yard` lies under one.
/// With `build.target` set, cargo lays out `target/<triple>/debug`, and the
/// triple dir is the one below the target root, which alone holds
/// `CACHEDIR.TAG`; the build is then told the same triple, not left to apply
/// `build.target` on top of a dir that already holds it.
pub fn build_args(yard: &Path) -> Vec<OsString> {
    let profile_dir = yard.parent().unwrap();
    let mut target = profile_dir.parent().unwrap();
    let mut triple = None;
    if !target.join("CACHEDIR.TAG").exists()
        && let Some(root) = target.parent().filter(|r| r.join("CACHEDIR.TAG").exists())
    {
        triple = target.file_name().map(|t| t.to_os_string());
        target = root;
    }
    let mut args: Vec<OsString> = ["build", "--bin", "yard", "--manifest-path"]
        .into_iter()
        .map(Into::into)
        .collect();
    args.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|dir| dir.join("src/bin/yardd.rs").is_file())
            .expect("yard workspace containing the shared test helper")
            .join("Cargo.toml")
            .into(),
    );
    args.push("--target-dir".into());
    args.push(target.into());
    if let Some(triple) = triple {
        args.push("--target".into());
        args.push(triple);
    }
    // `debug` is the dev profile's dir; any other is named for its profile.
    match profile_dir.file_name().and_then(|name| name.to_str()) {
        Some("debug") | None => {}
        Some(profile) => {
            args.push("--profile".into());
            args.push(profile.into());
        }
    }
    args
}

/// The names the build is pinned to, as cargo had them when this crate was
/// compiled. Other tests in the process put fake programs first on `PATH`,
/// and the first test to call `yard_binary()` runs the build at whatever
/// moment that is. A name cargo did not have then is left out, not read from
/// the host now.
///
/// That includes the variables cargo keeps in a build's fingerprint: a build
/// that differs in one rebuilds what it covers, and so does the next cargo run
/// with the outer value. `LIBSQLITE3_FLAGS` (`.cargo/config.toml` sets it)
/// rebuilds SQLite and all above it; `CARGO_INCREMENTAL` (CI's cache sets it)
/// rebuilds this crate.
pub fn pinned() -> [(&'static str, Option<&'static str>); 9] {
    [
        ("PATH", option_env!("PATH")),
        ("HOME", option_env!("HOME")),
        ("CARGO_HOME", option_env!("CARGO_HOME")),
        ("RUSTUP_HOME", option_env!("RUSTUP_HOME")),
        ("RUSTUP_TOOLCHAIN", option_env!("RUSTUP_TOOLCHAIN")),
        ("RUSTC", option_env!("RUSTC")),
        ("RUSTC_WRAPPER", option_env!("RUSTC_WRAPPER")),
        ("LIBSQLITE3_FLAGS", option_env!("LIBSQLITE3_FLAGS")),
        ("CARGO_INCREMENTAL", option_env!("CARGO_INCREMENTAL")),
    ]
}

/// Whether the build may take `name` from the host, by the rule in
/// `build_env_allow.rs`; a pinned name comes from [`pinned`] alone.
pub fn build_env_allows(name: &str) -> bool {
    !pinned().iter().any(|(pin, _)| *pin == name) && build_env_allow::passes(name)
}

/// The raw build-script capture in the crate that includes this source.
pub fn compiled_build_env() -> Option<&'static str> {
    option_env!("YARD_BUILD_ENV")
}

/// The host's variables [`build_env_allows`] as they were when `cargo test`
/// compiled this crate (the build script took them), never as they are now:
/// like the pins, they cannot change under a test that sets one in-process.
pub fn compiled_host() -> Vec<(OsString, OsString)> {
    compiled_build_env()
        .unwrap_or("")
        .split('\x1f')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.into(), value.into()))
        .collect()
}

/// The environment the build gets from `host`, the variables the host had:
/// the compile-time pins, then each host variable [`build_env_allows`].
/// Nothing else: a token or `TMPDIR` of the host never reaches cargo or a
/// build script it runs.
pub fn build_env(
    host: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = pinned()
        .into_iter()
        .filter_map(|(name, value)| Some((name.into(), value?.into())))
        .collect();
    env.extend(
        host.into_iter()
            .filter(|(name, _)| name.to_str().is_some_and(build_env_allows)),
    );
    env
}

/// The build's command: cargo by the absolute path it had when this crate was
/// compiled, in an environment cleared but for [`build_env`] of
/// [`compiled_host`], so the settings the host gave cargo when it built the
/// tests (a linker for a target, flags, a target dir) reach the build as they
/// reached them, and nothing else of the host's does, nor a value changed since. This
/// is the one child here that does not start from [`command`]: cargo needs
/// its own toolchain, caches and settings.
pub fn build_command(cargo: &OsStr, yard: &Path) -> Command {
    let mut command = Command::new(cargo);
    command.args(build_args(yard)).env_clear();
    command.envs(build_env(compiled_host()));
    command
}

/// `program` from the toolchain, such as `rustc`, in the environment
/// [`build_command`] gives cargo: the pinned `PATH`, `HOME` and rustup
/// settings, and nothing else of the host's. For a test that compiles a file
/// itself, as one compiling `build.rs` does.
pub fn toolchain_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    command.envs(build_env(compiled_host()));
    command
}

pub fn build_yard_with(cargo: &OsStr, yard: &Path) {
    let out = build_command(cargo, yard).output().expect("cargo runs");
    assert!(
        out.status.success() && yard.exists(),
        "building {} failed: {}",
        yard.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}
