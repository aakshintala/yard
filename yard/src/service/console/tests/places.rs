//! The app's requests and the commands each have their own cap (t-1848;
//! console-api.md, Connections). Commands over theirs are in `command.rs`.

use super::*;

/// With the app's places all taken, a command and a large read are still
/// answered, and one more app request is told to retry until one is free.
#[test]
fn a_full_app_cap_refuses_only_the_apps_requests() {
    let world = world("places-app", Duration::from_secs(5));
    let requests = &world.shared.places.requests;
    // A request's place is freed just before its connection closes.
    assert_eq!(status(&owner_get(&world, "/api/nav")), "200");
    assert_eq!(requests.open(), 0);
    let held: Vec<_> = (0..MAX_REQUESTS)
        .map(|_| requests.place().unwrap())
        .collect();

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
    let command = send(
        world.addr,
        b"POST /v1/command HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert_eq!(status(&command), "401", "answered, no bearer: {command}");
    assert_eq!(status(&owner_get(&world, "/api/inbox")), "200");

    drop(held);
    assert_eq!(status(&owner_get(&world, "/api/nav")), "200");
}
