//! Helpers the crate's own tests share.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Every path a guard made, or a test named, in this process, removed again as the process
/// exits: a thread a test left running can write into its dir after the
/// guard dropped, and the dir must not outlive the test binary either.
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
    for path in made.iter() {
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

/// The `yard` binary, which runs the job supervisor, built current. Plain
/// `cargo test` builds it beside the test binary's `deps` dir, but a run that
/// builds the library's tests alone, as `cargo test --lib` does, leaves it
/// out or stale: so the first caller runs cargo, once per test process (a
/// no-op when the binary is current), and a test that starts it neither waits
/// on a job that never starts nor runs an old supervisor.
pub(crate) fn yard_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let exe = std::env::current_exe().unwrap();
            let yard = exe.parent().unwrap().parent().unwrap().join("yard");
            build_yard(&yard);
            yard
        })
        .clone()
}

/// Build the `yard` binary into the target dir that holds `yard`, as
/// `target/debug/yard` lies in `target`.
fn build_yard(yard: &Path) {
    build_yard_with(std::ffi::OsStr::new(env!("CARGO")), yard);
}

/// The cargo arguments that put `yard` at the path it is wanted at: the
/// target dir, the profile, and the target triple when `yard` lies under one.
/// With `build.target` set, cargo lays out `target/<triple>/debug`, and the
/// triple dir is the one below the target root, which alone holds
/// `CACHEDIR.TAG`; the build is then told the same triple, not left to apply
/// `build.target` on top of a dir that already holds it.
fn build_args(yard: &Path) -> Vec<std::ffi::OsString> {
    let profile_dir = yard.parent().unwrap();
    let mut target = profile_dir.parent().unwrap();
    let mut triple = None;
    if !target.join("CACHEDIR.TAG").exists()
        && let Some(root) = target.parent().filter(|r| r.join("CACHEDIR.TAG").exists())
    {
        triple = target.file_name().map(|t| t.to_os_string());
        target = root;
    }
    let mut args: Vec<std::ffi::OsString> = ["build", "--bin", "yard", "--manifest-path"]
        .into_iter()
        .map(Into::into)
        .collect();
    args.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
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

/// The build's command: cargo by the absolute path it had when this crate was
/// compiled, and an environment set here, not inherited. Other tests in the
/// process change `PATH` or put fake programs first, and the first test to
/// call `yard_binary()` runs this at whatever moment that is; so nothing a
/// test may have changed reaches the build. `PATH`, `RUSTC` and
/// `RUSTC_WRAPPER` are as cargo had them at compile time.
///
/// So are the variables cargo keeps in a build's fingerprint: a build that
/// differs in one rebuilds what it covers, and so does the next cargo run
/// with the outer value. `LIBSQLITE3_FLAGS` (CI sets it) rebuilds SQLite and
/// all above it; `CARGO_INCREMENTAL` (CI's cache sets it) rebuilds this crate.
fn build_command(cargo: &std::ffi::OsStr, yard: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(cargo);
    command.args(build_args(yard)).env_clear();
    let pinned: [(&str, Option<&str>); 9] = [
        ("PATH", option_env!("PATH")),
        ("HOME", option_env!("HOME")),
        ("CARGO_HOME", option_env!("CARGO_HOME")),
        ("RUSTUP_HOME", option_env!("RUSTUP_HOME")),
        ("RUSTUP_TOOLCHAIN", option_env!("RUSTUP_TOOLCHAIN")),
        ("RUSTC", option_env!("RUSTC")),
        ("RUSTC_WRAPPER", option_env!("RUSTC_WRAPPER")),
        ("LIBSQLITE3_FLAGS", option_env!("LIBSQLITE3_FLAGS")),
        ("CARGO_INCREMENTAL", option_env!("CARGO_INCREMENTAL")),
    ];
    for (name, value) in pinned {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    command
}

fn build_yard_with(cargo: &std::ffi::OsStr, yard: &Path) {
    let out = build_command(cargo, yard).output().expect("cargo runs");
    assert!(
        out.status.success() && yard.exists(),
        "building {} failed: {}",
        yard.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A test's scratch directory under the temp dir, removed with all it holds
/// when the guard drops: when the test ends, whether it passed or panicked.
#[derive(Debug)]
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    /// A fresh, empty `yard-<prefix>-<pid>-<n>-<name>` under the temp dir.
    /// The counter keeps two guards with the same name apart.
    pub(crate) fn new(prefix: &str, name: &str) -> TempDir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("yard-{prefix}-{}-{n}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        remove_at_exit(&dir);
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

impl AsRef<std::ffi::OsStr> for TempDir {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.0.as_os_str()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

mod tests {
    use super::*;

    /// The build runs cargo by an absolute path with a cleared environment
    /// that only holds what was fixed at compile time, so a test that changes
    /// `PATH` or `RUSTC` in the process cannot reach it.
    #[test]
    fn the_build_does_not_inherit_the_test_processs_environment() {
        let cargo = std::ffi::OsStr::new(env!("CARGO"));
        let command = build_command(cargo, Path::new("/t/target/debug/yard"));
        assert!(Path::new(command.get_program()).is_absolute());
        let allowed = [
            "PATH",
            "HOME",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "RUSTUP_TOOLCHAIN",
            "RUSTC",
            "RUSTC_WRAPPER",
            "LIBSQLITE3_FLAGS",
            "CARGO_INCREMENTAL",
        ];
        for (name, value) in command.get_envs() {
            let name = name.to_str().unwrap();
            assert!(allowed.contains(&name), "{name} is set");
            assert!(value.is_some(), "{name} is removed, not pinned");
        }
        if let Some(path) = option_env!("PATH") {
            let set = command.get_envs().find(|(n, _)| *n == "PATH");
            assert_eq!(set.and_then(|(_, v)| v), Some(std::ffi::OsStr::new(path)));
        }
    }

    /// The build gets the SQLite flags and incremental setting this crate
    /// was compiled with: with either changed, cargo rebuilds what it covers,
    /// and the next cargo run, with the old value, rebuilds it back.
    #[test]
    fn the_build_keeps_the_settings_cargo_rebuilds_for() {
        let cargo = std::ffi::OsStr::new(env!("CARGO"));
        let command = build_command(cargo, Path::new("/t/target/debug/yard"));
        let get = |name: &str| {
            command
                .get_envs()
                .find(|(n, _)| *n == name)
                .and_then(|(_, v)| v)
        };
        let compiled = [
            ("LIBSQLITE3_FLAGS", option_env!("LIBSQLITE3_FLAGS")),
            ("CARGO_INCREMENTAL", option_env!("CARGO_INCREMENTAL")),
        ];
        for (name, value) in compiled {
            assert_eq!(get(name), value.map(std::ffi::OsStr::new), "{name}");
        }
    }

    /// The guard's dir is gone once the guard drops, and also when the test
    /// holding it panics.
    #[test]
    fn the_dir_goes_when_the_guard_drops_even_on_panic() {
        let dir = TempDir::new("temp-guard", "drop");
        std::fs::write(dir.join("file"), "x").unwrap();
        let path = dir.to_path_buf();
        assert!(path.is_dir());
        drop(dir);
        assert!(!path.exists());

        let path = std::thread::spawn(|| {
            let dir = TempDir::new("temp-guard", "panic");
            let path = dir.to_path_buf();
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = dir;
                panic!("the test fails");
            }));
            path
        })
        .join()
        .unwrap();
        assert!(!path.exists());
    }

    /// A test that panics with a dir it made read-only still leaves nothing:
    /// the guard gives the dir back its write bit before removing it.
    #[test]
    fn a_dir_left_read_only_by_a_panic_is_still_removed() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::thread::spawn(|| {
            let dir = TempDir::new("temp-guard", "read-only");
            let path = dir.to_path_buf();
            let inner = dir.join("inner");
            std::fs::create_dir_all(inner.join("deep")).unwrap();
            std::fs::write(inner.join("deep/file"), "x").unwrap();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = dir;
                for locked in [inner.join("deep"), inner.clone()] {
                    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o575))
                        .unwrap();
                }
                panic!("the test fails before it restores the modes");
            }));
            path
        })
        .join()
        .unwrap();
        assert!(!path.exists());
    }

    /// Lay out a target root, optionally with a triple dir, and a fake cargo
    /// that makes the `yard` the arguments ask for; the absent-binary branch
    /// then yields a supervisor that runs, whatever the layout.
    fn fallback_makes_a_runnable_yard(triple: Option<&str>) {
        use std::os::unix::fs::PermissionsExt;
        let root = TempDir::new("yard-bin", "fallback");
        std::fs::write(root.join("CACHEDIR.TAG"), "").unwrap();
        let mut profile = root.to_path_buf();
        if let Some(t) = triple {
            profile.push(t);
        }
        profile.push("debug");
        std::fs::create_dir_all(profile.join("deps")).unwrap();
        let yard = profile.join("yard");
        assert!(!yard.exists());
        // Places the stub where cargo would: <target-dir>[/<triple>]/debug/yard.
        let cargo = root.join("cargo");
        std::fs::write(
            &cargo,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in\n\
             --target-dir) d=$2; shift;; --target) t=/$2; shift;; esac; shift; done\n\
             mkdir -p \"$d$t/debug\" && printf '#!/bin/sh\\nexit 0\\n' > \"$d$t/debug/yard\" \
             && chmod +x \"$d$t/debug/yard\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        build_yard_with(cargo.as_os_str(), &yard);
        assert!(
            std::process::Command::new(&yard)
                .status()
                .unwrap()
                .success()
        );
    }

    /// A `yard` that exists but is stale is built again, not reused.
    #[test]
    fn an_existing_stale_yard_binary_is_rebuilt() {
        let root = TempDir::new("yard-bin", "stale");
        std::fs::write(root.join("CACHEDIR.TAG"), "").unwrap();
        let profile = root.join("debug");
        std::fs::create_dir_all(&profile).unwrap();
        let yard = profile.join("yard");
        std::fs::write(&yard, "stale").unwrap();
        let cargo = root.join("cargo");
        std::fs::write(
            &cargo,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in --target-dir) d=$2; shift;; esac; shift; done\n\
             printf fresh > \"$d/debug/yard\"\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cargo, std::fs::Permissions::from_mode(0o755)).unwrap();
        build_yard_with(cargo.as_os_str(), &yard);
        assert_eq!(std::fs::read_to_string(&yard).unwrap(), "fresh");
    }

    #[test]
    fn a_missing_yard_binary_is_built_where_it_is_wanted() {
        fallback_makes_a_runnable_yard(None);
    }

    #[test]
    fn a_missing_yard_binary_is_built_under_the_build_target_triple() {
        fallback_makes_a_runnable_yard(Some("x86_64-unknown-linux-gnu"));
    }
}

/// The one wait every test shares; see the file.
#[path = "test_wait.rs"]
pub(crate) mod wait;
