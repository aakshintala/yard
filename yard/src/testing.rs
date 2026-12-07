//! Helpers the crate's own tests share.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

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

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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
}
