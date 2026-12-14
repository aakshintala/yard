//! `[roles] authority` and `authority_max_bytes`: the one file every brief
//! carries whole before the charter, which only the owner changes, and the
//! `## May decide` section every charter holds (`docs/design/roles.md`,
//! section 1).

use std::path::{Path, PathBuf};

/// The keys of `[roles]` this module reads out of it.
pub const AUTHORITY_KEYS: [&str; 2] = ["authority", "authority_max_bytes"];

/// The default `[roles] authority_max_bytes`.
pub const DEFAULT_AUTHORITY_MAX_BYTES: usize = 6000;

/// The authority part's heading, as a brief renders it.
pub const AUTHORITY_TITLE: &str = "Authority";

/// The bytes a brief wraps the authority file in: its heading and the
/// blank line after it.
pub const AUTHORITY_WRAP_BYTES: usize = "## Authority\n\n".len() + "\n\n".len();

/// The heading of the charter's section only the owner changes.
pub const MAY_DECIDE: &str = "## May decide";

/// Whether `charter` holds the `## May decide` section's heading.
pub fn has_may_decide(charter: &str) -> bool {
    charter.lines().any(|line| line.trim_end() == MAY_DECIDE)
}

/// `[roles] authority` and `authority_max_bytes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    /// The file, resolved against the config file's directory. Required
    /// once a role has a charter.
    pub path: Option<PathBuf>,
    /// Config load fails when the file with its heading is larger.
    pub max_bytes: usize,
}

impl Default for Authority {
    fn default() -> Authority {
        Authority {
            path: None,
            max_bytes: DEFAULT_AUTHORITY_MAX_BYTES,
        }
    }
}

/// Take `[roles] authority` and `authority_max_bytes` out of the file's
/// `[roles]` table, so the rest deserializes as the roles' tables; with
/// whether it had either.
pub(super) fn take(table: &mut toml::Table) -> Result<(Authority, bool), toml::de::Error> {
    let mut authority = Authority::default();
    let Some(toml::Value::Table(roles)) = table.get_mut("roles") else {
        return Ok((authority, false));
    };
    let given = AUTHORITY_KEYS.iter().any(|key| roles.contains_key(*key));
    match roles.remove("authority") {
        Some(toml::Value::String(path)) => authority.path = Some(PathBuf::from(path)),
        Some(_) => {
            return Err(serde::de::Error::custom(
                "[roles] authority is the authority file's path, a string",
            ));
        }
        None => {}
    }
    match roles.remove("authority_max_bytes") {
        Some(toml::Value::Integer(bytes)) if bytes >= 1 => authority.max_bytes = bytes as usize,
        Some(_) => {
            return Err(serde::de::Error::custom(
                "[roles] authority_max_bytes is a whole number of bytes, at least 1",
            ));
        }
        None => {}
    }
    Ok((authority, given))
}

impl Authority {
    /// Why the file does not hold, if it does not: unset while `charted`
    /// names a role with a charter, missing, or over the cap.
    pub(super) fn check(&self, charted: Option<&str>) -> Result<(), String> {
        let Some(path) = &self.path else {
            return match charted {
                Some(role) => Err(format!(
                    "[roles] authority is not set, and role {role} has a charter: every brief \
                     carries the authority file whole before the charter (docs/design/roles.md, \
                     section 1)"
                )),
                None => Ok(()),
            };
        };
        let size = std::fs::metadata(path)
            .map_err(|error| format!("[roles] authority {}: {error}", path.display()))?
            .len();
        if size + AUTHORITY_WRAP_BYTES as u64 > self.max_bytes as u64 {
            return Err(format!(
                "[roles] authority {} is {size} bytes, and with the {AUTHORITY_WRAP_BYTES} \
                 bytes of its heading more than authority_max_bytes {}",
                path.display(),
                self.max_bytes
            ));
        }
        Ok(())
    }

    /// The file's text, read now, so an owner's edit is in the next brief.
    pub fn read(&self) -> Result<String, String> {
        let path = self.path.as_deref().ok_or("[roles] authority is not set")?;
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Whether `path` is the authority file: the same path, or another name
    /// of the same file (a link).
    pub fn is(&self, path: &Path) -> bool {
        self.path.as_deref().is_some_and(|own| same_file(own, path))
    }

    /// Why role `name`'s charter `path` may not be the authority file, if it
    /// is: the file only the owner changes cannot be a charter, which a
    /// ratified decision changes.
    pub(super) fn clash(&self, name: &str, path: &Path) -> Option<String> {
        self.is(path).then(|| {
            format!(
                "[roles.{name}] charter {} is the authority file: the authority file is changed \
                 only by the owner, a charter by a team decision (docs/design/roles.md, \
                 section 1)",
                path.display()
            )
        })
    }
}

/// Whether `a` and `b` are one file: the same canonical path, or on Unix
/// the same device and inode, which a hard link is and a path is not.
fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(x), Ok(y)) = (a.canonicalize(), b.canonicalize()) else {
        return a == b;
    };
    if x == y {
        return true;
    }
    #[cfg(unix)]
    if let (Ok(x), Ok(y)) = (std::fs::metadata(&x), std::fs::metadata(&y)) {
        use std::os::unix::fs::MetadataExt;
        return (x.dev(), x.ino()) == (y.dev(), y.ino());
    }
    false
}

/// Why `charter`, role `name`'s charter text, does not hold the section
/// only the owner changes, if it does not.
pub(super) fn may_decide_fault(name: &str, path: &Path, charter: &str) -> Option<String> {
    (!has_may_decide(charter)).then(|| {
        format!(
            "[roles.{name}] charter {} has no {MAY_DECIDE:?} section: the owner's part of a \
             charter is required (docs/design/roles.md, section 1)",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Config, testing};

    /// A config whose coordinator has a charter of `charter`, with `roles`
    /// as the `[roles]` table's keys.
    fn load(dir: &std::path::Path, charter: &str, roles: &str) -> Result<Config, String> {
        std::fs::write(dir.join("charter.md"), charter).unwrap();
        let text = format!(
            "{}\n[roles]\n{roles}\n[roles.coordinator]\ncharter = \"charter.md\"\n",
            testing::text("yard.db")
        );
        Config::parse(&text, dir).map_err(|error| error.to_string())
    }

    #[test]
    fn the_authority_file_loads_and_fails_load_when_unset_missing_or_over_its_cap() {
        let dir = crate::testing::TempDir::new("authority", "load");
        let charter = format!("# Coordinator\n{}", testing::MAY_DECIDE);
        let file = testing::authority_file(dir.path());
        let size = std::fs::metadata(&file).unwrap().len() as usize;
        let named = "authority = \"authority.md\"\n";
        let config = load(dir.path(), &charter, named).unwrap();
        assert_eq!(config.authority.path, Some(file.clone()));
        assert_eq!(config.authority.max_bytes, 6000);
        assert_eq!(config.role("coordinator").authority_max_bytes, 6000);
        let error = load(dir.path(), &charter, "").unwrap_err();
        assert!(error.contains("[roles] authority is not set"), "{error}");
        let missing = "authority = \"gone.md\"\n";
        let error = load(dir.path(), &charter, missing).unwrap_err();
        assert!(error.contains("gone.md"), "{error}");
        // The cap holds the file and its heading.
        let exact = format!(
            "{named}authority_max_bytes = {}\n",
            size + super::AUTHORITY_WRAP_BYTES
        );
        load(dir.path(), &charter, &exact).unwrap();
        let over = format!(
            "{named}authority_max_bytes = {}\n",
            size + super::AUTHORITY_WRAP_BYTES - 1
        );
        let error = load(dir.path(), &charter, &over).unwrap_err();
        assert!(error.contains("more than authority_max_bytes"), "{error}");
        // Its budget counts in each role's brief sum.
        let past = format!("{named}authority_max_bytes = 20000\n");
        let error = load(dir.path(), &charter, &past).unwrap_err();
        assert!(error.contains("authority_max_bytes 20000"), "{error}");
        assert!(error.contains("more than brief_max_bytes"), "{error}");
    }

    #[test]
    fn a_charter_with_no_may_decide_section_fails_load_naming_the_role() {
        let dir = crate::testing::TempDir::new("authority", "may-decide");
        testing::authority_file(dir.path());
        let named = "authority = \"authority.md\"\n";
        let error = load(dir.path(), "# Coordinator\n\n## Decide\n", named).unwrap_err();
        assert!(
            error.contains("[roles.coordinator]") && error.contains("## May decide"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_charter_that_is_the_authority_file_by_a_hard_link_fails_load() {
        let dir = crate::testing::TempDir::new("authority", "hard-link");
        let file = testing::authority_file(dir.path());
        // The linked file passes the charter's own check, so only the link
        // is what fails.
        std::fs::write(&file, "## Kept for the owner\n\n## May decide\n").unwrap();
        std::fs::hard_link(&file, dir.path().join("charter.md")).unwrap();
        let text = format!(
            "{}\n[roles]\nauthority = \"authority.md\"\n\n[roles.coordinator]\n\
             charter = \"charter.md\"\n",
            testing::text("yard.db")
        );
        let error = Config::parse(&text, dir.path()).unwrap_err().to_string();
        assert!(error.contains("is the authority file"), "{error}");
    }
}
