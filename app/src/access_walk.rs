//! The walk of an accessibility tree for controls a reader cannot name, shared by the tests that
//! draw a screen in process (`access_tests.rs`) and the one that runs the app's binary with
//! Rune's `--text-scale` flag (`tests/text_scale.rs`, which includes this file by path).

use rune::rune_json::Value;

/// The roles a reader acts on: each must be named. Rune writes a role as AccessKit's name in
/// kebab-case (`text-input`, `check-box`).
const CONTROLS: &[&str] = &[
    "button",
    "link",
    "check-box",
    "switch",
    "radio-button",
    "combo-box",
    "text-input",
    "multiline-text-input",
    "search-input",
    "slider",
    "menu-item",
    "menu-item-check-box",
    "menu-item-radio",
    "tab",
    "list-box-option",
    "disclosure-triangle",
];

/// Roles that say nothing of what a control is.
const NO_ROLE: &[&str] = &["unknown", "generic-container"];

/// Each node of `tree` a reader can act on that has no name or no role, as its role and key.
pub(crate) fn unnamed(tree: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

fn walk(node: &Value, out: &mut Vec<String>) {
    let role = node["role"].as_str().unwrap_or("unknown");
    let acts = node["actions"]
        .as_array()
        .is_some_and(|a| a.iter().any(|a| a == "click"));
    if CONTROLS.contains(&role) || acts {
        let named = node["name"].as_str().is_some_and(|n| !n.trim().is_empty());
        if !named || NO_ROLE.contains(&role) {
            let key = node["key"].as_str().unwrap_or("(no key)");
            let why = if named { "no role" } else { "no name" };
            out.push(format!("  {role} {key}: {why}"));
        }
    }
    for child in node["children"].as_array().into_iter().flatten() {
        walk(child, out);
    }
}
