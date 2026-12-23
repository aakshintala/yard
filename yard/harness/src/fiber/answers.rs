//! Whether Fiber's hub answers: what yard asks before it retries a job that
//! lost the hub (`docs/design/parks.md`, section 1). It asks once and
//! starts no session.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use serde_json::Value;

/// How long a hub that took the connection has to say its first line.
const HELLO_WAIT: Duration = Duration::from_secs(5);
/// The most bytes of that line read.
const HELLO_MAX: u64 = 64 * 1024;

/// Whether the hub a job with `env` connects to ([`super::socket`]) answers:
/// its socket takes a connection and its first line is `hub_hello`.
pub fn answers(env: &[(String, String)]) -> bool {
    let Ok(socket) = super::socket_in(env) else {
        return false;
    };
    let Ok(stream) = UnixStream::connect(socket) else {
        return false;
    };
    if stream.set_read_timeout(Some(HELLO_WAIT)).is_err() {
        return false;
    }
    let mut line = String::new();
    BufReader::new(stream.take(HELLO_MAX))
        .read_line(&mut line)
        .is_ok()
        && serde_json::from_str::<Value>(&line)
            .is_ok_and(|hello| hello.get("kind").and_then(Value::as_str) == Some("hub_hello"))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixListener;

    use super::*;

    #[test]
    fn a_hub_answers_only_once_it_listens_and_says_hello() {
        // Short: a socket path has a length limit.
        let home = std::env::temp_dir().join(format!("yh-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let env = vec![(
            "FIBER_HOME".to_string(),
            home.to_string_lossy().into_owned(),
        )];
        assert!(!answers(&env), "no socket");
        std::fs::create_dir(home.join("run")).unwrap();
        let listener = UnixListener::bind(home.join("run/hub")).unwrap();
        let hub = std::thread::spawn(move || {
            for first in ["{\"kind\":\"other\"}\n", "{\"kind\":\"hub_hello\"}\n"] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.write_all(first.as_bytes()).unwrap();
            }
        });
        assert!(!answers(&env), "not a hub's first line");
        assert!(answers(&env));
        hub.join().unwrap();
        assert!(!answers(&env), "the hub is gone");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
