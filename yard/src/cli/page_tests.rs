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
