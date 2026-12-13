//! Tests: what keeps a test's live check off the machine's sccache server.

use std::ffi::OsString;
use std::path::Path;

use super::failed;
use crate::ports::PortError;

/// Tests: refuse a check whose sccache `wrapper` is the machine's own, one
/// that resolves outside this test process's temp roots. A bare name
/// resolves on the check's `path`, any other against `cwd`; a bare name found
/// nowhere starts nothing, so it is let through. Every test that runs a check
/// puts [`super::no_rustc_wrapper`] at the root of its temp dir, and a test that
/// starts a server on purpose names a stub of its own in it; a check that
/// reaches the machine's wrapper anyway would start the shared server with a
/// `TMPDIR` the test deletes, breaking every later build on the machine.
/// Refused, it fails to start with an error naming the wrapper.
pub(super) fn refuse(wrapper: &str, cwd: &Path, path: Option<&OsString>) -> Result<(), PortError> {
    let named = Path::new(wrapper);
    let resolved = match named.components().count() {
        1 if !named.has_root() => path
            .into_iter()
            .flat_map(std::env::split_paths)
            .map(|dir| dir.join(named))
            .find(|file| runs(file)),
        _ => Some(cwd.join(named)),
    };
    // Symlinks and `..` resolved on both sides, so a path that reads as under
    // a test root but leads out of it is the machine's.
    let real = |file: &Path| std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let roots: Vec<_> = [crate::testing::temp_root(), crate::testing::shared_root()]
        .iter()
        .map(|root| real(root))
        .collect();
    let ours = |file: &Path| {
        let file = real(file);
        roots.iter().any(|root| file.starts_with(root))
    };
    match resolved {
        Some(file) if !ours(&file) => Err(failed(format!(
            "a test's check would start the machine's sccache server through {}: \
             put no_rustc_wrapper at the root of the test's temp dir",
            file.display()
        ))),
        _ => Ok(()),
    }
}

/// Whether the shell would run `file` as a command: a regular file with an
/// execute bit, as its PATH lookup skips any other.
fn runs(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}
