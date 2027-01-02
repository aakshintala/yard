//! `count:<n>` commitments: what `add` refuses, stores and lists.

use super::*;

const POSTS: &str = "SELECT count(*) FROM posts";

fn add(world: &World, when: &str, query: &str, more: &[&str]) -> Result<Output, CliError> {
    let args = [
        "commitment",
        "add",
        "--role",
        "surveyor",
        "--when",
        when,
        "--query",
        query,
        "--then",
        "look",
    ];
    world.yard(&[&args[..], more].concat())
}

fn refused(result: Result<Output, CliError>, why: &str) {
    let error = result.unwrap_err().to_string();
    assert!(error.contains(why), "{why}: {error}");
}

#[test]
fn a_count_commitment_stores_the_number_its_role_may_read_and_lists_it() {
    let mut world = World::new("count-add");
    // A repeating one needs a daily budget.
    world.config.roles.get_or_insert_default().insert(
        "surveyor".to_string(),
        crate::config::Role {
            max_tokens_per_day: Some(1_000_000),
            ..crate::config::Role::default()
        },
    );
    add(&world, "count:3", POSTS, &[]).unwrap();
    // NULL is 0.
    add(&world, "count:1", "SELECT max(id) FROM posts", &[]).unwrap();
    let at_already = add(&world, "count:1", "SELECT 2", &["--repeat"]).unwrap();
    assert!(
        at_already
            .text
            .contains("waits for the number to fall first"),
        "{}",
        at_already.text
    );
    add(&world, "count:5", "SELECT 2", &["--repeat"]).unwrap();
    // It may fire only from below n; no check has failed yet.
    let stored = world
        .store
        .query("SELECT count_armed, count_failures FROM commitments ORDER BY id")
        .unwrap();
    assert_eq!(
        serde_json::json!(stored.rows),
        serde_json::json!([[1, 0], [1, 0], [0, 0], [1, 0]])
    );
    let listed = world.yard(&["commitment", "list"]).unwrap().text;
    let first = listed.lines().next().unwrap();
    assert!(first.contains("\tcount:3\tlook\tnumber 0 at "), "{first}");
    assert!(first.ends_with(&format!("query: {POSTS}")), "{first}");
    assert!(listed.contains("number 2 at "), "{listed}");
}

#[test]
fn a_count_commitment_is_refused_writing_nothing() {
    let world = World::new("count-refused");
    let one = "SELECT 0";
    refused(add(&world, "count:0", one, &[]), "n at least 1");
    refused(add(&world, "count:x", one, &[]), "n at least 1");
    refused(add(&world, "deploy:done", one, &[]), "given together");
    let bare = [
        "commitment",
        "add",
        "--role",
        "surveyor",
        "--when",
        "count:1",
        "--then",
        "x",
    ];
    refused(world.yard(&bare), "given together");
    for option in [
        &["--on-time"][..],
        &["--even-if-closed"],
        &["--ticket", "t-1"],
        &["--no-event", "why"],
    ] {
        refused(add(&world, "count:1", one, option), "takes no");
    }
    refused(add(&world, "count:2", "SELECT 2", &[]), "act now");
    for query in [
        "SELECT 1.5",
        "SELECT 1e999",
        "SELECT -1e999",
        "SELECT '1'",
        "SELECT 1, 2",
        "SELECT 1 UNION SELECT 2",
    ] {
        refused(add(&world, "count:9", query, &[]), "one whole number");
    }
    refused(
        add(&world, "count:9", "SELECT count(*) FROM tokens", &[]),
        "identity table",
    );
    refused(
        add(&world, "count:9", "SELECT count(*) FROM journal", &[]),
        "journal_own",
    );
    refused(
        add(&world, "count:9", "DELETE FROM posts", &[]),
        "one SELECT",
    );
    let endless = "WITH RECURSIVE r(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM r) \
                   SELECT count(*) FROM r";
    refused(add(&world, "count:9", endless, &[]), "ran past 1 second");
    // A hold does not take it.
    world.value(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "T",
        "--as-is",
    ]);
    let hold = [
        "ticket",
        "hold",
        "t-1",
        "--merge-only",
        "--why",
        "x",
        "--until",
        "count:1",
        "--by",
        "surveyor",
    ];
    refused(world.yard(&hold), "count:1");
    let listed = world
        .yard(&["commitment", "list", "--state", "all"])
        .unwrap();
    assert_eq!(listed.text, "");

    for _ in 0..10 {
        add(&world, "count:1", one, &[]).unwrap();
    }
    refused(add(&world, "count:1", one, &[]), "C-1, C-2");
}
