//! A socket whose peer has already closed it: setting an option on it fails
//! with EINVAL on macOS, while what the peer wrote is still buffered to read.

use super::*;

/// Accept an EINVAL from a setsockopt on a socket whose peer has closed; any
/// other error is a real failure.
fn tolerate_closed_peer(result: std::io::Result<()>) {
    match result {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {}
        Err(e) => panic!("setting the read timeout: {e}"),
    }
}

#[test]
fn a_closed_peer_is_tolerated_when_setting_a_read_timeout_and_other_errors_are_not() {
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    drop(theirs);
    // EINVAL on macOS, Ok elsewhere: either passes.
    tolerate_closed_peer(ours.set_read_timeout(Some(Duration::from_secs(1))));
    tolerate_closed_peer(Err(std::io::ErrorKind::InvalidInput.into()));
    let other = std::panic::catch_unwind(|| {
        tolerate_closed_peer(Err(std::io::ErrorKind::PermissionDenied.into()))
    });
    assert!(other.is_err(), "an error other than EINVAL must fail");
}

#[test]
fn a_connection_over_the_cap_gets_an_error_and_an_idle_one_is_closed() {
    use yard::service::server::MAX_CONNECTIONS;
    let world = World::new("socket-cap");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    // Long enough that every idle connection is still open when the one over
    // the cap is accepted, even on a loaded host, and short enough that a
    // server closing after much longer than it fails the bound of ten times it
    // below.
    let timeout = Duration::from_secs(2);
    let server = Server {
        request_timeout: timeout,
        ..world.server()
    };
    // A slow CI host may not schedule yardd's accept loop for seconds: start
    // it late so the queue is full for longer than any fixed wait.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        server.serve(listener)
    });

    let idle: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| std::os::unix::net::UnixStream::connect(&socket).unwrap())
        .collect();
    // macOS's listen backlog is 128: until yardd accepts one of the idle
    // connections, the queue is full and the kernel refuses the next connect.
    // Retry until yardd is accepting. The idle ones live `timeout` from their
    // accept, so this connect still lands over the cap.
    let mut over = None;
    wait_until("yardd to accept a connection over the cap", || {
        match std::os::unix::net::UnixStream::connect(&socket) {
            Ok(stream) => over = Some(stream),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
            Err(e) => panic!("connecting over the cap: {e}"),
        }
        over.is_some()
    });
    let over = over.unwrap();
    // yardd closes this connection right after its refusal; macOS then answers
    // setsockopt with EINVAL, and the refusal is still buffered to read.
    tolerate_closed_peer(over.set_read_timeout(Some(test_wait::bound())));
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(over), &mut line).unwrap();
    match serde_json::from_str::<Response>(&line).unwrap() {
        Response::Error(error) => assert!(error.contains("connections open"), "{error}"),
        Response::Ok(output) => panic!("answered: {output:?}"),
    }
    // Each idle one is answered with an error once its time is up. The read
    // ends at yardd's close, which must come within ten times the configured
    // timeout: the read's own timeout is that bound, not a tighter clock.
    let mut first = idle.into_iter().next().unwrap();
    first.set_read_timeout(Some(timeout * 10)).unwrap();
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut first, &mut answer).unwrap();
    assert!(answer.contains("reading the request"), "{answer}");
}
