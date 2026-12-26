//! A role's `prompt_cache` (roles.md section 1) through the engine: what a
//! start gives its job and records, and how long the next turn finds the
//! earlier one's cache warm, the setting reloaded in between or not.

use super::standup::{OTHER, improve_settled, opens, turn, two};
use super::*;
use crate::store::second_review::SecondReviewAsk;
use crate::store::{NewPost, OWNER};

#[test]
fn a_start_carries_the_roles_tools_to_its_job() {
    for (setting, expected) in [
        ("", None),
        (
            "tools = [\"Bash\", \"WebFetch\"]\n",
            Some(vec!["Bash".to_string(), "WebFetch".to_string()]),
        ),
    ] {
        let h = harness(setting);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [_] = h.tick().try_into().unwrap();
        let [spec] = h.jobs.started().try_into().unwrap();
        assert_eq!(spec.activation.unwrap().role_tools, expected);
    }
}

#[test]
fn wake_cache_applies_without_wake_models_and_records_reason() {
    let mut h = harness("");
    let parsed = crate::config::testing::parse(
        &(crate::config::testing::full("yard.db")
            + &format!("\n[roles.{ROLE}.wake_cache]\npost = \"5m\"\ntopic = \"1h\"\n")),
        Path::new(""),
    )
    .unwrap();
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .wake_cache = parsed.role(ROLE).wake_cache;
    let note = h.post("owner", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    assert_eq!(h.row(id).wake_reason.as_deref(), Some("post"));
    assert_eq!(h.row(id).prompt_cache.as_deref(), Some("5m"));
    h.post(ROLE, "", PostKind::Post, Some(note));
    h.tick();
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [topic] = h.tick().try_into().unwrap();
    assert_eq!(h.row(topic).wake_reason.as_deref(), Some("topic"));
    assert_eq!(h.row(topic).prompt_cache.as_deref(), Some("1h"));
}

const MINUTE: Duration = Duration::from_secs(60);

/// Every key at five minutes, over the role's default of an hour.
const ALL_FIVE: &str = "wake_cache.reminder = \"5m\"\nwake_cache.alert = \"5m\"\n\
    wake_cache.status = \"5m\"\nwake_cache.post = \"5m\"\nwake_cache.topic = \"5m\"\n\
    wake_cache.wake_on = \"5m\"\nwake_cache.park.job_failed = \"5m\"\n";

#[track_caller]
fn assert_cache(h: &Harness, id: i64, reason: &str, lifetime: &str) {
    let row = h.row(id);
    assert_eq!(row.wake_reason.as_deref(), Some(reason));
    assert_eq!(row.prompt_cache.as_deref(), Some(lifetime));
}

/// The park's recorded lifetime judges the post's resume ten minutes later,
/// and the new run records the post's own value, resumed or fresh.
#[test]
fn a_resume_under_wake_cache_is_judged_by_the_earlier_runs_lifetime() {
    for (park, post, resumed) in [("5m", "1h", false), ("1h", "5m", true)] {
        let h = harness(&format!(
            "wake_cache.park.job_failed = \"{park}\"\nwake_cache.post = \"{post}\"\n"
        ));
        h.jobs.resumable();
        let t = ticket(&h.store, "one", &[]).id;
        // Over the resume limit: only a warm cache resumes.
        h.jobs.use_usage(Usage {
            last_context: Some(200_000),
            ..Usage::default()
        });
        let earlier = h.settled_park(t);
        assert_cache(&h, earlier, "park.job_failed", park);
        h.jobs.use_usage(Usage::default());
        h.clock.advance(MINUTE * 10);
        h.post_on(OWNER, ROLE, t);
        h.jobs.hold(true);
        let [id] = h.tick().try_into().unwrap();
        assert_eq!(h.row(id).resumed, resumed, "{park} then {post}");
        assert_eq!(h.jobs.resumed().len(), usize::from(resumed));
        assert_cache(&h, id, "post", post);
    }
}

/// `topic` left out is the role's `prompt_cache`, not `post`'s value.
#[test]
fn an_omitted_topic_key_does_not_fall_back_to_post() {
    let h = harness("wake_cache.post = \"5m\"\n");
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    assert_cache(&h, id, "topic", "1h");
}

#[test]
fn a_second_review_alert_has_no_key_and_a_reply_in_its_thread_is_a_topic() {
    for late in [false, true] {
        let h = harness(ALL_FIVE);
        let t = ticket(&h.store, "one", &[]).id;
        let ask = SecondReviewAsk {
            ticket: t,
            title: "one",
            pr: None,
            head: "abc123",
            paths: &[],
            check: &[".github/workflows/ci.yml".to_string()],
            role: ROLE,
        };
        let alert = match late {
            false => h.store.second_review_alert(&ask),
            true => h.store.second_review_late_alert(&ask),
        }
        .unwrap()
        .unwrap();
        let [id] = h.tick().try_into().unwrap();
        assert_cache(&h, id, "second_review", "1h");
        // The alert stays open: let its run and the restart end.
        h.tick();
        h.tick();
        h.clock.advance(MINUTE);
        h.post(OWNER, ROLE, PostKind::Post, Some(alert.id));
        let [reply] = h.tick().try_into().unwrap();
        assert_eq!(h.row(reply).subject, format!("topic:{}", alert.id));
        assert_cache(&h, reply, "topic", "5m");
    }
}

/// An answer or decision wakes under its own post, and is still the thread's.
#[test]
fn an_owners_answer_or_decision_inside_a_thread_takes_the_topic_key() {
    for reply in [PostKind::Answer, PostKind::Decision] {
        let h = harness("wake_cache.post = \"5m\"\nwake_cache.topic = \"1h\"\n");
        let root = h.post(ROLE, "owner", PostKind::Question, None);
        h.tick();
        let new = NewPost {
            sender: OWNER.to_string(),
            addressee: Some(ROLE.to_string()),
            kind: reply,
            ticket: None,
            reply_to: Some(root),
            body: "text".to_string(),
        };
        let id = h.store.new_post(&new).unwrap().id;
        let [run] = h.tick().try_into().unwrap();
        assert_eq!(h.row(run).subject, format!("post:{id}"), "{reply:?}");
        assert_cache(&h, run, "topic", "1h");
    }
}

/// With two roles the improve runs are stamped with the tick's stand-up.
/// Neither they nor the stand-up turn has a key.
#[test]
fn an_improve_run_and_a_standup_turn_record_their_own_reason_and_take_no_key() {
    let mut h = two(ALL_FIVE);
    let run = improve_settled(&mut h, Duration::ZERO);
    assert!(h.row(run).standup.is_some());
    assert_cache(&h, run, "improve", "1h");
    let root = opens(&h, MINUTE);
    assert_cache(&h, turn(&h, OTHER, root.id).id, "standup", "1h");
}

/// A model on another harness ignores the table, whichever key is set.
#[test]
fn wake_cache_is_ignored_on_another_harness() {
    let mut h = harness("wake_cache.topic = \"5m\"\n");
    let text = format!(
        "{}\n[roles.{ROLE}]\nmodel = {{ model = \"fiber/role-model\", family = \"family-a\" }}\n",
        crate::config::testing::full("yard.db")
    );
    let listed = crate::config::testing::parse(&text, Path::new(""))
        .unwrap()
        .role(ROLE);
    let roles = h.config.roles.as_mut().unwrap();
    roles.get_mut(ROLE).unwrap().model = listed.model;
    h.post("surveyor", ROLE, PostKind::Post, None);
    let [id] = h.tick().try_into().unwrap();
    let [spec] = h.jobs.started().try_into().unwrap();
    assert_eq!(spec.activation.unwrap().prompt_cache, None);
    assert_eq!(h.row(id).wake_reason.as_deref(), Some("topic"));
    assert_eq!(h.row(id).prompt_cache, None);
}

/// A reload that sets `role`'s `prompt_cache`.
fn reload(h: &mut Harness, role: &str, setting: Option<&str>) {
    let roles = h.config.roles.as_mut().unwrap();
    roles.get_mut(role).unwrap().prompt_cache = setting.map(str::to_string);
}

/// The role's setting reaches the job and the row of an activation picked
/// onto Claude Code, `1h` when unset; one picked onto another harness has
/// none, though the role sets the key for its Claude Code model.
#[test]
fn a_start_gives_the_job_and_the_row_the_roles_setting_on_claude_code_only() {
    let claude = "{ model = \"model-a\", family = \"family-a\" }";
    let fiber = "{ model = \"fiber/role-model\", family = \"family-a\" }";
    let mixed = format!("[{claude}, {fiber}]");
    let fiber_first = format!("[{fiber}, {claude}]");
    for (models, setting, recorded) in [
        (claude, None, Some("1h")),
        (claude, Some("1h"), Some("1h")),
        (claude, Some("5m"), Some("5m")),
        (mixed.as_str(), Some("5m"), Some("5m")),
        (fiber_first.as_str(), Some("5m"), None),
        (fiber, None, None),
    ] {
        let mut h = harness("");
        let text = format!(
            "{}\n[roles.{ROLE}]\nmodel = {models}\n",
            crate::config::testing::full("yard.db")
        );
        let listed = crate::config::testing::parse(&text, Path::new(""))
            .unwrap()
            .role(ROLE);
        let roles = h.config.roles.as_mut().unwrap();
        roles.get_mut(ROLE).unwrap().model = listed.model;
        reload(&mut h, ROLE, setting);
        h.post("surveyor", ROLE, PostKind::Post, None);
        let [id] = h.tick().try_into().unwrap();
        let [spec] = h.jobs.started().try_into().unwrap();
        let job = spec.activation.unwrap();
        let said = format!("{models} {setting:?}");
        assert_eq!(job.prompt_cache.as_deref(), recorded, "{said}");
        assert_eq!(h.row(id).prompt_cache.as_deref(), recorded, "{said}");
    }
}

/// Whether a park `minutes` after a settled one of 200,000 tokens, over the
/// resume limit, resumes its session: only while the cache is warm. The role
/// ran with `was`, was reloaded to `now`, and claude's `cache_ttl_minutes`
/// is `ttl`.
fn resumes(was: Option<&str>, now: Option<&str>, ttl: Option<u64>, minutes: u32) -> bool {
    let mut h = harness("");
    h.config
        .harness
        .get_mut("claude")
        .unwrap()
        .cache_ttl_minutes = ttl;
    reload(&mut h, ROLE, was);
    h.jobs.resumable();
    let t1 = ticket(&h.store, "one", &[]).id;
    h.jobs.use_usage(Usage {
        last_context: Some(200_000),
        ..Usage::default()
    });
    h.settled_park(t1);
    h.jobs.use_usage(Usage::default());
    reload(&mut h, ROLE, now);
    h.clock.advance(MINUTE * minutes);
    h.park(t1);
    h.jobs.hold(true);
    let [_] = h.tick().try_into().unwrap();
    h.jobs.resumed().len() == 1
}

/// D-1467-1: a resume is judged by what the last activation recorded.
#[test]
fn a_session_is_warm_for_the_lifetime_its_last_activation_recorded() {
    for now in [Some("5m"), Some("1h"), None] {
        assert!(resumes(Some("5m"), now, None, 4), "{now:?}");
        assert!(!resumes(Some("5m"), now, None, 6), "{now:?}");
    }
    for was in [Some("1h"), None] {
        assert!(resumes(was, Some("5m"), None, 59), "{was:?}");
        assert!(!resumes(was, Some("5m"), None, 61), "{was:?}");
    }
}

/// A role that sets no key, or `1h`, keeps claude's configured TTL, shorter
/// or longer than an hour; `5m` is five minutes whatever that is.
#[test]
fn a_role_without_five_minutes_keeps_the_harness_s_configured_ttl() {
    for setting in [None, Some("1h")] {
        assert!(resumes(setting, setting, Some(10), 9), "{setting:?}");
        assert!(!resumes(setting, setting, Some(10), 30), "{setting:?}");
        assert!(resumes(setting, setting, Some(120), 90), "{setting:?}");
    }
    assert!(!resumes(Some("5m"), Some("5m"), Some(120), 6));
}

/// D-1467-1: a stand-up turn goes on from its role's improve run only while
/// the cache that run recorded is warm, whatever the role sets by then.
#[test]
fn a_standup_turn_adopts_the_improve_run_for_the_lifetime_it_recorded() {
    for (was, now, minutes, adopts) in [
        (Some("5m"), Some("5m"), 4, true),
        (Some("5m"), Some("5m"), 6, false),
        (Some("5m"), Some("1h"), 4, true),
        (Some("5m"), Some("1h"), 6, false),
        (Some("1h"), Some("5m"), 6, true),
        (Some("1h"), Some("5m"), 59, true),
        (Some("1h"), Some("5m"), 61, false),
        (None, Some("5m"), 59, true),
    ] {
        let said = format!("{was:?} then {now:?}, {minutes} minutes");
        let mut h = two("");
        reload(&mut h, OTHER, was);
        let run = improve_settled(&mut h, Duration::ZERO);
        let recorded = h.row(run).prompt_cache;
        assert_eq!(recorded.as_deref(), was.or(Some("1h")), "{said}");
        reload(&mut h, OTHER, now);
        let root = opens(&h, MINUTE * minutes);
        let row = turn(&h, OTHER, root.id);
        assert_eq!(row.resumed, adopts, "{said}");
        assert_eq!(row.resumes, adopts.then_some(run), "{said}");
        assert_eq!(h.jobs.resumed().len(), usize::from(adopts), "{said}");
    }
}
