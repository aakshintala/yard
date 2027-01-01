//! Live pages as read over HTTP: whose rights fill them, when they fill
//! again, what a failure leaves, and what they may cost yardd.

use super::passkey::enrolled_in;
use super::threads::ok;
use super::*;
use crate::ports::job_runner::JobKind;
use crate::service::reload;
use crate::settings::opening::StoreConfig;
use crate::store::testing::{execute, ticket};

const ROLE: &str = "flywheel";
const COUNT: &str = "SELECT count(*) AS n FROM tickets";

/// One stats part for each query.
fn definition(queries: &[&str]) -> String {
    let names: Vec<String> = (0..queries.len()).map(|n| format!("q{n}")).collect();
    let parts: Vec<Value> = names
        .iter()
        .map(|name| {
            json!({ "type": "stats", "items": [
                { "label": name, "value": { "query": name, "column": "n" } }
            ] })
        })
        .collect();
    let queries: serde_json::Map<String, Value> = names
        .iter()
        .zip(queries)
        .map(|(name, sql)| (name.clone(), json!(sql)))
        .collect();
    json!({ "v": 1, "title": "Test", "queries": queries, "parts": parts }).to_string()
}

fn put(world: &World, name: &str, queries: &[&str]) {
    let page = definition(queries);
    world.store.put_live_page(name, &page, ROLE).unwrap();
}

fn read(world: &World, name: &str) -> Value {
    let answer = owner_get(world, &format!("/api/pages/{name}"));
    assert_eq!(status(&answer), "200", "{answer}");
    serde_json::from_str(body(&answer)).unwrap()
}

/// The page once no fill of it runs.
fn settled(world: &World, name: &str) -> Value {
    for _ in 0..3000 {
        let page = read(world, name);
        if page["filling"] == false {
            return page;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{name} is still filling");
}

fn value(page: &Value, part: usize) -> &Value {
    &page["page"]["parts"][part]["items"][0]["value"]
}

fn fills(world: &World) -> u64 {
    world.shared.pages.fills_started()
}

/// Puts the config `change` makes in force and tells nothing else of it.
fn replace(world: &World, change: impl FnOnce(&mut Config)) {
    let mut config = (*world.live.get()).clone();
    change(&mut config);
    world.live.replace(config, world.live.file());
}

#[test]
fn devices_share_one_fill_a_minute_and_a_page_nobody_reads_has_none() {
    let world = world("pages-shared", Duration::from_secs(5));
    put(&world, "cost", &[COUNT]);
    let listed: Value = serde_json::from_str(body(&owner_get(&world, "/api/pages"))).unwrap();
    assert_eq!(listed["on"], true);
    assert_eq!(listed["pages"][0]["name"], "cost");
    assert_eq!(fills(&world), 0, "a list or an unread page fills nothing");

    let first = settled(&world, "cost");
    assert_eq!(*value(&first, 0), 0);
    assert_eq!(first["page"]["filled_at"], 1_000_000);
    ticket(&world.store, "new", &[]);
    world.clock.advance(Duration::from_secs(59));
    // Two devices, each on its own connection.
    for _ in 0..2 {
        let page = read(&world, "cost");
        assert_eq!(*value(&page, 0), 0);
        assert_eq!(page["refresh_secs"], 1);
    }
    assert_eq!(fills(&world), 1);

    world.clock.advance(Duration::from_secs(1));
    // The figures held are answered at once, while the next are read.
    let stale = read(&world, "cost");
    assert_eq!(*value(&stale, 0), 0);
    assert_eq!(stale["filling"], true);
    let page = settled(&world, "cost");
    assert_eq!(*value(&page, 0), 1);
    assert_eq!(page["page"]["filled_at"], 1_060_000);
    assert_eq!(fills(&world), 2);

    world.clock.advance(Duration::from_secs(3600));
    assert_eq!(fills(&world), 2, "a closed page is not filled again");

    // A new definition is never shown with the old one's figures.
    put(&world, "cost", &["SELECT 7 AS n"]);
    assert_eq!(read(&world, "cost")["page"], Value::Null);
    assert_eq!(*value(&settled(&world, "cost"), 0), 7);
}

#[test]
fn a_page_is_filled_with_its_own_roles_rights_whoever_reads_it() {
    let world = world("pages-rights", Duration::from_secs(5));
    execute(
        &world.store,
        "INSERT INTO journal (role, text, at) VALUES
         ('flywheel', 'my own', 1), ('surveyor', 'not mine', 1)",
        [],
    );
    put(
        &world,
        "mine",
        &[
            "SELECT group_concat(text) AS n FROM journal_own",
            "SELECT text AS n FROM journal",
            "SELECT count(*) AS n FROM tokens",
        ],
    );
    let page = settled(&world, "mine");
    assert_eq!(*value(&page, 0), "my own");
    for part in 1..3 {
        assert!(page["page"]["parts"][part]["error"].is_string(), "{page}");
    }
}

#[test]
fn a_failed_part_keeps_its_last_figures_their_time_and_the_failure() {
    let world = world("pages-failed", Duration::from_secs(5));
    let id = ticket(&world.store, "open", &[]).id;
    let open = "SELECT id AS n FROM tickets WHERE state != 'closed'";
    put(&world, "cost", &[COUNT, open, "SELECT 1 AS n FROM nowhere"]);
    let first = settled(&world, "cost");
    assert_eq!(*value(&first, 1), id.0);
    // One that never had figures has none to keep.
    assert!(first["page"]["parts"][2]["error"].is_string());
    assert_eq!(first["failures"]["parts[2]"]["figures_at"], Value::Null);

    world.store.close_ticket(id).unwrap();
    // Twice: the time stays that of the figures, not of the last failure.
    for minute in 1..3 {
        world.clock.advance(Duration::from_secs(60));
        read(&world, "cost");
        let page = settled(&world, "cost");
        assert_eq!(page["page"]["filled_at"], 1_000_000 + minute * 60_000);
        assert_eq!(*value(&page, 0), 1, "the other parts are new");
        assert_eq!(*value(&page, 1), id.0);
        let failure = &page["failures"]["parts[1]"];
        assert_eq!(failure["figures_at"], 1_000_000);
        assert_eq!(failure["error"], "query returned no rows");
    }

    ticket(&world.store, "again", &[]);
    world.clock.advance(Duration::from_secs(60));
    read(&world, "cost");
    let page = settled(&world, "cost");
    assert_eq!(page["failures"]["parts[1]"], Value::Null, "it recovered");
}

#[test]
fn a_failed_shared_query_keeps_its_last_rows_but_new_rows_are_never_drawn_past_a_limit() {
    let world = world("pages-shared-rows", Duration::from_secs(5));
    // One row for each ticket; with two it fails, and with three or more it
    // gives 65 days, which the query may return and the chart may not draw.
    let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 65),
        t(c) AS (SELECT count(*) FROM tickets)
        SELECT 'day ' || i AS day,
            CASE WHEN c = 2 THEN abs(-9223372036854775807 - 1) ELSE 1 END AS n
        FROM n, t WHERE i <= CASE WHEN c > 2 THEN 65 ELSE 1 END";
    let page = json!({ "v": 1, "title": "Test", "queries": { "runs": sql }, "parts": [
        { "type": "bar_chart", "id": "days", "of": "runs", "by": "day", "sum": "n" },
        { "type": "stats", "items": [
            { "label": "All", "value": { "of": "runs", "sum": "n" } }
        ] },
    ] });
    world
        .store
        .put_live_page("cost", &page.to_string(), ROLE)
        .unwrap();
    ticket(&world.store, "one", &[]);
    let first = settled(&world, "cost");
    let rows = json!({ "columns": ["day", "n"], "rows": [["day 1", 1]] });
    assert_eq!(first["page"]["data"]["runs"], rows);
    assert_eq!(first["failures"], json!({}));

    ticket(&world.store, "two", &[]);
    // Twice: the time stays that of the rows, not of the last failure.
    for _ in 0..2 {
        world.clock.advance(Duration::from_secs(60));
        read(&world, "cost");
        let page = settled(&world, "cost");
        assert_eq!(page["page"]["data"]["runs"], rows);
        assert_eq!(page["page"]["parts"], first["page"]["parts"]);
        for part in ["parts[0]", "parts[1]"] {
            let failure = &page["failures"][part];
            assert_eq!(failure["figures_at"], 1_000_000, "{page}");
            let error = failure["error"].as_str().unwrap();
            assert!(error.contains("integer overflow"), "{error}");
        }
    }

    ticket(&world.store, "three", &[]);
    world.clock.advance(Duration::from_secs(60));
    read(&world, "cost");
    let page = settled(&world, "cost");
    let shown = page["page"]["data"]["runs"]["rows"].as_array().unwrap();
    assert_eq!(shown.len(), 65);
    assert_eq!(page["page"]["parts"][0]["error"], "chart exceeds 64 points");
    assert_eq!(page["failures"]["parts[0]"]["figures_at"], Value::Null);
    assert_eq!(page["failures"]["parts[1]"], Value::Null, "it recovered");
}

#[test]
fn a_page_over_512_kib_keeps_its_last_figures_and_all_pages_keep_to_8_mib() {
    let world = world("pages-memory", Duration::from_secs(5));
    // Two parts show one query's text: 496,000 bytes with no ticket, and
    // 596,000 with one, though the query itself stays under its limit.
    let grows = "SELECT printf('%.*c', 248000 + 50000 * count(*), 'x') AS n FROM tickets";
    let mut page: Value = serde_json::from_str(&definition(&[grows])).unwrap();
    let part = page["parts"][0].clone();
    page["parts"].as_array_mut().unwrap().push(part);
    // 16 such pages fit in 8 MiB; the 17th does not.
    for n in 0..17 {
        let name = format!("page-{n}");
        world
            .store
            .put_live_page(&name, &page.to_string(), ROLE)
            .unwrap();
    }
    for n in 0..16 {
        settled(&world, &format!("page-{n}"));
    }
    // Opened again, so page-1 is now the least recently opened.
    assert!(read(&world, "page-0")["page"].is_object());
    settled(&world, "page-16");
    assert!(read(&world, "page-0")["page"].is_object());
    assert!(read(&world, "page-2")["page"].is_object());
    let dropped = read(&world, "page-1");
    assert_eq!(dropped["page"], Value::Null);
    // Being dropped earns no fill before its minute is over.
    assert_eq!(dropped["filling"], false);
    assert_eq!(dropped["refresh_secs"], 60);
    assert_eq!(fills(&world), 17);

    ticket(&world.store, "one", &[]);
    world.clock.advance(Duration::from_secs(60));
    read(&world, "page-0");
    let page = settled(&world, "page-0");
    assert!(page["failure"].as_str().unwrap().contains("512 KiB"));
    assert_eq!(page["page"]["filled_at"], 1_000_000);
}

#[test]
fn a_removed_role_or_pages_turned_off_runs_nothing_and_drops_all_figures() {
    let origin = "http://localhost:7878";
    let world = world_with("pages-off", Duration::from_secs(5), Some(origin));
    // The file `yardd` runs from, and `yard config reload` of it.
    let write = |role: bool, pages: bool| {
        reload::tests::write(&world.dir, |text| {
            let scout = "\n[roles.scout]\nactivations = false\nratifier = \"surveyor\"\n";
            text + if role { scout } else { "" }
                + &format!(
                    "\n[console]\nlisten = \"127.0.0.1:7878\"\norigin = \"{origin}\"\n\
                     pages = {pages}\n"
                )
        })
    };
    let (config, file) = Config::load_with_file(&write(true, true)).unwrap();
    world.live.replace(config, file);
    let reload = |role, pages| {
        write(role, pages);
        reload::reload(&world.live, &world.store, &world.shared, "admin").unwrap();
    };
    // The world's own store was opened before scout was a role.
    Store::open_configured(&world.live.get(), world.clock.clone())
        .unwrap()
        .put_live_page("cost", &definition(&[COUNT]), "scout")
        .unwrap();
    settled(&world, "cost");
    let offered = || {
        let nav: Value = serde_json::from_str(body(&owner_get(&world, "/api/nav"))).unwrap();
        nav["pages"].clone()
    };
    assert_eq!(offered(), true);

    // Taken away and given back with no read in between and no time passed:
    // the next read finds nothing old and fills again.
    for (role, pages) in [(true, false), (false, true)] {
        let before = fills(&world);
        reload(role, pages);
        reload(true, true);
        let page = read(&world, "cost");
        assert_eq!(page["page"], Value::Null, "role {role}, pages {pages}");
        assert_eq!(page["filling"], true);
        settled(&world, "cost");
        assert_eq!(fills(&world), before + 1);
    }

    // A reload that leaves both alone keeps the figures.
    reload(true, true);
    assert!(read(&world, "cost")["page"].is_object());

    world.clock.advance(Duration::from_secs(60));
    reload(false, true);
    let page = read(&world, "cost");
    assert_eq!(page["role"], "scout");
    assert_eq!(page["role_configured"], false);
    assert_eq!(page["page"], Value::Null);
    assert_eq!(page["filling"], false);

    reload(true, false);
    assert_eq!(offered(), false);
    assert_eq!(status(&owner_get(&world, "/api/pages/cost")), "404");
    let listed: Value = serde_json::from_str(body(&owner_get(&world, "/api/pages"))).unwrap();
    assert_eq!(listed, json!({ "on": false, "pages": [] }));
    assert_eq!(fills(&world), 3);
}

#[test]
fn a_slow_fill_holds_up_no_post_and_no_job_start() {
    let (world, phone) = enrolled_in(world_with_signed_writes("pages-slow", false));
    // Each query runs until its second is over, so the page takes ten.
    let slow = "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c)
                SELECT count(*) AS n FROM c";
    put(&world, "slow", &[slow; 10]);
    let id = ticket(&world.store, "work", &[]).id;
    assert_eq!(read(&world, "slow")["filling"], true);

    let post = json!({ "text": "Status?", "to": ROLE });
    ok(&world, &phone, "/api/topics", post);
    let run = world.store.start_run(id, "host").unwrap();
    world.store.new_job(run, id, JobKind::Build).unwrap();
    world.shared.lock().running.insert(id);

    let page = read(&world, "slow");
    assert_eq!(page["filling"], true, "the page was still filling");
    assert_eq!(fills(&world), 1);

    // Turned off part way, it stops at its next query and keeps nothing.
    replace(&world, |config| {
        config.console.as_mut().unwrap().pages = false;
    });
    for _ in 0..500 {
        if !world.shared.pages.busy() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the fill went on with pages off");
}
