//! The traits the conductor and the store reach the outside world through.
//!
//! Each port is a directory: the trait and its value types in `mod.rs`, a fake
//! for tests in `fake.rs`, and the real adapter in `live.rs`. The real adapters
//! for git and the job runner are not written yet and return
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
    /// A merge was refused because the PR's head is no longer the given commit.
    #[error("{port}: the head moved: {message}")]
    HeadMoved { port: &'static str, message: String },
    /// A merge was refused because the PR cannot be merged as it stands.
    #[error("{port}: not mergeable: {message}")]
    NotMergeable { port: &'static str, message: String },
    /// The service asked for a wait longer than the adapter will sleep. The
    /// caller can wait `wait` and try the pass again later.
    #[error("{port}: rate limited, try again in {}s: {message}", wait.as_secs())]
    RateLimited {
        port: &'static str,
        wait: std::time::Duration,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::job_runner::{JobHandle, JobRunner, live::LiveJobRunner};

    #[test]
    fn the_unwritten_adapters_say_which_call_is_not_implemented() {
        let errors = [LiveJobRunner.wait(&JobHandle("job-1".to_string())).err()];
        let messages: Vec<String> = errors
            .into_iter()
            .map(|error| error.unwrap().to_string())
            .collect();
        assert_eq!(messages, ["job_runner: wait is not implemented yet"]);
    }
}
