//! Read repo settings from `repos.d` beside the main config and join them
//! by key before the normal config validation and reload comparison.

use std::path::Path;

use super::ConfigError;

pub(super) fn join(text: &str, main: &Path, dir: &Path) -> Result<String, ConfigError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(text.to_owned()),
        Err(source) => {
            return Err(ConfigError::Read {
                path: dir.to_owned(),
                source,
            });
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| ConfigError::Read {
            path: dir.to_owned(),
            source,
        })?;
        let kind = entry.file_type().map_err(|source| ConfigError::Read {
            path: entry.path(),
            source,
        })?;
        if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "toml") {
            files.push(entry.path());
        }
    }
    files.sort();
    if files.is_empty() {
        return Ok(text.to_owned());
    }
    // Let the normal parser report malformed main files in their own context.
    let mut doc = match text.parse::<toml_edit::DocumentMut>() {
        Ok(doc) => doc,
        Err(_) => return Ok(text.to_owned()),
    };
    for file in files {
        let body = std::fs::read_to_string(&file).map_err(|source| ConfigError::Read {
            path: file.clone(),
            source,
        })?;
        let mut table: toml::Table = body.parse().map_err(|source| ConfigError::Parse {
            path: file.clone(),
            source: Box::new(source),
        })?;
        let name = table
            .remove("repo")
            .and_then(|v| v.as_str().map(str::to_owned))
            .ok_or_else(|| ConfigError::Roles {
                path: file.clone(),
                message: "repo must name an owner/name".into(),
            })?;
        let parts: Vec<_> = name.split('/').collect();
        if parts.len() != 2
            || parts.iter().any(|part| part.is_empty())
            || file.file_name().and_then(|n| n.to_str())
                != Some(format!("{}--{}.toml", parts[0], parts[1]).as_str())
        {
            return Err(ConfigError::Roles {
                path: file.clone(),
                message: format!("file name does not match repo {name:?}"),
            });
        }
        if doc.get("repos").is_none() {
            doc["repos"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        let repos = doc
            .get_mut("repos")
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(|| ConfigError::Roles {
                path: main.to_owned(),
                message: "repos must be a table".into(),
            })?;
        if !repos.contains_key(&name) {
            repos.insert(&name, toml_edit::Item::Table(toml_edit::Table::new()));
        }
        let repo = repos
            .get_mut(&name)
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(|| ConfigError::Roles {
                path: main.to_owned(),
                message: format!("repo {name:?} must be a table"),
            })?;
        for (key, value) in table {
            if repo.contains_key(&key) {
                return Err(ConfigError::Roles {
                    path: file.clone(),
                    message: format!(
                        "repo {name:?} key {key:?} is set in both {} and {}",
                        main.display(),
                        file.display()
                    ),
                });
            }
            let line = format!("value = {}", super::inline(&value));
            let mut parsed = line
                .parse::<toml_edit::DocumentMut>()
                .expect("inline TOML value");
            repo.insert(&key, parsed.remove("value").expect("value"));
        }
    }
    Ok(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, testing};

    #[test]
    fn whole_split_reload_and_refusals() {
        let scratch = crate::testing::TempDir::new("config", "repos_d");
        let dir = scratch.path();
        let main = dir.join("yard.toml");
        let folder = dir.join("repos.d");
        let file = folder.join("example--widgets.toml");
        let original = testing::full("yard.db");
        std::fs::write(&main, &original).unwrap();
        let before = Config::load(&main).unwrap(); // no folder
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(folder.join("previous")).unwrap();
        std::fs::write(folder.join("previous/invalid.toml"), "invalid = [").unwrap();
        let start = original.find("[repos.\"example/widgets\"]").unwrap();
        let end = original.find("[hosts.lane-host]").unwrap();
        let repo_body = &original[start + "[repos.\"example/widgets\"]".len()..end];
        let no_repo = format!("{}{}", &original[..start], &original[end..]);
        std::fs::write(&main, &no_repo).unwrap();
        std::fs::write(&file, format!("repo = \"example/widgets\"\n{repo_body}")).unwrap();
        let whole = Config::load(&main).unwrap();
        assert_eq!(before.repos, whole.repos);
        std::fs::write(&main, original.replace("base_branch = \"main\"", "")).unwrap();
        std::fs::write(
            &file,
            "repo = \"example/widgets\"\nbase_branch = \"main\"\n",
        )
        .unwrap();
        let (split, keys) = Config::load_with_file(&main).unwrap();
        assert_eq!(before.repos, split.repos);
        std::fs::write(
            &file,
            "repo = \"example/widgets\"\nbase_branch = \"other\"\n",
        )
        .unwrap();
        let (changed, new_keys) = Config::load_with_file(&main).unwrap();
        assert_eq!(changed.repos["example/widgets"].base_branch, "other");
        assert_ne!(keys, new_keys);
        std::fs::write(&main, &original).unwrap();
        let error = Config::load(&main).unwrap_err().to_string();
        assert!(
            error.contains("base_branch")
                && error.contains("yard.toml")
                && error.contains("example--widgets.toml"),
            "{error}"
        );
        std::fs::write(&file, "repo = \"other/widgets\"\n").unwrap();
        assert!(
            Config::load(&main)
                .unwrap_err()
                .to_string()
                .contains("file name does not match")
        );
        std::fs::write(&file, "repo = \"example/widgets\"\nunknown_key = 1\n").unwrap();
        assert!(Config::load(&main).is_err());
    }

    #[test]
    fn name_order_and_inline_tables() {
        let scratch = crate::testing::TempDir::new("config", "repos_order");
        let dir = scratch.path();
        std::fs::write(dir.join("z--r.toml"), "repo = \"wrong/name\"").unwrap();
        std::fs::write(dir.join("a--r.toml"), "repo = \"also/wrong\"").unwrap();
        let error = join(
            "[repos]\n\"o/r\" = { check = 'a' }\n",
            Path::new("yard.toml"),
            dir,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("a--r.toml"), "{error}");
        std::fs::remove_file(dir.join("a--r.toml")).unwrap();
        std::fs::remove_file(dir.join("z--r.toml")).unwrap();
        std::fs::write(
            dir.join("o--r.toml"),
            "repo = \"o/r\"\nbase_branch = 'main'",
        )
        .unwrap();
        let result = join(
            "[repos]\n\"o/r\" = { check = 'a' }\n",
            Path::new("yard.toml"),
            dir,
        )
        .unwrap();
        let parsed: toml::Table = result.parse().unwrap();
        assert_eq!(parsed["repos"]["o/r"]["base_branch"].as_str(), Some("main"));
    }
}
