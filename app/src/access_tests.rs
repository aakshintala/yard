//! Reading aloud and text size (`yard/docs/design/app.md`, Accessibility), checked on every
//! screen a test draws: [`check`] runs from [`compare`](crate::ui_tests::compare), so each kept
//! drawing is also a walk of that screen's accessibility tree and a render at each text size.

use rune::Runtime;
use serde_json::Value;

use crate::ui::State;

/// The device's text sizes the screens are drawn at: the default, iPhone's largest size before
/// the accessibility sizes (XXXL, 23 over 17 points), and the largest the kit draws (Rune's
/// `TEXT_SCALES`), which iPhone's largest accessibility size (AX5, 53 over 17) reaches.
pub(crate) const SIZES: [f32; 3] = [1.0, 23.0 / 17.0, 3.0];

/// The roles a reader acts on: each must be named.
const CONTROLS: &[&str] = &[
    "button",
    "link",
    "checkBox",
    "switch",
    "radioButton",
    "comboBox",
    "textInput",
    "multilineTextInput",
    "searchInput",
    "slider",
    "menuItem",
    "menuItemCheckBox",
    "menuItemRadio",
    "tab",
    "listBoxOption",
    "disclosureTriangle",
];

/// Roles that say nothing of what a control is.
const NO_ROLE: &[&str] = &["unknown", "genericContainer"];

/// Walks `name`'s accessibility tree, then draws it at each of [`SIZES`]: panics on a control
/// with no name or no role, and on a control the larger text clips. The runtime is left at the
/// default size.
pub(crate) fn check(rt: &mut Runtime<State>, name: &str) {
    let unnamed = unnamed(&rt.accessibility_json());
    assert!(
        unnamed.is_empty(),
        "{name}: controls with no name or no role in the accessibility tree:\n{}",
        unnamed.join("\n")
    );
    for scale in SIZES {
        rt.set_system_text_scale(scale);
        settle(rt);
        let clipped = clipped(rt);
        if !clipped.is_empty() {
            rt.set_system_text_scale(1.0);
            settle(rt);
            panic!(
                "{name} at text size {scale}: clipped controls:\n{}",
                clipped.join("\n")
            );
        }
    }
    rt.set_system_text_scale(1.0);
    settle(rt);
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..60 {
        if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
}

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

/// Each control drawn now whose box runs past the window's sides or is cut by what holds it, and
/// each text that overflows its box.
fn clipped(rt: &Runtime<State>) -> Vec<String> {
    let els = rt.elements();
    let width = rt.viewport().0;
    let live = |i: usize| {
        let e = &els[i];
        !e.exiting && !e.virtual_extent && !e.inert && e.opacity > 0.0
    };
    // A control takes focus and is not a view that scrolls.
    let is_control = |i: usize| els[i].focusable && els[i].scroll_axes == [false, false];
    // The control a text is in, if any: the nearest one holding it.
    let control = |mut i: usize| loop {
        if is_control(i) {
            return Some(i);
        }
        i = els[i].parent?;
    };
    // Inside something that scrolls sideways, which may hold more than its width.
    let sideways = |mut i: usize| {
        while let Some(p) = els[i].parent {
            if els[p].scroll_axes[0] {
                return true;
            }
            i = p;
        }
        false
    };
    let name = |i: usize| {
        let e = &els[i];
        let what = e
            .key
            .clone()
            .or_else(|| e.accessible_name.clone())
            .or_else(|| e.text.clone())
            .unwrap_or_else(|| e.path.clone());
        format!("{} {what}", e.role)
    };
    let mut out = Vec::new();
    for (i, e) in els.iter().enumerate() {
        if !live(i) || e.rect[2] <= 0.0 || e.rect[3] <= 0.0 || sideways(i) {
            continue;
        }
        let [x, _, w, _] = e.rect;
        let [vx, _, vw, vh] = e.visible;
        // Scrolled out of view above or below: not clipped by the text's size.
        if vh <= 0.0 {
            continue;
        }
        if is_control(i) && (x < -0.5 || x + w > width + 0.5 || vx > x + 0.5 || vw < w - 0.5) {
            out.push(format!(
                "  {} runs past its sides: x {x:.0} to {:.0}, shown {vx:.0} to {:.0}, window {width:.0}",
                name(i),
                x + w,
                vx + vw
            ));
            continue;
        }
        // A text field's own line scrolls sideways under its caret.
        let c = control(i);
        if c.is_some_and(|c| els[c].role == "textbox") {
            continue;
        }
        if let Some([tw, _]) = e.text_size {
            let room = w - e.inset[0] - e.inset[2];
            // A text the screen cuts short on purpose (a title on one line) is not clipped: its
            // whole text is still the name a reader hears.
            if !e.truncate && !e.wrap && tw > room + 0.5 {
                let held = c.map_or_else(|| "the screen".to_owned(), name);
                out.push(format!("  text {:?} in {held} is cut", e.text));
            }
        }
    }
    out
}

#[test]
fn an_unnamed_control_fails_the_walk() {
    let tree = serde_json::json!({
        "role": "window",
        "children": [
            {"role": "button", "key": "send", "name": "Send"},
            {"role": "button", "key": "blank"},
            {"role": "genericContainer", "key": "row", "name": "Row", "actions": ["click"]},
            {"role": "textInput", "key": "field", "name": " "},
            {"role": "label", "name": "Just words"},
        ]
    });
    assert_eq!(
        unnamed(&tree),
        [
            "  button blank: no name",
            "  genericContainer row: no role",
            "  textInput field: no name",
        ]
    );
}

#[test]
fn text_follows_the_devices_text_size() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    let height = |rt: &Runtime<State>| {
        let roles = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some("Roles"));
        roles
            .and_then(|e| e.text_size)
            .expect("Home draws the Roles heading")[1]
    };
    let mut heights = Vec::new();
    for scale in SIZES {
        rt.set_system_text_scale(scale);
        settle(&mut rt);
        heights.push(height(&rt));
    }
    for (scale, h) in SIZES.iter().zip(&heights) {
        let grown = h / heights[0];
        assert!(
            (grown - scale).abs() < 0.1,
            "at {scale} the heading is {grown}× as tall: {heights:?}"
        );
    }
}
