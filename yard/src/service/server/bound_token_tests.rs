//! A role session's token bound to an account (t-1999), through the real
//! socket, admission, network API and `yard credential` that git runs. A
//! test has one Unix user, so the socket is told which uid its peer has.

use super::*;
use crate::StoreConfig;
use crate::config::Config;
use crate::ports::clock::SystemClock;
use crate::ports::git::live::LiveGit;
use crate::ports::github::live::stub::{Stub, reply};
use crate::ports::github::live::tests::key_file;
use crate::types::Timestamp;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::AtomicU32;

const BOUND: &str = "yard_role_testtokenboundtoanaccount";
const UNBOUND: &str = "yard_role_testtokenboundtonothing";
/// An address nothing listens on.
const NOWHERE: &str = "http://127.0.0.1:9";

/// `yardd` on a config file in `dir`: its socket, whose every peer has the
/// uid in `peer`, and its network API at `url`.
struct World {
    dir: crate::testing::TempDir,
    config: Config,
    peer: Arc<AtomicU32>,
    url: String,
}

fn world(enforce: &str, github: &str, key: &Path) -> World {
    let dir = crate::testing::TempDir::new("bound", enforce);
    let mut text = crate::config::testing::full("yard.db");
    for (from, to) in [
        (
            "api = \"https://api.github.com\"",
            format!("api = {github:?}"),
        ),
        ("\"keys/agents.pem\"", format!("{key:?}")),
        ("enforce = \"off\"", format!("enforce = \"{enforce}\"")),
        // `enforce = "on"` needs the host to have a worker token.
        (
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"worker.token\"\n".to_string(),
        ),
        (
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n".to_string(),
        ),
        // The socket helper must not follow `[client] url`.
        ("[client]\n", format!("[client]\nurl = {NOWHERE:?}\n")),
    ] {
        assert!(text.contains(from), "{from}");
        text = text.replacen(from, &to, 1);
    }
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = Config::parse(&text, &dir).unwrap();
    let server = Arc::new(Server {
        config: config.clone().into(),
        clock: Arc::new(SystemClock),
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
        ..tests::quiet_server()
    });

    let tcp = crate::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", tcp.local_addr().unwrap());
    let console = crate::service::console::Console {
        config: server.config.clone(),
        clock: server.clock.clone(),
        shared: server.shared.clone(),
        lanes: server.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || console.serve(tcp));

    let peer = Arc::new(AtomicU32::new(0));
    let socket = UnixListener::bind(&config.service.socket).unwrap();
    let uid = peer.clone();
    std::thread::spawn(move || {
        for stream in socket.incoming() {
            server.connection_of(stream.unwrap(), Ok(uid.load(Ordering::SeqCst)));
        }
    });
    World {
        dir,
        config,
        peer,
        url,
    }
}

impl World {
    /// The password `git credential fill` gets with `token`: from the socket
    /// with `YARD_URL` set to nowhere, or from the network API.
    fn password(&self, token: &str, network: bool) -> Option<String> {
        let mut git = LiveGit::new(self.dir.join("clones"), self.dir.join("worktrees"));
        git.yard = Some(crate::testing::yard_binary());
        git.token = Some(token.to_string());
        if network {
            git.url = Some(self.url.clone());
        } else {
            git.credential_config = Some(self.dir.join("yard.toml"));
            git.credential_socket = true;
        }
        let mut fill = crate::testing::command("git");
        fill.args(["credential", "fill"])
            .current_dir(&self.dir)
            .env("YARD_URL", NOWHERE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
        let answer = String::from_utf8_lossy(&out.stdout);
        let password = answer
            .lines()
            .find_map(|line| line.strip_prefix("password="))
            .map(str::to_string);
        if password.is_none() {
            // Refused for the token, not for want of a connection.
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(error.contains("unauthorized"), "{error}");
        }
        password
    }

    /// `yard ticket list` with `token`: a command the identities table does
    /// not always hold, so a bad token still runs it unless `enforce` is on.
    fn list(&self, token: &str, network: bool) -> Result<(), String> {
        let request = Request {
            command: crate::cli::Cli::try_parse_from(["yard", "ticket", "list"])
                .unwrap()
                .command,
            stdin: String::new(),
            token: Some(token.to_string()),
        };
        let answer = if network {
            ask_url(&self.url, &request)
        } else {
            ask(&self.config.service.socket, &request)
        };
        answer.map(|_| ()).map_err(|error| error.to_string())
    }
}

#[test]
fn an_unnamed_role_gets_only_read_access_and_each_request_is_logged() {
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            200,
            r#"{"id":42,"app_slug":"agents","permissions":{"contents":"write"}}"#,
        ),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            r#"{"token":"ghs_read","expires_at":"2099-01-01T00:00:00Z","permissions":{"contents":"read"}}"#,
        ),
    ]);
    let key = key_file("unnamed-role-read");
    let world = world("on", &stub.url, &key);
    let store = Store::open_configured(&world.config, Arc::new(SystemClock)).unwrap();
    let activation = crate::store::testing::running_activation(&store, "surveyor");
    crate::store::testing::execute(
        &store,
        "UPDATE activations SET subject_kind = 'post', subject_id = 1 WHERE id = ?1",
        [activation],
    );
    store
        .issue_activation_token_for(
            activation,
            "surveyor",
            &actor::hash(UNBOUND),
            Timestamp(i64::MAX),
            None,
        )
        .unwrap();
    assert_eq!(world.password(UNBOUND, true).as_deref(), Some("ghs_read"));
    let sent: serde_json::Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
    assert_eq!(sent["permissions"], serde_json::json!({"contents":"read"}));
    assert_eq!(sent["repositories"], serde_json::json!(["widgets"]));
    for args in [
        vec!["gh-token", "--repo", "example/widgets"],
        vec!["gh-token", "--repo", "example/widgets", "--workflows"],
        vec!["gh-token", "--repo", "example/missing", "--read-only"],
    ] {
        let mut argv = vec!["yard"];
        argv.extend(args);
        let request = Request {
            command: crate::cli::Cli::try_parse_from(argv).unwrap().command,
            stdin: String::new(),
            token: Some(UNBOUND.into()),
        };
        assert!(ask_url(&world.url, &request).is_err());
    }
    let calls: Vec<_> = store
        .github_calls(Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|(_, call)| call)
        .filter(|call| call.method == "gh-token")
        .collect();
    assert_eq!(calls.len(), 5);
    assert_eq!(
        calls
            .iter()
            .map(|call| call.outcome.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["refused", "granted", "refused", "refused", "refused"]
    );
    assert!(
        calls
            .iter()
            .all(|call| call.actor.as_deref() == Some("surveyor"))
    );
    let _ = std::fs::remove_file(key);
}

#[test]
fn a_bound_session_token_serves_its_accounts_git_and_no_one_else_under_every_enforce_value() {
    let stub = Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => reply(
            "",
            201,
            r#"{"token": "ghs_app", "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
        _ => reply("", 404, "{}"),
    });
    let key = key_file("bound-token");
    let account = actor::own_uid() + 1;
    let app = Some("ghs_app".to_string());
    for enforce in ["off", "warn", "on"] {
        let world = world(enforce, &stub.url, &key);
        let store = Store::open_configured(&world.config, Arc::new(SystemClock)).unwrap();
        let activation = crate::store::testing::running_activation(&store, "flywheel");
        // Woken by a post: an `improve` run may not ask for a GitHub token.
        crate::store::testing::execute(
            &store,
            "UPDATE activations SET subject_kind = 'post', subject_id = 1 WHERE id = ?1",
            [activation],
        );
        for (token, bound) in [(BOUND, Some(account)), (UNBOUND, None)] {
            store
                .issue_activation_token_for(
                    activation,
                    "flywheel",
                    &actor::hash(token),
                    Timestamp(i64::MAX),
                    bound,
                )
                .unwrap();
        }
        let refused = |answer: Result<(), String>, from: &str| {
            let error = answer.expect_err(&format!("{enforce}: ran {from}"));
            assert!(error.contains("unauthorized"), "{enforce} {from}: {error}");
        };

        // The refusals first: the App's token is not yet asked for.
        world.peer.store(account + 1, Ordering::SeqCst);
        refused(world.list(BOUND, false), "from another account");
        assert_eq!(world.password(BOUND, false), None, "{enforce}");
        refused(world.list(BOUND, true), "over the network");
        assert_eq!(world.password(BOUND, true), None, "{enforce}");
        world.peer.store(account, Ordering::SeqCst);
        assert_eq!(world.list(BOUND, false), Ok(()), "{enforce}");
        assert_eq!(world.password(BOUND, false), app, "{enforce}");

        // A token bound to nothing works from any account and either way.
        world.peer.store(account + 1, Ordering::SeqCst);
        assert_eq!(world.list(UNBOUND, false), Ok(()), "{enforce}");
        assert_eq!(world.password(UNBOUND, false), app, "{enforce}");
        assert_eq!(world.list(UNBOUND, true), Ok(()), "{enforce}");
        assert_eq!(world.password(UNBOUND, true), app, "{enforce}");
    }
    let _ = std::fs::remove_file(key);
}
