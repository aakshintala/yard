//! A local HTTP server that replays a script of answers in order, one per
//! connection, and keeps what it was sent. Nothing reaches github.com.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

/// One scripted answer, for the request line it expects (`GET /path?query`).
pub(crate) struct Reply {
    pub(crate) expect: String,
    pub(crate) status: u16,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: String,
    /// Promise more body than is sent, then close: a read that fails.
    pub(crate) cut: bool,
    /// Run just before this answer is written, so a test can move a clock
    /// between two calls.
    pub(crate) before_send: Option<Box<dyn Fn() + Send>>,
}

/// `status` with `body`, for the request `expect`.
pub(crate) fn reply(expect: &str, status: u16, body: &str) -> Reply {
    Reply {
        expect: expect.to_string(),
        status,
        headers: Vec::new(),
        body: body.to_string(),
        cut: false,
        before_send: None,
    }
}

impl Reply {
    /// Send the headers and the status, then drop the connection mid-body.
    pub(crate) fn cut(mut self) -> Reply {
        self.cut = true;
        self
    }

    pub(crate) fn header(mut self, name: &'static str, value: &str) -> Reply {
        self.headers.push((name, value.to_string()));
        self
    }

    pub(crate) fn before_send(mut self, hook: impl Fn() + Send + 'static) -> Reply {
        self.before_send = Some(Box::new(hook));
        self
    }
}

/// A request the stub was sent.
#[derive(Debug, Clone)]
pub(crate) struct Sent {
    /// `METHOD /path?query`.
    pub(crate) line: String,
    pub(crate) authorization: String,
    pub(crate) if_none_match: Option<String>,
    pub(crate) body: String,
}

pub(crate) struct Stub {
    pub(crate) url: String,
    sent: Arc<Mutex<Vec<Sent>>>,
}

impl Stub {
    /// Serve `script` in order. A request that does not match the next line
    /// gets a 599, which fails the call under test.
    pub(crate) fn start(script: Vec<Reply>) -> Stub {
        let mut script = script.into_iter();
        Stub::spawn(move |line| {
            let reply = script.next()?;
            Some(match reply.expect == line {
                true => reply,
                false => Reply {
                    status: 599,
                    body: format!("expected `{}`", reply.expect),
                    ..reply
                },
            })
        })
    }

    /// Answer every request with what `answer` makes of its line, for as long
    /// as the test runs.
    pub(crate) fn serve(answer: impl Fn(&str) -> Reply + Send + 'static) -> Stub {
        Stub::spawn(move |line| Some(answer(line)))
    }

    fn spawn(mut next: impl FnMut(&str) -> Option<Reply> + Send + 'static) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        thread::spawn(move || {
            loop {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream);
                let request = read_request(&mut reader);
                let mut reply = next(&request.line);
                if asks_for_every_permission(&request)
                    && let Some(reply) = &mut reply
                {
                    reply.status = 599;
                    reply.body = "a token was asked for without permissions".to_string();
                }
                log.lock().unwrap().push(request);
                let Some(reply) = reply else {
                    return;
                };
                if let Some(hook) = &reply.before_send {
                    hook();
                }
                let promised = reply.body.len() + if reply.cut { 100 } else { 0 };
                let mut head = format!(
                    "HTTP/1.1 {} Stub\r\ncontent-type: application/json\r\n\
                     content-length: {promised}\r\nconnection: close\r\n",
                    reply.status
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                let mut stream = reader.into_inner();
                let _ = stream.write_all(format!("{head}\r\n{}", reply.body).as_bytes());
            }
        });
        Stub { url, sent }
    }

    /// Every request sent so far, oldest first.
    pub(crate) fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    /// The request lines sent so far.
    pub(crate) fn lines(&self) -> Vec<String> {
        self.sent().into_iter().map(|sent| sent.line).collect()
    }
}

/// Whether `request` makes a token and names no permissions, which GitHub
/// answers with everything the App has. No test may send one.
fn asks_for_every_permission(request: &Sent) -> bool {
    let named = |body: &str| {
        let body: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        (body["permissions"].as_object()).is_some_and(|set| !set.is_empty())
    };
    request.line.ends_with("/access_tokens") && !named(&request.body)
}

fn read_request(reader: &mut impl BufRead) -> Sent {
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    let mut words = first.split_whitespace();
    let line = format!(
        "{} {}",
        words.next().unwrap_or(""),
        words.next().unwrap_or("")
    );
    let mut length = 0;
    let mut authorization = String::new();
    let mut if_none_match = None;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').unwrap_or((header, ""));
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().unwrap(),
            "if-none-match" => if_none_match = Some(value.trim().to_string()),
            "authorization" => authorization = value.trim().to_string(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Sent {
        line,
        authorization,
        if_none_match,
        body: String::from_utf8(body).unwrap(),
    }
}
