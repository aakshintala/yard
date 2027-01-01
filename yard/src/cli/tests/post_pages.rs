//! `yard post --page`: a refused page leaves nothing behind, a slow one
//! holds nobody up, and a posted one reads as text wherever a post is read.

use super::*;
use crate::ports::job_runner::JobKind;
use std::sync::mpsc;

const TITLE_AND_TEXT: &str =
    r#"{"v":1,"title":"Report","parts":[{"type":"text","text":"All quiet"}]}"#;

/// A page of one figure per query, after `texts` text parts of 16,000 bytes.
fn figures(queries: &[&str], texts: usize) -> String {
    let named: serde_json::Map<String, Value> = queries
        .iter()
        .enumerate()
        .map(|(n, sql)| (format!("q{n}"), json!(sql)))
        .collect();
    let mut parts = vec![json!({"type": "text", "text": "x".repeat(16_000)}); texts];
    parts.extend(named.keys().map(
        |q| json!({"type": "stats", "items": [{"label": q, "value": {"query": q, "column": "n"}}]}),
    ));
    json!({"v": 1, "title": "Figures", "queries": named, "parts": parts}).to_string()
}

/// `page` posted by `caller` as a message from `from`.
fn post_page(world: &World, caller: &str, from: &str, page: &str) -> Result<Output, CliError> {
    let file = world.dir.join("page.json");
    std::fs::write(&file, page).unwrap();
    let file = file.to_str().unwrap();
    let args = [
        "post", "--from", from, "--to", "owner", "--kind", "post", "--text", "Look", "--page", file,
    ];
    world.yard_as(caller, &args)
}

#[test]
fn a_refused_page_names_the_reason_and_writes_nothing() {
    let world = World::new("page-refusals");
    let before = crate::store::testing::dump(&world.store);
    let large = figures(&["SELECT printf('%0500000d',1) AS n"], 3);
    for (caller, page, why) in [
        (
            "flywheel",
            r#"{"v":1,"title":"T","parts":[{"type":"dial"}]}"#,
            "parts[0]",
        ),
        (
            "flywheel",
            r#"{"v":1,"title":"T","parts":[{"type":"bar_chart","id":"b","bars":[{"name":"a","value":1}]},{"type":"table","id":"t","columns":[{"id":"n","title":"N"}],"rows":[],"pick":{"chart":"b","columns":[{"id":"n","title":"N"}],"rows":{}}}]}"#,
            "parts[1].pick: installed apps cannot show",
        ),
        (
            "flywheel",
            &figures(&["SELECT 1 AS n", "SELECT hash AS n FROM tokens"], 0),
            "query q1",
        ),
        (
            "flywheel",
            &figures(&["SELECT 1 AS other"], 0),
            "missing column",
        ),
        ("flywheel", &large, "the filled page exceeds 512 KiB"),
        ("lane:T-1", TITLE_AND_TEXT, "a lane's post takes no page"),
    ] {
        let error = post_page(&world, caller, "flywheel", page)
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{why}: {error}");
        assert_eq!(crate::store::testing::dump(&world.store), before, "{why}");
    }
}

/// The whole path of a page: its figure is the store's when it was posted,
/// and stays so.
#[test]
fn a_posted_page_keeps_its_figure_and_reads_as_text() {
    let world = World::new("page-posted");
    crate::store::testing::ticket(&world.store, "first", &[]);
    let page = figures(&["SELECT count(*) AS n FROM tickets"], 0);
    let posted = post_page(&world, "flywheel", "flywheel", &page).unwrap();
    let id = posted.value["id"].as_i64().unwrap();
    crate::store::testing::ticket(&world.store, "second", &[]);
    let kept: Value = serde_json::from_str(&world.store.post_page(id).unwrap().unwrap()).unwrap();
    assert_eq!(kept["parts"][0]["items"][0]["value"], 1);

    let one = world.yard(&["read", "--id", &id.to_string()]).unwrap();
    assert!(
        one.text.starts_with("Look\n\nPage:\nFigures"),
        "{}",
        one.text
    );
    assert!(one.text.contains("q0: 1"), "{}", one.text);
    assert_eq!(world.store.post(id).unwrap().body, "Look");
    // A thread is a line a post, so the page stays on its post's line.
    let thread = world.yard(&["read", "--topic", &id.to_string()]).unwrap();
    let line = format!("{id}\t");
    let line = thread.text.lines().find(|l| l.starts_with(&line)).unwrap();
    assert!(line.contains("Page:\\nFigures"), "{line}");
}

/// A page reads what the role it is from may read, whoever runs the command:
/// another role's recorder-only decision never reaches it, even when admin,
/// who reads the whole of it, does the posting.
#[test]
fn a_posted_page_is_filled_with_its_senders_rights() {
    let world = World::new("page-rights");
    crate::store::testing::ticket(&world.store, "One", &[]);
    let record = [
        "decision",
        "record",
        "--ticket",
        "t-1",
        "--owner-said",
        "Yes, the ZEBRA key.",
        "--asked",
        "May I rotate the ZEBRA key?",
        "--covers",
        "the ZEBRA key",
        "--life",
        "once",
        "--keep-list",
        "credentials",
        "--by",
        "surveyor",
    ];
    world.yard(&record).unwrap();
    let page = figures(&["SELECT text AS n FROM decisions"], 0);
    let withheld = "for surveyor only; another role needs a confirmed record";
    for (caller, from, shown) in [
        ("flywheel", "flywheel", withheld),
        ("admin", "flywheel", withheld),
        ("admin", "surveyor", "Yes, the ZEBRA key."),
    ] {
        let posted = post_page(&world, caller, from, &page).unwrap();
        let id = posted.value["id"].as_i64().unwrap();
        let kept = world.store.post_page(id).unwrap().unwrap();
        let kept: Value = serde_json::from_str(&kept).unwrap();
        let value = &kept["parts"][0]["items"][0]["value"];
        assert_eq!(value, shown, "{caller} from {from}");
    }
}

/// The time [`HeldFill`] gives the call it holds, so the kept page shows
/// that its fill was the one held.
const HELD_AT: Timestamp = Timestamp(4_102_444_800_000);

/// A clock whose first reading says it was reached and waits to be let go.
/// A fill reads the clock once, for `filled_at`.
struct HeldFill {
    clock: Arc<FakeClock>,
    hold: std::sync::Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl Clock for HeldFill {
    fn now(&self) -> Timestamp {
        let Some((reached, release)) = self.hold.lock().unwrap().take() else {
            return self.clock.now();
        };
        reached.send(()).unwrap();
        // An error is the test gone: carry on, so its thread ends too.
        let _ = release.recv();
        HELD_AT
    }
}

/// The write lock is free while a page fills: were it held, the post here
/// would be refused as busy, for the fill ends only after both writes.
#[test]
fn a_slow_page_blocks_neither_a_post_nor_a_job_start() {
    let world = World::new("page-slow");
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let page = figures(&["SELECT 1 AS n"], 0);
    let cli = Cli::try_parse_from([
        "yard",
        "post",
        "--from",
        "flywheel",
        "--to",
        "owner",
        "--kind",
        "post",
        "--text",
        "Look",
        "--page-body",
        &page,
    ])
    .unwrap();
    let (reached, filling) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let clock = Arc::new(HeldFill {
        clock: world.clock.clone(),
        hold: std::sync::Mutex::new(None),
    });
    let store = Store::open(&world.config.database, clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing())
        .with_caller("flywheel");
    *clock.hold.lock().unwrap() = Some((reached, released));
    let config = world.config.clone();
    let posting = std::thread::spawn(move || {
        execute_store(&cli.command, &store, &config, &mut "".as_bytes()).unwrap()
    });
    // The limit only ends a hang.
    filling
        .recv_timeout(std::time::Duration::from_secs(60))
        .unwrap();
    world
        .yard(&[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "hi",
        ])
        .unwrap();
    world.store.new_job(run, ticket, JobKind::Build).unwrap();
    release.send(()).unwrap();
    let id = posting.join().unwrap().value["id"].as_i64().unwrap();
    let kept: Value = serde_json::from_str(&world.store.post_page(id).unwrap().unwrap()).unwrap();
    assert_eq!(kept["filled_at"], HELD_AT.0);
}
