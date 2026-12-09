//! `yardd`'s own git (t-360), end to end: the real `yardd` started with
//! `--config` and no `YARD_CONFIG`, the real `yard` credential helper, and
//! a branch push to `github.com` that a local stand-in answers: it takes
//! the push through a proxy tunnel with a certificate of its own, and
//! records the credentials the push sends. A local stand-in for the GitHub
//! API makes the App's token. The push must send that token, with `[client]
//! url` set or not and `YARD_URL` in `yardd`'s environment or not.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rsa::RsaPrivateKey;
use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
use yard::ports::github::live::TokenCache;

/// What a ready file another process writes holds, read once it parses: a
/// reader that goes as soon as the file exists can see part of it (t-421,
/// t-429). Fails after 30 seconds.
fn ready_file<T: std::str::FromStr>(path: &Path, what: &str) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let text = std::fs::read_to_string(path);
        if let Some(value) = text.as_deref().ok().and_then(|t| t.trim().parse().ok()) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: never complete in {}: {text:?}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The daemon, killed when the test ends.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The part of GitHub's API the token needs: the App's installation on the
/// repo, and a token for it.
fn github_api() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream));
        }
    });
    port
}

fn answer(mut stream: TcpStream) {
    let mut seen = Vec::new();
    let mut byte = [0u8; 1];
    while !seen.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        seen.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&seen).to_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
        .unwrap_or(0usize);
    let mut body = vec![0u8; length];
    let _ = stream.read_exact(&mut body);
    let line = head.lines().next().unwrap_or_default().to_string();
    let (status, json) = if line.contains("/access_tokens") {
        (
            "201 Created",
            r#"{"token":"ghs_app","expires_at":"2099-01-01T00:00:00Z"}"#,
        )
    } else if line.contains("/installation") {
        ("200 OK", r#"{"id":7,"app_slug":"agents"}"#)
    } else {
        ("404 Not Found", "{}")
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{json}",
        json.len()
    );
}

/// A proxy that tunnels to a TLS server of its own holding `github.com`'s
/// name: it asks for credentials, and writes what the retried request sends
/// to `seen`.
const PROXY: &str = r#"
import os, socketserver, ssl, sys
cert, key, seen, ready = sys.argv[1:5]
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(cert, key)
class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        while self.rfile.readline().strip():
            pass
        self.wfile.write(b"HTTP/1.1 200 Connection established\r\n\r\n")
        self.wfile.flush()
        tls = context.wrap_socket(self.connection, server_side=True)
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = tls.recv(4096)
            if not chunk:
                return
            data += chunk
        auth = [l for l in data.decode().split("\r\n") if l.lower().startswith("authorization:")]
        if auth:
            open(seen, "w").write(auth[0].split(":", 1)[1].strip())
            tls.sendall(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        else:
            tls.sendall(b"HTTP/1.1 401 Unauthorized\r\nwww-authenticate: Basic realm=\"x\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        tls.close()
class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
server = Server(("127.0.0.1", 0), Handler)
# Write the port whole; the test also reads `ready` only once it parses.
with open(ready + ".tmp", "w") as f:
    f.write(str(server.server_address[1]))
os.replace(ready + ".tmp", ready)
server.serve_forever()
"#;

fn run(dir: &Path, program: &str, args: &[&str]) {
    let out = Command::new(program)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn yardd_started_with_config_pushes_a_branch_with_the_apps_token() {
    let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
    let pem = key.to_pkcs1_pem(LineEnding::LF).unwrap();
    let api = github_api();
    for (client_url, yard_url) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = PathBuf::from("/tmp").join(format!(
            "yardd-push-{}-{client_url}-{yard_url}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in [
            "clones",
            "worktrees",
            "jobs",
            "tmp",
            "backups",
            "keys",
            "tls",
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("keys/agents.pem"), pem.as_bytes()).unwrap();
        std::fs::write(dir.join("keys/reviewer.pem"), pem.as_bytes()).unwrap();
        let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
        let mut text = include_str!("../yard.example.toml")
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
            .replace(
                "api = \"https://api.github.com\"",
                &format!("api = \"http://127.0.0.1:{api}\""),
            )
            .replace(
                "briefs = \"briefs\"",
                &format!("briefs = {:?}", briefs.display().to_string()),
            );
        if client_url {
            // An address nothing listens on: only the socket can answer.
            text = text.replacen("[client]\n", "[client]\nurl = \"http://127.0.0.1:9\"\n", 1);
        }
        std::fs::write(dir.join("yard.toml"), &text).unwrap();
        let config = yard::config::Config::load(&dir.join("yard.toml")).unwrap();

        let daemon = {
            let mut command = Command::new(env!("CARGO_BIN_EXE_yardd"));
            command
                .arg("--config")
                .arg(dir.join("yard.toml"))
                .env_remove("YARD_CONFIG")
                .env_remove("YARD_TOKEN")
                .env_remove("https_proxy")
                .env_remove("HTTPS_PROXY")
                .env_remove("http_proxy")
                .env_remove("HTTP_PROXY")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if yard_url {
                command.env("YARD_URL", "http://127.0.0.1:9");
            } else {
                command.env_remove("YARD_URL");
            }
            Daemon(command.spawn().unwrap())
        };
        let deadline = Instant::now() + Duration::from_secs(60);
        while std::os::unix::net::UnixStream::connect(&config.service.socket).is_err() {
            assert!(Instant::now() < deadline, "yardd never listened");
            std::thread::sleep(Duration::from_millis(100));
        }

        // The stand-in for github.com's git server.
        let tls = dir.join("tls");
        run(
            &dir,
            "openssl",
            &[
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-keyout",
                tls.join("key.pem").to_str().unwrap(),
                "-out",
                tls.join("cert.pem").to_str().unwrap(),
                "-days",
                "1",
                "-subj",
                "/CN=github.com",
                "-addext",
                "subjectAltName=DNS:github.com",
            ],
        );
        let script = tls.join("proxy.py");
        std::fs::write(&script, PROXY).unwrap();
        let (seen, ready) = (tls.join("seen"), tls.join("ready"));
        let proxy = Daemon(
            Command::new("python3")
                .args(["-I"])
                .arg(&script)
                .arg(tls.join("cert.pem"))
                .arg(tls.join("key.pem"))
                .arg(&seen)
                .arg(&ready)
                .spawn()
                .unwrap(),
        );
        let port: u16 = ready_file(&ready, "the stand-in's port");

        // A branch to push, in a repo whose origin is GitHub's.
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        run(&work, "git", &["init", "-q", "-b", "t-1"]);
        run(
            &work,
            "git",
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "one",
            ],
        );
        run(
            &work,
            "git",
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/example/widgets.git",
            ],
        );

        // yardd's own git, wired as `yardd` wires it from `--config`.
        let ports = yard::cli::live_ports(
            &config,
            Path::new(env!("CARGO_BIN_EXE_yard")),
            Some("example/widgets"),
            &TokenCache::default(),
        )
        .unwrap();
        let mut push = Command::new("git");
        push.args(["push", "origin", "t-1"])
            .current_dir(&work)
            .env_remove("YARD_CONFIG")
            .env_remove("YARD_TOKEN")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("https_proxy", format!("http://127.0.0.1:{port}"))
            .env("GIT_SSL_CAINFO", tls.join("cert.pem"));
        if yard_url {
            push.env("YARD_URL", "http://127.0.0.1:9");
        } else {
            push.env_remove("YARD_URL");
        }
        for (name, value) in ports.git.env().unwrap() {
            match value {
                Some(value) => push.env(name, value),
                None => push.env_remove(name),
            };
        }
        let out = push.output().unwrap();
        // The stand-in refuses the push after reading its credentials.
        assert!(!out.status.success());
        let sent = std::fs::read_to_string(&seen).unwrap_or_else(|_| {
            panic!(
                "the push sent no credentials ({client_url}, {yard_url}): {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        let expected = format!("Basic {}", base64("x-access-token:ghs_app"));
        assert_eq!(
            sent, expected,
            "client url {client_url}, YARD_URL {yard_url}"
        );
        drop(proxy);
        drop(daemon);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn base64(text: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
