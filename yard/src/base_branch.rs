//! The base branch a command that names a repo reads: the repo's
//! `base_branch` from the config, never a branch name fixed in the code.

use crate::cli::{CliError, ImportCommand};
use crate::config::Config;
use crate::import::ImportError;
use crate::ports::github::live::{LiveGitHub, TokenCache};

/// The base branch `yard import github` builds its GitHub port with: the
/// imported repo's. A repo the config does not name is refused, as the
/// import itself would refuse it.
pub fn import(config: &Config, command: &ImportCommand) -> Result<String, ImportError> {
    let ImportCommand::Github { repo, .. } = command;
    config
        .repos
        .get(repo)
        .map(|settings| settings.base_branch.clone())
        .ok_or_else(|| ImportError::Refused(format!("repo {repo} is not in the config")))
}

/// The GitHub port `yard import github` reads through, opened against the
/// imported repo's base branch ([`import`]).
pub fn import_port(
    config: &Config,
    command: &ImportCommand,
    tokens: &TokenCache,
) -> Result<LiveGitHub, CliError> {
    Ok(crate::cli::live_github(
        config,
        &import(config, command)?,
        tokens,
    )?)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::config::testing;

    fn develop(base: &Path) -> Config {
        let text = testing::full("yard.db").replacen(
            "base_branch = \"main\"",
            "base_branch = \"develop\"",
            1,
        );
        Config::parse(&text, base).unwrap()
    }

    fn github(repo: &str) -> ImportCommand {
        ImportCommand::Github {
            repo: repo.to_string(),
            parks: None,
            dry_run: true,
            by: None,
        }
    }

    #[test]
    fn import_reads_the_repos_base_branch() {
        let scratch = crate::testing::TempDir::new("base-branch", "reads");
        let config = develop(scratch.path());
        assert_eq!(config.repos["example/widgets"].base_branch, "develop");
        assert_eq!(
            import(&config, &github("example/widgets")).unwrap(),
            "develop"
        );
    }

    /// The port the server builds for `yard import github` on a repo whose
    /// base is `develop` reads `develop`'s head, not `main`'s: seen in the
    /// request it sends to a local stand-in for GitHub.
    #[test]
    fn import_port_reads_develops_head_not_mains() {
        use crate::ports::github::GitHub;
        // The store opens under this dir, so the dir lives for the whole test.
        let scratch = crate::testing::TempDir::new("base-branch", "develops-head");
        use crate::ports::github::live::stub::{Stub, reply};
        use crate::ports::github::live::tests::key_file;
        let stub = Stub::serve(|line| match line {
            "GET /repos/example/widgets/installation" => reply(
                "",
                200,
                r#"{"id": 42, "app_id": 1, "app_slug": "agents", "account": {"login": "example"}}"#,
            ),
            "POST /app/installations/42/access_tokens" => reply(
                "",
                201,
                r#"{"token": "tok-1", "expires_at": "2099-12-01T13:00:00Z"}"#,
            ),
            "GET /repos/example/widgets/commits/develop/status?per_page=1" => {
                reply("", 200, r#"{"sha": "d1"}"#)
            }
            other => reply("", 404, &format!("unexpected `{other}`")),
        });
        let key = key_file("base-branch-import");
        let text = testing::full("yard.db")
            .replacen("base_branch = \"main\"", "base_branch = \"develop\"", 1)
            .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1)
            .replacen("\"keys/reviewer.pem\"", &format!("{key:?}"), 1)
            .replacen(
                "api = \"https://api.github.com\"",
                &format!("api = {:?}", stub.url),
                1,
            );
        let config = Config::parse(&text, scratch.path()).unwrap();
        assert_eq!(config.github.as_ref().unwrap().api, stub.url);
        // Checked before the store opens: a shared path such as
        // `/tmp/yard.db` can hold a migration this build does not know.
        let database = scratch.path().join("yard.db");
        assert_eq!(config.database, database);
        assert!(!database.exists(), "the store is not this test's own");
        let port =
            import_port(&config, &github("example/widgets"), &TokenCache::default()).unwrap();
        assert!(database.exists(), "the port opened its store elsewhere");
        let head = port.base_head("example/widgets").unwrap().unwrap();
        assert_eq!(head.0, "d1", "{:?}", stub.lines());
        assert!(
            stub.lines().iter().all(|line| !line.contains("/main/")),
            "{:?}",
            stub.lines()
        );
    }

    #[test]
    fn import_of_a_repo_not_in_the_config_is_refused() {
        let scratch = crate::testing::TempDir::new("base-branch", "refused");
        let error = import(&develop(scratch.path()), &github("example/nothing")).unwrap_err();
        assert!(error.to_string().contains("not in the config"), "{error}");
    }

    /// Every literal `"main"` in the crate's code outside its tests, with
    /// why each is not a repo's base branch read in place of the config's.
    /// A new one fails here: read the repo's `base_branch` instead, or add
    /// it with its reason.
    const ALLOWED: &[(&str, &str, &str)] = &[
        // The adapter's default; every caller with a repo sets `main`.
        (
            "ports/git/live/plumbing.rs",
            "main: \"main\".to_string()",
            "default",
        ),
        // `live_ports` with no ticket, or one in a repo the config does not
        // name: nothing runs that reads the base branch.
        (
            "cli/live.rs",
            "base_branch: \"main\".to_string()",
            "default",
        ),
        // The worker's config with no repo's settings: each order brings
        // its own base branch.
        (
            "worker/config.rs",
            "base_branch: \"main\".to_string()",
            "default",
        ),
        // Removing a worktree reads no base branch, and the repo may have
        // left the config.
        (
            "service/workers.rs",
            "base_branch: \"main\".to_string()",
            "unread",
        ),
        // The merge repair event's payload key names a commit, not a branch.
        (
            "conductor/drive/steps.rs",
            "start.payload[\"main\"]",
            "event payload key",
        ),
        // SQLite's main database, not a branch.
        ("store/search.rs", "*db != \"main\"", "database"),
        (
            "store/work.rs",
            "context.database_name == Some(\"main\")",
            "database",
        ),
        ("store/work.rs", "c\"main\",", "database"),
        // The red-main hold's and condition's kind, not a branch.
        (
            "store/tickets.rs",
            "HOLD_MAIN: &str = \"main\"",
            "hold kind",
        ),
        ("store/conditions.rs", "\"main\" |", "condition kind"),
        ("store/conditions.rs", "\"main\" =>", "condition kind"),
        // The same kind, in the names of a ticket's repo's wait conditions.
        (
            "store/factory.rs",
            "[\"github\", \"main\", \"release\"",
            "condition kind",
        ),
        // The `[alerts] main` key's name and its lookup: a condition kind
        // routed by config, not a branch.
        ("config/routes.rs", "(\"main\", &self.main)", "config key"),
        (
            "config/routes.rs",
            "\"main\" => return Some(of_repo(&self.main,",
            "config key",
        ),
        // The activity feed's lane label for yardd's own changes.
        (
            "service/console/activity.rs",
            "yardd(change.at, \"main\"",
            "label",
        ),
        // The same label for a fix passing a hold.
        (
            "service/console/activity.rs",
            "(HOLD_PASSED, \"main\", false)",
            "label",
        ),
        // The first word of the `main:<owner>/<name>:green:<sha>` trigger;
        // the branch it waits on is the repo's `base_branch`.
        (
            "store/commitments.rs",
            "(Some(\"main\"), (Some(\"green\")",
            "trigger word",
        ),
    ];

    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if name != "tests" && name != "testing" {
                    rust_files(&path, out);
                }
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") && name != "testing.rs" {
                out.push(path);
            }
        }
    }

    #[test]
    fn no_other_literal_main_is_used_as_a_branch() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut found = Vec::new();
        for file in files {
            let relative = file
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .to_string();
            let text = fs::read_to_string(&file).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            for (n, line) in lines.iter().enumerate() {
                // The rest of the file is a test module.
                let next = lines.get(n + 1).map_or("", |next| next.trim_start());
                if line.trim() == "#[cfg(test)]" && next.contains("mod ") {
                    break;
                }
                let code = line.split("//").next().unwrap_or_default();
                if !code.contains("\"main\"") || relative == "base_branch.rs" {
                    continue;
                }
                let allowed = ALLOWED
                    .iter()
                    .any(|(path, text, _)| relative == *path && code.contains(text));
                if !allowed {
                    found.push(format!("src/{relative}:{}: {}", n + 1, line.trim()));
                }
            }
        }
        assert!(
            found.is_empty(),
            "literal \"main\" as a branch:\n{}",
            found.join("\n")
        );
    }
}
