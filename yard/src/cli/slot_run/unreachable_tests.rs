//! t-1350: a yardd that gives no answer before the command starts is asked
//! again until the cap, and an error it answers ends the run.

use super::*;

/// One second of cap on a clock that each ask sets: with a millisecond left,
/// the pause before the next ask is that short.
const NEARLY: Duration = Duration::from_millis(999);

fn down() -> CliError {
    CliError::Unreachable("yardd is out of reach".into())
}

/// The run's end and its asks under a one-second cap, where ask `n` (from 1)
/// answers `answers(n)` with the clock at the time it gives.
fn run_capped(answers: impl Fn(u32) -> (Duration, CliError)) -> (Result<Output, CliError>, u32) {
    let base = Instant::now();
    let at = std::cell::Cell::new(Duration::ZERO);
    let mut asks = 0;
    let mut ask = |_: Command, _: String, _: Option<Duration>| {
        asks += 1;
        let (time, error) = answers(asks);
        at.set(time);
        Err(error)
    };
    let result = run_with(
        "job",
        &["true".to_string()],
        1,
        None,
        &mut ask,
        &|| base + at.get(),
        &|_, _| {},
        None,
    );
    (result, asks)
}

#[test]
fn an_unreachable_yardd_is_asked_again_until_it_refuses() {
    let (result, asks) = run_capped(|ask| match ask {
        1..=3 => (NEARLY, down()),
        _ => (NEARLY, CliError::Service("unauthorized".into())),
    });
    assert!(matches!(result, Err(CliError::Service(why)) if why == "unauthorized"));
    assert_eq!(asks, 4);
}

#[test]
fn a_locked_store_is_retried_at_take_and_claim() {
    let locked = || CliError::Service("sqlite: database is locked".into());
    let (result, asks) = run_capped(|ask| match ask {
        1..=2 => (NEARLY, locked()),
        _ => (NEARLY, CliError::Service("unauthorized".into())),
    });
    assert!(matches!(result, Err(CliError::Service(why)) if why == "unauthorized"));
    assert_eq!(asks, 3);
    let (result, asks) = run_capped(|ask| match ask {
        1 => (NEARLY, locked()),
        _ => (Duration::from_secs(1), locked()),
    });
    assert_eq!(result.unwrap().code, 75);
    assert_eq!(asks, 2);
    assert_eq!(
        claim(false, false, |n| if n < 3 { Err(locked()) } else { Ok(()) }),
        (Claimed::Taken, 3)
    );
    assert_eq!(
        claim(false, true, |_| Err(locked())),
        (Claimed::OutOfTime, 1)
    );
}

#[test]
fn deploying_take_past_the_cap_exits_75() {
    let (result, asks) = run_capped(|ask| {
        let at = if ask == 1 { NEARLY } else { Duration::from_secs(1) };
        (at, CliError::Deploying("deploy-26 is not finished".into()))
    });
    assert_eq!(result.unwrap().code, 75);
    assert_eq!(asks, 2);
}

#[test]
fn an_unreachable_yardd_at_the_cap_exits_75() {
    let (result, asks) = run_capped(|ask| match ask {
        1 => (NEARLY, down()),
        _ => (Duration::from_secs(1), down()),
    });
    let output = result.unwrap();
    assert_eq!(output.code, 75);
    assert_eq!(output.value["held"], "yardd");
    assert_eq!(asks, 2);
}

/// The ask made at the cap may find yardd back: what it refuses is still its
/// error, not a wait that ran out.
#[test]
fn an_error_yardd_answers_at_the_cap_still_ends_the_run_as_that_error() {
    let (result, asks) = run_capped(|_| {
        (
            Duration::from_secs(1),
            CliError::Service("unauthorized".into()),
        )
    });
    assert!(matches!(result, Err(CliError::Service(_))));
    assert_eq!(asks, 1);
}

/// The guard's claim of `answers`, ask by ask, with the caller there or gone
/// and the cap passed or not.
fn claim(gone: bool, late: bool, answers: impl Fn(u32) -> Result<(), CliError>) -> (Claimed, u32) {
    let asks = std::cell::Cell::new(0);
    let claimed = claim_waiting(
        Duration::from_millis(1),
        &|| gone,
        &|_| late,
        &|| None,
        || {
            asks.set(asks.get() + 1);
            answers(asks.get())
        },
    );
    (claimed, asks.get())
}

#[test]
fn a_claim_yardd_does_not_answer_is_asked_again_past_three_tries() {
    let answers = |ask| match ask {
        1..=5 => Err(down()),
        _ => Ok(()),
    };
    assert_eq!(claim(false, false, answers), (Claimed::Taken, 6));
}

#[test]
fn a_claim_yardd_does_not_answer_ends_at_the_cap_or_with_the_caller() {
    let never = |_| Err(down());
    assert_eq!(claim(false, true, never), (Claimed::OutOfTime, 1));
    assert_eq!(claim(true, false, never), (Claimed::Refused, 1));
}

/// An error yardd answers ends the claim at that ask, also when the asks
/// before it had no answer.
#[test]
fn a_claim_yardd_refuses_ends_at_once() {
    let refused = || Err(CliError::Service("unauthorized".into()));
    assert_eq!(claim(false, false, |_| refused()), (Claimed::Refused, 1));
    let back = |ask| match ask {
        1..=2 => Err(down()),
        _ => refused(),
    };
    assert_eq!(claim(false, false, back), (Claimed::Refused, 3));
}
