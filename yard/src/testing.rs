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

/// The `yard` binary, which runs the job supervisor, built if it is not
/// there. Plain `cargo test` builds it beside the test binary's `deps` dir,
/// but a run that builds the library's tests alone, as `cargo test --lib`
/// does, leaves it out: then the first caller builds it with cargo, once per
/// test process, so a test that starts it does not wait on a job that never
/// starts.
pub(crate) fn yard_binary() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let exe = std::env::current_exe().unwrap();
            let yard = exe.parent().unwrap().parent().unwrap().join("yard");
            if !yard.exists() {
                build_yard(&yard);
            }
            yard
        })
        .clone()
}

/// Build the `yard` binary into the target dir that holds `yard`, as
/// `target/debug/yard` lies in `target`.
fn build_yard(yard: &Path) {
    let profile_dir = yard.parent().unwrap();
    let target = profile_dir.parent().unwrap();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = std::process::Command::new(cargo);
    build
        .args(["build", "--bin", "yard", "--manifest-path"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .arg("--target-dir")
        .arg(target);
    // `debug` is the dev profile's dir; any other is named for its profile.
    match profile_dir.file_name().and_then(|name| name.to_str()) {
        Some("debug") | None => {}
        Some(profile) => {
            build.args(["--profile", profile]);
        }
    }
    let out = build.output().expect("cargo runs");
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
}
