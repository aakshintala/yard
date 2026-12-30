//! The client side: asking yardd over its socket or URL, and `yard park bundle`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use super::super::actor::{self};
use crate::cli::{CliError, Output};
use crate::store::Store;
use crate::types::TicketId;

use super::*;

/// `yard park bundle` for `caller`: the park's commit, as a bundle the
/// runner on the ticket's host writes, and `park.bundled` recorded. The
/// answer carries the bundle in base64, which the client writes to its
/// `--out`.
pub fn park_bundle(
    store: &Store,
    lanes: &dyn super::super::Lanes,
    ticket: TicketId,
    caller: &actor::Actor,
) -> Result<Output, CliError> {
    let by = caller.name();
    let admin = matches!(caller, actor::Actor::Admin);
    let park = store.park_commit(ticket, &by, admin)?;
    let refused = |why: String| CliError::Service(format!("{ticket}'s commit not bundled: {why}"));
    let bundled = lanes
        .park_bundle(ticket, park.outgoing.clone())?
        .ok_or_else(|| refused("it has no worktree on its host".to_string()))?;
    if let Some(held) = park.held.as_ref().filter(|held| **held != bundled.commit) {
        return Err(refused(format!(
            "the worktree's head is {}, not {}, the head the park holds",
            bundled.commit.0, held.0
        )));
    }
    let Some(bundle) = bundled.bundle else {
        return Err(refused(format!(
            "the runner gave no bundle of {}",
            bundled.commit.0
        )));
    };
    store.record_park_bundle(ticket, &park, &bundled.commit, &by, admin)?;
    let value = serde_json::json!({
        "ticket": ticket,
        "commit": bundled.commit,
        "ref": park.reference,
        "bundle_ref": crate::ports::git::live::bundle::bundle_ref(ticket),
        "bundle": bundle,
    });
    let text = format!("{} {}", bundled.commit.0, park.reference);
    Ok(Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    })
}

/// Send one request to the `yardd` serving `socket` and return its answer.
pub fn ask(socket: &Path, request: &Request) -> Result<Output, CliError> {
    ask_within(socket, request, None)
}

/// [`ask`], giving up on an answer that takes longer than `within`, in all:
/// connecting, sending and every read of the answer, so a peer that trickles
/// bytes does not keep it past `within`. A refused connection, a broken one,
/// or one closed with no answer is [`CliError::Unreachable`]: `yardd` gave no
/// answer, as when it restarts. One that takes longer than `within` once
/// connected is [`CliError::TimedOut`]. An answer that is not text, or not
/// JSON, is neither.
pub fn ask_within(
    socket: &Path,
    request: &Request,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    reply_within(socket, request, within).and_then(Response::outcome)
}

impl Response {
    /// What the command ends with on the command line, `yardd` having answered.
    pub(crate) fn outcome(self) -> Result<Output, CliError> {
        match self {
            Response::Ok(output) => Ok(output),
            Response::Error(error) => Err(error.into()),
        }
    }
}

/// [`ask_within`], telling an answer of `yardd`'s, whose refusal is in the
/// [`Response`], from a request it did not answer.
pub(crate) fn reply_within(
    socket: &Path,
    request: &Request,
    within: Option<Duration>,
) -> Result<Response, CliError> {
    #[cfg(test)]
    refuse_live(&socket.display().to_string(), only_test_socket(socket))?;
    let Some(within) = within else {
        return reply_socket(socket, request);
    };
    // The ask runs on a thread of its own so that the time it takes is the
    // caller's to cut off; one that outlives it ends with the process.
    let (tx, rx) = std::sync::mpsc::channel();
    let (path, request) = (socket.to_path_buf(), request.clone());
    std::thread::spawn(move || {
        let _ = tx.send(reply_socket(&path, &request));
    });
    rx.recv_timeout(within).unwrap_or_else(|_| {
        // A connect to a socket file is refused or made at once, so a cut
        // here is on a `yardd` that was reached.
        Err(CliError::TimedOut(format!(
            "yardd on {} gave no answer in {:?}. Start yardd, or pass --direct \
             to open the database directly (tests and recovery only)",
            socket.display(),
            within
        )))
    })
}

fn reply_socket(socket: &Path, request: &Request) -> Result<Response, CliError> {
    let unreachable = |error: std::io::Error| {
        CliError::Unreachable(format!(
            "yardd is not answering on {}: {error}. Start yardd, or pass --direct \
             to open the database directly (tests and recovery only)",
            socket.display()
        ))
    };
    let mut stream = UnixStream::connect(socket).map_err(unreachable)?;
    let mut body = serde_json::to_vec(request)?;
    body.push(b'\n');
    stream.write_all(&body).map_err(unreachable)?;
    let mut line = String::new();
    match BufReader::new(&stream).read_line(&mut line) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
            return Err(CliError::Service(format!(
                "yardd on {} answered with text that is not UTF-8",
                socket.display()
            )));
        }
        Err(error) => return Err(unreachable(error)),
    }
    if line.trim().is_empty() {
        return Err(CliError::Unreachable(format!(
            "yardd on {} closed the connection with no answer",
            socket.display()
        )));
    }
    Ok(serde_json::from_str(&line)?)
}

/// Send one request to `yardd`'s network API at `url`, its token as the
/// bearer, and return its answer. A URL [`crate::config::check_url`]
/// refuses, or a request with no token, is refused before anything is sent.
pub fn ask_url(url: &str, request: &Request) -> Result<Output, CliError> {
    ask_url_within(url, request, None)
}

/// [`ask_url`], giving up on an answer that takes longer than `within`:
/// [`CliError::Unreachable`] when it was still connecting, else
/// [`CliError::TimedOut`]. A 502, 503 or 504 that carries no yard answer is
/// [`CliError::Unreachable`] too, whatever its body.
pub fn ask_url_within(
    url: &str,
    request: &Request,
    within: Option<Duration>,
) -> Result<Output, CliError> {
    reply_url_within(url, request, within).and_then(Response::outcome)
}

/// [`ask_url_within`], as [`reply_within`] is to [`ask_within`].
pub(crate) fn reply_url_within(
    url: &str,
    request: &Request,
    within: Option<Duration>,
) -> Result<Response, CliError> {
    crate::config::check_url(url).map_err(CliError::Usage)?;
    #[cfg(test)]
    refuse_live(url, only_test_url(url))?;
    let Some(token) = &request.token else {
        return Err(CliError::Usage(format!(
            "{url}: the network API needs a token: set YARD_TOKEN or [client] token_file"
        )));
    };
    let body = Request {
        token: None,
        ..request.clone()
    };
    let endpoint = format!(
        "{}{}",
        url.trim_end_matches('/'),
        super::super::console::COMMAND
    );
    // A refused, broken or timed-out connection is [`CliError::Unreachable`],
    // an answer that does not come in time is [`CliError::TimedOut`];
    // any other failure, such as a TLS one, or an answer that is not UTF-8,
    // is not cured by asking again.
    let unreachable = |error: ureq::Error| {
        let message = format!("yardd is not answering at {url}: {error}");
        match error {
            ureq::Error::Io(ref io) if io.kind() == std::io::ErrorKind::InvalidData => {
                CliError::Service(message)
            }
            ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => {
                CliError::Unreachable(message)
            }
            ureq::Error::Timeout(_) => CliError::TimedOut(message),
            ureq::Error::Io(_) | ureq::Error::ConnectionFailed | ureq::Error::Protocol(_) => {
                CliError::Unreachable(message)
            }
            _ => CliError::Service(message),
        }
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // A redirect could carry the token to another address.
        .max_redirects(0)
        // `check_url` let a plain http URL through because it is loopback,
        // which no proxy of the environment may carry on: the request would
        // cross the network in the clear. An https one is encrypted to its
        // host, whatever proxy tunnels it.
        .proxy(match url.starts_with("http://") {
            true => None,
            false => ureq::Proxy::try_from_env(),
        })
        .user_agent("yard")
        .timeout_global(within)
        // Still connecting at the limit is not reaching `yardd`. Where both
        // limits are met, ureq names the one of the phase it is in.
        .timeout_connect(within)
        .build()
        .into();
    let mut answer = agent
        .post(&endpoint)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(&body)?)
        .map_err(unreachable)?;
    let status = answer.status();
    // A proxy says with these that it got no answer of `yardd`'s to pass on.
    let gateway = matches!(status.as_u16(), 502..=504);
    let limit = response_limit(&request.command);
    let text = match answer
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_string()
    {
        Ok(text) => text,
        // Nor is a gateway's page that cannot be read one of `yardd`'s.
        Err(_) if gateway => String::new(),
        Err(error) => return Err(unreachable(error)),
    };
    match serde_json::from_str(&text) {
        Ok(response) => Ok(response),
        // An empty answer is not `yardd`'s, nor is a gateway's page: it did
        // not answer, as when it restarts behind a proxy.
        Err(_) if gateway || text.trim().is_empty() => Err(CliError::Unreachable(format!(
            "{url} answered {status} with no yard answer"
        ))),
        Err(_) => Err(CliError::Service(format!(
            "{url} answered {status} with no yard answer"
        ))),
    }
}

/// A test client reaches only an address of the test's own: a socket in a
/// temp dir or a loopback URL. Anything else, such as the live `yardd` a
/// lane's environment names, is refused before a byte is sent (t-905).
#[cfg(test)]
fn refuse_live(target: &str, own: bool) -> Result<(), CliError> {
    if own {
        return Ok(());
    }
    Err(CliError::Usage(format!(
        "a test reached for {target}, which is not its own socket or loopback URL: \
         give the client an address from the test's temp dir"
    )))
}

#[cfg(test)]
fn only_test_socket(socket: &Path) -> bool {
    let roots = [
        crate::testing::temp_root().to_path_buf(),
        crate::testing::shared_root().to_path_buf(),
        Path::new("/tmp").to_path_buf(),
    ];
    roots.iter().any(|root| socket.starts_with(root))
}

#[cfg(test)]
fn only_test_url(url: &str) -> bool {
    let host = url
        .split_once("://")
        .map_or(url, |(_, rest)| rest)
        .split(['/', '?'])
        .next()
        .unwrap_or("");
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|own| host == *own || host.strip_prefix(own).is_some_and(|r| r.starts_with(':')))
}

fn response_limit(command: &Command) -> u64 {
    if matches!(
        command,
        Command::Job {
            command: JobCommand::Output { file: Some(_), .. }
        }
    ) {
        // Yardd's configured output file limit bounds this response; base64
        // also expands the bytes beyond that limit in transit.
        u64::MAX
    } else {
        MAX_REQUEST * 64
    }
}

#[cfg(test)]
mod guard {
    use super::*;

    #[test]
    fn output_file_responses_are_not_cut_by_the_ordinary_response_limit() {
        let output = |file| Command::Job {
            command: JobCommand::Output { job: 1, file },
        };
        assert_eq!(response_limit(&output(Some("image".into()))), u64::MAX);
        assert_eq!(response_limit(&output(None)), MAX_REQUEST * 64);
    }

    /// What the client makes of an HTTP answer of `status` with `body`.
    fn answered(status: u16, body: &'static [u8]) -> Result<Output, CliError> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut reader = BufReader::new(listener.accept().unwrap().0);
            let mut length = 0;
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
                let lower = line.to_ascii_lowercase();
                if let Some(value) = lower.strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            std::io::Read::read_exact(&mut reader, &mut vec![0; length]).unwrap();
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let stream = reader.get_mut();
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        });
        let request = Request {
            command: crate::cli::Command::Review {
                command: crate::cli::ReviewCommand::AutoMerge,
            },
            stdin: String::new(),
            token: Some("t".into()),
        };
        ask_url(&url, &request)
    }

    #[test]
    fn a_gateway_status_with_no_yard_answer_is_unreachable_whatever_its_body() {
        for status in [502, 503, 504] {
            for body in [&b""[..], b"<html>Bad Gateway</html>", b"\xff\xfe"] {
                let error = answered(status, body).unwrap_err();
                assert!(
                    matches!(error, CliError::Unreachable(_)),
                    "{status} {body:?}: {error:?}"
                );
            }
        }
        // Another status's page is not a gateway's.
        let error = answered(500, b"<html>Server Error</html>").unwrap_err();
        assert!(matches!(error, CliError::Service(_)), "{error:?}");
    }

    #[test]
    fn an_error_yardd_answers_stays_its_error_under_a_gateway_status() {
        let body: &[u8] = serde_json::to_vec(&Response::Error("unauthorized".into()))
            .unwrap()
            .leak();
        for status in [401, 503] {
            let error = answered(status, body).unwrap_err();
            assert!(
                matches!(&error, CliError::Service(why) if why == "unauthorized"),
                "{status}: {error:?}"
            );
        }
    }

    #[test]
    fn a_test_client_refuses_an_address_that_is_not_its_own() {
        assert!(!only_test_socket(Path::new("/var/lib/yard/yardd.sock")));
        assert!(only_test_socket(
            &crate::testing::temp_root().join("a.sock")
        ));
        assert!(!only_test_url("https://yard.example.org/x"));
        assert!(only_test_url("http://127.0.0.1:8080"));
        let request = Request {
            command: crate::cli::Command::Review {
                command: crate::cli::ReviewCommand::AutoMerge,
            },
            stdin: String::new(),
            token: Some("t".into()),
        };
        let live = ask(Path::new("/var/lib/yard/yardd.sock"), &request).unwrap_err();
        assert!(live.to_string().contains("not its own"), "{live}");
        let url = ask_url("https://yard.example.org", &request).unwrap_err();
        assert!(url.to_string().contains("not its own"), "{url}");
    }
}
