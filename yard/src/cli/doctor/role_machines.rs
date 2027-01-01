//! Doctor's targeted role-machine report. Runtime facts come from yardd's
//! status; a configured mapping is not evidence of a ready or running tool.

use crate::config::Config;
use crate::values::host_names::shown_host;
use serde_json::Value;

/// The words for where a role's new work goes, from its `machines` read:
/// its default machine or its list; `None` when the read has neither.
pub(in crate::cli) fn new_work(machines: &Value) -> Option<String> {
    if let Some(list) = machines["hosts"].as_array() {
        let hosts = list.iter().filter_map(Value::as_str).map(str::to_string);
        return Some(listed(hosts));
    }
    let host = machines["default_host"].as_str()?;
    Some(format!("default {host}"))
}

fn listed(hosts: impl Iterator<Item = String>) -> String {
    let hosts: Vec<String> = hosts.collect();
    format!("new work on the first free of {}", hosts.join(", "))
}

pub(super) fn lines(
    config: &Config,
    status: &Result<Value, String>,
    role: Option<&str>,
    host: Option<&str>,
) -> Result<Vec<String>, String> {
    if let Some(role) = role
        && !config.role_names().contains(&role)
    {
        return Err(format!("unknown role {role}"));
    }
    if let Some(host) = host
        && !config.hosts.contains_key(host)
    {
        return Err(format!("unknown host {}", shown_host(host)));
    }
    let mut lines = Vec::new();
    for name in config
        .role_names()
        .into_iter()
        .filter(|n| role.is_none_or(|r| r == *n))
    {
        let settings = config.role(name);
        let configured = settings.host.as_deref().unwrap_or(&config.service.host);
        let saved = status
            .as_ref()
            .ok()
            .and_then(|s| s["role_machines"].as_array())
            .and_then(|roles| roles.iter().find(|r| r["role"] == name));
        let machines = saved
            .and_then(|r| new_work(&r["machines"]))
            .unwrap_or_else(|| match &settings.hosts {
                Some(list) => listed(list.iter().map(|host| shown_host(host))),
                None => format!("default {}", shown_host(configured)),
            });
        for machine in config
            .host_order()
            .into_iter()
            .filter(|h| host.is_none_or(|wanted| wanted == h.as_str()))
        {
            let reading = status
                .as_ref()
                .ok()
                .and_then(|s| s["hosts"].as_array())
                .and_then(|hosts| hosts.iter().find(|h| h["name"] == machine.as_str()));
            let connected = reading
                .and_then(|r| r["connected"].as_bool())
                .map_or("unknown", |c| if c { "connected" } else { "unreachable" });
            let hold = reading
                .and_then(|r| r["role_hold"]["held"].as_bool())
                .map_or("unknown", |h| if h { "held" } else { "not held" });
            let mapping = if machine != &config.service.host {
                match config.remote_role_refusal(name, machine) {
                    Some(why) => format!("unavailable ({why})"),
                    None => "role account configured".to_string(),
                }
            } else if settings.account.is_some() {
                "role account configured".to_string()
            } else {
                "legacy shared account".to_string()
            };
            lines.push(format!("role {name}, machine {}: {machines}; {connected}; startup {hold}; mapping {mapping}; harness readiness unknown (use the account tool checks; connectivity is not readiness)", shown_host(machine)));
            if let Some(remedy) = reading.and_then(|r| r["role_hold"]["remedy"].as_str()) {
                lines.push(format!("  remedy: {remedy}"));
            }
        }
    }
    lines.extend(sign_ins(status, host));
    if status.is_err() {
        lines.push("role runtime state unavailable: yardd could not be asked".into());
    }
    Ok(lines)
}

/// A line for each machine whose roles share a Claude sign-in: its age.
fn sign_ins(status: &Result<Value, String>, host: Option<&str>) -> Vec<String> {
    let hosts = status.as_ref().ok().and_then(|s| s["hosts"].as_array());
    hosts
        .into_iter()
        .flatten()
        .filter_map(|reading| {
            let name = reading["name"].as_str()?;
            let made = reading["claude_sign_in"]["made"].as_str()?;
            let days = reading["claude_sign_in"]["days"].as_i64()?;
            host.is_none_or(|wanted| wanted == name).then(|| {
                format!(
                    "machine {}: its roles' Claude sign-in was made {made}, {days} days ago; it is good for 365",
                    shown_host(name)
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn selected_machine_is_not_a_running_or_ready_tool_and_hold_has_remedy() {
        let config = Config::parse(
            &crate::config::testing::full("test.db"),
            std::path::Path::new("."),
        )
        .unwrap();
        let host = &config.service.host;
        let status = Ok(
            json!({"role_machines": [{"role":"flywheel", "machines":{"default_host":"chosen"}}],
            "hosts":[{"name":host, "connected":true,"role_hold":{"held":true,"remedy":"resume this machine"},
                "claude_sign_in":{"made":"2026-12-01","days":31}}]}),
        );
        let text = lines(&config, &status, Some("flywheel"), Some(host))
            .unwrap()
            .join("\n");
        assert!(text.contains("default chosen; connected; startup held"));
        assert!(text.contains("harness readiness unknown"));
        assert!(text.contains("remedy: resume this machine"));
        assert!(!text.contains("running"));
        assert!(text.contains("Claude sign-in was made 2026-12-01, 31 days ago"));
        let status = Ok(json!({"role_machines": [{"role": "flywheel",
            "machines": {"default_host": null, "hosts": ["box", "mac"]}}]}));
        let text = lines(&config, &status, Some("flywheel"), Some(host)).unwrap();
        assert!(text[0].contains(": new work on the first free of box, mac; unknown;"));
        assert!(lines(&config, &status, Some("missing"), None).is_err());
        assert!(lines(&config, &status, None, Some("missing")).is_err());
    }
}
