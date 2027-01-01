//! Command-level page checks, including the client-to-service payload.

use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::testing::TempDir;

#[test]
fn page_fill_transports_the_page_and_writes_only_on_the_caller() {
    let dir = TempDir::new("page", "fill");
    let file = dir.join("page.json");
    let out = dir.join("filled.json");
    let text = r#"{"v":1,"title":"Report","parts":[{"type":"text","text":"Hello"}]}"#;
    std::fs::write(&file, text).unwrap();
    let cli = Cli::try_parse_from([
        "yard",
        "page",
        "fill",
        file.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ])
    .unwrap();
    let request = request_with_input(&cli.command, &mut &b""[..]).unwrap();
    assert_eq!(request.stdin, text);
    assert!(
        matches!(&request.command, Command::Page { command: PageCommand::Fill { file, out: None } } if file == Path::new("-"))
    );
    let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1)))).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), Path::new("")).unwrap();
    let output = execute_store(
        &request.command,
        &store,
        &config,
        &mut request.stdin.as_bytes(),
    )
    .unwrap();
    assert!(!out.exists());
    written(&cli.command, output).unwrap();
    let result: Value = serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap();
    assert_eq!(result["filled_at"], 1);
    assert_eq!(result["parts"][0]["text"], "Hello");
}

#[test]
fn page_check_transports_and_validates_content() {
    let dir = TempDir::new("page", "check");
    let path = dir.join("page.json");
    let good = r#"{"v":1,"title":"Report","queries":{"q":"SELECT 1"},"parts":[{"type":"stats","items":[{"label":"Count","value":{"query":"q","column":"n"}}]}]}"#;
    std::fs::write(&path, good).unwrap();
    let cli = Cli::try_parse_from(["yard", "page", "check", path.to_str().unwrap()]).unwrap();
    let request = request_with_input(&cli.command, &mut &b""[..]).unwrap();
    assert_eq!(request.stdin, good);
    let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1)))).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), Path::new("")).unwrap();
    let output = execute_store(
        &request.command,
        &store,
        &config,
        &mut request.stdin.as_bytes(),
    )
    .unwrap();
    assert!(output.text.contains("Report"));
    assert!(output.text.contains("Filled by query: q"));
    let bad = r#"{"v":1,"title":"Report","parts":[{"type":"graph","id":"g","nodes":[{"id":"a","title":"A"}],"edges":[{"from":"a","to":"missing"}]}]}"#;
    let error = execute_store(&request.command, &store, &config, &mut bad.as_bytes())
        .unwrap_err()
        .to_string();
    assert!(error.contains("parts[0].edges[0].to"), "{error}");
    assert!(error.contains("unknown node"), "{error}");
}

/// Runs `yard page <args>` as `by`, as yardd does: the file goes as content
/// and the caller's name fills `--by`.
fn page_as(store: &Store, by: &str, args: &[&str]) -> Result<Output, CliError> {
    let cli = Cli::try_parse_from(["yard", "page"].iter().chain(args)).unwrap();
    let mut request = request_with_input(&cli.command, &mut &b""[..])?;
    set_by(&mut request.command, by, false);
    let config = Config::parse(&crate::config::testing::full("yard.db"), Path::new("")).unwrap();
    let stdin = &mut request.stdin.as_bytes();
    execute_store(&request.command, store, &config, stdin)
}

/// A named page is changed only by the role that owns it, and only to a page
/// that passes the check; admin may remove it.
#[test]
fn a_named_page_changes_only_for_its_own_role_and_only_to_a_checked_page() {
    let dir = TempDir::new("page", "named");
    let file = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_string()
    };
    // Its query would fail if it ran: keeping a page runs none.
    let text = r#"{"v":1,"title":"Spend","queries":{"q":"SELECT n FROM no_such_table"},"parts":[{"type":"stats","items":[{"label":"Count","value":{"query":"q","column":"n"}}]}]}"#;
    let first = file("first.json", text);
    let second_text = r#"{"v":1,"title":"Spend 2","parts":[{"type":"text","text":"Hello"}]}"#;
    let second = file("second.json", second_text);
    let invalid = file(
        "invalid.json",
        r#"{"v":1,"title":"Spend","parts":[{"type":"no_such_part"}]}"#,
    );
    let clock = Arc::new(FakeClock::new(Timestamp(1)));
    let mut store = Store::in_memory(clock.clone()).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), Path::new("")).unwrap();
    store.set_routing(config.park_routing()).unwrap();
    let error = |by: &str, args: &[&str]| page_as(&store, by, args).unwrap_err().to_string();

    page_as(&store, "surveyor", &["put", "spend", &first]).unwrap();
    assert_eq!(
        store.live_page_definition("spend").unwrap().as_deref(),
        Some(text)
    );

    let refused = error("flywheel", &["put", "spend", &second]);
    assert!(refused.contains("belongs to surveyor"), "{refused}");
    let refused = error("flywheel", &["remove", "spend"]);
    assert!(refused.contains("belongs to surveyor"), "{refused}");
    for by in ["lane:t-1", "admin", "owner"] {
        let refused = error(by, &["put", "other", &second]);
        assert!(refused.contains("only a configured role"), "{refused}");
    }
    let refused = error("surveyor", &["put", "spend", &invalid]);
    assert!(refused.contains("parts[0]"), "{refused}");
    let refused = error("surveyor", &["put", "Not a name", &second]);
    assert!(refused.contains("page name"), "{refused}");
    let kept = page_as(&store, "flywheel", &["list"]).unwrap().value;
    let row = |revision: i64, updated_at: i64| {
        serde_json::json!([{
            "name": "spend", "role": "surveyor", "revision": revision,
            "created_at": 1, "updated_at": updated_at,
        }])
    };
    assert_eq!(kept, row(1, 1));
    assert_eq!(
        store.live_page_definition("spend").unwrap().as_deref(),
        Some(text)
    );

    clock.step(Timestamp(5));
    page_as(&store, "surveyor", &["put", "spend", &second]).unwrap();
    let kept = page_as(&store, "surveyor", &["list"]).unwrap().value;
    assert_eq!(kept, row(2, 5));
    assert_eq!(
        store.live_page_definition("spend").unwrap().as_deref(),
        Some(second_text)
    );

    page_as(&store, "surveyor", &["remove", "spend"]).unwrap();
    page_as(&store, "flywheel", &["put", "spend", &first]).unwrap();
    page_as(&store, "admin", &["remove", "spend"]).unwrap();
    assert_eq!(store.live_pages().unwrap(), vec![]);
}

/// A page whose charts cannot filter each other is kept, and its author told.
#[test]
fn check_and_put_name_the_parts_that_will_not_filter_each_other() {
    let dir = TempDir::new("page", "unlinked");
    let path = dir.join("page.json");
    let mut store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1)))).unwrap();
    let config = Config::parse(&crate::config::testing::full("yard.db"), Path::new("")).unwrap();
    store.set_routing(config.park_routing()).unwrap();
    let own = |id: &str| json!({"type":"bar_chart","id":id,"from":{"query":"q","name":"day","value":"usd"}});
    let linked = |id: &str| json!({"type":"bar_chart","id":id,"of":"q","by":"day","sum":"usd"});
    let fold = json!({"type":"fold","id":"more","title":"More","parts":[own("b")]});
    let line = "These will not filter each other, as each uses its own from: a, b. Parts that read the same rows with of do.";
    for (parts, warned) in [
        (json!([own("a"), fold]), true),
        (json!([own("a")]), false),
        (json!([linked("a"), linked("b")]), false),
        (json!([{"type":"text","text":"Hello"}]), false),
    ] {
        let queries = if parts[0]["type"] == "text" {
            json!({})
        } else {
            json!({"q":"SELECT 'Mon' AS day, 1 AS usd"})
        };
        let page = json!({"v":1,"title":"Spend","queries":queries,"parts":parts});
        std::fs::write(&path, page.to_string()).unwrap();
        let file = path.to_str().unwrap();
        for args in [vec!["check", file], vec!["put", "spend", file]] {
            let text = page_as(&store, "surveyor", &args).unwrap().text;
            assert_eq!(
                text.lines().last() == Some(line),
                warned,
                "{args:?}: {text}"
            );
            assert_eq!(text.contains("will not filter"), warned, "{text}");
        }
    }
}
