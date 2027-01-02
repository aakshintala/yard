use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::*;
use crate::config::Config;
use crate::ports::clock::fake::FakeClock;
use crate::service::holder;
use crate::store::testing::TicketEvents;
use crate::store::{NewTicket, TicketKind};
use crate::types::Tier;

struct World {
    /// Removed when the world drops, pass or fail.
    dir: crate::testing::TempDir,
    /// The console's config, for a test that calls it directly.
    config: Config,
    /// The config in force, which a test replaces as a reload does.
    live: crate::config::Live,
    addr: SocketAddr,
    store: Store,
    shared: Arc<Shared>,
    clock: Arc<FakeClock>,
    /// The lanes the console stops a ticket's jobs through.
    lanes: Arc<Stops>,
    /// The owner's session [`owner_get`] sends, made on its first use.
    reader: std::sync::OnceLock<String>,
}

/// Lanes that run no pass and record each ticket whose jobs they are asked
/// to stop.
#[derive(Default)]
struct Stops(
    std::sync::Mutex<Vec<TicketId>>,
    /// Every stop fails, before it lists any job.
    std::sync::atomic::AtomicBool,
    /// Every stop leaves the job it was sent for in `unstopped` and answers
    /// `Ok`, as the service's stop does when the runner cannot cancel one.
    std::sync::atomic::AtomicBool,
    /// The tickets whose stop ran while a Stop held their fence.
    std::sync::Mutex<Vec<TicketId>>,
    /// What every worktree holds, as the stop reads it.
    std::sync::Mutex<Option<crate::ports::git::WorktreeState>>,
    /// What a pass reports, for a test that runs one.
    std::sync::Mutex<Option<crate::conductor::Report>>,
    /// A branch read's deterministic concurrent write, for an unpark race.
    std::sync::Mutex<Option<Box<dyn Fn() + Send>>>,
);

impl Stops {
    fn stopped(&self) -> Vec<TicketId> {
        self.0.lock().unwrap().clone()
    }
}

impl Lanes for Stops {
    fn pass(
        &self,
        _: TicketId,
        _: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        match self.5.lock().unwrap().clone() {
            Some(report) => Ok(report),
            None => unreachable!("the console runs no pass"),
        }
    }

    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        unreachable!("the console reads no main")
    }

    fn stop_jobs(
        &self,
        ticket: TicketId,
        _: Option<&[String]>,
        shared: &Shared,
    ) -> Result<(), crate::service::ServiceError> {
        self.0.lock().unwrap().push(ticket);
        if shared.starts.is_stopping(ticket) {
            self.3.lock().unwrap().push(ticket);
        }
        if self.2.load(std::sync::atomic::Ordering::SeqCst) {
            shared.lock().unstopped.insert("job-key".into(), ticket);
            return Ok(());
        }
        match self.1.load(std::sync::atomic::Ordering::SeqCst) {
            true => Err(crate::service::ServiceError::UnknownHost("down".into())),
            false => Ok(()),
        }
    }

    fn activation_jobs(
        &self,
    ) -> Result<Box<dyn crate::ports::job_runner::JobRunner>, crate::ports::PortError> {
        Ok(Box::new(
            crate::ports::job_runner::fake::FakeJobRunner::new(),
        ))
    }

    fn stop_job(
        &self,
        _: TicketId,
        _: &str,
    ) -> Result<crate::cli::JobStop, crate::conductor::ConductorError> {
        Ok(crate::cli::JobStop::Stopped)
    }

    fn worktree_state(
        &self,
        _: TicketId,
    ) -> Result<Option<crate::ports::git::WorktreeState>, crate::conductor::ConductorError> {
        Ok(self.4.lock().unwrap().clone())
    }

    fn branch_head(
        &self,
        _: &str,
        _: &str,
    ) -> Result<Option<crate::types::CommitSha>, crate::conductor::ConductorError> {
        if let Some(write) = self.6.lock().unwrap().as_ref() {
            write();
            Ok(Some(crate::types::CommitSha("c1".into())))
        } else {
            Err(crate::conductor::ConductorError::Port(
                crate::ports::PortError::Failed {
                    port: "github",
                    message: "this yardd reads no remote branch".into(),
                },
            ))
        }
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!("the console adopts nothing")
    }
}

fn world(name: &str, timeout: Duration) -> World {
    world_at(name, timeout, None, None, "")
}

/// A world whose config ends with `more`, such as `[roles.<name>]` tables.
fn world_config(name: &str, more: &str) -> World {
    world_at(name, Duration::from_secs(5), None, None, more)
}

/// A world whose config has `[console] origin`.
fn world_with(name: &str, timeout: Duration, origin: Option<&str>) -> World {
    world_at(name, timeout, origin, None, "")
}

/// A world whose console is a WebAuthn relying party on `localhost`, with
/// `[console] signed_writes` on: ticket 8's tiers.
fn world_with_passkeys(name: &str) -> World {
    world_with_signed_writes(name, true)
}

/// A world whose console is a WebAuthn relying party on `localhost`, with
/// `[console] signed_writes` as given.
fn world_with_signed_writes(name: &str, signed_writes: bool) -> World {
    world_at(name, Duration::from_secs(5), None, Some(signed_writes), "")
}

fn world_at(
    name: &str,
    timeout: Duration,
    origin: Option<&str>,
    // `Some(signed_writes)` for a console that is a relying party.
    passkeys: Option<bool>,
    more: &str,
) -> World {
    let mut text =
        crate::config::testing::own_roles(&(crate::config::testing::full("yard.db") + more));
    // A host with a worker needs the address its worker connects to.
    if more.contains("worker_token") {
        text = text.replacen(
            "\n[service]\n",
            "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
            1,
        );
    }
    world_from(name, timeout, origin, passkeys, &text)
}

/// A world whose config is `text`, which names `yard.db` as its database.
fn world_from(
    name: &str,
    timeout: Duration,
    origin: Option<&str>,
    passkeys: Option<bool>,
    text: &str,
) -> World {
    let dir = crate::testing::TempDir::new("console", name);
    let mut config = Config::parse(text, &dir).unwrap();
    // A `[console] push_contact` in `text` is kept by the consoles below.
    let push_contact = config
        .console
        .as_ref()
        .and_then(|console| console.push_contact.clone());
    // An upload here takes any disk: a test machine may have little free.
    for host in config.hosts.values_mut() {
        host.disks.push(crate::gauges::DiskFloor {
            path: dir.to_path_buf(),
            min_free_gb: 0,
        });
    }
    config.console = origin.map(|origin| crate::config::Console {
        listen: "127.0.0.1:7878".parse().unwrap(),
        origin: Some(origin.to_string()),
        rp_id: None,
        session_days: 7,
        signed_writes: false,
        triage: Some("surveyor".to_string()),
        yardd_replies_to: None,
        app_reports: None,
        workflow_diff_max_lines: crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES,
        silent_minutes: crate::config::DEFAULT_SILENT_MINUTES,
        stuck_minutes: crate::config::DEFAULT_STUCK_MINUTES,
        start_command: None,
        pages: true,
        file_max_bytes: 10_000_000,
        files_max_total_bytes: 5_000_000_000,
        file_kinds: crate::store::FileKind::ALL.to_vec(),
        file_script_hosts: vec!["cdnjs.cloudflare.com".to_string()],
        time_zone: None,
        app_ids: Vec::new(),
        push_hosts: crate::config::DEFAULT_PUSH_HOSTS
            .iter()
            .map(|h| h.to_string())
            .collect(),
        push_contact: push_contact.clone(),
        apns_key_file: None,
        apns_key_id: None,
        apns_team_id: None,
        apns_topic: None,
    });
    let fake = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let clock: Arc<dyn Clock> = fake.clone();
    // The tickets here are filed on repos no config lists: each repo's role
    // takes its parks (D-1064-1).
    let mut routing = config.park_routing();
    for (repo, role) in [("example/yard", "flywheel"), ("example/fiber", "surveyor")] {
        routing
            .repo_roles
            .entry(repo.to_string())
            .or_insert_with(|| role.to_string());
    }
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(routing);
    // yardd's first configured open reads the milestone list once; do it
    // here so no command's answer is charged with that one-time write.
    store.seed_milestones(&config.milestones()).unwrap();
    let shared = Arc::new(Shared::new(1));
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    if let Some(signed_writes) = passkeys {
        config.console = Some(crate::config::Console {
            listen: addr,
            rp_id: Some("localhost".to_string()),
            origin: Some(format!("http://localhost:{}", addr.port())),
            session_days: 7,
            signed_writes,
            triage: Some("surveyor".to_string()),
            yardd_replies_to: None,
            app_reports: None,
            workflow_diff_max_lines: crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES,
            silent_minutes: crate::config::DEFAULT_SILENT_MINUTES,
            stuck_minutes: crate::config::DEFAULT_STUCK_MINUTES,
            start_command: None,
            pages: true,
            file_max_bytes: 10_000_000,
            files_max_total_bytes: 5_000_000_000,
            file_kinds: crate::store::FileKind::ALL.to_vec(),
            file_script_hosts: vec!["cdnjs.cloudflare.com".to_string()],
            time_zone: None,
            app_ids: Vec::new(),
            push_hosts: crate::config::DEFAULT_PUSH_HOSTS
                .iter()
                .map(|h| h.to_string())
                .collect(),
            push_contact,
            apns_key_file: None,
            apns_key_id: None,
            apns_team_id: None,
            apns_topic: None,
        });
    }
    let lanes = Arc::new(Stops::default());
    let live: crate::config::Live = config.clone().into();
    let console = Console {
        config: live.clone(),
        clock,
        shared: shared.clone(),
        lanes: lanes.clone(),
        timeout,
    };
    std::thread::spawn(move || console.serve(listener));
    World {
        dir,
        config,
        live,
        addr,
        store,
        shared,
        clock: fake,
        lanes,
        reader: std::sync::OnceLock::new(),
    }
}

/// Send `request`, with `Host: <addr>` after its first line unless it names
/// a host, and read the whole answer.
fn send(addr: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    let mut request = request.to_vec();
    let named = request
        .windows(6)
        .any(|w| w.eq_ignore_ascii_case(b"\nhost:"));
    if let Some(at) = request.iter().position(|&b| b == b'\n')
        && !named
    {
        let host = format!("Host: {addr}\r\n");
        request.splice(at + 1..at + 1, host.bytes());
    }
    // One write: a server that refuses early closes before a later one.
    stream.write_all(&request).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

fn get(addr: SocketAddr, path: &str) -> String {
    send(addr, format!("GET {path} HTTP/1.1\r\n\r\n").as_bytes())
}

/// A live owner's session in `world`, as its cookie's value: every read
/// under `/api/` wants a reader (t-1187). On the first passkey when one is
/// enrolled; else on a passkey stored for it, which nothing can sign with.
fn reader(world: &World) -> &str {
    world.reader.get_or_init(|| {
        use crate::service::owner::{code_hash, sha256_hex};
        let store = &world.store;
        let credential = match store.owner_credentials().unwrap().first() {
            Some(credential) => credential.id,
            None => {
                let code = code_hash("test-reader");
                store
                    .new_enrolment(&code, "reader", Timestamp(i64::MAX), "owner")
                    .unwrap();
                store
                    .finish_enrolment(&code, "test-reader", "{}", 0)
                    .unwrap()
                    .unwrap()
                    .id
            }
        };
        let session = "test-reader-session".to_string();
        store
            .new_session(
                &sha256_hex(session.as_bytes()),
                credential,
                Timestamp(i64::MAX),
            )
            .unwrap();
        session
    })
}

/// `GET path` as the owner, with [`reader`]'s session.
fn owner_get(world: &World, path: &str) -> String {
    let session = reader(world);
    send(
        world.addr,
        format!("GET {path} HTTP/1.1\r\nCookie: yard_session={session}\r\n\r\n").as_bytes(),
    )
}

fn status(answer: &str) -> &str {
    answer.split(' ').nth(1).unwrap_or("")
}

fn header<'a>(answer: &'a str, name: &str) -> Option<&'a str> {
    let head = answer.split("\r\n\r\n").next().unwrap();
    head.split("\r\n").skip(1).find_map(|line| {
        let (key, value) = line.split_once(": ")?;
        key.eq_ignore_ascii_case(name).then_some(value)
    })
}

fn body(answer: &str) -> &str {
    answer.split_once("\r\n\r\n").unwrap().1
}

#[test]
fn only_the_console_assets_are_served_with_cache_control_no_cache() {
    let world = world("files-cache", Duration::from_secs(5));
    let missing = get(world.addr, "/nope");
    assert_eq!(status(&missing), "404");
    assert_eq!(header(&missing, "cache-control"), None);
    let post = send(world.addr, b"POST / HTTP/1.1\r\n\r\n");
    assert_eq!(header(&post, "cache-control"), None, "{post}");
}

/// The app is called Yard wherever a name is shown: the tab and the home
/// screen, and no screen text calls it the console (console-cards.md, The
/// name).
#[test]
fn the_served_pages_name_the_app_yard() {
    let world = world("name", Duration::from_secs(5));
    let index = body(&get(world.addr, "/")).to_string();
    assert!(index.contains("<title>Yard</title>"), "{index}");
    let enrol = body(&get(world.addr, "/enrol")).to_string();
    assert!(
        enrol.contains("<title>Yard: register a passkey</title>"),
        "{enrol}"
    );
    for page in [&index, &enrol] {
        assert!(page.contains(r#"<meta name="apple-mobile-web-app-title" content="Yard">"#));
        assert!(!page.to_lowercase().contains("console"), "{page}");
    }
}

/// `/` is one static page: a line saying the page moved to the Yard app, and
/// links to the break-glass pages, with no script (console-api.md, The
/// page's end). The deleted page's files are gone.
#[test]
fn the_root_links_the_break_glass_pages_and_runs_no_script() {
    let world = world("home", Duration::from_secs(5));
    let home = get(world.addr, "/");
    assert_eq!(status(&home), "200");
    let home = body(&home).to_string();
    assert!(home.contains("moved to the Yard app"), "{home}");
    assert!(home.contains(r#"<a href="enrol">"#), "{home}");
    assert!(home.contains(r#"<a href="pause">"#), "{home}");
    assert!(!home.contains(r#"href="files/""#), "{home}");
    assert!(home.contains("files/&lt;id&gt;"), "{home}");
    assert!(!home.contains("<script"), "{home}");
    for gone in ["/app.js", "/app.css", "/index.html"] {
        assert_eq!(status(&owner_get(&world, gone)), "404", "{gone}");
    }
    // The links resolve.
    assert_eq!(status(&get(world.addr, "/enrol")), "200");
}

#[test]
fn the_page_and_its_files_are_served_with_their_types() {
    let world = world("files", Duration::from_secs(5));
    for (path, content_type, text) in [
        ("/", "text/html; charset=utf-8", HOME),
        ("/enrol", "text/html; charset=utf-8", ENROL),
        ("/origin.js", "text/javascript; charset=utf-8", ORIGIN_JS),
    ] {
        let answer = owner_get(&world, path);
        assert_eq!(status(&answer), "200", "{path}");
        assert_eq!(header(&answer, "content-type"), Some(content_type));
        assert_eq!(body(&answer), text);
        assert_eq!(header(&answer, "connection"), Some("close"));
        assert_eq!(header(&answer, "x-content-type-options"), Some("nosniff"));
        let csp = header(&answer, "content-security-policy").unwrap();
        assert!(csp.starts_with("default-src 'self'"), "{csp}");
        assert_eq!(header(&answer, "cache-control"), Some("no-cache"), "{path}");
    }
    let head = send(world.addr, b"HEAD / HTTP/1.1\r\n\r\n");
    assert_eq!(status(&head), "200");
    assert_eq!(
        header(&head, "content-length"),
        Some(HOME.len().to_string().as_str())
    );
    assert_eq!(body(&head), "");
    assert_eq!(status(&get(world.addr, "/fixtures/system.json")), "404");
    // The enrol page loads the notice that sends a loopback reader to the
    // origin, where its passkey works.
    assert!(ENROL.contains(r#"<script src="origin.js"></script>"#));
    assert!(ENROL.contains(r#"id="origin-notice""#));
}

/// The page's service worker, manifest, icon, typeface, vendored parser
/// and marks are gone with it (t-1129): no kept page loads them.
#[test]
fn the_pages_old_assets_are_not_served() {
    let world = world("gone-assets", Duration::from_secs(5));
    for path in [
        "/sw.js",
        "/manifest.webmanifest",
        "/icon.png",
        "/marks.json",
        "/vendor/markdown-it.min.js",
        "/fonts/AtkinsonHyperlegibleNext-Regular.woff2",
        "/fonts/AtkinsonHyperlegibleNext-Medium.woff2",
        "/fonts/AtkinsonHyperlegibleNext-SemiBold.woff2",
        "/fonts/AtkinsonHyperlegibleNext-Bold.woff2",
    ] {
        assert_eq!(status(&owner_get(&world, path)), "404", "{path}");
    }
    for page in [
        ENROL,
        ENROL_JS,
        ORIGIN_JS,
        VIEWER_JS,
        LIVE_FILE_JS,
        HOME,
        actions::PAUSE_JS,
    ] {
        for asset in [
            "sw.js",
            "manifest",
            "icon.png",
            "fonts/",
            "markdown-it",
            "marks.json",
        ] {
            assert!(!page.contains(asset), "a kept page names {asset}");
        }
    }
}

#[test]
fn every_answer_denies_framing_and_the_referrer() {
    let world = world("frames", Duration::from_secs(5));
    for path in ["/", "/enrol.js", "/api/system", "/nope"] {
        let answer = owner_get(&world, path);
        let csp = header(&answer, "content-security-policy").unwrap();
        for directive in [
            "frame-ancestors 'none'",
            "form-action 'none'",
            "base-uri 'none'",
            "object-src 'none'",
        ] {
            assert!(csp.contains(directive), "{path}: {csp}");
        }
        assert_eq!(header(&answer, "x-frame-options"), Some("DENY"), "{path}");
        assert_eq!(
            header(&answer, "referrer-policy"),
            Some("no-referrer"),
            "{path}"
        );
    }
}

/// Whether `ours` has the same field names as `fixture`, at every depth
/// where both have a value.
fn same_fields(ours: &Value, fixture: &Value, at: &str) {
    match (ours, fixture) {
        (Value::Object(ours), Value::Object(fixture)) => {
            let names =
                |map: &serde_json::Map<String, Value>| map.keys().cloned().collect::<Vec<_>>();
            assert_eq!(names(ours), names(fixture), "fields of {at}");
            for (name, value) in ours {
                same_fields(value, &fixture[name], &format!("{at}.{name}"));
            }
        }
        (Value::Array(ours), Value::Array(fixture)) => {
            if let (Some(ours), Some(fixture)) = (ours.first(), fixture.first()) {
                same_fields(ours, fixture, &format!("{at}[]"));
            }
        }
        _ => {}
    }
}

#[test]
fn api_system_reads_slots_claims_and_memory_with_the_fixtures_fields() {
    let world = world("system", Duration::from_secs(5));
    let new = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "A ticket".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let ticket = world.store.new_ticket(&new).unwrap().id;
    world
        .store
        .claim(ticket, &holder("lane-host"), Duration::from_secs(60))
        .unwrap();
    world.shared.slots("lane-host").reserve("build-1", None);
    world
        .store
        .condition_set(
            "main:example/widgets",
            &[ticket],
            Some("Failed: test (run 7)."),
        )
        .unwrap();
    {
        let mut state = world.shared.lock();
        state.paused = true;
        state.paused_by = Some("owner".to_string());
        state.red.insert("example/widgets".to_string());
    }
    let backups = world.dir.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    for name in ["yard-500.db", "yard-900.db", "other.db"] {
        std::fs::write(backups.join(name), "").unwrap();
    }

    let answer = owner_get(&world, "/api/system");
    assert_eq!(status(&answer), "200");
    assert_eq!(header(&answer, "content-type"), Some("application/json"));
    assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    let fixture: Value =
        serde_json::from_str(include_str!("../../../console/fixtures/system.json")).unwrap();
    same_fields(&value, &fixture, "system");

    let host = &value["hosts"][0];
    assert_eq!(host["name"], "lane-host");
    assert_eq!(
        (
            &host["lanes"],
            &host["lanes_busy"],
            &host["builds"],
            &host["builds_busy"]
        ),
        (&json!(2), &json!(1), &json!(1), &json!(1))
    );
    assert_eq!(
        value["launching"],
        json!({"on": false, "paused_by": "owner", "reason": null, "since": null})
    );
    assert_eq!(
        value["mains"],
        json!([{"repo": "widgets", "state": "red", "note": "main is red, so merges are held"}])
    );
    let conditions = value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "main:example/widgets");
    assert_eq!(conditions[0]["role"], "flywheel");
    assert_eq!(conditions[0]["tickets"], json!([ticket.to_string()]));
    assert_eq!(conditions[0]["detail"], "Failed: test (run 7).");
    assert_eq!(value["quota"], json!([]));
    assert_eq!(value["backup"]["last_at"], 900);
    assert_eq!(value["backup"]["nightly_at"], Value::Null);
}

/// `recorded_answers` lists the owner answers recorded in session in the
/// last 30 days by when they were recorded, newest first, retracted ones
/// marked, and each says whether it holds; one recorded 31 days ago that
/// still holds, and so replaces an answer the owner said before it, is
/// listed too.
/// Order O7: `mains[].note` names a red release run, alone and with a red
/// main.
#[test]
fn access_only_main_is_absent_even_with_retained_red_state() {
    let world = world("system-access-only", Duration::from_secs(5));
    world
        .shared
        .lock()
        .red
        .insert("example/widgets".to_string());
    let mut config = world.config.clone();
    config.repos.get_mut("example/widgets").unwrap().access_only = true;
    world.live.replace(config, toml::Table::new());
    let answer = owner_get(&world, "/api/system");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["mains"], json!([]));
}

#[test]
fn api_system_mains_note_names_the_release_hold() {
    let world = world("system-release", Duration::from_secs(5));
    let note = || {
        let answer = owner_get(&world, "/api/system");
        let value: Value = serde_json::from_str(body(&answer)).unwrap();
        value["mains"].clone()
    };
    let red = crate::service::hold::Release::Red(crate::service::hold::RedRun {
        run: 7,
        url: String::new(),
        failed: Vec::new(),
        since: Timestamp(1),
    });
    world
        .shared
        .lock()
        .release
        .insert("example/widgets".to_string(), red);
    assert_eq!(
        note(),
        json!([{"repo": "widgets", "state": "green", "note": "the release run is red, so merges are held"}])
    );
    world
        .shared
        .lock()
        .red
        .insert("example/widgets".to_string());
    assert_eq!(
        note(),
        json!([{"repo": "widgets", "state": "red", "note": "main is red and the release run is red, so merges are held"}])
    );
}

#[test]
fn api_system_lists_the_answers_recorded_in_the_last_30_days() {
    let world = world("system-answers", Duration::from_secs(5));
    let day = 86_400_000;
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let record = |at: i64, text: &str, said_at: i64| {
        world.clock.step(Timestamp(at * day));
        world
            .store
            .record_owner_said(&crate::store::OwnerSaid {
                ticket: Some(id),
                topic: None,
                text,
                recorded_by: "surveyor",
                said_at: Timestamp(said_at * day),
            })
            .unwrap()
    };
    let old = record(100, "Too old.", 100);
    let live = record(102, "Ship it.", 60);
    let gone = record(130, "Not that.", 130);
    world.store.retract_decision(&gone.name(), "owner").unwrap();
    world.clock.step(Timestamp(131 * day));

    let answer = owner_get(&world, "/api/system");
    assert_eq!(status(&answer), "200");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(
        value["recorded_answers"],
        json!([
            {
                "decision": gone.name(),
                "text": "Not that.",
                "role": "surveyor",
                "said_at": 130 * day,
                "recorded_at": 130 * day,
                "topic": null,
                "retracted": true,
                "holds": false,
                "asked": null,
                "covers": null,
                "life": "once",
                "until": null,
                "ends_when": null,
                "keep_list": null,
                "state": "retracted",
                "for": [],
            },
            {
                "decision": live.name(),
                "text": "Ship it.",
                "role": "surveyor",
                "said_at": 60 * day,
                "recorded_at": 102 * day,
                "topic": null,
                "retracted": false,
                // "Too old." was recorded before the window but said later,
                // on the same ticket, so it holds over this one.
                "holds": false,
                "asked": null,
                "covers": null,
                "life": "once",
                "until": null,
                "ends_when": null,
                "keep_list": null,
                "state": "replaced",
                "for": [],
            },
            {
                "decision": old.name(),
                "text": "Too old.",
                "role": "surveyor",
                "said_at": 100 * day,
                "recorded_at": 100 * day,
                "topic": null,
                "retracted": false,
                "holds": true,
                "asked": null,
                "covers": null,
                "life": "once",
                "until": null,
                "ends_when": null,
                "keep_list": null,
                "state": "holds",
                "for": [],
            },
        ])
    );
}

/// A record that holds or is `pending` is listed whatever its age; one in
/// any other state only for 30 days. A `standing` record 90 days old is
/// listed with its life and terms, and a `used` one 31 days old is not.
#[test]
fn api_system_lists_what_holds_whatever_its_age_and_the_rest_for_30_days() {
    use crate::store::{KeepItem, Life, Terms};
    let world = world("system-answers-life", Duration::from_secs(5));
    let day = 86_400_000;
    let rule = crate::store::testing::ticket(&world.store, "rule", &[]).id;
    let once = crate::store::testing::ticket(&world.store, "once", &[]).id;
    let wait = crate::store::testing::ticket(&world.store, "wait", &[]).id;
    let record = |at: i64, ticket, text: &str, terms: &Terms<'_>| {
        world.clock.step(Timestamp(at * day));
        world
            .store
            .record_owner_said_with(
                &crate::store::OwnerSaid {
                    ticket: Some(ticket),
                    topic: None,
                    text,
                    recorded_by: "surveyor",
                    said_at: Timestamp(at * day),
                },
                terms,
            )
            .unwrap()
    };
    let standing = record(
        10,
        rule,
        "From now on, merge docs on green.",
        &Terms {
            asked: Some("May docs merge on green?"),
            covers: Some("merging docs-only tickets on green"),
            life: Life::Standing,
            ends_when: Some("the docs move to their own repo"),
            for_roles: vec!["coordinator".into()],
            ..Terms::default()
        },
    );
    let used = record(
        69,
        once,
        "Yes, rerun it.",
        &Terms {
            asked: Some("May I rerun the check?"),
            covers: Some("one rerun of the check"),
            ..Terms::default()
        },
    );
    world
        .store
        .use_decision(&used.name(), "surveyor", "reran it")
        .unwrap();
    world.clock.step(Timestamp(99 * day));
    let pending = record(
        99,
        wait,
        "Yes, rotate the key.",
        &Terms {
            asked: Some("May I rotate the deploy key?"),
            covers: Some("rotating the deploy key"),
            keep_list: Some(KeepItem::Credentials),
            for_roles: vec!["coordinator".into()],
            ..Terms::default()
        },
    );
    world.clock.step(Timestamp(100 * day));

    let answer = owner_get(&world, "/api/system");
    assert_eq!(status(&answer), "200");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(
        value["recorded_answers"],
        json!([
            {
                "decision": pending.name(),
                "text": "Yes, rotate the key.",
                "role": "surveyor",
                "said_at": 99 * day,
                "recorded_at": 99 * day,
                "topic": null,
                "retracted": false,
                "holds": false,
                "asked": "May I rotate the deploy key?",
                "covers": "rotating the deploy key",
                "life": "once",
                "until": null,
                "ends_when": null,
                "keep_list": "credentials",
                "state": "pending",
                "for": ["coordinator"],
            },
            {
                "decision": standing.name(),
                "text": "From now on, merge docs on green.",
                "role": "surveyor",
                "said_at": 10 * day,
                "recorded_at": 10 * day,
                "topic": null,
                "retracted": false,
                "holds": true,
                "asked": "May docs merge on green?",
                "covers": "merging docs-only tickets on green",
                "life": "standing",
                "until": null,
                "ends_when": "the docs move to their own repo",
                "keep_list": null,
                "state": "holds",
                "for": ["coordinator"],
            },
        ])
    );

    // One day younger, the used record is listed, with its state.
    world.clock.step(Timestamp(98 * day));
    let answer = owner_get(&world, "/api/system");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    let states: Vec<(&str, &str)> = value["recorded_answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["text"].as_str().unwrap(),
                row["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            ("Yes, rotate the key.", "pending"),
            ("Yes, rerun it.", "used"),
            ("From now on, merge docs on green.", "holds"),
        ]
    );
}

/// A `pending` record counts in what needs the owner: `GET /api/nav`'s
/// `needs_you` and `pending_answers` hold it until it is confirmed.
#[test]
fn a_pending_record_counts_in_what_needs_the_owner() {
    use crate::store::{KeepItem, Terms};
    let world = world("nav-pending-answer", Duration::from_secs(5));
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let needs = || {
        let answer = owner_get(&world, "/api/nav");
        let value: Value = serde_json::from_str(body(&answer)).unwrap();
        (value["needs_you"].clone(), value["pending_answers"].clone())
    };
    let before = needs();
    assert_eq!(before.1, 0);
    let decision = world
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Yes, rotate it.",
                recorded_by: "surveyor",
                said_at: world.clock.now(),
            },
            &Terms {
                asked: Some("May I rotate the key?"),
                covers: Some("rotating the deploy key"),
                keep_list: Some(KeepItem::Credentials),
                for_roles: vec!["coordinator".into()],
                ..Terms::default()
            },
        )
        .unwrap();
    assert_eq!(needs(), (json!(before.0.as_u64().unwrap() + 1), json!(1)));
    let read = |path: &str| -> Value {
        let answer = owner_get(&world, path);
        serde_json::from_str(body(&answer)).unwrap()
    };
    // Needs you carries what its confirm card draws: the row System gives.
    let cards = read("/api/needs-you")["recorded_answers"].clone();
    assert_eq!(cards, read("/api/system")["recorded_answers"]);
    assert_eq!(cards[0]["decision"], decision.name());
    assert_eq!(cards[0]["asked"], "May I rotate the key?");
    assert_eq!(cards[0]["covers"], "rotating the deploy key");
    assert_eq!(cards[0]["keep_list"], "credentials");
    assert_eq!(cards[0]["state"], "pending");
    world
        .store
        .confirm_decision(&decision.name(), "owner")
        .unwrap();
    assert_eq!(needs(), before);
    assert_eq!(read("/api/needs-you")["recorded_answers"], json!([]));
}

/// More than 200 recent answers: the response holds every one, newest
/// first, so a pending record is never left without its buttons.
#[test]
fn api_system_lists_every_recorded_answer_however_many() {
    let world = world("system-answers-max", Duration::from_secs(5));
    let day = 86_400_000;
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    for n in 0..205 {
        let at = Timestamp(100 * day + n * 1_000);
        world.clock.step(at);
        world
            .store
            .record_owner_said(&crate::store::OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: &n.to_string(),
                recorded_by: "surveyor",
                said_at: at,
            })
            .unwrap();
    }
    world.clock.step(Timestamp(101 * day));

    let answer = owner_get(&world, "/api/system");
    assert_eq!(status(&answer), "200");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    let texts: Vec<String> = value["recorded_answers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["text"].as_str().unwrap().to_string())
        .collect();
    let newest: Vec<String> = (0..205).rev().map(|n| n.to_string()).collect();
    assert_eq!(texts, newest);
}

/// An answer on a topic with no ticket is listed with its topic id and the
/// `D-P<topic>-<n>` name the retract endpoint takes.
#[test]
fn api_system_lists_a_topic_only_answer_by_its_topic_and_name() {
    let world = world("system-answers-topic", Duration::from_secs(5));
    let question = r#"{"topic": "t", "keep_list": false, "title": "May I?", "context": [], "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}], "recommendation": "A."}"#;
    let topic = world
        .store
        .new_post(&crate::store::NewPost {
            sender: "surveyor".into(),
            addressee: Some("owner".into()),
            kind: crate::store::PostKind::Question,
            ticket: None,
            reply_to: None,
            body: question.into(),
        })
        .unwrap()
        .id;
    let said_at = world.clock.now();
    let decision = world
        .store
        .record_owner_said(&crate::store::OwnerSaid {
            ticket: None,
            topic: Some(topic),
            text: "Yes.",
            recorded_by: "surveyor",
            said_at,
        })
        .unwrap();
    assert_eq!(decision.name(), format!("D-P{topic}-1"));

    let answer = owner_get(&world, "/api/system");
    assert_eq!(status(&answer), "200");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(
        value["recorded_answers"],
        json!([{
            "decision": format!("D-P{topic}-1"),
            "text": "Yes.",
            "role": "surveyor",
            "said_at": said_at.0,
            "recorded_at": said_at.0,
            "topic": topic,
            "retracted": false,
            "holds": true,
            "asked": null,
            "covers": null,
            "life": "once",
            "until": null,
            "ends_when": null,
            "keep_list": null,
            "state": "holds",
            "for": [],
        }])
    );
}

/// `lanes_busy` is the lane cap's count: a parked hold and an unparked one
/// not yet run take no lane, and `lanes_held_parked` counts them.
#[test]
fn api_system_counts_lanes_as_the_cap_does() {
    let world = world("system-lanes", Duration::from_secs(5));
    let host = holder(&world.config.service.host);
    let mut tickets = Vec::new();
    for n in 0..6 {
        let new = NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: format!("Ticket {n}"),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        let id = world.store.new_ticket(&new).unwrap().id;
        world
            .store
            .claim(id, &host, Duration::from_secs(60))
            .unwrap();
        tickets.push(id);
    }
    world.shared.lock().running.extend(&tickets[..4]);
    let park = json!({"reason": "questions", "step": "build"});
    world
        .store
        .append_event(tickets[4], "parked", &park)
        .unwrap();
    world
        .store
        .append_event(tickets[5], "parked", &park)
        .unwrap();
    world
        .store
        .append_event(
            tickets[5],
            crate::dispatcher::UNPARKED,
            &json!({ "by": "yard unpark" }),
        )
        .unwrap();

    let answer = owner_get(&world, "/api/system");
    assert_eq!(status(&answer), "200");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    let host = &value["hosts"][0];
    assert_eq!(
        (&host["lanes_busy"], &host["lanes_held_parked"]),
        (&json!(4), &json!(2)),
        "{value}"
    );
}

#[test]
fn bad_requests_get_their_status() {
    let world = world("bad", Duration::from_secs(5));
    let answer = get(world.addr, "/nothing");
    assert_eq!(status(&answer), "404");
    let api = owner_get(&world, "/api/nothing");
    assert_eq!(status(&api), "404");
    assert_eq!(header(&api, "cache-control"), Some("no-store"));
    assert_eq!(header(&api, "x-content-type-options"), Some("nosniff"));

    assert_eq!(status(&get(world.addr, "/../yard.db")), "400");
    assert_eq!(status(&owner_get(&world, "/api/..%2f")), "400");

    let post = send(
        world.addr,
        format!(
            "POST /api/system HTTP/1.1\r\nOrigin: http://{}\r\nContent-Length: 2\r\n\r\n{{}}",
            world.addr
        )
        .as_bytes(),
    );
    // A write under /api/ is refused before its route is looked at.
    assert_eq!(status(&post), "401");
    let delete = send(
        world.addr,
        format!("DELETE / HTTP/1.1\r\nOrigin: http://{}\r\n\r\n", world.addr).as_bytes(),
    );
    assert_eq!(status(&delete), "405");
    assert_eq!(header(&delete, "allow"), Some("GET, HEAD"));

    // 8200 bytes and no end of the head: over 8 KiB.
    let mut long = b"GET / HTTP/1.1\r\nX-Long: ".to_vec();
    long.resize(8200, b'a');
    assert_eq!(status(&send(world.addr, &long)), "431");

    let big = format!(
        "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY + 1
    );
    assert_eq!(status(&send(world.addr, big.as_bytes())), "413");
    let fits = format!(
        "GET / HTTP/1.1\r\nContent-Length: 10\r\n\r\n{}",
        "x".repeat(10)
    );
    assert_eq!(status(&send(world.addr, fits.as_bytes())), "200");

    assert_eq!(status(&send(world.addr, b"nonsense\r\n\r\n")), "400");
}

#[test]
fn a_silent_client_is_dropped_after_the_timeout_and_holds_nobody_up() {
    let world = world("silent", Duration::from_millis(300));
    let mut silent = TcpStream::connect(world.addr).unwrap();
    let started = Instant::now();
    assert_eq!(status(&owner_get(&world, "/api/system")), "200");
    let mut rest = Vec::new();
    silent.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty());
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(250), "{waited:?}");
    assert!(waited < Duration::from_secs(5), "{waited:?}");
    let _ = silent.shutdown(Shutdown::Both);
}

#[test]
fn connections_over_the_cap_are_closed_unanswered() {
    let world = world("cap", Duration::from_secs(5));
    let held: Vec<TcpStream> = (0..MAX_CONNECTIONS)
        .map(|_| TcpStream::connect(world.addr).unwrap())
        .collect();
    // The accept loop takes connections in order, so it has counted every
    // held one by the time it reaches this one. Capped, it is closed at
    // once; uncapped, it stays open until the server's 5 s timeout and
    // this read times out first.
    let mut over = TcpStream::connect(world.addr).unwrap();
    over.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut rest = Vec::new();
    over.read_to_end(&mut rest)
        .expect("the connection over the cap is closed, not held open");
    assert!(rest.is_empty());
    drop(held);
    // The held connections end as dropped; their slots free. Poll until a
    // request is answered.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut stream = TcpStream::connect(world.addr).unwrap();
        stream
            .write_all(format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", world.addr).as_bytes())
            .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        if status(&answer) == "200" {
            break;
        }
        assert!(Instant::now() < deadline, "slots never freed: {answer:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_refusal_before_the_path_is_known_is_not_cached_and_keeps_head_bodiless() {
    let world = world("refusals", Duration::from_secs(5));
    let big = format!(
        "GET /api/system HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        MAX_BODY + 1
    );
    let too_big = send(world.addr, big.as_bytes());
    assert_eq!(status(&too_big), "413");
    assert_eq!(header(&too_big, "cache-control"), Some("no-store"));

    let mut long = b"HEAD /api/system HTTP/1.1\r\nX-Long: ".to_vec();
    long.resize(8200, b'a');
    let head = send(world.addr, &long);
    assert_eq!(status(&head), "431");
    assert_eq!(header(&head, "cache-control"), Some("no-store"));
    assert!(header(&head, "content-length").unwrap() != "0");
    assert_eq!(body(&head), "");

    let mut long_get = b"GET /api/system HTTP/1.1\r\nX-Long: ".to_vec();
    long_get.resize(8200, b'a');
    assert!(!body(&send(world.addr, &long_get)).is_empty());
}

#[test]
fn a_request_that_names_another_host_reads_nothing() {
    let world = world_with(
        "host",
        Duration::from_secs(5),
        Some("https://Box.example.ts.net"),
    );
    let port = world.addr.port();
    for host in [
        "attacker.example",
        "attacker.example:7878",
        "127.0.0.2",
        "box.example.ts.net.evil",
    ] {
        let request = format!("GET /api/system HTTP/1.1\r\nHost: {host}\r\n\r\n");
        let answer = send(world.addr, request.as_bytes());
        assert_eq!(status(&answer), "421", "{host}");
        assert_eq!(header(&answer, "cache-control"), Some("no-store"));
        assert!(!body(&answer).contains("hosts"), "{host}");
    }
    // HTTP/1.1 needs `Host`; without one, or with two, nothing is read.
    let mut bare = TcpStream::connect(world.addr).unwrap();
    bare.write_all(b"GET /api/system HTTP/1.1\r\n\r\n").unwrap();
    let mut answer = String::new();
    bare.read_to_string(&mut answer).unwrap();
    assert_eq!(status(&answer), "421");
    let two = format!(
        "GET /api/system HTTP/1.1\r\nHost: {}\r\nHost: attacker.example\r\n\r\n",
        world.addr
    );
    assert_eq!(status(&send(world.addr, two.as_bytes())), "400");

    for host in [
        world.addr.to_string(),
        format!("localhost:{port}"),
        format!("LocalHost:{port}"),
        "box.example.ts.net".to_string(),
    ] {
        let request = format!(
            "GET /api/system HTTP/1.1\r\nHost: {host}\r\nCookie: yard_session={}\r\n\r\n",
            reader(&world)
        );
        assert_eq!(
            status(&send(world.addr, request.as_bytes())),
            "200",
            "{host}"
        );
    }
}

#[test]
fn a_configured_origin_matches_what_a_browser_sends_for_its_default_port() {
    let world = world_with(
        "default-port",
        Duration::from_secs(5),
        Some("https://box.example.ts.net:443"),
    );
    let request = b"POST /api/system HTTP/1.1\r\nHost: box.example.ts.net\r\n\
        Origin: https://box.example.ts.net\r\nContent-Length: 2\r\n\r\n{}";
    // Past the origin check, to the passkey guard.
    assert_eq!(status(&send(world.addr, request)), "401");
}

#[test]
fn a_write_needs_the_consoles_own_origin() {
    let world = world_with(
        "origin",
        Duration::from_secs(5),
        Some("https://box.example.ts.net"),
    );
    let post = |origin: Option<&str>| {
        let origin = origin.map_or(String::new(), |origin| format!("Origin: {origin}\r\n"));
        let request = format!("POST /api/system HTTP/1.1\r\n{origin}Content-Length: 2\r\n\r\n{{}}");
        status(&send(world.addr, request.as_bytes())).to_string()
    };
    for origin in [
        None,
        Some("null"),
        Some("http://attacker.example"),
        Some("https://box.example.ts.net.evil"),
        Some("http://box.example.ts.net"),
    ] {
        assert_eq!(post(origin), "403", "{origin:?}");
    }
    // A known origin gets past the check to the passkey guard.
    let port = world.addr.port();
    for origin in [
        format!("http://{}", world.addr),
        format!("http://localhost:{port}"),
        "https://box.example.ts.net".to_string(),
    ] {
        assert_eq!(post(Some(&origin)), "401", "{origin}");
    }
    // A read needs no `Origin`.
    assert_eq!(status(&owner_get(&world, "/api/system")), "200");
}

#[test]
fn a_client_that_sends_slowly_is_dropped_at_its_deadline() {
    let world = world("slow", Duration::from_secs(1));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let slow: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| {
            let mut stream = TcpStream::connect(world.addr).unwrap();
            let stop = stop.clone();
            std::thread::spawn(move || {
                // One byte of a head that never ends, every thirtieth of a
                // timeout: a per-read timeout fires only if this thread
                // stalls for the whole second.
                while !stop.load(Ordering::SeqCst) && stream.write_all(b"x").is_ok() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
        })
        .collect();
    // Every slot is held once a probe is closed unanswered; one under the
    // cap is held open instead, and its read times out. The accept loop
    // takes connections in order, so every slow client was counted before
    // any probe, and a probe never takes a slow client's slot.
    let full = Instant::now();
    loop {
        let mut probe = TcpStream::connect(world.addr).unwrap();
        probe
            .set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        if probe.read(&mut [0u8; 1]).is_ok_and(|read| read == 0) {
            break;
        }
        assert!(
            full.elapsed() < Duration::from_secs(1),
            "the slow clients never held every slot"
        );
    }
    let started = Instant::now();
    let answered = loop {
        let mut stream = TcpStream::connect(world.addr).unwrap();
        let request = format!("GET / HTTP/1.1\r\nHost: {}\r\n\r\n", world.addr);
        let _ = stream.write_all(request.as_bytes());
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        if status(&answer) == "200" {
            break true;
        }
        if started.elapsed() > Duration::from_secs(10) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    stop.store(true, Ordering::SeqCst);
    for thread in slow {
        thread.join().unwrap();
    }
    assert!(
        answered,
        "{MAX_CONNECTIONS} slow clients held every slot past 10 s"
    );
}

mod activity;
mod app_reports;
mod backup_push;
mod between;
mod close;
mod command;
mod comments;
mod cost;
mod deploy;
mod direct_threads;
mod dismiss;
mod drops;
mod every_role;
mod fiber_end;
mod files;
mod fuel;
mod group_members;
mod headlines;
mod heavy;
mod hidden;
mod inbox;
mod live_files;
mod live_pages;
mod model_picks;
mod nav_state;
mod outside;
mod overlap;
mod owner_availability;
mod parks;
mod passkey;
mod pause;
mod phases;
mod pictures;
mod places;
mod post_edits;
mod post_page;
mod push;
mod questions_inside;
mod readers;
mod refs;
mod reports;
mod role_hosts;
mod role_machines;
mod role_sheet;
mod roles;
mod rounds;
mod search;
mod seen;
mod serves_none;
mod sessions;
mod settings;
mod shelf;
mod skills;
mod system;
mod threads;
mod ticket_edit;
mod ticket_tabs;
mod ticket_title;
mod tickets;
mod topics;
mod typed_answer;
mod unread_marks;
mod works;
mod writes;

/// The system table's caps are the ones the dispatcher enforces: a worker's
/// ceiling lowers them, and a worker that has sent no `capacity` has none.
#[test]
fn api_system_applies_the_workers_ceiling_to_the_caps() {
    use crate::ports::job_runner::remote::Connection;
    use crate::worker::protocol::Message;
    let world = world("system-ceiling", Duration::from_secs(5));
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("lane-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let caps = || {
        let value: Value = serde_json::from_str(body(&owner_get(&world, "/api/system"))).unwrap();
        let host = &value["hosts"][0];
        (host["lanes"].clone(), host["builds"].clone())
    };
    assert_eq!(caps(), (json!(0), json!(0)));
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: Some(0),
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert_eq!(caps(), (json!(1), json!(0)));
}

#[test]
fn the_app_site_association_lists_app_ids_and_is_404_while_unset() {
    let world = world_with(
        "aasa",
        Duration::from_secs(5),
        Some("https://box.example.ts.net"),
    );
    let path = "/.well-known/apple-app-site-association";
    assert_eq!(status(&owner_get(&world, path)), "404");

    let mut config = world.config.clone();
    let apps = [
        "ABCDE12345.com.example.yard",
        "ABCDE12345.com.example.other",
    ];
    config.console.as_mut().unwrap().app_ids = apps.map(str::to_string).to_vec();
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || console.serve(listener));
    let answer = get(addr, path);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(header(&answer, "content-type"), Some("application/json"));
    let file: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(file, json!({ "webcredentials": { "apps": apps } }));
}

#[test]
fn the_app_site_association_is_read_on_the_bare_rp_id_host() {
    // The owner forwards the file from port 443 of the `rp_id` host to an
    // origin on another port, so it arrives with the bare host.
    let world = world_with(
        "aasa-host",
        Duration::from_secs(5),
        Some("https://box.example.ts.net:8443"),
    );
    let mut config = world.config.clone();
    let console_config = config.console.as_mut().unwrap();
    console_config.rp_id = Some("Box.example.ts.net".to_string());
    console_config.app_ids = vec!["ABCDE12345.com.example.yard".to_string()];
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || console.serve(listener));
    let path = "/.well-known/apple-app-site-association";
    for host in [
        "box.example.ts.net",
        "Box.Example.ts.net",
        "box.example.ts.net:443",
        "box.example.ts.net:8443",
    ] {
        let answer = send(
            addr,
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
        );
        assert_eq!(status(&answer), "200", "{host}: {answer}");
        let file: Value = serde_json::from_str(body(&answer)).unwrap();
        assert_eq!(
            file,
            json!({ "webcredentials": { "apps": ["ABCDE12345.com.example.yard"] } })
        );
        let head = send(
            addr,
            format!("HEAD {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
        );
        assert_eq!(status(&head), "200", "{host}: {head}");
    }
    // Every other path, and a write to this one, keeps the Host check.
    for host in ["box.example.ts.net", "box.example.ts.net:443"] {
        for request in [
            format!("GET /api/system HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            format!("GET /auth/origin HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n"),
            format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n\r\n"),
        ] {
            assert_eq!(status(&send(addr, request.as_bytes())), "421", "{request}");
        }
    }
    // Another host is refused on this path as well.
    for host in [
        "attacker.example",
        "box.example.ts.net:80",
        "example.ts.net",
    ] {
        let answer = send(
            addr,
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes(),
        );
        assert_eq!(status(&answer), "421", "{host}");
    }
}

/// Every read the System and Tickets screens make answers while another
/// connection holds the store's write lock, as the conductor does mid-pass:
/// none waits on the lock (t-1178). The read runs on a thread and the test
/// waits a bounded time for it, so it asserts completion, not latency.
#[test]
fn the_system_and_tickets_reads_answer_while_the_write_lock_is_held() {
    let world = world("reads-under-write-lock", Duration::from_secs(30));
    let new = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "A ticket".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let ticket = world.store.new_ticket(&new).unwrap().id;
    world
        .store
        .claim(ticket, &holder("lane-host"), Duration::from_secs(60))
        .unwrap();
    // Every read wants a reader (t-1187): the session is made before the lock is held.
    let session = reader(&world).to_string();
    let writer = rusqlite::Connection::open(&world.config.database).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    for path in ["/api/system", "/api/tickets", "/api/rounds?days=7"] {
        let (tx, rx) = std::sync::mpsc::channel();
        let addr = world.addr;
        let session = session.clone();
        std::thread::spawn(move || {
            let request = format!("GET {path} HTTP/1.1\r\nCookie: yard_session={session}\r\n\r\n");
            let _ = tx.send(send(addr, request.as_bytes()));
        });
        // The lock is still held when the answer arrives; 30 s is far past any
        // scheduling delay, and only a read stuck on the lock reaches it.
        let answer = rx
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|_| panic!("{path} waited on the write lock"));
        assert_eq!(status(&answer), "200", "{path}");
    }
    writer.execute_batch("ROLLBACK").unwrap();
}

#[test]
fn a_json_answer_marks_its_serialising_apart_from_the_write() {
    timing::start();
    let answer = Answer::json(200, &serde_json::json!({ "n": 1 }));
    assert_eq!(answer.body, br#"{"n":1}"#);
    assert_eq!(timing::marked(), ["serialize"]);
    timing::mark("write");
    let line = timing::finish("GET /api/tickets", Duration::ZERO).unwrap();
    let parts = line.split_once(": ").unwrap().1;
    assert!(
        parts.starts_with("serialize ") && parts.contains(", write "),
        "{line}"
    );
}
