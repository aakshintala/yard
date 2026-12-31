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
fn policy_settings_load_only_when_they_can_be_enforced() {
    let dir = crate::testing::TempDir::new("repos-d", "policy");
    let full = testing::full("yard.db") + super::PIPELINE_LINT;
    let parse = |policy: &str| {
        let base = full.replace("added_checks = []\n", "");
        let source = if policy.contains("required_checks =") {
            base.replace("required_checks = [\"ci\"]\n", "")
        } else {
            base
        };
        let text = source.replace(
            "[repos.\"example/widgets\"]\n",
            &format!("[repos.\"example/widgets\"]\n{policy}\n"),
        );
        Config::parse(&text, dir.path())
    };
    let config = parse("added_checks = [{ name = \"extra\", decision = \"D-1-1\" }]\nmerge_approval = \"none\"\non = true").unwrap();
    assert_eq!(
        config.repos["example/widgets"].all_required_checks(),
        ["ci", "extra"]
    );
    for (policy, expected) in [
        ("review = \"different\"", "cannot carry it out yet"),
        ("review = \"prefer_different\"", "cannot carry it out yet"),
        ("review = \"off\"", "cannot carry it out yet"),
        ("merge_approval = \"owner\"", "cannot carry it out yet"),
        ("on = false", "cannot carry it out yet"),
        ("review = \"bad\"", "review must be"),
        ("merge_approval = \"bad\"", "merge_approval must be"),
        (
            "added_checks = [{ name = \" \", decision = \"D-1-1\" }]",
            "added_checks",
        ),
        (
            "added_checks = [{ name = \"x\", decision = \"D-1-1\" }, { name = \"x\", decision = \"D-1-2\" }]",
            "added_checks",
        ),
        (
            "required_checks = [\"x\"]\nadded_checks = [{ name = \"x\", decision = \"D-1-1\" }]",
            "added_checks",
        ),
        ("added_checks = [{ name = \"x\" }]", "decision"),
        (
            "ci_verdict = \"strict\"\nadded_checks = [{ name = \"x\", decision = \"D-1-1\" }]",
            "added_checks",
        ),
    ] {
        let error = parse(policy).unwrap_err().to_string();
        assert!(error.contains(expected), "{policy}: {error}");
    }
}

#[test]
fn no_ci_refuses_incompatible_settings_and_yards_own_repo() {
    let dir = crate::testing::TempDir::new("repos-d", "no-ci");
    let base = (testing::full("yard.db") + super::PIPELINE_LINT)
        .replace("required_checks = [\"ci\"]\n", "")
        .replace("added_checks = []\n", "");
    let config = |policy: &str| {
        base.replace(
            "[repos.\"example/widgets\"]\n",
            &format!("[repos.\"example/widgets\"]\nno_ci = true\n{policy}\n"),
        )
    };
    let good = config("");
    assert!(Config::parse(&good, dir.path()).unwrap().repos["example/widgets"].no_ci);
    for policy in [
        "required_checks = [\"ci\"]",
        "added_checks = [{ name = \"ci\", decision = \"D-1-1\" }]",
        "ci_verdict = \"strict\"",
    ] {
        let error = Config::parse(&config(policy), dir.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("no_ci"), "{policy}: {error}");
    }
    let tools = format!("{good}\n[tools]\nrepo = \"example/widgets\"\n");
    assert!(Config::parse(&tools, dir.path()).unwrap().repos["example/widgets"].no_ci);
    let own = good.replace("[service]\n", "[service]\nown_repo = \"example/widgets\"\n");
    let error = Config::parse(&own, dir.path()).unwrap_err().to_string();
    assert!(error.contains("`no_ci` on example/widgets: yard deploys itself from it, and picks a commit by its finished CI run"), "{error}");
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
