//! `POST /api/app-reports` through a socket (console-api.md, "The app's
//! reports").

use super::passkey::{Authenticator, enrolled_in, request};
use super::writes::root;
use super::*;
use crate::store::{PostKind, YARDD};

const PATH: &str = "/api/app-reports";

/// A role that starts activations, with a daily budget.
const ROLE: &str = "charter = \"charter.md\"\n\
    model = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\n\
    max_tokens_per_day = 1000000\n";

/// A console whose `[console] app_reports` is `named`, over roles that yard
/// starts, with the owner signed in.
fn console(name: &str, named: Option<&str>) -> (World, Authenticator) {
    let world = world_with_signed_writes(name, false);
    let mut config = (*world.live.get()).clone();
    let role: crate::config::Role = toml::from_str(ROLE).unwrap();
    config.roles = Some(
        ["surveyor", "flywheel"]
            .map(|name| (name.to_string(), role.clone()))
            .into(),
    );
    config.console.as_mut().unwrap().app_reports = named.map(str::to_string);
    world.live.replace(config, world.live.file());
    enrolled_in(world)
}

/// `body` posted to [`PATH`], in `session` when there is one.
fn send(world: &World, session: Option<&str>, body: &str) -> (String, Value) {
    let answer = request(world.addr, session, "POST", PATH, body, None);
    let value = serde_json::from_str(super::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

fn report(id: &str, text: &str) -> String {
    json!({"id": id, "text": text}).to_string()
}

/// The id the next post takes, so two calls with no post between them differ
/// by one.
fn marker(world: &World) -> i64 {
    root(world, "owner", "surveyor", PostKind::Post, "marker")
}

#[test]
fn app_speed_requires_a_session_and_rejects_unbounded_or_unknown_data() {
    let (world, phone) = console("app-speed", None);
    let day = world.store.today().date();
    let summary = json!({"day": day, "device": "iphone", "app_version": "1.2", "system_version": "18.0", "figures": {"app.start_ms.median": {"value": 120.0, "samples": 10}}});
    let send_speed = |session: Option<&str>, body: &str| {
        let reply = request(world.addr, session, "POST", "/api/app-speed", body, None);
        status(&reply).to_string()
    };
    assert_eq!(send_speed(None, &summary.to_string()), "401");
    let session = Some(phone.session.as_str());
    assert_eq!(send_speed(session, &summary.to_string()), "200");
    assert_eq!(send_speed(session, &summary.to_string()), "200");
    let trends = world.store.speed_trends().unwrap();
    let trend = trends
        .iter()
        .find(|t| t.name == "app.start_ms.median")
        .unwrap();
    assert_eq!(trend.days.len(), 1);
    assert_eq!(trend.days[0].value, Some(120.0));
    assert_eq!(trend.days[0].samples, 10);
    let mut corrected = summary.clone();
    corrected["figures"]["app.start_ms.median"]["value"] = json!(140.0);
    assert_eq!(send_speed(session, &corrected.to_string()), "200");
    let mut mac = summary.clone();
    mac["device"] = json!("mac");
    assert_eq!(send_speed(session, &mac.to_string()), "200");
    let trends = world.store.speed_trends().unwrap();
    assert_eq!(
        trends
            .iter()
            .filter(|t| t.name == "app.start_ms.median")
            .count(),
        2
    );
    let mut bad = summary.clone();
    bad["figures"] = json!({"private.title": {"value": 1, "samples": 1}});
    assert_eq!(send_speed(session, &bad.to_string()), "400");
    // Apple's reports give no percentile, slowest or battery level.
    for name in [
        "app.launch_ms.p95",
        "app.hang_ms.max",
        "app.memory_bytes.median",
        "app.cpu_ms.max",
        "app.hang_ms.from_1",
        "app.battery_percent.total",
    ] {
        bad["figures"] = json!({name: {"value": 1, "samples": 1}});
        assert_eq!(send_speed(session, &bad.to_string()), "400", "{name}");
    }
    bad = summary.clone();
    bad["system_version"] = json!("private device name");
    assert_eq!(send_speed(session, &bad.to_string()), "400");
    bad = summary.clone();
    bad["app_version"] = json!("x".repeat(17000));
    assert_eq!(send_speed(session, &bad.to_string()), "413");
    let trends = world.store.speed_trends().unwrap();
    assert_eq!(
        trends
            .iter()
            .find(|t| t.name == "app.start_ms.median" && t.device == "iphone")
            .unwrap()
            .days[0]
            .value,
        Some(140.0)
    );
}

/// The figures of Apple's reports are taken, and one report makes a whole reading.
#[test]
fn app_speed_takes_the_figures_of_apples_reports() {
    let (world, phone) = console("app-speed-system", None);
    let bands = [0, 250, 500, 1000, 2000, 5000, 9000];
    let mut figures = json!({
        "app.cpu_ms.total": {"value": 1500.5, "samples": 1},
        "app.memory_bytes.peak": {"value": 300e6, "samples": 1},
        "app.animation_hitch.ratio": {"value": 2.5, "samples": 1},
    });
    for kind in ["launch_ms", "hang_ms"] {
        figures[format!("app.{kind}.count")] = json!({"value": 4, "samples": 4});
        for band in bands {
            figures[format!("app.{kind}.from_{band}")] = json!({"value": 0, "samples": 4});
        }
    }
    let summary = json!({"day": world.store.today().date(), "device": "iphone", "app_version": "1.2", "system_version": "26.0", "figures": figures});
    let reply = request(
        world.addr,
        Some(phone.session.as_str()),
        "POST",
        "/api/app-speed",
        &summary.to_string(),
        None,
    );
    assert_eq!(status(&reply), "200", "{reply}");
    let trends = world.store.speed_trends().unwrap();
    let whole: Vec<_> = trends
        .iter()
        .filter(|t| !t.days[0].few)
        .map(|t| (t.name.as_str(), t.days[0].value))
        .collect();
    assert_eq!(trends.len(), 19);
    assert_eq!(
        whole,
        [
            ("app.animation_hitch.ratio", Some(2.5)),
            ("app.cpu_ms.total", Some(1500.5)),
            ("app.memory_bytes.peak", Some(300e6)),
        ]
    );
}

#[test]
fn a_report_is_yardds_thread_that_wakes_the_role_and_asks_nothing_of_the_owner() {
    let (world, phone) = console("app-report", Some("flywheel"));
    let session = Some(phone.session.as_str());
    let (status, value) = send(&world, session, &report("r1", "The app panicked."));
    assert_eq!(status, "200", "{value}");

    let id = value["topic"].as_i64().unwrap();
    let post = world.store.post(id).unwrap();
    assert_eq!(
        (
            post.sender.as_str(),
            post.addressee.as_str(),
            post.kind,
            post.topic,
        ),
        (YARDD, "flywheel", PostKind::Post, None)
    );
    assert_eq!(
        post.body,
        "Automatic report from the app\n\nThe app panicked."
    );
    let made = world.store.owner_answer_of(post.clone()).unwrap();
    assert_eq!(made.passkey, None, "not recorded as the owner's write");
    let woken = world.store.activations(Some("flywheel"), None).unwrap();
    assert_eq!(woken.len(), 1, "{woken:?}");
    assert_eq!(woken[0].subject, format!("topic:{id}"));

    assert!(
        crate::push::notice_for(&world.store, &post)
            .unwrap()
            .is_none()
    );
    let needs = request(world.addr, session, "GET", "/api/needs-you", "", None);
    let needs: Value = serde_json::from_str(super::body(&needs)).unwrap();
    assert_eq!(needs["topics"], json!([]), "{needs}");

    // The owner reads it and replies; the reply goes to the app's role, not
    // to whoever reads the owner's replies to `yardd`'s other posts.
    let path = format!("/api/topics/{id}/reply");
    let answer = request(
        world.addr,
        session,
        "POST",
        &path,
        r#"{"text": "look into it"}"#,
        None,
    );
    let reply: Value = serde_json::from_str(super::body(&answer)).unwrap();
    let reply = world.store.post(reply["post"].as_i64().unwrap()).unwrap();
    assert_eq!(reply.tags, ["flywheel"]);
}

#[test]
fn a_report_reading_yes_answers_no_open_question() {
    let (world, phone) = console("app-report-yes", Some("flywheel"));
    let asked = json!({"topic": "Old backups", "keep_list": true,
        "title": "May I delete them?", "context": [], "options": [],
        "recommendation": "Yes."})
    .to_string();
    let question = root(&world, "switchyard", "owner", PostKind::Question, &asked);
    let (status, value) = send(&world, Some(&phone.session), &report("r1", "yes"));
    assert_eq!(status, "200", "{value}");
    assert!(world.store.topic(question).unwrap().replies.is_empty());
    let needs = request(
        world.addr,
        Some(&phone.session),
        "GET",
        "/api/needs-you",
        "",
        None,
    );
    let needs: Value = serde_json::from_str(super::body(&needs)).unwrap();
    assert_eq!(needs["topics"][0]["id"], question, "{needs}");
}

#[test]
fn the_same_id_twice_makes_one_post() {
    let (world, phone) = console("app-report-twice", Some("flywheel"));
    let session = Some(phone.session.as_str());
    let before = marker(&world);
    let (_, first) = send(&world, session, &report("r1", "The app panicked."));
    let (status, again) = send(&world, session, &report("r1", "The app panicked."));
    assert_eq!(status, "200", "{again}");
    assert_eq!(again["topic"], first["topic"]);
    let between = marker(&world);
    assert_eq!(between, before + 2, "one post between the markers");
    let (_, other) = send(&world, session, &report("r2", "The app panicked."));
    assert_ne!(other["topic"], first["topic"]);
    assert_eq!(marker(&world), between + 2);
}

#[test]
fn a_report_with_no_session_a_bad_body_or_no_role_set_makes_no_post() {
    let (world, phone) = console("app-report-refused", Some("flywheel"));
    let session = Some(phone.session.as_str());
    let before = marker(&world);
    let (status, _) = send(&world, None, &report("r1", "gone"));
    assert_eq!(status, "401");
    for body in [
        report("", "gone"),
        report(&"x".repeat(65), "gone"),
        report("r1", "  "),
        // The route sets the sender and picks the role.
        r#"{"id": "r1", "text": "gone", "sender": "owner"}"#.to_string(),
        r#"{"id": "r1", "text": "gone", "to": "surveyor"}"#.to_string(),
    ] {
        let (status, value) = send(&world, session, &body);
        assert_eq!(status, "400", "{body}: {value}");
    }
    assert_eq!(marker(&world), before + 1, "nothing written");

    let (world, phone) = console("app-report-unset", None);
    let before = marker(&world);
    let (status, value) = send(&world, Some(&phone.session), &report("r1", "gone"));
    assert_eq!(status, "409", "{value}");
    assert!(
        value["error"]
            .as_str()
            .unwrap()
            .contains("[console] app_reports"),
        "{value}"
    );
    assert_eq!(marker(&world), before + 1, "nothing written");
}
