//! Mac home config safety: keep jobs and roles out of yardd's key-owning account.
//!
//! Edit it for the Mac home startup and reload rules in identities.md.

use super::Config;

impl Config {
    /// Check using the daemon's actual operating system and effective account.
    pub(crate) fn check_mac_home_here(&self) -> Result<(), String> {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        let is_yard = crate::accounts::user("yard").is_some_and(|(yard, _)| yard == uid);
        self.check_mac_home(std::env::consts::OS, is_yard)
    }

    /// The account is passed separately so the rule can be tested on Linux.
    pub(crate) fn check_mac_home(&self, system: &str, is_yard: bool) -> Result<(), String> {
        if system != "macos" || !is_yard {
            return Ok(());
        }
        let mut faults = Vec::new();
        for (name, role) in self
            .roles
            .iter()
            .flatten()
            .filter(|(_, role)| role.activations)
        {
            let account = role.account.as_deref();
            let same_as_yard = account.is_some_and(|account| {
                account == "yard"
                    || crate::accounts::user(account)
                        .zip(crate::accounts::user("yard"))
                        .is_some_and(|((a, _), (b, _))| a == b)
            });
            let shared = account.is_some_and(|account| {
                self.roles.iter().flatten().any(|(other, r)| {
                    other != name
                        && r.activations
                        && r.account.as_deref().is_some_and(|other_account| {
                            account == other_account
                                || crate::accounts::user(account)
                                    .zip(crate::accounts::user(other_account))
                                    .is_some_and(|((a, _), (b, _))| a == b)
                        })
                })
            });
            if account.is_none() || same_as_yard || shared {
                faults.push(format!(
                    "[roles.{name}] account: set a distinct role account, not yard"
                ));
            }
            for (tool, model) in super::role_tools::reached(self, role) {
                if harness::Driver::named(tool)
                    .is_some_and(|driver| !driver.mac_home_login_supported())
                {
                    faults.push(format!("[roles.{name}] model {model:?} uses {tool}, unsupported on a Mac home: choose a supported tool"));
                }
            }
        }
        let mut hosts: Vec<&str> = self.hosts.keys().map(String::as_str).collect();
        if !hosts.contains(&self.service.host.as_str()) {
            hosts.push(&self.service.host);
        }
        for host in hosts {
            if !self.remote(host) {
                faults.push(format!(
                    "[hosts.{host}] worker_token: set a worker token so jobs do not run as yard"
                ));
            }
        }
        if let Some(github) = &self.github {
            for (name, app) in [("agents", &github.agents), ("reviewer", &github.reviewer)] {
                if app.key_path.is_some() {
                    faults.push(format!(
                        "[github.{name}] key_path: use key_credential instead"
                    ));
                }
            }
        }
        if faults.is_empty() {
            Ok(())
        } else {
            Err(format!("Mac home config refused:\n{}", faults.join("\n")))
        }
    }
}

#[cfg(test)]
mod tests;
