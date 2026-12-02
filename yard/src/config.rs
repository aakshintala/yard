//! The config file: one TOML file naming the database, the repos yard serves,
//! the hosts and their caps, the GitHub Apps and the model per job kind.
//!
//! Unknown keys are an error, so a typo never silently falls back to a
//! default. A relative path is read against the config file's directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The store's database file.
    pub database: PathBuf,
    /// How long a conductor's claim lasts without renewal. It is renewed at
    /// every step, so it must outlast the longest job.
    #[serde(default = "default_lease_secs")]
    pub lease_secs: u64,
    /// The repos yard serves, by `owner/name`.
    pub repos: BTreeMap<String, Repo>,
    /// The hosts lanes run on, by name.
    pub hosts: BTreeMap<String, Host>,
    pub apps: Apps,
    pub models: Models,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repo {
    pub default_branch: String,
    /// The bare local check, run as a shell command in the worktree.
    pub check: String,
    /// Where the lane worktrees for this repo are made.
    pub worktree_root: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    /// How many lanes may run at once.
    pub lanes: u32,
    /// How many builds and checks may run at once, apart from lanes.
    pub builds: u32,
}

/// The two GitHub Apps: agents act through one, the review status is posted
/// through the other.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Apps {
    pub agents: App,
    pub reviewer: App,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub id: u64,
    /// The App's private key file. Read at use, never copied.
    pub key: PathBuf,
}

/// The model each kind of model job runs on. The check is not a model job.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Models {
    pub diagnose: Model,
    pub build: Model,
    pub review: Model,
    pub fix: Model,
    pub verify: Model,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub model: String,
    pub effort: Option<String>,
}

fn default_lease_secs() -> u64 {
    2 * 60 * 60
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("config {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
}

impl Config {
    /// Read and check the config file.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let base = path.parent().unwrap_or(Path::new(""));
        Config::parse(&text, base).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source: Box::new(source),
        })
    }

    /// Parse config text, reading relative paths against `base`.
    pub fn parse(text: &str, base: &Path) -> Result<Config, toml::de::Error> {
        let mut config: Config = toml::from_str(text)?;
        let resolve = |path: &mut PathBuf| *path = base.join(&*path);
        resolve(&mut config.database);
        for repo in config.repos.values_mut() {
            resolve(&mut repo.worktree_root);
        }
        resolve(&mut config.apps.agents.key);
        resolve(&mut config.apps.reviewer.key);
        Ok(config)
    }

    pub fn lease(&self) -> Duration {
        Duration::from_secs(self.lease_secs)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    /// A complete config whose database is `database`.
    pub(crate) fn text(database: &str) -> String {
        format!(
            r#"
database = "{database}"

[repos."example/widgets"]
default_branch = "main"
check = "cargo test"
worktree_root = "worktrees"

[hosts.lane-host]
lanes = 2
builds = 1

[apps.agents]
id = 1
key = "keys/agents.pem"

[apps.reviewer]
id = 2
key = "keys/reviewer.pem"

[models]
diagnose = {{ model = "model-a", effort = "high" }}
build = {{ model = "model-a" }}
review = {{ model = "model-b" }}
fix = {{ model = "model-a" }}
verify = {{ model = "model-b" }}
"#
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_config_parses_and_relative_paths_follow_the_file() {
        let config = Config::parse(&testing::text("yard.db"), Path::new("etc")).unwrap();
        assert_eq!(config.database, PathBuf::from("etc/yard.db"));
        assert_eq!(config.lease(), Duration::from_secs(7_200));
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.default_branch, "main");
        assert_eq!(repo.check, "cargo test");
        assert_eq!(repo.worktree_root, PathBuf::from("etc/worktrees"));
        assert_eq!(
            config.hosts["lane-host"],
            Host {
                lanes: 2,
                builds: 1
            }
        );
        assert_eq!(config.apps.reviewer.id, 2);
        assert_eq!(config.apps.agents.key, PathBuf::from("etc/keys/agents.pem"));
        assert_eq!(config.models.diagnose.effort.as_deref(), Some("high"));
        assert_eq!(config.models.review.model, "model-b");

        let absolute = Config::parse(&testing::text("/var/yard.db"), Path::new("etc")).unwrap();
        assert_eq!(absolute.database, PathBuf::from("/var/yard.db"));
    }

    #[test]
    fn an_unknown_key_is_an_error_at_any_depth() {
        let full = testing::text("yard.db");
        for (find, replace) in [
            ("database =", "databse = \"x\"\ndatabase ="),
            ("lanes = 2", "lanes = 2\nlane = 3"),
            ("id = 1", "id = 1\nsecret = \"x\""),
            ("[models]", "[models]\ncheck = { model = \"m\" }"),
            ("effort = \"high\"", "effrot = \"high\""),
        ] {
            let text = full.replacen(find, replace, 1);
            let error = Config::parse(&text, Path::new("")).unwrap_err();
            assert!(error.to_string().contains("unknown field"), "{error}");
        }
    }

    #[test]
    fn a_missing_key_is_an_error() {
        let text = testing::text("yard.db").replacen("check = \"cargo test\"\n", "", 1);
        let error = Config::parse(&text, Path::new("")).unwrap_err();
        assert!(
            error.to_string().contains("missing field `check`"),
            "{error}"
        );
    }

    #[test]
    fn load_names_the_file_it_could_not_read() {
        let error = Config::load(Path::new("no-such-dir/yard.toml")).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("config no-such-dir/yard.toml: ")
        );
    }
}
