//! Network-policy guidance for a rented lane host (machines.md section 2).
//!
//! Edit it for: rendering the policy the person applies to the private
//! network. Yard does not edit that policy itself.

use std::net::{IpAddr, SocketAddr};

/// The result of attempting a TCP connection from the rented machine.
/// A refused connection reached the destination; only a timeout demonstrates
/// that the denied probe was blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    Connected,
    Refused,
    TimedOut,
    /// Any other error is inconclusive and must not be treated as a block.
    Other,
}

/// The network check must not pass on a refusal or an inconclusive error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Passed,
    AllowedPortUnavailable,
    RulesOpen,
    Inconclusive,
}

/// Interpret the two allowed-port probes and the denied-port probe.
/// Callers must use bounded TCP connection attempts and translate only a
/// timeout to `TimedOut`, not arbitrary errors such as an unreachable route.
pub fn check(worker: Probe, api: Probe, denied: Probe) -> Check {
    if worker != Probe::Connected || api != Probe::Connected {
        return Check::AllowedPortUnavailable;
    }
    match denied {
        Probe::TimedOut => Check::Passed,
        Probe::Connected | Probe::Refused => Check::RulesOpen,
        Probe::Other => Check::Inconclusive,
    }
}

/// Render policy guidance using actual addresses and ports. The denied port
/// must be one yardd does not use, and the second device must be distinct.
/// Return nothing rather than suggest self-contradictory policy tests.
pub fn policy(
    yardd: IpAddr,
    worker_port: u16,
    api_port: u16,
    other: IpAddr,
    denied_port: u16,
) -> Option<String> {
    if yardd == other
        || worker_port == 0
        || api_port == 0
        || denied_port == 0
        || denied_port == worker_port
        || denied_port == api_port
    {
        return None;
    }
    let endpoint = |ip, port| SocketAddr::new(ip, port).to_string();
    let rules = serde_json::json!({
        "tagOwners": { "tag:yard-rented": ["autogroup:admin"] },
        "grants": [{
            "src": ["tag:yard-rented"],
            "dst": [yardd.to_string()],
            "ip": [format!("tcp:{worker_port}"), format!("tcp:{api_port}")]
        }],
        "tests": [{
            "src": "tag:yard-rented",
            "accept": [endpoint(yardd, worker_port), endpoint(yardd, api_port)],
            "deny": [endpoint(yardd, denied_port), endpoint(other, denied_port)]
        }]
    });
    Some(format!(
        "Add these rules to the private network policy; Yard does not edit it. \
         Rules only add access: change a source of * to autogroup:member so it \
         does not also grant access to rented hosts.\n{}",
        serde_json::to_string_pretty(&rules).ok()?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_or_unverifiable_network_rules_never_pass() {
        use Check::*;
        use Probe::*;
        assert_eq!(check(Connected, Connected, TimedOut), Passed);
        assert_eq!(check(Connected, Connected, Refused), RulesOpen);
        assert_eq!(check(Connected, Connected, Connected), RulesOpen);
        assert_eq!(check(Connected, Connected, Other), Inconclusive);
        assert_eq!(check(Refused, Connected, TimedOut), AllowedPortUnavailable);
        assert_eq!(check(Connected, TimedOut, TimedOut), AllowedPortUnavailable);
    }

    #[test]
    fn guidance_uses_actual_addresses_and_rejects_conflicting_tests() {
        let server = "100.64.0.1".parse().unwrap();
        let other = "100.64.0.2".parse().unwrap();
        let text = policy(server, 7879, 443, other, 22).unwrap();
        assert!(text.contains("autogroup:member"));
        let json = text.split_once('\n').unwrap().1;
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(value["grants"][0]["dst"], serde_json::json!(["100.64.0.1"]));
        assert_eq!(
            value["grants"][0]["ip"],
            serde_json::json!(["tcp:7879", "tcp:443"])
        );
        assert_eq!(
            value["tests"][0]["accept"],
            serde_json::json!(["100.64.0.1:7879", "100.64.0.1:443"])
        );
        assert_eq!(
            value["tests"][0]["deny"],
            serde_json::json!(["100.64.0.1:22", "100.64.0.2:22"])
        );
        assert!(policy(server, 7879, 443, server, 22).is_none());
        assert!(policy(server, 7879, 443, other, 443).is_none());
        assert!(policy(server, 0, 443, other, 22).is_none());
    }
}
