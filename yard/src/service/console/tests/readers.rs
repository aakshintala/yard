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

/// The source of `console.rs` and of every module under `console/`, tests
/// apart: a read added in any of them is found, with no list of files.
fn console_sources() -> Vec<String> {
    fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if name != "tests" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs") && name != "tests.rs" {
                out.push(std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/service");
    let mut out = vec![std::fs::read_to_string(root.join("console.rs")).unwrap()];
    walk(&root.join("console"), &mut out);
    out
}

/// Every path the console's source builds a route from, with no list kept
/// by hand: each `"/api/..."` literal, and each `strip_prefix` literal
/// under `/api/` with a segment, and with a segment and each `strip_suffix`
/// literal, after it. A pattern route added to `Console::route` or a
/// module's own reads names its literals, so its path is derived here and
/// swept with no credential, whatever list it is on.
fn derived_routes() -> Vec<String> {
    let sources = console_sources();
    let (mut prefixes, mut suffixes) = (Vec::new(), Vec::new());
    for source in &sources {
        // Test code names paths the sweep need not.
        let source = source.split("#[cfg(test)]\nmod").next().unwrap_or(source);
        let literals = |marker: &str| -> Vec<String> {
            source
                .split(marker)
                .skip(1)
                .filter_map(|rest| rest.split('"').next().map(str::to_string))
                .collect()
        };
        for literal in literals("\"/api/") {
            // Prose and formats (`/api/tickets/{id}`) are not paths.
            if !literal.contains(['{', ' ', '<', '(']) && literal != "test/write" {
                prefixes.push(format!("/api/{}", literal.trim_end_matches('/')));
            }
        }
        suffixes.extend(
            literals("strip_suffix(\"")
                .into_iter()
                .filter(|s| s.starts_with('/')),
        );
    }
    let mut paths = Vec::new();
    for prefix in &prefixes {
        paths.push(prefix.clone());
        for segment in ["t-1", "1", "x"] {
            paths.push(format!("{prefix}/{segment}"));
            for suffix in &suffixes {
                paths.push(format!("{prefix}/{segment}{suffix}"));
                // Two dynamic segments, then a suffix.
                paths.push(format!("{prefix}/{segment}/x{suffix}"));
            }
            paths.push(format!("{prefix}/{segment}/x"));
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

#[test]
fn the_derived_sweep_names_the_pattern_routes_of_the_dispatch() {
    let derived = derived_routes();
    for path in [
        "/api/roles/x/activations",
        "/api/works/x/shelf",
        "/api/tickets/t-1/sessions",
        "/api/direct/x",
        "/api/inbox",
    ] {
        assert!(derived.iter().any(|d| d == path), "{path} not derived");
    }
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
        "/api/pictures/one?small=1",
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
    let mut all: Vec<String> = READS
        .iter()
        .chain(patterns.iter())
        .map(|path| path.to_string())
        .chain(derived_routes())
        .collect();
    all.sort();
    all.dedup();
    all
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

fn every_read_route_with_no_credential_is_401_sign_in(part: usize) {
    let world = world_with("readers-none", Duration::from_secs(5), Some(ORIGIN));
    let loopback = world.addr.to_string();
    let tailnet = "box.example.ts.net".to_string();
    let all = read_routes()
        .into_iter()
        .chain(SESSION_READS.iter().map(|p| p.to_string()));
    for (index, path) in all.enumerate() {
        if index % 4 != part {
            continue;
        }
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

/// Every path segment the console's source names: each part of a literal
/// that starts with `/`, with no placeholder or prose in it.
fn vocabulary() -> Vec<String> {
    let mut words = Vec::new();
    for source in console_sources() {
        let source = source.split("#[cfg(test)]\nmod").next().unwrap_or(&source);
        for rest in source.split("\"/").skip(1) {
            let literal = rest.split('"').next().unwrap_or("");
            for word in literal.split('/') {
                let plain = word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
                if plain && !word.is_empty() && word.len() < 40 {
                    words.push(word.to_string());
                }
            }
        }
    }
    words.sort();
    words.dedup();
    words
}

/// The read gate stands before the router, so it cannot depend on a route
/// existing: any `/api/` path, however a future route shapes it, is 401
/// with no credential. This sweeps shapes, not a list: every word the
/// console's source names, alone and crossed with every other and with a
/// ticket id, a number and a name, up to two dynamic segments and a
/// literal between them. A new read in any module is one such shape; a
/// route that opened itself before the gate would answer something else.
#[test]
fn every_api_path_shape_with_no_credential_is_401_sign_in() {
    let world = world_with("readers-shapes", Duration::from_secs(5), Some(ORIGIN));
    let words = vocabulary();
    assert!(
        [
            "inbox",
            "tickets",
            "roles",
            "activations",
            "shelf",
            "sessions"
        ]
        .iter()
        .all(|w| words.iter().any(|v| v == w)),
        "{words:?}"
    );
    let dynamic = ["t-1", "1", "x"];
    let mut paths: Vec<String> = vec!["/api/".into(), "/api/zz-new-read".into()];
    let all: Vec<&str> = words
        .iter()
        .map(String::as_str)
        .chain(dynamic.iter().copied())
        .collect();
    for a in &all {
        paths.push(format!("/api/{a}"));
        for b in &all {
            paths.push(format!("/api/{a}/{b}"));
        }
    }
    for a in &words {
        for d in dynamic {
            for c in &words {
                paths.push(format!("/api/{a}/{d}/{c}"));
                // A literal between two dynamic segments.
                paths.push(format!("/api/{a}/{d}/{c}/x"));
            }
        }
    }
    paths.sort();
    paths.dedup();
    assert!(paths.len() > 1000, "{}", paths.len());
    for path in &paths {
        let answer = get_as(&world, &world.addr.to_string(), path, "");
        refused(&answer, "401", "sign_in");
    }
}

fn the_owner_and_a_role_read_everything_and_a_job_only_its_session_log(part: usize) {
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
    for (index, path) in all.enumerate() {
        if index % 4 != part {
            continue;
        }
        // The owner's session, as a cookie or a bearer, and a running
        // activation's token pass the reader; what the route answers then
        // is its own (a 404 for a path no route has).
        for head in [&cookie, &owner_bearer, &role] {
            // The waiting words are not sealed: the owner's session alone.
            if path == "/api/push/waiting" && head == &role {
                refused(&get_as(&world, &host, &path, head), "403", "forbidden");
                continue;
            }
            let answer = get_as(&world, &host, &path, head);
            assert!(
                !["401", "403"].contains(&status(&answer)),
                "{head}{path}: {answer}"
            );
        }
        // A job's token is refused for its scope, not asked to sign in.
        if SESSION_READS.contains(&path.as_str())
            || crate::service::console::sessions::Route::of(&path).is_some()
        {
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

// Four named parts are required for each sweep; modulo assigns every route to
// exactly one part. Each part has its own server and credentials.
macro_rules! reader_parts {
    ($run:ident, $a:ident, $b:ident, $c:ident, $d:ident) => {
        reader_parts!(@part $run, $a, 0);
        reader_parts!(@part $run, $b, 1);
        reader_parts!(@part $run, $c, 2);
        reader_parts!(@part $run, $d, 3);
    };
    (@part $run:ident, $name:ident, $part:literal) => {
        #[test]
        fn $name() {
            $run($part);
        }
    };
}
reader_parts!(
    every_read_route_with_no_credential_is_401_sign_in,
    no_credential_part_0,
    no_credential_part_1,
    no_credential_part_2,
    no_credential_part_3
);
reader_parts!(
    the_owner_and_a_role_read_everything_and_a_job_only_its_session_log,
    reader_scope_part_0,
    reader_scope_part_1,
    reader_scope_part_2,
    reader_scope_part_3
);
