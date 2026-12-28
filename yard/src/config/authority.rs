//! `[roles] authority` and `authority_max_bytes`: the one file every brief
//! carries whole before the charter, which only the owner changes, and the
//! `## May decide` section every charter holds (`docs/design/roles.md`,
//! section 1). Also `[roles] auto_mode_rules`, the owner's other file, read
//! out here beside it; what it must hold is `auto_mode.rs`'s.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{CHARTER_WRAP_BYTES, PREAMBLE_MAX_BYTES, Role};

/// The keys of `[roles]` this module reads out of it.
pub(crate) const AUTHORITY_KEYS: [&str; 3] =
    ["authority", "authority_max_bytes", "auto_mode_rules"];

/// The default `[roles] authority_max_bytes`.
pub(crate) const DEFAULT_AUTHORITY_MAX_BYTES: usize = 6000;

/// The most characters the part of a brief every session of a role shares
/// may have: `briefs/activation.md`, the authority file and the charter.
pub(crate) const FIXED_PART_MAX_CHARS: usize = 10_000;

/// The fixed part's size for these two files, `briefs/activation.md` counted
/// at its own limit.
pub(crate) fn fixed_part_chars(authority: &str, charter: &str) -> usize {
    PREAMBLE_MAX_BYTES
        + authority.chars().count()
        + AUTHORITY_WRAP_BYTES
        + charter.chars().count()
        + CHARTER_WRAP_BYTES
}

/// Why `charter` is too long beside `authority` for role `name`, if it is.
pub(crate) fn fixed_part_fault(name: &str, authority: &str, charter: &str) -> Option<String> {
    let chars = fixed_part_chars(authority, charter);
    (chars > FIXED_PART_MAX_CHARS).then(|| {
        format!(
            "[roles.{name}]: the authority file and the charter leave the fixed part of its \
             brief at {chars} characters, more than {FIXED_PART_MAX_CHARS}: the two may have \
             {} between them",
            FIXED_PART_MAX_CHARS - fixed_part_chars("", "")
        )
    })
}

/// The serde default of a role's `authority_max_bytes`.
pub(super) fn default_max_bytes() -> usize {
    DEFAULT_AUTHORITY_MAX_BYTES
}

/// Whether `name` is a key of `[roles]` and not a role's name.
pub(super) fn is_key(name: &str) -> bool {
    AUTHORITY_KEYS.contains(&name)
        || super::STANDUP_KEYS.contains(&name)
        || super::sweep::SWEEP_KEYS.contains(&name)
}

/// The authority part's heading, as a brief renders it.
pub(crate) const AUTHORITY_TITLE: &str = "Authority";

/// The bytes a brief wraps the authority file in: its heading and the
/// blank line after it.
pub(crate) const AUTHORITY_WRAP_BYTES: usize = "## Authority\n\n".len() + "\n\n".len();

/// The heading of the charter's section only the owner changes.
pub(crate) const MAY_DECIDE: &str = "## May decide";

/// Whether `charter` holds the `## May decide` section's heading.
pub(crate) fn has_may_decide(charter: &str) -> bool {
    charter.lines().any(|line| line.trim_end() == MAY_DECIDE)
}

/// `[roles] authority` and `authority_max_bytes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Authority {
    /// The file, resolved against the config file's directory. Required
    /// once a role has a charter.
    pub(crate) path: Option<PathBuf>,
    /// Config load fails when the file with its heading is larger.
    pub(crate) max_bytes: usize,
    /// `[roles] auto_mode_rules`: the owner's Claude Code `autoMode` rules
    /// every activation's reviewer gets (`auto_mode.rs`), resolved against
    /// the config file's directory. Required once a role can activate.
    pub(crate) auto_mode_rules: Option<PathBuf>,
}

impl Default for Authority {
    fn default() -> Authority {
        Authority {
            path: None,
            max_bytes: DEFAULT_AUTHORITY_MAX_BYTES,
            auto_mode_rules: None,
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
    match roles.remove("auto_mode_rules") {
        Some(toml::Value::String(path)) => authority.auto_mode_rules = Some(PathBuf::from(path)),
        Some(_) => {
            return Err(serde::de::Error::custom(
                "[roles] auto_mode_rules is the auto-mode rules file's path, a string",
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
        // Read as text, as a brief does: a directory or non-UTF-8 file fails
        // here, not in every role's brief.
        let size = std::fs::read_to_string(path)
            .map_err(|error| format!("[roles] authority {}: {error}", path.display()))?
            .len();
        if size + AUTHORITY_WRAP_BYTES > self.max_bytes {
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
    pub(crate) fn read(&self) -> Result<String, String> {
        let path = self.path.as_deref().ok_or("[roles] authority is not set")?;
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Whether `path` is the authority file: the same path, or another name
    /// of the same file (a link).
    pub(crate) fn is(&self, path: &Path) -> bool {
        self.path.as_deref().is_some_and(|own| same_file(own, path))
    }

    /// Why the file does not hold for `roles`, if it does not: it is unset or
    /// missing, over its cap, or a charter.
    pub(super) fn check_roles(&self, roles: &Option<BTreeMap<String, Role>>) -> Result<(), String> {
        let charters: Vec<_> = (roles.iter().flatten())
            .filter_map(|(name, role)| Some((name, role.charter.as_deref()?)))
            .collect();
        // A role that cannot activate does not need the file set (D-1207-1):
        // only a chartered role that activates does.
        let activating = (roles.iter().flatten())
            .find(|(_, role)| role.activations && role.charter.is_some())
            .map(|(name, _)| name.as_str());
        self.check(activating)?;
        for (name, role) in roles.iter().flatten() {
            let Some(path) = role.charter.as_deref().filter(|_| role.activations) else {
                continue;
            };
            std::fs::read_to_string(path)
                .map_err(|error| format!("[roles.{name}] charter {}: {error}", path.display()))?;
        }
        match charters
            .iter()
            .find_map(|(name, path)| self.clash(name, path))
        {
            Some(fault) => Err(fault),
            None => Ok(()),
        }
    }

    /// What a load warns about beside the roles: each activating role whose
    /// fixed part is over `FIXED_PART_MAX_CHARS`. Such a hand edit does not
    /// stop yardd (t-2451); `charter apply` still refuses a diff that makes it.
    pub(super) fn fixed_part_warnings(&self, config: &super::Config) -> Vec<String> {
        let Ok(authority) = self.read() else {
            return Vec::new();
        };
        config
            .roles
            .iter()
            .flatten()
            .filter(|(_, role)| role.activations)
            .filter_map(|(name, role)| {
                let charter = std::fs::read_to_string(role.charter.as_deref()?).ok()?;
                let charter = match config.shared_charter_parts(name, &charter).ok()? {
                    Some((common, member)) => {
                        let rendered = format!("{common}{member}");
                        rendered[CHARTER_WRAP_BYTES..].to_string()
                    }
                    None => charter,
                };
                let chars = fixed_part_chars(&authority, &charter);
                (chars > FIXED_PART_MAX_CHARS).then(|| {
                    format!(
                        "[roles.{name}] the authority file and the charter leave the fixed part \
                         of its brief at {chars} characters, more than {FIXED_PART_MAX_CHARS}: \
                         cut {} characters from them, or the brief costs more on every run \
                         (docs/design/roles.md, section 1)",
                        chars - FIXED_PART_MAX_CHARS
                    )
                })
            })
            .collect()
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
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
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

/// The size of role `name`'s charter at `path`, or why it may not be one: it
/// is unreadable or has no section only the owner changes.
pub(super) fn charter_size(name: &str, path: &Path) -> Result<u64, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("[roles.{name}] charter {}: {error}", path.display()))?;
    match has_may_decide(&text) {
        true => Ok(text.len() as u64),
        false => Err(format!(
            "[roles.{name}] charter {} has no {MAY_DECIDE:?} section: the owner's part of a \
             charter is required (docs/design/roles.md, section 1)",
            path.display()
        )),
    }
}

/// A test's charter and authority files.
#[cfg(test)]
pub(crate) mod files {
    use std::path::{Path, PathBuf};

    /// The `## May decide` section every charter holds, for a test's charter.
    pub(crate) const MAY_DECIDE: &str = "\n## May decide\n\n- Its own lane.\n";

    /// Write an authority file and an auto-mode rules file in `dir` and
    /// return the `[roles]` table that names them, for a config whose roles
    /// have charters.
    pub(crate) fn authority(dir: &Path) -> String {
        format!(
            "\n[roles]\nauthority = {:?}\nauto_mode_rules = {:?}\n",
            authority_file(dir).display().to_string(),
            rules_file(dir).display().to_string()
        )
    }

    /// The auto-mode rules a test's rules file holds.
    pub(crate) const RULES: &str = "{\"autoMode\":{\"environment\":[\"RULES-ENV-1207\"],\
                                     \"allow\":[\"RULES-ALLOW-1207\"]}}";

    /// Write an auto-mode rules file in `dir` and return its path.
    pub(crate) fn rules_file(dir: &Path) -> PathBuf {
        let path = dir.join("auto-mode.json");
        std::fs::write(&path, RULES).unwrap();
        path
    }

    /// Write an authority file in `dir` and return its path.
    pub(crate) fn authority_file(dir: &Path) -> PathBuf {
        let path = dir.join("authority.md");
        std::fs::write(&path, "## Kept for the owner\n\n- Credentials.\n").unwrap();
        path
    }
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
            testing::full("yard.db")
        );
        crate::config::testing::parse(&text, dir).map_err(|error| error.to_string())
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
    fn an_oversized_fixed_part_does_not_stop_config_load() {
        let dir = crate::testing::TempDir::new("authority", "fixed-part-warning");
        let file = testing::authority_file(dir.path());
        let authority = std::fs::read_to_string(file).unwrap();
        let room = super::FIXED_PART_MAX_CHARS - super::fixed_part_chars(&authority, "");
        let charter =
            "c".repeat(room - testing::MAY_DECIDE.chars().count() + 1) + testing::MAY_DECIDE;
        load(dir.path(), &charter, "authority = \"authority.md\"\n")
            .expect("an oversized fixed part must warn rather than stop config load");
    }

    #[test]
    fn a_configured_roles_fixed_part_over_10_000_characters_loads_with_a_warning() {
        let dir = crate::testing::TempDir::new("authority", "fixed-part");
        let file = testing::authority_file(dir.path());
        let authority = std::fs::read_to_string(&file).unwrap();
        let room = super::FIXED_PART_MAX_CHARS - super::fixed_part_chars(&authority, "");
        // Two bytes a character: the limit counts characters.
        let pad = room - testing::MAY_DECIDE.chars().count();
        let charter = "é".repeat(100) + &"c".repeat(pad - 100) + testing::MAY_DECIDE;
        let named = "authority = \"authority.md\"\n";
        // The fixed part is counted in the warnings only: the coordinator's
        // missing daily budget is warned about too, and is not this test's.
        let fixed = |config: &crate::config::Config| -> Vec<String> {
            config
                .warnings()
                .into_iter()
                .filter(|warning| warning.contains("fixed part"))
                .collect()
        };
        let config = load(dir.path(), &charter, named).unwrap();
        assert!(fixed(&config).is_empty());
        let config = load(dir.path(), &format!("x{charter}"), named).unwrap();
        let warnings = fixed(&config);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("[roles.coordinator]") && warnings[0].contains("10001 characters"),
            "{}",
            warnings[0]
        );
        assert!(warnings[0].contains("cut 1 characters"), "{}", warnings[0]);
    }

    #[test]
    fn an_authority_that_is_a_directory_or_not_text_fails_load() {
        let dir = crate::testing::TempDir::new("authority", "not-text");
        let charter = format!("# Coordinator\n{}", testing::MAY_DECIDE);
        std::fs::create_dir(dir.path().join("folder")).unwrap();
        let error = load(dir.path(), &charter, "authority = \"folder\"\n").unwrap_err();
        assert!(
            error.contains("[roles] authority") && error.contains("folder"),
            "{error}"
        );
        std::fs::write(dir.path().join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();
        let error = load(dir.path(), &charter, "authority = \"binary.md\"\n").unwrap_err();
        assert!(error.contains("binary.md"), "{error}");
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
            testing::full("yard.db")
        );
        let error = crate::config::testing::parse(&text, dir.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("is the authority file"), "{error}");
    }

    #[test]
    fn a_charter_over_its_cap_or_budgets_past_the_brief_cap_fail_config_load() {
        let full = testing::full("yard.db");
        let dir = crate::testing::TempDir::new("charter", "cap");
        let charter = "x".repeat(101 - testing::MAY_DECIDE.len()) + testing::MAY_DECIDE;
        std::fs::write(dir.path().join("charter.md"), charter).unwrap();
        let full = full + &testing::authority(dir.path());
        let table =
            |more: &str| format!("{full}\n[roles.coordinator]\ncharter = \"charter.md\"\n{more}");
        let config =
            crate::config::testing::parse(&table("charter_max_bytes = 115\n"), dir.path()).unwrap();
        let role = config.role("coordinator");
        assert_eq!(role.charter, Some(dir.path().join("charter.md")));
        assert_eq!(
            (role.decisions_max_bytes, role.brief_max_bytes),
            (6000, 98304)
        );
        // The cap holds the rendered part: the file and its 14-byte heading.
        let error = crate::config::testing::parse(&table("charter_max_bytes = 114\n"), dir.path())
            .unwrap_err();
        assert!(
            error.to_string().contains("101 bytes")
                && error
                    .to_string()
                    .contains("more than charter_max_bytes 114"),
            "{error}"
        );
        for key in [
            "subject_max_bytes",
            "commitments_max_bytes",
            "decisions_max_bytes",
            "factory_max_bytes",
            "headlines_max_bytes",
            "journal_max_bytes",
            "journal_session_max_bytes",
            "lessons_matched_max_bytes",
            "lessons_always_max_bytes",
        ] {
            for small in [0, 1, 511] {
                let error = crate::config::testing::parse(
                    &table(&format!("{key} = {small}\n")),
                    dir.path(),
                );
                let error = error.unwrap_err().to_string();
                assert!(error.contains(&format!("{key} is {small}")), "{error}");
            }
        }
        let error =
            crate::config::testing::parse(&table("subject_max_bytes = 35900\n"), dir.path())
                .unwrap_err();
        let error = error.to_string();
        assert!(error.contains("subject_max_bytes 35900"), "{error}");
        assert!(error.contains("headlines_max_bytes 3000"), "{error}");
        assert!(error.contains("decisions_max_bytes 6000"), "{error}");
        assert!(error.contains("journal_max_bytes 4000"), "{error}");
        assert!(error.contains("authority_max_bytes 6000"), "{error}");
        assert!(
            error.contains("sum to 101400, more than brief_max_bytes 98304"),
            "{error}"
        );
        let raised = table("subject_max_bytes = 35900\nbrief_max_bytes = 101400\n");
        assert!(crate::config::testing::parse(&raised, dir.path()).is_ok());
        // The improve brief's input budgets, the charter's among them,
        // hold to improve_brief_max_bytes (roles.md section 4).
        let low = table("improve_brief_max_bytes = 143999\n");
        let error = crate::config::testing::parse(&low, dir.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("owner 16000"), "{error}");
        assert!(error.contains("charter 12000"), "{error}");
        assert!(error.contains("authority 6000"), "{error}");
        assert!(
            error.contains("sum to 144000, more than improve_brief_max_bytes 143999"),
            "{error}"
        );
        let exact = table("improve_brief_max_bytes = 144000\nimprove_every_hours = 0\n");
        let parsed = crate::config::testing::parse(&exact, dir.path()).unwrap();
        assert_eq!(parsed.role("coordinator").improve_every_hours, 0);
        // Two budgets at the largest integer a config holds refuse, naming
        // the budgets and the sum, rather than overflow the sum.
        let huge = i64::MAX;
        let wrapped = format!("subject_max_bytes = {huge}\ndecisions_max_bytes = {huge}\n");
        let error = crate::config::testing::parse(&table(&wrapped), dir.path()).unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains(&format!("subject_max_bytes {huge}")),
            "{error}"
        );
        assert!(
            error.contains(&format!("decisions_max_bytes {huge}")),
            "{error}"
        );
        assert!(error.contains("more than brief_max_bytes"), "{error}");
    }
}
