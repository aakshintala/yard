//! The traits the conductor and the store reach the outside world through.
//!
//! Each port is a directory: the trait and its value types in `mod.rs`, a fake
//! for tests in `fake.rs`, and the real adapter in `live.rs`. The real adapters
//! for GitHub and git are not written yet and return
//! [`PortError::NotImplemented`].

pub mod clock;
pub mod git;
pub mod github;
pub mod job_runner;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PortError {
    #[error("{port}: {operation} is not implemented yet")]
    NotImplemented {
        port: &'static str,
        operation: &'static str,
    },
    #[error("{port}: {message}")]
    Failed { port: &'static str, message: String },
}

#[cfg(test)]
mod tests {
    use super::github::{GitHub, live::LiveGitHub};
    use crate::types::{CommitSha, PrNumber};

    #[test]
    fn the_unwritten_adapters_say_which_call_is_not_implemented() {
        let commit = CommitSha("c1".to_string());
        let errors = [
            LiveGitHub.fetch_pr("example/widgets", PrNumber(1)).err(),
            LiveGitHub
                .read_pr("example/widgets", PrNumber(1), &commit)
                .err(),
        ];
        let messages: Vec<String> = errors
            .into_iter()
            .map(|error| error.unwrap().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "github: fetch_pr is not implemented yet",
                "github: fetch_pr is not implemented yet",
            ]
        );
    }
}
