//! Repo files through the same load used by check and reload.

use super::*;

#[test]
fn whole_and_split_repo_load_and_reload_without_changing_settings() {
    let dir = crate::testing::TempDir::new("repos-d", "load");
    let path = dir.path().join("yard.toml");
    let full = testing::full("yard.db") + super::PIPELINE_LINT;
    std::fs::write(&path, &full).unwrap();
    let original = Config::load(&path).unwrap(); // A missing directory is fine.
    let before = original.repos["example/widgets"].clone();
    let start = full.find("[repos.\"example/widgets\"]").unwrap();
    let end = full.find("[hosts.lane-host]").unwrap();
    let body = &full[start + "[repos.\"example/widgets\"]\n".len()..end];
    let main = format!("{}{}", &full[..start], &full[end..]);
    let repos = dir.path().join("repos.d");
    std::fs::create_dir_all(repos.join("previous")).unwrap();
    std::fs::write(repos.join("previous/bad.toml"), "not valid TOML =").unwrap();
    let file = repos.join("example--widgets.toml");
    std::fs::write(&path, &main).unwrap();
    std::fs::write(&file, format!("repo = \"example/widgets\"\n{body}")).unwrap();
    let (whole, old) = Config::load_with_file(&path).unwrap();
    assert_eq!(whole.repos["example/widgets"], before);
    assert_eq!(whole.pipelines, original.pipelines);
    assert_eq!(whole.host_order, original.host_order);
    assert_eq!(whole.role_order, original.role_order);
    let split_main = full.replace("base_branch = \"main\"\n", "");
    std::fs::write(&path, split_main).unwrap();
    std::fs::write(
        &file,
        "repo = \"example/widgets\"\nbase_branch = \"main\"\n",
    )
    .unwrap();
    let (split, same) = Config::load_with_file(&path).unwrap();
    assert_eq!(split.repos["example/widgets"], before);
    assert!(crate::config::diff::changes(&old, &same).is_empty());
    std::fs::write(
        &file,
        "repo = \"example/widgets\"\nbase_branch = \"next\"\n",
    )
    .unwrap();
    let (changed, new) = Config::load_with_file(&path).unwrap();
    assert_eq!(changed.repos["example/widgets"].base_branch, "next");
    assert_eq!(
        crate::config::diff::changes(&same, &new)[0].key,
        "repos.\"example/widgets\".base_branch"
    );
    assert_eq!(crate::config::diff::read_live(&path).unwrap(), new);
    // A reparse for an operating setting must retain the joined repo.
    let reparsed = Config::parse(&changed.file.0, &changed.file.1).unwrap();
    assert_eq!(reparsed.repos["example/widgets"].base_branch, "next");
}

#[test]
fn conflicts_bad_names_and_file_order_are_reported() {
    let dir = crate::testing::TempDir::new("repos-d", "errors");
    let path = dir.path().join("yard.toml");
    std::fs::write(&path, testing::full("yard.db")).unwrap();
    let repos = dir.path().join("repos.d");
    std::fs::create_dir(&repos).unwrap();
    let file = repos.join("example--widgets.toml");
    std::fs::write(
        &file,
        "repo = \"example/widgets\"\nbase_branch = \"next\"\n",
    )
    .unwrap();
    let error = Config::load(&path).unwrap_err().to_string();
    for part in ["base_branch", "yard.toml", "example--widgets.toml"] {
        assert!(error.contains(part), "{error}");
    }
    std::fs::write(&file, "repo = \"other/widgets\"\n").unwrap();
    let error = Config::load(&path).unwrap_err().to_string();
    assert!(
        error.contains("example--widgets.toml") && error.contains("other/widgets"),
        "{error}"
    );
    std::fs::write(repos.join("aaa.toml"), "repo = 42\n").unwrap();
    let error = Config::load(&path).unwrap_err().to_string();
    assert!(
        error.contains("aaa.toml") && error.contains("repo"),
        "{error}"
    );
}
