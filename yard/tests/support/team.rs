//! The routing of `yard.example.toml`'s team, for a test's store that is
//! opened with no config.

use yard::config::{Alerts, RoleList};
use yard::store::ParkRouting;

/// The example's three roles and what each takes, less its repo's role.
pub fn team() -> ParkRouting {
    let switchyard = RoleList::of(&["switchyard"]);
    let flywheel = RoleList::of(&["flywheel"]);
    ParkRouting {
        roles: ["surveyor", "flywheel", "switchyard"]
            .map(String::from)
            .to_vec(),
        workflows: vec!["switchyard".to_string()],
        unknown_filer: "surveyor".to_string(),
        triage: "surveyor".to_string(),
        ratifiers: [
            ("surveyor", "flywheel"),
            ("flywheel", "surveyor"),
            ("switchyard", "surveyor"),
        ]
        .map(|(role, ratifier)| (role.to_string(), ratifier.to_string()))
        .into(),
        alerts: Alerts {
            host: switchyard.clone(),
            github_repo: switchyard.clone(),
            ci_queued: switchyard.clone(),
            activation_failed: switchyard.clone(),
            ci: switchyard,
            token_cap: flywheel.clone(),
            quota: flywheel.clone(),
            idle: flywheel,
            github: RoleList::of(&["switchyard", "flywheel"]),
            ..Default::default()
        },
        ..Default::default()
    }
}
