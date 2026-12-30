//! Whether Fiber's hub answers: what yard asks before it retries a job that
//! lost the hub (`docs/design/parks.md`, section 1). It asks once and
//! starts no session.

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

/// The most an ask gives a hub to take the connection and say its first line.
const HELLO_WAIT: Duration = Duration::from_secs(5);
/// The most bytes of that line read.
const HELLO_MAX: usize = 64 * 1024;

/// Whether the hub a job with `env` connects to ([`super::socket`]) answers
/// within `within`, and at most [`HELLO_WAIT`]: its socket takes a
/// connection and its first line is `hub_hello`. The bound is on the whole
/// ask, so it runs on its own thread: a connect to a hub that has stopped
/// accepting blocks with no timeout of its own.
pub fn answers(env: &[(String, String)], within: Duration) -> bool {
    let Ok(socket) = super::socket_in(env) else {
        return false;
    };
    let within = within.min(HELLO_WAIT);
    let deadline = Instant::now() + within;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(says_hello(&socket, deadline).unwrap_or(false));
    });
    rx.recv_timeout(within).unwrap_or(false)
}

/// Connect to `socket` and read its first line until `deadline`, however
/// many reads the line takes.
fn says_hello(socket: &Path, deadline: Instant) -> std::io::Result<bool> {
    let mut stream = UnixStream::connect(socket)?;
    let mut line = Vec::new();
    let mut chunk = [0; 4096];
    while !line.contains(&b'\n') && line.len() < HELLO_MAX {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(false);
        }
        // On macOS a hung-up peer can make this fail before its last
        // bytes have been read. The deadline still applies.
        if let Err(error) = stream.set_read_timeout(Some(left))
            && error.kind() != std::io::ErrorKind::InvalidInput
        {
            return Err(error);
        }
        match stream.read(&mut chunk)? {
            0 => break,
            read => line.extend_from_slice(&chunk[..read]),
        }
    }
    let first = line.split(|byte| *byte == b'\n').next().unwrap_or_default();
    Ok(serde_json::from_slice::<Value>(first)
        .is_ok_and(|hello| hello.get("kind").and_then(Value::as_str) == Some("hub_hello")))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixListener;

    use super::*;
    use crate::hermetic;

    #[test]
    fn a_hub_answers_only_once_it_listens_and_says_hello() {
        // Short: a socket path has a length limit.
        let home = hermetic::temp_path("hub");
        std::fs::create_dir_all(&home).unwrap();
        let env = vec![(
            "FIBER_HOME".to_string(),
            home.to_string_lossy().into_owned(),
        )];
        assert!(!answers(&env, HELLO_WAIT), "no socket");
        std::fs::create_dir(home.join("run")).unwrap();
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        let hub = std::thread::spawn(move || {
            for first in ["{\"kind\":\"other\"}\n", "{\"kind\":\"hub_hello\"}\n"] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.write_all(first.as_bytes()).unwrap();
            }
        });
        assert!(!answers(&env, HELLO_WAIT), "not a hub's first line");
        assert!(answers(&env, HELLO_WAIT));
        hub.join().unwrap();
        assert!(!answers(&env, HELLO_WAIT), "the hub is gone");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A hub that takes the connection and never finishes its first line is
    /// given the time asked for in all, not that long for each read.
    #[test]
    fn a_hub_that_never_finishes_its_hello_is_given_only_the_time_asked_for() {
        let home = hermetic::temp_path("hub");
        std::fs::create_dir_all(home.join("run")).unwrap();
        let env = vec![(
            "FIBER_HOME".to_string(),
            home.to_string_lossy().into_owned(),
        )];
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        let hub = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // Until the asker hangs up.
            while stream.write_all(b" ").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let began = Instant::now();
        assert!(!answers(&env, Duration::from_millis(300)));
        let took = began.elapsed();
        assert!(took >= Duration::from_millis(300), "{took:?}");
        assert!(took < HELLO_WAIT, "{took:?}");
        hub.join().unwrap();
        std::fs::remove_dir_all(&home).unwrap();
    }
}
