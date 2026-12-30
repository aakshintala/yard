//! Store-fixture scratch helpers explicitly opt this test process in.
//! The shared raw helpers remain usable without changing store behavior.

pub use super::hermetic_core::*;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// A fixture directory, opting this process into store test behavior.
#[derive(Debug)]
pub struct TempDir(super::hermetic_core::TempDir);

impl TempDir {
    pub fn new(prefix: &str, name: &str) -> Self {
        super::super::test_runtime::enable();
        Self(super::hermetic_core::TempDir::new(prefix, name))
    }

    pub fn shared(prefix: &str, name: &str) -> Self {
        super::super::test_runtime::enable();
        Self(super::hermetic_core::TempDir::shared(prefix, name))
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }
}

impl std::ops::Deref for TempDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.path()
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        self.path()
    }
}

impl AsRef<OsStr> for TempDir {
    fn as_ref(&self) -> &OsStr {
        self.path().as_os_str()
    }
}

pub fn temp_path(name: &str) -> PathBuf {
    super::super::test_runtime::enable();
    super::hermetic_core::temp_path(name)
}

pub fn shared_path(name: &str) -> PathBuf {
    super::super::test_runtime::enable();
    super::hermetic_core::shared_path(name)
}
