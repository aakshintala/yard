//! Opt-in rental credentials and check-machine settings. No key is read at load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::repo::Fraction;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rental {
    pub(crate) kind: String,
    pub(crate) key_path: Option<PathBuf>,
    pub(crate) key_credential: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CheckMachines {
    pub(crate) enabled: bool,
    pub(crate) rental: Option<String>,
    pub(crate) repos: Vec<String>,
    pub(crate) machines: u32,
    pub(crate) size: String,
    pub(crate) monthly_limit_usd: Option<Fraction>,
    pub(crate) timeout_mins: u64,
    pub(crate) setup_script: Option<PathBuf>,
}

impl Default for CheckMachines {
    fn default() -> Self {
        Self {
            enabled: false,
            rental: None,
            repos: Vec::new(),
            machines: 1,
            size: "default".into(),
            monthly_limit_usd: None,
            timeout_mins: 40,
            setup_script: None,
        }
    }
}

pub(super) fn validate(
    rentals: &mut BTreeMap<String, Rental>,
    checks: &mut CheckMachines,
    repos: &BTreeMap<String, super::Repo>,
    base: &Path,
) -> Result<(), String> {
    for (name, rental) in rentals.iter_mut() {
        if rental.kind != "boat" {
            return Err(format!("[rentals.{name}] unknown kind"));
        }
        match (&mut rental.key_path, &rental.key_credential) {
            (Some(path), None) if !path.as_os_str().is_empty() => *path = base.join(&*path),
            (None, Some(key))
                if !key.is_empty()
                    && Path::new(key).file_name() == Some(key.as_ref())
                    && key != "."
                    && key != ".." => {}
            _ => {
                return Err(format!(
                    "[rentals.{name}] set exactly one key_path or file-name key_credential"
                ));
            }
        }
    }
    if let Some(name) = &checks.rental {
        if !rentals.contains_key(name) {
            return Err(format!("[check_machines] unknown rental {name:?}"));
        }
    } else if checks.enabled {
        return Err("[check_machines] enabled needs a rental and key".into());
    }
    if checks.enabled && checks.monthly_limit_usd.is_none() {
        return Err("[check_machines] enabled needs monthly_limit_usd".into());
    }
    if checks
        .monthly_limit_usd
        .is_some_and(|n| !n.0.is_finite() || n.0 <= 0.0)
    {
        return Err("[check_machines] monthly_limit_usd must be positive and finite".into());
    }
    if checks.machines == 0 || checks.timeout_mins == 0 || checks.size.is_empty() {
        return Err("[check_machines] machines, timeout_mins and size must be nonzero".into());
    }
    for repo in &checks.repos {
        if !repos.contains_key(repo) {
            return Err(format!("[check_machines] unlisted repo {repo:?}"));
        }
    }
    if let Some(path) = &mut checks.setup_script {
        if path.as_os_str().is_empty()
            || path.components().count() != 1
            || !matches!(
                path.components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return Err("[check_machines] setup_script must name a file beside yard.toml".into());
        }
        *path = base.join(&*path);
    }
    Ok(())
}
