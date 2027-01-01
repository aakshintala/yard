//! The worker listener's tests: a real listener on a local port, spoken to
//! as a worker or a stranger would, against fake stores and builds. Edit this
//! for tests of `workers.rs` and the helpers they share; a subject with its
//! own file goes in `tests/`.

use super::*;
use crate::StoreConfig;
use crate::config::Config;
use crate::store::testing::TicketEvents;
use crate::testing::wait::{self, wait_until};
use crate::worker::protocol::{BUILD, VERSION};

mod clear_below;
mod clones;
mod dead_holds;
mod drops;
mod review_run_hold;
use std::cell::Cell;
use std::io::{Read, Write};
use std::path::Path;

#[test]
fn failed_removal_log_names_the_ticket_and_both_paths() {
    let line = removal_error(
        TicketId(42),
        Path::new("/worktrees/example/widgets/t-42"),
        Path::new("/worktrees/example/widgets/t-42-check"),
        "lane-host",
        "Directory not empty",
    );
    assert_eq!(
        line,
        "yardd: removing t-42's worktree /worktrees/example/widgets/t-42 (scratch /worktrees/example/widgets/t-42-check) on lane-host: Directory not empty"
    );
}

#[test]
fn reconnect_preserves_a_running_check_on_its_execution_host() {
    let dir = crate::testing::TempDir::new("worker-register", "cross-host-check");
    let config = config(dir.path(), "127.0.0.1:0", TOKEN);
    let store = store_of(&config);
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    store
        .append_event(
            ticket,
            dispatcher::PLACED,
            &serde_json::json!({"host": "lane-host"}),
        )
        .unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let check = store.new_job(run, ticket, JobKind::Check).unwrap();
    store.set_job_host(check.id, "check-host").unwrap();
    store.set_job_handle(check.id, &check.key).unwrap();
    let listener = serving(config.into(), Arc::new(Shared::new(1)));
    // Its test job, rerun and base run have no row, and go as the check does.
    let keys = ["", "-rerun", "-base", "-test", "-test-rerun", "-test-base"]
        .map(|suffix| format!("{}{suffix}", check.key));
    let listed = keys.clone().map(|key| JobEntry {
        key,
        state: JobDirState::Running,
        tools: None,
    });
    assert!(
        listener
            .stop_list("check-host", &listed)
            .unwrap()
            .is_empty()
    );
    store
        .append_event(
            ticket,
            dispatcher::PLACED,
            &serde_json::json!({"host": "new-host"}),
        )
        .unwrap();
    assert_eq!(listener.stop_list("check-host", &listed).unwrap(), keys);
}

#[test]
fn a_placed_helpers_log_is_accepted_from_a_remote_build_host() {
    let (store, _) = crate::store::testing::as_running_activation(
        crate::store::testing::store().0,
        "coordinator",
    );
    let helper = store.new_helper("model-a").unwrap();
    store
        .place_helper(helper.id, "example/widgets", "build-host")
        .unwrap();
    let dir = crate::testing::TempDir::new("worker-log", "slot-helper");
    let config = config(dir.path(), "127.0.0.1:0", TOKEN);
    let service_host = config.service.host.clone();
    let listener = serving(config.into(), Arc::new(Shared::new(1)));
    let mut store = Some(store);
    let events = [serde_json::json!({"kind": "said", "text": "hello"})];
    assert_eq!(
        listener
            .log_append(&mut store, "build-host", &helper.key, 0, &events)
            .unwrap(),
        Some((1, false))
    );
    assert_eq!(store.as_ref().unwrap().log_next(&helper.key).unwrap(), 1);
    assert_eq!(
        listener
            .log_append(&mut store, &service_host, &helper.key, 1, &[])
            .unwrap(),
        Some((1, false))
    );
}

#[test]
fn check_log_uses_the_job_host_instead_of_the_lane_host() {
    let (store, _) = crate::store::testing::store();
    let ticket = store
        .new_ticket(&crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".into(),
            title: "t".into(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            tier: crate::types::Tier::Normal,
            blocked_by: Vec::new(),
        })
        .unwrap();
    let run = store.start_run(ticket.id, "lane-host").unwrap();
    let check = store.new_job(run, ticket.id, JobKind::Check).unwrap();
    store.set_job_host(check.id, "check-host").unwrap();
    let dir = crate::testing::TempDir::new("worker-log", "check-host");
    let listener = serving(
        config(dir.path(), "127.0.0.1:0", TOKEN).into(),
        Arc::new(Shared::new(1)),
    );
    let mut store = Some(store);
    assert_eq!(
        listener
            .log_append(&mut store, "check-host", &check.key, 0, &[])
            .unwrap(),
        Some((0, false))
    );
    assert_eq!(
        listener
            .log_append(&mut store, "lane-host", &check.key, 0, &[])
            .unwrap(),
        None
    );
}

const TOKEN: &str = "a-worker-token-of-thirty-two-byt";

/// Count configured store opens at the real registered connection boundary.
#[test]
fn worker_messages_do_not_reopen_the_store() {
    let (_dir, addr, shared, config) = issued_listener("open-count", true);
    let store = store_of(&config);
    let mut job_key = String::new();
    for n in 0..50 {
        let ticket = crate::store::testing::ticket(&store, &format!("seed {n}"), &[]).id;
        let run = store.start_run(ticket, "lane-host").unwrap();
        let job = store.new_job(run, ticket, JobKind::Build).unwrap();
        store
            .end_job_unfenced(&job.key, "done", (None, Default::default()))
            .unwrap();
        job_key = job.key;
    }
    drop(store);
    let (mut stream, mut reader, line) = link(&addr, TOKEN);
    assert!(line.contains("registered"));
    held(&shared);
    stream.write_all(beat(0).as_bytes()).unwrap();
    assert!(reply(&mut reader, "initial ack").contains("heartbeat_ack"));
    crate::store::open_counts::watch(&config.database);
    let heartbeat = Message::Heartbeat {
        seq: 42,
        running: 0,
        gauges: None,
        guards: Some(Vec::new()),
    };
    // The message's own ack precedes the barrier, so measure it separately.
    let before = crate::store::open_counts::count(&config.database);
    stream.write_all(heartbeat.line().as_bytes()).unwrap();
    assert!(reply(&mut reader, "heartbeat ack").contains("heartbeat_ack"));
    stream.write_all(beat(100).as_bytes()).unwrap();
    assert!(reply(&mut reader, "heartbeat barrier").contains("heartbeat_ack"));
    let heartbeat_first = crate::store::open_counts::count(&config.database) - before;
    eprintln!("heartbeat and barrier: {heartbeat_first} store opens");
    let mut seq = 101;
    let mut measure = |name: &str, message: &Message, expects_log: bool| {
        let before = crate::store::open_counts::count(&config.database);
        stream.write_all(message.line().as_bytes()).unwrap();
        if expects_log {
            assert!(reply(&mut reader, "log next").contains("log.next"));
        }
        stream.write_all(beat(seq).as_bytes()).unwrap();
        seq += 1;
        assert!(reply(&mut reader, "barrier ack").contains("heartbeat_ack"));
        let opens = crate::store::open_counts::count(&config.database) - before;
        eprintln!("{name}: {opens} store opens");
        opens
    };
    let log = Message::LogAppend {
        job: job_key.clone(),
        from: 0,
        events: Vec::new(),
    };
    let log_first = measure("log.append first", &log, true);
    let log_again = measure("log.append again", &log, true);
    let capacity = Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: Some(2),
        os: None,
        split: false,
    };
    let capacity_first = measure("capacity first", &capacity, false);
    let capacity_again = measure("capacity again", &capacity, false);
    let started = Message::Started {
        id: 1,
        key: job_key.clone(),
        handle: "handle".to_string(),
        tools: None,
        nonce: None,
        head: None,
    };
    let started_first = measure("started first", &started, false);
    let started_again = measure("started again", &started, false);
    let answer = Message::Reply {
        id: 2,
        ok: serde_json::Value::Null,
    };
    let reply_first = measure("reply first", &answer, false);
    let reply_again = measure("reply again", &answer, false);
    let ended: Message = serde_json::from_str(&finished(&job_key)).unwrap();
    let finished_first = measure("finished first", &ended, false);
    let finished_again = measure("finished again", &ended, false);
    assert_eq!(heartbeat_first, 0);
    assert_eq!((log_first, log_again), (0, 0));
    assert_eq!(
        (
            started_first,
            started_again,
            reply_first,
            reply_again,
            finished_first,
            finished_again
        ),
        (0, 0, 0, 0, 0, 0)
    );
    assert!(capacity_first <= 1);
    assert_eq!(
        capacity_again, 0,
        "a repeated capacity must reuse the connection's store"
    );
}

/// Issued-token checks continue to read the token on every line without
/// reopening the store; a revoke still closes the link in the other tests.
#[test]
fn issued_worker_reuses_stores_after_the_first_message() {
    let (_dir, addr, shared, config) = issued_listener("issued-open-count", true);
    issue(&config, "worker:lane-host", ISSUED, None);
    let (mut stream, mut reader, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"));
    held(&shared);
    stream.write_all(beat(0).as_bytes()).unwrap();
    assert!(reply(&mut reader, "initial ack").contains("heartbeat_ack"));
    crate::store::open_counts::watch(&config.database);
    let capacity = Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: Some(2),
        os: None,
        split: false,
    };
    for seq in 1..=2 {
        let before = crate::store::open_counts::count(&config.database);
        stream.write_all(capacity.line().as_bytes()).unwrap();
        stream.write_all(beat(seq).as_bytes()).unwrap();
        assert!(reply(&mut reader, "capacity barrier").contains("heartbeat_ack"));
        let opened = crate::store::open_counts::count(&config.database) - before;
        assert_eq!(opened, usize::from(seq == 1));
    }
}

/// A listener on `config` and `shared`, with the production timeouts.
fn serving(config: crate::config::Live, shared: Arc<Shared>) -> Listener {
    let (yard, silence) = (PathBuf::from("yard"), SILENCE);
    let register_timeout = REGISTER_TIMEOUT;
    Listener {
        config,
        yard,
        shared,
        silence,
        register_timeout,
    }
}

/// A connection to the listener at `addr` whose reads give up after the
/// shared test wait bound ([`wait::bound`]). A reply that never comes
/// still fails the test, through [`reply`].
fn connect(addr: &str) -> TcpStream {
    let stream = TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    stream
}

/// The next line yardd sends on `reader`: `what` names it in the panic
/// when it does not arrive.
fn reply(reader: &mut impl BufRead, what: &str) -> String {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => panic!("yardd closed the connection before the {what}"),
        Ok(_) => line,
        Err(error) => panic!("no {what} from yardd within {:?}: {error}", wait::bound()),
    }
}

/// A listener on a fresh loopback port whose lane-host token file holds
/// `token`, and its address.
fn listening(name: &str, token: &str) -> (PathBuf, String) {
    let (dir, addr, _) = listening_counted(name, token);
    (dir, addr)
}

/// [`listening`], and the count of unregistered places the listener holds.
fn listening_counted(name: &str, token: &str) -> (PathBuf, String, Arc<AtomicUsize>) {
    let dir = crate::testing::temp_path(&format!("listen-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config(&dir, &addr, token);
    let listener = serving(config.into(), Arc::new(Shared::new(1)));
    let open = Arc::new(AtomicUsize::new(0));
    let counting = open.clone();
    std::thread::spawn(move || listener.serve_counting(tcp, counting));
    (dir, addr, open)
}

fn config(dir: &Path, listen: &str, token: &str) -> Config {
    let file = dir.join("yardd.token");
    std::fs::write(&file, token).unwrap();
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "builds = 1\n",
            &format!("builds = 1\nworker_token = {file:?}\n"),
            1,
        )
        .replacen(
            "backup_keep = 6\n",
            &format!("backup_keep = 6\nworker_listen = \"{listen}\"\n"),
            1,
        );
    Config::parse(&text, dir).unwrap()
}

/// Send a `register` for `host` with `token` from a worker of this build
/// and return yardd's answer line.
fn register_now(addr: &str, host: &str, token: &str) -> String {
    register_as(addr, host, token, VERSION, BUILD)
}

/// Send the `register` of a worker from before t-960, at yardd's
/// version: it still sends a `protocol` and no `build`. Return yardd's
/// answer line.
fn register(addr: &str, host: &str, token: &str) -> String {
    let line = register_line(host, token, VERSION, "").replacen(
        "\"type\":\"register\",",
        "\"type\":\"register\",\"protocol\":20,",
        1,
    );
    assert!(line.contains("\"protocol\":20"), "{line}");
    send_register(addr, &line)
}

/// Send a `register` for `host` with `token` from a worker at `version`
/// and `build`, and return yardd's answer line.
fn register_as(addr: &str, host: &str, token: &str, version: &str, build: &str) -> String {
    send_register(addr, &register_line(host, token, version, build))
}

fn register_line(host: &str, token: &str, version: &str, build: &str) -> String {
    Message::Register {
        host: host.to_string(),
        token: token.to_string(),
        version: version.to_string(),
        build: build.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    }
    .line()
}

fn send_register(addr: &str, line: &str) -> String {
    let mut stream = connect(addr);
    stream.write_all(line.as_bytes()).unwrap();
    reply(&mut BufReader::new(stream), "answer to the register")
}

/// A register naming guards, made by `guards`, of `host` over a new
/// connection; its answer is read, and the stream returned to keep open.
fn register_with(addr: &str, guards: Option<Vec<String>>) -> TcpStream {
    let mut stream = connect(addr);
    let message = Message::Register {
        host: "lane-host".to_string(),
        token: TOKEN.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards,
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    };
    stream.write_all(message.line().as_bytes()).unwrap();
    let answer = reply(&mut BufReader::new(stream.try_clone().unwrap()), "answer");
    assert!(answer.contains("registered"), "{answer}");
    stream
}

/// A worker holding many finished job dirs still registers: its register
/// line passes `MAX_REGISTER`.
#[test]
fn a_register_over_the_line_limit_still_registers() {
    let (dir, addr) = listening("long-register", TOKEN);
    let message = Message::Register {
        host: "lane-host".to_string(),
        token: TOKEN.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs: (0..2000)
            .map(|n| JobEntry {
                key: format!("job-directory-key-{n:08}"),
                state: JobDirState::Ended,
                tools: None,
            })
            .collect(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    };
    let line = message.line();
    assert!(line.len() as u64 > MAX_REGISTER, "{}", line.len());
    let mut stream = connect(&addr);
    stream.write_all(line.as_bytes()).unwrap();
    let answer = reply(&mut BufReader::new(stream), "answer to the long register");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(answer.contains("registered"), "{answer}");
}

/// A register of `jobs` ended job dirs signed with `token`.
fn long_register(token: &str, jobs: usize) -> String {
    Message::Register {
        host: "lane-host".to_string(),
        token: token.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs: (0..jobs)
            .map(|n| JobEntry {
                key: format!("job-directory-key-{n:08}"),
                state: JobDirState::Ended,
                tools: None,
            })
            .collect(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    }
    .line()
}

/// A line over `MAX_REGISTER` whose head does not prove the token is
/// answered `refused`, not closed in silence, and its rest is not
/// kept.
#[test]
fn a_long_register_with_a_wrong_token_is_refused() {
    let (dir, addr) = listening("long-wrong-token", TOKEN);
    let line = long_register("not-the-worker-token-of-32-bytes", 2000);
    assert!(line.len() as u64 > MAX_REGISTER, "{}", line.len());
    let mut stream = connect(&addr);
    stream.write_all(line.as_bytes()).unwrap();
    refused_and_closed(&mut BufReader::new(stream), "refusal of the long register");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A long register whose token is proven but whose version is skewed
/// is told the version, as a short one is.
#[test]
fn a_long_register_with_a_skewed_version_is_told_why() {
    let (dir, addr) = listening("long-skew", TOKEN);
    let line = long_register(TOKEN, 2000).replacen(
        &format!("\"version\":\"{VERSION}\""),
        "\"version\":\"0.0.0-skew\"",
        1,
    );
    assert!(line.contains("0.0.0-skew"));
    assert!(line.len() as u64 > MAX_REGISTER, "{}", line.len());
    let mut stream = connect(&addr);
    stream.write_all(line.as_bytes()).unwrap();
    let answer = reply(
        &mut BufReader::new(stream),
        "refusal of the skewed register",
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(answer.contains("\"type\":\"refused\""), "{answer}");
    assert!(answer.contains("(0.0.0-skew) is not yardd's"), "{answer}");
}

/// A worker from before t-960 still sends a `protocol`: at yardd's
/// version it registers, the field ignored, its build shown as unknown.
#[test]
fn a_register_with_a_protocol_at_yardds_version_registers() {
    let (dir, addr, shared, _config) = issued_listener("old-protocol", true);
    let answer = register(&addr, "lane-host", TOKEN);
    assert!(answer.contains("registered"), "{answer}");
    wait_until("the lane host's worker noted", || {
        shared.workers.sent("lane-host").is_some()
    });
    let sent = shared.workers.sent("lane-host").unwrap();
    assert_eq!(sent.build.as_deref(), Some(UNKNOWN_BUILD));
    assert_eq!(sent.refused, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A worker at another version is refused once its token is proven,
/// with both builds and versions named, and the host shows it as not
/// connected with that reason and the worker's build (t-719, t-960).
#[test]
fn a_register_of_another_version_is_refused_naming_both_builds() {
    let (dir, addr, shared, config) = issued_listener("other-version", true);
    let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(SystemClock);
    let status = || crate::service::server::status(&config, &clock, &shared).unwrap();
    let other = "0.1.0+170a8577aaaa";
    let answer = register_as(&addr, "lane-host", TOKEN, other, "170a8577");
    let wanted = format!(
        "worker build 170a8577 ({other}) is not yardd's {BUILD} ({VERSION}): \
         upgrade the worker"
    );
    assert!(answer.contains("\"type\":\"refused\""), "{answer}");
    assert!(answer.contains(&wanted), "{answer}");
    assert!(shared.workers.get("lane-host").is_none());
    let sent = shared
        .workers
        .sent("lane-host")
        .expect("the refused worker is noted");
    assert_eq!(sent.build.as_deref(), Some("170a8577"));
    assert_eq!(sent.refused.as_deref(), Some(wanted.as_str()));
    let (value, text) = status();
    assert!(
        text.contains(&format!("; worker build 170a8577; refused: {wanted}")),
        "{text}"
    );
    assert!(!text.contains("protocol"), "{text}");
    let lane = |value: &serde_json::Value| {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|host| host["name"] == "lane-host")
            .unwrap()
            .clone()
    };
    assert_eq!(lane(&value)["connected"], serde_json::json!(false));
    assert_eq!(
        lane(&value)["worker"]["build"],
        serde_json::json!("170a8577")
    );
    assert_eq!(lane(&value)["worker"]["refused"], serde_json::json!(wanted));
    assert!(lane(&value)["worker"].get("protocol").is_none());
    // A worker of this build registers, and the refusal is gone.
    assert!(register_now(&addr, "lane-host", TOKEN).contains("registered"));
    // yardd notes the worker just after its `registered` goes out.
    wait_until("the lane host's new worker noted", || {
        shared
            .workers
            .sent("lane-host")
            .is_some_and(|sent| sent.refused.is_none())
    });
    let sent = shared.workers.sent("lane-host").unwrap();
    assert_eq!(sent.build.as_deref(), Some(BUILD));
    assert_eq!(sent.refused, None);
    let (_, text) = status();
    assert!(text.contains(&format!("; worker build {BUILD}")), "{text}");
    assert!(!text.contains("refused:"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The version is read only after the token: an old worker with a wrong
/// token is told only `refused`, and the host notes nothing of it.
#[test]
fn an_old_worker_with_a_wrong_token_is_told_only_refused() {
    let (dir, addr, shared, _config) = issued_listener("old-wrong-token", true);
    let answer = register(&addr, "lane-host", "a-wrong-token");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(answer.contains("\"type\":\"refused\""), "{answer}");
    assert!(!answer.contains("upgrade"), "{answer}");
    assert_eq!(shared.workers.sent("lane-host"), None);
}

/// A line yardd cannot read names the message type it carried, for the
/// log line that says why the connection closed; silence says silence.
#[test]
fn why_a_connection_closed_names_the_message_or_the_silence() {
    let line = "{\"type\":\"no_such_call\",\"id\":3}\n";
    let error = read_message(&mut line.as_bytes(), MAX_LINE).unwrap_err();
    let why = closed_by(&error);
    assert!(
        why.contains("a `no_such_call` message it could not read"),
        "{why}"
    );
    let error = read_message(&mut "not json\n".as_bytes(), MAX_LINE).unwrap_err();
    assert!(closed_by(&error).contains("a line that is no message"));
    let silent = std::io::Error::from(std::io::ErrorKind::WouldBlock);
    assert!(
        closed_by(&silent).contains("silent"),
        "{}",
        closed_by(&silent)
    );
}

/// A line over `MAX_REGISTER` that is no register at all is refused.
#[test]
fn a_long_line_that_is_not_a_register_is_refused() {
    let (dir, addr) = listening("long-garbage", TOKEN);
    let mut line = "x".repeat(MAX_REGISTER as usize * 2);
    line.push('\n');
    let mut stream = connect(&addr);
    stream.write_all(line.as_bytes()).unwrap();
    refused_and_closed(&mut BufReader::new(stream), "refusal of the long line");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_register_head_is_what_comes_before_its_jobs() {
    let line = long_register(TOKEN, 3);
    let cut = line.find("job-directory-key-00000001").unwrap();
    let Some(Message::Register { token, jobs, .. }) = register_head(&line.as_bytes()[..cut]) else {
        panic!("no head in {line}");
    };
    assert_eq!(token, TOKEN);
    assert!(jobs.is_empty());
    assert!(register_head(b"{\"type\":\"heartbeat\",\"jobs\":[").is_none());
    assert!(register_head(b"xxxx").is_none());
}

/// A register that lists `keys` as running jobs: the keys the answer
/// tells the worker to stop.
fn stopped_of(name: &str, keys: &[&str]) -> Vec<String> {
    let (dir, addr) = listening(name, TOKEN);
    let message = Message::Register {
        host: "lane-host".to_string(),
        token: TOKEN.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs: keys
            .iter()
            .map(|key| JobEntry {
                key: key.to_string(),
                state: JobDirState::Running,
                tools: None,
            })
            .collect(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    };
    let mut stream = connect(&addr);
    stream.write_all(message.line().as_bytes()).unwrap();
    let line = reply(&mut BufReader::new(stream), "answer to the register");
    let _ = std::fs::remove_dir_all(&dir);
    match serde_json::from_str::<Message>(&line).unwrap() {
        Message::Registered { stop, .. } => stop,
        other => panic!("{other:?}"),
    }
}

/// Send the review worker's `register`, with `scope.review`, and return
/// yardd's answer line.
fn register_review(addr: &str, token: &str) -> String {
    let mut stream = connect(addr);
    let message = Message::Register {
        host: "review".to_string(),
        token: token.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("review"),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: crate::worker::protocol::Scope { review: true },
    };
    stream.write_all(message.line().as_bytes()).unwrap();
    reply(&mut BufReader::new(stream), "answer to the register")
}

/// A `worker:review` token in the store of the listener in `dir`.
fn review_token(dir: &Path, addr: &str) -> String {
    let store = Store::open_configured(&config(dir, addr, TOKEN), Arc::new(SystemClock));
    let token = "yard_worker_review-token-for-the-listener-test";
    let new = crate::store::NewToken {
        identity: REVIEW_WORKER.to_string(),
        hash: super::super::actor::hash(token),
        scope: serde_json::json!({"review": true}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store.unwrap().issue_token(&new, "admin").unwrap();
    token.to_string()
}

/// A listener for `name` with its shared state and config. Without
/// `file`, yardd's host holds no token file for the lane host.
fn issued_listener(name: &str, file: bool) -> (PathBuf, String, Arc<Shared>, Config) {
    let dir = crate::testing::temp_path(&format!("yard-issued-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config(&dir, &addr, TOKEN);
    if !file {
        std::fs::remove_file(dir.join("yardd.token")).unwrap();
    }
    let shared = Arc::new(Shared::new(1));
    let listener = serving(config.clone().into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    (dir, addr, shared, config)
}

fn store_of(config: &Config) -> Store {
    Store::open_configured(config, Arc::new(SystemClock)).unwrap()
}

/// Issue `token` to `identity`, expiring `expires_at` ms from now.
fn issue(config: &Config, identity: &str, token: &str, expires_in: Option<i64>) -> i64 {
    let store = store_of(config);
    let now = store.now().0;
    let new = crate::store::NewToken {
        identity: identity.to_string(),
        hash: super::super::actor::hash(token),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: expires_in.map(|ms| crate::types::Timestamp(now + ms)),
    };
    store.issue_token(&new, "admin").unwrap().id
}

/// A worker link to `addr` registered for the lane host with `token`:
/// the stream, its reader and yardd's answer line.
fn link(addr: &str, token: &str) -> (TcpStream, BufReader<TcpStream>, String) {
    link_with(addr, token, Vec::new())
}

/// [`link`], with `jobs` in the worker's job directories.
fn link_with(
    addr: &str,
    token: &str,
    jobs: Vec<JobEntry>,
) -> (TcpStream, BufReader<TcpStream>, String) {
    let mut stream = connect(addr);
    let message = Message::Register {
        host: "lane-host".to_string(),
        token: token.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs,
        pinned: false,
        tools: None,
        scope: Default::default(),
    };
    stream.write_all(message.line().as_bytes()).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let line = reply(&mut reader, "answer to the register");
    (stream, reader, line)
}

fn beat(seq: u64) -> String {
    Message::Heartbeat {
        seq,
        running: 0,
        gauges: None,
        guards: None,
    }
    .line()
}

/// The link sent `refused` and then closed.
fn refused_and_closed(reader: &mut BufReader<TcpStream>, what: &str) {
    let line = reply(reader, what);
    assert!(line.contains("\"type\":\"refused\""), "{line}");
    let mut rest = String::new();
    assert_eq!(reader.read_line(&mut rest).unwrap(), 0, "{rest}");
}

/// The lane host's link, once yardd has put it in the table.
fn held(shared: &Shared) -> Arc<Connection> {
    wait_until("the lane host's link in the table", || {
        shared.workers.get("lane-host").is_some()
    });
    shared.workers.get("lane-host").unwrap()
}

/// A `finished` about `key`, as the worker sends it.
fn finished(key: &str) -> String {
    use crate::ports::job_runner::JobOutput;
    use crate::worker::protocol::Ended;
    Message::Finished {
        key: key.to_string(),
        ended: Ended {
            manifest: None,
            state: crate::ports::job_runner::JobState::Failed,
            exit: "exit 1".to_string(),
            log: "stdout".to_string(),
            tokens: None,
            usage: Default::default(),
            cut: false,
            output: JobOutput::Check {
                failed: Vec::new(),
                failed_on_base: Vec::new(),
                exit: "exit 1".to_string(),
                flaky: Vec::new(),
                running: Vec::new(),
                base_timed_out: false,
                token_lost: false,
                test_report: None,
            },
            files: Vec::new(),
        },
    }
    .line()
}

fn gone(shared: &Shared) {
    wait_until("the lane host's link to leave the table", || {
        shared.workers.get("lane-host").is_none()
    });
}

/// A server over `shared`, for `yard` commands as the caller would send them.
fn server(config: &Config, shared: &Arc<Shared>) -> crate::service::server::Server {
    let lanes = crate::service::LiveLanes {
        config: config.clone().into(),
        yard: PathBuf::from("yard"),
        workers: shared.workers.clone(),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    };
    crate::service::server::Server {
        config: config.clone().into(),
        clock: Arc::new(SystemClock),
        lanes: Arc::new(lanes),
        shared: shared.clone(),
        request_timeout: Duration::from_secs(30),
        response_timeout: Duration::from_secs(30),
    }
}

fn request(argv: &[&str]) -> crate::service::server::Request {
    let cli = <crate::cli::Cli as clap::Parser>::try_parse_from(argv).unwrap();
    crate::cli::request(&cli.command).unwrap()
}

const ISSUED: &str = "yard_worker_lane-host-issued-token-for-tests";
const DAY: i64 = 24 * 60 * 60 * 1000;

/// Identities 22: `register` takes a live `worker:<host>` token for its
/// own host and answers with its expiry. Once a row exists the file is
/// refused, and so are another identity's token, another host's, and a
/// revoked one.
#[test]
fn register_takes_the_host_s_issued_token_and_refuses_others() {
    let (_dir, addr, shared, config) = issued_listener("register", true);
    let (_s, _r, line) = link(&addr, TOKEN);
    assert!(line.contains("registered"), "{line}");
    assert!(!line.contains("token_expires_at"), "{line}");
    held(&shared);
    drop((_s, _r));
    gone(&shared);

    let id = issue(&config, "worker:lane-host", ISSUED, Some(30 * DAY));
    let line = register_now(&addr, "lane-host", TOKEN);
    assert!(
        line.contains("refused"),
        "the file, once a row exists: {line}"
    );
    let (_s, _r, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"), "{line}");
    assert!(line.contains("token_expires_at"), "{line}");
    held(&shared);
    drop((_s, _r));
    gone(&shared);

    let other = "yard_worker_other-host-token-for-the-tests";
    issue(&config, "worker:other-host", other, None);
    assert!(register_now(&addr, "lane-host", other).contains("refused"));
    let role = "yard_role_flywheel-token-for-the-worker-tests";
    issue(&config, "role:flywheel", role, None);
    assert!(register_now(&addr, "lane-host", role).contains("refused"));

    store_of(&config)
        .revoke_tokens(&crate::store::Revoke::Id(id), "admin")
        .unwrap();
    assert!(register_now(&addr, "lane-host", ISSUED).contains("refused"));
}

/// A `yardd` with no repo and no `[github]` takes a worker, and
/// `yard status` shows its host connected (setup.md section 8).
#[test]
fn a_worker_connects_to_a_yardd_with_no_repo_and_status_shows_it() {
    let dir = crate::testing::TempDir::new("worker", "no-repo");
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let mut config = config(dir.path(), &addr, TOKEN);
    config.repos.clear();
    config.github = None;
    let shared = Arc::new(Shared::new(1));
    let listener = serving(config.clone().into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    let (_stream, _reader, line) = link(&addr, TOKEN);
    assert!(line.contains("registered"), "{line}");
    held(&shared);
    let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(SystemClock);
    let (shown, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
    let host = shown["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|host| host["name"] == "lane-host")
        .unwrap();
    assert_eq!(host["connected"], true, "{host}");
    assert!(text.contains("host lane-host: connected"), "{text}");
}

/// yardd starts with no token file; with no row either, every register
/// is refused until a token is issued.
#[test]
fn with_no_file_yardd_starts_and_registers_once_a_token_is_issued() {
    let (_dir, addr, _shared, config) = issued_listener("no-file", false);
    check_tokens(&config, &store_of(&config)).unwrap();
    assert!(register_now(&addr, "lane-host", TOKEN).contains("refused"));
    assert_eq!(
        token_state(&store_of(&config), "lane-host").unwrap(),
        Some(TokenState::NotIssued)
    );
    issue(&config, "worker:lane-host", ISSUED, None);
    assert!(register_now(&addr, "lane-host", ISSUED).contains("registered"));
}

/// A link taken on the file keeps its acks until a row appears, and
/// closes at the next heartbeat after.
#[test]
fn a_link_on_the_file_closes_at_the_heartbeat_after_a_token_is_issued() {
    let (_dir, addr, shared, config) = issued_listener("file-link", true);
    let (mut stream, mut reader, line) = link(&addr, TOKEN);
    assert!(line.contains("registered"), "{line}");
    stream.write_all(beat(1).as_bytes()).unwrap();
    assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
    issue(&config, "worker:lane-host", ISSUED, None);
    stream.write_all(beat(2).as_bytes()).unwrap();
    refused_and_closed(&mut reader, "refusal after the issue");
    gone(&shared);
}

/// After a revoke no line is taken: the heartbeat gets no ack and a
/// `finished` sent before it is not recorded.
#[test]
fn after_a_revoke_no_line_from_the_worker_is_taken() {
    let (_dir, addr, shared, config) = issued_listener("revoked", true);
    let id = issue(&config, "worker:lane-host", ISSUED, None);
    let (mut stream, mut reader, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"), "{line}");
    stream.write_all(beat(1).as_bytes()).unwrap();
    assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
    let connection = held(&shared);

    store_of(&config)
        .revoke_tokens(&crate::store::Revoke::Id(id), "admin")
        .unwrap();
    let finished = finished("t-1-check-1-1");
    stream
        .write_all(format!("{finished}{}", beat(2)).as_bytes())
        .unwrap();
    refused_and_closed(&mut reader, "refusal of the finished");
    assert!(!connection.has_finished("t-1-check-1-1"));
    gone(&shared);
}

/// `yard token revoke --identity worker:<host>` closes the link before
/// it returns, with no line from the worker.
#[test]
fn a_revoke_closes_the_link_at_once() {
    let (_dir, addr, shared, config) = issued_listener("revoke-now", true);
    issue(&config, "worker:lane-host", ISSUED, None);
    let (mut stream, mut reader, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"), "{line}");
    let connection = held(&shared);
    let revoke = request(&["yard", "token", "revoke", "--identity", "worker:lane-host"]);
    let answer = server(&config, &shared).answer_from(&revoke, crate::service::actor::own_uid());
    assert!(
        matches!(answer, crate::service::server::Response::Ok(_)),
        "{answer:?}"
    );
    assert!(!connection.alive(), "closed before the revoke returned");
    refused_and_closed(&mut reader, "refusal at the revoke");
    stream.write_all(finished("t-1-check-1-1").as_bytes()).ok();
    assert!(!connection.has_finished("t-1-check-1-1"));
    gone(&shared);
}

/// A revoke that lands while a registration is past its token's first use
/// closes the link before it returns, and the worker is never registered.
#[test]
fn a_revoke_during_a_registration_closes_the_link_at_once() {
    let (_dir, addr, shared, config) = issued_listener("revoke-mid-register", true);
    issue(&config, "worker:lane-host", ISSUED, None);
    let (paused, pausing) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    *shared.workers.after_token_use.lock().unwrap() = Some(Box::new(move || {
        paused.send(()).unwrap();
        released.recv().unwrap();
    }));
    let mut stream = connect(&addr);
    let line = register_line("lane-host", ISSUED, VERSION, BUILD);
    stream.write_all(line.as_bytes()).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    pausing.recv_timeout(wait::bound()).unwrap();

    let revoke = request(&["yard", "token", "revoke", "--identity", "worker:lane-host"]);
    let answer = server(&config, &shared).answer_from(&revoke, crate::service::actor::own_uid());

    assert!(
        matches!(answer, crate::service::server::Response::Ok(_)),
        "{answer:?}"
    );
    // Read while the registration is still paused.
    refused_and_closed(&mut reader, "refusal at the revoke");
    release.send(()).unwrap();
}

/// A worker's `finished` raises the dispatcher's wake, so the next tick
/// need not wait out `tick_secs` (pipeline.md, "Tick cadence").
#[test]
fn a_finished_wakes_the_dispatcher() {
    let (_dir, addr, shared, config) = issued_listener("finished-wakes", true);
    issue(&config, "worker:lane-host", ISSUED, None);
    let (mut stream, mut reader, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"), "{line}");
    stream.write_all(beat(1).as_bytes()).unwrap();
    assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
    let connection = held(&shared);
    assert!(!shared.wake.raised(), "a heartbeat wakes nothing");

    let finished = finished("t-1-check-1-1");
    stream
        .write_all(format!("{finished}{}", beat(2)).as_bytes())
        .unwrap();
    // The heartbeat after it is answered once the finished is taken.
    assert!(reply(&mut reader, "ack").contains("heartbeat_ack"));
    assert!(connection.has_finished("t-1-check-1-1"));
    assert!(shared.wake.raised());
}

/// A `register` in a deploy orders nothing and ends no job, since a store
/// restored from before the deploy would not know of it. Once the deploy
/// is confirmed the link is closed, so that the worker registers again
/// and its jobs are taken as at any start (docs/design/worker.md, 9a).
#[test]
fn a_register_in_a_deploy_ends_and_stops_no_job_until_it_is_confirmed() {
    let (_dir, addr, shared, config) = issued_listener("deploy-register", true);
    issue(&config, "worker:lane-host", ISSUED, None);
    let store = store_of(&config);
    let id = crate::store::testing::ticket(&store, "Build the widget", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store
        .new_job(run, id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store
        .deploy_step(deploy.id, crate::store::DeployStep::Workers)
        .unwrap();
    shared.lock().awaiting.insert("lane-host".to_string());
    // The job died with its supervisor, and another is of no ticket.
    let entry = |key: &str, state| JobEntry {
        key: key.to_string(),
        state,
        tools: None,
    };
    let jobs = vec![
        entry(&job.key, JobDirState::Lost),
        entry("t-99-build-1-1", JobDirState::Running),
    ];
    let stop_of = |line: &str| match serde_json::from_str::<Message>(line).unwrap() {
        Message::Registered { stop, .. } => stop,
        other => panic!("{other:?}"),
    };
    let ended = || store.jobs(id).unwrap()[0].ended_at.is_some();

    let (_stream, mut reader, line) = link_with(&addr, ISSUED, jobs.clone());
    assert_eq!(stop_of(&line), Vec::<String>::new());
    held(&shared);
    // Nothing follows the answer: no cancel, no removal, no ask for a
    // result.
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let mut more = String::new();
    assert!(reader.read_line(&mut more).is_err(), "{more}");
    assert!(!ended());
    assert!(shared.lock().awaiting.contains("lane-host"));

    store.confirm_deploy(deploy.id).unwrap();
    shared.workers.close_deferred();
    gone(&shared);
    let (_stream, mut reader, line) = link_with(&addr, ISSUED, jobs);
    assert_eq!(stop_of(&line), ["t-99-build-1-1"]);
    // The lost job is taken up: what is left of it is stopped first.
    let mut order = String::new();
    reader.read_line(&mut order).unwrap();
    assert!(order.contains(&job.key), "{order}");
    // A link made after the deploy is not closed again.
    shared.workers.close_deferred();
    assert!(shared.workers.get("lane-host").is_some());
}

/// A connection to a socket pair: yardd's end, for [`Connection`], and the
/// worker's end, read to the end once yardd closes it.
fn pair() -> (
    Arc<Connection>,
    TcpStream,
    Arc<std::sync::atomic::AtomicBool>,
) {
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let worker = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (yardd, _) = tcp.accept().unwrap();
    let connection = Arc::new(Connection::new("lane-host", yardd));
    let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let seen = live.clone();
    connection.set_token_check(Arc::new(move || seen.load(Ordering::SeqCst)));
    (connection, worker, live)
}

/// A revoke that commits while a `finished` is being handled leaves the
/// whole effect recorded before it commits: its commit runs with the
/// connection's gate held, so the line in flight ends first, and the
/// line after it is not taken.
#[test]
fn a_revoke_waits_for_a_finished_in_flight_and_commits_after_it() {
    let (connection, _worker, live) = pair();
    let workers = Arc::new(crate::ports::job_runner::remote::Workers::default());
    assert!(workers.insert(connection.clone()));
    let key = "t-1-check-1-1";
    let message: Message = serde_json::from_str(finished(key).trim()).unwrap();
    let (started, in_flight) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let taking = {
        let connection = connection.clone();
        std::thread::spawn(move || {
            connection.gated(|| {
                started.send(()).unwrap();
                released.recv().unwrap();
                connection.receive(message);
            })
        })
    };
    in_flight.recv().unwrap();
    let revoking = {
        let (workers, connection, live) = (workers.clone(), connection.clone(), live.clone());
        std::thread::spawn(move || {
            workers.revoking(|| {
                // The commit runs under the gate, after the line.
                assert!(connection.gate_held(), "committed without the gate");
                let recorded = connection.has_finished(key);
                live.store(false, Ordering::SeqCst);
                recorded
            })
        })
    };
    release.send(()).unwrap();
    assert_eq!(taking.join().unwrap(), Some(()));
    assert!(
        revoking.join().unwrap(),
        "the revoke committed before the line was recorded"
    );
    assert!(!connection.alive(), "closed before the revoke returned");
    // A line after the revoke is not taken.
    let after: Message = serde_json::from_str(finished("t-1-check-1-2").trim()).unwrap();
    assert_eq!(connection.gated(|| connection.receive(after)), None);
    assert!(!connection.has_finished("t-1-check-1-2"));
}

/// A connection that starts its registration while a revoke is between
/// its snapshot and its commit waits for the revoke, so it checks its
/// token after the commit: it is never left out of the revoke's gates
/// with a token the commit killed.
#[test]
fn a_registration_starting_during_a_revoke_waits_for_its_commit() {
    let (connection, _worker, live) = pair();
    let workers = Arc::new(crate::ports::job_runner::remote::Workers::default());
    let (in_commit, committing) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let revoking = {
        let (workers, live) = (workers.clone(), live.clone());
        std::thread::spawn(move || {
            workers.revoking(|| {
                in_commit.send(()).unwrap();
                released.recv().unwrap();
                live.store(false, Ordering::SeqCst);
            })
        })
    };
    committing.recv().unwrap();
    let (joined, registered) = std::sync::mpsc::channel();
    let registering = {
        let (workers, connection) = (workers.clone(), connection.clone());
        std::thread::spawn(move || {
            let _pending = workers.register_pending(&connection);
            joined.send(()).unwrap();
        })
    };
    assert!(
        registered
            .recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "joined the registration while a revoke was between snapshot and commit"
    );
    release.send(()).unwrap();
    revoking.join().unwrap();
    registered.recv().unwrap();
    registering.join().unwrap();
    // It checks its token after the commit: the token is dead.
    assert_eq!(connection.gated(|| ()), None);
}

/// A revoke racing an order leaves the order written before the revoke
/// returned, or no order: whichever won, the worker reads at most one
/// order and then `refused`, and a later order is never written.
#[test]
fn a_revoke_racing_an_order_leaves_the_order_or_nothing() {
    use std::io::Read;
    for round in 0..20 {
        let (connection, mut worker, live) = pair();
        let workers = Arc::new(crate::ports::job_runner::remote::Workers::default());
        assert!(workers.insert(connection.clone()));
        let start = Arc::new(std::sync::Barrier::new(2));
        let ordering = {
            let (connection, start) = (connection.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                connection.call(|id| Message::Cancel {
                    id,
                    key: "t-1-check-1-1".to_string(),
                    kind: JobKind::Check,
                })
            })
        };
        start.wait();
        workers.revoking(|| live.store(false, Ordering::SeqCst));
        // The revoke returned: the link is closed, and an order now is
        // refused before a byte is written.
        assert!(!connection.alive(), "round {round}: still open");
        let late = connection.call(|id| Message::Cancel {
            id,
            key: "t-1-check-1-2".to_string(),
            kind: JobKind::Check,
        });
        assert!(late.is_err(), "round {round}: {late:?}");
        let first = ordering.join().unwrap();
        let mut seen = String::new();
        worker.read_to_string(&mut seen).unwrap();
        let orders = seen.matches("\"type\":\"cancel\"").count();
        assert!(orders <= 1, "round {round}: {seen}");
        assert!(!seen.contains("t-1-check-1-2"), "round {round}: {seen}");
        // An order that was not written failed its call.
        if orders == 0 {
            assert!(first.is_err(), "round {round}: {first:?}");
        }
        assert_eq!(seen.matches("refused").count(), 1, "round {round}: {seen}");
    }
}

/// An order for a host whose token expired is not sent: the call fails
/// and the link closes. The token's life ends by the store's own expiry,
/// set past, not by waiting on the clock.
#[test]
fn an_order_to_a_host_whose_token_expired_is_not_sent() {
    let (_dir, addr, shared, config) = issued_listener("expired", true);
    let id = issue(&config, "worker:lane-host", ISSUED, Some(30 * DAY));
    let (_stream, mut reader, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"), "{line}");
    let connection = held(&shared);
    store_of(&config).expire_now(id).unwrap();
    assert_eq!(
        token_state(&store_of(&config), "lane-host").unwrap(),
        Some(TokenState::Expired)
    );
    let answer = connection.call(|id| Message::Cancel {
        id,
        key: "t-1-check-1-1".to_string(),
        kind: JobKind::Check,
    });
    assert!(
        matches!(answer, Err(crate::ports::PortError::HostDown { .. })),
        "{answer:?}"
    );
    refused_and_closed(&mut reader, "refusal in place of the order");
    gone(&shared);
}

/// A call with the rotated token, before the worker registers with it,
/// revokes the old one: the link on the old one closes and a register
/// with the new one is accepted.
#[test]
fn a_call_with_the_rotated_token_closes_the_old_link() {
    let (_dir, addr, shared, config) = issued_listener("rotated", true);
    let old = issue(&config, "worker:lane-host", ISSUED, Some(30 * DAY));
    let (_stream, mut reader, line) = link(&addr, ISSUED);
    assert!(line.contains("registered"), "{line}");
    let next = "yard_worker_lane-host-rotated-token-for-tests";
    let new = crate::store::NewToken {
        identity: "worker:lane-host".to_string(),
        hash: super::super::actor::hash(next),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store_of(&config)
        .rotate_token(old, &new, "worker:lane-host")
        .unwrap()
        .unwrap();
    let mut gone_ = || false;
    let (taken, ..) = server(&config, &shared).answer_bearer(
        &request(&["yard", "status"]),
        next,
        "127.0.0.1",
        &mut gone_,
    );
    assert!(taken);
    refused_and_closed(&mut reader, "refusal after the rotated token's use");
    gone(&shared);
    assert!(register_now(&addr, "lane-host", next).contains("registered"));
}

/// `yard status` gives each worker host's token one line and a
/// `worker_token` field: not issued, under seven days left, expired, and
/// nothing with more left.
#[test]
fn status_says_how_each_worker_host_s_token_stands() {
    let (_dir, _addr, shared, config) = issued_listener("status", true);
    let clock: Arc<dyn crate::ports::clock::Clock> = Arc::new(SystemClock);
    let host = |value: &serde_json::Value| {
        value["hosts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|host| host["name"] == "lane-host")
            .unwrap()["worker_token"]
            .clone()
    };
    let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
    assert!(
        text.contains("worker token not issued: its pushes are refused"),
        "{text}"
    );
    assert_eq!(host(&value), serde_json::json!({"state": "not_issued"}));

    let id = issue(
        &config,
        "worker:lane-host",
        ISSUED,
        Some(3 * DAY + 60 * 60 * 1000),
    );
    let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
    assert!(text.contains("worker token expires in 3 days"), "{text}");
    assert_eq!(
        host(&value),
        serde_json::json!({"state": "expires_soon", "days": 3})
    );

    store_of(&config)
        .revoke_tokens(&crate::store::Revoke::Id(id), "admin")
        .unwrap();
    let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
    assert!(
        text.contains(
            "worker token expired: issue a new one with `yard token issue --identity \
             worker:lane-host` and write it to the worker's `token_file`"
        ),
        "{text}"
    );
    assert_eq!(host(&value), serde_json::json!({"state": "expired"}));

    issue(
        &config,
        "worker:lane-host",
        "yard_worker_lane-host-long-lived-token",
        Some(30 * DAY),
    );
    let (value, text) = crate::service::server::status(&config, &clock, &shared).unwrap();
    assert!(!text.contains("worker token"), "{text}");
    assert_eq!(host(&value), serde_json::Value::Null);
}

/// A replacement the worker never used (its reply was lost, or `.next`
/// was not written) does not hide the warning of the token it holds, nor
/// the expiry of that token.
#[test]
fn an_unused_replacement_does_not_hide_the_held_tokens_state() {
    let (_dir, _addr, _shared, config) = issued_listener("unused-replacement", true);
    let old = issue(
        &config,
        "worker:lane-host",
        ISSUED,
        Some(3 * DAY + 60 * 60 * 1000),
    );
    let next = crate::store::NewToken {
        identity: "worker:lane-host".to_string(),
        hash: super::super::actor::hash("yard_worker_lane-host-unused-replacement"),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: Some(crate::types::Timestamp(
            store_of(&config).now().0 + 30 * DAY,
        )),
    };
    let store = store_of(&config);
    store
        .rotate_token(old, &next, "worker:lane-host")
        .unwrap()
        .unwrap();
    assert_eq!(
        token_state(&store, "lane-host").unwrap(),
        Some(TokenState::ExpiresSoon { days: 3 })
    );
    store.expire_now(old).unwrap();
    assert_eq!(
        token_state(&store, "lane-host").unwrap(),
        Some(TokenState::Expired)
    );
}

/// Identities 6: the review worker registers with `scope.review` and a
/// `worker:review` token from the store, and only once review trust is
/// on; it connects as the host `worker:review`. A lane host's token
/// with `scope.review` is refused.
#[test]
fn the_review_worker_registers_with_its_scope_only_after_trust_on() {
    let (dir, addr) = listening("review-untrusted", TOKEN);
    let token = review_token(&dir, &addr);
    let answer = register_review(&addr, &token);
    assert!(answer.contains("trust-on"), "{answer}");
    let _ = std::fs::remove_dir_all(&dir);

    let dir = crate::testing::temp_path("listen-review");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let shared = Arc::new(Shared::new(1));
    let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock));
    store.unwrap().trust_reviews("admin").unwrap();
    let answer = register_review(&addr, TOKEN);
    assert_eq!(answer, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
    let token = review_token(&dir, &addr);
    let answer = register_review(&addr, &token);
    assert!(answer.contains("registered"), "{answer}");
    assert!(answer.contains("\"stop\":[]"), "{answer}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// worker.md section 6a: after a restart the review worker registers with
/// a review running and another pending; each holds a job slot before
/// the connection is anyone's to call through, so no review is admitted
/// beside them. An unfinished review it does not list holds none.
#[test]
fn the_review_worker_s_listed_jobs_hold_job_slots_before_it_is_connected() {
    let dir = crate::testing::temp_path("listen-review-jobs");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let shared = Arc::new(Shared::new(1));
    let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock)).unwrap();
    store.trust_reviews("admin").unwrap();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let run = store.start_run(id, "lane-host").unwrap();
    let mut keys = Vec::new();
    for kind in [JobKind::Review, JobKind::Behaviour, JobKind::Verify] {
        let job = store.new_job(run, id, kind).unwrap();
        let head = crate::types::CommitSha("c1".to_string());
        store.order_review(&job.key, &head).unwrap();
        keys.push(job.key);
    }
    let token = review_token(&dir, &addr);
    let entry = |key: &String, state| JobEntry {
        key: key.clone(),
        state,
        tools: None,
    };
    let register = Message::Register {
        host: "review".to_string(),
        token,
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("review"),
        guards: Some(Vec::new()),
        update: None,
        // The third is not listed: the worker has no such job.
        jobs: vec![
            entry(&keys[0], JobDirState::Running),
            entry(&keys[1], JobDirState::Pending),
        ],
        pinned: false,
        tools: None,
        scope: crate::worker::protocol::Scope { review: true },
    };
    let mut stream = connect(&addr);
    stream.write_all(register.line().as_bytes()).unwrap();
    let line = reply(
        &mut BufReader::new(stream.try_clone().unwrap()),
        "answer to the register",
    );
    assert!(line.contains("registered"), "{line}");
    // The connection is inserted after the slots are held.
    wait_until("the review worker to be in the table", || {
        shared.workers.get(REVIEW_WORKER).is_some()
    });
    // The version its `register` gave, which `yard settings` prints.
    let connection = shared.workers.get(REVIEW_WORKER).unwrap();
    assert_eq!(connection.version().as_deref(), Some(VERSION));
    let slots = shared.slots(REVIEW_WORKER);
    assert_eq!(slots.jobs_in_use(), 2);
    assert_eq!(slots.job_tickets(), std::collections::BTreeSet::from([id]));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Identities 6: the review worker's token is checked at every message,
/// not only at register. Revoked while the connection is live, the next
/// message is answered `refused`, never acked, and the connection leaves
/// the table, so what it sent does not reach the conductor.
#[test]
fn a_review_token_revoked_while_connected_ends_the_connection() {
    let dir = crate::testing::temp_path("listen-revoked");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let shared = Arc::new(Shared::new(1));
    let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open_configured(&config(&dir, &addr, TOKEN), Arc::new(SystemClock)).unwrap();
    store.trust_reviews("admin").unwrap();
    let token = review_token(&dir, &addr);
    let mut stream = connect(&addr);
    let register = Message::Register {
        host: "review".to_string(),
        token,
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("review"),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: crate::worker::protocol::Scope { review: true },
    };
    stream.write_all(register.line().as_bytes()).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let line = reply(&mut reader, "answer to the register");
    assert!(line.contains("registered"), "{line}");
    let beat = |seq| Message::Heartbeat {
        seq,
        running: 0,
        gauges: None,
        guards: None,
    };
    // Live: acked.
    stream.write_all(beat(1).line().as_bytes()).unwrap();
    let line = reply(&mut reader, "heartbeat_ack to the live heartbeat");
    assert!(line.contains("heartbeat_ack"), "{line}");
    assert!(shared.workers.get(REVIEW_WORKER).is_some());

    store
        .revoke_tokens(&crate::store::Revoke::Identity(REVIEW_WORKER), "admin")
        .unwrap();
    stream.write_all(beat(2).line().as_bytes()).unwrap();
    let mut line = reply(&mut reader, "refusal of the revoked token's heartbeat");
    assert!(line.contains("refused"), "{line}");
    assert!(!line.contains("heartbeat_ack"), "{line}");
    line.clear();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0, "{line}");
    wait_until("the revoked connection to leave the table", || {
        shared.workers.get(REVIEW_WORKER).is_none()
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_register_stops_a_job_of_no_ticket_but_not_a_running_activation_or_helper() {
    let stop = stopped_of(
        "activation-keep",
        &[
            "t-0-activation-1000-9",
            "t-0-helper-1000-4",
            "t-0-build-1000-1",
        ],
    );
    assert_eq!(stop, ["t-0-build-1000-1"]);
}

#[test]
fn a_worker_that_registers_closes_its_hosts_build_slots_until_its_capacity() {
    let dir = crate::testing::temp_path("listen-slots");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let shared = Arc::new(Shared::new(1));
    shared.slots("lane-host").set_cap(1);
    let listener = serving(config(&dir, &addr, TOKEN).into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    // The answer comes after the slots close, so the cap is 0 by now.
    let answer = register_now(&addr, "lane-host", TOKEN);
    assert!(answer.contains("registered"), "{answer}");
    assert_eq!(shared.slots("lane-host").cap(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_endless_first_line_is_cut_off_before_it_is_buffered() {
    let (dir, addr) = listening("endless", TOKEN);
    let mut stream = TcpStream::connect(&addr).unwrap();
    let chunk = vec![b'x'; 1 << 20];
    let written = (0..128).try_for_each(|_| stream.write_all(&chunk));
    assert!(written.is_err(), "yardd took 128 MiB with no newline");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refusal_before_the_token_is_proven_says_only_refused() {
    let (dir, addr) = listening("refusals", TOKEN);
    let known = register_now(&addr, "lane-host", "a-wrong-token");
    let unknown = register_now(&addr, "no-such-host", "a-wrong-token");
    assert_eq!(known, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
    assert_eq!(known, unknown);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_or_short_token_file_accepts_no_token() {
    let (dir, addr) = listening("empty-token", "\n");
    let answer = register_now(&addr, "lane-host", "");
    assert_eq!(answer, "{\"type\":\"refused\",\"reason\":\"refused\"}\n");
    let short = config(&dir, "127.0.0.1:1", "short\n");
    let store = store_of(&short);
    let error = check_tokens(&short, &store).unwrap_err();
    assert!(error.contains("at least 32"), "{error}");
    let long = config(&dir, "127.0.0.1:1", &format!("{TOKEN}\n"));
    assert_eq!(check_tokens(&long, &store_of(&long)), Ok(()));
    // Once the host has an issued row the file is not read for it.
    std::fs::write(dir.join("yardd.token"), "short\n").unwrap();
    issue(&short, "worker:lane-host", ISSUED, None);
    assert_eq!(check_tokens(&short, &store), Ok(()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn peers_whose_token_is_being_checked_still_count_against_the_cap() {
    let dir = crate::testing::temp_path("listen-fifo");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let mut config = config(&dir, &addr, TOKEN);
    // A token file that is a FIFO with no writer: each check blocks
    // reading it.
    let fifo = dir.join("slow.token");
    let name = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    config.hosts.get_mut("lane-host").unwrap().worker_token = Some(fifo);
    let listener = serving(config.into(), Arc::new(Shared::new(1)));
    let open = Arc::new(AtomicUsize::new(0));
    let counting = open.clone();
    std::thread::spawn(move || listener.serve_counting(tcp, counting));
    let message = Message::Register {
        host: "lane-host".to_string(),
        token: TOKEN.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("worktrees"),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: Default::default(),
    };
    let checking: Vec<TcpStream> = (0..MAX_UNREGISTERED)
        .map(|_| {
            let mut stream = TcpStream::connect(&addr).unwrap();
            stream.write_all(message.line().as_bytes()).unwrap();
            stream
        })
        .collect();
    wait_until(
        "the listener to take a place for every checked peer",
        || open.load(Ordering::SeqCst) == MAX_UNREGISTERED,
    );
    let started = Instant::now();
    let mut over = TcpStream::connect(&addr).unwrap();
    over.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut byte = [0_u8; 1];
    assert!(matches!(over.read(&mut byte), Ok(0) | Err(_)));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "a peer over the cap was admitted"
    );
    drop(checking);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_place_is_freed_only_after_its_connection_is_shut() {
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peer = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (stream, _) = tcp.accept().unwrap();
    let open = Arc::new(AtomicUsize::new(1));
    let place = Unregistered {
        open: open.clone(),
        stream: Some(stream.try_clone().unwrap()),
    };
    drop(place);
    assert_eq!(open.load(Ordering::SeqCst), 0);
    // `stream` is still held here, yet the peer sees the end.
    peer.set_read_timeout(Some(wait::bound())).unwrap();
    let mut byte = [0_u8; 1];
    assert_eq!(peer.read(&mut byte).unwrap(), 0);
    drop(stream);
}

#[test]
fn a_failed_reservation_is_tried_again_while_the_connection_lives() {
    let tries = Cell::new(0);
    let done = retry_while(
        || true,
        Duration::ZERO,
        "reserving",
        || {
            tries.set(tries.get() + 1);
            match tries.get() {
                1 => Err("a transient error"),
                _ => Ok(()),
            }
        },
    );
    assert!(done);
    assert_eq!(tries.get(), 2);
}

#[test]
fn a_reservation_stops_trying_once_the_connection_is_gone() {
    let tries = Cell::new(0);
    let alive = || tries.get() < 3;
    let done = retry_while(alive, Duration::ZERO, "reserving", || {
        tries.set(tries.get() + 1);
        Err("still failing")
    });
    assert!(!done);
    assert_eq!(tries.get(), 3);
}

/// The review worker's connection, registered and with its capacity
/// sent, as a stream to write its answers to and a reader of yardd's
/// calls.
fn review_worker(addr: &str, token: &str, shared: &Shared) -> (TcpStream, BufReader<TcpStream>) {
    let mut stream = connect(addr);
    let message = Message::Register {
        host: "review".to_string(),
        token: token.to_string(),
        version: VERSION.to_string(),
        build: BUILD.to_string(),
        clones: PathBuf::from("clones"),
        worktrees: PathBuf::from("review"),
        guards: Some(Vec::new()),
        update: None,
        jobs: Vec::new(),
        pinned: false,
        tools: None,
        scope: crate::worker::protocol::Scope { review: true },
    };
    stream.write_all(message.line().as_bytes()).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let line = reply(&mut reader, "answer to the register");
    assert!(line.contains("registered"), "{line}");
    let capacity = Message::Capacity {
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
    };
    stream.write_all(capacity.line().as_bytes()).unwrap();
    wait_until(
        "the review worker to be connected with its capacity",
        || {
            shared
                .workers
                .get(REVIEW_WORKER)
                .is_some_and(|connection| connection.capacity().is_some())
        },
    );
    (stream, reader)
}

/// yardd's next call on the review worker's connection.
fn call_of(reader: &mut BufReader<TcpStream>) -> Message {
    loop {
        match read_message(reader, MAX_LINE).unwrap() {
            Some(Message::HeartbeatAck { .. }) => continue,
            Some(message) => return message,
            None => panic!("yardd closed the review worker's connection"),
        }
    }
}

fn answer(stream: &mut TcpStream, message: &Message) {
    stream.write_all(message.line().as_bytes()).unwrap();
}

/// Identities 21: a job's receipt is written only by yardd's handler of
/// the review worker's own answer, a `started`, a `find` with a handle or
/// a `result`, when its nonce and head are the job row's; each is driven
/// through the review worker's runner as a pass drives it, and no row is
/// written by hand. No receipt, no token and no count: for a job reserved
/// and never sent, before the worker's answer, for a `started` replayed
/// from an earlier launch, for a `find` that answers for an earlier order
/// or an earlier head, and for a launch whose answer never came before
/// yardd's connection dropped, until the next connection's `find` gives
/// it. A job that ended meanwhile gets its receipt from the `result`, and
/// its `review.done` then counts.
#[test]
fn a_receipt_comes_only_from_the_review_workers_matching_answer() {
    use crate::ports::job_runner::remote::{RemoteJobRunner, no_lane_token, order_review_in};
    use crate::ports::job_runner::{JobHandle, JobOutput, JobRunner, JobSpec, JobState};
    use crate::store::{REVIEW_RECEIPT_REFUSED, Receipt};
    use crate::types::{CommitSha, Tier};
    use crate::worker::protocol::Ended;

    let dir = crate::testing::temp_path("receipts");
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let mut config = config(&dir, &addr, TOKEN);
    config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let shared = Arc::new(Shared::new(1));
    let listener = serving(config.clone().into(), shared.clone());
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    store.trust_reviews("admin").unwrap();
    let ticket = crate::store::testing::ticket(&store, "t", &[]).id;
    let repo = store.ticket(ticket).unwrap().repo;
    let run = store.start_run(ticket, "lane-host").unwrap();
    let token = review_token(&dir, &addr);
    let (mut stream, mut reader) = review_worker(&addr, &token, &shared);

    let tokens = TokenCache::default();
    let policy = crate::cli::live_ports(&config, Path::new("yard"), Some(&repo), &tokens)
        .unwrap()
        .jobs;
    let runner = RemoteJobRunner {
        workers: shared.workers.clone(),
        host: REVIEW_WORKER.to_string(),
        lane_token: no_lane_token(),
        policy,
        review: Some(repo.clone()),
        order_review: Some(order_review_in(&config)),
        send_mid_run: true,
    };
    let head = "0123456789abcdef";
    let spec = |kind: JobKind| JobSpec {
        edit: false,
        command: None,
        models: None,
        quota: Default::default(),
        head: Some(CommitSha(head.to_string())),
        builds: None,
        ticket,
        ticket_kind: crate::store::TicketKind::Task,
        kind,
        worktree: dir.join("lane"),
        brief: "Review it.".to_string(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        activation: None,
        not_harness: Vec::new(),
        token: None,
        slot: None,
        lane: Default::default(),
        token_limit: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };
    let receipt = |key: &str| -> Option<Receipt> { store.review_receipt_of(key).unwrap() };
    let granted = |key: &str| store.review_grant(&repo, Some(key)).unwrap().is_ok();
    let refusals = || {
        store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|row| row.name == REVIEW_RECEIPT_REFUSED)
            .map(|row| row.payload["key"].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };
    let found = |handle: &str, nonce: &str, at: &str| serde_json::json!({"handle": handle, "nonce": nonce, "head": at});

    // A job reserved and never sent has no receipt and gets no token.
    let reserved = store.new_job(run, ticket, JobKind::Review).unwrap();
    assert!(receipt(&reserved.key).is_none());
    assert!(!granted(&reserved.key));

    // A `started` no launch on this connection asked for: refused.
    let unknown = format!("{ticket}-review-5-5");
    let stray = Message::Started {
        id: 900,
        key: unknown.clone(),
        handle: unknown.clone(),
        tools: None,
        nonce: Some("00".to_string()),
        head: Some(head.to_string()),
    };
    answer(&mut stream, &stray);
    wait_until("the stray started to be refused", || {
        refusals().contains(&unknown)
    });
    assert!(receipt(&unknown).is_none());

    // A launch: no receipt before the answer, one from the `started`.
    let launched = store.new_job(run, ticket, JobKind::Review).unwrap();
    let nonce = std::thread::scope(|scope| {
        let start = scope.spawn(|| runner.start(&launched.key, &spec(JobKind::Review)));
        let Message::Find { id, .. } = call_of(&mut reader) else {
            panic!("no find first");
        };
        let null = serde_json::Value::Null;
        answer(&mut stream, &Message::Reply { id, ok: null });
        let Message::Launch { id, key, order, .. } = call_of(&mut reader) else {
            panic!("no launch");
        };
        let review = order.review.unwrap();
        let nonce = review.nonce.unwrap();
        assert_eq!(review.commit.0, head);
        assert!(receipt(&key).is_none(), "a receipt before the answer");
        assert!(!granted(&key), "a token before the answer");
        let started = Message::Started {
            id,
            handle: key.clone(),
            key,
            tools: None,
            nonce: Some(nonce.clone()),
            head: Some(head.to_string()),
        };
        answer(&mut stream, &started);
        start.join().unwrap().unwrap();
        nonce
    });
    let written = receipt(&launched.key).expect("the started's receipt");
    assert_eq!(
        (written.head.0.as_str(), written.answer.as_str()),
        (head, "started")
    );
    assert!(written.connection.starts_with(REVIEW_WORKER));
    assert_eq!(nonce.len(), 32);
    assert!(granted(&launched.key));
    assert!(
        store
            .review_grant("example/other", Some(&launched.key))
            .unwrap()
            .is_err()
    );

    // A `started` replayed from an earlier launch carries that launch's
    // nonce: the start returns, and nothing is granted.
    let replayed = store.new_job(run, ticket, JobKind::Verify).unwrap();
    std::thread::scope(|scope| {
        let start = scope.spawn(|| runner.start(&replayed.key, &spec(JobKind::Verify)));
        let Message::Find { id, .. } = call_of(&mut reader) else {
            panic!("no find first");
        };
        let null = serde_json::Value::Null;
        answer(&mut stream, &Message::Reply { id, ok: null });
        let Message::Launch { id, key, .. } = call_of(&mut reader) else {
            panic!("no launch");
        };
        let started = Message::Started {
            id,
            handle: key.clone(),
            key,
            tools: None,
            nonce: Some(nonce.clone()),
            head: Some(head.to_string()),
        };
        answer(&mut stream, &started);
        start.join().unwrap().unwrap();
    });
    assert!(receipt(&replayed.key).is_none());
    assert!(!granted(&replayed.key));
    assert!(refusals().contains(&replayed.key));

    // A start that returns early on `find`: a job left from an earlier
    // order, then one for an earlier head, give none; the answer for
    // this order and head gives it.
    let early = store.new_job(run, ticket, JobKind::Behaviour).unwrap();
    let ordered = store
        .order_review(&early.key, &CommitSha(head.to_string()))
        .unwrap();
    for (nonce, at, receipted) in [
        ("an-earlier-order", head, false),
        (ordered.as_str(), "fedcba9876543210", false),
        (ordered.as_str(), head, true),
    ] {
        std::thread::scope(|scope| {
            let start = scope.spawn(|| runner.start(&early.key, &spec(JobKind::Behaviour)));
            let Message::Find { id, key } = call_of(&mut reader) else {
                panic!("no find");
            };
            answer(
                &mut stream,
                &Message::Reply {
                    id,
                    ok: found(&key, nonce, at),
                },
            );
            assert_eq!(start.join().unwrap().unwrap().0, early.key);
        });
        assert_eq!(receipt(&early.key).is_some(), receipted, "{nonce} {at}");
        assert_eq!(granted(&early.key), receipted, "{nonce} {at}");
    }

    // yardd's connection drops between a launch and its answer: no
    // receipt; the next connection's `find` gives it.
    let dropped = store.new_job(run, ticket, JobKind::Review).unwrap();
    let ended = store.new_job(run, ticket, JobKind::Review).unwrap();
    for job in [&dropped, &ended] {
        std::thread::scope(|scope| {
            let start = scope.spawn(|| runner.start(&job.key, &spec(JobKind::Review)));
            let Message::Find { id, .. } = call_of(&mut reader) else {
                panic!("no find first");
            };
            let null = serde_json::Value::Null;
            answer(&mut stream, &Message::Reply { id, ok: null });
            let Message::Launch { .. } = call_of(&mut reader) else {
                panic!("no launch");
            };
            stream.shutdown(std::net::Shutdown::Both).unwrap();
            assert!(start.join().unwrap().is_err());
        });
        assert!(receipt(&job.key).is_none());
        assert!(!granted(&job.key));
        wait_until("the dropped connection to go", || {
            shared.workers.get(REVIEW_WORKER).is_none()
        });
        (stream, reader) = review_worker(&addr, &token, &shared);
    }
    let nonce_of = |key: &str| store.review_order_of(key).unwrap().unwrap().0;
    for no_handle in [
        serde_json::Value::Null,
        serde_json::json!(false),
        serde_json::json!({}),
    ] {
        // A `find` with the right nonce and head but no job (a null or a non-string handle)
        // is no positive answer: it writes no receipt.
        let kept = nonce_of(&dropped.key);
        std::thread::scope(|scope| {
            let start = scope.spawn(|| runner.start(&dropped.key, &spec(JobKind::Review)));
            let Message::Find { id, .. } = call_of(&mut reader) else {
                panic!("no find");
            };
            let no_job = serde_json::json!({"handle": no_handle, "nonce": kept, "head": head});
            answer(&mut stream, &Message::Reply { id, ok: no_job });
            let Message::Launch { .. } = call_of(&mut reader) else {
                panic!("no launch");
            };
            stream.shutdown(std::net::Shutdown::Both).unwrap();
            assert!(start.join().unwrap().is_err());
        });
        assert!(receipt(&dropped.key).is_none());
        assert!(!granted(&dropped.key));
        wait_until("the dropped connection to go", || {
            shared.workers.get(REVIEW_WORKER).is_none()
        });
        (stream, reader) = review_worker(&addr, &token, &shared);
    }
    // The launch above gave the order a new nonce.
    let kept = nonce_of(&dropped.key);
    std::thread::scope(|scope| {
        let start = scope.spawn(|| runner.start(&dropped.key, &spec(JobKind::Review)));
        let Message::Find { id, key } = call_of(&mut reader) else {
            panic!("no find");
        };
        answer(
            &mut stream,
            &Message::Reply {
                id,
                ok: found(&key, &kept, head),
            },
        );
        start.join().unwrap().unwrap();
    });
    assert_eq!(receipt(&dropped.key).unwrap().answer, "find");
    assert!(granted(&dropped.key));

    // The other ended while yardd was away: its `result` gives the
    // receipt, and its `review.done` then counts; one on another head
    // does not.
    let kept = nonce_of(&ended.key);
    std::thread::scope(|scope| {
        let handle = JobHandle(ended.key.clone());
        let wait = scope.spawn(move || runner.wait_for(&handle, wait::bound()));
        let Message::Result { id, .. } = call_of(&mut reader) else {
            panic!("no result");
        };
        let how = Ended {
            manifest: None,
            state: JobState::Succeeded,
            exit: "0".to_string(),
            log: "text".to_string(),
            tokens: None,
            usage: Default::default(),
            output: JobOutput::Review {
                findings: Vec::new(),
                blocks_main: Vec::new(),
                notes: Vec::new(),
            },
            files: Vec::new(),
            cut: false,
        };
        let mut ok = serde_json::to_value(how).unwrap();
        ok["nonce"] = kept.clone().into();
        ok["head"] = head.into();
        answer(&mut stream, &Message::Reply { id, ok });
        assert_eq!(wait.join().unwrap().unwrap(), Some(JobState::Succeeded));
    });
    assert_eq!(receipt(&ended.key).unwrap().answer, "result");
    let record = |commit: &str| {
        serde_json::json!({
            "job": ended.id.0, "review": 1, "commit": commit, "findings": [],
            "by": REVIEW_WORKER,
        })
    };
    store
        .append_event(ticket, "review.done", &record(head))
        .unwrap();
    store
        .append_event(ticket, "review.done", &record("fedcba9876543210"))
        .unwrap();
    let counted: Vec<String> = store
        .counting(store.events(ticket).unwrap())
        .unwrap()
        .into_iter()
        .filter(|row| row.name == "review.done")
        .map(|row| row.payload["commit"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(counted, [head]);
    // Once yardd records the job's end, its token goes.
    store
        .finish_job(ended.id, JobState::Succeeded, "", None)
        .unwrap();
    assert!(!granted(&ended.key));
}
