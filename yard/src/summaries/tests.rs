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
    // Each reports far past its reserve.
    h.jobs.use_tokens(Some(LIMITS.reserve * 5));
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
fn the_brief_keeps_the_root_and_the_newest_posts_that_fit() {
    let h = Harness::new();
    let topic = h.note("The root");
    let filler = "x".repeat(6000);
    for _ in 0..12 {
        h.reply_as("owner", topic, &filler);
    }
    let last = h.reply(topic, "The newest");
    let text = brief(&h.store, topic, last).unwrap();
    assert!(text.starts_with("### owner (note)\n\nThe root"));
    assert!(text.contains("earlier posts are left out"));
    assert!(text.trim_end().ends_with("The newest"));
    assert!(text.len() <= BRIEF_MAX_BYTES);
}
