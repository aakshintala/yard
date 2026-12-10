//! `yard wait` across a `yardd` restart (t-480): a connection closed with no
//! answer, or refused, is asked again with the same `--after`, after a
//! pause; a real error ends the wait at once; `--timeout` bounds it all.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use yard::cli::Command as YardCommand;
use yard::service::server::{Request, Response};

/// A config in a fresh dir under `/tmp` (a socket path has a short limit),
/// and its socket.
fn setup(name: &str) -> (PathBuf, PathBuf) {
    let dir = PathBuf::from("/tmp").join(format!("wait-reconnect-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = include_str!("../yard.example.toml");
    std::fs::write(dir.join("yard.toml"), text).unwrap();
    let config = yard::config::Config::parse(text, &dir).unwrap();
    (dir, config.service.socket)
}

fn wait(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yard"))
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
        YardCommand::Wait { after, timeout, .. } => (*after, *timeout),
        other => panic!("not a wait: {other:?}"),
    }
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
    let mut child = Command::new(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .args([
            "wait",
            "--for",
            "surveyor",
            "--after",
            "7",
            "--timeout",
            "20",
        ])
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
    assert_eq!(rest, "", "one line per retry, none on success");
    let (after_id, timeout) = after(&request);
    assert_eq!(after_id, 7);
    // The retry carries what is left of --timeout, not all of it again.
    assert!(timeout.is_some_and(|secs| secs < 20), "{timeout:?}");
}

#[test]
fn a_wait_that_never_reaches_yardd_ends_at_its_timeout_with_its_own_exit() {
    let (dir, _socket) = setup("timeout");
    let started = Instant::now();
    let out = wait(&dir, &["--timeout", "2"]);
    let took = started.elapsed();
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(5),
        "{took:?}"
    );
    let lines = stderr_lines(&out);
    // Two retries (after 1 s, then the last 1 s), then the line it ends on.
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[2].contains("yardd was unreachable for 2s"),
        "{lines:?}"
    );
}

#[test]
fn a_refusal_or_a_reply_that_is_not_json_ends_the_wait_at_once() {
    for (name, reply) in [("refused", None), ("garbage", Some("not json\n"))] {
        let (dir, socket) = setup(name);
        let listener = UnixListener::bind(&socket).unwrap();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = accept(&listener);
            match reply {
                None => answer(
                    stream,
                    &Response::Error("unknown role surveyor".to_string()),
                ),
                Some(text) => stream.write_all(text.as_bytes()).unwrap(),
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
