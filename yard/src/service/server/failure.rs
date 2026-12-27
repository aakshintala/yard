//! What a refused or failed command answers: its text, and the code of the
//! one refusal a caller must tell from the rest. Edit it to give another
//! refusal a code of its own.

use std::ops::Deref;

use serde::{Deserialize, Serialize};

use crate::cli::CliError;

/// The code of a [`Failure`]: what the text alone would leave a caller to
/// guess. The words are part of the socket's contract (docs/contracts.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FailureCode {
    /// Refused because a deploy is not confirmed: nothing was done, and the
    /// same command is answered once the deploy ends (docs/design/worker.md,
    /// section 9a).
    Deploying,
}

/// Why a command failed. On the wire a failure with no code is its text, a
/// plain string; one with a code is `{"text": …, "code": …}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Wire", into = "Wire")]
pub struct Failure {
    pub text: String,
    pub(crate) code: Option<FailureCode>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Wire {
    Plain(String),
    Coded { text: String, code: FailureCode },
}

impl From<Wire> for Failure {
    fn from(wire: Wire) -> Self {
        match wire {
            Wire::Plain(text) => text.into(),
            Wire::Coded { text, code } => Failure {
                text,
                code: Some(code),
            },
        }
    }
}

impl From<Failure> for Wire {
    fn from(failure: Failure) -> Self {
        let Failure { text, code } = failure;
        match code {
            None => Wire::Plain(text),
            Some(code) => Wire::Coded { text, code },
        }
    }
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Failure { text, code: None }
    }
}

impl From<&str> for Failure {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl From<&CliError> for Failure {
    fn from(error: &CliError) -> Self {
        Failure {
            text: error.to_string(),
            code: match error {
                CliError::Deploying(_) => Some(FailureCode::Deploying),
                _ => None,
            },
        }
    }
}

/// The error the command line ends with, for a failure `yardd` answered.
impl From<Failure> for CliError {
    fn from(failure: Failure) -> Self {
        match failure.code {
            Some(FailureCode::Deploying) => CliError::Deploying(failure.text),
            None => CliError::Service(failure.text),
        }
    }
}

impl Deref for Failure {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_for_a_deploy_keeps_its_code_over_the_wire_and_any_other_is_its_text() {
        for (error, wire, code) in [
            (
                CliError::Deploying("wait".into()),
                r#"{"text":"wait","code":"deploying"}"#,
                crate::cli::EXIT_DEPLOYING,
            ),
            (CliError::Service("no".into()), r#""no""#, 1),
        ] {
            let sent = serde_json::to_string(&Failure::from(&error)).unwrap();
            assert_eq!(sent, wire);
            let read: Failure = serde_json::from_str(&sent).unwrap();
            let read = CliError::from(read);
            assert_eq!((read.to_string(), read.code()), (error.to_string(), code));
        }
    }
}
