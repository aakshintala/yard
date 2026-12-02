//! A local HTTP server that replays a script of answers in order, one per
//! connection, and keeps what it was sent. Nothing reaches github.com.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

/// One scripted answer, for the request line it expects (`GET /path?query`).
pub struct Reply {
    pub expect: String,
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

/// `status` with `body`, for the request `expect`.
pub fn reply(expect: &str, status: u16, body: &str) -> Reply {
    Reply {
        expect: expect.to_string(),
        status,
        headers: Vec::new(),
        body: body.to_string(),
    }
}

impl Reply {
    pub fn header(mut self, name: &'static str, value: &str) -> Reply {
        self.headers.push((name, value.to_string()));
        self
    }
}

/// A request the stub was sent.
#[derive(Debug, Clone)]
pub struct Sent {
    /// `METHOD /path?query`.
    pub line: String,
    pub authorization: String,
    pub body: String,
}

pub struct Stub {
    pub url: String,
    sent: Arc<Mutex<Vec<Sent>>>,
}

impl Stub {
    /// Serve `script` in order. A request that does not match the next line
    /// gets a 599, which fails the call under test.
    pub fn start(script: Vec<Reply>) -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        thread::spawn(move || {
            for reply in script {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(stream);
                let request = read_request(&mut reader);
                let (status, body) = if request.line == reply.expect {
                    (reply.status, reply.body.clone())
                } else {
                    (599, format!("expected `{}`", reply.expect))
                };
                log.lock().unwrap().push(request);
                let mut head = format!(
                    "HTTP/1.1 {status} Stub\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n",
                    body.len()
                );
                for (name, value) in &reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                let mut stream = reader.into_inner();
                let _ = stream.write_all(format!("{head}\r\n{body}").as_bytes());
            }
        });
        Stub { url, sent }
    }

    /// Every request sent so far, oldest first.
    pub fn sent(&self) -> Vec<Sent> {
        self.sent.lock().unwrap().clone()
    }

    /// The request lines sent so far.
    pub fn lines(&self) -> Vec<String> {
        self.sent().into_iter().map(|sent| sent.line).collect()
    }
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
            "authorization" => authorization = value.trim().to_string(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    Sent {
        line,
        authorization,
        body: String::from_utf8(body).unwrap(),
    }
}
