//! Platform shortcut names and key matching, including a browser's host platform.

use rune::{Key, KeyEvent};

/// Whether the browser identifies its host as a Mac. Kept separate from browser access for tests.
#[cfg(any(test, target_arch = "wasm32"))]
fn browser_is_mac(platform: &str) -> bool {
    platform.to_ascii_lowercase().contains("mac")
}

pub(super) fn mac() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let navigator = js_sys::Reflect::get(&js_sys::global(), &"navigator".into()).ok();
        let platform = navigator
            .and_then(|n| js_sys::Reflect::get(&n, &"platform".into()).ok())
            .and_then(|p| p.as_string())
            .unwrap_or_default();
        browser_is_mac(&platform)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        cfg!(target_os = "macos")
    }
}

pub(super) fn native(shortcut: &str) -> rune::Shortcut {
    shortcut.parse().expect("a shortcut Rune knows")
}

/// The native character palette exists only in the Mac app, not in browsers.
pub(super) fn system_palette() -> bool {
    cfg!(target_os = "macos")
}

pub(super) fn emoji_help() -> &'static str {
    if system_palette() {
        "Emoji (⌃⌘Space)"
    } else {
        "Emoji"
    }
}

/// Render a Mac shortcut in the platform's convention.
pub(super) fn label(mac_label: &'static str) -> String {
    label_for(mac_label, mac())
}

fn label_for(mac_label: &str, mac: bool) -> String {
    if mac || !mac_label.contains('⌘') {
        return mac_label.to_owned();
    }
    let mut keys = vec!["Ctrl"];
    if mac_label.contains('⌥') {
        keys.push("Alt");
    }
    if mac_label.contains('⇧') {
        keys.push("Shift");
    }
    let key = mac_label.trim_start_matches(['⌘', '⌥', '⇧', '⌃']);
    keys.push(key);
    keys.join("+")
}

pub(super) fn primary(ev: &KeyEvent) -> bool {
    primary_for(ev, mac())
}

fn primary_for(ev: &KeyEvent, mac: bool) -> bool {
    ev.mods.cmd && if mac { !ev.mods.ctrl } else { !ev.mods.logo }
}

pub(super) fn letter(ev: &KeyEvent, letter: char) -> bool {
    match &ev.key {
        Key::Command(c) => c.eq_ignore_ascii_case(&letter),
        Key::Text(t) => t.eq_ignore_ascii_case(&letter.to_string()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn primary_uses_the_host_command_key() {
        let event = |cmd, ctrl, logo| KeyEvent {
            key: Key::Command('k'),
            mods: rune::Mods {
                cmd,
                ctrl,
                logo,
                ..Default::default()
            },
        };
        assert!(primary_for(&event(true, true, false), false));
        assert!(!primary_for(&event(true, false, true), false));
        assert!(!primary_for(&event(true, true, true), false));
        assert!(primary_for(&event(true, false, true), true));
        assert!(!primary_for(&event(true, true, true), true));
        assert!(!primary_for(&event(false, false, false), false));
        assert!(primary_for(&event(true, false, false), false));
        assert!(primary_for(&event(true, false, false), true));
    }

    #[test]
    fn host_platform_and_labels() {
        assert!(browser_is_mac("MacIntel"));
        assert!(!browser_is_mac("Win32"));
        assert!(!browser_is_mac("Linux x86_64"));
        assert_eq!(label_for("⇧⌘V", false), "Ctrl+Shift+V");
        assert_eq!(label_for("⌥⇧⌘C", false), "Ctrl+Alt+Shift+C");
        assert_eq!(label_for("⌥⇧⌘C", true), "⌥⇧⌘C");
        assert_eq!(label_for("Q", false), "Q");
        // Search, post and thread menus, and every formatting tooltip use these labels.
        for label in [
            "⌘K",
            "⌘C",
            "⌘F",
            "⌘B",
            "⌘I",
            "⇧⌘X",
            "⇧⌘U",
            "⇧⌘7",
            "⇧⌘8",
            "⇧⌘9",
            "⌘E",
            "⌥⇧⌘C",
        ] {
            let rendered = label_for(label, false);
            assert!(!rendered.contains(['⌘', '⌥', '⌃']), "{rendered}");
        }
    }
}
