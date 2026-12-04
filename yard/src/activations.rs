//! `yardd`'s activation engine (`docs/design/roles.md`, sections 3 and 5;
//! ticket R5). On each tick it ends the running activations whose job
//! ended, was asked to stop or ran past `activation_max_minutes`, then
//! starts the queued ones the store says may start: it builds each brief,
//! records it, and starts the job as kind `activation` on `[service] host`.
//! What starts and how one ended are the store's rules
//! ([`Store::startable_activations`], [`Store::end_activation`]).

use std::path::Path;
use std::time::Duration;

use crate::config::Config;
use crate::ports::job_runner::{ActivationJob, JobHandle, JobKind, JobRunner, JobSpec, JobState};
use crate::store::{Activation, Ended, Exit, Started, Store, StoreError, Subject, TicketKind};
use crate::types::{TicketId, Tier};

/// One pass: end what ended, then start what may start. Returns the ids
/// started. A row that cannot be ended or started is logged and left for
/// the next tick; a start that fails ends the row `failed`.
pub fn tick(store: &Store, config: &Config, jobs: &dyn JobRunner) -> Result<Vec<i64>, StoreError> {
    for row in store.running_activations()? {
        if let Err(error) = end_if_over(store, config, jobs, &row) {
            eprintln!("yardd: ending activation A-{}: {error}", row.id);
        }
    }
    let mut started = Vec::new();
    for row in store.startable_activations()? {
        match start(store, config, jobs, &row) {
            Ok(()) => started.push(row.id),
            Err(error) => {
                eprintln!("yardd: starting activation A-{}: {error}", row.id);
                store.end_activation(row.id, Exit::Job { succeeded: false }, &Ended::default())?;
            }
        }
    }
    Ok(started)
}

/// End `row` when it was asked to stop, ran out of time, or its job ended.
fn end_if_over(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
) -> Result<(), String> {
    let key = row.job_key();
    let max_ms = config.role(&row.role).activation_max_minutes as i64 * 60_000;
    let over = row
        .started_at
        .is_some_and(|started| store.now().0 - started.0 >= max_ms);
    let cut = match (row.stop_requested_at.is_some(), over) {
        (true, _) => Some(Exit::Stopped),
        (false, true) => Some(Exit::Timeout),
        (false, false) => None,
    };
    if let Some(exit) = cut {
        jobs.stop(&key).map_err(|error| error.to_string())?;
        let ended = handle(jobs, row)
            .ok()
            .flatten()
            .and_then(|handle| read(jobs, &handle).ok())
            .unwrap_or_default();
        store
            .end_activation(row.id, exit, &ended)
            .map_err(|error| error.to_string())?;
        return Ok(());
    }
    let Some(handle) = handle(jobs, row).map_err(|error| error.to_string())? else {
        // Marked running but never started: the start crashed.
        store
            .end_activation(row.id, Exit::Job { succeeded: false }, &Ended::default())
            .map_err(|error| error.to_string())?;
        return Ok(());
    };
    let Some(state) = jobs
        .wait_for(&handle, Duration::ZERO)
        .map_err(|error| error.to_string())?
    else {
        return Ok(());
    };
    let ended = read(jobs, &handle).unwrap_or_default();
    let exit = Exit::Job {
        succeeded: state == JobState::Succeeded,
    };
    store
        .end_activation(row.id, exit, &ended)
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn handle(jobs: &dyn JobRunner, row: &Activation) -> Result<Option<JobHandle>, String> {
    match &row.handle {
        Some(handle) => Ok(Some(JobHandle(handle.clone()))),
        None => jobs.find(&row.job_key()).map_err(|error| error.to_string()),
    }
}

/// What the job reported: its log, its total and its usage.
fn read(jobs: &dyn JobRunner, handle: &JobHandle) -> Result<Ended, String> {
    let result = jobs.result(handle).map_err(|error| error.to_string())?;
    Ok(Ended {
        log: Some(result.log),
        tokens: result.tokens,
        tokens_in: result.usage.input_tokens,
        tokens_out: result.usage.output_tokens,
        cache_read: result.usage.cache_read_tokens,
        cache_write: result.usage.cache_write_tokens,
    })
}

/// Build `row`'s brief, record it with the row running, and start its job.
fn start(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    row: &Activation,
) -> Result<(), String> {
    let role = config.role(&row.role);
    let charter_path = role
        .charter
        .as_ref()
        .ok_or_else(|| format!("[roles.{}] names no charter", row.role))?;
    let model = role
        .model
        .as_ref()
        .and_then(|step| step.get(Tier::Normal).first())
        .ok_or_else(|| format!("[roles.{}] names no model", row.role))?;
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let preamble = read(&config.jobs.briefs.join(crate::brief::PREAMBLE_FILE))?;
    let charter = read(charter_path)?;
    let subject = Subject::parse(&row.subject).map_err(|error| error.to_string())?;
    let brief = crate::brief::build(store, &row.role, &role, subject, &preamble, &charter)
        .map_err(|error| error.to_string())?;
    let text = brief.text();
    let effort = model.effort.as_ref().or(role.effort.as_ref());
    let name = match effort {
        Some(effort) => format!("{}:{effort}", model.model),
        None => model.model.clone(),
    };
    let key = row.job_key();
    let applied = brief
        .lessons_always
        .iter()
        .chain(&brief.lessons_applied)
        .copied()
        .collect();
    store
        .mark_running(
            row.id,
            &Started {
                key: key.clone(),
                model: Some(name.clone()),
                family: Some(model.family.clone()),
                brief_bytes: text.len(),
                stable_bytes: brief.stable_bytes,
                stable_hash: brief.stable_hash(),
                lessons_applied: applied,
                lessons_left_out: brief.lessons_left_out.clone(),
            },
        )
        .map_err(|error| error.to_string())?;
    let spec = JobSpec {
        ticket: row.ticket.unwrap_or(TicketId(0)),
        ticket_kind: TicketKind::Task,
        kind: JobKind::Activation,
        worktree: charter_path
            .parent()
            .map_or_else(|| config.jobs.state.clone(), Path::to_path_buf),
        brief: text,
        // An activation's brief is not a ticket's text: nothing to pin.
        revision: 0,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: Some(ActivationJob {
            id: row.id,
            model: name,
            // The engine stops it at `activation_max_minutes`; the
            // supervisor's limit, a minute later, holds while yardd is down.
            timeout_ms: (role.activation_max_minutes + 1) * 60_000,
        }),
    };
    let handle = jobs.start(&key, &spec).map_err(|error| error.to_string())?;
    store
        .set_activation_handle(row.id, &handle.0)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ports::clock::fake::FakeClock;
    use crate::ports::job_runner::JobOutput;
    use crate::ports::job_runner::fake::FakeJobRunner;
    use crate::store::testing::ticket;
    use crate::store::{
        ActivationState, EndReason, LessonKind, NewLesson, NewPost, PostFilter, PostKind,
    };

    const ROLE: &str = "flywheel";
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    struct Harness {
        store: Store,
        clock: Arc<FakeClock>,
        config: Config,
        jobs: FakeJobRunner,
    }

    impl Harness {
        fn tick(&self) -> Vec<i64> {
            tick(&self.store, &self.config, &self.jobs).unwrap()
        }

        fn rows(&self) -> Vec<Activation> {
            let mut rows = self.store.activations(None, None).unwrap();
            rows.reverse();
            rows
        }

        fn row(&self, id: i64) -> Activation {
            self.store.activation(id).unwrap()
        }

        fn post(&self, sender: &str, to: &str, kind: PostKind, reply_to: Option<i64>) -> i64 {
            let new = NewPost {
                sender: sender.to_string(),
                addressee: reply_to.is_none().then(|| to.to_string()),
                kind,
                ticket: None,
                reply_to,
                body: "hello".to_string(),
            };
            self.store.new_post(&new).unwrap().id
        }

        fn alerts(&self) -> Vec<String> {
            let filter = PostFilter {
                addressee: "owner",
                after: 0,
                kind: Some(PostKind::Alert),
                open_questions: false,
            };
            self.store
                .read_posts(&filter)
                .unwrap()
                .into_iter()
                .filter(|post| post.kind == PostKind::Alert)
                .map(|post| post.body)
                .collect()
        }

        fn park(&self, ticket: TicketId) -> i64 {
            let payload = json!({"step": "build", "reason": "job_failed"});
            self.store
                .append_event(ticket, "parked", &payload)
                .unwrap()
                .seq
        }
    }

    /// A store and config where `flywheel` activates with `role` added to
    /// its table.
    fn harness(role: &str) -> Harness {
        let charter = std::env::temp_dir().join(format!(
            "yard-activation-charter-{}-{:?}.md",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&charter, "# Flywheel\n\nLand tickets.\n").unwrap();
        let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let text = crate::config::testing::text("yard.db").replacen(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
            1,
        ) + &format!(
            "\n[roles.{ROLE}]\ncharter = {:?}\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n{role}\n",
            charter.display().to_string()
        );
        let config = Config::parse(&text, Path::new("")).unwrap();
        let clock = Arc::new(FakeClock::new(crate::types::Timestamp(1_000)));
        let store = Store::in_memory(clock.clone())
            .unwrap()
            .with_routing(config.park_routing());
        Harness {
            store,
            clock,
            config,
            jobs: FakeJobRunner::new(),
        }
    }

    #[test]
    fn a_topic_opened_to_the_role_starts_one_its_reply_and_close_settle() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Note, None);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(
            (row.subject.as_str(), row.state),
            (format!("topic:{root}").as_str(), ActivationState::Queued)
        );
        assert_eq!(h.tick(), vec![row.id]);
        let [spec] = h.jobs.started().try_into().unwrap();
        assert_eq!(spec.kind, JobKind::Activation);
        let job = spec.activation.unwrap();
        assert_eq!((job.id, job.model.as_str()), (row.id, "model-a:medium"));
        assert!(spec.brief.contains(&format!("Settle topic P-{root}")));
        let running = h.row(row.id);
        assert_eq!(running.state, ActivationState::Running);
        assert_eq!(running.key.as_deref(), Some(row.job_key().as_str()));
        // The job's session replies and closes the topic.
        h.post(ROLE, "", PostKind::Reply, Some(root));
        h.store.close_topic(root, ROLE, Some("done")).unwrap();
        assert!(h.tick().is_empty());
        let ended = h.row(row.id);
        assert_eq!(ended.end_reason, Some(EndReason::Settled));
        assert_eq!(h.rows().len(), 1, "a settled activation starts nothing");
    }

    #[test]
    fn an_owners_note_starts_a_post_activation_its_reply_settles() {
        let h = harness("");
        let note = h.post("owner", ROLE, PostKind::Note, None);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("post:{note}"));
        assert!(row.uncapped);
        h.tick();
        h.post(ROLE, "", PostKind::Reply, Some(note));
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
        assert_eq!(h.rows().len(), 1);
    }

    #[test]
    fn starting_records_the_brief_and_marks_its_lessons_applied() {
        let h = harness("");
        let evidence = h.post("owner", "surveyor", PostKind::Note, None);
        let new = NewLesson {
            role: ROLE.to_string(),
            kind: LessonKind::Fact,
            scopes: vec!["always".to_string()],
            evidence: format!("P-{evidence}"),
            text: "quote every URL in zsh".to_string(),
            replaces: None,
        };
        let lesson = h.store.add_lesson(&new, 8000).unwrap().id;
        h.post("surveyor", ROLE, PostKind::Note, None);
        let [id] = h.tick().try_into().unwrap();
        let row = h.row(id);
        assert_eq!(row.lessons_applied, vec![lesson]);
        let lesson = h.store.lesson(lesson).unwrap();
        assert_eq!(lesson.last_applied_activation, Some(id));
        assert_eq!(lesson.last_applied_at, row.started_at);
        assert!(row.brief_bytes.unwrap() > row.stable_bytes.unwrap());
        assert_eq!(row.stable_hash.as_ref().map(String::len), Some(64));
    }

    #[test]
    fn two_activations_on_different_subjects_share_the_stable_part() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Note, None);
        h.post("owner", ROLE, PostKind::Note, None);
        let [one, two] = h.tick().try_into().unwrap();
        let (one, two) = (h.row(one), h.row(two));
        assert_ne!(one.subject, two.subject);
        assert_eq!(one.stable_bytes, two.stable_bytes);
        assert_eq!(one.stable_hash, two.stable_hash);
    }

    #[test]
    fn two_parks_on_one_ticket_run_in_turn_and_two_tickets_run_together() {
        let h = harness("");
        let (t1, t2) = (
            ticket(&h.store, "one", &[]).id,
            ticket(&h.store, "two", &[]).id,
        );
        h.park(t1);
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.park(t1);
        h.park(t2);
        let [a, b, c] = h.rows().try_into().unwrap();
        assert_eq!(
            (a.ticket, b.ticket, c.ticket),
            (Some(t1), Some(t1), Some(t2))
        );
        assert_eq!(h.tick(), vec![a.id, c.id]);
        assert_eq!(h.row(b.id).state, ActivationState::Queued);
        // The first ends (its park was released), then the second starts;
        // the park on the other ticket is still there, so it restarts.
        let next = h.tick();
        assert_eq!(next[0], b.id);
        assert_eq!(h.row(a.id).end_reason, Some(EndReason::Settled));
        assert_eq!(h.row(next[1]).retry_of, Some(c.id));
    }

    #[test]
    fn max_parallel_holds_the_rest_queued() {
        let h = harness("max_parallel = 1");
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Note, None);
        h.post("switchyard", ROLE, PostKind::Note, None);
        assert_eq!(h.tick().len(), 1);
        assert!(h.tick().is_empty());
        h.jobs.hold(false);
        assert_eq!(h.tick().len(), 1);
    }

    #[test]
    fn an_unsettled_end_starts_once_more_then_alerts_the_owner() {
        let h = harness("");
        h.post("surveyor", ROLE, PostKind::Note, None);
        let [first] = h.tick().try_into().unwrap();
        // The job exits without posting: the role still owes.
        let [second] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.row(second).retry_of, Some(first));
        assert!(h.tick().is_empty());
        assert_eq!(h.row(second).end_reason, Some(EndReason::Unsettled));
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains(&format!("A-{second}")) && alert.contains("twice"));
        assert!(h.tick().is_empty());
        assert_eq!(h.rows().len(), 2);
    }

    #[test]
    fn a_failed_job_ends_failed_and_a_topic_the_other_side_owes_ends_waiting() {
        let h = harness("");
        let root = h.post("surveyor", ROLE, PostKind::Note, None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        let [first] = h.tick().try_into().unwrap();
        let [second] = h.tick().try_into().unwrap();
        assert_eq!(h.row(first).end_reason, Some(EndReason::Failed));
        h.post(ROLE, "", PostKind::Reply, Some(root));
        h.tick();
        assert_eq!(h.row(second).end_reason, Some(EndReason::Waiting));
        assert!(h.alerts().is_empty());
    }

    #[test]
    fn activation_max_minutes_stops_the_job_as_timeout() {
        let h = harness("activation_max_minutes = 10");
        h.jobs.hold(true);
        h.post("surveyor", ROLE, PostKind::Note, None);
        let [id] = h.tick().try_into().unwrap();
        h.clock.advance(Duration::from_secs(9 * 60));
        h.tick();
        assert_eq!(h.row(id).state, ActivationState::Running);
        h.clock.advance(Duration::from_secs(60));
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).end_reason, Some(EndReason::Timeout));
        assert_eq!(h.jobs.stopped(), vec![h.row(id).job_key()]);
        assert_eq!(h.row(restart).retry_of, Some(id));
    }

    #[test]
    fn stop_ends_it_stopped_with_no_restart_and_a_later_event_starts_one() {
        let h = harness("");
        h.jobs.hold(true);
        let root = h.post("surveyor", ROLE, PostKind::Note, None);
        let [id] = h.tick().try_into().unwrap();
        h.store.stop_activation(id).unwrap();
        assert!(h.tick().is_empty());
        let row = h.row(id);
        assert_eq!(row.end_reason, Some(EndReason::Stopped));
        assert_eq!(h.jobs.stopped(), vec![row.job_key()]);
        assert!(h.alerts().is_empty());
        assert_eq!(h.rows().len(), 1);
        h.post("surveyor", "", PostKind::Reply, Some(root));
        let [next] = h.rows()[1..].to_vec().try_into().unwrap();
        assert_eq!(
            (next.subject, next.retry_of),
            (format!("topic:{root}"), None)
        );
    }

    #[test]
    fn the_cap_holds_at_the_sum_counting_no_usage_as_zero() {
        let h = harness("max_tokens_per_day = 100");
        h.jobs.use_tokens(None);
        h.post("surveyor", ROLE, PostKind::Note, None);
        let [first] = h.tick().try_into().unwrap();
        h.store.stop_activation(first).unwrap();
        h.tick();
        let row = h.row(first);
        assert_eq!(
            (row.tokens, row.usage.as_deref()),
            (Some(0), Some("unknown"))
        );
        h.jobs.use_tokens(Some(100));
        h.post("switchyard", ROLE, PostKind::Note, None);
        let [second] = h.tick().try_into().unwrap();
        h.store.stop_activation(second).unwrap();
        h.tick();
        assert_eq!(h.row(second).tokens, Some(100));
        assert_eq!(h.store.activation_tokens_today(ROLE).unwrap(), 100);
        let held = h.post("surveyor", ROLE, PostKind::Question, None);
        assert!(h.tick().is_empty());
        let [last] = h.rows()[2..].to_vec().try_into().unwrap();
        assert_eq!(
            (last.subject, last.state),
            (format!("topic:{held}"), ActivationState::Queued)
        );
        let [alert] = h.alerts().try_into().unwrap();
        assert!(alert.contains("100 tokens") && alert.contains("max_tokens_per_day of 100"));
    }

    #[test]
    fn the_day_turning_releases_held_starts_and_the_owner_is_alerted_once() {
        let h = harness("max_tokens_per_day = 100\nmax_parallel = 4");
        h.post("surveyor", ROLE, PostKind::Note, None);
        let [first] = h.tick().try_into().unwrap();
        h.store.stop_activation(first).unwrap();
        h.tick();
        let (t1, t2) = (
            ticket(&h.store, "one", &[]).id,
            ticket(&h.store, "two", &[]).id,
        );
        h.park(t1);
        h.store.append_event(t1, "unparked", &json!({})).unwrap();
        h.park(t1);
        h.park(t2);
        assert!(h.tick().is_empty());
        assert!(h.tick().is_empty());
        assert_eq!(h.alerts().len(), 1, "one alert for three held starts");
        // The owner's own note is never held.
        let note = h.post("owner", ROLE, PostKind::Note, None);
        let [started] = h.tick().try_into().unwrap();
        assert_eq!(h.row(started).subject, format!("post:{note}"));
        h.post(ROLE, "", PostKind::Reply, Some(note));
        assert!(h.tick().is_empty());
        assert_eq!(h.row(started).end_reason, Some(EndReason::Settled));
        h.jobs.use_tokens(Some(10));
        h.clock.advance(DAY);
        let parks: Vec<Activation> = h
            .rows()
            .into_iter()
            .filter(|row| row.subject.starts_with("park:"))
            .collect();
        // Queued order, one at a time per ticket.
        assert_eq!(h.tick(), vec![parks[0].id, parks[2].id]);
        assert_eq!(h.tick()[0], parks[1].id);
    }

    #[test]
    fn a_park_starts_one_activation_and_a_reply_in_its_topic_starts_no_second() {
        let h = harness("");
        h.jobs.hold(true);
        let t1 = ticket(&h.store, "one", &[]).id;
        let seq = h.park(t1);
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("park:{seq}"));
        h.tick();
        let topic = h.store.parks().unwrap()[0].topic;
        h.post("owner", "", PostKind::Reply, Some(topic));
        h.post(ROLE, "", PostKind::Reply, Some(topic));
        let [row] = h.rows().try_into().unwrap();
        assert!(row.again);
        // It ends unsettled with the park still there: one restart.
        h.jobs.hold(false);
        let [restart] = h.tick().try_into().unwrap();
        assert_eq!(h.row(restart).subject, format!("park:{seq}"));
    }

    #[test]
    fn a_wake_on_match_settles_on_a_clean_exit_and_retries_a_crash_once() {
        let h = harness("wake_on = [\"ticket:*:merged\"]");
        let t1 = ticket(&h.store, "one", &[]).id;
        let merged = h
            .store
            .append_event(t1, "merge.done", &json!({}))
            .unwrap()
            .seq;
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(
            (row.subject, row.ticket),
            (format!("due:E-{merged}"), Some(t1))
        );
        h.tick();
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
        let t2 = ticket(&h.store, "two", &[]).id;
        h.store.append_event(t2, "merge.done", &json!({})).unwrap();
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        h.jobs
            .script(JobKind::Activation, JobState::Failed, JobOutput::None);
        let [crashed] = h.tick().try_into().unwrap();
        let [retry] = h.tick().try_into().unwrap();
        assert_eq!(h.row(crashed).end_reason, Some(EndReason::Unsettled));
        h.tick();
        assert_eq!(h.row(retry).end_reason, Some(EndReason::Unsettled));
        assert_eq!(h.alerts().len(), 1);
    }

    #[test]
    fn a_new_ticket_wakes_a_role_with_ticket_new() {
        let h = harness("wake_on = [\"ticket:*:new\"]");
        let t1 = ticket(&h.store, "one", &[]).id;
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("due:t-{}", t1.0));
        let [id] = h.tick().try_into().unwrap();
        assert!(h.jobs.started()[0].brief.contains("What woke you"));
        assert_eq!(id, row.id);
    }

    #[test]
    fn a_fired_commitment_starts_a_due_activation() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let commitment = h
            .store
            .add_commitment(
                ROLE,
                &format!("ticket:{t1}:merged"),
                "file the follow-up",
                30,
            )
            .unwrap();
        h.store.append_event(t1, "merge.done", &json!({})).unwrap();
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(
            (row.subject, row.ticket),
            (format!("due:{}", commitment.id), Some(t1))
        );
        h.tick();
        h.store
            .close_commitment(
                commitment.id,
                crate::store::CommitmentState::Done,
                Some("filed"),
            )
            .unwrap();
        h.tick();
        assert_eq!(h.row(row.id).end_reason, Some(EndReason::Settled));
    }

    #[test]
    fn a_reply_in_an_attached_topic_starts_nothing_until_the_heartbeat_is_stale() {
        let h = harness("attach_stale_secs = 60");
        let root = h.post("owner", "surveyor", PostKind::Note, None);
        h.store.attach_topic(root, ROLE).unwrap();
        let tagged = h.store.new_post_tagged(
            &NewPost {
                sender: "owner".to_string(),
                addressee: None,
                kind: PostKind::Reply,
                ticket: None,
                reply_to: Some(root),
                body: "over to you".to_string(),
            },
            &[ROLE.to_string()],
            &[],
        );
        tagged.unwrap();
        assert!(h.rows().is_empty());
        let refused = h.store.attach_topic(root, "switchyard").unwrap_err();
        assert!(refused.to_string().contains(ROLE));
        h.clock.advance(Duration::from_secs(61));
        h.post("owner", "", PostKind::Reply, Some(root));
        let [row] = h.rows().try_into().unwrap();
        assert_eq!(row.subject, format!("topic:{root}"));
    }

    #[test]
    fn a_returning_park_carries_the_earlier_activations_and_keeps_the_stable_part() {
        let h = harness("");
        let t1 = ticket(&h.store, "one", &[]).id;
        let long = "x".repeat(2_000);
        for text in ["first final text", long.as_str()] {
            h.jobs.script_text(
                JobKind::Activation,
                JobState::Succeeded,
                JobOutput::None,
                text,
            );
            h.park(t1);
            let [id] = h.tick().try_into().unwrap();
            h.store.stop_activation(id).unwrap();
            h.tick();
            h.store.append_event(t1, "unparked", &json!({})).unwrap();
        }
        let earlier: Vec<i64> = h.rows().iter().map(|row| row.id).collect();
        h.park(t1);
        let [id] = h.tick().try_into().unwrap();
        let brief = &h.jobs.started()[2].brief;
        for earlier in &earlier {
            assert!(brief.contains(&format!("- A-{earlier} (park:")), "{brief}");
        }
        let newest = format!("A-{}'s final text:\n", earlier[1]);
        let at = brief.find(&newest).unwrap() + newest.len();
        let shown = brief[at..].split("\n\n").next().unwrap();
        assert!(shown.len() <= 1_500 && shown.starts_with("xxx"), "{shown}");
        assert!(!brief.contains("first final text"));
        let rows: Vec<Activation> = [earlier[0], id].map(|id| h.row(id)).to_vec();
        assert_eq!(rows[0].stable_hash, rows[1].stable_hash);
        assert_eq!(rows[0].stable_bytes, rows[1].stable_bytes);
    }
}
