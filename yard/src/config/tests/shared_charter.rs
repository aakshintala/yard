//! Shared charter config validation.
use super::*;

#[test]
fn shared_charters_require_existing_roles_a_nonempty_file_and_matching_cache() {
    let dir = crate::testing::TempDir::new("config", "shared-charter");
    std::fs::write(dir.join("shared.md"), "common rules").unwrap();
    let base = testing::only("yard.db", "surveyor");
    let parse = |members: &str, path: &str, cache: &str| {
        let text = format!(
            "{base}\n[roles]\nstandup_chair = \"surveyor\"\n[roles.surveyor]\nactivations = false\n[roles.other]\nactivations = false\n{cache}\n[shared_charters.team]\nmembers = [{members}]\ncharter = \"{path}\"\n"
        );
        Config::parse(&text, dir.path()).map_err(|e| e.to_string())
    };
    assert!(parse("\"surveyor\", \"other\"", "shared.md", "").is_ok());
    std::fs::write(dir.join("part.md"), "Only a role part").unwrap();
    let with_parts = format!(
        "{base}\n[roles]\nstandup_chair = \"surveyor\"\n[roles.surveyor]\nactivations = false\ncharter = \"part.md\"\n[roles.other]\nactivations = false\ncharter = \"part.md\"\n[shared_charters.team]\nmembers = [\"surveyor\", \"other\"]\ncharter = \"shared.md\"\n"
    );
    assert!(Config::parse(&with_parts, dir.path()).is_ok());
    assert!(
        parse("\"surveyor\", \"missing\"", "shared.md", "")
            .unwrap_err()
            .contains("unknown role")
    );
    assert!(parse("\"surveyor\"", "missing.md", "").is_err());
    std::fs::write(dir.join("empty.md"), "  \n").unwrap();
    assert!(
        parse("\"surveyor\"", "empty.md", "")
            .unwrap_err()
            .contains("empty")
    );
    assert!(
        parse(
            "\"surveyor\", \"other\"",
            "shared.md",
            "prompt_cache = \"5m\""
        )
        .unwrap_err()
        .contains("different prompt_cache")
    );
}
