//! The base branch a command that names a repo reads: the repo's
//! `base_branch` from the config, never a branch name fixed in the code.

use crate::cli::{CliError, ImportCommand};
use crate::config::Config;
use crate::import::ImportError;
use crate::ports::github::live::{LiveGitHub, TokenCache};

/// The base branch `yard import github` builds its GitHub port with: the
/// imported repo's. A repo the config does not name is refused, as the
/// import itself would refuse it.
pub(crate) fn import(config: &Config, command: &ImportCommand) -> Result<String, ImportError> {
    let ImportCommand::Github { repo, .. } = command;
    config
        .repos
        .get(repo)
        .map(|settings| settings.base_branch.clone())
        .ok_or_else(|| ImportError::Refused(format!("repo {repo} is not in the config")))
}

/// The GitHub port `yard import github` reads through, opened against the
/// imported repo's base branch ([`import`]).
pub(crate) fn import_port(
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
    use std::path::Path;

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
                r#"{"id": 42, "app_id": 1, "app_slug": "agents", "permissions": {"contents": "write"}, "account": {"login": "example"}}"#,
            ),
            "POST /app/installations/42/access_tokens" => reply(
                "",
                201,
                r#"{"token": "tok-1", "expires_at": "2099-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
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

    /// The source scan runs against the checkout, not the compiled binary's path.
    #[test]
    fn no_other_literal_main_is_used_as_a_branch() {
        let status = crate::testing::command("python3")
            .arg("yard/scripts/literal-main.py")
            .current_dir("..")
            .status()
            .unwrap();
        assert!(status.success(), "literal-main source scan failed");
    }

    #[test]
    fn literal_main_check_rejects_the_checked_out_source() {
        let status = crate::testing::command("python3")
            .args(["-B", "scripts/test_literal_main.py"])
            .status()
            .unwrap();
        assert!(status.success(), "literal-main regression tests failed");
    }
}
