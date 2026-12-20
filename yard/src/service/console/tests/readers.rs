//! Every read under `/api/` wants a reader (t-1187, D-1187-1): no
//! credential is 401 `sign_in`, from loopback and from the tailnet origin;
//! a job's token is 403 `forbidden` beyond the session log; the owner's
//! session and a role's token read everything.

use super::*;
use crate::service::actor;

const ORIGIN: &str = "https://box.example.ts.net";
const LANE: &str = "yard_lane_testtokenforareaderlane";
const WORKER: &str = "yard_worker_testtokenforareader";
const ROLE: &str = "yard_role_testtokenforareader";

/// The session log's reads: they resolve their own reader, and a job's
/// token reaches them.
const SESSION_READS: [&str; 3] = [
    "/api/tickets/t-1/sessions",
    "/api/sessions/1/events",
    "/api/sessions/search",
];

/// Every `"/api/..."` literal the console's source names is a route, or a
/// prefix of one, that the sweep covers: a read route added to
/// `Console::route` with no path here fails this, so none is added unswept.
#[test]
fn the_sweep_covers_every_api_path_the_console_source_names() {
    let sources = [
        include_str!("../../console.rs"),
        include_str!("../sessions.rs"),
        include_str!("../files.rs"),
        include_str!("../push.rs"),
    ];
    let swept: Vec<String> = read_routes()
        .into_iter()
        .chain(SESSION_READS.iter().map(|p| p.to_string()))
        .collect();
    let mut missing = Vec::new();
    for source in sources {
        // Test code names paths the sweep need not.
        let source = source.split("#[cfg(test)]\nmod").next().unwrap_or(source);
        let mut rest = source;
        while let Some(at) = rest.find("\"/api/") {
            rest = &rest[at + 1..];
            let literal = &rest[..rest.find('"').unwrap_or(rest.len())];
            let literal = literal.trim_end_matches('/');
            // `/api/tickets/{id}/sessions`-style prose and formats are not paths.
            if literal.contains(['{', ' ', '<']) || literal == "/api/test/write" {
                continue;
            }
            if !swept.iter().any(|path| path.starts_with(literal)) {
                missing.push(literal.to_string());
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "paths the sweep misses: {missing:?}");
}

/// Every read route: [`READS`], and one path of each pattern route
/// [`Console::route`] reads at, with paths no route has.
fn read_routes() -> Vec<String> {
    let patterns = [
        "/api/tickets/t-1",
        "/api/topics/1",
        "/api/roles/flywheel",
        "/api/roles/flywheel/activations",
        "/api/direct/flywheel",
        "/api/permissions/1",
        "/api/general/shelf",
        "/api/works/fiber/shelf",
        "/api/picture",
        "/api/pictures/one",
        "/api/files",
        "/api/files/one",
        "/api/push",
        "/api/push/subscriptions",
        "/api/push/settings",
        "/api/push/test",
        "/api/files/blocked",
        "/api/actions/pause",
        "/api/nope",
        "/api/",
    ];
    READS
        .iter()
        .chain(patterns.iter())
        .map(|path| path.to_string())
        .collect()
}

fn get_as(world: &World, host: &str, path: &str, head: &str) -> String {
    send(
        world.addr,
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{head}\r\n").as_bytes(),
    )
}

fn refused(answer: &str, code: &str, error: &str) {
    assert_eq!(status(answer), code, "{answer}");
    let value: Value = serde_json::from_str(body(answer)).unwrap();
    assert_eq!(value["ok"], false, "{value}");
    assert_eq!(value["error"], error, "{value}");
}

#[test]
fn every_read_route_with_no_credential_is_401_sign_in() {
    let world = world_with("readers-none", Duration::from_secs(5), Some(ORIGIN));
    let loopback = world.addr.to_string();
    let tailnet = "box.example.ts.net".to_string();
    let all = read_routes()
        .into_iter()
        .chain(SESSION_READS.iter().map(|p| p.to_string()));
    for path in all {
        for host in [&loopback, &tailnet] {
            for method in ["GET", "HEAD"] {
                let answer = send(
                    world.addr,
                    format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
                );
                assert_eq!(status(&answer), "401", "{method} {host}{path}: {answer}");
                if method == "GET" {
                    refused(&answer, "401", "sign_in");
                }
            }
            // A session no store holds, or a token no store holds, is none.
            for head in [
                "Cookie: yard_session=gone\r\n",
                "Authorization: Bearer yard_lane_nosuchtoken\r\n",
            ] {
                refused(&get_as(&world, host, &path, head), "401", "sign_in");
            }
        }
    }
}

#[test]
fn the_owner_and_a_role_read_everything_and_a_job_only_its_session_log() {
    let world = world_with("readers-scope", Duration::from_secs(5), Some(ORIGIN));
    let ticket = super::tickets::ticket_n(&world, 1, "example/widgets", "Work", "", None);
    let holder = "run@lane-host";
    world
        .store
        .claim(ticket, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world
        .store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    world
        .store
        .issue_job_token(ticket, holder, &actor::hash(LANE), &job.key)
        .unwrap();
    let worker = crate::store::NewToken {
        identity: "worker:box".to_string(),
        hash: actor::hash(WORKER),
        scope: json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: Some(Timestamp(i64::MAX)),
    };
    world.store.issue_token(&worker, "owner").unwrap();
    let activation = crate::store::testing::running_activation(&world.store, "flywheel");
    world
        .store
        .issue_activation_token(
            activation,
            "flywheel",
            &actor::hash(ROLE),
            Timestamp(i64::MAX),
        )
        .unwrap();

    let cookie = format!("Cookie: yard_session={}\r\n", reader(&world));
    let role = format!("Authorization: Bearer {ROLE}\r\n");
    let owner_bearer = format!("Authorization: Bearer {}\r\n", reader(&world));
    let host = world.addr.to_string();
    let all = read_routes()
        .into_iter()
        .chain(SESSION_READS.iter().map(|p| p.to_string()));
    for path in all {
        // The owner's session, as a cookie or a bearer, and a running
        // activation's token pass the reader; what the route answers then
        // is its own (a 404 for a path no route has).
        for head in [&cookie, &owner_bearer, &role] {
            let answer = get_as(&world, &host, &path, head);
            assert!(
                !["401", "403"].contains(&status(&answer)),
                "{head}{path}: {answer}"
            );
        }
        // A job's token is refused for its scope, not asked to sign in.
        if SESSION_READS.contains(&path.as_str()) {
            continue;
        }
        for token in [LANE, WORKER] {
            let head = format!("Authorization: Bearer {token}\r\n");
            refused(&get_as(&world, &host, &path, &head), "403", "forbidden");
        }
    }
    // The owner's reads answer as before.
    assert_eq!(status(&get_as(&world, &host, "/api/inbox", &cookie)), "200");
    assert_eq!(status(&get_as(&world, &host, "/api/inbox", &role)), "200");

    // The session log keeps its own scope: the lane reads its ticket's runs.
    let sessions = format!("/api/tickets/{ticket}/sessions");
    let head = format!("Authorization: Bearer {LANE}\r\n");
    assert_eq!(status(&get_as(&world, &host, &sessions, &head)), "200");
}
