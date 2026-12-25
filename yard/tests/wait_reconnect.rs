//! `yard wait` across a `yardd` restart (t-480): a connection closed with no
//! answer, or refused, or a proxy's 502 page, is asked again with the same
//! `--after`, after a pause; a real error ends the wait at once; `--timeout` bounds it all.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;
#[path = "support/roles_d.rs"]
mod roles_d;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

use yard::cli::{Command, WaitArgs};
use yard::service::server::{Request, Response};

/// A config in a fresh dir under `/tmp` (a socket path has a short limit),
/// and its socket.
fn setup(name: &str) -> (PathBuf, PathBuf) {
    let dir = PathBuf::from("/tmp").join(format!("wait-reconnect-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = roles_d::move_tables(&dir, include_str!("../yard.example.toml"));
    std::fs::write(dir.join("yard.toml"), text).unwrap();
    let config = yard::config::Config::load(&dir.join("yard.toml")).unwrap();
    (dir, config.service.socket)
}

fn wait(dir: &Path, args: &[&str]) -> Output {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .args(["wait", "--for", "surveyor", "--after", "7"])
        .args(args)
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .output()
        .unwrap()
}

/// Accept one connection and read its request. Panics after 10 seconds
/// with none, so a client that gave up fails the test instead of hanging it.
fn accept(listener: &UnixListener) -> (UnixStream, Request) {
    listener.set_nonblocking(true).unwrap();
    let started = Instant::now();
    let stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(started.elapsed() < Duration::from_secs(10), "no connection");
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("{error}"),
        }
    };
    stream.set_nonblocking(false).unwrap();
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).unwrap();
    (stream, serde_json::from_str(&line).unwrap())
}

fn answer(mut stream: UnixStream, response: &Response) {
    serde_json::to_writer(&mut stream, response).unwrap();
    stream.write_all(b"\n").unwrap();
}

fn post() -> Response {
    let output = serde_json::json!({
        "value": [], "text": "8\tpost from flywheel", "code": 0, "raw": false
    });
    Response::Ok(serde_json::from_value(output).unwrap())
}

fn after(request: &Request) -> (i64, Option<u64>) {
    match &request.command {
        Command::Wait(WaitArgs { after, timeout, .. }) => (*after, *timeout),
        other => panic!("not a wait: {other:?}"),
    }
}

/// Run the binary once, so a timed run does not include the host's first
/// start of it, which can take a second or more.
fn warm() {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--help")
        .output()
        .unwrap();
}

fn stderr_lines(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(str::to_string)
        .collect()
}

#[test]
fn a_wait_whose_connection_closes_with_no_answer_asks_again_and_returns_the_next_post() {
    let (dir, socket) = setup("closed");
    let listener = UnixListener::bind(&socket).unwrap();
    let peer = std::thread::spawn(move || {
        // yardd restarts under the held wait: the connection closes.
        let (stream, first) = accept(&listener);
        drop(stream);
        let (stream, second) = accept(&listener);
        answer(stream, &post());
        (first, second)
    });
    let out = wait(&dir, &[]);
    let (first, second) = peer.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "8\tpost from flywheel\n"
    );
    let lines = stderr_lines(&out);
    assert_eq!(lines.len(), 1, "one line per retry: {lines:?}");
    assert!(
        lines[0].contains("closed the connection with no answer"),
        "{lines:?}"
    );
    assert_eq!(after(&first), (7, None));
    assert_eq!(after(&second), (7, None), "the retry keeps --after");
}

#[test]
fn a_wait_started_while_yardd_is_down_asks_again_until_it_answers() {
    let (dir, socket) = setup("down");
    // A socket file nothing listens on: the connection is refused.
    drop(UnixListener::bind(&socket).unwrap());
    let mut child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .args(["wait", "--for", "surveyor", "--after", "7"])
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // yardd comes up once the first attempt has failed.
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut retry = String::new();
    stderr.read_line(&mut retry).unwrap();
    assert!(retry.contains("asking again in 1s"), "{retry}");
    std::fs::remove_file(&socket).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    let (stream, request) = accept(&listener);
    answer(stream, &post());
    let out = child.wait_with_output().unwrap();
    let mut rest = String::new();
    stderr.read_to_string(&mut rest).unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?} {rest}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "8\tpost from flywheel\n"
    );
    // If this test was descheduled past the pause, the wait asked again
    // first: more retry lines, and nothing else after the answer.
    assert!(
        rest.lines().all(|line| line.contains("asking again in")),
        "one line per retry, none on success: {rest}"
    );
    assert_eq!(after(&request), (7, None));
}

#[test]
fn a_wait_with_no_time_that_never_reaches_yardd_ends_with_its_own_exit() {
    // Nothing listens, and --timeout 0 leaves no time to ask again: one
    // attempt, no pause, no line but the one it ends on. Backoff and expiry
    // are covered on a fake clock in the unit tests of `wait_retrying`.
    let (dir, _socket) = setup("timeout");
    let out = wait(&dir, &["--timeout", "0"]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let lines = stderr_lines(&out);
    assert_eq!(lines.len(), 1, "{lines:?}");
    // How long it was unreachable is the pace's, covered on a fake clock.
    assert!(lines[0].contains("yardd was unreachable for "), "{lines:?}");
}

#[test]
fn a_refusal_or_a_reply_that_is_not_json_ends_the_wait_at_once() {
    for (name, reply) in [
        ("refused", None),
        ("garbage", Some(&b"not json\n"[..])),
        ("not-utf8", Some(&b"\xff\n"[..])),
    ] {
        let (dir, socket) = setup(name);
        let listener = UnixListener::bind(&socket).unwrap();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = accept(&listener);
            match reply {
                None => answer(stream, &Response::Error("unknown role surveyor".into())),
                Some(bytes) => stream.write_all(bytes).unwrap(),
            }
            drop(listener);
        });
        // A retry would find nothing listening, print a line and end at
        // the timeout with exit 3.
        let out = wait(&dir, &["--timeout", "3"]);
        peer.join().unwrap();
        assert_eq!(out.status.code(), Some(1), "{name}: {out:?}");
        assert!(out.stdout.is_empty(), "{name}: {out:?}");
        assert_eq!(stderr_lines(&out).len(), 1, "{name}: {out:?}");
    }
}

/// Answer one request on a loopback port with each of `replies` in turn, each
/// a whole HTTP response, then stop listening, so one more ask would be
/// refused. The thread ends with the body of each request.
fn serve_http(replies: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let peer = std::thread::spawn(move || {
        let mut bodies = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut byte = [0u8; 1];
            while !seen.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                seen.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&seen).to_lowercase();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .map_or(0, |value| value.trim().parse().unwrap());
            let mut body = vec![0u8; length];
            stream.read_exact(&mut body).unwrap();
            stream.write_all(&reply).unwrap();
            bodies.push(String::from_utf8(body).unwrap());
        }
        bodies
    });
    (url, peer)
}

/// `yard wait` through the network API at `url`.
fn wait_url(url: &str, timeout: &str) -> Output {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .args(["wait", "--for", "surveyor", "--after", "7"])
        .args(["--timeout", timeout])
        .env("YARD_URL", url)
        .env("YARD_TOKEN", "token")
        .env_remove("YARD_CONFIG")
        .output()
        .unwrap()
}

#[test]
fn a_network_reply_that_is_not_json_or_not_text_ends_the_wait_at_once() {
    // Not a 502, 503 or 504: those with no yardd answer are asked again.
    let server_error: &[u8] =
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 8\r\nConnection: close\r\n\r\nnot json";
    let not_text: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n\xff\n";
    for (name, reply) in [("500-with-a-body", server_error), ("not-utf8", not_text)] {
        let (url, peer) = serve_http(vec![reply.to_vec()]);
        // A retry would find nothing listening, print a line and end at the
        // timeout with exit 3.
        let out = wait_url(&url, "3");
        peer.join().unwrap();
        assert_eq!(out.status.code(), Some(1), "{name}: {out:?}");
        assert!(out.stdout.is_empty(), "{name}: {out:?}");
        assert_eq!(stderr_lines(&out).len(), 1, "{name}: {out:?}");
    }
}

#[test]
fn a_proxys_502_page_is_asked_again_and_the_wait_returns_the_next_post() {
    let page =
        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 8\r\nConnection: close\r\n\r\nnot json";
    let body = serde_json::to_string(&post()).unwrap();
    let posts = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (url, peer) = serve_http(vec![page.to_vec(), posts.into_bytes()]);
    let out = wait_url(&url, "30");
    // Before the join: a wait that gave up leaves the server waiting.
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "8\tpost from flywheel\n"
    );
    let lines = stderr_lines(&out);
    assert_eq!(lines.len(), 1, "one line per retry: {lines:?}");
    assert!(lines[0].contains("502 Bad Gateway"), "{lines:?}");
    let bodies = peer.join().unwrap();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    for body in &bodies {
        assert!(body.contains(r#""after":7"#), "keeps --after: {body}");
    }
}

#[test]
fn an_ask_that_gets_no_answer_in_the_time_it_is_given_is_unreachable() {
    use yard::cli::CliError;
    let request = Request {
        command: Command::Wait(WaitArgs {
            for_name: "surveyor".to_string(),
            after: 7,
            timeout: None,
        }),
        stdin: String::new(),
        token: Some("token".to_string()),
    };
    let limit = Some(Duration::from_millis(100));
    // The server accepts, reads and says nothing until the client has given
    // up, so the end can only be the client's own limit.
    let (done, wait_done) = std::sync::mpsc::channel::<()>();
    let (dir, socket) = setup("hung");
    let listener = UnixListener::bind(&socket).unwrap();
    let peer = std::thread::spawn(move || {
        let (stream, _) = accept(&listener);
        let _ = wait_done.recv();
        drop(stream);
    });
    let error = yard::service::server::ask_within(&socket, &request, limit).unwrap_err();
    done.send(()).unwrap();
    peer.join().unwrap();
    assert!(matches!(error, CliError::TimedOut(_)), "{error}");
    drop(dir);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (done, wait_done) = std::sync::mpsc::channel::<()>();
    let peer = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let _ = wait_done.recv();
        drop(stream);
    });
    let error = yard::service::server::ask_url_within(&url, &request, limit).unwrap_err();
    done.send(()).unwrap();
    peer.join().unwrap();
    assert!(matches!(error, CliError::TimedOut(_)), "{error}");
}

#[test]
fn an_ask_whose_answer_trickles_in_is_cut_off_at_the_time_it_is_given() {
    use yard::cli::CliError;
    let request = Request {
        command: Command::Wait(WaitArgs {
            for_name: "surveyor".to_string(),
            after: 7,
            timeout: None,
        }),
        stdin: String::new(),
        token: Some("token".to_string()),
    };
    let (dir, socket) = setup("trickle");
    let listener = UnixListener::bind(&socket).unwrap();
    let (done, wait_done) = std::sync::mpsc::channel::<()>();
    // A byte of the answer every 20 ms, with no end: no single read waits
    // as long as the limit, so only a limit on the whole ask ends it.
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = accept(&listener);
        while wait_done.try_recv().is_err() {
            if stream.write_all(b" ").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let error =
        yard::service::server::ask_within(&socket, &request, Some(Duration::from_millis(200)))
            .unwrap_err();
    done.send(()).unwrap();
    peer.join().unwrap();
    assert!(matches!(error, CliError::TimedOut(_)), "{error}");
    drop(dir);
}

#[test]
fn a_listener_that_comes_up_after_the_deadline_is_never_asked() {
    // The first connect is refused; the listener comes up during the backoff.
    // The pause is cut to the time left, so the wait ends at the deadline
    // with no request sent to it.
    let (dir, socket) = setup("late-listener");
    drop(UnixListener::bind(&socket).unwrap());
    warm();
    let started = Instant::now();
    let mut child = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .args([
            "wait",
            "--for",
            "surveyor",
            "--after",
            "7",
            "--timeout",
            "1",
        ])
        .env_remove("YARD_URL")
        .env_remove("YARD_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut retry = String::new();
    stderr.read_line(&mut retry).unwrap();
    assert!(retry.contains("asking again in"), "{retry}");
    std::fs::remove_file(&socket).unwrap();
    let listener = UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let out = child.wait_with_output().unwrap();
    let took = started.elapsed();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(took < Duration::from_millis(1_800), "{took:?}");
    assert!(listener.accept().is_err(), "a request reached the listener");
}

#[test]
fn a_reply_that_comes_after_the_deadline_is_not_returned() {
    // yardd holds the wait and answers with a post 1.5 s in; --timeout 1
    // ends the wait at 1 s, empty, with the connection cut.
    let (dir, socket) = setup("late-reply");
    let listener = UnixListener::bind(&socket).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = accept(&listener);
        std::thread::sleep(Duration::from_millis(1_500));
        let _ = serde_json::to_writer(&mut stream, &post());
        let _ = stream.write_all(b"\n");
    });
    warm();
    let started = Instant::now();
    let out = wait(&dir, &["--timeout", "1"]);
    let took = started.elapsed();
    peer.join().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(took < Duration::from_millis(1_400), "{took:?}");
    assert!(stderr_lines(&out).is_empty(), "{out:?}");
}
