use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::JobOutput;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::store::{NewPost, Pressed, SummaryLimits};

const LIMITS: SummaryLimits = SummaryLimits {
    reserve: 1_000,
    per_day: 10_000,
};

struct Harness {
    store: Store,
    config: Config,
    jobs: FakeJobRunner,
}

impl Harness {
    fn new() -> Harness {
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = crate::config::testing::text("yard.db").replacen(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
            1,
        );
        let config = Config::parse(&text, Path::new("")).unwrap();
        let clock = Arc::new(FakeClock::new(crate::types::Timestamp(1_000)));
        Harness {
            store: Store::in_memory(clock).unwrap(),
            config,
            jobs: FakeJobRunner::new(),
        }
    }

    fn tick(&self) {
        tick(&self.store, &self.config, &self.jobs).unwrap();
    }

    fn note(&self, body: &str) -> i64 {
        let new = NewPost {
            sender: "owner".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: PostKind::Note,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        };
        self.store.new_post(&new).unwrap().id
    }

    fn reply(&self, to: i64, body: &str) -> i64 {
        self.reply_as("flywheel", to, body)
    }

    fn reply_as(&self, sender: &str, to: i64, body: &str) -> i64 {
        let new = NewPost {
            sender: sender.to_string(),
            addressee: None,
            kind: PostKind::Reply,
            ticket: None,
            reply_to: Some(to),
            body: body.to_string(),
        };
        self.store.new_post(&new).unwrap().id
    }

    /// Press Summarise on `topic`: the job it started.
    fn press(&self, topic: i64) -> i64 {
        match self.store.press_summary(topic, LIMITS).unwrap() {
            Pressed::Started(view) => view.pending.unwrap(),
            other => panic!("the press started nothing: {other:?}"),
        }
    }
}

#[test]
fn a_job_that_succeeds_stores_its_text_cut_to_600_bytes_and_charges_what_it_used() {
    let h = Harness::new();
    let topic = h.note("Should the cap be daily?");
    let reply = h.reply(topic, "Yes, by UTC day.");
    h.press(topic);
    let long = "The owner asked about the cap. ".repeat(40);
    h.jobs.script_text(
        JobKind::Summarise,
        JobState::Succeeded,
        JobOutput::None,
        &format!("{long}\nSTATUS: DONE\n"),
    );
    h.jobs.use_tokens(Some(300));
    h.tick();
    let [spec] = h.jobs.started().try_into().unwrap();
    assert_eq!(spec.kind, JobKind::Summarise);
    assert_eq!(spec.ticket, TicketId(0));
    assert!(spec.brief.contains("Should the cap be daily?"));
    assert!(
        spec.brief
            .contains("### flywheel (reply)\n\nYes, by UTC day.")
    );
    assert!(h.store.topic_summary(topic).unwrap().pending.is_some());

    h.tick();
    let view = h.store.topic_summary(topic).unwrap();
    let text = view.text.unwrap();
    assert!(text.len() <= 600 && text.starts_with("The owner asked"));
    assert!(!text.contains("STATUS"));
    assert_eq!(
        (view.upto, view.pending, view.error),
        (Some(reply), None, None)
    );
    assert_eq!(h.store.summary_tokens_today().unwrap(), 300);
}

#[test]
fn a_failed_job_leaves_the_stored_summary_and_says_why() {
    let h = Harness::new();
    let topic = h.note("A thread");
    h.press(topic);
    h.jobs.script_text(
        JobKind::Summarise,
        JobState::Succeeded,
        JobOutput::None,
        "First summary.\nSTATUS: DONE",
    );
    h.tick();
    h.tick();
    h.reply(topic, "Something new");
    h.press(topic);
    h.jobs
        .script(JobKind::Summarise, JobState::Failed, JobOutput::None);
    // A job that reports no usage counts as its whole reserve.
    h.jobs.use_tokens(None);
    h.tick();
    h.tick();
    let view = h.store.topic_summary(topic).unwrap();
    assert_eq!(view.text.as_deref(), Some("First summary."));
    assert_eq!(view.upto, Some(topic));
    assert_eq!(view.pending, None);
    assert_eq!(view.error.as_deref(), Some("the job failed"));
    assert_eq!(
        h.store.summary_tokens_today().unwrap(),
        100 + LIMITS.reserve
    );
}

#[test]
fn a_job_that_reaches_its_reserve_is_stopped_and_two_spend_at_most_two_reserves() {
    let h = Harness::new();
    let first = h.note("One thread");
    let second = h.note("Another thread");
    h.press(first);
    h.press(second);
    h.jobs.hold(true);
    h.tick();
    assert_eq!(h.jobs.started().len(), 2);
    // Under the reserve: both run on.
    h.jobs.use_tokens(Some(LIMITS.reserve - 1));
    h.tick();
    assert!(h.jobs.stopped().is_empty());
    assert_eq!(h.store.live_summary_jobs().unwrap().len(), 2);
    // Each reaches its reserve.
    h.jobs.use_tokens(Some(LIMITS.reserve));
    h.tick();
    assert_eq!(h.jobs.stopped().len(), 2);
    assert!(h.store.live_summary_jobs().unwrap().is_empty());
    for topic in [first, second] {
        let view = h.store.topic_summary(topic).unwrap();
        assert_eq!(view.text, None);
        assert!(view.error.unwrap().contains("reserve of 1000"));
    }
    assert_eq!(h.store.summary_tokens_today().unwrap(), 2 * LIMITS.reserve);
}

#[test]
fn a_job_stopped_at_its_reserve_is_charged_what_it_reported_by_the_time_it_stopped() {
    let h = Harness::new();
    let topic = h.note("One thread");
    h.press(topic);
    h.jobs.hold(true);
    h.tick();
    // 1000 at the poll, 1200 once its supervisor stopped.
    h.jobs.use_tokens(Some(LIMITS.reserve));
    h.jobs.use_tokens_after_stop(Some(LIMITS.reserve + 200));
    h.tick();
    assert_eq!(h.jobs.stopped().len(), 1);
    assert_eq!(
        h.store.summary_tokens_today().unwrap(),
        LIMITS.reserve + 200
    );
}

#[test]
fn a_job_that_overran_its_reserve_between_polls_is_charged_what_it_used() {
    let h = Harness::new();
    let topic = h.note("One thread");
    h.press(topic);
    h.jobs.hold(true);
    h.tick();
    h.jobs.use_tokens(Some(LIMITS.reserve * 5));
    h.tick();
    assert_eq!(h.store.summary_tokens_today().unwrap(), 5 * LIMITS.reserve);
}

#[test]
fn a_job_that_ends_at_or_past_its_reserve_fails_and_keeps_the_old_summary() {
    let h = Harness::new();
    let topic = h.note("A thread");
    h.press(topic);
    h.jobs.script_text(
        JobKind::Summarise,
        JobState::Succeeded,
        JobOutput::None,
        "Old summary.\nSTATUS: DONE",
    );
    h.jobs.use_tokens(Some(10));
    h.tick();
    h.tick();
    h.reply(topic, "Something new");
    h.press(topic);
    h.jobs.script_text(
        JobKind::Summarise,
        JobState::Succeeded,
        JobOutput::None,
        "Overspent summary.\nSTATUS: DONE",
    );
    // It finished between two polls, having used 5 reserves.
    h.jobs.use_tokens(Some(LIMITS.reserve * 5));
    h.tick();
    h.tick();
    let view = h.store.topic_summary(topic).unwrap();
    assert_eq!(view.text.as_deref(), Some("Old summary."));
    assert!(view.error.unwrap().contains("reserve of 1000"));
    assert_eq!(
        h.store.summary_tokens_today().unwrap(),
        10 + 5 * LIMITS.reserve
    );
}

#[test]
fn a_launch_whose_stop_fails_stays_pending_until_the_stop_is_confirmed() {
    let h = Harness::new();
    let topic = h.note("A thread");
    h.press(topic);
    h.jobs.fail_next_start(true);
    h.jobs.fail_next_stop();
    h.tick();
    // The launch error and the failed stop leave the job fenced: a press
    // joins it, and no second job starts.
    let view = h.store.topic_summary(topic).unwrap();
    assert!(view.pending.is_some() && view.error.is_none());
    assert!(matches!(
        h.store.press_summary(topic, LIMITS).unwrap(),
        Pressed::Joined(_)
    ));
    assert_eq!(h.store.live_summary_jobs().unwrap().len(), 1);
    assert!(h.jobs.stopped().is_empty());
}

#[test]
fn a_launch_that_never_started_is_stopped_on_a_later_tick_and_then_fails() {
    let h = Harness::new();
    let topic = h.note("A thread");
    h.press(topic);
    h.jobs.fail_next_start(false);
    h.jobs.fail_next_stop();
    h.tick();
    assert!(h.store.topic_summary(topic).unwrap().pending.is_some());
    h.tick();
    assert_eq!(h.jobs.stopped().len(), 1);
    let view = h.store.topic_summary(topic).unwrap();
    assert_eq!(
        (view.pending, view.error.as_deref()),
        (None, Some("the job never started"))
    );
}

#[test]
fn a_job_that_cannot_start_fails_and_keeps_its_reserve() {
    let h = Harness::new();
    let topic = h.note("A thread");
    h.press(topic);
    h.jobs.fail_next_start(false);
    h.tick();
    let view = h.store.topic_summary(topic).unwrap();
    assert!(view.error.unwrap().starts_with("the job could not start"));
    assert_eq!(view.pending, None);
    assert_eq!(h.store.summary_tokens_today().unwrap(), LIMITS.reserve);
}

#[test]
fn the_brief_gives_a_question_its_context_options_arguments_and_recommendation() {
    let h = Harness::new();
    let topic = h.note("The root");
    let question = serde_json::json!({
        "topic": "yard", "keep_list": false,
        "title": "Which approach should we take?",
        "context": ["Two weeks left"],
        "options": [
            {"key": "A", "label": "Ship now", "recommended": true,
             "for": ["Fast"], "against": ["Rough"]},
            {"key": "B", "label": "Wait", "recommended": false,
             "for": ["Polished"], "against": ["Late"]}
        ],
        "recommendation": "A, because time is short"
    });
    let new = NewPost {
        sender: "flywheel".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Question,
        ticket: None,
        reply_to: Some(topic),
        body: question.to_string(),
    };
    let asked = h.store.new_post(&new).unwrap().id;
    let text = brief(&h.store, topic, asked).unwrap().text;
    for part in [
        "Which approach should we take?",
        "- Two weeks left",
        "Option A: Ship now (recommended)",
        "- For: Fast",
        "- Against: Rough",
        "Option B: Wait",
        "- For: Polished",
        "Recommendation: A, because time is short",
    ] {
        assert!(text.contains(part), "{part} missing from {text}");
    }
}

#[test]
fn the_brief_keeps_the_root_and_the_newest_posts_that_fit() {
    let h = Harness::new();
    let topic = h.note("The root");
    let filler = "x".repeat(6000);
    for _ in 0..12 {
        h.reply_as("owner", topic, &filler);
    }
    let last = h.reply(topic, "The newest");
    let text = brief(&h.store, topic, last).unwrap().text;
    assert!(text.starts_with("### owner (note)\n\nThe root"));
    assert!(text.contains("earlier posts are left out"));
    assert!(text.trim_end().ends_with("The newest"));
    assert!(text.len() <= BRIEF_MAX_BYTES);
}

#[test]
fn a_long_post_is_sent_whole_and_the_summary_covers_it() {
    let h = Harness::new();
    let topic = h.note("The root");
    let long = format!("{} Decision: ship it.", "x".repeat(9000));
    let last = h.reply_as("owner", topic, &long);
    let brief = brief(&h.store, topic, last).unwrap();
    assert!(brief.text.contains("Decision: ship it."));
    assert_eq!(brief.covered, last);
}

#[test]
fn a_newest_post_too_long_to_send_leaves_the_summary_stale() {
    let h = Harness::new();
    let topic = h.note("The root");
    let last = h.reply_as("owner", topic, &"x".repeat(BRIEF_MAX_BYTES));
    assert_eq!(brief(&h.store, topic, last).unwrap().covered, topic);
    let job = h.press(topic);
    h.jobs.script_text(
        JobKind::Summarise,
        JobState::Succeeded,
        JobOutput::None,
        "A summary\nSTATUS: DONE\n",
    );
    h.jobs.use_tokens(Some(300));
    h.tick();
    h.tick();
    let view = h.store.topic_summary(topic).unwrap();
    assert_eq!((view.upto, view.pending), (Some(topic), None));
    assert!(matches!(
        h.store.press_summary(topic, LIMITS).unwrap(),
        Pressed::Started(_)
    ));
    assert!(job > 0);
}
