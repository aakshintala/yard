//! `[repos.<name>] park_clean` and `park_clean_after` (repos.md, sections 2
//! and 5): which build directories an idle worktree loses, and how long a
//! park keeps them.

use std::path::{Component, Path};
use std::time::Duration;

use serde::{Deserialize, Deserializer};

/// The default `park_clean`: cargo's directory at the worktree's root.
pub fn default_park_clean() -> Vec<String> {
    vec!["target".to_string()]
}

/// How long a park keeps its build output: `park_clean_after`, read as
/// `<n>h` or `<n>d` and never zero. Default 24 hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkCleanAfter(pub Duration);

impl Default for ParkCleanAfter {
    fn default() -> Self {
        ParkCleanAfter(Duration::from_secs(24 * 60 * 60))
    }
}

impl<'de> Deserialize<'de> for ParkCleanAfter {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_after(&text).map_err(serde::de::Error::custom)
    }
}

/// `text` as a `park_clean_after`, with the key named in the refusal.
pub fn parse_after(text: &str) -> Result<ParkCleanAfter, String> {
    let ms = crate::cli::parse_since(text).map_err(|error| format!("park_clean_after: {error}"))?;
    Ok(ParkCleanAfter(Duration::from_millis(ms as u64)))
}

/// Refuses a `park_clean` entry that is not a plain path under the
/// worktree: absolute, empty, or with a `..` or `.` part.
pub fn check_park_clean(paths: &[String]) -> Result<(), String> {
    for path in paths {
        let parts: Vec<Component> = Path::new(path).components().collect();
        let plain = !parts.is_empty()
            && !path.starts_with('/')
            && !path.contains("..")
            && parts
                .iter()
                .all(|part| matches!(part, Component::Normal(_)));
        if !plain {
            return Err(format!(
                "park_clean: \"{path}\" is not a path inside the worktree: \
                 write a relative path with no `..`, such as \"target\""
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn parse(keys: &str) -> Result<Config, String> {
        let text = crate::config::testing::text("yard.db");
        let text = text.replacen(
            "check = \"cargo test\"\n",
            &format!("check = \"cargo test\"\n{keys}\n"),
            1,
        );
        Config::parse(&text, Path::new("")).map_err(|error| error.to_string())
    }

    /// Unset, a repo clears `target` a day after it parks; set, the keys
    /// load; an absolute or `..` path, or a bad or zero delay, is refused at
    /// load, naming the key.
    #[test]
    fn the_keys_load_with_defaults_and_refuse_a_bad_path_or_delay() {
        let config = parse("").unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.park_clean, ["target"]);
        assert_eq!(repo.park_clean_after.0, Duration::from_secs(24 * 3600));
        let config =
            parse("park_clean = [\"target\", \"app/target\"]\npark_clean_after = \"6h\"").unwrap();
        let repo = &config.repos["example/widgets"];
        assert_eq!(repo.park_clean, ["target", "app/target"]);
        assert_eq!(repo.park_clean_after.0, Duration::from_secs(6 * 3600));
        for bad in [
            "park_clean = [\"/tmp/target\"]",
            "park_clean = [\"../other/target\"]",
        ] {
            let error = parse(bad).unwrap_err();
            assert!(error.contains("park_clean"), "{error}");
        }
        for bad in [
            "park_clean_after = \"0h\"",
            "park_clean_after = \"6 hours\"",
        ] {
            let error = parse(bad).unwrap_err();
            assert!(error.contains("park_clean_after"), "{error}");
        }
    }

    #[test]
    fn a_relative_path_passes_and_an_absolute_or_dotted_one_is_refused() {
        let ok = ["target".to_string(), "app/target".to_string()];
        assert!(check_park_clean(&ok).is_ok());
        for bad in ["/target", "../target", "app/../../x", "", ".", "./target"] {
            let error = check_park_clean(&[bad.to_string()]).unwrap_err();
            assert!(error.contains("park_clean"), "{error}");
        }
    }

    #[test]
    fn a_duration_reads_hours_and_days_and_refuses_zero_or_junk() {
        assert_eq!(parse_after("6h").unwrap().0, Duration::from_secs(6 * 3600));
        assert_eq!(parse_after("2d").unwrap().0, Duration::from_secs(2 * 86400));
        for bad in ["0h", "6", "h", "six hours", "-1h"] {
            let error = parse_after(bad).unwrap_err();
            assert!(error.contains("park_clean_after"), "{error}");
        }
    }
}
