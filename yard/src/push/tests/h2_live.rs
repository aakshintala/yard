//! The HTTP/2 path Apple's push service is sent through, against a fake
//! HTTP/2 server over TLS on this machine: the handshake, the request's
//! framing and the answer, a success and an error.

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::push::h2::send_via;

const CERT: &[u8] = include_bytes!("fixtures/localhost.cert.der");
const KEY: &[u8] = include_bytes!("fixtures/localhost.key.der");

/// What the fake server saw of one request.
struct Seen {
    path: String,
    topic: String,
    body: Vec<u8>,
}

/// Serve one request on each of `answers`' connections: answer
/// `(status, retry-after)` and report what came. Returns the port.
fn serve(answers: Vec<(u16, Option<&'static str>)>) -> (u16, mpsc::Receiver<Seen>) {
    let (port_tx, port_rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(CERT.to_vec())],
                PrivateKeyDer::from(PrivatePkcs8KeyDer::from(KEY.to_vec())),
            )
            .unwrap();
            config.alpn_protocols = vec![b"h2".to_vec()];
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            port_tx.send(listener.local_addr().unwrap().port()).unwrap();
            for (status, retry_after) in answers {
                let (tcp, _) = listener.accept().await.unwrap();
                let tls = acceptor.accept(tcp).await.unwrap();
                let mut connection = ::h2::server::handshake(tls).await.unwrap();
                let (request, mut respond) = connection.accept().await.unwrap().unwrap();
                let (parts, mut body) = request.into_parts();
                let mut bytes = Vec::new();
                while let Some(chunk) = body.data().await {
                    let chunk = chunk.unwrap();
                    let _ = body.flow_control().release_capacity(chunk.len());
                    bytes.extend_from_slice(&chunk);
                }
                seen_tx
                    .send(Seen {
                        path: parts.uri.path().to_string(),
                        topic: parts.headers["apns-topic"].to_str().unwrap().to_string(),
                        body: bytes,
                    })
                    .unwrap();
                let mut answer = ureq::http::Response::builder().status(status);
                if let Some(wait) = retry_after {
                    answer = answer.header("retry-after", wait);
                }
                respond
                    .send_response(answer.body(()).unwrap(), true)
                    .unwrap();
                // Keep the connection until the client has read the answer.
                let _ = tokio::time::timeout(Duration::from_secs(2), connection.accept()).await;
            }
        });
    });
    (port_rx.recv().unwrap(), seen_rx)
}

fn request(body: &str) -> ureq::http::Request<Vec<u8>> {
    ureq::http::Request::post("https://localhost/3/device/abc")
        .version(ureq::http::Version::HTTP_2)
        .header("apns-topic", "dev.yard.app")
        .body(body.as_bytes().to_vec())
        .unwrap()
}

fn root() -> Option<CertificateDer<'static>> {
    Some(CertificateDer::from(CERT.to_vec()))
}

#[test]
fn a_send_reaches_an_http2_server_over_tls_and_its_status_comes_back() {
    let (port, seen) = serve(vec![(200, None)]);
    let answer = send_via(request("{\"a\":1}"), Duration::from_secs(10), port, root()).unwrap();
    assert_eq!((answer.status, answer.retry_after), (200, None));
    let seen = seen.recv().unwrap();
    assert_eq!(seen.path, "/3/device/abc");
    assert_eq!(seen.topic, "dev.yard.app");
    assert_eq!(seen.body, b"{\"a\":1}");
}

#[test]
fn an_error_status_and_its_retry_after_come_back() {
    let (port, _seen) = serve(vec![(429, Some("7"))]);
    let answer = send_via(request("{}"), Duration::from_secs(10), port, root()).unwrap();
    assert_eq!(answer.status, 429);
    assert_eq!(answer.retry_after, Some(Duration::from_secs(7)));
}

#[test]
fn a_server_the_client_does_not_trust_is_an_error_and_so_is_a_closed_port() {
    let (port, _seen) = serve(vec![(200, None)]);
    let error = send_via(request("{}"), Duration::from_secs(10), port, None).unwrap_err();
    assert!(error.contains("TLS"), "{error}");
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let error = send_via(request("{}"), Duration::from_secs(10), port, root()).unwrap_err();
    assert!(error.contains("connecting to localhost"), "{error}");
}
