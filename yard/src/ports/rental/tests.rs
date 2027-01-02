//! Contract tests against the in-memory port and a local HTTP server.
use super::{boat::Boat, fake::Fake, *};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

fn request() -> Make {
    Make {
        name: "check".into(),
        label: "unique".into(),
        size: "default".into(),
        disk_gb: None,
        key: "once".into(),
        deadline: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 120,
    }
}
fn shared(port: &dyn Rental, finish_stop: impl Fn(&str)) {
    let m = port.make(&request()).unwrap();
    assert_eq!(port.make(&request()).unwrap().id, m.id);
    assert_eq!(port.find("unique").unwrap().len(), 1);
    assert_eq!(port.read("missing"), Err(Failure::Gone));
    let limits = port.limits().unwrap();
    assert_eq!(limits.hours_remaining, Some(100.0));
    assert_eq!(port.longest_deadline(), Ok(Some(2_592_000)));
    assert_eq!(limits.period_end.as_deref(), Some("2027-01-01"));
    assert_eq!(port.price("small").unwrap(), Some(0.018));
    let price = port.price_details("small").unwrap();
    assert_eq!(price.hourly, Some(0.018));
    assert_eq!(price.stopped_monthly, Some(0.0));
    assert_eq!(price.plan.as_deref(), Some("$20 a month"));
    assert_eq!(port.facts().disk_retention_days, Some(14));
    assert_eq!(port.price("large").unwrap(), Some(0.072));
    assert_eq!(
        port.cost(&m.id, "2026-12-01", "2027-01-01").unwrap(),
        Some(0.0)
    );
    let completed = port
        .run(&m.id, "true", "user", Input::new(""), 600)
        .unwrap();
    assert_eq!(completed.state, CommandState::Exited);
    assert_eq!(completed.exit_code, Some(0));
    assert!(matches!(
        port.run(&m.id, "true", "user", Input::new(""), 601),
        Err(Failure::Refused(_))
    ));
    let process = port.start_command(&m.id, "echo test", "user").unwrap();
    assert_eq!(
        port.command(&m.id, process).unwrap().state,
        CommandState::Running
    );
    port.stop_command(&m.id, process).unwrap();
    assert_eq!(port.read_file(&m.id, "/tmp/result").unwrap(), "result");
    assert_eq!(port.stop(&m.id).unwrap().state, State::Stopping);
    let deadline = request().deadline;
    assert!(matches!(port.start(&m.id, deadline), Err(Failure::Busy(_))));
    finish_stop(&m.id);
    assert!(matches!(port.start(&m.id, 120), Err(Failure::Refused(_))));
    assert_eq!(port.read(&m.id).unwrap().state, State::Stopped);
    assert!(matches!(
        port.set_deadline(&m.id, 120),
        Err(Failure::Refused(_))
    ));
    let updated = port.set_deadline(&m.id, deadline).unwrap();
    let first: u64 = updated.deadline.unwrap().parse().unwrap();
    assert!((deadline - 2..=deadline + 1).contains(&first));
    let repeated: u64 = port
        .set_deadline(&m.id, deadline)
        .unwrap()
        .deadline
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        repeated <= first + 1,
        "a retry must not extend the deadline"
    );
    let resumed = port.start(&m.id, deadline).unwrap();
    assert_eq!(resumed.state, State::Starting);
    let actual: u64 = resumed.deadline.unwrap().parse().unwrap();
    assert!((deadline - 2..=deadline + 1).contains(&actual));
    assert!(matches!(
        port.delete(&m.id, "wrong"),
        Err(Failure::Refused(_))
    ));
    assert_eq!(port.read(&m.id).unwrap().id, m.id);
    assert_eq!(port.delete(&m.id, &m.id), Ok(State::Deleting));
    assert_eq!(port.read(&m.id), Err(Failure::Gone));
}
#[test]
fn fake_contract() {
    let fake = Fake::default();
    fake.set_terms(Some(0.0), Some("$20 a month"));
    fake.set_file("/tmp/result", "result");
    fake.lose_next_make_answer();
    assert_eq!(fake.make(&request()), Err(Failure::NoAnswer));
    shared(&fake, |id| fake.set_state(id, State::Stopped));
}

#[test]
fn lost_machine_answers_and_secrets() {
    let fake = Fake::default();
    fake.up_at_once();
    fake.lose_next_make_answer();
    assert_eq!(fake.make(&request()), Err(Failure::NoAnswer));
    let machine = fake.make(&request()).unwrap();
    assert_eq!(fake.find("unique").unwrap().len(), 1);
    fake.lose_next_stop_answer();
    assert_eq!(fake.stop(&machine.id), Err(Failure::NoAnswer));
    assert_eq!(fake.stop(&machine.id).unwrap().state, State::Stopping);
    fake.set_state(&machine.id, State::Stopped);
    fake.lose_next_machine_start_answer();
    assert_eq!(
        fake.start(&machine.id, request().deadline),
        Err(Failure::NoAnswer)
    );
    assert_eq!(
        fake.start(&machine.id, request().deadline).unwrap().state,
        State::Up
    );
    let secret = "test-secret-never-log";
    let input = Input::new(secret);
    let result = fake.run(&machine.id, "install", "root", input, 60);
    assert!(!format!("{input:?} {input} {result:?} {:?}", fake.commands()).contains(secret));
    let binary = [0xff, 0x00, 0x80];
    fake.run(
        &machine.id,
        "install",
        "root",
        Input::from_bytes(&binary),
        60,
    )
    .unwrap();
    assert_eq!(fake.commands().last().unwrap().stdin_bytes, binary);
    fake.busy_next(12);
    assert_eq!(fake.stop(&machine.id), Err(Failure::Busy(Some(12))));
    fake.set_time(request().deadline);
    assert_eq!(fake.read(&machine.id).unwrap().state, State::Stopped);
    fake.lose_next_delete_answer();
    assert_eq!(
        fake.delete(&machine.id, &machine.id),
        Err(Failure::NoAnswer)
    );
    assert_eq!(fake.delete(&machine.id, &machine.id), Err(Failure::Gone));
}

#[test]
fn fake_clock_controls_deadlines_without_resurrecting_terminal_states() {
    let fake = Fake::default();
    fake.set_time(10);
    let mut request = request();
    request.deadline = 20;
    let machine = fake.make(&request).unwrap();
    fake.set_state(&machine.id, State::Stopped);
    assert_eq!(fake.start(&machine.id, 20).unwrap().state, State::Starting);
    assert_eq!(
        fake.set_deadline(&machine.id, 30)
            .unwrap()
            .deadline
            .as_deref(),
        Some("30")
    );
    fake.set_time(30);
    assert_eq!(fake.read(&machine.id).unwrap().state, State::Stopped);
    assert!(matches!(
        fake.start(&machine.id, 30),
        Err(Failure::Refused(_))
    ));
    assert!(matches!(
        fake.set_deadline(&machine.id, 30),
        Err(Failure::Refused(_))
    ));
    fake.set_time(5_000_000_000);
    assert!(matches!(
        fake.start(&machine.id, 4_000_000_000),
        Err(Failure::Refused(_))
    ));
    assert!(matches!(
        fake.set_deadline(&machine.id, 4_000_000_000),
        Err(Failure::Refused(_))
    ));
    for state in [State::Failed, State::Deleting] {
        fake.set_state(&machine.id, state);
        fake.set_time(5_000_000_001);
        assert_eq!(fake.read(&machine.id).unwrap().state, state);
    }
    for state in [State::Starting, State::Up, State::Stopping] {
        fake.set_state(&machine.id, state);
        fake.set_time(5_000_000_002);
        assert_eq!(fake.read(&machine.id).unwrap().state, State::Stopped);
    }
}

#[test]
fn fake_delete_requires_confirmation_and_removes_machine() {
    let fake = Fake::default();
    let machine = fake.make(&request()).unwrap();
    assert!(matches!(
        fake.delete(&machine.id, "wrong"),
        Err(Failure::Refused(_))
    ));
    assert_eq!(fake.read(&machine.id).unwrap().id, machine.id);
    assert_eq!(fake.delete(&machine.id, &machine.id), Ok(State::Deleting));
    assert_eq!(fake.read(&machine.id), Err(Failure::Gone));
}

/// Reads one HTTP request, head and body, from an accepted connection.
/// Returns the bytes read and where the body starts; 0 when the peer closed before a head arrived.
fn read_request(stream: &mut TcpStream) -> (Vec<u8>, usize) {
    // The listener is non-blocking; on macOS the accepted stream inherits that, and the read timeout does not apply.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    let header_end = loop {
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            break 0;
        }
        bytes.extend_from_slice(&buf[..n]);
        if let Some(n) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break n + 4;
        }
    };
    if header_end == 0 {
        return (bytes, 0);
    }
    let headers = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let length = headers
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .and_then(|v| v.trim().parse::<usize>().ok())
        })
        .unwrap_or(0);
    while bytes.len() < header_end + length {
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    (bytes, header_end)
}

#[test]
fn boat_fake_reads_on_a_blocking_stream() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let request = b"POST /x HTTP/1.1\r\nContent-Length: 2\r\n\r\nok";
    // The request is in the socket before accept, so no timing decides the result.
    let mut client = TcpStream::connect(addr).unwrap();
    client.write_all(request).unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    // macOS gives an accepted socket its listener's non-blocking mode.
    stream.set_nonblocking(true).unwrap();
    let (bytes, header_end) = read_request(&mut stream);
    assert_eq!(bytes, request);
    assert_eq!(header_end, request.len() - 2);
    assert!(
        !is_nonblocking(&stream),
        "read_request left the accepted stream non-blocking"
    );
}

fn is_nonblocking(stream: &TcpStream) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor stays open while `stream` lives, and F_GETFL takes no other argument.
    let flags = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0, "fcntl(F_GETFL) failed");
    flags & libc::O_NONBLOCK != 0
}

#[test]
fn boat_contract_and_failures() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    let stopped = Arc::new(AtomicBool::new(false));
    let server_stopped = stopped.clone();
    let server = thread::spawn(move || {
        let mut made = false;
        let mut stopping = false;
        let mut deleted = false;
        while !flag.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            let (bytes, header_end) = read_request(&mut stream);
            if header_end == 0 {
                continue;
            }
            let headers = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
            let line = headers.lines().next().unwrap().to_string();
            let state = if server_stopped.load(Ordering::SeqCst) {
                "archived"
            } else if stopping {
                "archiving"
            } else {
                "provisioning"
            };
            let machine = serde_json::json!({"id":"bx_23456789","state":state,"type":"default"});
            let (code, body) = if line.starts_with("GET /sandboxes?")
                && line.contains("yard%3Dmany")
            {
                if line.contains("cursor=second") {
                    (
                        200,
                        serde_json::json!({"sandboxes":[{"id":"second","state":"archived"}]}),
                    )
                } else {
                    (
                        200,
                        serde_json::json!({"sandboxes":[{"id":"first","state":"ready"}],"pageInfo":{"nextCursor":"second"}}),
                    )
                }
            } else if line.starts_with("GET /sandboxes?") {
                (
                    200,
                    serde_json::json!({"sandboxes":if made {vec![machine.clone()]} else {vec![]}}),
                )
            } else if line.starts_with("POST /sandboxes ") {
                let b: serde_json::Value = serde_json::from_slice(&bytes[header_end..]).unwrap();
                assert_eq!(b["noEnv"], true);
                assert_eq!(b["monitoring"], false);
                assert_eq!(b["requireDiskRetention"], true);
                assert_eq!(b["labels"]["yard"], "unique");
                assert!(
                    headers
                        .to_ascii_lowercase()
                        .contains("idempotency-key: once")
                );
                made = true;
                continue;
            } else if line.starts_with("GET /sandboxes/limited") {
                (429, serde_json::json!({"message":"rate limited"}))
            } else if line.starts_with("GET /sandboxes/stopping") {
                (409, serde_json::json!({"code":"sandbox_stopping"}))
            } else if line.starts_with("GET /sandboxes/mystery") {
                (
                    200,
                    serde_json::json!({"sandbox":{"id":"mystery","state":"future-state"}}),
                )
            } else if line.starts_with("GET /sandboxes/missing") {
                (404, serde_json::json!({"message":"missing"}))
            } else if line.starts_with("POST /sandboxes/bx_23456789/commands") {
                let request: serde_json::Value =
                    serde_json::from_slice(&bytes[header_end..]).unwrap();
                if request["detached"] == true {
                    (200, serde_json::json!({"processId":42}))
                } else if request["command"] == "echo-secret" {
                    (
                        200,
                        serde_json::json!({"exitCode":0,"stdout":request["stdin"],"stderr":request["stdin"]}),
                    )
                } else if request["command"] == "refuse-secret" {
                    (400, serde_json::json!({"message":request["stdin"]}))
                } else {
                    assert_eq!(request["timeoutSeconds"], 600);
                    (
                        200,
                        serde_json::json!({"exitCode":0,"stdout":"","stderr":""}),
                    )
                }
            } else if line.starts_with("GET /sandboxes/bx_23456789/commands/99") {
                (
                    200,
                    serde_json::json!({"status":"new-status","exitCode":17,"stdout":"","stderr":""}),
                )
            } else if line.starts_with("GET /sandboxes/bx_23456789/commands/") {
                (
                    200,
                    serde_json::json!({"status":"running","exitCode":null,"stdout":"","stderr":""}),
                )
            } else if line.starts_with("DELETE /sandboxes/bx_23456789/commands/") {
                (200, serde_json::json!({"success":true}))
            } else if line.starts_with("GET /sandboxes/bx_23456789/usage?") {
                assert!(line.contains("since=2026-12-01"));
                assert!(line.contains("until=2027-01-01"));
                (200, serde_json::json!({"dollars":0.0,"seconds":1200}))
            } else if line.starts_with("GET /sandboxes/bx_23456789/files?") {
                (200, serde_json::json!({"content":"result"}))
            } else if line.starts_with("PATCH /sandboxes/bx_23456789 ")
                || line.starts_with("POST /sandboxes/bx_23456789/resume")
            {
                let request: serde_json::Value =
                    serde_json::from_slice(&bytes[header_end..]).unwrap();
                let ttl = request["ttlSeconds"].as_u64().unwrap();
                assert!(
                    (1..=120).contains(&ttl),
                    "expected remaining seconds, not an epoch timestamp"
                );
                let deadline = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs()
                    + ttl;
                let state = if line.starts_with("POST ") {
                    server_stopped.store(false, Ordering::SeqCst);
                    stopping = false;
                    "provisioning"
                } else {
                    state
                };
                (
                    200,
                    serde_json::json!({"sandbox":{"id":"bx_23456789","state":state,"archiveAfter":deadline.to_string()}}),
                )
            } else if line.starts_with("POST /sandboxes/bx_23456789/stop") {
                let request: serde_json::Value =
                    serde_json::from_slice(&bytes[header_end..]).unwrap();
                assert_eq!(request["requireDiskRetention"], true);
                stopping = true;
                (
                    202,
                    serde_json::json!({"sandbox":{"id":"bx_23456789","state":"archiving"}}),
                )
            } else if line.starts_with("GET /sandboxes/refuse-stop") {
                (
                    200,
                    serde_json::json!({"sandbox":{"id":"refuse-stop","state":"ready"}}),
                )
            } else if line.starts_with("POST /sandboxes/refuse-stop/stop") {
                (400, serde_json::json!({"message":"disk cannot be saved"}))
            } else if line.starts_with("DELETE /sandboxes/bx_23456789 ") {
                assert!(
                    headers
                        .to_ascii_lowercase()
                        .contains("x-ascii-confirm-delete: bx_23456789")
                );
                deleted = true;
                (
                    202,
                    serde_json::json!({"operation":{"id":"bdop_test","status":"pending"}}),
                )
            } else if line.starts_with("GET /sandboxes/bx_23456789 ") && deleted {
                (404, serde_json::json!({"message":"missing"}))
            } else if line.starts_with("GET /sandboxes/bx_23456789") {
                (200, serde_json::json!({"sandbox":machine}))
            } else if line.starts_with("GET /limits") && headers.contains("boat_refused_secret") {
                (
                    401,
                    serde_json::json!({"message":"bad boat_refused_secret"}),
                )
            } else if line.starts_with("GET /limits") && headers.contains("boat_no_rate") {
                (
                    200,
                    serde_json::json!({"overagePrices":{},"sandboxPlanKey":"trial","giftLimit":null}),
                )
            } else if line.starts_with("GET /limits") {
                (
                    200,
                    serde_json::json!({"planIncluded":{"vmHoursRemaining":100,"periodEnd":"2027-01-01"},"overagePrices":{"vmHourDollars":0.036}}),
                )
            } else {
                (500, serde_json::json!({}))
            };
            let text = body.to_string();
            write!(stream,"HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",text.len()).unwrap();
        }
    });
    let dir = crate::testing::TempDir::new("rental", "boat-key");
    let key_path = dir.path().join("key");
    std::fs::write(&key_path, "boat_test_secret").unwrap();
    let boat = Boat::with_base(key_path.clone(), format!("http://{addr}"));
    assert_eq!(boat.make(&request()), Err(Failure::NoAnswer));
    shared(&boat, |_| stopped.store(true, Ordering::SeqCst));
    let secret = "a-sensitive-stdin-value";
    for command in ["echo-secret", "refuse-secret"] {
        let answer = boat.run("bx_23456789", command, "root", Input::new(secret), 60);
        assert!(!format!("{answer:?}").contains(secret));
    }
    assert!(matches!(boat.read("limited"), Err(Failure::Busy(_))));
    assert!(
        matches!(boat.stop("refuse-stop"), Err(Failure::Refused(message)) if message.contains("disk cannot be saved"))
    );
    assert_eq!(boat.read("stopping"), Err(Failure::Busy(None)));
    assert_eq!(boat.read("mystery").unwrap().state, State::Unknown);
    assert_eq!(
        boat.command("bx_23456789", 99).unwrap().state,
        CommandState::Unknown
    );
    assert_eq!(boat.find("many").unwrap().len(), 2);
    let mut duplicate = request();
    duplicate.label = "many".into();
    assert!(matches!(boat.make(&duplicate), Err(Failure::Refused(_))));
    std::fs::write(&key_path, "boat_refused_secret").unwrap();
    let err = boat.limits().unwrap_err();
    assert!(matches!(err, Failure::Refused(_)));
    assert!(!format!("{err:?}").contains("boat_refused_secret"));
    assert!(format!("{err:?}").contains("make a new key"));
    std::fs::write(&key_path, "boat_no_rate").unwrap();
    assert_eq!(boat.price("small"), Ok(None));
    assert_eq!(boat.price("large"), Ok(None));
    assert_eq!(boat.longest_deadline(), Ok(Some(7_200)));
    done.store(true, Ordering::SeqCst);
    server.join().unwrap();
}

#[test]
fn a_deadline_is_read_in_the_forms_services_state() {
    for (stated, read) in [
        ("1720", Some(1_720_000)),
        ("1970-01-01T00:28:40Z", Some(1_720_000)),
        ("1970-01-01T00:28:40.500Z", Some(1_720_000)),
        ("1970-01-01T00:28:40+02:00", None),
        ("soon", None),
    ] {
        let machine = Machine {
            id: "m-1".into(),
            state: State::Up,
            size: None,
            deadline: Some(stated.into()),
            started: None,
            stopped_reason: None,
            created: None,
            billing_multiplier: None,
        };
        assert_eq!(machine.deadline_ms(), read, "{stated}");
    }
}
