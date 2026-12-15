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
