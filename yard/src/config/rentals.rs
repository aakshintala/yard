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

impl Rental {
    /// The key file: `key_path`, or `key_credential` in
    /// `$CREDENTIALS_DIRECTORY`. `None` when that is unset.
    pub(crate) fn key_file(&self) -> Option<PathBuf> {
        match (&self.key_path, &self.key_credential) {
            (Some(path), _) => Some(path.clone()),
            (None, Some(name)) => std::env::var_os("CREDENTIALS_DIRECTORY")
                .filter(|dir| !dir.is_empty())
                .map(|dir| PathBuf::from(dir).join(name)),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Network {
    pub(crate) kind: String,
    pub(crate) tag: String,
    pub(crate) key_path: Option<PathBuf>,
    pub(crate) key_credential: Option<String>,
}

impl Network {
    pub(crate) fn key_file(&self) -> Option<PathBuf> {
        match (&self.key_path, &self.key_credential) {
            (Some(path), _) => Some(path.clone()),
            (None, Some(name)) => std::env::var_os("CREDENTIALS_DIRECTORY")
                .filter(|dir| !dir.is_empty())
                .map(|dir| PathBuf::from(dir).join(name)),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RentedHost {
    pub(crate) rental: String,
    pub(crate) size: String,
    pub(crate) monthly_limit_usd: Fraction,
    #[serde(default = "default_idle_minutes")]
    pub(crate) idle_minutes: u64,
    pub(crate) toolchain: Option<PathBuf>,
}

fn default_idle_minutes() -> u64 {
    20
}

pub(super) fn validate_lane_hosts(config: &mut super::Config, base: &Path) -> Result<(), String> {
    if let Some(network) = &mut config.network {
        if network.kind != "tailscale" {
            return Err("[network] unknown kind".into());
        }
        if network.tag.is_empty() {
            return Err("[network] tag must not be empty".into());
        }
        validate_key(
            "[network]",
            &mut network.key_path,
            &network.key_credential,
            base,
        )?;
    }
    for (name, host) in &mut config.hosts {
        let Some(rented) = &mut host.rented else {
            continue;
        };
        let table = format!("[hosts.{name}.rented]");
        if name == &config.service.host {
            return Err(format!("{table} cannot be yardd's own host"));
        }
        if host.worker_token.is_some() {
            return Err(format!("{table} cannot have worker_token"));
        }
        if config.network.is_none() {
            return Err(format!("{table} needs [network]"));
        }
        if config.service.worker_listen.is_none() {
            return Err(format!("{table} needs [service] worker_listen"));
        }
        if !config.rentals.contains_key(&rented.rental) {
            return Err(format!("{table} unknown rental {:?}", rented.rental));
        }
        if rented.size.is_empty() {
            return Err(format!("{table} size must not be empty"));
        }
        if !rented.monthly_limit_usd.0.is_finite() || rented.monthly_limit_usd.0 <= 0.0 {
            return Err(format!(
                "{table} monthly_limit_usd must be positive and finite"
            ));
        }
        if rented.idle_minutes == 0 {
            return Err(format!("{table} idle_minutes must be at least 1"));
        }
        if let Some(path) = &mut rented.toolchain {
            if path.components().count() != 1
                || !matches!(
                    path.components().next(),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err(format!(
                    "{table} toolchain must name a file beside yard.toml"
                ));
            }
            *path = base.join(&*path);
        }
    }
    Ok(())
}

fn validate_key(
    table: &str,
    path: &mut Option<PathBuf>,
    credential: &Option<String>,
    base: &Path,
) -> Result<(), String> {
    match (path, credential) {
        (Some(path), None) if !path.as_os_str().is_empty() => *path = base.join(&*path),
        (None, Some(key))
            if !key.is_empty()
                && Path::new(key).file_name() == Some(key.as_ref())
                && key != "."
                && key != ".." => {}
        _ => {
            return Err(format!(
                "{table} set exactly one key_path or file-name key_credential"
            ));
        }
    }
    Ok(())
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
    /// Added only to checks sent to a machine, never local checks.
    pub(crate) env: Vec<String>,
    pub(crate) need_free_gb: u64,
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
            env: Vec::new(),
            need_free_gb: 32,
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
    if checks.need_free_gb == 0 {
        return Err("[check_machines] need_free_gb must be nonzero".into());
    }
    for entry in &checks.env {
        let Some((name, _)) = entry.split_once('=') else {
            return Err("[check_machines] env must contain NAME=value entries".into());
        };
        if name.is_empty()
            || !name
                .bytes()
                .enumerate()
                .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
        {
            return Err("[check_machines] env has an invalid variable name".into());
        }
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
