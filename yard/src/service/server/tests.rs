use super::*;
use crate::StoreConfig;
use crate::ports::github::redact::RedactorConfig;

use crate::config::Config;
use crate::ports::github::live::TokenCache;
use serde_json::Value;
use std::io::BufRead;

#[test]
fn status_includes_github_allowance_until_expiry() {
    use crate::ports::clock::{Clock, fake::FakeClock};
    use crate::store::GithubCall;
    use crate::types::{TicketId, Timestamp};
    let dir = crate::testing::TempDir::new("status", "github-usage");
    let config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    let fake = Arc::new(FakeClock::new(Timestamp(1000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    store
        .record_github_call_for_account(
            &GithubCall {
                app: "agents".into(),
                method: "GET".into(),
                route: "/a".into(),
                status: Some(200),
                remaining: Some(900),
                rate_limit: Some(5000),
                rate_reset: Some(3600),
                rate_resource: Some("core".into()),
                installation_token: Some(true),
                ticket: Some(TicketId(7)),
                actor: None,
                outcome: None,
                caller: Some("conductor".into()),
            },
            Some("first"),
        )
        .unwrap();
    let shared = Shared::new(1);
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(
        value["github"][0]["allowance"],
        json!({"remaining":900,"limit":5000,"reset":3600})
    );
    assert_eq!(
        value["github_callers"],
        json!([{"name":"conductor", "charged":1, "unchanged":0, "unanswered":0}])
    );
    assert_eq!(
        value["github_tickets"],
        json!([{"name":"7", "charged":1, "unchanged":0, "unanswered":0}])
    );
    assert!(text.contains("github agents for first: 900 of 5000 remaining; resets 3600"));
    // A fall of two with one row to account for it leaves one unrecorded.
    store
        .record_github_call_for_account(
            &GithubCall {
                app: "agents".into(),
                method: "GET".into(),
                route: "/a".into(),
                status: Some(200),
                remaining: Some(898),
                rate_limit: Some(5000),
                rate_reset: Some(3600),
                rate_resource: Some("core".into()),
                installation_token: Some(true),
                ticket: None,
                actor: None,
                outcome: None,
                caller: None,
            },
            Some("first"),
        )
        .unwrap();
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(
        value["github_unrecorded"],
        json!([{"app":"agents", "account":"first", "reset":3600, "unrecorded":1}])
    );
    assert!(text.contains("agents for first: 1 unrecorded in the window that resets 3600"));
    fake.advance(Duration::from_secs(3600));
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert!(value["github"][0]["allowance"].is_null());
    assert!(text.contains("github agents for first: no current allowance"));
    assert!(!text.contains("900 of 5000"));
}

#[test]
fn gh_token_answers_a_scoped_token_and_logs_its_calls_with_the_actor() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            r#"{"token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
    ]);
    let dir = crate::testing::temp_path("gh-token");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = key_file("server-gh-token");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let config = Config::parse(&text, &dir).unwrap();
    let lane = actor::Actor::Identity("lane:t-1".to_string());

    let tokens = TokenCache::default();
    let output = gh_token(&config, &lane, "example/widgets", false, false, &tokens).unwrap();

    assert_eq!(output.text, "ghs_1");
    // The conductor's adapter shares the cache, so its redactor sees the
    // issued token and no job can put it in a PR body.
    let conductor = crate::cli::live_github(&config, "main", &tokens).unwrap();
    // A pass keeps its adapter while it runs, so it holds no connection:
    // SQLite removes the log file when the last one closes.
    let mut log = config.database.clone().into_os_string();
    log.push("-wal");
    assert!(
        !std::path::Path::new(&log).exists(),
        "a connection is still open"
    );
    assert_eq!(
        crate::ports::github::GitHub::held_tokens(&conductor),
        ["ghs_1"]
    );
    assert_eq!(
        output.value,
        json!({ "token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z" })
    );
    let sent: serde_json::Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
    assert_eq!(sent["permissions"], json!({ "contents": "read" }));
    assert_eq!(sent["repositories"], json!(["widgets"]));
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let calls = store.github_calls(crate::types::Timestamp(0)).unwrap();
    assert_eq!(calls.len(), 3);
    assert!(
        calls
            .iter()
            .all(|(_, call)| call.actor.as_deref() == Some("lane:t-1"))
    );
    assert_eq!(calls[2].1.outcome.as_deref(), Some("granted"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// `yard gh` with a stand-in `gh`, through a socket to the service: each
/// request it traces is a row under the role's session, and no argument,
/// token or query is sent back.
#[test]
fn yard_gh_records_a_role_sessions_requests_through_the_service() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    use std::io::{BufRead, BufReader, Write};
    const CHILD: &str = "YARD_TEST_GH_SERVED";
    // `sh` stands in for `gh`, and this is what it is told to do.
    const SCRIPT: &str = "echo '* Request to \
        https://api.github.com/repos/example/widgets/issues/7?q=SECRET' >&2";
    // hermetic: CHILD is set by this test, for its second copy only.
    if let Some(config) = std::env::var_os(CHILD) {
        let cli = crate::cli::Cli::try_parse_from([
            "yard".as_ref(),
            "--config".as_ref(),
            config.as_os_str(),
            "gh".as_ref(),
            "--repo".as_ref(),
            "example/widgets".as_ref(),
            "--".as_ref(),
            "-c".as_ref(),
            SCRIPT.as_ref(),
            "gh".as_ref(),
            "SECRET-argument".as_ref(),
        ])
        .unwrap();
        assert_eq!(crate::cli::run(&cli).unwrap().code, 0);
        return;
    }
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            r#"{"token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
    ]);
    let dir = crate::testing::temp_path("gh-served");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::os::unix::fs::symlink("/bin/sh", dir.join("bin/gh")).unwrap();
    let key = key_file("server-gh-served");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let config = Config::parse(&text, &dir).unwrap();
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let activation = crate::store::testing::running_activation(&store, "flywheel");
    let token = "yard_role_gh_served";
    store
        .issue_activation_token(
            activation,
            "flywheel",
            &actor::hash(token),
            crate::types::Timestamp(i64::MAX),
        )
        .unwrap();
    let mut server = quiet_server();
    server.config = config.clone().into();
    server.request_timeout = Duration::from_secs(30);
    server.response_timeout = Duration::from_secs(30);
    let behind = dir.join("behind.sock");
    let listener = std::os::unix::net::UnixListener::bind(&behind).unwrap();
    std::thread::spawn(move || server.serve(listener));
    // The client's socket passes each line on, keeping what it was asked.
    let front = std::os::unix::net::UnixListener::bind(&config.service.socket).unwrap();
    let asked = Arc::new(std::sync::Mutex::new(String::new()));
    let kept = asked.clone();
    std::thread::spawn(move || {
        for client in front.incoming() {
            let mut client = client.unwrap();
            let mut line = String::new();
            BufReader::new(&client).read_line(&mut line).unwrap();
            kept.lock().unwrap().push_str(&line);
            let mut server = connect_retrying(&behind);
            server.write_all(line.as_bytes()).unwrap();
            line.clear();
            BufReader::new(&server).read_line(&mut line).unwrap();
            client.write_all(line.as_bytes()).unwrap();
        }
    });
    let module = module_path!().split_once("::").unwrap().1;
    let name = format!("{module}::yard_gh_records_a_role_sessions_requests_through_the_service");
    let output = crate::testing::command(std::env::current_exe().unwrap())
        .args([name.as_str(), "--exact"])
        .env(CHILD, dir.join("yard.toml"))
        .env("YARD_TOKEN", token)
        .env("PATH", dir.join("bin"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let asked = asked.lock().unwrap();
    assert!(asked.contains("/repos/example/widgets/issues/7"), "{asked}");
    assert!(
        !asked.contains("SECRET") && !asked.contains("ghs_1"),
        "{asked}"
    );
    let calls = store.github_calls(crate::types::Timestamp(0)).unwrap();
    let rows: Vec<_> = calls.iter().filter(|(_, c)| c.method == "gh").collect();
    assert_eq!(rows.len(), 1, "{calls:?}");
    assert_eq!(rows[0].1.route, "/repos/{owner}/{repo}/issues/{x}");
    // The test's own uid is `yardd`'s, so the actor reads as admin.
    let caller = format!("gh admin A-{activation}");
    assert_eq!(rows[0].1.caller.as_deref(), Some(caller.as_str()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A lane-host worker's token is the conductor's set; asked `--read-only`
/// it is a lane's, `contents` read, so a fetch the worker has a runner
/// make never puts a write token where jobs run (D-213-5, worker.md
/// section 3).
#[test]
fn a_workers_read_only_gh_token_is_contents_read_and_nothing_wider() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            r#"{"token": "ghs_1", "expires_at": "2026-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            r#"{"token": "ghs_2", "expires_at": "2026-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
    ]);
    let dir = crate::testing::temp_path("gh-token-ro");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = key_file("server-gh-token-ro");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let config = Config::parse(&text, &dir).unwrap();
    let worker = actor::Actor::Identity("worker:mac".to_string());
    let tokens = TokenCache::default();
    gh_token(&config, &worker, "example/widgets", false, true, &tokens).unwrap();
    let sent: serde_json::Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
    assert_eq!(sent["permissions"], json!({ "contents": "read" }));
    // Asked for nothing narrower, the worker's set is the conductor's.
    gh_token(&config, &worker, "example/widgets", false, false, &tokens).unwrap();
    let sent: serde_json::Value = serde_json::from_str(&stub.sent()[2].body).unwrap();
    assert_eq!(sent["permissions"]["contents"], "write");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A git smart-HTTP stand-in for GitHub that holds `token` to the
/// `contents` permission the App API granted it: a read lists refs, and
/// a push is refused with 403 unless it was granted `write`. Serves until
/// `stop` is set. Returns its address.
///
/// `permissions` is read at each request, since a job may ask the App for
/// its token after the stand-in is up.
pub(crate) fn git_server(
    token: &'static str,
    permissions: impl Fn() -> Value + Send + 'static,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> String {
    use base64::Engine;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    let pkt = |text: &str| format!("{:04x}{text}", text.len() + 4);
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            stream.set_nonblocking(false).unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap_or_default();
            let mut authorization = None;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap_or_default();
                match header.trim().split_once(':') {
                    None => break,
                    Some((name, value)) if name.eq_ignore_ascii_case("authorization") => {
                        authorization = value.trim().strip_prefix("Basic ").map(str::to_string);
                    }
                    Some(_) => {}
                }
            }
            let given = authorization.as_ref().map(|encoded| {
                let bytes = base64::engine::general_purpose::STANDARD.decode(encoded);
                String::from_utf8_lossy(&bytes.unwrap_or_default()).to_string()
            });
            let write = permissions()["contents"] == "write";
            let (status, content_type, body) = match given {
                None => ("401 Unauthorized", "text/plain", String::new()),
                Some(given) if given != format!("x-access-token:{token}") => {
                    ("403 Forbidden", "application/json", "{}".to_string())
                }
                Some(_) if request.contains("/info/refs?service=git-upload-pack") => {
                    let refs = pkt(
                        "0000000000000000000000000000000000000000 capabilities^{}\0side-band-64k\n",
                    );
                    let body = format!("{}0000{refs}0000", pkt("# service=git-upload-pack\n"));
                    (
                        "200 OK",
                        "application/x-git-upload-pack-advertisement",
                        body,
                    )
                }
                Some(_) if request.contains("/info/refs?service=git-receive-pack") && !write => {
                    let message = r#"{"message":"Write access to repository not granted."}"#;
                    ("403 Forbidden", "application/json", message.to_string())
                }
                // A granted write would go on to a POST this stand-in
                // does not serve: the push then fails with 404, not 403.
                Some(_) => ("404 Not Found", "text/plain", String::new()),
            };
            let challenge = match status.starts_with("401") {
                true => "WWW-Authenticate: Basic realm=\"stub\"\r\n",
                false => "",
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\n{challenge}Content-Type: {content_type}\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = (&stream).write_all(reply.as_bytes());
        }
    });
    addr
}

/// What a lane does with the token `yard gh-token` gives it (worker.md
/// W6): it reads its repo and git's push with it is refused. The token is
/// minted through `gh_token` against a stand-in GitHub API, which records
/// the permissions asked; the stand-in git server grants what the API
/// did. No network beyond loopback and no credential.
#[test]
fn a_lane_token_lists_its_repo_and_a_push_with_it_is_refused() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    const TOKEN: &str = "ghs_laneTokenForTheRefusalTest0123456789";
    let api = Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => {
            let body = json!({"token": TOKEN, "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}});
            reply("", 201, &body.to_string())
        }
        _ => reply("", 404, "{}"),
    });
    let dir = crate::testing::temp_path("lane-push");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = key_file("lane-push");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", api.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let config = Config::parse(&text, &dir).unwrap();
    let lane = actor::Actor::Identity("lane:t-1".to_string());
    let minted = gh_token(
        &config,
        &lane,
        "example/widgets",
        false,
        false,
        &TokenCache::default(),
    )
    .unwrap();
    assert_eq!(minted.text, TOKEN);
    let asked = api
        .sent()
        .into_iter()
        .find(|sent| {
            sent.line
                .starts_with("POST /app/installations/42/access_tokens")
        })
        .unwrap();
    let asked: Value = serde_json::from_str(&asked.body).unwrap();
    assert_eq!(asked["permissions"], json!({ "contents": "read" }));

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let granted = asked["permissions"].clone();
    let addr = git_server(TOKEN, move || granted.clone(), stop.clone());
    let url = format!("http://x-access-token:{TOKEN}@{addr}/example/widgets.git");
    let git = |args: &[&str]| {
        crate::testing::command("git")
            .args(args)
            .current_dir(&dir)
            // The test server speaks plain http; a lane's own environment
            // allows only file and https.
            .env("GIT_ALLOW_PROTOCOL", "file:http")
            .env("GIT_AUTHOR_NAME", "lane")
            .env("GIT_AUTHOR_EMAIL", "lane@example.test")
            .env("GIT_COMMITTER_NAME", "lane")
            .env("GIT_COMMITTER_EMAIL", "lane@example.test")
            .output()
            .unwrap()
    };
    assert!(git(&["init", "--quiet"]).status.success());
    assert!(
        git(&["commit", "--quiet", "--allow-empty", "-m", "work"])
            .status
            .success()
    );
    let listed = git(&["ls-remote", &url]);
    let pushed = git(&["push", &url, "HEAD:refs/heads/yard-lane-test"]);
    stop.store(true, Ordering::SeqCst);

    assert!(
        listed.status.success(),
        "the lane token cannot read: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let stderr = String::from_utf8_lossy(&pushed.stderr).replace(TOKEN, "<token>");
    assert!(!pushed.status.success(), "the push went through: {stderr}");
    assert!(
        stderr.contains("403"),
        "refused for another reason: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_token_gh_token_issued_is_redacted_from_a_pr_body_the_conductor_sends() {
    use crate::ports::github::GitHub;
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    use crate::ports::github::redact::{Redacting, Redactor};
    const SCOPED: &str = "ghs_scopedTokenForTheLane0123456789";
    // The first token is the scoped one; the conductor's own is another.
    let minted = AtomicUsize::new(0);
    let stub = Stub::serve(move |line| match line {
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => {
            let token = match minted.fetch_add(1, Ordering::SeqCst) {
                0 => SCOPED,
                _ => "ghs_theConductorsOwnToken0123456789",
            };
            let body = json!({"token": token, "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}});
            reply("", 201, &body.to_string())
        }
        _ => reply("", 200, "{}"),
    });
    let dir = crate::testing::temp_path("gh-redact");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let key = key_file("server-gh-redact");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let config = Config::parse(&text, &dir).unwrap();
    let lane = actor::Actor::Identity("lane:t-1".to_string());
    // yardd's one cache: `gh-token` and every conductor pass share it.
    let tokens = Shared::new(1).tokens.clone();

    let output = gh_token(&config, &lane, "example/widgets", false, false, &tokens).unwrap();
    assert_eq!(output.text, SCOPED);

    // A pass's adapter, wrapped in the redactor `run_pass` builds.
    let conductor = crate::cli::live_github(&config, "main", &tokens).unwrap();
    let redactor = Redactor::from_config(&config, Box::new(|_| false));
    let github = Redacting {
        code_host: &conductor,
        redactor: &redactor,
        failed: &|| {},
    };
    github
        .set_pr_body(
            "example/widgets",
            crate::types::PrNumber(7),
            &format!("the job used {SCOPED} to push"),
        )
        .unwrap();

    let sent = stub.sent();
    let patch = sent
        .iter()
        .find(|sent| sent.line == "PATCH /repos/example/widgets/pulls/7")
        .unwrap();
    let body: Value = serde_json::from_str(&patch.body).unwrap();
    assert_eq!(body["body"], "the job used [secret removed] to push");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_or_unconfigured_gh_token_request_still_leaves_a_row() {
    let dir = crate::testing::temp_path("gh-refused");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, &dir).unwrap();
    let surveyor = actor::Actor::Identity("surveyor".to_string());
    let lane = actor::Actor::Identity("lane:t-1".to_string());

    assert!(
        gh_token(
            &config,
            &surveyor,
            "example/widgets",
            false,
            false,
            &TokenCache::default()
        )
        .is_err()
    );
    assert!(
        gh_token(
            &config,
            &lane,
            "example/unknown",
            false,
            false,
            &TokenCache::default()
        )
        .is_err()
    );

    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let rows: Vec<_> = store
        .github_calls(crate::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|(_, call)| (call.actor, call.route, call.outcome))
        .collect();
    let row = |actor: &str, repo: &str, outcome: &str| {
        (
            Some(actor.to_string()),
            repo.to_string(),
            Some(outcome.to_string()),
        )
    };
    assert_eq!(
        rows,
        [
            row("surveyor", "example/widgets", "refused"),
            row("lane:t-1", "example/unknown", "unconfigured"),
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A lane or a caller with no token is refused an import under `off` and
/// `warn`; a role and admin are admitted.
#[test]
fn the_import_refuses_a_lane_and_a_stranger_under_off_and_warn() {
    use crate::conductor::ConductorError;
    use crate::ports::github::BaseCi;
    struct NoLanes;
    impl Lanes for NoLanes {
        fn pass(
            &self,
            _: crate::types::TicketId,
            _: &Shared,
        ) -> Result<crate::conductor::Report, ConductorError> {
            unreachable!("no pass")
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            Ok(BaseCi::Green)
        }
        fn adopt(
            &self,
            _: crate::types::TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption")
        }
    }
    let command = crate::cli::Cli::try_parse_from([
        "yard",
        "--config",
        "c",
        "import",
        "github",
        "example/widgets",
        "--dry-run",
    ])
    .unwrap()
    .command;
    for enforce in ["off", "warn"] {
        let text = crate::config::testing::full("yard.db").replacen(
            "enforce = \"off\"",
            &format!("enforce = \"{enforce}\""),
            1,
        );
        let config = Config::parse(&text, std::path::Path::new("")).unwrap();
        let server = Server {
            config: config.into(),
            clock: Arc::new(crate::ports::clock::fake::FakeClock::new(
                crate::types::Timestamp(0),
            )),
            lanes: Arc::new(NoLanes),
            shared: Arc::new(Shared::new(1)),
            request_timeout: Duration::from_secs(1),
            response_timeout: Duration::from_secs(1),
        };
        let caller = |actor| actor::Caller {
            actor,
            token: actor::Presented::None,
        };
        let identity = |name: &str| caller(actor::Actor::Identity(name.to_string()));
        let admit = |who: actor::Caller| server.admit(&command, "", &who);
        assert!(admit(identity("lane:t-1")).is_err());
        assert!(admit(caller(actor::Actor::Uid(501))).is_err());
        assert!(admit(identity("role:surveyor")).is_ok());
        assert!(admit(caller(actor::Actor::Admin)).is_ok());
    }
}

#[test]
fn a_post_names_its_sender_so_warn_logs_a_mismatch() {
    let cli = crate::cli::Cli::try_parse_from([
        "yard", "--config", "c", "post", "--from", "surveyor", "--to", "all", "--kind", "post",
        "--text", "x",
    ])
    .unwrap();
    assert_eq!(claimed_name(&cli.command), Some("surveyor"));
}

#[test]
fn a_shelf_write_names_its_actor_with_by_and_a_read_names_none() {
    let claim = |args: &[&str]| {
        let args = ["yard", "--config", "c", "shelf"].iter().chain(args);
        crate::cli::Cli::try_parse_from(args).unwrap().command
    };
    assert_eq!(
        claimed_name(&claim(&[
            "put", "kiln", "--ticket", "t-1", "--by", "surveyor"
        ])),
        Some("surveyor")
    );
    assert_eq!(
        claimed_name(&claim(&["pin", "3", "--by", "flywheel"])),
        Some("flywheel")
    );
    assert_eq!(
        claimed_name(&claim(&["rm", "3", "--by", "flywheel"])),
        Some("flywheel")
    );
    assert_eq!(claimed_name(&claim(&["ls", "kiln"])), None);
}

#[test]
fn a_report_write_is_held_to_its_from_and_admin_may_name_a_role() {
    let args = [
        "yard", "--config", "c", "report", "write", "--repo", "a/b", "--file", "-", "--from",
        "flywheel",
    ];
    let command = crate::cli::Cli::try_parse_from(args).unwrap().command;
    assert_eq!(claimed_name(&command), Some("flywheel"));
    let dir = crate::testing::TempDir::new("server", "report-admit");
    let mut server = quiet_server();
    server.config = Config::parse(&crate::config::testing::full("yard.db"), &dir)
        .unwrap()
        .into();
    let caller = |actor| actor::Caller {
        actor,
        token: actor::Presented::None,
    };
    let role = |name: &str| caller(actor::Actor::Identity(format!("role:{name}")));
    let admit = |who: actor::Caller| server.admit(&command, "", &who);
    assert!(admit(role("flywheel")).is_ok());
    assert!(admit(caller(actor::Actor::Admin)).is_ok());
    assert!(admit(role("surveyor")).is_err());
    assert!(admit(caller(actor::Actor::Identity("lane:t-1".into()))).is_err());
}

/// A server on the test config that runs no pass and has no store to read.
pub(super) fn quiet_server() -> Server {
    use crate::conductor::ConductorError;
    struct NoLanes;
    impl Lanes for NoLanes {
        fn pass(
            &self,
            _: crate::types::TicketId,
            _: &Shared,
        ) -> Result<crate::conductor::Report, ConductorError> {
            unreachable!("no pass")
        }
        fn main_ci(&self, _: &str) -> Result<crate::ports::github::BaseCi, ConductorError> {
            unreachable!("no main")
        }
        fn adopt(
            &self,
            _: crate::types::TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!("no adoption")
        }
    }
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, std::path::Path::new("")).unwrap();
    Server {
        config: config.into(),
        clock: Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(0),
        )),
        lanes: Arc::new(NoLanes),
        shared: Arc::new(Shared::new(1)),
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    }
}

#[test]
fn helper_reads_are_held_to_the_table_under_every_enforce_mode() {
    let caller = actor::Caller {
        actor: actor::Actor::Identity("helper:t-0-helper-1-2".to_string()),
        token: Presented::None,
    };
    for enforce in [Enforce::Off, Enforce::Warn, Enforce::On] {
        let mut server = quiet_server();
        let mut config = server.config.get().as_ref().clone();
        config.identity.enforce = enforce;
        server.config = config.into();
        for args in [
            &["token", "list"][..],
            &["session", "list"][..],
            &["ledger", "list"][..],
        ] {
            let command = crate::cli::Cli::try_parse_from(
                std::iter::once("yard").chain(args.iter().copied()),
            )
            .unwrap()
            .command;
            assert!(
                server.admit(&command, "", &caller).is_err(),
                "{enforce:?} {args:?}"
            );
        }
    }
}

/// identities.md, section 1: the owner token writes no role's status and
/// withdraws no card, under every `enforce` value; its plain `status` and
/// `card check` still pass the server's guard.
#[test]
fn owner_token_status_and_card_writes_are_refused_by_the_server_under_every_enforce_mode() {
    let caller = actor::Caller {
        actor: actor::Actor::Identity(actor::OWNER_IDENTITY.to_string()),
        token: Presented::None,
    };
    for enforce in [Enforce::Off, Enforce::Warn, Enforce::On] {
        let mut server = quiet_server();
        let mut config = server.config.get().as_ref().clone();
        config.identity.enforce = enforce;
        server.config = config.into();
        for args in [
            &["status", "--role", "surveyor", "--doing", "working"][..],
            &["card", "withdraw", "1", "--by", "surveyor", "--why", "moot"],
        ] {
            let command = crate::cli::Cli::try_parse_from(
                std::iter::once("yard").chain(args.iter().copied()),
            )
            .unwrap()
            .command;
            let refused = server.admit(&command, "", &caller);
            assert!(
                matches!(&refused, Err(CliError::Service(text)) if text.contains("may not")),
                "{enforce:?} {args:?}: {refused:?}"
            );
        }
        for args in [&["status"][..], &["card", "check", "card.json"]] {
            let command = crate::cli::Cli::try_parse_from(
                std::iter::once("yard").chain(args.iter().copied()),
            )
            .unwrap()
            .command;
            assert!(
                server.admit(&command, "", &caller).is_ok(),
                "{enforce:?} {args:?}"
            );
        }
    }
}

#[test]
fn status_activation_token_is_held_to_its_note_by_the_server() {
    use crate::store::Activating;
    use crate::types::Timestamp;

    for enforce in [Enforce::Off, Enforce::Warn, Enforce::On] {
        let dir = crate::testing::temp_path("status-token-server");
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
        config.identity.enforce = enforce;
        let mut server = quiet_server();
        server.config = config.clone().into();
        let store = Store::open_configured(&config, server.clock.clone()).unwrap();
        let mut routing = crate::store::testing::routing();
        routing.activating.insert(
            "flywheel".to_string(),
            Activating {
                wake_on: Vec::new(),
                max_parallel: 4,
                max_tokens_per_day: None,
                improve_every_hours: 0,
                always_max_bytes: 8000,
            },
        );
        let store = store.with_routing(routing);
        let activation = store.note_status("example/widgets", "owner").unwrap();
        crate::store::testing::execute(
            &store,
            "UPDATE activations SET state = 'running' WHERE id = ?1",
            [activation],
        );
        let token = "yard_role_status_server_test";
        store
            .issue_activation_token(
                activation,
                "flywheel",
                &actor::hash(token),
                Timestamp(i64::MAX),
            )
            .unwrap();

        let send = |words: &str| {
            let command = crate::cli::Cli::try_parse_from(
                std::iter::once("yard").chain(words.split_whitespace()),
            )
            .unwrap()
            .command;
            server.answer(&Request {
                command,
                stdin: String::new(),
                token: Some(token.to_string()),
            })
        };
        let read = send("read --for flywheel");
        assert!(matches!(read, Response::Ok(_)), "{read:?}");
        for words in [
            "post --from flywheel --to owner --kind post --work yard-status --text x",
            "ticket new --repo example/widgets --title x --summary x",
            "unpark t-1",
        ] {
            let response = send(words);
            assert!(
                matches!(&response, Response::Error(error) if error.contains("a status activation only reads")),
                "{words}: {response:?}"
            );
        }
        let post =
            send("post --from flywheel --to owner --kind post --work widgets-status --text x");
        assert!(matches!(post, Response::Ok(_)), "{post:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// t-825: a request that is not JSON is answered with the error and logged
/// as from `unix`, the peer's name before any token is read.
#[test]
fn a_bad_request_on_the_socket_is_answered_and_logged() {
    use std::io::Write;
    let server = quiet_server();
    let (mut client, ours) = UnixStream::pair().unwrap();
    client.write_all(b"not json\n").unwrap();
    server.connection(ours);
    let mut answer = String::new();
    std::io::BufReader::new(client)
        .read_line(&mut answer)
        .unwrap();
    assert!(answer.contains("bad request: "), "{answer}");
    let lines = server.shared.drops.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("yardd: dropped unix: bad request: "),
        "{lines:?}"
    );
}

/// t-1357: the deploy helper asks for the running build with no token, in the
/// exact line an installed helper sends, and it is no dropped request.
#[test]
fn the_build_query_is_answered_with_the_running_build() {
    use std::io::Write;
    let server = quiet_server();
    let (mut client, ours) = UnixStream::pair().unwrap();
    client.write_all(b"{\"build\":true}\n").unwrap();
    server.connection(ours);
    let mut answer = String::new();
    std::io::BufReader::new(client)
        .read_line(&mut answer)
        .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    let build = crate::service::deploy_pick::running_build();
    assert_eq!(answer, serde_json::json!({ "build": build }));
    assert!(server.shared.drops.lines().is_empty());
}

/// t-825: a command admission refuses is logged with the caller's name,
/// after `unix` on the socket and after the address on the network.
#[test]
fn an_admission_refusal_names_the_caller_and_where_from() {
    let server = quiet_server();
    let command = crate::cli::Cli::try_parse_from([
        "yard",
        "--config",
        "c",
        "import",
        "github",
        "example/widgets",
        "--dry-run",
    ])
    .unwrap()
    .command;
    let request = Request {
        command,
        stdin: String::new(),
        token: None,
    };
    let lane = || {
        Ok(actor::Caller {
            actor: actor::Actor::Identity("lane:t-1".to_string()),
            token: actor::Presented::None,
        })
    };
    let socket = server.respond_as(&request, lane(), None, &mut || false);
    assert!(matches!(socket, Response::Error(_)), "{socket:?}");
    let network = server.respond_as(&request, lane(), Some("10.0.0.5:4242"), &mut || false);
    assert!(matches!(network, Response::Error(_)), "{network:?}");
    let lines = server.shared.drops.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with("yardd: dropped unix (lane:t-1): refused import: "));
    assert!(lines[1].starts_with("yardd: dropped 10.0.0.5 (lane:t-1): refused import: "));
}

/// t-825: a request whose caller cannot be resolved (here a store that
/// cannot be read) is refused and logged as from `unix`, with the reason.
#[test]
fn an_unresolved_caller_is_logged() {
    let server = quiet_server();
    let command = crate::cli::Cli::try_parse_from(["yard", "--config", "c", "status"])
        .unwrap()
        .command;
    let request = Request {
        command,
        stdin: String::new(),
        token: None,
    };
    let error = crate::cli::CliError::UnknownHost("down".to_string());
    let response = server.respond_as(&request, Err(error), None, &mut || false);
    assert!(matches!(response, Response::Error(_)), "{response:?}");
    let lines = server.shared.drops.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("yardd: dropped unix: refused "),
        "{lines:?}"
    );
}

/// Call `connect` until it succeeds, retrying a `ConnectionRefused` every
/// 5 ms for up to `within`. Any other error, and a refusal after the deadline,
/// is returned.
fn retry_refused<T>(
    within: Duration,
    mut connect: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let until = std::time::Instant::now() + within;
    loop {
        match connect() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ConnectionRefused
                    && std::time::Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

/// Connect to `path`, retrying a refused connect for up to ten seconds. On
/// macOS a connect to a unix socket whose listen backlog is full is refused
/// rather than queued, and the accept loop drains the backlog one connection
/// at a time; under load the test's 128 connects can outrun it.
fn connect_retrying(path: &std::path::Path) -> UnixStream {
    retry_refused(Duration::from_secs(10), || UnixStream::connect(path)).unwrap()
}

/// t-882: a refused connect is retried until it succeeds.
#[test]
fn a_refused_connect_is_retried_until_it_succeeds() {
    let mut calls = 0;
    let result = retry_refused(Duration::from_secs(10), || {
        calls += 1;
        if calls <= 3 {
            Err(std::io::ErrorKind::ConnectionRefused.into())
        } else {
            Ok(calls)
        }
    });
    assert_eq!(result.unwrap(), 4);
    assert_eq!(calls, 4);
}

/// t-882: a connect refused past the deadline is returned, not retried
/// forever.
#[test]
fn a_connect_refused_past_the_deadline_is_returned() {
    let started = std::time::Instant::now();
    let mut calls = 0;
    let result: std::io::Result<()> = retry_refused(Duration::from_millis(50), || {
        calls += 1;
        Err(std::io::ErrorKind::ConnectionRefused.into())
    });
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::ConnectionRefused
    );
    assert!(calls > 1, "{calls}");
    assert!(started.elapsed() >= Duration::from_millis(50));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// t-882: an error other than a refusal is returned at once.
#[test]
fn a_connect_error_other_than_a_refusal_is_not_retried() {
    let mut calls = 0;
    let result: std::io::Result<()> = retry_refused(Duration::from_secs(10), || {
        calls += 1;
        Err(std::io::ErrorKind::NotFound.into())
    });
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::NotFound);
    assert_eq!(calls, 1);
}

/// Set the five-second read timeout on a client socket. The peer may already
/// have written its answer and closed; on macOS a timeout set then fails with
/// EINVAL, which is `InvalidInput`, while the answer is still there to read
/// (t-1573). The read returns at once, so that error needs no timeout and is
/// let through. Any other error fails the test.
fn set_client_read_timeout(client: &UnixStream) {
    match client.set_read_timeout(Some(Duration::from_secs(5))) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {}
        Err(error) => panic!("set_read_timeout: {error}"),
    }
}

/// t-1573: a read timeout set after the peer has written and closed does not
/// fail, and the text it wrote is read in full on macOS and Linux.
#[test]
fn a_read_timeout_set_after_the_peer_closed_still_reads_what_it_wrote() {
    use std::io::{Read, Write};
    let (mut client, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"busy; try again\n").unwrap();
    drop(peer);
    set_client_read_timeout(&client);
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert_eq!(answer, "busy; try again\n");
}

/// t-825: a connection past the cap on the socket is answered busy and
/// logged, once a window.
#[test]
fn a_connection_past_the_cap_on_the_socket_is_answered_busy_and_logged() {
    use std::io::Read;
    let mut server = quiet_server();
    server.request_timeout = Duration::from_secs(30);
    let shared = server.shared.clone();
    let dir = crate::testing::temp_path("socket-cap");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yardd.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::thread::spawn(move || server.serve(listener));
    let held: Vec<UnixStream> = (0..MAX_CONNECTIONS)
        .map(|_| connect_retrying(&path))
        .collect();
    // The accept loop counts a connection before it takes the next, and
    // takes them in the order they connected, so by the time one past the
    // cap is answered, the others are open.
    for _ in 0..2 {
        let mut over = connect_retrying(&path);
        set_client_read_timeout(&over);
        let mut answer = String::new();
        over.read_to_string(&mut answer).unwrap();
        assert!(answer.contains("connections open; try again"), "{answer}");
    }
    let lines = shared.drops.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("yardd: dropped unix: 128 connections are open; answered busy"),
        "{lines:?}"
    );
    shared.drops.skip(crate::service::drops::WINDOW);
    let mut over = connect_retrying(&path);
    set_client_read_timeout(&over);
    let mut answer = String::new();
    over.read_to_string(&mut answer).unwrap();
    let lines = shared.drops.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains(" (1 more since "), "{lines:?}");
    drop(held);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `yard status` lists a held slot with its holder: ticket, job, when its
/// command started and its age (t-848).
#[test]
fn status_lists_a_held_slot_with_its_ticket_job_and_age() {
    use crate::ports::clock::Clock;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;
    let dir = crate::testing::temp_path("status-held");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let fake = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = crate::store::Store::open_configured(&config, clock.clone()).unwrap();
    let host = config.service.host.clone();
    let key = format!("t-9-build-1{}abc", crate::service::slot::MARK);
    store
        .keep_slot_hold(&crate::store::SlotHold {
            key: key.clone(),
            host: host.clone(),
            ticket: Some(9),
            repo: "example/widgets".to_string(),
            slot: 2,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    store.claim_slot_hold(&key, Some(1)).unwrap();
    let started = store.slot_holds(&host).unwrap()[0].started_ms.unwrap();
    let shared = Shared::new(1);
    let held_of = |value: &serde_json::Value| {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|h| h["name"] == host.as_str())
            .unwrap()["held"]
            .clone()
    };
    fake.advance(Duration::from_secs(95));
    let (value, text) = status(&config, &clock, &shared).unwrap();
    let held = held_of(&value);
    assert_eq!(held[0]["ticket"], 9, "{held}");
    assert_eq!(held[0]["job"], "t-9-build-1", "{held}");
    assert_eq!(held[0]["slot"], 2, "{held}");
    assert_eq!(held[0]["started_ms"], started, "{held}");
    assert_eq!(held[0]["age_secs"], 95, "{held}");
    let line = format!(
        "held: slot 2 of example/widgets by t-9 job t-9-build-1, started {started} (ms since the epoch), age 95s"
    );
    assert!(text.contains(&line), "{text}");
    // The age grows with the clock.
    fake.advance(Duration::from_secs(25));
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(held_of(&value)[0]["age_secs"], 120);
    assert!(text.contains("age 120s"), "{text}");
}

/// A held slot on the review worker shows in `yard status` with its holder,
/// whether or not that worker is connected (t-848).
#[test]
fn status_lists_a_held_slot_on_the_review_worker_even_when_it_is_disconnected() {
    use crate::ports::clock::Clock;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;
    let dir = crate::testing::temp_path("status-held-review");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let fake = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    let store = crate::store::Store::open_configured(&config, clock.clone()).unwrap();
    let review = crate::store::REVIEW_WORKER;
    let key = format!("t-7-review-1{}def", crate::service::slot::MARK);
    store
        .keep_slot_hold(&crate::store::SlotHold {
            key: key.clone(),
            host: review.to_string(),
            ticket: Some(7),
            repo: "example/widgets".to_string(),
            slot: 1,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: None,
            guard_pid: None,
            started_ms: None,
        })
        .unwrap();
    store.claim_slot_hold(&key, Some(1)).unwrap();
    let started = store.slot_holds(review).unwrap()[0].started_ms.unwrap();
    fake.advance(Duration::from_secs(42));
    // No review worker is connected: the row still lists the hold.
    let shared = Shared::new(1);
    let (value, text) = status(&config, &clock, &shared).unwrap();
    let row = value["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == review)
        .unwrap_or_else(|| panic!("no review-worker row: {value}"));
    let held = &row["held"];
    assert_eq!(held[0]["ticket"], 7, "{held}");
    assert_eq!(held[0]["job"], "t-7-review-1", "{held}");
    assert_eq!(held[0]["started_ms"], started, "{held}");
    assert_eq!(held[0]["age_secs"], 42, "{held}");
    assert!(
        text.contains(&format!(
            "held: slot 1 of example/widgets by t-7 job t-7-review-1, started {started} (ms since the epoch), age 42s"
        )),
        "{text}"
    );
}

/// `yard status` shows no dropped-events line at zero, and after a drop its
/// count and the latest row's ticket, seq and name (t-1090).
#[test]
fn status_shows_dropped_events_only_when_there_are_some() {
    use crate::ports::clock::Clock;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;
    let dir = crate::testing::temp_path("status-dropped");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = crate::store::Store::open_configured(&config, clock.clone()).unwrap();
    let shared = Shared::new(1);
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["dropped_events"], 0);
    // `yard doctor` prints these (`cli::doctor::memory`).
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(
        value["memory"]["now_bytes"].as_u64() > Some(0)
            && value["memory"]["peak_bytes"].as_u64() > Some(0),
        "{value}"
    );
    assert!(!text.contains("dropped unparseable"), "{text}");

    let id = crate::store::testing::ticket(&store, "bad", &[]).id;
    store
        .append_event(id, "claim.done", &serde_json::json!({"bogus": 1}))
        .unwrap();
    let rows = store.events(id).unwrap();
    let row = rows.last().unwrap();
    for _ in 0..2 {
        crate::store::event_read::lenient(std::slice::from_ref(row));
    }
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["dropped_events"], 2);
    let line = format!(
        "dropped unparseable events since start: 2 (latest: {id} seq {} claim.done)",
        row.seq
    );
    assert!(text.contains(&line), "{text}");
}

/// `yard status` lists each quarantine entry on a repo's main that names a
/// closed ticket, under its repo, as the merge step last recorded it
/// (repos.md section 2, t-1228).
#[test]
fn status_lists_quarantine_entries_on_main_that_name_a_closed_ticket() {
    use crate::ports::clock::Clock;
    use crate::ports::clock::fake::FakeClock;
    use crate::types::Timestamp;
    let dir = crate::testing::temp_path("status-stale-quarantine");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = crate::store::Store::open_configured(&config, clock.clone()).unwrap();
    let shared = Shared::new(1);
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["stale_quarantine"], serde_json::json!([]));
    assert!(!text.contains("quarantine names closed"), "{text}");

    let new = crate::store::NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "Fix the flaky tests".to_string(),
        body: String::new(),
        kind: crate::store::TicketKind::Task,
        internal: false,
        tier: crate::types::Tier::Normal,
        blocked_by: vec![],
    };
    let fixing = store.new_ticket(&new).unwrap().id;
    let path = "yard/scripts/quarantine/app/ui::tests::a_test";
    store
        .set_stale_quarantine("example/widgets", &[(path.to_string(), fixing)])
        .unwrap();
    // Named, but its ticket is open: not listed.
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["stale_quarantine"], serde_json::json!([]));
    assert!(!text.contains("quarantine names closed"), "{text}");
    // Closed with no merge check since: listed.
    store.close_ticket(fixing).unwrap();
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["stale_quarantine"][0]["path"], path);
    assert_eq!(value["stale_quarantine"][0]["repo"], "example/widgets");
    let repo = text.find("repo example/widgets:").expect("repo heading");
    let line = format!("\n  quarantine names closed {fixing}: {path}\n");
    assert!(text[repo..].contains(&line), "{text}");
}

/// `yard-setup` tells a new person whether review trust is on from this: it is
/// the store's switch, true from `trust-on` with no review worker connected.
#[test]
fn status_shows_the_stores_review_trust() {
    let dir = crate::testing::TempDir::new("server", "review-trust");
    let text = crate::config::testing::full("yard.db");
    let config = Config::parse(&text, dir.path()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(crate::ports::clock::SystemClock);
    let shared = Shared::new(1);
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let shown = || status(&config, &clock, &shared).unwrap().0["review_trust"].clone();
    assert_eq!(shown(), false);
    store.trust_reviews("admin").unwrap();
    assert_eq!(shown(), true);
}

/// A command that changes what a tick acts on raises the dispatcher's wake
/// once it has run (pipeline.md, "Tick cadence"); a read, or a command
/// that failed, raises nothing.
#[test]
fn a_command_that_changes_a_ticks_work_wakes_the_dispatcher() {
    let dir = crate::testing::TempDir::new("server", "wakes");
    let text = crate::config::testing::full("yard.db");
    let mut server = quiet_server();
    server.config = Config::parse(&text, dir.path()).unwrap().into();
    let parse = |args: &[&str]| {
        let args = ["yard", "--config", "c"].iter().chain(args);
        crate::cli::Cli::try_parse_from(args).unwrap().command
    };
    let answer = |args: &[&str]| {
        let request = Request {
            command: parse(args),
            stdin: String::new(),
            token: None,
        };
        server.answer_from(&request, crate::service::actor::own_uid())
    };

    let shown = answer(&["status"]);
    assert!(!server.shared.wake.raised(), "{shown:?}");
    let refused = answer(&["unpark", "t-999", "--ruling", "try again"]);
    assert!(matches!(refused, Response::Error(_)), "{refused:?}");
    assert!(!server.shared.wake.raised());

    let paused = answer(&["pause", "--reason", "a test"]);
    assert!(matches!(paused, Response::Ok(_)), "{paused:?}");
    assert!(server.shared.wake.raised());

    for args in [
        &["claim", "t-1", "--lease-secs", "60"][..],
        &["unpark", "t-1", "--ruling", "w"],
        &["ticket", "close", "t-1", "--note", "w"],
        &["ticket", "block", "t-1", "--by", "t-2"],
        &["park", "move", "t-1", "--to", "owner", "--why", "w"],
    ] {
        assert!(wakes_dispatcher(&parse(args)), "{args:?}");
    }
    for args in [&["status"][..], &["ticket", "show", "t-1"]] {
        assert!(!wakes_dispatcher(&parse(args)), "{args:?}");
    }
}

/// Gates reach normal edit admission even on a worker-backed service host.
#[test]
fn edit_mode_on_a_worker_backed_service_host_accepts_a_gate() {
    use crate::activations::EditAsk;
    use crate::service::actor::{Actor, Caller, Presented};
    let dir = crate::testing::TempDir::new("server", "edit-service-gate");
    let mut server = quiet_server();
    let mut config = (*server.config.get()).clone();
    config.database = dir.join("yard.db");
    let host = config.service.host.clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some("keys/worker.token".into());
    server.config = config.into();
    let request = Request {
        command: crate::cli::Cli::try_parse_from(["yard", "--config", "c", "status"])
            .unwrap()
            .command,
        stdin: "Edit it.".to_string(),
        token: None,
    };
    let caller = Caller {
        actor: Actor::Identity(crate::service::actor::OWNER_IDENTITY.to_string()),
        token: Presented::Valid(Box::new(crate::store::Token {
            id: 1,
            identity: crate::service::actor::OWNER_IDENTITY.to_string(),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            created_at: crate::types::Timestamp(0),
            expires_at: None,
            revoked_at: None,
            revoked_by: None,
            last_used_at: None,
            last_used_from: None,
            replaces: None,
            activation_id: None,
        })),
    };
    let mut edit = EditAsk {
        repo: "example/widgets".to_string(),
        base: None,
        gate: Some("cargo test".to_string()),
    };
    // This quiet server has no live adapters, so admission stops later.
    for gate in [None, Some("  ".to_string()), Some("cargo test".to_string())] {
        edit.gate = gate;
        let error = server
            .job_run("model-a", None, None, Some(&edit), &request, &caller)
            .unwrap_err();
        assert!(!error.to_string().contains("t-1280"), "{error}");
        assert!(!error.to_string().contains("through a worker"), "{error}");
    }
}

/// t-1204: a role that shares yardd's uid reaches the socket as admin and
/// names itself with `--by`; the server accepts a configured role there,
/// the store holds it to the write rule, and a role's own token cannot
/// claim another role. The entry rules apply under every `enforce` value.
#[test]
fn an_entry_write_as_admin_naming_a_role_is_held_to_that_roles_scope() {
    let command = |args: &[&str]| {
        let args = ["yard", "--config", "c", "entry"].iter().chain(args);
        crate::cli::Cli::try_parse_from(args).unwrap().command
    };
    let who = |actor| actor::Caller {
        actor,
        token: actor::Presented::None,
    };
    let role = |name: &str| who(actor::Actor::Identity(format!("role:{name}")));
    for enforce in ["off", "warn"] {
        let dir = crate::testing::temp_path(&format!("entry-admit-{enforce}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = crate::config::testing::full("yard.db").replacen(
            "enforce = \"off\"",
            &format!("enforce = \"{enforce}\""),
            1,
        );
        let mut server = quiet_server();
        server.config = Config::parse(&text, &dir).unwrap().into();
        let run = |args: &[&str], caller: actor::Caller| {
            let request = Request {
                command: command(args),
                stdin: String::new(),
                token: None,
            };
            server.respond_as(&request, Ok(caller), None, &mut || false)
        };
        let own = ["set", "surveyor", "x", "--by", "surveyor", "--text", "t"];
        let other = ["set", "flywheel", "x", "--by", "surveyor", "--text", "t"];
        // Admin naming a configured role passes admission and writes in
        // that role's own scope.
        assert!(
            matches!(run(&own, who(actor::Actor::Admin)), Response::Ok(_)),
            "{enforce}: admin as its role, own scope"
        );
        // The store refuses that role another role's scope.
        let refused = run(&other, who(actor::Actor::Admin));
        assert!(
            matches!(&refused, Response::Error(e) if e.contains("not its scope's role") || e.contains("may not")),
            "{enforce}: {refused:?}"
        );
        // Admin naming a name that is no role is refused.
        let stranger = ["set", "all", "x", "--by", "nobody", "--text", "t"];
        let refused = run(&stranger, who(actor::Actor::Admin));
        assert!(
            matches!(&refused, Response::Error(e) if e.contains("names nobody")),
            "{enforce}: {refused:?}"
        );
        // A role's own token cannot claim another role.
        let claim = ["set", "all", "x", "--by", "flywheel", "--text", "t"];
        let refused = run(&claim, role("surveyor"));
        assert!(
            matches!(&refused, Response::Error(e) if e.contains("names flywheel")),
            "{enforce}: {refused:?}"
        );
        assert!(
            matches!(
                run(
                    &claim[..4]
                        .iter()
                        .chain(&["surveyor", "--text", "t"])
                        .copied()
                        .collect::<Vec<_>>(),
                    role("surveyor")
                ),
                Response::Ok(_)
            ),
            "{enforce}: a role as itself"
        );
    }
}

/// t-1436: the chief has no activation, and writes its journal with its role
/// token; every other role still needs one.
#[test]
fn restart_role_command_stops_a_running_activation_and_queues_its_subject() {
    let dir = crate::testing::TempDir::new("restart-role", "command");
    let mut server = quiet_server();
    let config =
        crate::service::activation_test::activation_config(dir.path(), &dir.join("yard.db"));
    server.config = config.clone().into();
    let store = Store::open(&config.database, server.clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    jobs.hold(true);
    let command = |role| Request {
        command: crate::cli::Cli::try_parse_from([
            "yard", "--config", "c", "restart", "role", role,
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    };
    let respond = |role| {
        server.respond_as(
            &command(role),
            Ok(actor::Caller {
                actor: actor::Actor::Admin,
                token: actor::Presented::None,
            }),
            None,
            &mut || false,
        )
    };
    assert!(
        matches!(respond("nobody"), Response::Error(e) if e.contains("no role is named nobody"))
    );
    assert!(
        matches!(respond("flywheel"), Response::Error(e) if e.contains("flywheel has nothing running"))
    );
    let subject = crate::store::Subject::parse("improve").unwrap();
    let run = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    assert_eq!(
        crate::activations::tick(&store, &config, &jobs).unwrap(),
        vec![run.id]
    );
    let response = respond("flywheel");
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
    let next = crate::activations::tick(&store, &config, &jobs).unwrap();
    assert_eq!(
        store.activation(run.id).unwrap().end_reason,
        Some(crate::store::EndReason::Stopped)
    );
    let [next] = next.as_slice() else {
        panic!("{next:?}")
    };
    assert_eq!(store.activation(*next).unwrap().subject, "improve");
    assert_eq!(
        store.activation(*next).unwrap().state,
        crate::store::ActivationState::Running
    );
}

#[test]
fn only_the_chiefs_role_token_writes_a_journal_line_outside_an_activation() {
    let command = |args: &[&str]| {
        let args = ["yard", "--config", "c", "journal"].iter().chain(args);
        crate::cli::Cli::try_parse_from(args).unwrap().command
    };
    let dir = crate::testing::temp_path("chief-journal");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!(
        "{}\n[roles.chief]\nactivations = false\nchief = true\n",
        crate::config::testing::full("yard.db")
    );
    let mut server = quiet_server();
    server.config = crate::config::testing::parse(&text, &dir).unwrap().into();
    let run = |args: &[&str], role: &str| {
        let caller = actor::Caller {
            actor: actor::Actor::Identity(format!("role:{role}")),
            token: actor::Presented::None,
        };
        let request = Request {
            command: command(args),
            stdin: String::new(),
            token: None,
        };
        server.respond_as(&request, Ok(caller), None, &mut || false)
    };
    let added = run(&["add", "--text", "running state"], "chief");
    assert!(matches!(added, Response::Ok(_)), "{added:?}");
    let closed = run(&["add", "--text", "done", "--closes", "J-1"], "chief");
    assert!(matches!(closed, Response::Ok(_)), "{closed:?}");
    let refused = run(&["add", "--text", "x"], "surveyor");
    assert!(
        matches!(&refused, Response::Error(e) if e.contains("runs only from an activation")),
        "{refused:?}"
    );
}
