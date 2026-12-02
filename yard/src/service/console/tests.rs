use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::time::Instant;

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::store::{NewTicket, TicketKind};
use crate::types::Tier;

struct World {
    dir: PathBuf,
    addr: SocketAddr,
    store: Store,
    shared: Arc<Shared>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn world(name: &str, timeout: Duration) -> World {
    let dir = std::env::temp_dir().join(format!("yard-console-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::text("yard.db"), &dir).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = Console {
        config,
        clock,
        shared: shared.clone(),
        timeout,
    };
    std::thread::spawn(move || console.serve(listener));
    World {
        dir,
        addr,
        store,
        shared,
    }
}

/// Send `request` as is and read the whole answer.
fn send(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(request).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

fn get(addr: SocketAddr, path: &str) -> String {
    send(
        addr,
        format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes(),
    )
}

fn status(answer: &str) -> &str {
    answer.split(' ').nth(1).unwrap_or("")
}

fn header<'a>(answer: &'a str, name: &str) -> Option<&'a str> {
    let head = answer.split("\r\n\r\n").next().unwrap();
    head.split("\r\n").skip(1).find_map(|line| {
        let (key, value) = line.split_once(": ")?;
        key.eq_ignore_ascii_case(name).then_some(value)
    })
}

fn body(answer: &str) -> &str {
    answer.split_once("\r\n\r\n").unwrap().1
}

#[test]
fn the_page_and_its_files_are_served_with_their_types() {
    let world = world("files", Duration::from_secs(5));
    for (path, content_type, text) in [
        ("/", "text/html; charset=utf-8", INDEX),
        ("/app.js", "text/javascript; charset=utf-8", APP_JS),
        ("/app.css", "text/css; charset=utf-8", APP_CSS),
    ] {
        let answer = get(world.addr, path);
        assert_eq!(status(&answer), "200", "{path}");
        assert_eq!(header(&answer, "content-type"), Some(content_type));
        assert_eq!(body(&answer), text);
        assert_eq!(header(&answer, "connection"), Some("close"));
        assert_eq!(header(&answer, "x-content-type-options"), Some("nosniff"));
        let csp = header(&answer, "content-security-policy").unwrap();
        assert!(csp.starts_with("default-src 'self'"), "{csp}");
        assert_eq!(header(&answer, "cache-control"), None);
    }
    let head = send(world.addr, b"HEAD / HTTP/1.1\r\n\r\n");
    assert_eq!(status(&head), "200");
    assert_eq!(
        header(&head, "content-length"),
        Some(INDEX.len().to_string().as_str())
    );
    assert_eq!(body(&head), "");
    assert_eq!(status(&get(world.addr, "/fixtures/system.json")), "404");
}

/// Whether `ours` has the same field names as `fixture`, at every depth
/// where both have a value.
fn same_fields(ours: &Value, fixture: &Value, at: &str) {
    match (ours, fixture) {
        (Value::Object(ours), Value::Object(fixture)) => {
            let names =
                |map: &serde_json::Map<String, Value>| map.keys().cloned().collect::<Vec<_>>();
            assert_eq!(names(ours), names(fixture), "fields of {at}");
            for (name, value) in ours {
                same_fields(value, &fixture[name], &format!("{at}.{name}"));
            }
        }
        (Value::Array(ours), Value::Array(fixture)) => {
            if let (Some(ours), Some(fixture)) = (ours.first(), fixture.first()) {
                same_fields(ours, fixture, &format!("{at}[]"));
            }
        }
        _ => {}
    }
}

#[test]
fn api_system_reads_slots_claims_and_memory_with_the_fixtures_fields() {
    let world = world("system", Duration::from_secs(5));
    let new = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "A ticket".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let ticket = world.store.new_ticket(&new).unwrap().id;
    world
        .store
        .claim(ticket, &holder("lane-host"), Duration::from_secs(60))
        .unwrap();
    world.shared.slots.reserve("build-1", None);
    {
        let mut state = world.shared.lock();
        state.paused = true;
        state.red.insert("example/widgets".to_string());
    }
    let backups = world.dir.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    for name in ["yard-500.db", "yard-900.db", "other.db"] {
        std::fs::write(backups.join(name), "").unwrap();
    }

    let answer = get(world.addr, "/api/system");
    assert_eq!(status(&answer), "200");
    assert_eq!(header(&answer, "content-type"), Some("application/json"));
    assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    let fixture: Value =
        serde_json::from_str(include_str!("../../../console/fixtures/system.json")).unwrap();
    same_fields(&value, &fixture, "system");

    let host = &value["hosts"][0];
    assert_eq!(host["name"], "lane-host");
    assert_eq!(
        (
            &host["lanes"],
            &host["lanes_busy"],
            &host["builds"],
            &host["builds_busy"]
        ),
        (&json!(2), &json!(1), &json!(1), &json!(1))
    );
    assert_eq!(
        value["launching"],
        json!({"on": false, "paused_by": "owner"})
    );
    assert_eq!(
        value["mains"],
        json!([{"repo": "widgets", "state": "red", "note": null}])
    );
    assert_eq!(value["quota"], json!([]));
    assert_eq!(value["backup"]["last_at"], 900);
    assert_eq!(value["backup"]["nightly_at"], Value::Null);
}

#[test]
fn bad_requests_get_their_status() {
    let world = world("bad", Duration::from_secs(5));
    let answer = get(world.addr, "/nothing");
    assert_eq!(status(&answer), "404");
    let api = get(world.addr, "/api/nothing");
    assert_eq!(status(&api), "404");
    assert_eq!(header(&api, "cache-control"), Some("no-store"));
    assert_eq!(header(&api, "x-content-type-options"), Some("nosniff"));

    assert_eq!(status(&get(world.addr, "/../yard.db")), "400");
    assert_eq!(status(&get(world.addr, "/api/..%2f")), "400");

    let post = send(
        world.addr,
        b"POST /api/system HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert_eq!(status(&post), "405");
    assert_eq!(header(&post, "allow"), Some("GET, HEAD"));
    assert_eq!(
        status(&send(world.addr, b"DELETE / HTTP/1.1\r\n\r\n")),
        "405"
    );

    // 8200 bytes and no end of the head: over 8 KiB.
    let mut long = b"GET / HTTP/1.1\r\nX-Long: ".to_vec();
    long.resize(8200, b'a');
    assert_eq!(status(&send(world.addr, &long)), "431");

    let big = format!(
        "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY + 1
    );
    assert_eq!(status(&send(world.addr, big.as_bytes())), "413");
    let fits = format!(
        "GET / HTTP/1.1\r\nContent-Length: 10\r\n\r\n{}",
        "x".repeat(10)
    );
    assert_eq!(status(&send(world.addr, fits.as_bytes())), "200");

    assert_eq!(status(&send(world.addr, b"nonsense\r\n\r\n")), "400");
}

#[test]
fn a_silent_client_is_dropped_after_the_timeout_and_holds_nobody_up() {
    let world = world("silent", Duration::from_millis(300));
    let mut silent = TcpStream::connect(world.addr).unwrap();
    let started = Instant::now();
    assert_eq!(status(&get(world.addr, "/api/system")), "200");
    let mut rest = Vec::new();
    silent.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(250), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    let _ = silent.shutdown(Shutdown::Both);
}

#[test]
fn connections_over_the_cap_are_closed_unanswered() {
    let world = world("cap", Duration::from_secs(5));
    let held: Vec<TcpStream> = (0..MAX_CONNECTIONS)
        .map(|_| TcpStream::connect(world.addr).unwrap())
        .collect();
    // Let the server accept every held connection.
    std::thread::sleep(Duration::from_millis(200));
    let mut over = TcpStream::connect(world.addr).unwrap();
    let mut rest = Vec::new();
    let _ = over.read_to_end(&mut rest);
    assert!(rest.is_empty());
    drop(held);
    // The held connections end as dropped; their slots free.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(status(&get(world.addr, "/")), "200");
}
