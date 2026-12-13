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
            .find(|file| file.is_file()),
        _ => Some(cwd.join(named)),
    };
    let ours = |file: &Path| {
        [crate::testing::temp_root(), crate::testing::shared_root()]
            .iter()
            .any(|root| file.starts_with(root))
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
