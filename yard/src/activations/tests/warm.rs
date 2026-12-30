//! The requests that keep a role's fixed part cached (t-2267): when one is
//! sent, what it is given, and where it counts.

use super::*;
use crate::brief::{FIXED_CLOSE, FIXED_OPEN};
use crate::ports::job_runner::{JobSpec, JobState};
use crate::store::QuotaReading;

const MINUTE: Duration = Duration::from_secs(60);
const WARM: &str = "prompt_cache = \"5m\"\nkeep_cache_warm_minutes = 120\n";

/// One session of the role, ended now; the spec it was started with.
fn session(h: &Harness) -> JobSpec {
    let ticket = ticket(&h.store, "one", &[]).id;
    h.settled_park(ticket);
    h.jobs.started().pop().unwrap()
}

fn warm_ups(h: &Harness) -> Vec<JobSpec> {
    let mut specs = h.jobs.started();
    specs.retain(|spec| spec.activation.as_ref().unwrap().warm_up);
    specs
}

fn after(h: &Harness, minutes: u32) -> usize {
    h.clock.advance(MINUTE * minutes);
    h.tick();
    warm_ups(h).len()
}

#[test]
fn a_quiet_role_is_warmed_with_its_sessions_fixed_part() {
    let h = harness(&format!("{WARM}tools = [\"Bash\"]\n"));
    let real = session(&h);
    assert_eq!(after(&h, 4), 0, "used under four and a half minutes ago");
    assert_eq!(after(&h, 1), 1);
    let [warm] = warm_ups(&h).try_into().unwrap();

    let end = real.brief.find(FIXED_CLOSE).unwrap() + FIXED_CLOSE.len();
    assert!(warm.brief.starts_with(FIXED_OPEN));
    assert_eq!(
        warm.brief,
        format!("{}Reply with OK.\n", &real.brief[..end])
    );
    assert_eq!(warm.worktree, real.worktree);
    let (real, warm) = (real.activation.unwrap(), warm.activation.unwrap());
    assert_eq!(warm.model, real.model);
    assert_eq!(warm.role_tools, real.role_tools);
    assert_eq!(warm.compact_window_tokens, real.compact_window_tokens);
    assert_eq!(warm.prompt_cache.as_deref(), Some("5m"));
    assert_eq!(warm.token, "");
    let settings: serde_json::Value =
        serde_json::from_str(&warm.auto_mode_settings.unwrap()).unwrap();
    assert_eq!(settings["hooks"]["PreToolUse"][0]["matcher"], "*");
    // The hook itself blocks: Claude Code runs no tool on a status of 2.
    let command = settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str();
    let status = crate::testing::command("sh")
        .args(["-c", command.unwrap()])
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));

    // It is no activation, and its cost is kept apart.
    assert_eq!(h.rows().len(), 1);
    let days = h.store.warmup_days(&[ROLE], 2).unwrap();
    assert_eq!(days.iter().map(|day| day.sent).sum::<i64>(), 1);
    let line = crate::cli::warmup_line(&days[0]);
    assert!(line.starts_with("flywheel ") && line.contains(" cache warm-ups 1 failed 0 cost "));
    assert_eq!(h.store.cost_days(&[ROLE], 1).unwrap()[0].activations, 1);

    // The next one waits for another quiet spell.
    assert_eq!(after(&h, 1), 1);
    assert_eq!(after(&h, 4), 2);
}

#[test]
fn shared_members_warm_once_and_a_member_request_keeps_the_group_in_use() {
    let mut h = harness(WARM);
    let shared = h._dir.join("shared.md");
    std::fs::write(&shared, "Shared rules.\n").unwrap();
    let role = h.config.role(ROLE);
    h.config
        .roles
        .as_mut()
        .unwrap()
        .insert("other".into(), role);
    h.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec![ROLE.into(), "other".into()],
            charter: shared,
        },
    );
    set_up(&mut h, &[ROLE, "other"]);
    let real = session(&h);
    h.clock.advance(MINUTE * 4);
    h.post("owner", "other", PostKind::Post, None);
    h.tick();
    let other = h.jobs.started().last().unwrap().clone();
    h.tick();
    assert_eq!(after(&h, 1), 0, "other member used the shared entry");
    assert_eq!(after(&h, 5), 1, "one request for both members");
    let warm = warm_ups(&h).pop().unwrap();
    let end = real.brief.find(FIXED_CLOSE).unwrap() + FIXED_CLOSE.len();
    let other_end = other.brief.find(FIXED_CLOSE).unwrap() + FIXED_CLOSE.len();
    assert_eq!(&real.brief[..end], &other.brief[..other_end]);
    assert_eq!(
        warm.brief,
        format!("{}Reply with OK.\n", &real.brief[..end])
    );
    assert_eq!(after(&h, 5), 2, "one request in each quiet spell");
}

#[test]
fn a_model_only_the_owners_threads_name_is_warmed() {
    let mut h = harness(WARM);
    let text = "start = \"sonnet\"\n\
                sonnet = { model = \"claude-sonnet-t\", family = \"anthropic\" }\n";
    let role = h.config.roles.as_mut().unwrap().get_mut(ROLE).unwrap();
    role.owner_threads = Some(toml::from_str(text).unwrap());
    h.jobs.hold(true);
    h.post(crate::store::OWNER, ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let ran = h.row(id).model.unwrap();
    assert!(ran.starts_with("claude-sonnet-t"), "{ran}");
    let real = h.jobs.started().pop().unwrap().activation.unwrap();
    h.store
        .declare_activation_end(id, &crate::store::Declare::Settled, "Nothing owed.")
        .unwrap();
    let exit = Exit::Job { succeeded: true };
    h.store.end_activation(id, exit, &Ended::default()).unwrap();
    assert_eq!(after(&h, 5), 1);
    let [warm] = warm_ups(&h).try_into().unwrap();
    assert_eq!(warm.activation.unwrap().model, real.model);
}

#[test]
fn a_running_session_uses_the_cache_only_when_it_makes_a_request() {
    let h = harness(WARM);
    h.jobs.hold(true);
    h.park(ticket(&h.store, "one", &[]).id);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(after(&h, 4), 0, "started under four and a half minutes ago");
    let request = serde_json::json!({"kind": "usage", "at": h.store.now().0, "text": ""});
    h.store
        .log_append(&h.row(id).job_key(), 0, &[request])
        .unwrap();
    assert_eq!(after(&h, 4), 0, "a request four minutes ago");
    // A long command: the session still runs and asks the model nothing.
    assert_eq!(after(&h, 1), 1);
    assert_eq!(h.row(id).end_reason, None);
}

#[test]
fn warming_stops_when_the_window_after_the_last_session_ends() {
    let h = harness("prompt_cache = \"5m\"\nkeep_cache_warm_minutes = 10\n");
    session(&h);
    assert_eq!(after(&h, 5), 1);
    assert_eq!(after(&h, 6), 1);
}

#[test]
fn a_role_without_the_setting_or_the_five_minute_cache_is_not_warmed() {
    for setting in ["prompt_cache = \"5m\"\n", "keep_cache_warm_minutes = 60\n"] {
        let h = harness(setting);
        session(&h);
        assert_eq!(after(&h, 5), 0, "{setting}");
    }
}

#[test]
fn nothing_is_sent_while_the_allowance_is_short() {
    let h = harness(WARM);
    session(&h);
    h.clock.advance(MINUTE * 5);
    let reading = |status: &str| QuotaReading {
        provider: "model:model-a".to_string(),
        status: status.to_string(),
        left: Some(0),
        resets_at: None,
        at: h.store.now(),
        source: "feed".to_string(),
        service: None,
        label: None,
        period_minutes: None,
        left_hundredths: Some(0),
    };
    h.store.set_quota_reading(&reading("depleted")).unwrap();
    h.tick();
    assert!(warm_ups(&h).is_empty());
    h.store.set_quota_reading(&reading("healthy")).unwrap();
    h.tick();
    assert_eq!(warm_ups(&h).len(), 1);
}

#[test]
fn nothing_is_sent_while_activations_are_held() {
    let h = harness(WARM);
    session(&h);
    h.jobs.use_tokens(Some(0));
    h.fail(4);
    h.post("surveyor", ROLE, PostKind::Post, None);
    for _ in 0..3 {
        h.tick();
    }
    h.post("owner", ROLE, PostKind::Post, None);
    h.tick();
    h.tick();
    assert!(h.store.activations_held().unwrap());
    assert_eq!(after(&h, 5), 0);
}

#[test]
fn a_failed_request_is_dropped() {
    let h = harness(WARM);
    session(&h);
    h.jobs.fail_next_start(false);
    assert_eq!(after(&h, 5), 0);
    assert!(h.alerts().is_empty());
    assert!(!h.store.activations_held().unwrap());
    assert!(h.store.open_warmups().unwrap().is_empty());
    let [day] = h.store.warmup_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!((day.sent, day.failed), (1, 1));

    // One that runs and fails is recorded the same way.
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    assert_eq!(after(&h, 5), 1);
    h.tick();
    let [day] = h.store.warmup_days(&[ROLE], 1).unwrap().try_into().unwrap();
    assert_eq!((day.sent, day.failed), (2, 2));
    assert!(h.alerts().is_empty());
}

/// A remote worker's runner answers the wait itself with the failure.
#[test]
fn a_wait_that_could_not_build_the_remover_alerts_the_chief() {
    let h = harness(WARM);
    session(&h);
    assert_eq!(after(&h, 5), 1);
    let failed = crate::values::redact::RemoverFailed.to_string();
    h.jobs.lose_next_wait(&failed);
    h.tick();
    let posts = h.store.posts_since(crate::types::Timestamp(0)).unwrap();
    let alerts = posts
        .iter()
        .filter(|post| post.body.starts_with("Yard cannot remove secrets"));
    assert_eq!(alerts.count(), 1);
}
