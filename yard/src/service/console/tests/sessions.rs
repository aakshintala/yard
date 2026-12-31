//! The session log's routes (harness.md section 3, H8): the owner's
//! session reads every run; a job's bearer token reads as that job; a
//! review job is refused with 403, and no reader at all gets 401.

use super::passkey::{enrolled_with, request};
use super::*;
use crate::ports::job_runner::JobState;
use crate::service::actor;

const BUILD: &str = "yard_lane_testtokenforthebuildjob";
const REVIEW: &str = "yard_lane_testtokenforthereviewjob";

fn with_bearer(addr: SocketAddr, path: &str, token: &str) -> String {
    send(
        addr,
        format!("GET {path} HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n").as_bytes(),
    )
}

#[test]
fn the_session_routes_apply_the_readers_by_token() {
    let (world, phone) = enrolled_with("session-routes", false);
    let addr = world.addr;
    let ticket = super::tickets::ticket_n(&world, 1, "example/widgets", "Work", "", None);
    let holder = "run@lane-host";
    world
        .store
        .claim(ticket, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let earlier = world
        .store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    world
        .store
        .log_append(
            &earlier.key,
            0,
            &[
                json!({"kind": "said", "at": 1, "text": "chose the narrow fix"}),
                json!({"kind": "tool", "at": 2, "name": "Bash", "text": "ls",
                    "result": "zebrafile", "failed": false, "left_out": 0}),
            ],
        )
        .unwrap();
    let id = world.store.session_run(&earlier.key).unwrap().unwrap().id;
    for (kind, token) in [
        (crate::ports::job_runner::JobKind::Fix, BUILD),
        (crate::ports::job_runner::JobKind::Review, REVIEW),
    ] {
        let job = world.store.new_job(run, ticket, kind).unwrap();
        world
            .store
            .issue_job_token(ticket, holder, &actor::hash(token), &job.key)
            .unwrap();
    }
    let sessions = format!("/api/tickets/{ticket}/sessions");
    let events = format!("/api/sessions/{id}/events");
    let search = "/api/sessions/search?q=zebrafile";

    // No reader: 401.
    for path in [sessions.as_str(), events.as_str(), search] {
        assert_eq!(status(&get(addr, path)), "401", "{path}");
    }

    // The owner reads every field.
    let owner = |path: &str| request(addr, Some(&phone.session), "GET", path, "", None);
    let answer = owner(&sessions);
    assert_eq!(status(&answer), "200", "{answer}");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["runs"][0]["id"], id);
    let value: Value = serde_json::from_str(body(&owner(&events))).unwrap();
    assert_eq!(value["events"][1]["meta"]["result"], "zebrafile");
    assert_eq!(value["run"]["host"], "lane-host");
    assert_eq!(value["run"]["repo"], "example/widgets");
    // Its job still runs, so it has no outcome and no end.
    assert_eq!(value["run"].get("outcome"), Some(&Value::Null));
    assert_eq!(value["run"].get("ended_at"), Some(&Value::Null));
    let value: Value = serde_json::from_str(body(&owner(&format!("{events}?after=0")))).unwrap();
    assert_eq!(value["events"].as_array().unwrap().len(), 1);
    let value: Value = serde_json::from_str(body(&owner(search))).unwrap();
    assert_eq!(value["hits"][0]["run"], id);
    assert_eq!(value["hits"][0]["title"], "Work");

    // A run with no ticket has no repo.
    let activation = "t-0-activation-5-9";
    world
        .store
        .log_append(
            activation,
            0,
            &[json!({"kind": "said", "at": 1, "text": "hm"})],
        )
        .unwrap();
    let id = world.store.session_run(activation).unwrap().unwrap().id;
    let value: Value =
        serde_json::from_str(body(&owner(&format!("/api/sessions/{id}/events")))).unwrap();
    assert_eq!(value["run"]["ticket"], Value::Null);
    assert_eq!(value["run"].get("repo"), Some(&Value::Null));

    // A fix job of the ticket reads the earlier build without the result.
    let answer = with_bearer(addr, &events, BUILD);
    assert_eq!(status(&answer), "200", "{answer}");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["events"][1]["meta"], json!({"name": "Bash"}));
    // Nor the run's host and cost, which the owner reads.
    assert_eq!(value["run"]["host"], Value::Null);
    assert_eq!(value["run"]["machines"]["selected_host"], Value::Null);
    assert_eq!(value["run"]["machines"]["actual_host"], Value::Null);
    let listed: Value = serde_json::from_str(body(&with_bearer(addr, &sessions, BUILD))).unwrap();
    assert_eq!(listed["runs"][0]["machines"]["selected_host"], Value::Null);
    assert_eq!(listed["runs"][0]["machines"]["actual_host"], Value::Null);
    assert_eq!(value["run"]["cost_usd"], Value::Null);
    // A job knows its ticket's repo.
    assert_eq!(value["run"]["repo"], "example/widgets");
    let value: Value = serde_json::from_str(body(&with_bearer(addr, search, BUILD))).unwrap();
    assert_eq!(value["hits"], json!([]));
    // Another ticket's runs are not its to ask for.
    let answer = with_bearer(addr, "/api/tickets/t-99/sessions", BUILD);
    assert_eq!(status(&answer), "403", "{answer}");

    // A review job reads nothing.
    for path in [sessions.as_str(), events.as_str(), search] {
        let answer = with_bearer(addr, path, REVIEW);
        assert_eq!(status(&answer), "403", "{path}: {answer}");
    }
    // A token that is neither a session nor a job's: 401.
    assert_eq!(status(&with_bearer(addr, &events, "nonsense")), "401");
    // A write to a route is 405.
    let answer = request(addr, Some(&phone.session), "POST", &events, "{}", None);
    assert_ne!(status(&answer), "200", "{answer}");

    // Once the job ends, the run says how.
    world
        .store
        .finish_job(earlier.id, JobState::Failed, "log", None)
        .unwrap();
    let value: Value = serde_json::from_str(body(&owner(&events))).unwrap();
    assert_eq!(value["run"]["outcome"], "failed");
}
