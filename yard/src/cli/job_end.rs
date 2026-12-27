//! Retry a job's handoff when yardd cannot be reached, and wait while it
//! refuses the handoff for a deploy that is not kept yet.
//!
//! Edit it for: the CLI's retry of `yard job end`.

use super::{CliError, Output, Pace, Request, board::Ask};
use std::time::Duration;

/// How long `yardd` may be out of reach, from the start or from its last
/// `deploying` answer.
const LIMIT: Duration = Duration::from_secs(60);

/// The first pause before asking again.
const PAUSE_FIRST: Duration = Duration::from_secs(1);

/// The longest pause after a `deploying` answer: well under [`LIMIT`], which
/// counts from that answer.
const DEPLOYING_PAUSE_MAX: Duration = Duration::from_secs(10);

/// Ask until `yardd` takes or refuses the handoff. A `deploying` answer is
/// waited out for as long as it comes, since the deploy ends by itself; an
/// unreachable `yardd` is asked for [`LIMIT`], which starts again after each
/// `deploying` answer because `yardd` restarts when a deploy is undone. Every
/// ask sends the same form, and `yardd` answers a repeat of a recorded one
/// without writing it twice.
pub(super) fn retrying(
    pace: &Pace<'_>,
    request: &Request,
    ask: &mut Ask<'_>,
    warn: &mut dyn FnMut(&str),
) -> Result<Output, CliError> {
    let mut start = pace.clock.monotonic();
    let mut pause = PAUSE_FIRST;
    let mut deploying_pause = PAUSE_FIRST;
    let mut last_error: Option<String> = None;
    loop {
        let left = LIMIT.saturating_sub(pace.clock.monotonic().saturating_sub(start));
        let error = match ask(request, Some(left)) {
            Err(CliError::Unreachable(error)) => error,
            Err(CliError::Deploying(error)) => {
                start = pace.clock.monotonic();
                pause = PAUSE_FIRST;
                last_error = None;
                warn(&format!(
                    "{error}; waiting for it, asking again in {deploying_pause:?}"
                ));
                (pace.sleep)(deploying_pause);
                deploying_pause = deploying_pause.saturating_mul(2).min(DEPLOYING_PAUSE_MAX);
                continue;
            }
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
    fn waits_out_a_deploy_longer_than_the_limit_with_a_capped_pause() {
        let clock = FakeClock::new(Timestamp(0));
        let sleeps = RefCell::new(Vec::new());
        let sleep = |d: Duration| {
            sleeps.borrow_mut().push(d.as_secs());
            clock.advance(d);
        };
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let mut count = 0;
        let mut warnings = Vec::new();
        let answer = retrying(
            &pace,
            &request(),
            &mut |_, _| {
                count += 1;
                if count <= 12 {
                    Err(CliError::Deploying("deploy-1 is not finished".into()))
                } else {
                    Output::new(serde_json::json!({}), "recorded".into())
                }
            },
            &mut |line| warnings.push(line.to_string()),
        );
        assert_eq!(answer.unwrap().text, "recorded");
        assert_eq!(
            *sleeps.borrow(),
            [1, 2, 4, 8, 10, 10, 10, 10, 10, 10, 10, 10]
        );
        assert!(clock.monotonic() > LIMIT);
        assert_eq!(warnings.len(), 12);
        assert!(
            warnings[0].contains("deploy-1 is not finished")
                && warnings[0].contains("asking again in 1s"),
            "{warnings:?}"
        );
    }

    /// yardd is out of reach, answers `deploying` late in the limit, and is
    /// then gone for good.
    #[test]
    fn the_limit_starts_again_after_a_deploying_answer() {
        let clock = FakeClock::new(Timestamp(0));
        let sleep = |d| clock.advance(d);
        let pace = Pace {
            clock: &clock,
            sleep: &sleep,
        };
        let mut answered = None;
        let mut lefts = Vec::new();
        let result = retrying(
            &pace,
            &request(),
            &mut |_, within| {
                if answered.is_none() && clock.monotonic() >= Duration::from_secs(30) {
                    answered = Some(clock.monotonic());
                    return Err(CliError::Deploying("wait".into()));
                }
                if answered.is_some() {
                    lefts.push(within.unwrap());
                }
                Err(CliError::Unreachable("down".into()))
            },
            &mut |_| {},
        );
        assert!(matches!(result, Err(CliError::Unreachable(error)) if error == "down"));
        assert_eq!(clock.monotonic(), answered.unwrap() + LIMIT);
        // The pauses for an unreachable yardd start again too.
        assert_eq!(lefts[..3], [59, 58, 56].map(Duration::from_secs));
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
