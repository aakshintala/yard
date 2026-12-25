//! Heavy reads waiting for a turn leave the rest of the console its
//! connections (t-1495; console-api.md, Memory).

use super::*;
use crate::service::console::heavy::{AT_ONCE, MAX_OPEN};

/// With every turn taken and as many heavy reads waiting as may be open,
/// other reads and writes are answered, one more heavy read is told to
/// retry, and each waiting one is answered once turns come back.
#[test]
fn waiting_heavy_reads_leave_connections_for_the_rest_of_the_console() {
    let world = world("heavy-wait", Duration::from_secs(30));
    let shared = world.shared.clone();
    let turns: Vec<_> = (0..AT_ONCE).map(|_| shared.heavy.turn()).collect();
    let session = reader(&world).to_string();
    let addr = world.addr;
    let waiting: Vec<_> = (0..MAX_OPEN)
        .map(|n| {
            let path = ["/api/tickets", "/api/system", "/api/inbox", "/api/topics"][n % 4];
            let request = format!("GET {path} HTTP/1.1\r\nCookie: yard_session={session}\r\n\r\n");
            std::thread::spawn(move || send(addr, request.as_bytes()))
        })
        .collect();
    let deadline = Instant::now() + Duration::from_secs(20);
    while shared.heavy.open() < MAX_OPEN {
        assert!(
            Instant::now() < deadline,
            "the heavy reads never all opened"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(status(&owner_get(&world, "/api/nav")), "200");
    let write = send(
        addr,
        b"POST /v1/command HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert_eq!(status(&write), "401", "answered, with no bearer: {write}");
    let over = owner_get(&world, "/api/inbox");
    assert_eq!(status(&over), "503", "{over}");
    assert!(body(&over).contains("\"busy\""), "{over}");
    assert_eq!(header(&over, "retry-after"), Some("1"), "{over}");
    let logged = "yardd: dropped 127.0.0.1: 16 large reads are open: answered 503";
    assert!(shared.drops.lines().iter().any(|l| l == logged));

    drop(turns);
    for read in waiting {
        let answer = read.join().unwrap();
        assert_eq!(status(&answer), "200", "{answer:.300}");
    }
}
