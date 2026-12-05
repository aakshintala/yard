//! `POST /v1/command`: the network API answers as the socket does, and
//! takes only a lane or worker bearer token (identities.md, ticket 7).

use std::time::Duration;

use clap::Parser;

use super::*;
use crate::cli::{Cli, CliError, Output};
use crate::service::actor;
use crate::service::server::{Request as Command, Response, Server};
use crate::store::NewToken;

const LANE: &str = "yard_lane_testtokenforthenetworkapi";
const WORKER: &str = "yard_worker_testtokenforthenetworkapi";
const ROLE: &str = "yard_role_testtokenforthenetworkapi";

/// The example config with `enforce = "on"`, which needs its host to have
/// a worker token.
fn enforced() -> String {
    crate::config::testing::text("yard.db")
        .replacen(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"worker.token\"\n",
            1,
        )
        .replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        )
        .replacen("enforce = \"off\"", "enforce = \"on\"", 1)
}

fn issue(world: &World, identity: &str, token: &str, bind_uid: Option<u32>) {
    let new = NewToken {
        identity: identity.to_string(),
        hash: actor::hash(token),
        scope: json!({}),
        bind_uid,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
}

fn tokens(world: &World) {
    issue(world, "lane:t-1", LANE, None);
    issue(world, "worker:lane-host", WORKER, None);
    issue(world, "role:surveyor", ROLE, Some(actor::own_uid() + 1));
}

fn url(world: &World) -> String {
    format!("http://{}", world.addr)
}

/// What the socket answers `argv` with `token`, from a uid other than
/// yardd's: the caller is the token's identity.
fn by_socket(world: &World, argv: &[&str], token: &str) -> Response {
    let server = Server {
        config: world.config.clone(),
        clock: world.clock.clone(),
        lanes: world.lanes.clone(),
        shared: world.shared.clone(),
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
    };
    let mut request = command(argv);
    request.token = Some(token.to_string());
    server.answer_from(&request, actor::own_uid() + 1)
}

/// What the network API answers `argv` with `token`, read by the client.
fn by_http(world: &World, argv: &[&str], token: &str) -> Response {
    let mut request = command(argv);
    request.token = Some(token.to_string());
    match crate::service::server::ask_url(&url(world), &request) {
        Ok(output) => Response::Ok(output),
        Err(CliError::Service(error)) => Response::Error(error),
        Err(other) => panic!("{argv:?}: {other}"),
    }
}

fn command(argv: &[&str]) -> Command {
    let args = ["yard", "--config", "unused.toml"].iter().chain(argv);
    let cli = Cli::try_parse_from(args).unwrap_or_else(|error| panic!("{argv:?}: {error}"));
    crate::cli::request(&cli.command).unwrap()
}

fn same(socket: &Response, http: &Response) -> bool {
    serde_json::to_value(socket).unwrap() == serde_json::to_value(http).unwrap()
}

/// The example config with `enforce = "on"` and its GitHub App pointed at
/// `api`, signed with `key`, for the rows that mint a token.
fn enforced_with_app(api: &str, key: &std::path::Path) -> String {
    // `local2` is a host in this process, which `run` can use: the example's
    // own host has a worker that is not connected here.
    enforced()
        .replacen(
            "\n[service]\n",
            "\n[hosts.local2]\nlanes = 1\nbuilds = 1\n\n[service]\n",
            1,
        )
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {api:?}"),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1)
}

/// Rows of the commands-by-identity table that a test can run: each once by
/// the socket in one world and once over HTTP in a twin, in the same order,
/// so their stores move alike. Each row says whether a lane token and a
/// worker token succeed (identities.md, Commands by identity), so a row both
/// transports refuse by mistake fails, and so does one both allow. The
/// answers must be the same on both.
#[test]
fn the_network_api_answers_each_command_as_the_socket_does() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    let stub = Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => {
            reply("", 200, r#"{"id": 42, "app_slug": "agents"}"#)
        }
        "POST /app/installations/42/access_tokens" => reply(
            "",
            201,
            r#"{"token": "ghs_parity", "expires_at": "2099-01-01T00:00:00Z"}"#,
        ),
        _ => reply("", 404, "{}"),
    });
    let key = key_file("command-parity");
    // (arguments, a lane token's answer is `ok`, a worker token's is `ok`)
    #[rustfmt::skip]
    let rows: &[(&[&str], bool, bool)] = &[
        (&["ticket", "new", "--repo", "example/widgets", "--title", "X"], true, false),
        (&["ticket", "show", "t-1"], true, true),
        (&["ticket", "list"], true, true),
        (&["ticket", "ready"], true, true),
        (&["events", "t-1"], true, true),
        (&["status"], true, true),
        (&["ticket", "tier", "t-1", "deep"], false, false),
        (&["ticket", "priority", "t-1", "normal"], false, false),
        (&["ticket", "block", "t-1", "--by", "t-2"], false, false),
        (&["ticket", "unblock", "t-1", "--by", "t-2"], false, false),
        (&["ticket", "close", "t-1", "--note", "done"], false, false),
        (&["caps", "--host", "lane-host", "--lanes", "3"], false, false),
        (&["host", "forget", "lane-host"], false, false),
        (&["claim", "t-1", "--lease-secs", "60"], false, true),
        (&["run", "t-1", "--host", "local2"], true, true),
        (&["ack", "1"], false, false),
        (&["unpark", "t-1"], false, false),
        (&["note", "t-1", "--text", "N"], false, false),
        (&["settle", "t-1", "3", "--text", "R"], false, false),
        // A list changes nothing and is open to every caller (authz.rs).
        (&["commitment", "list"], true, true),
        (&["lesson", "list"], true, true),
        (&["job", "cancel", "t-1", "--why", "W"], false, false),
        (&["pause"], false, false),
        (&["resume"], false, false),
        (&["read", "--for", "lane-a"], true, false),
        (&["wait", "--for", "lane-a", "--after", "0", "--timeout", "0"], true, false),
        (&["post", "--from", "surveyor", "--kind", "reply", "--reply-to", "1", "--text", "ok"], false, false),
        (&["gh-token", "--repo", "example/widgets"], true, true),
        (&["token", "list"], false, false),
        (&["token", "issue", "--identity", "surveyor"], false, false),
        (&["ticket", "edit", "t-1", "--at", "1", "--title", "Y"], false, false),
        (&["ticket", "fixes-main", "t-1", "--why", "W"], false, false),
        (&["park", "move", "t-1", "--to", "flywheel", "--why", "W"], false, false),
        (&["answer", "t-1", "--text", "A"], false, false),
        (&["miss", "1", "--kind", "context", "--why", "W"], false, false),
        (&["commitment", "add", "--role", "surveyor", "--when", "in:1h", "--then", "T"], false, false),
        (&["lesson", "add", "--role", "surveyor", "--kind", "fact", "--scope", "always", "--evidence", "P-1", "--text", "L"], false, false),
    ];
    let text = enforced_with_app(&stub.url, &key);
    let (socket, http) = (
        world_from("command-socket", Duration::from_secs(5), None, None, &text),
        world_from("command-http", Duration::from_secs(5), None, None, &text),
    );
    for world in [&socket, &http] {
        tokens(world);
        // A pass over `run`'s ticket ends, with nothing to wait on.
        *world.lanes.5.lock().unwrap() = Some(crate::conductor::Report {
            outcome: crate::conductor::Outcome::Done,
            alerts: Vec::new(),
        });
    }
    let mut wrong = Vec::new();
    for (argv, lane, worker) in rows {
        for (token, expected, name) in [(LANE, *lane, "lane"), (WORKER, *worker, "worker")] {
            let (a, b) = (by_socket(&socket, argv, token), by_http(&http, argv, token));
            if !same(&a, &b) {
                wrong.push(format!("{argv:?} as {name}: socket {a:?}, http {b:?}"));
            }
            let ok = matches!(a, Response::Ok(_));
            if ok != expected {
                wrong.push(format!(
                    "{argv:?} as {name}: ok is {ok}, expected {expected}: {a:?}"
                ));
            }
        }
    }
    let _ = std::fs::remove_file(key);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn post(world: &World, head: &str, body: &str) -> String {
    let request = format!(
        "POST {COMMAND} HTTP/1.1\r\n{head}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    send(world.addr, request.as_bytes())
}

#[test]
fn the_network_api_takes_only_a_lane_or_worker_bearer_token() {
    let world = world_from(
        "command-refusals",
        Duration::from_secs(5),
        None,
        None,
        &enforced(),
    );
    tokens(&world);
    let status_json = serde_json::to_string(&command(&["status"])).unwrap();
    let status_body = status_json.as_str();
    // The body must parse as a request: check it with a token that works.
    let json = "Content-Type: application/json\r\n";
    let lane = format!("Authorization: Bearer {LANE}\r\n{json}");
    let answer = post(&world, &lane, status_body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert!(body(&answer).starts_with(r#"{"ok":"#), "{answer}");

    let role = format!("Authorization: Bearer {ROLE}\r\n{json}");
    let cookie = format!("Cookie: yard_session=whatever\r\n{json}");
    let unknown = format!("Authorization: Bearer yard_lane_nobody\r\n{json}");
    let basic = format!("Authorization: Basic {LANE}\r\n{json}");
    for (head, why) in [
        (role.as_str(), "a role token"),
        (cookie.as_str(), "a session cookie and no bearer"),
        (json, "no token"),
        (unknown.as_str(), "an unknown token"),
        (basic.as_str(), "another scheme"),
    ] {
        let answer = post(&world, head, status_body);
        assert_eq!(status(&answer), "401", "{why}: {answer}");
        assert_eq!(body(&answer), r#"{"error":"unauthorized"}"#, "{why}");
    }

    let mut with_token = command(&["status"]);
    with_token.token = Some(LANE.to_string());
    let in_body = &serde_json::to_string(&with_token).unwrap();
    assert_eq!(status(&post(&world, &lane, in_body)), "400");
    let form = format!("Authorization: Bearer {LANE}\r\nContent-Type: text/plain\r\n");
    assert_eq!(status(&post(&world, &form, status_body)), "415");
    let get = send(
        world.addr,
        format!("GET {COMMAND} HTTP/1.1\r\n\r\n").as_bytes(),
    );
    assert_eq!(status(&get), "405", "{get}");
    assert_eq!(header(&get, "Allow"), Some("POST"));

    // No CORS, and none of the console's Host and Origin checks: a page
    // elsewhere gets nothing it may read, and a proxy's Host is answered.
    let foreign = format!("Host: box.example.ts.net\r\nOrigin: https://evil.example\r\n{lane}");
    let answer = post(&world, &foreign, status_body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert!(
        !answer.to_ascii_lowercase().contains("access-control-"),
        "{answer}"
    );
}

#[test]
fn a_role_token_is_refused_over_the_network_whatever_enforce_says() {
    for (name, text) in [
        ("command-off", crate::config::testing::text("yard.db")),
        ("command-on", enforced()),
    ] {
        let world = world_from(name, Duration::from_secs(5), None, None, &text);
        tokens(&world);
        let unbound = "yard_role_unboundtokenforthenetworkapi";
        issue(&world, "role:flywheel", unbound, None);
        for token in [ROLE, unbound] {
            let mut request = command(&["status"]);
            request.token = Some(token.to_string());
            let answer = crate::service::server::ask_url(&url(&world), &request);
            assert!(
                matches!(&answer, Err(CliError::Service(error)) if error == "unauthorized"),
                "{name}: {answer:?}"
            );
        }
        let mut request = command(&["status"]);
        request.token = Some(WORKER.to_string());
        let answer: Result<Output, _> = crate::service::server::ask_url(&url(&world), &request);
        assert!(answer.is_ok(), "{name}: {answer:?}");
    }
}

/// The `yard` binary with no config, reaching yardd by `YARD_URL` alone.
fn yard_by_url(world: &World, token: &str, args: &[&str], stdin: &str) -> std::process::Output {
    use std::io::Write as _;
    let mut child = std::process::Command::new(crate::worker::tests::yard_binary())
        .args(args)
        .env_remove("YARD_CONFIG")
        .env("YARD_URL", url(world))
        .env("YARD_TOKEN", token)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn gh_token_and_the_credential_helper_work_over_the_network_with_no_config() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    let stub = Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => {
            reply("", 200, r#"{"id": 42, "app_slug": "agents"}"#)
        }
        "POST /app/installations/42/access_tokens" => reply(
            "",
            201,
            r#"{"token": "ghs_overthenetwork", "expires_at": "2099-01-01T00:00:00Z"}"#,
        ),
        _ => reply("", 404, "{}"),
    });
    let key = key_file("command-gh-token");
    let text = enforced()
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let world = world_from(
        "command-gh-token",
        Duration::from_secs(5),
        None,
        None,
        &text,
    );
    tokens(&world);
    super::tickets::ticket_n(&world, 1, "example/widgets", "Work", "", None);

    let out = yard_by_url(&world, LANE, &["gh-token", "--repo", "example/widgets"], "");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stdout.trim(), "ghs_overthenetwork");

    let ask = "protocol=https\nhost=github.com\npath=example/widgets.git\n\n";
    let out = yard_by_url(&world, LANE, &["credential", "get"], ask);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("password=ghs_overthenetwork"), "{stdout}");

    // A lane's token is read-only: GitHub refuses its push.
    let minted = stub
        .sent()
        .into_iter()
        .filter(|sent| sent.line.starts_with("POST /app/installations"))
        .collect::<Vec<_>>();
    assert!(!minted.is_empty());
    for sent in minted {
        let body: Value = serde_json::from_str(&sent.body).unwrap();
        assert_eq!(body["permissions"], json!({ "contents": "read" }));
    }
    let _ = std::fs::remove_file(key);
}

/// A loopback `http` URL is not sent through the proxy an environment names:
/// the bearer token would cross the network in the clear.
#[test]
fn a_loopback_http_url_ignores_the_environments_proxy() {
    let world = world_from(
        "command-proxy",
        Duration::from_secs(5),
        None,
        None,
        &enforced(),
    );
    tokens(&world);
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let mut child = std::process::Command::new(crate::worker::tests::yard_binary())
        .args(["status"])
        .env_remove("YARD_CONFIG")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .env("YARD_URL", url(&world))
        .env("YARD_TOKEN", LANE)
        .env("HTTP_PROXY", &address)
        .env("http_proxy", &address)
        .env("ALL_PROXY", &address)
        .env("all_proxy", &address)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // A client that went to the proxy would wait on it: end it instead.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(status) => break Some(status),
            None if std::time::Instant::now() > deadline => {
                let _ = child.kill();
                break None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    assert!(proxy.accept().is_err(), "the request went to the proxy");
    assert!(status.is_some_and(|status| status.success()), "{status:?}");
}

#[test]
fn a_plain_http_url_to_another_host_is_refused_before_the_token_is_sent() {
    // 192.0.2.1 is TEST-NET-1: nothing answers there, so a refusal that
    // had tried the network would say yardd is not answering instead.
    let mut request = command(&["status"]);
    request.token = Some(LANE.to_string());
    let refused = crate::service::server::ask_url("http://192.0.2.1:9", &request);
    assert!(
        matches!(&refused, Err(CliError::Usage(message)) if message.contains("not loopback")),
        "{refused:?}"
    );
    let out = std::process::Command::new(crate::worker::tests::yard_binary())
        .args(["status"])
        .env_remove("YARD_CONFIG")
        .env("YARD_URL", "http://192.0.2.1:9")
        .env("YARD_TOKEN", LANE)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("not loopback"), "{stderr}");
}

#[test]
fn a_wait_whose_http_client_leaves_stops_and_frees_its_connection() {
    use std::io::Write as _;
    use std::sync::atomic::Ordering;
    let world = world_from(
        "command-wait-gone",
        Duration::from_secs(5),
        None,
        None,
        &enforced(),
    );
    tokens(&world);
    let wait = serde_json::to_string(&command(&["wait", "--for", "owner", "--after", "0"]));
    let body = wait.unwrap();
    let request = format!(
        "POST {COMMAND} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {LANE}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        world.addr,
        body.len()
    );
    let mut client = TcpStream::connect(world.addr).unwrap();
    client.write_all(request.as_bytes()).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while world.shared.waits.load(Ordering::SeqCst) != 1 {
        assert!(std::time::Instant::now() < until, "the wait never began");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(client);
    while world.shared.waits.load(Ordering::SeqCst) != 0 {
        assert!(
            std::time::Instant::now() < until,
            "the wait outlived its client"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits cannot take every connection: past `MAX_WAITS` the next wait is
/// told to retry, and the console and other commands still answer.
#[test]
fn waits_leave_connections_for_the_console_and_other_commands() {
    use std::io::Write as _;
    use std::sync::atomic::Ordering;
    let world = world_from(
        "command-wait-cap",
        Duration::from_secs(30),
        None,
        None,
        &enforced(),
    );
    tokens(&world);
    let wait_body =
        serde_json::to_string(&command(&["wait", "--for", "owner", "--after", "0"])).unwrap();
    let wait = format!(
        "POST {COMMAND} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {LANE}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{wait_body}",
        world.addr,
        wait_body.len()
    );
    let mut clients = Vec::new();
    for _ in 0..crate::service::console::MAX_WAITS {
        let mut client = TcpStream::connect(world.addr).unwrap();
        client.write_all(wait.as_bytes()).unwrap();
        clients.push(client);
    }
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while world.shared.waits.load(Ordering::SeqCst) != crate::service::console::MAX_WAITS {
        assert!(std::time::Instant::now() < until, "the waits never began");
        std::thread::sleep(Duration::from_millis(20));
    }
    // One more command is refused at once, not queued behind the others.
    let over = send(world.addr, wait.as_bytes());
    assert_eq!(status(&over), "503", "{over}");
    assert!(body(&over).contains("retry"), "{over}");
    // The console, and a command that does not wait, still answer.
    assert_eq!(status(&get(world.addr, "/api/system")), "200");
    let status_cmd = serde_json::to_string(&command(&["ticket", "list"])).unwrap();
    let quick = post(
        &world,
        &format!(
            "Host: {}\r\nAuthorization: Bearer {LANE}\r\nContent-Type: application/json\r\n",
            world.addr
        ),
        &status_cmd,
    );
    assert_eq!(status(&quick), "200", "{quick}");
    drop(clients);
}
