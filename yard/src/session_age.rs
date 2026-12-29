//! The session-age rule: whether a session that ran before is resumed or a
//! fresh one starts, by its model, the harness's cache TTL and its transcript
//! size (`docs/design/pipeline.md`, section 4, "The session-age rule";
//! DECISION-tokens-1). Every place yard resumes a session, a lane's author
//! session or a role's, asks [`decide`]; edit here to change the rule, not at
//! the callers.

use std::time::Duration;

use crate::types::Timestamp;

/// The transcript size over which a session past its harness's cache TTL
/// starts fresh with a handoff, the default of `[jobs] resume_max_tokens`.
pub(crate) const DEFAULT_RESUME_MAX_TOKENS: u64 = 100_000;

/// The same for a role's session, the default of `[jobs] role_resume_max_tokens`
/// (roles.md section 10): a role's context is worth less to keep than a
/// lane's builder's, so it is written again at a smaller size.
pub(crate) const DEFAULT_ROLE_RESUME_MAX_TOKENS: u64 = 40_000;

/// A session's transcript size in tokens: the context its last turn read as
/// the harness reported it, or, when it reported none, the bytes the
/// session's runs wrote over 4, marked an estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscriptSize {
    pub tokens: u64,
    pub estimated: bool,
}

impl TranscriptSize {
    /// The size from what a run reported: its last turn's context when the
    /// harness gave one, else `bytes` over 4, an estimate. `None` when
    /// neither is known.
    pub(crate) fn of_run(last_context: Option<u64>, bytes: Option<u64>) -> Option<Self> {
        match (last_context, bytes) {
            (Some(tokens), _) => Some(Self {
                tokens,
                estimated: false,
            }),
            (None, Some(bytes)) => Some(Self {
                tokens: bytes / 4,
                estimated: true,
            }),
            (None, None) => None,
        }
    }

    /// The size of a session after a run that resumed it, from the size it
    /// had before: a reported context is the whole transcript; an estimate
    /// adds the run's own bytes to what the session had, reported or
    /// estimated, and the sum is an estimate.
    pub(crate) fn after_resume(before: Option<Self>, run: Option<Self>) -> Option<Self> {
        match (before, run) {
            (Some(before), Some(run)) if run.estimated => Some(Self {
                tokens: before.tokens.saturating_add(run.tokens),
                estimated: true,
            }),
            (_, Some(run)) => Some(run),
            (before, None) => before,
        }
    }
}

/// The bytes a run wrote, from its `log`: the harness's own stream or event
/// log beside it (`stdout`, `events.jsonl`), the larger, since `log` itself
/// holds only the final text. The log's own size when neither is there;
/// `None` when nothing can be read.
pub(crate) fn transcript_bytes(log: &str) -> Option<u64> {
    let len = |path: &std::path::Path| std::fs::metadata(path).ok().map(|meta| meta.len());
    let dir = std::path::Path::new(log).parent();
    let stream = dir
        .into_iter()
        .flat_map(|dir| [dir.join("stdout"), dir.join("events.jsonl")])
        .filter_map(|path| len(&path))
        .max();
    stream.or_else(|| len(std::path::Path::new(log)))
}

/// The handoff a session that [`Verdict::Handoff`] starts fresh is sent in
/// place of its earlier session: that session's own final text, whole, from
/// `final_text` (its label and text), and the PR's unsettled findings, each
/// `(id, body)`. Empty when there is neither.
pub(crate) fn handoff(final_text: Option<(&str, &str)>, findings: &[(i64, String)]) -> String {
    let final_text = final_text.filter(|(_, text)| !text.trim().is_empty());
    if final_text.is_none() && findings.is_empty() {
        return String::new();
    }
    let mut text = "## Handoff from the earlier session\n\nThe earlier session went past its \
                    harness's cache TTL with a transcript over the resume limit, so this one \
                    starts fresh. What it left follows, whole.\n"
        .to_string();
    if let Some((label, final_text)) = final_text {
        text += &format!("\n### Its final text ({label})\n\n{}\n", final_text.trim());
    }
    if !findings.is_empty() {
        text += "\n### The PR's unsettled findings\n\n";
        for (id, body) in findings {
            text += &format!("- F-{id}: {}\n", body.trim());
        }
    }
    text
}

/// What the rule knows of a session's last turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LastTurn<'a> {
    /// The model the last turn ran on, as recorded.
    pub(crate) model: Option<&'a str>,
    /// The harness, by config name, that ran it.
    pub(crate) harness: Option<&'a str>,
    /// When it ended; `None` for a session from before it was kept.
    pub(crate) at: Option<Timestamp>,
    pub(crate) size: Option<TranscriptSize>,
    /// The five minutes the last turn's activation recorded (roles.md
    /// section 1, `prompt_cache`, [`recorded_lifetime`]); `None` when it ran
    /// with the harness's own cache, and the TTL of [`NextTurn`] stands.
    pub(crate) lifetime: Option<Duration>,
}

/// The cache lifetime a recorded `prompt_cache` setting puts in place of the
/// harness's TTL: five minutes for `5m`. `None` for `1h`, which every Claude
/// Code activation of a role that sets no key records too: it sets nothing
/// at launch, so the harness's TTL, `cache_ttl_minutes` where configured,
/// stands. `None` for no record too.
pub(crate) fn recorded_lifetime(setting: Option<&str>) -> Option<Duration> {
    match setting? {
        "5m" => Some(Duration::from_secs(5 * 60)),
        _ => None,
    }
}

/// The session the next turn would run in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NextTurn<'a> {
    pub(crate) model: Option<&'a str>,
    pub(crate) harness: Option<&'a str>,
    pub(crate) now: Timestamp,
    /// The harness's cache TTL, from `[harness.<name>] cache_ttl_minutes`.
    pub(crate) ttl: Duration,
    /// `[jobs] resume_max_tokens`.
    pub(crate) max_tokens: u64,
}

/// What [`decide`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Resume,
    /// Another model or harness: a fresh session, as for any first turn.
    Fresh(FreshWhy),
    /// Past the TTL with a transcript known to be over the limit: a fresh
    /// session sent a handoff, the session's own final text whole and
    /// the PR's unsettled findings.
    Handoff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshWhy {
    Model,
    Harness,
}

impl Verdict {
    /// The word a record gives for a fresh start: `model`, `harness` or
    /// `size`; `None` for a resume.
    pub(crate) fn why(self) -> Option<&'static str> {
        match self {
            Verdict::Resume => None,
            Verdict::Fresh(FreshWhy::Model) => Some("model"),
            Verdict::Fresh(FreshWhy::Harness) => Some("harness"),
            Verdict::Handoff => Some("size"),
        }
    }
}

/// Resume or fresh: a different model or harness from the last turn starts
/// fresh; inside the harness's cache TTL, measured from the last turn, the
/// session is resumed; past it, it is resumed only when its transcript is
/// under `max_tokens`, and otherwise starts fresh with a handoff. A last turn
/// of no known time is past the TTL. A transcript of no known size (a
/// session from before sizes were kept, or a run whose log could not be read)
/// is resumed, as yard did before the rule: only a size known to be over the
/// limit costs the session its transcript.
pub(crate) fn decide(last: &LastTurn<'_>, next: &NextTurn<'_>) -> Verdict {
    if last.model != next.model {
        return Verdict::Fresh(FreshWhy::Model);
    }
    if last.harness != next.harness {
        return Verdict::Fresh(FreshWhy::Harness);
    }
    let ttl = last.lifetime.unwrap_or(next.ttl);
    let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
    let warm = last.at.is_some_and(|at| {
        let age = next.now.0.saturating_sub(at.0);
        u64::try_from(age).is_ok_and(|age| age < ttl_ms)
    });
    if warm {
        return Verdict::Resume;
    }
    match last.size {
        Some(size) if size.tokens >= next.max_tokens => Verdict::Handoff,
        _ => Verdict::Resume,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn last(model: &'static str, at: i64, tokens: Option<u64>) -> LastTurn<'static> {
        LastTurn {
            model: Some(model),
            harness: Some("claude"),
            at: Some(Timestamp(at)),
            size: tokens.map(|tokens| TranscriptSize {
                tokens,
                estimated: false,
            }),
            lifetime: None,
        }
    }

    fn next(model: &'static str, now: i64) -> NextTurn<'static> {
        NextTurn {
            model: Some(model),
            harness: Some("claude"),
            now: Timestamp(now),
            ttl: Duration::from_secs(60 * 60),
            max_tokens: DEFAULT_RESUME_MAX_TOKENS,
        }
    }

    #[test]
    fn another_model_starts_fresh_even_inside_the_ttl() {
        let verdict = decide(&last("model-a", 0, Some(10)), &next("model-b", MIN));
        assert_eq!(verdict, Verdict::Fresh(FreshWhy::Model));
        assert_eq!(verdict.why(), Some("model"));
    }

    #[test]
    fn another_effort_starts_an_uncovered_session_fresh() {
        let verdict = decide(
            &last("model-a:low", 0, Some(10)),
            &next("model-a:high", MIN),
        );
        assert_eq!(verdict, Verdict::Fresh(FreshWhy::Model));
    }

    #[test]
    fn another_harness_starts_fresh() {
        let mut to = next("model-a", MIN);
        to.harness = Some("codex");
        let verdict = decide(&last("model-a", 0, Some(10)), &to);
        assert_eq!(verdict, Verdict::Fresh(FreshWhy::Harness));
    }

    #[test]
    fn inside_the_ttl_resumes_whatever_the_size() {
        let verdict = decide(
            &last("model-a", 0, Some(900_000)),
            &next("model-a", 59 * MIN),
        );
        assert_eq!(verdict, Verdict::Resume);
        // Of no known size too.
        let verdict = decide(&last("model-a", 0, None), &next("model-a", 59 * MIN));
        assert_eq!(verdict, Verdict::Resume);
    }

    #[test]
    fn past_the_ttl_under_the_limit_resumes() {
        let verdict = decide(
            &last("model-a", 0, Some(99_999)),
            &next("model-a", 60 * MIN),
        );
        assert_eq!(verdict, Verdict::Resume);
        // A size not known is not known to be over: resumed.
        let verdict = decide(&last("model-a", 0, None), &next("model-a", 61 * MIN));
        assert_eq!(verdict, Verdict::Resume);
    }

    #[test]
    fn past_the_ttl_over_the_limit_starts_fresh_with_a_handoff() {
        let verdict = decide(
            &last("model-a", 0, Some(100_000)),
            &next("model-a", 61 * MIN),
        );
        assert_eq!(verdict, Verdict::Handoff);
        assert_eq!(verdict.why(), Some("size"));
        // A last turn of no known time counts as past the TTL.
        let mut untimed = last("model-a", 0, Some(100_000));
        untimed.at = None;
        assert_eq!(decide(&untimed, &next("model-a", 0)), Verdict::Handoff);
    }

    #[test]
    fn the_ttl_is_the_harness_s_own() {
        let mut to = next("model-a", 10 * MIN);
        to.ttl = Duration::from_secs(harness::Driver::default_cache_ttl_secs(""));
        let verdict = decide(&last("model-a", 0, Some(200_000)), &to);
        assert_eq!(verdict, Verdict::Handoff);
    }

    #[test]
    fn a_recorded_five_minute_lifetime_decides_the_resume_not_the_current_setting() {
        assert_eq!(
            recorded_lifetime(Some("5m")),
            Some(Duration::from_secs(300))
        );
        assert_eq!(recorded_lifetime(Some("1h")), None);
        assert_eq!(recorded_lifetime(Some("10m")), None);
        assert_eq!(recorded_lifetime(None), None);
        // Recorded as 5m, the cache is cold at six minutes: a large
        // transcript starts fresh, though the harness TTL is an hour.
        let mut five = last("model-a", 0, Some(200_000));
        five.lifetime = recorded_lifetime(Some("5m"));
        assert_eq!(decide(&five, &next("model-a", 6 * MIN)), Verdict::Handoff);
        // Four minutes is still warm.
        assert_eq!(decide(&five, &next("model-a", 4 * MIN)), Verdict::Resume);
        // Recorded as 1h, or nothing recorded, the harness TTL stands.
        let mut hour = last("model-a", 0, Some(200_000));
        hour.lifetime = recorded_lifetime(Some("1h"));
        assert_eq!(decide(&hour, &next("model-a", 6 * MIN)), Verdict::Resume);
        let unrecorded = last("model-a", 0, Some(200_000));
        assert_eq!(
            decide(&unrecorded, &next("model-a", 6 * MIN)),
            Verdict::Resume
        );
    }

    #[test]
    fn a_handoff_carries_the_final_text_whole_and_the_unsettled_findings() {
        let long = "x".repeat(4_000);
        let text = handoff(Some(("A-7", &long)), &[(3, "the widget leaks".to_string())]);
        assert!(text.contains(&long), "{text}");
        assert!(text.contains("### Its final text (A-7)"), "{text}");
        assert!(text.contains("- F-3: the widget leaks"), "{text}");
        assert_eq!(handoff(Some(("A-7", "  ")), &[]), "");
    }

    #[test]
    fn a_transcript_is_the_stream_beside_the_final_text() {
        let dir = crate::testing::TempDir::new("session-age", "transcript");
        let log = dir.join("text");
        std::fs::write(&log, "short answer").unwrap();
        let log = log.display().to_string();
        assert_eq!(transcript_bytes(&log), Some(12));
        std::fs::write(dir.join("stdout"), vec![b'x'; 400_000]).unwrap();
        assert_eq!(transcript_bytes(&log), Some(400_000));
    }

    #[test]
    fn a_size_with_no_reported_context_is_bytes_over_four_marked_an_estimate() {
        assert_eq!(
            TranscriptSize::of_run(None, Some(4_000)),
            Some(TranscriptSize {
                tokens: 1_000,
                estimated: true
            })
        );
        assert_eq!(
            TranscriptSize::of_run(Some(7), Some(4_000)),
            Some(TranscriptSize {
                tokens: 7,
                estimated: false
            })
        );
        assert_eq!(TranscriptSize::of_run(None, None), None);
        let estimate = |tokens| TranscriptSize {
            tokens,
            estimated: true,
        };
        // A resumed run's estimate adds to the session's; a reported
        // context replaces it.
        assert_eq!(
            TranscriptSize::after_resume(Some(estimate(10)), Some(estimate(5))),
            Some(estimate(15))
        );
        let reported = TranscriptSize {
            tokens: 3,
            estimated: false,
        };
        assert_eq!(
            TranscriptSize::after_resume(Some(estimate(10)), Some(reported)),
            Some(reported)
        );
        // A reported size the next run adds an estimate to stays counted.
        assert_eq!(
            TranscriptSize::after_resume(Some(reported), Some(estimate(5))),
            Some(estimate(8))
        );
        assert_eq!(
            TranscriptSize::after_resume(Some(estimate(10)), None),
            Some(estimate(10))
        );
    }
}
