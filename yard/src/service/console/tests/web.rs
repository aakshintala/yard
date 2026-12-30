//! End-to-end checks of the public web bundle route and its separate cap.

use super::*;

#[test]
fn web_route_keeps_other_pages_and_limits_separate() {
    let world = world_with(
        "web-route",
        Duration::from_secs(5),
        Some("http://localhost:7878"),
    );
    let root = world.dir.join("web");
    std::fs::create_dir(&root).unwrap();
    let mut config = world.config.clone();
    config.console.as_mut().unwrap().web_dir = root.clone();
    world.live.replace(config, world.live.file());
    let missing = get(world.addr, "/app/");
    assert!(missing.starts_with("HTTP/1.1 404"));
    assert!(missing.ends_with("The web app is not installed on this Yard.\n"));
    std::fs::write(root.join("index.html"), "home").unwrap();
    let app = get(world.addr, "/app/");
    assert!(app.starts_with("HTTP/1.1 200"));
    assert!(app.contains("script-src 'self' 'wasm-unsafe-eval'"));
    let console = get(world.addr, "/");
    assert!(console.contains(&format!("Content-Security-Policy: {CSP}\r\n")));
    assert!(get(world.addr, "/app").contains("Location: /app/"));
    let post = send(world.addr, b"POST /app/ HTTP/1.1\r\n\r\n");
    assert!(post.starts_with("HTTP/1.1 405"));
    let bad_host = send(
        world.addr,
        b"GET /app/ HTTP/1.1\r\nHost: invalid.example\r\n\r\n",
    );
    assert!(bad_host.starts_with("HTTP/1.1 421"));
    assert!(
        world.shared.drops.lines().iter().any(|line| line
            == "yardd: dropped 127.0.0.1: 421: its Host names no address of the console")
    );
    let held: Vec<_> = (0..crate::service::console::places::MAX_WEB)
        .map(|_| world.shared.places.web.place().unwrap())
        .collect();
    assert!(get(world.addr, "/app/").starts_with("HTTP/1.1 503"));
    assert!(
        world
            .shared
            .drops
            .lines()
            .iter()
            .any(|line| line
                == "yardd: dropped 127.0.0.1: 24 web app requests are open: answered 503")
    );
    assert!(get(world.addr, "/").starts_with("HTTP/1.1 200"));
    drop(held);
}

#[test]
fn slow_web_download_survives_five_seconds() {
    let world = world_with(
        "web-slow",
        Duration::from_secs(5),
        Some("http://localhost:7878"),
    );
    let root = world.dir.join("web");
    std::fs::create_dir(&root).unwrap();
    std::fs::File::create(root.join("index.html"))
        .unwrap()
        .set_len(16 * 1024 * 1024)
        .unwrap();
    let mut config = world.config.clone();
    config.console.as_mut().unwrap().web_dir = root;
    world.live.replace(config, world.live.file());
    let mut stream = TcpStream::connect(world.addr).unwrap();
    write!(stream, "GET /app/ HTTP/1.1\r\nHost: {}\r\n\r\n", world.addr).unwrap();
    std::thread::sleep(Duration::from_secs(6));
    let mut received = Vec::new();
    stream.read_to_end(&mut received).unwrap();
    let end = received.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    assert_eq!(received.len() - end, 16 * 1024 * 1024);
}
