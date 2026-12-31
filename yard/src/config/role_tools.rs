//! Whether each activating role's tools can hold it (`docs/design/harness.md`,
//! "How config names a tool, and what it refuses"): every model the role's
//! model steps can reach is checked against what its driver declares. Edited
//! for what that section refuses, and its messages.

use harness::{Driver, RoleCapabilities};

use super::{Config, Enforce, Role, Tier};

/// The harnesses the role's model steps (`model`, `wake_models` and
/// `owner_threads`) can reach, each with the first of the models that reaches
/// it. A model no harness serves is left to `check_harnesses`.
pub(crate) fn reached<'a>(config: &'a Config, role: &'a Role) -> Vec<(&'a str, &'a str)> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    for (name, model) in reaches(config, role) {
        if !found.iter().any(|(harness, _)| *harness == name) {
            found.push((name, model));
        }
    }
    found
}

/// Each harness and model the role's model steps can reach, in order.
fn reaches<'a>(config: &'a Config, role: &'a Role) -> Vec<(&'a str, &'a str)> {
    let mut found = Vec::new();
    let owner_steps = (role.owner_threads.iter()).flat_map(|owner| owner.entries());
    let steps = role.model_steps().into_iter().map(|(_, step)| step);
    for step in steps.chain(owner_steps.map(|(_, step)| step)) {
        for entry in Tier::ALL.iter().flat_map(|tier| step.get(*tier)) {
            if let Some((name, _)) = config.harness_for(&entry.model) {
                found.push((name, entry.model.as_str()));
            }
        }
    }
    found
}

/// Every model of the role's model steps that runs on `harness`.
pub(crate) fn models_on(config: &Config, role: &Role, harness: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for (name, model) in reaches(config, role) {
        if name == harness && !found.iter().any(|seen| seen == model) {
            found.push(model.to_string());
        }
    }
    found
}

impl Config {
    /// Why role `name` may not run on `host`, a machine other than
    /// `yardd`'s own: it needs the role's account mapping for that host,
    /// identity enforcement on, and tools that pass their job's environment
    /// on to the commands they start.
    pub(crate) fn remote_role_refusal(&self, name: &str, host: &str) -> Option<String> {
        if let Err(why) = self.role_mapping(name, host) {
            return Some(why);
        }
        if self.identity.enforce != Enforce::On {
            return Some(format!(
                "role {name} cannot run on host {host} while identity enforcement is off"
            ));
        }
        let role = self.role(name);
        reached(self, &role)
            .into_iter()
            .find(|(harness, _)| {
                // Fiber's hub builds a session's environment itself.
                Driver::named(harness) == Some(Driver::Fiber)
                    || (self.harness.get(*harness)).is_some_and(|tool| !tool.carries_env)
            })
            .map(|(harness, model)| {
                format!(
                    "role {name} cannot run on host {host}: model {model:?} runs on {harness}, \
                     which does not pass its job's environment to its commands"
                )
            })
    }
}

/// Why yard can't run a role on a tool with these capabilities at all.
fn cannot_run(tool: RoleCapabilities) -> Option<&'static str> {
    if tool.refused.is_some() {
        tool.refused
    } else if !tool.clean_start {
        Some("yard can't start it without your own connectors")
    } else if !tool.environment {
        Some("yard can't pass it the job's environment")
    } else if !tool.resume_by_id {
        Some("yard can't resume its sessions")
    } else {
        None
    }
}

/// Whether the role's `account` is one no other activating role and not
/// `yardd` runs as.
fn has_own_account(config: &Config, name: &str, role: &Role) -> bool {
    let key = |account: &str| match crate::accounts::user(account) {
        Some((uid, _)) => format!("uid:{uid}"),
        None => format!("name:{account}"),
    };
    let Some(account) = role.account.as_deref() else {
        return false;
    };
    let mine = key(account);
    account != "yard"
        && mine != key("yard")
        && !config.activating_roles().iter().any(|(other, role)| {
            *other != name && role.account.as_deref().map(key) == Some(mine.clone())
        })
}

/// The first activating role, and model, whose tool can't hold it, as the
/// error config load gives. `tool` says what a harness's driver declares.
pub(super) fn check(
    config: &Config,
    tool: &dyn Fn(&str) -> Option<RoleCapabilities>,
) -> Result<(), String> {
    for (name, role) in config.activating_roles() {
        for (harness, model) in reached(config, role) {
            let Some(capabilities) = tool(harness) else {
                continue;
            };
            let runs = format!("[roles.{name}]: model {model:?} runs on {harness}");
            if let Some(why) = cannot_run(capabilities) {
                return Err(format!(
                    "{runs}, which can't run a role yet: {why}. Pick a model served by \
                     another tool."
                ));
            }
            if capabilities.reviewer {
                continue;
            }
            let mut missing = Vec::new();
            if !has_own_account(config, name, role) {
                missing.push(format!("its own account (set account in [roles.{name}])"));
            }
            match config.identity.enforce {
                Enforce::On => {}
                Enforce::Warn => missing.push("enforce is \"warn\"".to_string()),
                Enforce::Off => missing.push("enforce is \"off\"".to_string()),
            }
            if missing.is_empty() {
                continue;
            }
            let reviewed: Vec<&str> = config
                .harness
                .keys()
                .map(String::as_str)
                .filter(|name| tool(name).is_some_and(|t| t.reviewer && cannot_run(t).is_none()))
                .collect();
            let other = match reviewed.is_empty() {
                true => String::new(),
                false => format!(
                    ", or pick a model served by a tool with a reviewer ({})",
                    reviewed.join(", ")
                ),
            };
            return Err(format!(
                "{runs}, which has no permission reviewer yard can use. Such a role needs its \
                 own account and [identity] enforce = \"on\". Missing: {}. Set these{other}.",
                missing.join("; ")
            ));
        }
    }
    Ok(())
}

/// What the driver of the harness named `name` declares.
pub(super) fn declared(name: &str) -> Option<RoleCapabilities> {
    Driver::named(name).map(Driver::role_capabilities)
}

#[cfg(test)]
mod tests;
