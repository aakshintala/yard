//! Every connection or request the console listener drops or refuses leaves
//! one line in yardd's log naming the peer and the reason (t-825;
//! contracts.md, "Dropped connections").

use super::*;

/// The lines written for 127.0.0.1 whose reason starts with `reason`.
fn lines_of(world: &World, reason: &str) -> Vec<String> {
    let head = format!("yardd: dropped 127.0.0.1: {reason}");
    let lines = world.shared.drops.lines();
    lines.into_iter().filter(|l| l.starts_with(&head)).collect()
}

/// A head refused before its path is read is logged with its status, once a
/// window for the same reason.
#[test]
fn a_refused_head_is_logged_with_its_status() {
    let world = world("drops-head", Duration::from_secs(5));
    assert_eq!(status(&send(world.addr, b"nonsense\r\n\r\n")), "400");
    assert_eq!(status(&send(world.addr, b"nonsense\r\n\r\n")), "400");
    let malformed = lines_of(&world, "400: its request head is malformed");
    assert_eq!(malformed.len(), 1, "{:?}", world.shared.drops.lines());
    let mut long = b"GET / HTTP/1.1\r\nX-Long: ".to_vec();
    long.resize(8200, b'a');
    assert_eq!(status(&send(world.addr, &long)), "431");
    let over = format!("431: its request head is over {MAX_HEAD} bytes");
    assert_eq!(lines_of(&world, &over).len(), 1);
}

/// A client silent past the timeout is closed unanswered, and logged.
#[test]
fn a_silent_client_is_logged_when_dropped() {
    let world = world("drops-silent", Duration::from_millis(300));
    let mut silent = TcpStream::connect(world.addr).unwrap();
    let mut rest = Vec::new();
    silent.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    let reason = "closed or fell silent before its request head was whole";
    assert_eq!(lines_of(&world, reason).len(), 1);
}

/// One connection over the cap is closed unanswered, and logged.
#[test]
fn a_connection_over_the_cap_is_logged() {
    let world = world("drops-cap", Duration::from_secs(5));
    let held: Vec<TcpStream> = (0..MAX_CONNECTIONS)
        .map(|_| TcpStream::connect(world.addr).unwrap())
        .collect();
    let mut over = TcpStream::connect(world.addr).unwrap();
    over.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut rest = Vec::new();
    over.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    let reason = format!("{MAX_CONNECTIONS} connections are open");
    assert_eq!(lines_of(&world, &reason).len(), 1);
    drop(held);
}

/// A request naming another host (421) and a write from another origin
/// (403) are answered with their status and logged.
#[test]
fn a_wrong_host_and_a_foreign_origin_are_logged() {
    let world = world_with(
        "drops-names",
        Duration::from_secs(5),
        Some("https://box.example.ts.net"),
    );
    let request = b"GET /api/system HTTP/1.1\r\nHost: attacker.example\r\n\r\n";
    assert_eq!(status(&send(world.addr, request)), "421");
    let host = lines_of(&world, "421: its Host names no address of the console");
    assert_eq!(host.len(), 1);
    let post = b"POST /api/system HTTP/1.1\r\nOrigin: http://attacker.example\r\n\
        Content-Length: 2\r\n\r\n{}";
    assert_eq!(status(&send(world.addr, post)), "403");
    assert_eq!(
        lines_of(&world, "403: its Origin is not the console's").len(),
        1
    );
}

/// A command with no bearer token (401) and a body cut short by the client
/// (400) are answered and logged.
#[test]
fn a_missing_bearer_and_a_cut_body_are_logged() {
    let world = world("drops-bearer", Duration::from_secs(5));
    let post = b"POST /v1/command HTTP/1.1\r\nContent-Type: application/json\r\n\
        Content-Length: 2\r\n\r\n{}";
    assert_eq!(status(&send(world.addr, post)), "401");
    assert_eq!(status(&send(world.addr, post)), "401");
    let bearer = lines_of(&world, "refused: 401: no Authorization: Bearer token");
    assert_eq!(bearer.len(), 1, "{:?}", world.shared.drops.lines());
    let cut = format!(
        "POST /v1/command HTTP/1.1\r\nHost: {}\r\nContent-Length: 50\r\n\r\n{{}}",
        world.addr
    );
    let mut stream = TcpStream::connect(world.addr).unwrap();
    stream.write_all(cut.as_bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert_eq!(status(&answer), "400");
    let reason = "400: its body ended before its Content-Length";
    assert_eq!(lines_of(&world, reason).len(), 1);
}

/// After the window, the next line for a bearer refusal and for a cut body
/// ends with the count of the drops since the first.
#[test]
fn a_bearer_refusal_and_a_cut_body_are_counted_after_the_window() {
    let world = world("drops-count", Duration::from_secs(5));
    let post = format!(
        "POST /v1/command HTTP/1.1\r\nHost: {}\r\nContent-Length: 2\r\n\r\n{{}}",
        world.addr
    );
    let cut = format!(
        "POST /v1/command HTTP/1.1\r\nHost: {}\r\nContent-Length: 50\r\n\r\n{{}}",
        world.addr
    );
    let cut_body = || {
        let mut stream = TcpStream::connect(world.addr).unwrap();
        stream.write_all(cut.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert_eq!(status(&answer), "400");
    };
    for _ in 0..2 {
        assert_eq!(status(&send(world.addr, post.as_bytes())), "401");
        cut_body();
    }
    let bearer = "refused: 401: no Authorization: Bearer token";
    let body = "400: its body ended before its Content-Length";
    assert_eq!(lines_of(&world, bearer).len(), 1);
    assert_eq!(lines_of(&world, body).len(), 1);
    world.shared.drops.skip(crate::service::drops::WINDOW);
    assert_eq!(status(&send(world.addr, post.as_bytes())), "401");
    cut_body();
    for reason in [bearer, body] {
        let lines = lines_of(&world, reason);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[1].contains(" (1 more since "), "{lines:?}");
    }
}
