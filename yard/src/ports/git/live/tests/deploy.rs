//! A worktree made under a yard binary that a deploy has since replaced and
//! deleted, pushed to a remote that asks for credentials.

use std::sync::Arc;
use std::sync::mpsc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

const CERT: &[u8] = include_bytes!("../../../../push/tests/fixtures/localhost.cert.der");
const KEY: &[u8] = include_bytes!("../../../../push/tests/fixtures/localhost.key.der");

/// A git remote over https on this machine that answers every request 401
/// until it is sent credentials, then 403. Returns the port and the
/// `Authorization` header of each request that had one.
fn challenging_remote() -> (u16, mpsc::Receiver<String>) {
    let (port_tx, port_rx) = mpsc::channel();
    let (seen_tx, seen_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async move {
            let config = rustls::ServerConfig::builder_with_provider(Arc::new(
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
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            port_tx.send(listener.local_addr().unwrap().port()).unwrap();
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    continue;
                };
                // One request per connection: the head, no body is read.
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if tls.read_exact(&mut byte).await.is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let auth = head.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("authorization")
                        .then(|| value.trim().to_string())
                });
                let answer = match auth {
                    Some(auth) => {
                        let _ = seen_tx.send(auth);
                        "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                    None => {
                        "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"yard\"\r\n\
                         Content-Length: 0\r\nConnection: close\r\n\r\n"
                    }
                };
                let _ = tls.write_all(answer.as_bytes()).await;
                let _ = tls.shutdown().await;
            }
        });
    });
    (port_rx.recv().unwrap(), seen_rx)
}

/// A `yard` that answers a credential request with `token`.
fn helper_stub(dir: &Path, token: &str) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let script = dir.join("yard");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ncat >/dev/null\nprintf 'username=x-access-token\\npassword={token}\\n'\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// A deploy moves yardd to a new binary and deletes the old deploy
/// directory. The worktree was made under the old binary and is pushed
/// without being made again. The remote asks for credentials during that
/// push, and the answer must come from the new binary: git runs the
/// helper, so a worktree still naming the old path would fail to run it.
///
/// The remote is not github.com, whose helper is the one yard sets. The
/// worktree's helper for this host reads the github.com one when git asks, so
/// it is the helper as the push finds it that answers.
#[test]
fn a_push_after_a_deploy_is_authenticated_by_the_new_binary_with_the_old_one_gone() {
    let mut sandbox = Sandbox::new();
    let old_dir = sandbox.root.join("deploy-old");
    sandbox.git.yard = Some(helper_stub(&old_dir, "old-token"));
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();

    let (port, seen) = challenging_remote();
    let clone = sandbox.git.clones.join(REPO);
    let url = format!("https://localhost:{port}/{REPO}.git");
    sandbox.run(&clone, &["remote", "set-url", "origin", &url]);
    // The server's certificate is a fixture of no authority.
    sandbox.run(&clone, &["config", "http.sslVerify", "false"]);
    let reader = sandbox.root.join("read-github-helper");
    fs::write(
        &reader,
        format!(
            "#!/bin/sh\nh=$(git -C '{}' config --worktree --get-all \
             credential.https://github.com.helper | tail -n 1)\n\
             eval \"${{h#!}} \\\"\\$@\\\"\"\n",
            worktree.path.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&reader, fs::Permissions::from_mode(0o755)).unwrap();
    let host_helper = format!("credential.https://localhost:{port}.helper");
    let reader = format!("!{}", reader.display());
    sandbox.run(
        &worktree.path,
        &["config", "--worktree", &host_helper, &reader],
    );

    // The deploy.
    sandbox.git.yard = Some(helper_stub(&sandbox.root.join("deploy-new"), "new-token"));
    fs::remove_dir_all(&old_dir).unwrap();
    // The remote refuses what it was sent, but not before it was asked.
    sandbox.git.push(&worktree, None).unwrap_err();

    let mut sent = Vec::new();
    while let Ok(auth) = seen.try_recv() {
        sent.push(auth);
    }
    // `x-access-token:new-token`.
    let new = "Basic eC1hY2Nlc3MtdG9rZW46bmV3LXRva2Vu";
    assert!(sent.iter().any(|auth| auth == new), "sent: {sent:?}");
}
