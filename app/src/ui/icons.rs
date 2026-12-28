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
    /// The Recent tab.
    CLOCK = "tab-recent", r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#;
    /// The Tickets tab.
    TICKETS = "tab-tickets", r#"<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M8 8h8M8 12h8M8 16h5"/>"#;
    /// The Search tab: a magnifier.
    SEARCH = "tab-search", r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4-4"/>"#;
    /// Settings: the mock's gear.
    GEAR = "gear", r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1Z"/>"#;
    /// System at a glance: a dial with its needle, for the System panel.
    GLANCE = "glance", r#"<path d="M5.6 19a9 9 0 1 1 12.8 0Z"/><path d="m12 13 3.5-4"/>"#;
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
    /// Copy a code block: one sheet on another.
    COPY = "copy",
        r#"<rect x="8" y="8" width="14" height="14" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#;
    /// Done, read or chosen: a tick.
    CHECK = "check", r#"<path d="M20 6 9 17l-5-5"/>"#;
    /// More on the hover bar: three dots in a column.
    MORE_DOWN = "more-down", r#"<circle cx="12" cy="5" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="12" cy="19" r="1"/>"#;
    /// Add reaction: a face with a plus.
    REACT = "react", r#"<path d="M21 11a9 9 0 1 1-8-8"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><path d="M9 9h.01M15 9h.01"/><path d="M16 5h6M19 2v6"/>"#;
    /// Reply in thread: an arrow turning back.
    REPLY = "reply", r#"<path d="m9 17-5-5 5-5"/><path d="M4 12h12a4 4 0 0 1 4 4v2"/>"#;
    /// Forward: an arrow turning on.
    FORWARD = "forward", r#"<path d="m15 17 5-5-5-5"/><path d="M20 12H8a4 4 0 0 0-4 4v2"/>"#;
    /// A status dot, filled: parked, and a bullet.
    DOT = "dot", r#"<circle cx="12" cy="12" r="6" fill="currentColor"/>"#;
    /// Running: a dot in a ring.
    RUNNING = "running", r#"<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3" fill="currentColor"/>"#;
    /// Ready: a ring.
    RING = "ring", r#"<circle cx="12" cy="12" r="8"/>"#;
    /// Blocked: a minus in a ring.
    BLOCKED = "blocked", r#"<circle cx="12" cy="12" r="9"/><path d="M8 12h8"/>"#;
    /// Held: a dashed ring.
    HELD = "held", r#"<path d="M10.1 3.2a9 9 0 0 1 3.8 0M17.6 4.7a9 9 0 0 1 1.7 1.7M20.8 10.1a9 9 0 0 1 0 3.8M19.3 17.6a9 9 0 0 1-1.7 1.7M13.9 20.8a9 9 0 0 1-3.8 0M6.4 19.3a9 9 0 0 1-1.7-1.7M3.2 13.9a9 9 0 0 1 0-3.8M4.7 6.4a9 9 0 0 1 1.7-1.7"/>"#;
    /// Bad, in a system mark's disc: an exclamation mark.
    BANG = "bang", r#"<path d="M12 4v10M12 20h.01"/>"#;
    /// Paused, in a system mark's disc: two bars.
    PAUSE = "pause", r#"<path d="M8 5v14M16 5v14"/>"#;
    /// An item not done: an empty box.
    BOX = "box", r#"<rect x="4" y="4" width="16" height="16" rx="2"/>"#;
    /// An item done: a ticked box.
    BOX_TICKED = "box-ticked", r#"<rect x="4" y="4" width="16" height="16" rx="2"/><path d="m8 12 3 3 5-6"/>"#;
    /// The handle a row is dragged by.
    GRIP = "grip", r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#;
    /// Before General's name, and any channel named with no kind: a hash.
    HASH = "hash", r#"<path d="M5 9h15M4 15h15M10 4 8 20M16 4l-2 16"/>"#;
    /// Before a piece of work's name: a diamond.
    DIAMOND = "diamond", r#"<path d="M12 3 21 12 12 21 3 12Z"/>"#;
    /// Before a stream's name: two waves.
    WAVES = "waves", r#"<path d="M3 9c3-3 6-3 9 0s6 3 9 0"/><path d="M3 16c3-3 6-3 9 0s6 3 9 0"/>"#;
}

/// A fold's chevron, `size` points square: down while `open`, else right.
pub fn fold(open: bool, size: f32, ink: rune::Color) -> El {
    mark(if open { &DOWN } else { &OPENS }, size, ink)
}

/// `svg` drawn `size` points square, out of the accessibility tree: a mark that is not a button,
/// or one whose holder carries the name.
pub fn mark(svg: &'static Icon, size: f32, ink: rune::Color) -> El {
    icon(svg, size).color(ink).a11y_hidden()
}

/// A list's bullet: a dot one line of `font` high, so it stands beside the item's first line.
pub fn bullet(font: rune::TextStyle, ink: rune::Color) -> El {
    rune::row()
        .h(font.line_height)
        .shrink_by(0.0)
        .center_y()
        .child(mark(&DOT, font.size * 0.7, ink))
}

/// `words` as a list's item: a bullet before them.
pub fn bulleted(words: El, font: rune::TextStyle, ink: rune::Color) -> El {
    rune::row()
        .w_full()
        .gap(6.0)
        .child(bullet(font, ink))
        .child(words)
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

/// Tests only: the one icon in the element keyed `key` is an arrow pointing up.
#[cfg(test)]
pub(crate) fn assert_up_arrow(rt: &mut rune::Runtime<super::State>, key: &str) {
    let within = format!("{key}/");
    let icons: Vec<_> = rt
        .elements()
        .iter()
        .filter(|e| e.role == "icon" && e.path.contains(&within))
        .map(|e| e.rect)
        .collect();
    let [icon] = icons[..] else {
        panic!("{key} draws {icons:?}, not one icon");
    };
    // The tip, both sides of the head below it and the foot of the stem; then beside the
    // stem's foot and above the head's ends.
    assert_shape(
        rt,
        icon,
        &format!("{key}'s arrow"),
        &[(12.0, 5.5), (8.5, 8.5), (15.5, 8.5), (12.0, 18.0)],
        &[(6.0, 18.0), (18.0, 18.0), (5.0, 5.0), (19.0, 5.0)],
    );
}

/// Tests only: the icon drawn in `rect` has ink at each `inked` point of its 24-unit view and
/// none at any `bare` one. It is told by the pixels it renders: Rune's element list does not
/// say which icon an element is.
#[cfg(test)]
pub(crate) fn assert_shape(
    rt: &mut rune::Runtime<super::State>,
    rect: [f32; 4],
    what: &str,
    inked: &[(f32, f32)],
    bare: &[(f32, f32)],
) {
    let all = rt.elements();
    let root = all.iter().find(|e| e.key.as_deref() == Some("kit-root"));
    let root = root.expect("the kit's root is keyed").rect;
    let [x, y, w, h] = rect;
    let (pw, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = pw as f32 / root[2];
    // The colour at a point of the icon's 24-unit view.
    let at = |(ux, uy): (f32, f32)| {
        let px = ((x - root[0] + ux / 24.0 * w) * scale) as u32;
        let py = ((y - root[1] + uy / 24.0 * h) * scale) as u32;
        let i = ((py * pw + px) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2]]
    };
    let ground = at((0.5, 0.5));
    let has_ink = |point| {
        let off = at(point).into_iter().zip(ground);
        off.map(|(a, b)| u32::from(a.abs_diff(b))).sum::<u32>() > 96
    };
    for &point in inked {
        assert!(has_ink(point), "{what} has nothing at {point:?}");
    }
    for &point in bare {
        assert!(!has_ink(point), "{what} has ink at {point:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::{SHELF, assert_glyph};
    use crate::fixtures::Fake;
    use crate::ui::attach::{Attached, Up};
    use crate::ui::thread::tests::opened;
    use crate::ui::{Screen, State};
    use crate::ui_tests::{MAC, PHONE, WIDE, home_ready, settings_open};
    use std::sync::Arc;

    #[test]
    fn shelf_icon_is_the_specified_pile_of_cards() {
        assert_eq!(
            format!("{SHELF:?}"),
            "Icon { name: \"shelf\", view: 0.0, body: \"<svg viewBox=\\\"0 0 24 24\\\" fill=\\\"none\\\" stroke=\\\"currentColor\\\" stroke-width=\\\"2\\\" stroke-linecap=\\\"round\\\" stroke-linejoin=\\\"round\\\"><rect x=\\\"4\\\" y=\\\"10\\\" width=\\\"16\\\" height=\\\"11\\\" rx=\\\"2\\\"/><path d=\\\"M6 6.5h12M8 3h8\\\"/></svg>\" }"
        );
    }

    #[test]
    fn home_new_thread_is_drawn_not_typed() {
        let rt = home_ready(PHONE);
        let texts = crate::ui_tests::texts(&rt);
        assert!(!texts.iter().any(|t| t == "+"), "a typed +: {texts:?}");
    }

    /// Every glyph control this ticket changed on a screen the table can open, with the key it
    /// draws under and its action's name: each is named, has the name as its tooltip, a 44 point
    /// target and an icon, not text. Tickets' Back, search and Close, a ticket's More, the
    /// finder and the image viewer's Retry are asserted in their own screens' tests.
    #[test]
    fn every_changed_control_is_a_named_glyph_with_a_44_point_target_and_an_icon() {
        let mut rt = home_ready(PHONE);
        assert_glyph(&rt, "home-settings", "Settings");
        assert_glyph(&rt, "home-glance", "System at a glance");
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

    /// The hover bar, the + buttons, the iPhone box's Send and the Tickets menus draw icons of
    /// 20 to 22 points.
    #[test]
    fn hover_bar_attach_new_thread_and_tickets_menus_draw_icons() {
        let drawn = |rt: &rune::Runtime<State>, key: &str| {
            let all = crate::ui_tests::on_screen(rt);
            let e = all
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("no {key}"));
            let [x, y, w, h] = e.rect;
            let icons: Vec<_> = all
                .iter()
                .filter(|i| i.role == "icon" && i.path.starts_with(&e.path))
                .map(|i| i.rect)
                .collect();
            assert!(
                icons.iter().any(|r| (20.0..=22.0).contains(&r[2])
                    && r[0] >= x
                    && r[1] >= y
                    && r[0] + r[2] <= x + w
                    && r[1] + r[3] <= y + h),
                "{key} at {:?} draws {icons:?}",
                e.rect
            );
        };
        drawn(&home_ready(PHONE), "home-new");

        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        drawn(&rt, "attach-plus");
        // The iPhone box shows Send once it holds something to send.
        rt.update(|st: &mut State, _| {
            let Screen::Thread(t) = st.top_mut() else {
                panic!("a thread")
            };
            t.files = vec![Attached::held("a.txt")];
        });
        rt.frame(1.0 / 60.0);
        drawn(&rt, "send");
        super::assert_up_arrow(&mut rt, "send");

        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        let [x, y, w, h] = crate::ui_tests::rect(&rt, "acts-91");
        rt.pointer_move(x + w / 2.0, y + h / 2.0);
        for _ in 0..2 {
            rt.frame(1.0 / 60.0);
        }
        for tool in ["add", "reply", "forward", "more"] {
            drawn(&rt, &format!("acts-91-{tool}"));
        }

        let rt = crate::ui::tickets::tests::listed(WIDE);
        for menu in ["state", "filters", "sort"] {
            drawn(&rt, &format!("tickets-{menu}"));
        }
    }

    /// No string or character the app draws is only a typed glyph or mark, or starts or ends
    /// with one (app.md, "Glyphs and words on buttons"): it is an icon from this file. Emoji
    /// reactions, keyboard keys and a diff's signs are not glyphs.
    #[test]
    fn no_string_the_app_draws_is_a_typed_glyph() {
        fn glyph(c: char) -> bool {
            matches!(c, '\u{2190}'..='\u{2bff}' | '•' | '‖' | '‹' | '›' | '×')
                && !matches!(c, '⌘' | '⌥' | '⇧' | '⌃' | '⏎')
        }
        /// One escape, read from after its backslash: nothing where the line ends.
        fn unescape(chars: &mut std::str::Chars) -> Option<char> {
            match chars.next() {
                Some('n') => Some('\n'),
                Some('r') => Some('\r'),
                Some('t') => Some('\t'),
                Some('0') => Some('\0'),
                Some('x') => {
                    let hex: String = chars.by_ref().take(2).collect();
                    u8::from_str_radix(&hex, 16).ok().map(char::from)
                }
                Some('u') => {
                    let hex: String = chars
                        .by_ref()
                        .skip(1)
                        .take_while(|c| *c != '}')
                        .filter(|c| *c != '_')
                        .collect();
                    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                }
                // A quote or a backslash.
                other => other,
            }
        }
        /// Whether a character literal after `before` is compared or searched for, not drawn.
        fn only_read(before: &str) -> bool {
            // A byte.
            if let Some(head) = before.strip_suffix('b')
                && !head.ends_with(|c: char| c.is_alphanumeric() || c == '_')
            {
                return true;
            }
            let before = before.trim_end_matches(['[', ' ']);
            ["strip_prefix(", "starts_with(", "_matches(", "==", "!="]
                .iter()
                .any(|read| before.ends_with(read))
                // The first pattern of `matches!`.
                || before.rsplit_once("matches!(").is_some_and(|(_, args)| {
                    args.strip_suffix(',')
                        .is_some_and(|value| !value.contains([',', '(', ')']))
                })
        }
        /// The literals of one line of Rust that may be drawn, each escape read as its
        /// character: every string, and every character that is not only read.
        fn literals(line: &str) -> Vec<String> {
            let mut out = Vec::new();
            let mut chars = line.chars();
            // Where the last character only read ended: those listed after it are read too.
            let mut read_to = None;
            while let Some(c) = chars.next() {
                if c == '\'' {
                    let start = line.len() - chars.as_str().len() - 1;
                    let mut ahead = chars.clone();
                    let held = match ahead.next() {
                        Some('\\') => unescape(&mut ahead),
                        other => other,
                    };
                    // With no closing quote it is a lifetime or a loop's label.
                    if ahead.next() != Some('\'') {
                        continue;
                    }
                    chars = ahead;
                    let listed = read_to.is_some_and(|at| {
                        let between: &str = &line[at..start];
                        between.chars().all(|c| matches!(c, ' ' | ',' | '|'))
                    });
                    if listed || only_read(&line[..start]) {
                        read_to = Some(line.len() - chars.as_str().len());
                    } else {
                        out.extend(held.map(String::from));
                    }
                } else if c == '"' {
                    let mut s = String::new();
                    while let Some(c) = chars.next() {
                        match c {
                            '"' => break,
                            '\\' => s.extend(unescape(&mut chars)),
                            c => s.push(c),
                        }
                    }
                    out.push(s);
                }
            }
            out
        }
        fn typed(s: &str) -> bool {
            let s = s.trim();
            matches!(s, "+" | "!" | "#")
                || s.chars().next().is_some_and(glyph)
                || s.chars().last().is_some_and(glyph)
        }
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("src/ui") {
                let path = entry.expect("a file").path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if name.contains("tests") {
                    continue;
                }
                if path.is_dir() {
                    walk(&path, found);
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("source");
                // Up to the file's test module, however it is declared.
                let code = source
                    .match_indices("#[cfg(test)]\n")
                    .find(|(at, m)| {
                        let next = source[at + m.len()..].lines().next();
                        next.is_some_and(|l| l.starts_with("mod ") || l.contains(" mod "))
                    })
                    .map_or(source.as_str(), |(at, _)| &source[..at]);
                for (n, line) in code.lines().enumerate() {
                    // Read, not drawn: the "#" the owner just typed, and Markdown's list
                    // marks. Drawn, but no glyph: a diff's signs.
                    if line.trim_start().starts_with("//")
                        || line.contains(r#"inserted == "#)
                        || line.contains(r#"["- ", "* ", "+ ""#)
                        || line.contains("side('−'")
                        || line.contains("side('+'")
                    {
                        continue;
                    }
                    for s in literals(line).iter().filter(|s| typed(s)) {
                        found.push(format!("{}:{}: {s:?}", path.display(), n + 1));
                    }
                }
            }
        }
        assert!(typed("☺+") && typed("✓ {name}") && typed("{} \u{25be}") && typed("+"));
        assert_eq!(literals(r#"text("\u{2713}")"#), ["✓"]);
        for escaped in [
            r"\x2b",
            r"\x21",
            r"\x23",
            r"\u{00_2b}",
            r"\n+\t",
            r"\x2b {name}\u{25be}",
        ] {
            let line = format!(r#"text("{escaped}")"#);
            assert!(literals(&line).iter().any(|s| typed(s)), "{line}");
        }
        assert_eq!(literals(r#"f("a\"\\", "\x2b")"#), ["a\"\\", "+"]);
        for drawn in [
            "text('✓'.to_string())",
            r"text('\u{2713}'.to_string())",
            r"text(String::from('\x2b'))",
            "label.push('▾')",
            "let fold = if open { '▾' } else { '▸' };",
            "if c == ' ' { text('•'.to_string()) }",
        ] {
            assert!(literals(drawn).iter().any(|s| typed(s)), "{drawn}");
        }
        for read in [
            "rest.strip_prefix(['-', '*', '+'])",
            "url.trim_end_matches(['.', '!'])",
            "if c == '#' && n != '+' {",
            "matches!(n, '/' | '!' | '?')",
            "b'#' => {}",
            "fn f<'a>(x: &'a str) -> &'a str {",
        ] {
            assert!(!literals(read).iter().any(|s| typed(s)), "{read}");
        }
        assert!(!typed("a → b") && !typed("⌘K") && !typed("+1"));
        let mut found = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui"),
            &mut found,
        );
        assert!(found.is_empty(), "draw an icon instead: {found:#?}");
    }
}
