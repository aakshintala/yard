//! One HTTP/2 request, for Apple's push service, which takes no other
//! version. A connection is made for each send and closed after it: sends
//! are few, and a connection kept open would need its own thread.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::{Answer, parse_retry_after};

/// Send `request`, an `https` request, over HTTP/2, all of it held to
/// `limit`. `Err` when no answer came.
pub fn send(request: ureq::http::Request<Vec<u8>>, limit: Duration) -> Result<Answer, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("starting the HTTP/2 client: {error}"))?;
    runtime.block_on(async {
        tokio::time::timeout(limit, exchange(request))
            .await
            .map_err(|_| format!("no answer in {}s", limit.as_secs()))?
    })
}

async fn exchange(request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String> {
    let host = request
        .uri()
        .host()
        .ok_or("the request names no host")?
        .to_string();
    let tcp = tokio::net::TcpStream::connect((host.as_str(), 443))
        .await
        .map_err(|error| format!("connecting to {host}: {error}"))?;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|error| error.to_string())?
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let name = rustls::pki_types::ServerName::try_from(host.clone())
        .map_err(|error| format!("{host}: {error}"))?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|error| format!("TLS to {host}: {error}"))?;
    let (mut client, connection) = ::h2::client::handshake(tls)
        .await
        .map_err(|error| format!("HTTP/2 to {host}: {error}"))?;
    let driver = tokio::spawn(connection);
    let (parts, body) = request.into_parts();
    let (answer, mut stream) = client
        .send_request(ureq::http::Request::from_parts(parts, ()), false)
        .map_err(|error| format!("sending to {host}: {error}"))?;
    stream
        .send_data(bytes::Bytes::from(body), true)
        .map_err(|error| format!("sending to {host}: {error}"))?;
    let response = answer
        .await
        .map_err(|error| format!("the answer from {host}: {error}"))?;
    drop(client);
    driver.abort();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_retry_after(value, SystemTime::now()));
    Ok(Answer {
        status: response.status().as_u16(),
        retry_after,
    })
}
