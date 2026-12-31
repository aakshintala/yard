//! `yard post --page`: a refused page leaves nothing behind, a slow one
//! holds nobody up, and a posted one reads as text wherever a post is read.

use super::*;
use crate::ports::job_runner::JobKind;

const TITLE_AND_TEXT: &str =
    r#"{"v":1,"title":"Report","parts":[{"type":"text","text":"All quiet"}]}"#;

/// Takes far longer than the second a page's query may.
const SLOW: &str = "SELECT sum(x) AS n FROM (WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<100000000) SELECT x FROM n)";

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

fn post_page(world: &World, caller: &str, page: &str, extra: &[&str]) -> Result<Output, CliError> {
    let file = world.dir.join("page.json");
    std::fs::write(&file, page).unwrap();
    let mut args = vec![
        "post", "--from", "flywheel", "--to", "owner", "--text", "Look",
    ];
    args.extend(["--page", file.to_str().unwrap()]);
    args.extend(extra);
    world.yard_as(caller, &args)
}

const MESSAGE: [&str; 2] = ["--kind", "post"];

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
        let error = post_page(&world, caller, page, &MESSAGE)
            .unwrap_err()
            .to_string();
        assert!(error.contains(why), "{why}: {error}");
        assert_eq!(crate::store::testing::dump(&world.store), before, "{why}");
    }
}

/// The whole path of a page: its figure is the store's when it was posted,
/// read with the role's rights, and stays so.
#[test]
fn a_posted_page_keeps_its_figure_and_reads_as_text() {
    let world = World::new("page-posted");
    crate::store::testing::ticket(&world.store, "first", &[]);
    let page = figures(&["SELECT count(*) AS n FROM tickets"], 0);
    let posted = post_page(&world, "flywheel", &page, &MESSAGE).unwrap();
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

/// The write lock is free while a page fills: were it held, a write would
/// wait out the three seconds these queries take.
#[test]
fn a_slow_page_blocks_neither_a_post_nor_a_job_start() {
    let world = World::new("page-slow");
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let page = figures(
        &[
            &format!("{SLOW} -- a"),
            &format!("{SLOW} -- b"),
            &format!("{SLOW} -- c"),
        ],
        0,
    );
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
    let (config, clock) = (world.config.clone(), world.clock.clone());
    let filling = std::thread::spawn(move || {
        let store = Store::open(&config.database, clock)
            .unwrap()
            .with_routing(config.park_routing())
            .with_caller("flywheel");
        let began = std::time::Instant::now();
        let error = execute_store(&cli.command, &store, &config, &mut "".as_bytes())
            .unwrap_err()
            .to_string();
        (began.elapsed(), error)
    });
    let mut longest = std::time::Duration::ZERO;
    while !filling.is_finished() {
        let began = std::time::Instant::now();
        world
            .yard(&[
                "post", "--from", "surveyor", "--to", "owner", "--kind", "post", "--text", "hi",
            ])
            .unwrap();
        world.store.new_job(run, ticket, JobKind::Build).unwrap();
        longest = longest.max(began.elapsed());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let (filled, error) = filling.join().unwrap();
    assert!(error.contains("query q2"), "{error}");
    assert!(filled.as_millis() > 2_500, "{filled:?}");
    assert!(longest < filled / 2, "{longest:?} of {filled:?}");
}
