//! Which roles `GET /api/nav` gives a `direct[].state`, read through a
//! socket from a parsed config (t-1376, D-1376-1). The rules of each state
//! are tested in `topics/nav_state_tests.rs`.

use super::tickets::json_of;
use super::*;
use crate::store::testing::running_activation;

/// `[role, state]` of each row under Direct, by role.
fn states(world: &World) -> Value {
    let nav = json_of(world, "/api/nav");
    let mut rows: Vec<(String, Value)> = nav["direct"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            // A missing key is not a null state.
            let state = row.get("state").expect("a row has a state").clone();
            (row["role"].as_str().unwrap().to_string(), state)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    json!(rows)
}

/// A role has a state only with a `[roles.<name>]` table and `activations`
/// on, which is the default; `surveyor` has no table here, so it is
/// no role.
#[test]
fn only_a_role_with_a_table_and_activations_on_has_a_state() {
    let world = world_config(
        "nav-state-roles",
        "\n[roles]\nstandup_chair = \"switchyard\"\n\
         \n[roles.flywheel]\nactivations = true\n\
         \n[roles.scout]\n\
         \n[roles.switchyard]\nactivations = false\n",
    );
    assert_eq!(
        states(&world),
        json!([
            ["flywheel", "idle"],
            ["scout", "idle"],
            ["surveyor", null],
            ["switchyard", null],
        ])
    );
    // A job row changes only the state of a role run as jobs.
    for role in ["flywheel", "surveyor", "switchyard"] {
        running_activation(&world.store, role);
    }
    assert_eq!(
        states(&world),
        json!([
            ["flywheel", "working"],
            ["scout", "idle"],
            ["surveyor", null],
            ["switchyard", null],
        ])
    );
}
