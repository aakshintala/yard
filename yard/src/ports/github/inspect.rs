//! Questions about a repo as its code host holds it, served or not.
//! Edit this module when what `yard repo look` asks the host changes.

use super::PortError;
use crate::values::tokens::App;

/// Whether an App is installed on a repo.
pub(crate) struct AppInstall {
    pub installed: bool,
    /// Where to install it, when it is not.
    pub install_url: Option<String>,
}

pub(crate) struct RepoFacts {
    pub default_branch: String,
    pub private: bool,
    pub archived: bool,
}

/// The files of the default branch. An empty repo has none.
#[derive(Default)]
pub(crate) struct RepoFiles {
    pub paths: Vec<String>,
    /// The paths that define the host's CI workflows.
    pub workflows: Vec<String>,
    /// The host cut its own listing short.
    pub truncated: bool,
}

/// One file of a branch, or why it is not given as text.
pub(crate) enum FileRead {
    Text(String),
    /// The branch holds nothing at the path.
    Absent,
    /// A directory, a link or a submodule.
    NotAFile,
    TooLarge,
    Binary,
}

/// Every call only reads. A repo is named `owner/name`.
pub(crate) trait RepoInspect {
    fn app_install(&self, app: App, repo: &str) -> Result<AppInstall, PortError>;
    fn repo_facts(&self, repo: &str) -> Result<RepoFacts, PortError>;
    fn repo_files(&self, repo: &str) -> Result<RepoFiles, PortError>;
    /// Each check name on the last 20 commits of the default branch and the
    /// heads of the last 20 pull requests, with how many of those commits
    /// had it.
    fn check_names(&self, repo: &str) -> Result<Vec<(String, usize)>, PortError>;
    /// The file at `path` on `branch`, as text when it is no more than
    /// `max_bytes`. `path` has no empty, `.` or `..` segment.
    fn file_text(
        &self,
        repo: &str,
        branch: &str,
        path: &str,
        max_bytes: u64,
    ) -> Result<FileRead, PortError>;
}
