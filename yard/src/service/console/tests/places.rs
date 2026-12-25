//! The app's requests and the commands each have their own cap (t-1848;
//! console-api.md, Connections). Commands over theirs are in `command.rs`.

use super::command::{LANE, command, tokens, url};
use super::*;
use crate::testing::wait::wait_until;

/// With 16 app requests in flight, a command with a lane's token still runs,
/// a large read is still answered, and one more app request is told to retry
/// until one is free.
#[test]
fn a_full_app_cap_refuses_only_the_apps_requests() {
    let world = world("places-app", Duration::from_secs(5));
    tokens(&world);
    let session = reader(&world);
    let nav = format!(
        "GET /api/nav HTTP/1.1\r\nHost: {}\r\nCookie: yard_session={session}\r\n\r\n",
        world.addr
    );
    let requests = &world.shared.places.requests;

    // `/api/nav` reads the service's state, so holding it keeps each of
    // these requests unanswered until it is let go.
    let state = world.shared.lock();
    let mut waiting: Vec<TcpStream> = (0..MAX_REQUESTS)
        .map(|_| {
            let mut client = TcpStream::connect(world.addr).unwrap();
            client.write_all(nav.as_bytes()).unwrap();
            client
        })
        .collect();
    wait_until("every app request to hold its place", || {
        requests.open() == MAX_REQUESTS
    });

    for path in ["/api/nav", "/"] {
        let over = owner_get(&world, path);
        assert_eq!(status(&over), "503", "{over}");
        assert_eq!(header(&over, "retry-after"), Some("1"), "{over}");
        assert_eq!(header(&over, "cache-control"), Some("no-store"));
        assert!(body(&over).contains("\"error\":\"busy\""), "{over}");
    }
    let logged = "yardd: dropped 127.0.0.1: 16 requests are open: answered 503";
    let lines = world.shared.drops.lines();
    assert!(lines.iter().any(|l| l == logged), "{lines:?}");
    let mut list = command(&["ticket", "list"]);
    list.token = Some(LANE.to_string());
    let listed = crate::service::server::ask_url(&url(&world), &list);
    assert!(listed.is_ok(), "{listed:?}");
    assert_eq!(status(&owner_get(&world, "/api/inbox")), "200");
    assert_eq!(requests.open(), MAX_REQUESTS, "all still in flight");

    drop(state);
    for client in &mut waiting {
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        assert_eq!(status(&answer), "200", "{answer}");
    }
    // A request's place is freed just before its connection closes.
    assert_eq!(requests.open(), 0);
}
