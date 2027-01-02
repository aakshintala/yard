//! `POST /v1/command`: the network API answers as the socket does, and
//! takes only a lane or worker bearer token (identities.md, ticket 7).

use std::time::Duration;

use super::*;
use crate::cli::{Cli, CliError, Output};
use crate::service::actor;
use crate::service::server::{Request as Command, Response, Server};
use crate::store::NewToken;
use crate::testing::wait::wait_until;

pub(super) const LANE: &str = "yard_lane_testtokenforthenetworkapi";
const WORKER: &str = "yard_worker_testtokenforthenetworkapi";
const ROLE: &str = "yard_role_testtokenforthenetworkapi";

/// The example config with `enforce = "on"`, which needs its host to have
/// a worker token.
fn enforced() -> String {
    crate::config::testing::full("yard.db")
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

/// `lane-host` as a worker that has reported its capacity and takes any
/// ticket: a remote host that has sent nothing takes only marked tickets.
/// [`host_leaves`] ends it, so the rows after the claim see no worker.
fn host_reports(world: &World) {
    use crate::ports::job_runner::remote::Connection;
    use crate::worker::protocol::Message;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("lane-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    // The worker's end stays open for the test.
    std::mem::forget(peer);
}

fn host_leaves(world: &World) {
    if let Some(connection) = world.shared.workers.get("lane-host") {
        world.shared.workers.remove(&connection);
    }
}

pub(super) fn tokens(world: &World) {
    issue(world, "lane:t-1", LANE, None);
    issue(world, "worker:lane-host", WORKER, None);
    issue(world, "role:surveyor", ROLE, Some(actor::own_uid() + 1));
}

pub(super) fn url(world: &World) -> String {
    format!("http://{}", world.addr)
}

/// What the socket answers `argv` with `token`, from a uid other than
/// yardd's: the caller is the token's identity.
fn by_socket(world: &World, argv: &[&str], token: &str) -> Response {
    let server = Server {
        config: world.config.clone().into(),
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
        Err(CliError::Service(error)) => Response::Error(error.into()),
        Err(other) => panic!("{argv:?}: {other}"),
    }
}

pub(super) fn command(argv: &[&str]) -> Command {
    let args = ["yard", "--config", "unused.toml"].iter().chain(argv);
    let cli = Cli::try_parse_from(args).unwrap_or_else(|error| panic!("{argv:?}: {error}"));
    crate::cli::request(&cli.command).unwrap()
}

/// Whether two answers are one. Each world stamps its own start from the real
/// clock, so a time in ms since the epoch (13 digits or more: `down_since`, in
/// the value and in its text) is the same time with other digits. Shorter
/// numbers, such as the ticket in a refusal's `lane:t-1`, stay as they are.
fn same(socket: &Response, http: &Response) -> bool {
    flat(socket) == flat(http)
}

/// An answer as [`same`] compares it: its JSON, with each run of 13 digits
/// or more as `#`, and no figure of the process's own memory, which `status`
/// reads anew at each ask.
fn flat(response: &Response) -> String {
    let mut json = serde_json::to_value(response).unwrap();
    hide_memory(&mut json);
    let text = json.to_string();
    let mut flat = String::new();
    let mut run = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            run.push(c);
            continue;
        }
        if run.len() >= 13 {
            flat.push('#');
        } else {
            flat.push_str(&run);
        }
        run.clear();
        flat.push(c);
    }
    flat.pop();
    flat
}

fn hide_memory(json: &mut Value) {
    match json {
        Value::Object(fields) => {
            if fields.contains_key("now_bytes") {
                fields.clear();
            }
            fields.values_mut().for_each(hide_memory);
        }
        Value::Array(items) => items.iter_mut().for_each(hide_memory),
        _ => {}
    }
}

/// When the two answers to `at` are not [`same`], what a failure prints to
/// say why (t-337): the command, both answers as [`same`] compared them,
/// and the first byte where they differ with 80 bytes either side.
fn mismatch(at: &str, socket: &Response, http: &Response) -> Option<String> {
    let (a, b) = (flat(socket), flat(http));
    if a == b {
        return None;
    }
    let (x, y) = (a.as_bytes(), b.as_bytes());
    let first = x
        .iter()
        .zip(y)
        .position(|(p, q)| p != q)
        .unwrap_or(x.len().min(y.len()));
    // 80 bytes before the differing byte and 80 after it, widened outward to
    // whole characters so no byte is replaced.
    let near = |text: &str| {
        let mut from = first.saturating_sub(80).min(text.len());
        let mut to = (first + 81).min(text.len());
        while !text.is_char_boundary(from) {
            from -= 1;
        }
        while !text.is_char_boundary(to) {
            to += 1;
        }
        text[from..to].to_string()
    };
    Some(format!(
        "the answers differ: {at}\n\
         socket: {a}\n\
         http:   {b}\n\
         first difference at byte {first}:\n\
         socket near it: {}\n\
         http near it:   {}",
        near(&a),
        near(&b)
    ))
}

/// Records in `wrong` that the answers to `at` differ, first printing
/// [`mismatch`]'s report so a failure in CI says why.
fn compare(at: &str, socket: &Response, http: &Response, wrong: &mut Vec<String>) {
    compare_to(&mut std::io::stderr(), at, socket, http, wrong);
}

/// [`compare`], printing to `out`.
fn compare_to(
    out: &mut impl std::io::Write,
    at: &str,
    socket: &Response,
    http: &Response,
    wrong: &mut Vec<String>,
) {
    if let Some(report) = mismatch(at, socket, http) {
        writeln!(out, "{report}").unwrap();
        wrong.push(format!("{at}: socket {socket:?}, http {http:?}"));
    }
}

#[test]
#[should_panic(expected = "[\"status\"] as lane: socket")]
fn a_command_answered_differently_prints_both_answers_and_fails() {
    let text = |tail: &str| {
        Response::Error(format!("{}{tail}{}", "a".repeat(100), "z".repeat(100)).into())
    };
    let (socket, http) = (text("socket"), text("http"));
    let at = "[\"status\"] as lane";
    let report = mismatch(at, &socket, &http).unwrap();
    let mut out = Vec::new();
    let mut wrong = Vec::new();
    compare_to(&mut out, at, &socket, &socket, &mut wrong);
    assert!(out.is_empty() && wrong.is_empty());
    compare_to(&mut out, at, &socket, &http, &mut wrong);
    // What is printed is the whole report, before the failure below.
    assert_eq!(String::from_utf8(out).unwrap(), format!("{report}\n"));
    assert_eq!(wrong.len(), 1);
    let (a, b) = (flat(&socket), flat(&http));
    // `{"error":"` is 10 bytes, then the 100 `a`s: `s` and `h` differ next.
    let first = 110;
    assert!(report.contains(at), "{report}");
    assert!(report.contains(&format!("socket: {a}\n")), "{report}");
    assert!(report.contains(&format!("http:   {b}\n")), "{report}");
    assert!(report.contains(&format!("at byte {first}:")), "{report}");
    assert!(
        report.contains(&format!(
            "socket near it: {}\n",
            &a[first - 80..=first + 80]
        )),
        "{report}"
    );
    assert!(
        report.ends_with(&format!("http near it:   {}", &b[first - 80..=first + 80])),
        "{report}"
    );
    assert!(mismatch(at, &socket, &socket).is_none());
    // The parity test's own assertion, unchanged.
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_context_around_a_difference_keeps_whole_characters() {
    let text = |tail: &str| {
        let ends = ("é".repeat(60), "x".to_string() + &"ü".repeat(60));
        Response::Error(format!("{}{tail}{}", ends.0, ends.1).into())
    };
    let report = mismatch("x", &text("a"), &text("b")).unwrap();
    assert!(!report.contains('\u{fffd}'), "{report}");
}

#[test]
fn only_clock_values_are_the_same_with_other_digits() {
    let refused = |who: &str| Response::Error(format!("lane:{who} may not do that").into());
    assert!(same(&refused("t-1"), &refused("t-1")));
    assert!(!same(&refused("t-1"), &refused("t-2")));
    let down = |ms: u64| Response::Error(format!("down since {ms} by lane:t-1").into());
    assert!(same(&down(1_700_000_000_000), &down(1_800_000_000_000)));
    assert!(!same(&down(1_700_000_000_000), &down(12)));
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

/// What a caller gets from a command, over the socket.
#[derive(Clone, Copy)]
enum Out {
    /// Refused by authz: the answer is an error naming the actor, and the
    /// store is as it was.
    No,
    /// Refused as `No`, and the refusal is recorded: a `gh-token` writes a
    /// `github_calls` row for every request (identities.md, section 5).
    Logged,
    /// Answers, and the store is as it was. The text holds the string.
    Reads(&'static str),
    /// Answers, and the store changed. The text holds the string.
    Writes(&'static str),
    /// Permitted, and the command stops on a state this harness cannot
    /// reach: the error holds the string, and the store is as it was.
    Blocked(&'static str),
    /// Not asked: the row's state would not let this caller succeed, and
    /// another row gives its answer.
    Skip,
}
use Out::{Blocked, Logged, No, Reads, Skip, Writes};

/// What a write must leave in a world: what the function reads there, and
/// the text it must be.
type After = (fn(&World) -> String, &'static str);

/// A row of the commands-by-identity table: what each caller gets. Over
/// HTTP a role is refused whatever the row says; a lane and a worker get the
/// socket's answer.
struct Row {
    argv: &'static [&'static str],
    /// Run in both worlds before each caller: a park the row needs.
    prep: Option<fn(&World)>,
    /// What a permitted caller's write must leave in each world: what the
    /// function reads there, and the text it must be. A write both transports
    /// drop alike changes the store the same way, so only this catches it.
    after: Option<After>,
    lane: Out,
    worker: Out,
    role: Out,
}

fn row(argv: &'static [&'static str], lane: Out, worker: Out, role: Out) -> Row {
    Row {
        argv,
        prep: None,
        after: None,
        lane,
        worker,
        role,
    }
}

fn parked(world: &World) {
    let event = crate::conductor::Event::Parked(crate::conductor::ParkReport {
        step: crate::conductor::Step::Build,
        reason: crate::conductor::ParkReason::JobFailed,
        seen: "the job failed".to_string(),
        logs: Vec::new(),
    });
    super::tickets::append(world, TicketId(1), &[event]);
}

/// The body of t-1, for `unpark --body`.
fn body_of_t1(world: &World) -> String {
    world.store.ticket(TicketId(1)).unwrap().body
}

/// A field of t-1's last record, for `unpark --ci-job` and `--waive-proof`:
/// the record must be the `unparked` the command wrote.
fn unparked_field(world: &World, field: &str) -> String {
    let record = world.store.events(TicketId(1)).unwrap();
    let last = record.last().unwrap();
    assert_eq!(last.name, "unparked");
    last.payload[field].to_string()
}

fn ci_job_of_t1(world: &World) -> String {
    unparked_field(world, "ci_job")
}

fn waiver_of_t1(world: &World) -> String {
    unparked_field(world, "waive_proof")
}

/// t-1 parked `no_ci_job`: its fix has no CI job to prove it, for
/// `unpark --ci-job` and `--waive-proof`.
fn unproven(world: &World) {
    let event = crate::conductor::Event::Parked(crate::conductor::ParkReport {
        step: crate::conductor::Step::Diagnose,
        reason: crate::conductor::ParkReason::NoCiJob,
        seen: "no CI job runs where it fails".to_string(),
        logs: Vec::new(),
    });
    super::tickets::append(world, TicketId(1), &[event]);
}

/// `lane-host`'s lease ended long ago, and a job of t-1 there has not
/// ended, for `host forget`: the forget ends the job.
fn lost(world: &World) {
    world.shared.workers.acked_at("lane-host", 0);
    running(world);
}

/// A job of t-1 that has not ended, for `job cancel`.
fn running(world: &World) {
    let run = world.store.start_run(TicketId(1), "lane-host").unwrap();
    let kind = crate::ports::job_runner::JobKind::Build;
    world.store.new_job(run, TicketId(1), kind).unwrap();
}

/// t-1 stopped on its questions, for `answer`.
fn asked(world: &World) {
    use crate::conductor::{Event, ParkReason, ParkReport, Step};
    let events = [
        Event::QuestionsAsked {
            job: crate::types::JobId(1),
            questions: vec!["which one".to_string()],
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Parked(ParkReport {
            step: Step::Questions,
            reason: ParkReason::Questions,
            seen: "no doc settles it".to_string(),
            logs: Vec::new(),
        }),
    ];
    super::tickets::append(world, TicketId(1), &events);
}

/// One open finding on t-4, for `settle`.
fn found(world: &World) {
    use crate::store::{Cause, ReviewKind};
    let id = TicketId(4);
    let holder = holder("box");
    let lease = Duration::from_secs(3600);
    world.store.claim(id, &holder, lease).unwrap();
    let run = world.store.start_run(id, "box").unwrap();
    let kind = crate::ports::job_runner::JobKind::Review;
    let job = world.store.new_job(run, id, kind).unwrap().id;
    let held = crate::store::Held {
        ticket: id,
        holder: &holder,
        lease,
    };
    let commit = super::tickets::sha("a");
    let findings = [("one".to_string(), Cause::Implementation)];
    world
        .store
        .record_review(
            held,
            ReviewKind::Code,
            &commit,
            job,
            &findings,
            |review, ids| {
                crate::conductor::Event::Reviewed {
                    job,
                    review,
                    commit: commit.clone(),
                    findings: ids.to_vec(),
                    kind: ReviewKind::Code,
                    node: None,
                    causes: Vec::new(),
                }
                .to_row()
            },
        )
        .unwrap();
}

/// Every table the commands write, as text: tokens are left out, which a
/// request touches by being checked, and waiters, which a wait touches by
/// being open.
fn snapshot(world: &World) -> String {
    use rusqlite::types::ValueRef;
    let conn = rusqlite::Connection::open_with_flags(
        &world.config.database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let mut names = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap();
    let names: Vec<String> = names
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .filter(|name: &String| {
            !name.starts_with("sqlite_") && name != "tokens" && name != "waiters"
        })
        .collect();
    let mut out = String::new();
    for name in names {
        let mut select = conn.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
        let columns = select.column_count();
        let mut rows = select.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            out.push_str(&name);
            for column in 0..columns {
                // GitHub calls are stamped by the real clock.
                if name == "github_calls" && column == 1 {
                    continue;
                }
                out.push_str(&match row.get_ref(column).unwrap() {
                    ValueRef::Null => "|null".to_string(),
                    ValueRef::Integer(n) => format!("|{n}"),
                    ValueRef::Real(n) => format!("|{n}"),
                    ValueRef::Text(text) => format!("|{}", String::from_utf8_lossy(text)),
                    ValueRef::Blob(bytes) => format!("|{} bytes", bytes.len()),
                });
            }
            out.push('\n');
        }
    }
    out
}

/// What a refusal says: an actor that may not, or a command for admin only.
fn refusal(error: &str) -> bool {
    error.contains(" may not ")
        || error.contains("only admin")
        || error.contains(" but the caller is ")
}

/// Rows of the commands-by-identity table (identities.md, section 1) that a
/// request can carry: each run once by the socket in one world and once over
/// HTTP in a twin, in the same order, so their stores move alike. Each row
/// says what a lane, a worker and a role get. A permitted caller gets its
/// output and the state change; a caller that is not is refused and writes
/// nothing. Both transports must give the same answer and leave the same
/// store, so a row both refuse by mistake fails, and so does one both allow.
/// A role's token is refused over HTTP.
///
/// Not requests, so not here: `slot run`, `cache clear`, `review trust-on`,
/// `ticket mark` and the worker's append of conductor events travel by the
/// worker's TCP protocol, or are the table's names for `ticket label`,
/// `milestone` and `hold`. The table's `unpark --model` is not a flag of the
/// CLI yet, and its owner answer is the `decision record` row here.
#[test]
fn the_network_api_answers_each_command_as_the_socket_does() {
    // The table is long and a debug build's frames are large: the body runs
    // on a thread with room, as a test thread's 2 MiB is nearly all used.
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(the_network_api_answers_each_command_body)
        .unwrap()
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn the_network_api_answers_each_command_body() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    let stub = Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => reply(
            "",
            201,
            r#"{"token": "ghs_parity", "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
        _ => reply("", 404, "{}"),
    });
    let key = key_file("command-parity");
    // The new body `unpark --body` sends, read by the client from a file.
    let body = crate::testing::temp_path("command-parity-body");
    std::fs::write(&body, "The new body\n").unwrap();
    let body: &'static str = Box::leak(body.to_string_lossy().into_owned().into_boxed_str());
    let with_body: &'static [&'static str] =
        Box::leak(Box::new(["unpark", "t-1", "--ruling", "R", "--body", body]));
    let prep = |prep: fn(&World), row: Row| Row {
        prep: Some(prep),
        ..row
    };
    let after = |seen: fn(&World) -> String, want: &'static str, row: Row| Row {
        after: Some((seen, want)),
        ..row
    };
    #[rustfmt::skip]
    let rows = vec![
        row(&["ticket", "show", "t-1"], Reads("Lane's own"), Reads("Lane's own"), Reads("Lane's own")),
        row(&["ticket", "list"], Reads("t-2"), Reads("t-2"), Reads("t-2")),
        row(&["ticket", "ready"], Reads("t-1"), Reads("t-1"), Reads("t-1")),
        row(&["status"], Reads("launching: on"), Reads("launching: on"), Reads("launching: on")),
        row(&["ticket", "new", "--repo", "example/widgets", "--summary", "S", "--title", "X", "--as-is"], Writes("t-5"), No, Writes("t-6")),
        row(&["ticket", "new", "--repo", "example/widgets", "--summary", "S", "--title", "X", "--as-is", "--priority", "urgent", "--why", "W"], No, No, Writes("t-7")),
        row(&["ticket", "new", "--repo", "example/widgets", "--summary", "S", "--title", "X", "--as-is", "--fixes-main", "--why", "W"], No, No, Writes("t-8")),
        row(&["ticket", "tier", "t-1", "deep"], No, No, Writes("tier set to deep")),
        row(&["events", "t-1"], Reads("tier"), Reads("tier"), Reads("tier")),
        row(&["ticket", "priority", "t-1", "low"], No, No, Writes("priority set to low")),
        row(&["ticket", "fixes-main", "t-2", "--why", "W"], No, No, Writes("marked as fixing main")),
        row(&["ticket", "block", "t-1", "--by", "t-2"], No, No, Writes("t-1")),
        row(&["ticket", "unblock", "t-1", "--by", "t-2"], No, No, Writes("t-1")),
        row(&["ticket", "label", "t-1", "bug"], No, No, Writes("t-1")),
        row(&["ticket", "milestone", "t-1", "m1"], No, No, Writes("t-1")),
        row(&["ticket", "hold", "t-2", "--sighting"], No, No, Writes("t-2")),
        row(&["ticket", "edit", "t-1", "--at", "1", "--title", "Y"], No, No, Writes("edited by surveyor")),
        row(&["note", "t-1", "--text", "N"], No, No, Writes("")),
        prep(parked, row(&["park", "move", "t-1", "--to", "flywheel", "--why", "W"], No, No, Writes("park.moved"))),
        prep(parked, row(&["unpark", "t-1"], Writes("unparked"), No, Blocked("a role's unpark needs --ruling"))),
        prep(parked, row(&["unpark", "t-1", "--why", "W"], Skip, No, Writes("unparked"))),
        prep(parked, row(&["unpark", "t-1", "--ruling", "R"], No, No, Writes("recorded"))),
        prep(parked, after(body_of_t1, "The new body\n", row(with_body, No, No, Writes("recorded")))),
        prep(unproven, after(ci_job_of_t1, "\"check-macos\"", row(&["unpark", "t-1", "--ruling", "R", "--ci-job", "check-macos"], No, No, Writes("recorded")))),
        prep(unproven, after(waiver_of_t1, "true", row(&["unpark", "t-1", "--ruling", "R", "--waive-proof"], No, No, Writes("recorded")))),
        prep(running, row(&["job", "cancel", "t-1", "--why", "W"], No, No, Writes("stopped build job"))),
        row(&["caps", "--host", "lane-host", "--lanes", "3"], No, No, Writes("lanes 3")),
        row(&["commitment", "add", "--role", "surveyor", "--when", "post:post", "--then", "T"], No, No, Writes("C-1")),
        row(&["commitment", "add", "--role", "surveyor", "--when", "in:2h", "--then", "T", "--no-event", "E"], No, No, Writes("C-2")),
        row(&["commitment", "list"], Reads("C-2"), Reads("C-2"), Reads("C-2")),
        row(&["commitment", "done", "1", "--text", "D"], No, No, Writes("done")),
        row(&["commitment", "drop", "2", "--why", "W"], No, No, Writes("dropped")),
        row(&["lesson", "add", "--role", "surveyor", "--kind", "fact", "--scope", "always", "--evidence", "P-1", "--text", "L"], No, No, Writes("L-1")),
        row(&["lesson", "list"], Reads("L-1"), Reads("L-1"), Reads("L-1")),
        row(&["lesson", "rescope", "1", "--scope", "repo:example/widgets", "--evidence", "P-1"], No, No, Writes("L-2")),
        row(&["lesson", "retire", "2", "--why", "W"], No, No, Writes("retired")),
        row(&["miss", "1", "--kind", "context", "--why", "W"], No, No, Writes("M-1")),
        prep(host_reports, row(&["claim", "t-1", "--lease-secs", "60"], No, Writes("run@lane-host"), No)),
        // The harness's lanes end a pass at once with `done` and write nothing.
        prep(host_leaves, row(&["run", "t-1", "--host", "local2"], Reads("done"), Reads("done"), Reads("done"))),
        row(&["ack", "1"], No, No, Writes("rounds.acknowledged")),
        prep(found, row(&["settle", "t-4", "1", "--text", "R"], No, No, Writes("findings settled"))),
        prep(asked, row(&["answer", "t-1", "--text", "A"], No, No, Writes("recorded"))),
        row(&["post", "--from", "surveyor", "--to", "lane-a", "--kind", "post", "--text", "N"], No, No, Writes("")),
        row(&["read", "--for", "lane-a"], Reads("N"), No, Reads("N")),
        row(&["wait", "--for", "lane-a", "--after", "0", "--timeout", "0"], Reads("N"), No, Reads("N")),
        row(&["pause"], No, No, Writes("paused")),
        row(&["resume"], No, No, Writes("launching: on")),
        row(&["gh-token", "--repo", "example/widgets"], Writes("ghs_parity"), Writes("ghs_parity"), Logged),
        row(&["ticket", "close", "t-3", "--note", "done"], No, Writes("close requested"), Skip),
        row(&["ticket", "close", "t-2", "--note", "done"], No, No, Writes("t-2 closed")),
        prep(lost, row(&["host", "forget", "lane-host"], No, No, Writes("forgotten"))),
        // No worker is connected in this harness, so there is none to restart.
        row(&["restart", "workers"], No, No, Reads("No worker is connected")),
        // The one row whose permitted caller does not succeed (D-238-1): no
        // role activation runs in this harness, so there is none to cancel.
        // The role is still checked: it reaches the command's own answer,
        // not a refusal, and a lane and a worker are refused.
        row(&["restart", "role", "surveyor"], No, No, Blocked("has nothing running")),
        row(&["decision", "record", "--owner-said", "yes", "--asked", "q", "--covers", "c", "--life", "once", "--ticket", "t-1"], No, No, Writes("")),
        // Last: stopping a lane revokes its lane token.
        row(&["lane", "stop", "t-1", "--why", "W"], No, No, Writes("Stopped t-1")),
    ];
    let text = enforced_with_app(&stub.url, &key).replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nsighting_logins = [\"github-actions[bot]\"]\n",
        1,
    );
    let (socket, http) = (
        world_from("command-socket", Duration::from_secs(5), None, None, &text),
        world_from("command-http", Duration::from_secs(5), None, None, &text),
    );
    for world in [&socket, &http] {
        tokens(world);
        super::tickets::ticket_n(world, 1, "example/widgets", "Lane's own", "", None);
        super::tickets::ticket_n(world, 2, "example/widgets", "Another", "", Some(2));
        // The ticket a worker closes: its host holds the claim and its PR merged.
        let held = super::tickets::ticket_n(world, 3, "example/widgets", "Held", "", None);
        world
            .store
            .claim(held, &holder("lane-host"), Duration::from_secs(2 * 86_400))
            .unwrap();
        let merged = crate::conductor::Event::Merged {
            pr: crate::types::PrNumber(3),
            commit: super::tickets::sha("c"),
        };
        super::tickets::append(world, held, &[merged]);
        super::tickets::ticket_n(world, 4, "example/widgets", "Reviewed", "", None);
        // A pass over `run`'s ticket ends, with nothing to wait on.
        *world.lanes.5.lock().unwrap() = Some(crate::conductor::Report {
            outcome: crate::conductor::Outcome::Done,
            alerts: Vec::new(),
        });
    }
    let mut wrong = Vec::new();
    for Row {
        argv,
        prep,
        after: wanted,
        lane,
        worker,
        role,
    } in &rows
    {
        for (name, token, expected) in [
            ("lane", LANE, *lane),
            ("worker", WORKER, *worker),
            ("role", ROLE, *role),
        ] {
            if matches!(expected, Skip) {
                continue;
            }
            if let (Some(prep), Reads(_) | Writes(_)) = (prep, expected) {
                prep(&socket);
                prep(&http);
            }
            let before = snapshot(&socket);
            let a = by_socket(&socket, argv, token);
            let at = format!("{argv:?} as {name}");
            let b = if token == ROLE {
                // A role's token is socket-only: HTTP refuses it, and the
                // twin takes the same command from the socket, so the stores
                // go on moving alike.
                let b = by_http(&http, argv, token);
                if !matches!(&b, Response::Error(error) if error.text == "unauthorized") {
                    wrong.push(format!("{at}: over HTTP {b:?}, not unauthorized"));
                }
                by_socket(&http, argv, token)
            } else {
                by_http(&http, argv, token)
            };
            compare(&at, &a, &b, &mut wrong);
            if snapshot(&socket) != snapshot(&http) {
                let (x, y) = (snapshot(&socket), snapshot(&http));
                let diff: Vec<_> = x
                    .lines()
                    .filter(|l| !y.lines().any(|m| m == *l))
                    .chain(y.lines().filter(|l| !x.lines().any(|m| m == *l)))
                    .collect();
                wrong.push(format!(
                    "{at}: the stores differ after the command: {diff:?}"
                ));
            }
            let after = snapshot(&socket);
            match (expected, &a) {
                (No, Response::Error(error)) if refusal(error) && after == before => {}
                (Logged, Response::Error(error)) if refusal(error) && after != before => {}
                (Blocked(text), Response::Error(error))
                    if error.contains(text) && after == before => {}
                (Reads(text), Response::Ok(out)) if out.text.contains(text) && after == before => {}
                (Writes(text), Response::Ok(out)) if out.text.contains(text) && after != before => {
                }
                _ => wrong.push(format!(
                    "{at}: expected {}, got {a:?}{}",
                    match expected {
                        No => "a refusal that wrote nothing",
                        Logged => "a refusal that was recorded",
                        Blocked(_) => "the command's own refusal, nothing written",
                        Reads(_) => "an answer that wrote nothing",
                        _ => "an answer and a change",
                    },
                    if after == before {
                        " (nothing changed)"
                    } else {
                        ""
                    }
                )),
            }
            if let (Some((seen, want)), Writes(_)) = (wanted, expected) {
                for (side, world) in [("socket", &socket), ("http", &http)] {
                    let got = seen(world);
                    if got != *want {
                        wrong.push(format!("{at}: {side} world holds {got:?}, not {want:?}"));
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_file(key);
    let _ = std::fs::remove_file(body);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The commands only admin may run, which no token reaches: admin gets its
/// answer and a change on the socket, and every other caller is refused on
/// both transports, with nothing written.
#[test]
fn the_admin_only_commands_are_refused_to_every_caller_the_network_reaches() {
    let (socket, http) = (
        world_from(
            "command-admin-socket",
            Duration::from_secs(5),
            None,
            None,
            &enforced(),
        ),
        world_from(
            "command-admin-http",
            Duration::from_secs(5),
            None,
            None,
            &enforced(),
        ),
    );
    // (arguments, what admin's answer holds, whether it writes)
    #[rustfmt::skip]
    let rows: &[(&[&str], &str, bool)] = &[
        // Listing tokens is audited.
        (&["token", "list"], "worker:lane-host", true),
        (&["token", "issue", "--identity", "role:flywheel", "--bind-uid", "99999"], "yard_role_", true),
        (&["token", "revoke", "4"], "", true),
        (&["owner", "enroll", "--label", "phone"], "", true),
        (&["owner", "list"], "", false),
    ];
    for world in [&socket, &http] {
        tokens(world);
    }
    let admin = Server {
        config: socket.config.clone().into(),
        clock: socket.clock.clone(),
        lanes: socket.lanes.clone(),
        shared: socket.shared.clone(),
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
    };
    let mut wrong = Vec::new();
    for (argv, text, writes) in rows {
        for token in [LANE, WORKER, ROLE] {
            let before = snapshot(&socket);
            let (a, b) = (by_socket(&socket, argv, token), by_http(&http, argv, token));
            let refused = matches!(&a, Response::Error(error) if refusal(error));
            if !refused || snapshot(&socket) != before {
                wrong.push(format!("{argv:?} on the socket as {token}: {a:?}"));
            }
            if token != ROLE && !same(&a, &b) {
                wrong.push(format!("{argv:?} as {token}: socket {a:?}, http {b:?}"));
            }
        }
        // Admin: yardd's own uid, no token.
        let before = snapshot(&socket);
        match admin.answer_from(&command(argv), actor::own_uid()) {
            Response::Ok(out)
                if out.text.contains(text) && (snapshot(&socket) != before) == *writes => {}
            other => wrong.push(format!(
                "{argv:?} as admin: {other:?}, changed {}",
                snapshot(&socket) != before
            )),
        }
    }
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
fn history_reports_completed_console_requests_without_secrets() {
    let world = world("request-cpu", Duration::from_secs(5));
    let server = Server {
        config: world.config.clone().into(),
        clock: world.clock.clone(),
        lanes: world.lanes.clone(),
        shared: world.shared.clone(),
        request_timeout: Duration::from_secs(5),
        response_timeout: Duration::from_secs(5),
    };
    let Response::Ok(empty) = server.answer(&command(&["status", "--history"])) else {
        panic!("history refused")
    };
    assert_eq!(empty.value["requests"]["kinds"], json!([]));
    assert_eq!(empty.value["samples"], json!([]));
    assert!(empty.text.contains("open requests are not included"));
    let Response::Ok(plain) = server.answer(&command(&["status"])) else {
        panic!("status refused")
    };
    assert!(plain.value.get("requests").is_none());
    tokens(&world);
    owner_get(&world, "/api/tickets/t-12345?secret=first");
    owner_get(&world, "/api/tickets/t-67890?secret=second");
    let blocked = send(
        world.addr,
        b"POST /api/files/blocked HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert_eq!(status(&blocked), "400");
    let file = format!(
        "DELETE /api/files/123456 HTTP/1.1\r\nOrigin: http://{}\r\nCookie: yard_session={}\r\n\r\n",
        world.addr,
        reader(&world)
    );
    let _ = send(world.addr, file.as_bytes());
    get(world.addr, "/unknown-secret");
    let body = serde_json::to_string(&command(&["status"])).unwrap();
    post(
        &world,
        "Content-Type: application/json\r\nAuthorization: Bearer wrong-secret\r\n",
        &body,
    );
    let _ = by_http(&world, &["status"], LANE);
    let _ = by_http(&world, &["ticket", "show", "t-987654"], LANE);
    let mut completed = None;
    wait_until("the console requests to finish", || {
        let Response::Ok(output) = server.answer(&command(&["status", "--history"])) else {
            panic!("history refused")
        };
        let kinds = output.value["requests"]["kinds"].as_array().unwrap();
        let ready = [
            ("GET /api/tickets/{id}", 2),
            ("command refused", 1),
            ("command status", 1),
            ("command ticket show", 1),
            ("POST files blocked", 1),
            ("DELETE File", 1),
            ("other", 1),
        ]
        .iter()
        .all(|(kind, count)| {
            kinds
                .iter()
                .any(|row| row["kind"] == *kind && row["count"] == *count)
        });
        if ready {
            completed = Some(output);
        }
        ready
    });
    let output = completed.expect("the completed history");
    let kinds = output.value["requests"]["kinds"].as_array().unwrap();
    let find = |name: &str| kinds.iter().find(|row| row["kind"] == name).unwrap();
    assert_eq!(find("GET /api/tickets/{id}")["count"], 2);
    assert_eq!(find("command refused")["count"], 1);
    assert_eq!(find("command status")["count"], 1);
    assert_eq!(find("command ticket show")["count"], 1);
    assert_eq!(find("POST files blocked")["count"], 1);
    assert_eq!(find("DELETE File")["count"], 1);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert!(find("command status")["cpu_ms"].is_number());
    assert_eq!(find("other")["count"], 1);
    assert!(output.text.contains("open requests are not included"));
    let result = output.value.to_string();
    for secret in [
        "12345",
        "67890",
        "987654",
        "first",
        "second",
        "wrong-secret",
        LANE,
    ] {
        assert!(!result.contains(secret));
    }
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
        ("command-off", crate::config::testing::full("yard.db")),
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
    let mut child = crate::testing::command(crate::testing::yard_binary())
        .args(args)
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
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => reply(
            "",
            201,
            r#"{"token": "ghs_overthenetwork", "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}}"#,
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

/// A build job `yardd` starts on its own host, with `YARD_CONFIG` in
/// `yardd`'s environment and no `[client] url`: the runner points it at the
/// network API `[console] listen` names and drops `YARD_CONFIG`, so its
/// `yard job end done` is the lane's, and recorded. With the `YARD_CONFIG`
/// left in, its `yard` would go to the socket instead, where `yardd`'s own
/// user is admin, which may not end a job.
#[test]
fn a_job_given_yardds_environment_ends_as_its_lane_over_the_network_api() {
    use std::io::Write as _;
    let world = world_from(
        "command-job-end",
        Duration::from_secs(5),
        None,
        Some(false),
        &crate::config::testing::full("yard.db"),
    );
    assert_eq!(world.config.client.url, None);
    let address = world.config.job_api_url().unwrap();
    assert_eq!(address, url(&world));
    let ticket = super::tickets::ticket_n(&world, 1, "example/widgets", "Work", "", None);
    let holder = "run@lane-host";
    world
        .store
        .claim(ticket, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world
        .store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    world
        .store
        .issue_job_token(ticket, holder, &actor::hash(LANE), &job.key)
        .unwrap();
    // `yardd`'s config, which its environment names.
    let config = world.dir.join("yard.toml");
    std::fs::write(&config, crate::config::testing::full("yard.db")).unwrap();

    let mut command = crate::testing::command(crate::testing::yard_binary());
    command
        .env("YARD_CONFIG", &config)
        .env("YARD_TOKEN", LANE)
        .env("YARD_JOB", &job.key);
    crate::ports::job_runner::live::reach_at(&mut command, &address);
    let mut child = command
        .args(["job", "end", "done", "--form", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let form = r#"{"changed": "- A change.", "check": "- `cargo test`: passes",
                   "left_out": "", "weakened": "none"}"#;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(form.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(stdout.trim(), "recorded");
    let handoff = world.store.handoff(job.id).unwrap().expect("no handoff");
    assert_eq!(handoff.outcome, "done");
}

/// An activation's job on `yardd`'s own host reaches it at the network API
/// too, with its activation's token, which is accepted there while the
/// activation runs. A role token of no activation stays refused there.
#[test]
fn a_running_activations_token_is_accepted_over_the_network() {
    let world = world_from(
        "command-activation",
        Duration::from_secs(5),
        None,
        None,
        &enforced(),
    );
    tokens(&world);
    let activation = crate::store::testing::running_activation(&world.store, "surveyor");
    let token = "yard_role_activationtokenforthenetwork";
    world
        .store
        .issue_activation_token(
            activation,
            "surveyor",
            &actor::hash(token),
            Timestamp(i64::MAX),
        )
        .unwrap();
    let out = yard_by_url(&world, token, &["status"], "");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = yard_by_url(&world, ROLE, &["status"], "");
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unauthorized"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Over the network too, `yard job wait` is a kept helper's read only once
/// its client got the answer (t-1446): not when the client left first, nor
/// when the job's text cannot be read.
#[test]
fn a_kept_helper_is_read_over_the_network_only_by_a_client_that_got_the_answer() {
    use crate::store::CommitmentState::{Done, Open};
    for (name, text, leaves, state) in [
        ("kept-read", true, false, Done),
        ("kept-missing", false, false, Open),
        ("kept-left", true, true, Open),
    ] {
        let world = world_from(name, Duration::from_secs(5), None, None, &enforced());
        let log = world.dir.join("text");
        if text {
            std::fs::write(&log, "The result.").unwrap();
        }
        let token = "yard_role_keptoverthenetwork";
        let (store, job) =
            crate::store::testing::ended_kept_helper(world.store, "surveyor", token, &log);
        let body = serde_json::to_string(&command(&["job", "wait", &job.0.to_string()])).unwrap();
        let request = format!(
            "POST /v1/command HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            world.addr,
            body.len()
        );
        // Answered on this thread, so the client has left before the read.
        let console = Console {
            config: world.live.clone(),
            clock: world.clock.clone(),
            shared: world.shared.clone(),
            lanes: world.lanes.clone(),
            timeout: Duration::from_secs(5),
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stream = listener.accept().unwrap().0;
        client.write_all(request.as_bytes()).unwrap();
        let mut client = (!leaves).then_some(client);
        let names = Names::new(world.addr, None, None);
        console.connection(
            &stream,
            &names,
            &mut console.shared.requests.guard(&*console.clock),
        );
        drop(stream);
        if let Some(client) = &mut client {
            let mut answer = String::new();
            client.read_to_string(&mut answer).unwrap();
            assert_eq!(answer.contains("The result."), text, "{answer}");
            assert_eq!(answer.contains("cannot be read"), !text, "{answer}");
        }
        let commitment = store.kept_commitment(job).unwrap().unwrap();
        assert_eq!(commitment.state, state, "{name}");
    }
}

/// The Mac's worker token (INSTALL.md, section 11) is one string in two
/// places: `yardd`'s `worker_token` file, which a registration is checked
/// against, and the store, which the network API checks. Issued by `yardd`,
/// it passes both and mints the conductor's set for the worker's push; a
/// string made by `openssl rand` is in the file only, so git over the network
/// is refused.
#[test]
fn a_token_yardd_issued_for_a_host_registers_and_gets_git_tokens_over_the_network() {
    use crate::ports::github::live::stub::{Stub, reply};
    use crate::ports::github::live::tests::key_file;
    let stub = Stub::serve(|line| match line {
        "GET /repos/example/widgets/installation" => reply(
            "",
            200,
            r#"{"id": 42, "app_slug": "agents", "permissions": {"contents": "write"}}"#,
        ),
        "POST /app/installations/42/access_tokens" => reply(
            "",
            201,
            r#"{"token": "ghs_forthemac", "expires_at": "2099-01-01T00:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
        _ => reply("", 404, "{}"),
    });
    let key = key_file("command-worker-git");
    let text = enforced()
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let world = world_from(
        "command-worker-git",
        Duration::from_secs(5),
        None,
        None,
        &text,
    );
    tokens(&world);
    let dir = crate::testing::temp_path("mac-token");
    std::fs::create_dir_all(&dir).unwrap();
    let issued = dir.join("mac-worker.token");
    std::fs::write(&issued, format!("{WORKER}\n")).unwrap();
    let made_by_openssl = "9f2c1be07a4d85306e1b7c92ad4f08e3b65d7a1c0e94f2b8d3a6c57e10b9f4a2";
    let unissued = dir.join("unissued.token");
    std::fs::write(&unissued, format!("{made_by_openssl}\n")).unwrap();

    // Both files pass the registration's file check; only the issued one is
    // a token the network API knows.
    for (path, token) in [(&issued, WORKER), (&unissued, made_by_openssl)] {
        assert_eq!(
            crate::service::workers::expected_token(path).unwrap(),
            token
        );
    }
    let ask = "protocol=https\nhost=github.com\npath=example/widgets.git\n\n";
    let out = yard_by_url(&world, WORKER, &["credential", "get"], ask);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.contains("password=ghs_forthemac"), "{stdout}");
    let minted = stub
        .sent()
        .into_iter()
        .filter(|sent| sent.line.starts_with("POST /app/installations"))
        .collect::<Vec<_>>();
    assert_eq!(minted.len(), 1);
    let body: Value = serde_json::from_str(&minted[0].body).unwrap();
    assert_eq!(body["permissions"]["contents"], "write");

    let out = yard_by_url(
        &world,
        made_by_openssl,
        &["gh-token", "--repo", "example/widgets"],
        "",
    );
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("unauthorized"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(dir);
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
    let mut child = crate::testing::command(crate::testing::yard_binary())
        .args(["status"])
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
    let out = crate::testing::command(crate::testing::yard_binary())
        .args(["status"])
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
    wait_until("the wait to begin", || {
        world.shared.waits.load(Ordering::SeqCst) == 1
    });
    drop(client);
    wait_until("the wait to end with its client", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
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
    for _ in 0..MAX_WAITS {
        let mut client = TcpStream::connect(world.addr).unwrap();
        client.write_all(wait.as_bytes()).unwrap();
        clients.push(client);
    }
    wait_until("every wait to begin", || {
        world.shared.waits.load(Ordering::SeqCst) == MAX_WAITS
    });
    // One more command is refused at once, not queued behind the others.
    let over = send(world.addr, wait.as_bytes());
    assert_eq!(status(&over), "503", "{over}");
    assert!(body(&over).contains("retry"), "{over}");
    let logged = "yardd: dropped 127.0.0.1: 8 waits are open: answered 503";
    assert!(world.shared.drops.lines().iter().any(|l| l == logged));
    // The console, and a command that does not wait, still answer.
    assert_eq!(status(&owner_get(&world, "/api/system")), "200");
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

/// A world whose only build slot is taken, and `MAX_COMMANDS` lanes' takes
/// that wait for it: every place a command can have.
fn crowd_of_takes(name: &str) -> (World, Vec<TcpStream>) {
    use std::io::Write as _;
    let world = world_from(
        name,
        Duration::from_secs(30),
        None,
        None,
        &crate::config::testing::full("yard.db"),
    );
    tokens(&world);
    let host = world.config.service.host.clone();
    let id = crate::store::testing::ticket(&world.store, "t", &[]).id;
    let run = world.store.start_run(id, &host).unwrap();
    let job = world
        .store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap()
        .key;
    world.shared.slots(&host).set_cap(1);
    let take = |run: &str| {
        let request = Command {
            command: crate::cli::Command::Build(crate::cli::BuildCommand::Slot {
                command: crate::cli::SlotCommand::Take {
                    job: job.clone(),
                    wait_ms: None,
                    run: Some(run.to_string()),
                },
            }),
            stdin: String::new(),
            token: None,
        };
        let body = serde_json::to_string(&request).unwrap();
        format!(
            "POST {COMMAND} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {LANE}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            world.addr,
            body.len()
        )
    };
    // One lane holds the only slot.
    let first = send(world.addr, take("1").as_bytes());
    assert!(first.contains("key"), "{first}");
    let waiting: Vec<TcpStream> = (0..MAX_COMMANDS)
        .map(|n| {
            let mut client = TcpStream::connect(world.addr).unwrap();
            client
                .write_all(take(&format!("{}", n + 2)).as_bytes())
                .unwrap();
            client
        })
        .collect();
    wait_until("every take to hold its place", || {
        world.shared.places.commands.open() == MAX_COMMANDS
    });
    (world, waiting)
}

/// None of the takes was answered: each still holds its connection.
fn still_waiting(waiting: &[TcpStream]) {
    for client in waiting {
        client.set_nonblocking(true).unwrap();
        let peeked = client.peek(&mut [0; 1]);
        assert!(peeked.is_err(), "a take was answered: {peeked:?}");
    }
}

/// t-1848: lanes waiting for a build slot leave the app's reads answered.
#[test]
fn slot_takes_that_wait_leave_the_app_its_connections() {
    let (world, waiting) = crowd_of_takes("command-take-crowd");
    let read = owner_get(&world, "/api/nav");
    still_waiting(&waiting);
    assert_eq!(status(&read), "200", "{read}");
}

/// A command over the cap gets a 503 with no body, which the client takes
/// as no answer of yardd's, so a lane asks again; it runs once there is room.
#[test]
fn a_command_over_the_cap_is_told_to_ask_again() {
    let (world, waiting) = crowd_of_takes("command-over-cap");
    let mut request = command(&["ticket", "list"]);
    let list = serde_json::to_string(&request).unwrap();
    let head = format!(
        "Host: {}\r\nAuthorization: Bearer {LANE}\r\nContent-Type: application/json\r\n",
        world.addr
    );
    let over = post(&world, &head, &list);
    assert_eq!(status(&over), "503", "{over}");
    assert_eq!(header(&over, "retry-after"), Some("1"), "{over}");
    assert_eq!(body(&over), "", "{over}");
    request.token = Some(LANE.to_string());
    let asked = crate::service::server::ask_url(&url(&world), &request);
    assert!(matches!(asked, Err(CliError::Unreachable(_))), "{asked:?}");
    still_waiting(&waiting);
    let logged = "yardd: dropped 127.0.0.1: 64 commands are open: answered 503";
    assert!(world.shared.drops.lines().iter().any(|l| l == logged));

    drop(waiting);
    wait_until("the takes to end with their clients", || {
        world.shared.places.commands.open() == 0
    });
    let asked = crate::service::server::ask_url(&url(&world), &request);
    assert!(asked.is_ok(), "{asked:?}");
}
