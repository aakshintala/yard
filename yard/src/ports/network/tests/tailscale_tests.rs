//! Local HTTP contract tests: no Tailscale account or live network is used.
use super::*;
use crate::ports::network::tailscale::Tailscale;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

#[derive(Default)]
struct State {
    present: bool,
    requests: Vec<(String, String, String)>,
}

struct Server {
    addr: std::net::SocketAddr,
    state: Arc<Mutex<State>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let data = state.clone();
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0; 4096];
                let end = loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let headers = String::from_utf8(bytes[..end].to_vec()).unwrap();
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while bytes.len() < end + length {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&buf[..n]);
                }
                let body = String::from_utf8(bytes[end..end + length].to_vec()).unwrap();
                let line = headers.lines().next().unwrap().to_string();
                let mut s = data.lock().unwrap();
                s.requests
                    .push((line.clone(), headers.clone(), body.clone()));
                let (code, extra, answer) = if line.starts_with("POST /oauth/token ") {
                    if body.contains("denied-client-credential") {
                        (
                            401,
                            "",
                            json!({"message":"client-secret token-secret join-secret"}),
                        )
                    } else {
                        (200, "", json!({"access_token":"token-secret"}))
                    }
                } else if line.starts_with("POST /tailnet/-/keys ") {
                    (200, "", json!({"key":"join-secret"}))
                } else if line.contains("hostname=lost") {
                    continue;
                } else if line.contains("hostname=limited") {
                    (429, "Retry-After: 17\r\n", json!({}))
                } else if line.starts_with("GET /tailnet/-/devices?") {
                    let devices: Vec<Value> = if s.present {
                        vec![
                            json!({"nodeId":"shared-one","hostname":"shared-host"}),
                            json!({"nodeId":"other","hostname":"other-host"}),
                        ]
                    } else {
                        vec![]
                    };
                    (200, "", json!({"devices": devices}))
                } else if line.starts_with("GET /device/untagged ") {
                    (200, "", json!({"tags":["tag:other"]}))
                } else if line.starts_with("GET /device/shared-one ") && s.present {
                    (200, "", json!({"tags":["tag:yard-rented"]}))
                } else if line.starts_with("DELETE /device/shared-one ") && s.present {
                    s.present = false;
                    (200, "", json!({}))
                } else {
                    (404, "", json!({}))
                };
                let text = answer.to_string();
                write!(stream, "HTTP/1.1 {code} OK\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).unwrap();
            }
        });
        Self {
            addr,
            state,
            worker: Some(worker),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        drop(TcpStream::connect(self.addr));
        self.worker.take().unwrap().join().unwrap();
    }
}

#[test]
fn tailscale_contract_and_failure_safety() {
    let server = Server::start();
    let dir = crate::testing::TempDir::new("network", "tailscale");
    let path = dir.path().join("key");
    std::fs::write(&path, "client-id\nclient-secret\n").unwrap();
    let port = Tailscale::with_base(
        path.clone(),
        "tag:yard-rented".into(),
        format!("http://{}", server.addr),
    );
    shared(&port, || {
        server.state.lock().unwrap().present = true;
        Device {
            id: "shared-one".into(),
            name: "shared-host".into(),
        }
    });
    assert_eq!(port.find("lost"), Err(Failure::NoAnswer));
    assert_eq!(port.find("limited"), Err(Failure::Busy(Some(17))));
    assert!(matches!(port.remove("untagged"), Err(Failure::Refused(_))));
    {
        let state = server.state.lock().unwrap();
        assert!(
            !state
                .requests
                .iter()
                .any(|(line, _, _)| line.starts_with("DELETE /device/untagged"))
        );
        let (_, headers, body) = state
            .requests
            .iter()
            .find(|(line, _, _)| line.starts_with("POST /tailnet/-/keys "))
            .unwrap();
        assert!(
            headers
                .to_lowercase()
                .contains("authorization: bearer token-secret")
        );
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({"keyType":"auth","expirySeconds":600,"capabilities":{"devices":{"create":{"reusable":false,"ephemeral":false,"preauthorized":true,"tags":["tag:yard-rented"]}}}})
        );
        let (_, _, body) = state
            .requests
            .iter()
            .find(|(line, _, _)| line.starts_with("POST /oauth/token "))
            .unwrap();
        assert_eq!(
            body,
            "client_id=client-id&client_secret=client-secret&grant_type=client_credentials"
        );
    }
    std::fs::write(&path, "client-id\ndenied-client-credential\n").unwrap();
    let error = format!("{:?}", port.join_key());
    for secret in [
        "client-secret",
        "denied-client-credential",
        "token-secret",
        "join-secret",
    ] {
        assert!(!error.contains(secret));
    }
    assert!(matches!(port.join_key(), Err(Failure::Refused(_))));
    std::fs::write(&path, "client-id\nclient-secret\nextra\n").unwrap();
    assert!(matches!(port.join_key(), Err(Failure::Refused(_))));
}
