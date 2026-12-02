use super::{GitHub, OpenPr, PrSnapshot, ReviewStatus};
use crate::ports::PortError;
use crate::types::{CommitSha, PrNumber};

/// The real GitHub adapter. Not written yet: every call says so.
pub struct LiveGitHub;

fn not_implemented<T>(operation: &'static str) -> Result<T, PortError> {
    Err(PortError::NotImplemented {
        port: "github",
        operation,
    })
}

impl GitHub for LiveGitHub {
    fn open_pr(&self, _request: &OpenPr) -> Result<PrNumber, PortError> {
        not_implemented("open_pr")
    }

    fn fetch_pr(&self, _repo: &str, _pr: PrNumber) -> Result<PrSnapshot, PortError> {
        not_implemented("fetch_pr")
    }

    fn post_status(
        &self,
        _repo: &str,
        _commit: &CommitSha,
        _status: ReviewStatus,
    ) -> Result<(), PortError> {
        not_implemented("post_status")
    }

    fn merge(&self, _repo: &str, _pr: PrNumber, _head: &CommitSha) -> Result<CommitSha, PortError> {
        not_implemented("merge")
    }
}
