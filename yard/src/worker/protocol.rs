//! The messages between `yardd` and a worker: one JSON object per line, each
//! with a `type`. See `docs/design/worker.md` section 2.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ports::PortError;
use crate::ports::job_runner::live::Order;
use crate::ports::job_runner::{JobKind, JobOutput, JobState};

/// The version both sides must run: a skewed worker is refused.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A job dir under the worker's state root, as `register` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobEntry {
    pub key: String,
    pub state: JobDirState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobDirState {
    Pending,
    Running,
    Ended,
    Lost,
}

/// How a call failed, as `PortError` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallError {
    /// `failed`, `head_moved`, `rate_limited` or `not_mergeable`.
    pub kind: String,
    pub message: String,
}

impl CallError {
    pub fn from_port(error: &PortError) -> CallError {
        let kind = match error {
            PortError::HeadMoved { .. } => "head_moved",
            PortError::NotMergeable { .. } => "not_mergeable",
            PortError::RateLimited { .. } => "rate_limited",
            _ => "failed",
        };
        CallError {
            kind: kind.to_string(),
            message: error.to_string(),
        }
    }

    pub fn into_port(self, port: &'static str) -> PortError {
        let message = self.message;
        match self.kind.as_str() {
            "head_moved" => PortError::HeadMoved { port, message },
            "not_mergeable" => PortError::NotMergeable { port, message },
            _ => PortError::Failed { port, message },
        }
    }
}

/// The job files `yardd` copies, named as they are in its copy of the job
/// dir. `base/stdout` is the worker's `<key>-base/stdout`, the check's base
/// run. A name outside this list is refused on both sides.
pub const FILES: [&str; 4] = ["text", "stdout", "stderr", "base/stdout"];

/// A job file and its size when the job ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobFile {
    pub name: String,
    pub bytes: u64,
}

/// What a worker says of a job that has ended: `finished`, and the reply to
/// `result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ended {
    pub state: JobState,
    /// The supervisor's `exit` file: `0`, `exit <n>`, `signal`, `timeout`,
    /// `cleanup`, `stopped` or `lost`.
    pub exit: String,
    /// The name, one of [`FILES`], of the job's log: `stdout` for a check,
    /// `text` for a model job, `stderr` for a failed launch.
    pub log: String,
    pub tokens: Option<u64>,
    pub output: JobOutput,
    /// The [`FILES`] the job dir holds.
    pub files: Vec<JobFile>,
}

/// The reply to `fetch`: up to `max` bytes from `offset`, base64, and
/// whether they reach the end of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fetched {
    pub data: String,
    pub eof: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// Worker: the first line on every connection.
    Register {
        host: String,
        token: String,
        version: String,
        /// The worker's roots. Until git runs in the worker they must be
        /// `yard.toml`'s.
        clones: PathBuf,
        worktrees: PathBuf,
        jobs: Vec<JobEntry>,
    },
    /// yardd: the worker is accepted.
    Registered {
        lease_secs: u64,
        stop: Vec<String>,
    },
    /// yardd: the worker is not accepted, and the connection closes.
    Refused {
        reason: String,
    },
    /// yardd: start the job `order` describes under `key`.
    Launch {
        id: u64,
        key: String,
        order: Order,
    },
    /// Worker: the reply to `launch`; the job runs.
    Started {
        id: u64,
        key: String,
        handle: String,
    },
    /// yardd: the job started under `key`, if there is one.
    Find {
        id: u64,
        key: String,
    },
    /// yardd: the result of the job under `key`; null while it runs.
    Result {
        id: u64,
        key: String,
    },
    /// yardd: up to `max` bytes of the job file `file`, one of [`FILES`],
    /// from `offset`. The reply carries a [`Fetched`].
    Fetch {
        id: u64,
        key: String,
        file: String,
        offset: u64,
        max: u64,
    },
    /// yardd: stop the job under `key`, or tombstone the key.
    Cancel {
        id: u64,
        key: String,
        kind: JobKind,
    },
    /// Worker: the reply to any call but `launch` that went well. `find`
    /// gets a handle or null, `result` an [`Ended`] or null while the job
    /// runs, `fetch` a [`Fetched`], `cancel` null.
    Reply {
        id: u64,
        #[serde(default)]
        ok: serde_json::Value,
    },
    /// Worker: the reply to a call that failed.
    Error {
        id: u64,
        error: CallError,
    },
    /// Worker: a job ended. Sent once; not acknowledged.
    Finished {
        key: String,
        #[serde(flatten)]
        ended: Ended,
    },
    Heartbeat {
        seq: u64,
        running: u32,
    },
    HeartbeatAck {
        seq: u64,
    },
}

impl Message {
    /// The message as one line, newline included.
    pub fn line(&self) -> String {
        let mut line = serde_json::to_string(self).unwrap_or_default();
        line.push('\n');
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::live::CheckOrder;
    use crate::types::TicketId;

    fn round_trip(message: Message, kind: &str) {
        let line = message.line();
        assert!(line.ends_with('\n') && !line.trim_end().contains('\n'));
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["type"], kind, "{line}");
        assert_eq!(serde_json::from_str::<Message>(&line).unwrap(), message);
    }

    fn ended() -> Ended {
        Ended {
            state: JobState::Failed,
            exit: "exit 1".to_string(),
            log: "stdout".to_string(),
            tokens: None,
            output: JobOutput::Check {
                failed: vec!["a::b".to_string()],
                failed_on_base: Vec::new(),
                exit: "exit 1".to_string(),
            },
            files: vec![JobFile {
                name: "stdout".to_string(),
                bytes: 12,
            }],
        }
    }

    #[test]
    fn register_round_trips() {
        let jobs = vec![JobEntry {
            key: "t-1-build-1-1".to_string(),
            state: JobDirState::Running,
        }];
        let message = Message::Register {
            host: "box".to_string(),
            token: "secret".to_string(),
            version: VERSION.to_string(),
            clones: PathBuf::from("/c"),
            worktrees: PathBuf::from("/w"),
            jobs,
        };
        round_trip(message, "register");
    }

    #[test]
    fn registered_round_trips() {
        let stop = vec!["t-2-fix-1-3".to_string()];
        round_trip(
            Message::Registered {
                lease_secs: 7200,
                stop,
            },
            "registered",
        );
    }

    #[test]
    fn refused_round_trips() {
        let reason = "wrong token".to_string();
        round_trip(Message::Refused { reason }, "refused");
    }

    #[test]
    fn launch_round_trips() {
        let order = Order {
            kind: JobKind::Check,
            ticket: TicketId(1),
            worktree: PathBuf::from("/w/t-1"),
            findings: vec![3],
            prompt: None,
            model: None,
            check: Some(CheckOrder {
                check: "cargo test".to_string(),
                check_tests: None,
                base_branch: "main".to_string(),
                check_timeout_ms: 1000,
                check_env: vec!["CI".to_string()],
            }),
            job_timeout_ms: None,
        };
        let key = "t-1-check-1-1".to_string();
        round_trip(Message::Launch { id: 1, key, order }, "launch");
    }

    #[test]
    fn started_round_trips() {
        let (key, handle) = ("t-1-build-1-1".to_string(), "t-1-build-1-1".to_string());
        round_trip(Message::Started { id: 2, key, handle }, "started");
    }

    #[test]
    fn find_round_trips() {
        let key = "t-1-build-1-1".to_string();
        round_trip(Message::Find { id: 3, key }, "find");
    }

    #[test]
    fn result_round_trips() {
        let key = "t-1-build-1-1".to_string();
        round_trip(Message::Result { id: 4, key }, "result");
        let ok = serde_json::to_value(ended()).unwrap();
        round_trip(Message::Reply { id: 4, ok }, "reply");
    }

    #[test]
    fn fetch_round_trips() {
        let (key, file) = ("t-1-check-1-1".to_string(), "base/stdout".to_string());
        let message = Message::Fetch {
            id: 6,
            key,
            file,
            offset: 3,
            max: 1024,
        };
        round_trip(message, "fetch");
        let fetched = Fetched {
            data: "aGk=".to_string(),
            eof: true,
        };
        let ok = serde_json::to_value(fetched).unwrap();
        round_trip(Message::Reply { id: 6, ok }, "reply");
    }

    #[test]
    fn cancel_round_trips() {
        let key = "t-1-review-behaviour-1-1".to_string();
        let kind = JobKind::Behaviour;
        round_trip(Message::Cancel { id: 5, key, kind }, "cancel");
        let error = CallError::from_port(&PortError::Failed {
            port: "job_runner",
            message: "no".to_string(),
        });
        round_trip(Message::Error { id: 5, error }, "error");
    }

    #[test]
    fn finished_round_trips() {
        let key = "t-1-check-1-1".to_string();
        let message = Message::Finished {
            key,
            ended: ended(),
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["log"], "stdout");
        assert_eq!(value["files"][0]["bytes"], 12);
        assert_eq!(value["output"]["type"], "check");
        round_trip(message, "finished");
    }

    #[test]
    fn heartbeat_round_trips() {
        round_trip(Message::Heartbeat { seq: 7, running: 2 }, "heartbeat");
    }

    #[test]
    fn heartbeat_ack_round_trips() {
        round_trip(Message::HeartbeatAck { seq: 7 }, "heartbeat_ack");
    }
}
