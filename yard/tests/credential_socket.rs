//! `yardd`'s own git (t-360): its credential helper is the real `yard`
//! binary, given the config `yardd` was started with. It asks `yardd` on the
//! socket, with no token, whatever `YARD_CONFIG`, `YARD_URL` or `[client]
//! url` hold, and git's answer is the App's token. A role session's git in
//! the role's own account asks the same way, with a token bound to that
//! account (t-1999).

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use yard::config::Config;
use yard::ports::clock::SystemClock;
use yard::ports::git::live::LiveGit;
use yard::service::actor::{self, Actor};
use yard::service::server::{Request, Response};
use yard::store::{Activating, Started, Store, Subject};
use yard::types::Timestamp;

/// A fresh dir named for `name`, with a `yard.toml` whose `[client] url` names
/// an address nothing listens on: only the socket can answer.
fn home(name: &str) -> (PathBuf, Config) {
    let dir =
        PathBuf::from("/tmp").join(format!("credential-socket-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("clones")).unwrap();
    let text = include_str!("../yard.example.toml").replacen(
        "[client]\n",
        "[client]\nurl = \"http://127.0.0.1:9\"\n",
        1,
    );
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = Config::parse(&text, &dir).unwrap();
    (dir, config)
}

/// Run `git credential fill` in `dir` with the socket helper, holding `token`
/// and with `YARD_URL` set to `url`. Returns the one request that came to
/// the socket, once git has its answer.
fn fill(dir: &Path, config: &Config, token: Option<&str>, url: Option<&str>) -> Request {
    let listener = UnixListener::bind(&config.service.socket).unwrap();
    let peer = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let request: Request = serde_json::from_str(&line).unwrap();
        let output = serde_json::json!({
            "value": null, "text": "ghs_app", "code": 0, "raw": false
        });
        let answer = Response::Ok(serde_json::from_value(output).unwrap());
        serde_json::to_writer(&mut stream, &answer).unwrap();
        stream.write_all(b"\n").unwrap();
        request
    });

    let mut git = LiveGit::new(dir.join("clones"), dir.join("worktrees"));
    git.credential_config = Some(dir.join("yard.toml"));
    git.credential_socket = true;
    git.token = token.map(str::to_string);
    git.yard = Some(PathBuf::from(env!("CARGO_BIN_EXE_yard")));
    let mut fill = hermetic::command("git");
    fill.args(["credential", "fill"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if let Some(url) = url {
        fill.env("YARD_URL", url);
    }
    for (name, value) in git.env().unwrap() {
        match value {
            Some(value) => fill.env(name, value),
            None => fill.env_remove(name),
        };
    }
    let mut fill = fill.spawn().unwrap();
    fill.stdin
        .take()
        .unwrap()
        .write_all(b"protocol=https\nhost=github.com\npath=example/widgets.git\n\n")
        .unwrap();
    let out = fill.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&out.stdout).into_owned();
    // Before the join, which would wait for a request that never came.
    assert!(out.contains("password=ghs_app"), "{url:?}: {out}");
    let request = peer.join().unwrap();
    assert!(
        format!("{:?}", request.command).contains("GhToken"),
        "{:?}",
        request.command
    );
    request
}

#[test]
fn yardds_git_gets_the_apps_token_by_socket_with_client_url_set_and_yard_url_or_not() {
    for url in [None, Some("http://127.0.0.1:9")] {
        let (dir, config) = home(&format!("own-{}", url.is_some()));
        let request = fill(&dir, &config, None, url);
        assert_eq!(request.token, None, "{url:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// The helper carries a session's account-bound token to the socket, where it
/// is the role's from that account and nobody's from another or over the
/// network.
#[test]
fn a_role_accounts_git_sends_its_bound_token_by_socket_with_yard_url_set_or_not() {
    for url in [None, Some("http://127.0.0.1:9")] {
        let (dir, config) = home(&format!("bound-{}", url.is_some()));
        let mut routing = config.park_routing();
        let activating = Activating {
            wake_on: Vec::new(),
            max_parallel: 1,
            max_minutes: 30,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        };
        routing
            .activating
            .insert("surveyor".to_string(), activating);
        let store = Store::open(&config.database, Arc::new(SystemClock))
            .unwrap()
            .with_routing(routing);
        let activation = store
            .start_activation("surveyor", Subject::parse("improve").unwrap(), "admin")
            .unwrap()
            .id;
        let started = Started {
            key: "act-1".to_string(),
            stable_hash: "0".repeat(16),
            ..Started::default()
        };
        store.mark_running(activation, &started).unwrap();
        let own = actor::own_uid();
        let account = own + 1;
        store
            .issue_activation_token_for(
                activation,
                "surveyor",
                &actor::hash("yard_role_bound"),
                Timestamp(i64::MAX),
                Some(account),
            )
            .unwrap();

        let request = fill(&dir, &config, Some("yard_role_bound"), url);
        let token = request.token.expect("the helper sent no token");
        let from = |peer| {
            actor::resolve(&store, &config, Some(&token), peer, own)
                .unwrap()
                .actor
        };
        assert_eq!(
            from(account),
            Actor::Identity("role:surveyor".to_string()),
            "{url:?}"
        );
        assert_eq!(from(account + 1), Actor::Uid(account + 1), "{url:?}");
        let network = actor::resolve_bearer(&store, &token, "10.0.0.2:1").unwrap();
        assert!(network.is_none(), "{url:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
