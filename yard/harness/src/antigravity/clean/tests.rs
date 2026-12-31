use super::*;
use std::path::PathBuf;

struct Made(PathBuf);

impl Made {
    fn new(name: &str) -> Made {
        let dir = crate::hermetic::temp_path(&format!("agy-clean-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("home")).unwrap();
        fs::create_dir_all(dir.join("repo/.git")).unwrap();
        fs::create_dir_all(dir.join("repo/roles/activation")).unwrap();
        Made(dir)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn check(&self) -> Result<(), String> {
        check(&self.0.join("home"), &self.0.join("repo/roles/activation"))
    }

    /// The check fails and names `path`, then passes with `path` gone.
    fn refused(&self, path: &str) {
        let error = self.check().unwrap_err();
        let full = self.0.join(path);
        assert!(
            error.contains(&format!("load {} into", full.display())),
            "{error}"
        );
        assert!(error.contains("move it, or give the role its own account"));
        if fs::symlink_metadata(&full).unwrap().is_dir() {
            fs::remove_dir_all(full).unwrap();
        } else {
            fs::remove_file(full).unwrap();
        }
        assert_eq!(self.check(), Ok(()), "without {path}");
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_clean_home_starts_and_each_listed_path_stops_it_and_is_named() {
    let made = Made::new("listed");
    assert_eq!(made.check(), Ok(()));
    // An empty folder passes; the login file is never looked at.
    fs::create_dir_all(made.0.join("home/.gemini/skills")).unwrap();
    made.write(
        "home/.gemini/antigravity-cli/antigravity-oauth-token-unified",
        "x",
    );
    assert_eq!(made.check(), Ok(()));
    for path in [
        "home/.gemini/AGENTS.md",
        "home/.gemini/GEMINI.md",
        "home/.gemini/antigravity-cli/settings.json",
    ] {
        made.write(path, "");
        made.refused(path);
    }
    for dir in [
        "home/.gemini/skills",
        "home/.gemini/antigravity-cli/skills",
        "home/.gemini/antigravity-cli/plugins",
        "home/.agents/skills",
    ] {
        made.write(&format!("{dir}/one"), "");
        made.refused(dir);
    }
}

#[test]
fn each_file_agy_writes_passes_as_written_and_stops_the_start_changed() {
    let made = Made::new("written");
    let config = "home/.gemini/config";
    let project =
        r#"{"id":"a","name":"n","projectResources":{"resources":[{"folderUri":"file:///w"}]}}"#;
    fs::create_dir_all(made.0.join(config).join("plugins")).unwrap();
    for (name, allowed, changed) in [
        ("mcp_config.json", "", r#"{"mcpServers":{"a":{}}}"#),
        ("mcp_config.json", r#"{"mcpServers":{}}"#, "not json"),
        (".migrated", "", "x"),
        (
            "projects/a.json",
            project,
            r#"{"id":"a","name":"n","projectResources":{"resources":[{"gitFolder":{}}]}}"#,
        ),
        (
            "projects/default-cli-project.json",
            r#"{"id":"d","name":"CLI Project","projectResources":{}}"#,
            r#"{"id":"d","rules":[]}"#,
        ),
        (
            "config.json",
            r#"{"plugins":{"swarm":{"enabled":true}}}"#,
            r#"{"plugins":{"other":{}}}"#,
        ),
        (
            "config.json",
            r#"{"plugins":{}}"#,
            r#"{"plugins":{},"hooks":{}}"#,
        ),
    ] {
        let path = format!("{config}/{name}");
        made.write(&path, allowed);
        assert_eq!(made.check(), Ok(()), "{name}: {allowed}");
        made.write(&path, changed);
        made.refused(&path);
    }
    made.write(&format!("{config}/plugins/one"), "");
    made.refused(&format!("{config}/plugins"));
    made.write(&format!("{config}/unknown"), "");
    made.refused(&format!("{config}/unknown"));
    made.write("elsewhere", "");
    let link = format!("{config}/.migrated");
    let _ = fs::remove_file(made.0.join(&link));
    std::os::unix::fs::symlink(made.0.join("elsewhere"), made.0.join(&link)).unwrap();
    made.refused(&link);
}

#[test]
fn the_workspace_is_checked_up_to_its_repository_root() {
    let made = Made::new("workspace");
    // Above the repository root is not the workspace.
    made.write("AGENTS.md", "");
    assert_eq!(made.check(), Ok(()));
    for name in WORKSPACE {
        for dir in ["repo", "repo/roles/activation"] {
            let path = format!("{dir}/{name}");
            made.write(&path, "");
            made.refused(&path);
            // `.gemini` alone is fine.
        }
    }
}
