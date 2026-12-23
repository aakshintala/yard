//! The app's icons, and the glyph buttons drawn from them (app.md, "Glyphs and words on
//! buttons"). Each is the mock's style: a 24-unit outline with no fill, stroked 2 wide with round
//! ends in the colour it is drawn in (`currentColor`). The tab icons are the phone mock's own
//! (`yard/docs/design/mocks/phone/index.html`, `HOME`, `INBOX`, `TIX`, `MAG`, `GEAR` and the
//! new-thread plus); the rest are drawn to match. A glyph is never a text character such as ⚙,
//! ×, ⋯, › or ✓: those draw at the text's size, too small to see or hit.

use rune::{El, Icon, icon};
use rune_kit::{IconButton, IconButtonVariant};

/// A glyph button's icon is this many points square.
pub const GLYPH: f32 = 20.0;

/// A glyph button's target is at least this many points square.
pub const TARGET: f32 = 44.0;

macro_rules! icons {
    ($($(#[$doc:meta])* $name:ident = $key:literal, $body:literal;)*) => {
        $(
            $(#[$doc])*
            pub static $name: Icon = Icon::svg(
                $key,
                concat!(
                    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                    $body,
                    "</svg>"
                ),
            );
        )*
    };
}

icons! {
    /// The Home tab.
    HOME = "tab-home", r#"<path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6h-6v6H4a1 1 0 0 1-1-1Z"/>"#;
    /// The Inbox tab.
    INBOX = "tab-inbox", r#"<path d="M3 13h5l1.5 3h5L16 13h5"/><path d="M5.5 5h13L21 13v6a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-6Z"/>"#;
    /// The Tickets tab.
    TICKETS = "tab-tickets", r#"<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M8 8h8M8 12h8M8 16h5"/>"#;
    /// The Search tab: a magnifier.
    SEARCH = "tab-search", r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>"#;
    /// Settings: the mock's gear.
    GEAR = "gear", r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"/>"#;
    /// Send: an arrow pointing up.
    SEND = "send", r#"<path d="M12 19V5"/><path d="m5 12 7-7 7 7"/>"#;
    /// Back: a chevron pointing left.
    BACK = "back", r#"<path d="m15 18-6-6 6-6"/>"#;
    /// Attach: the mock's plus.
    PLUS = "plus", r#"<path d="M12 5v14M5 12h14"/>"#;
    /// A number stepper's less: a minus.
    MINUS = "minus", r#"<path d="M5 12h14"/>"#;
    /// Previous: a chevron pointing up.
    UP = "up", r#"<path d="m18 15-6-6-6 6"/>"#;
    /// Next: a chevron pointing down.
    DOWN = "down", r#"<path d="m6 9 6 6 6-6"/>"#;
    /// Close, remove and clear: ×.
    CLOSE = "close", r#"<path d="M18 6 6 18M6 6l12 12"/>"#;
    /// Share: a box with an arrow out of it.
    SHARE = "share", r#"<path d="M12 3v12"/><path d="m7 8 5-5 5 5"/><path d="M5 13v6a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-6"/>"#;
    /// Retry: a circular arrow.
    RETRY = "retry", r#"<path d="M21 12a9 9 0 1 1-2.6-6.4"/><path d="M21 3v6h-6"/>"#;
    /// The channel's shelf: a pile of cards.
    SHELF = "shelf", r#"<rect x="4" y="10" width="16" height="11" rx="2"/><path d="M6 6.5h12M8 3h8"/>"#;
    /// A file on a shelf: a page with its corner folded.
    FILE = "file", r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8Z"/><path d="M14 3v5h5"/>"#;
    /// A link on a shelf: two links of a chain.
    LINK = "link", r#"<path d="M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7"/><path d="M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7"/>"#;
    /// More: three dots in a row.
    MORE = "more", r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#;
    /// A row that opens a screen: a chevron pointing right.
    OPENS = "opens", r#"<path d="m9 18 6-6-6-6"/>"#;
    /// Done, read or chosen: a tick.
    CHECK = "check", r#"<path d="M20 6 9 17l-5-5"/>"#;
}

/// `svg` drawn `size` points square, out of the accessibility tree: a mark that is not a button,
/// or one whose holder carries the name.
pub fn mark(svg: &'static Icon, size: f32, ink: rune::Color) -> El {
    icon(svg, size).color(ink).a11y_hidden()
}

/// A glyph button: `svg` at `GLYPH` points in a `TARGET` point square, named `name` for a screen
/// reader and shown as the tooltip while the pointer rests on it on the Mac.
pub fn glyph(svg: &'static Icon, name: impl Into<String>) -> IconButton {
    glyph_sized(svg, name, GLYPH)
}

/// The Settings gear's icon is this many points square, in the same `TARGET` point square.
pub const GEAR_SIZE: f32 = 22.0;

/// `glyph` with the icon drawn `size` points square.
pub fn glyph_sized(svg: &'static Icon, name: impl Into<String>, size: f32) -> IconButton {
    IconButton::from_el_with(move |ink| icon(svg, size).color(ink))
        .variant(IconButtonVariant::Ghost)
        .side(TARGET)
        .help(name)
}

/// Send, filled in the ink: the thread's reply and the box at a channel's foot.
pub fn send(name: impl Into<String>) -> IconButton {
    glyph(&SEND, name).variant(IconButtonVariant::Contrast)
}

/// Back: the left chevron, keyed `back`, that returns to the screen under this one.
pub fn back(k: &rune_kit::Kit) -> El {
    glyph(&BACK, "Back")
        .mirror_in_rtl(true)
        .on_press(super::back)
        .build(k)
        .key("back")
}

/// Tests only: the element keyed `key` is a glyph button named `name`, with `name` as its
/// tooltip, a target at least `TARGET` points square, an icon drawn inside it, and no text.
#[cfg(test)]
pub(crate) fn assert_glyph(rt: &rune::Runtime<super::State>, key: &str, name: &str) {
    let all = crate::ui_tests::on_screen(rt);
    let e = all
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"));
    assert_eq!(e.accessible_name.as_deref(), Some(name), "{key}'s name");
    assert_eq!(e.help.as_deref(), Some(name), "{key}'s tooltip");
    let r = e.rect;
    assert!(r[2] >= TARGET && r[3] >= TARGET, "{key} is {r:?}");
    let inside = all.iter().filter(|t| {
        t.text.is_some()
            && t.rect[0] >= r[0]
            && t.rect[1] >= r[1]
            && t.rect[0] + t.rect[2] <= r[0] + r[2]
            && t.rect[1] + t.rect[3] <= r[1] + r[3]
    });
    assert_eq!(inside.count(), 0, "{key} draws text, not its glyph");
    let drawn = all.iter().filter(|i| {
        i.role == "icon"
            && i.rect[2] > 0.0
            && i.rect[3] > 0.0
            && i.rect[0] >= r[0]
            && i.rect[1] >= r[1]
            && i.rect[0] + i.rect[2] <= r[0] + r[2]
            && i.rect[1] + i.rect[3] <= r[1] + r[3]
    });
    assert!(drawn.count() > 0, "{key} draws no icon");
}

#[cfg(test)]
mod tests {
    use super::{SHELF, assert_glyph};
    use crate::fixtures::Fake;
    use crate::ui::attach::{Attached, Up};
    use crate::ui::thread::tests::opened;
    use crate::ui::{Screen, State};
    use crate::ui_tests::{MAC, PHONE, home_ready, settings_open};
    use std::sync::Arc;

    #[test]
    fn shelf_icon_is_the_specified_pile_of_cards() {
        assert_eq!(
            format!("{SHELF:?}"),
            "Icon { name: \"shelf\", view: 0.0, body: \"<svg viewBox=\\\"0 0 24 24\\\" fill=\\\"none\\\" stroke=\\\"currentColor\\\" stroke-width=\\\"2\\\" stroke-linecap=\\\"round\\\" stroke-linejoin=\\\"round\\\"><rect x=\\\"4\\\" y=\\\"10\\\" width=\\\"16\\\" height=\\\"11\\\" rx=\\\"2\\\"/><path d=\\\"M6 6.5h12M8 3h8\\\"/></svg>\" }"
        );
    }

    /// Every glyph control this ticket changed on a screen the table can open, with the key it
    /// draws under and its action's name: each is named, has the name as its tooltip, a 44 point
    /// target and an icon, not text. Tickets' Back, search and Close, a ticket's More, the
    /// finder and the image viewer's Retry are asserted in their own screens' tests.
    #[test]
    fn every_changed_control_is_a_named_glyph_with_a_44_point_target_and_an_icon() {
        let mut rt = home_ready(PHONE);
        assert_glyph(&rt, "home-settings", "Settings");
        settings_open(&mut rt);
        assert_glyph(&rt, "back", "Back");

        let fake = Arc::new(Fake::console());
        let rt = crate::ui::channel::tests::opened(&fake, MAC, "channel-identities");
        assert_glyph(&rt, "compose-send", "Send");

        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        rt.update(|st: &mut State, _| {
            let Screen::Thread(t) = st.top_mut() else {
                panic!("a thread")
            };
            t.files = vec![Attached::held("a.txt"), Attached::held("b.txt")];
            *t.files[1].up.lock().unwrap() = Up::Failed("Could not upload".into());
        });
        rt.frame(1.0 / 60.0);
        for (key, name) in [
            ("send", "Send"),
            ("attach", "Attach"),
            ("chip-remove-0", "Remove a.txt"),
            ("chip-remove-1", "Remove b.txt"),
            ("chip-retry-1", "Retry"),
        ] {
            assert_glyph(&rt, key, name);
        }
    }
}
