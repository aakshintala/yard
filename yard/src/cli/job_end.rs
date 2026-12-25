//! Retry a job's handoff when yardd cannot be reached.
//!
//! Edit it for: the CLI's bounded retry of `yard job end`.

use super::{CliError, Output, Pace, Request, board::Ask};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(60);

pub(super) fn retrying(
    pace: &Pace<'_>,
    request: &Request,
    ask: &mut Ask<'_>,
    warn: &mut dyn FnMut(&str),
) -> Result<Output, CliError> {
    let start = pace.clock.monotonic();
    let mut pause = Duration::from_secs(1);
    let mut last_error: Option<String> = None;
    loop {
        let left = LIMIT.saturating_sub(pace.clock.monotonic().saturating_sub(start));
        let error = match ask(request, Some(left)) {
            Err(CliError::Unreachable(error)) => error,
            Err(CliError::TimedOut(_))
                if pace.clock.monotonic().saturating_sub(start) >= LIMIT
                    && last_error.is_some() =>
            {
                return Err(CliError::Unreachable(last_error.unwrap_or_default()));
            }
            answer => return answer,
        };
        let left = LIMIT.saturating_sub(pace.clock.monotonic().saturating_sub(start));
        if left.is_zero() {
            return Err(CliError::Unreachable(error));
        }
        let sleep = pause.min(left);
        if sleep < left {
            warn(&format!("{error}; asking again in {sleep:?}"));
        }
        (pace.sleep)(sleep);
        if pace.clock.monotonic().saturating_sub(start) >= LIMIT {
            return Err(CliError::Unreachable(error));
        }
        last_error = Some(error);
        pause = pause.saturating_mul(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Command, JobCommand};
    use crate::ports::clock::{Clock, fake::FakeClock};
    use crate::types::Timestamp;
    use std::cell::RefCell;
    use std::path::PathBuf;

    fn request() -> Request {
        Request {
            command: Command::Job {
                command: JobCommand::End {
                    outcome: "done".into(),
                    form: Some(PathBuf::from("-")),
                    job: "t-1-build-1".into(),
                },
            },
            stdin: "{\"summary\":\"from stdin\"}".into(),
            token: None,
        }
    }

    #[test]
    fn retries_with_the_same_stdin_form_until_answered() {
        let clock = FakeClock::new(Timestamp(0));
        let sleeps = RefCell::new(Vec::new());
        let sleep = |d| {
            sleeps.borrow_mut().push(d);
            clock.advance(d);
        };
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let mut input = std::io::Cursor::new(b"{\"summary\":\"from stdin\"}".to_vec());
        let req = super::super::request_with_input(&request().command, &mut input).unwrap();
        assert_eq!(input.position(), input.get_ref().len() as u64);
        let mut seen = Vec::new();
        let mut warnings = Vec::new();
        let answer = retrying(
            &pace,
            &req,
            &mut |sent, _| {
                seen.push(sent.stdin.clone());
                if seen.len() < 3 {
                    Err(CliError::Unreachable("down".into()))
                } else {
                    Output::new(serde_json::json!({}), "ok".into())
                }
            },
            &mut |line| warnings.push(line.to_string()),
        );
        assert!(answer.is_ok());
        assert_eq!(seen, vec![req.stdin.clone(); 3]);
        assert_eq!(
            *sleeps.borrow(),
            vec![Duration::from_secs(1), Duration::from_secs(2)]
        );
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn stops_after_sixty_seconds_with_the_last_unreachable() {
        let clock = FakeClock::new(Timestamp(0));
        let sleep = |d| clock.advance(d);
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let mut count = 0;
        let result = retrying(
            &pace,
            &request(),
            &mut |_, _| {
                count += 1;
                Err(CliError::Unreachable(format!("failure {count}")))
            },
            &mut |_| {},
        );
        assert_eq!(clock.monotonic(), Duration::from_secs(60));
        assert!(
            matches!(result, Err(CliError::Unreachable(error)) if error == format!("failure {count}"))
        );
    }

    #[test]
    fn a_timed_out_last_ask_returns_the_last_unreachable() {
        let clock = FakeClock::new(Timestamp(0));
        let sleep = |d| clock.advance(d);
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let mut count = 0;
        let result = retrying(
            &pace,
            &request(),
            &mut |_, within| {
                count += 1;
                if count == 1 {
                    Err(CliError::Unreachable("last unreachable".into()))
                } else {
                    clock.advance(within.unwrap());
                    Err(CliError::TimedOut("deadline".into()))
                }
            },
            &mut |_| {},
        );
        assert!(matches!(result, Err(CliError::Unreachable(error)) if error == "last unreachable"));
        assert_eq!(clock.monotonic(), Duration::from_secs(60));
    }

    #[test]
    fn refusal_is_returned_without_retry() {
        let clock = FakeClock::new(Timestamp(0));
        let sleep = |_| panic!("must not sleep");
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let mut count = 0;
        let result = retrying(
            &pace,
            &request(),
            &mut |_, _| {
                count += 1;
                Err(CliError::Service("refused".into()))
            },
            &mut |_| panic!("must not warn"),
        );
        assert_eq!(count, 1);
        assert!(matches!(result, Err(CliError::Service(error)) if error == "refused"));
    }
}
