//! The app's colours and which of them it draws in (app.md, The page in the app, "the colours",
//! and Theme): light is Rune's neutral kit (with a grey off switch), dark follows a terminal
//! theme's colours, here Ghostty's "12-bit Rainbow". A theme is one [`Theme`] of values; another
//! is one more constant beside [`RAINBOW_12BIT`]. Light or dark is "System", which follows the
//! device, "Light" or "Dark", chosen on Settings' "Theme" row. The choice is kept in the device's
//! settings, never sent to `yardd`. The app draws its own screens in it; this also tells what the
//! system draws for the app.
//!
//! Edit for: a theme's values, how a kit is built from them, or the light and dark choice.

use rune::color::{srgb_decode, srgb_encode};
use rune::prefs::Prefs;
use rune::{Color, ColorScheme, El, StatusBarStyle, SystemChrome, TextStyle, Tx, text};
use rune_kit::{
    Kit, PaletteFocus, PaletteSeed, RadioGroup, RadioItem, SegmentedControl, SegmentedMetrics,
    StateColors, legible_on_all,
};

use super::State;

/// A theme's colours as 0xRRGGBB in sRGB, named for what the kit uses each for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Theme {
    /// The page, and the colour the layers step from.
    pub(crate) bg: u32,
    /// Text and icons.
    pub(crate) fg: u32,
    /// Links, accented text, the default button and the focus ring.
    pub(crate) accent: u32,
    pub(crate) danger: u32,
    pub(crate) success: u32,
    pub(crate) warning: u32,
    pub(crate) info: u32,
    /// Ghostty's selection is #606060, darkened so white text over it reaches 7:1.
    pub(crate) selection: u32,
    /// The fill of a selected tab, a selected row and a field: `bg_deep` in the kit, which the
    /// palette sets to the page and so gives them no fill.
    pub(crate) fill: u32,
}

/// Ghostty's "12-bit Rainbow": background, foreground, bright cyan (12) for the accent, bright
/// red (9) for danger, green (2) for success, yellow (3) for warning, cyan (6) for info, and the
/// theme's selection.
pub(crate) const RAINBOW_12BIT: Theme = Theme {
    bg: 0x040404,
    fg: 0xfeffff,
    accent: 0x00b0c0,
    danger: 0xc06060,
    success: 0x40d080,
    warning: 0xe09040,
    info: 0x0090c0,
    selection: 0x585858,
    fill: 0x333333,
};

/// The theme dark draws in.
pub(crate) const DARK: Theme = RAINBOW_12BIT;

/// The contrast a state's text keeps on its own fill and on the surfaces it is drawn over.
const STATE_TEXT: f32 = 4.5;

/// The kit the app draws in: Rune's neutral light with a grey track under a switch that is off,
/// or [`DARK`].
pub(crate) fn kit(dark: bool) -> Kit {
    if dark { DARK.kit() } else { light() }
}

/// Page typography, scaled with the kit like the rest of the app.
pub(crate) fn page_title(k: &Kit) -> TextStyle {
    k.text(TextStyle::new(22.0, 600.0).lh(28.0))
}

pub(crate) fn page_heading(k: &Kit) -> TextStyle {
    k.text(TextStyle::new(18.0, 600.0).lh(24.0))
}

pub(crate) fn page_number(k: &Kit) -> TextStyle {
    k.text(TextStyle::new(28.0, 600.0).lh(34.0))
}

/// Rune's neutral light, but a switch that is off has the grey of a control that is off: the
/// neutral kit fills its track (`layer_04`, which only a switch reads) as white as its thumb and
/// the page.
fn light() -> Kit {
    let mut k = Kit::neutral(false);
    k.c.layer_04 = k.c.layer_03;
    k
}

/// The highlight of selected text in a field or selectable text: dark's theme selection, light's
/// own `Kit::selection`. Set on each field (`selection_color`) and on selectable Markdown
/// ([`select_tree`]), as Rune's kit holds no token for it.
pub(crate) fn selection(k: &Kit) -> Color {
    if k.dark {
        rgb(DARK.selection)
    } else {
        k.selection()
    }
}

/// `el` and everything under it with the selection highlight of [`selection`]: Rune's Markdown
/// takes `Kit::selection` and offers no setter, so its text is set after it is built.
pub(crate) fn select_tree(mut el: rune::El, k: &Kit) -> rune::El {
    let kids = std::mem::take(&mut el.children);
    let mut el = el.selection_color(selection(k));
    el.extend_children(kids.into_iter().map(|c| select_tree(c, k)));
    el
}

/// `0xRRGGBB` in sRGB as a colour.
pub(crate) fn rgb(v: u32) -> Color {
    let [_, r, g, b] = v.to_be_bytes();
    Color::srgb_u8(r, g, b)
}

/// `t` of the way from `a` to `b` in OKLab, as Rune's palette mixes its state fills.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.to_oklab(), b.to_oklab());
    Color::from_oklab(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

/// `c` laid over the opaque `under` as a browser blends it, in sRGB.
fn over(c: Color, under: Color) -> Color {
    let m = |t: f32, u: f32| srgb_decode(srgb_encode(t) * c.a + srgb_encode(u) * (1.0 - c.a));
    Color {
        r: m(c.r, under.r),
        g: m(c.g, under.g),
        b: m(c.b, under.b),
        a: 1.0,
    }
}

/// WCAG contrast of `text` drawn over `surface`, each laid over the page first.
fn contrast(k: &Kit, text: Color, surface: Color) -> f32 {
    let surface = over(surface, k.c.page);
    let text = over(text, surface);
    let (a, b) = (text.luminance(), surface.luminance());
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The surfaces the app draws text over.
fn surfaces(k: &Kit) -> [Color; 6] {
    let c = &k.c;
    [
        c.page,
        c.bg_base,
        c.layer_01,
        c.surface_raised,
        c.bg_deep,
        c.surface_hover,
    ]
}

/// `text`, raised only as far as it must for each of `under` to give it the contrast `was`
/// gives the same text over the matching one of `was_under`: the theme keeps what neutral dark
/// gives each pair.
fn held(
    k: &Kit,
    was: &Kit,
    text: fn(&Kit) -> Color,
    under: &[Color],
    was_under: &[Color],
) -> Color {
    let mut now = text(k);
    for (&u, &w) in under.iter().zip(was_under) {
        let want = contrast(was, text(was), w) + 0.02;
        now = legible_on_all(now, &[over(u, k.c.page)], want);
    }
    now
}

impl Theme {
    /// The kit from the theme's background, foreground and accent (focus ring in the accent),
    /// with its four states in the theme's colours. A state's fill and border mix its colour
    /// into the surface as Rune's palette does; its text and icon are the colour, moved only as
    /// far as it must to read on its fill and on the page and first layer under it.
    pub(crate) fn kit(&self) -> Kit {
        let seed = PaletteSeed {
            bg: rgb(self.bg),
            fg: rgb(self.fg),
            accent: rgb(self.accent),
        };
        let mut k = Kit::from_palette_focus(seed, PaletteFocus::Accent);
        // Before the states and the held text below, which are measured over every surface.
        k.c.bg_deep = rgb(self.fill);
        let (page, layer, deep) = (k.c.page, k.c.layer_01, k.c.bg_deep);
        let neutral = Kit::neutral(true);
        let state = |hue: u32, was: StateColors, plain: StateColors| {
            let hue = rgb(hue);
            // Rune's fill is `mix(surface, fg, 0.12)`, the surface being the page lifted off
            // pure black; it is not public, so it is recovered from the role Rune built.
            let base = mix(was.bg, was.fg, -0.12 / 0.88);
            let bg = mix(base, hue, 0.12);
            let border = mix(base, hue, 0.35);
            let mut fg = legible_on_all(hue, &[bg, page, layer, deep], STATE_TEXT);
            // And the contrast neutral dark gives its state's text on each of those.
            let (nb, np, nl) = (plain.bg, neutral.c.page, neutral.c.layer_01);
            for (u, n) in [(bg, nb), (page, np), (layer, nl)] {
                let want = contrast(&neutral, plain.fg, n) + 0.02;
                fg = legible_on_all(fg, &[over(u, page)], want);
            }
            StateColors {
                bg,
                fg,
                border,
                icon: fg,
            }
        };
        k.c.danger = state(self.danger, k.c.danger, neutral.c.danger);
        k.c.success = state(self.success, k.c.success, neutral.c.success);
        k.c.warning = state(self.warning, k.c.warning, neutral.c.warning);
        k.c.info = state(self.info, k.c.info, neutral.c.info);
        let was = Kit::neutral(true);
        // Text is held over every surface and over the theme's selection, against neutral
        // dark's own selection (the accent at 30%), not the theme's.
        let mut mine = surfaces(&k).to_vec();
        mine.push(rgb(self.selection));
        let mut theirs = surfaces(&was).to_vec();
        theirs.push(was.selection());
        k.c.text_muted = held(&k, &was, |k| k.c.text_muted, &mine, &theirs);
        k.c.text_faint = held(&k, &was, |k| k.c.text_faint, &mine, &theirs);
        k.c.text_accent = held(&k, &was, |k| k.c.text_accent, &mine, &theirs);
        k
    }
}

/// Where the choice is kept in the app's settings.
const KEY: &str = "theme";

/// The choices as the row shows them, each with the word it is kept as.
const CHOICES: [(ColorScheme, &str, &str); 3] = [
    (ColorScheme::System, "system", "System"),
    (ColorScheme::Light, "light", "Light"),
    (ColorScheme::Dark, "dark", "Dark"),
];

/// The choice kept in `prefs`; "System" when none is kept or what is kept does not read.
pub(crate) fn kept(prefs: &Prefs) -> ColorScheme {
    crate::prefs::get::<String>(prefs, KEY)
        .and_then(|kept| CHOICES.iter().find(|(_, word, _)| *word == kept))
        .map_or(ColorScheme::System, |(theme, ..)| *theme)
}

/// Whether the app draws dark: what `theme` says, or else what the device does.
pub(super) fn dark(theme: ColorScheme, system_dark: bool) -> bool {
    match theme {
        ColorScheme::System => system_dark,
        ColorScheme::Light => false,
        ColorScheme::Dark => true,
    }
}

/// The iPhone's status bar under `theme`: light marks over a dark app, dark over a light one.
pub(super) fn chrome(theme: ColorScheme) -> SystemChrome {
    SystemChrome::new().status_bar_style(match theme {
        ColorScheme::System => StatusBarStyle::Auto,
        ColorScheme::Light => StatusBarStyle::Dark,
        ColorScheme::Dark => StatusBarStyle::Light,
    })
}

/// Draws in `to` from the next frame, keeps it, and tells the system: the window's title bar, the
/// Mac's menus and the iPhone's status bar.
fn set(st: &mut State, to: ColorScheme, tx: &mut Tx) {
    if let Some((_, word, _)) = CHOICES.iter().find(|(theme, ..)| *theme == to) {
        st.put(KEY, word);
    }
    st.theme = to;
    // Both, as the Mac's window holds the choice it opened with over the app's.
    tx.set_color_scheme(to);
    if let Some(handle) = &st.handle {
        handle.set_color_scheme(to);
    }
    tx.set_system_chrome(chrome(to));
}

/// The space left and right of the row's content.
const INSET: f32 = 16.0;

/// Settings' "Theme" row in a pane `width` points wide: the label, and the three choices beside it,
/// or under it when the text is too large for both.
pub(super) fn row(theme: ColorScheme, k: &Kit, width: f32) -> El {
    rune::row()
        .key("settings-theme")
        .w_full()
        .flex_wrap()
        .px(INSET)
        .py(10.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Theme")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .wrap(),
        )
        .child(choices(theme, k, width - 2.0 * INSET))
}

/// The three choices in `room` points: one control in a line, or one over the other when a word
/// would be cut in a third of the line.
fn choices(theme: ColorScheme, k: &Kit, room: f32) -> El {
    let padding = SegmentedMetrics::kit(k).padding_x;
    let widest = CHOICES
        .iter()
        .map(|(_, _, label)| rune::text::measure(label, &[], k.ty.ui, None).0)
        .fold(0.0, f32::max);
    if (widest + 2.0 * padding) * CHOICES.len() as f32 > room {
        let mut group = RadioGroup::new().label("Theme").hide_label();
        for (to, word, label) in CHOICES {
            group = group.item(
                RadioItem::new(label, to == theme)
                    .key(format!("theme-{word}"))
                    // A word wider than the pane, at the largest text, breaks.
                    .label_with(move |font, ink| {
                        text(label).font(font).color(ink).wrap_anywhere().min_w(0.0)
                    })
                    .on_select_tx(move |st: &mut State, tx| set(st, to, tx)),
            );
        }
        return group.build(k).key("theme-choice").w_full();
    }
    let selected = CHOICES.iter().position(|(choice, ..)| *choice == theme);
    let mut control = SegmentedControl::new(&CHOICES.map(|(_, _, label)| label), selected)
        .label("Theme")
        .fit();
    for (i, (_, word, _)) in CHOICES.iter().enumerate() {
        control = control.segment_key(i, format!("theme-{word}"));
    }
    control
        .on_pick(|st: &mut State, i, tx| {
            if let Some((to, ..)) = CHOICES.get(i) {
                set(st, *to, tx);
            }
        })
        .build(k)
        .key("theme-choice")
}

#[cfg(test)]
mod tests {

    use super::*;

    /// Each text the app draws with the surfaces it is drawn over, by name.
    fn pairs(k: &Kit, sel: Color) -> Vec<(&'static str, Color, Color)> {
        let c = &k.c;
        let mut out = Vec::new();
        // Text drawn over a selection of it: `sel` is what the kit draws, laid over its page.
        let mut surfaces = surfaces(k).to_vec();
        surfaces.push(sel);
        for (text, t) in [
            ("text_base", c.text_base),
            ("text_muted", c.text_muted),
            ("text_faint", c.text_faint),
            ("text_accent", c.text_accent),
        ] {
            for &s in &surfaces {
                out.push((text, t, s));
            }
        }
        for (name, st) in [
            ("danger", c.danger),
            ("success", c.success),
            ("warning", c.warning),
            ("info", c.info),
        ] {
            out.push((name, st.fg, st.bg));
            out.push((name, st.fg, c.page));
            out.push((name, st.fg, c.layer_01));
        }
        out.push(("text_inverse", c.text_inverse, c.bg_inverse));
        out.push(("text_contrast", c.text_contrast, c.bg_contrast));
        out.push(("submit_fg", c.submit_fg, c.bg_accent));
        // The tick of a chosen Needs you circle (`needs::circle`).
        out.push(("select_tick", crate::ui::needs::check_ink(k), c.text_accent));
        out
    }

    /// The highest WCAG step reached by the neutral pair, or zero below the lowest step.
    fn wcag_step(ratio: f32) -> f32 {
        if ratio >= 7.0 {
            7.0
        } else if ratio >= 4.5 {
            4.5
        } else if ratio >= 3.0 {
            3.0
        } else {
            0.0
        }
    }

    #[test]
    fn dark_selected_and_field_fill_is_distinguishable_from_base() {
        let k = kit(true);
        let ratio = contrast(&k, k.c.bg_deep, k.c.bg_base);
        assert!(
            ratio >= 1.5,
            "bg_deep against bg_base: {ratio:.2}:1, expected at least 1.5:1"
        );
    }

    #[test]
    fn dark_state_text_keeps_its_step_on_the_selected_and_field_fill() {
        let k = kit(true);
        for (name, st) in [
            ("danger", k.c.danger),
            ("success", k.c.success),
            ("warning", k.c.warning),
            ("info", k.c.info),
        ] {
            let ratio = contrast(&k, st.fg, k.c.bg_deep);
            assert!(
                ratio >= STATE_TEXT,
                "{name} text on bg_deep: {ratio:.2}:1, expected {STATE_TEXT}:1"
            );
        }
    }

    #[test]
    fn wcag_steps_use_the_highest_reached_threshold() {
        for (ratio, step) in [
            (2.99, 0.0),
            (3.0, 3.0),
            (4.49, 3.0),
            (4.5, 4.5),
            (6.99, 4.5),
            (7.0, 7.0),
            (10.3, 7.0),
        ] {
            assert_eq!(wcag_step(ratio), step);
        }
    }

    #[test]
    fn every_text_keeps_the_contrast_neutral_dark_gives_it_on_each_surface() {
        let (neutral, theme) = (Kit::neutral(true), kit(true));
        // Neutral dark's own selection is `Kit::selection`, not the theme's `selection`.
        let (was, now) = (
            pairs(&neutral, neutral.selection()),
            pairs(&theme, selection(&theme)),
        );
        assert_eq!(was.len(), now.len());
        let mut short = Vec::new();
        for ((name, a, b), (_, x, y)) in was.into_iter().zip(now) {
            let was = contrast(&neutral, a, b);
            let now = contrast(&theme, x, y);
            let step = wcag_step(was);
            if now < step {
                short.push(format!(
                    "{name}: {now:.2} under {step:.1} (neutral {was:.2})"
                ));
            }
        }
        assert!(short.is_empty(), "{short:#?}");
    }

    #[test]
    fn dark_draws_in_the_themes_colours_and_light_stays_neutral() {
        let c = kit(true).c;
        assert_eq!(c.page, rgb(0x040404));
        assert_eq!(c.text_base, rgb(0xfeffff));
        // The accent is the seed's; the accent text is lifted off it only to read on the selection.
        assert_eq!(c.border_focus, rgb(0x00b0c0));
        // A state's text is the theme's colour, lifted only as far as the contrast it must keep:
        // it stays the same hue.
        let hue = |c: Color| {
            let [_, a, b, _] = c.to_oklab();
            b.atan2(a)
        };
        for (got, want) in [
            (c.danger.fg, 0xc06060),
            (c.success.fg, 0x40d080),
            (c.warning.fg, 0xe09040),
            (c.info.fg, 0x0090c0),
        ] {
            let off = (hue(got) - hue(rgb(want))).abs();
            assert!(off < 0.12, "{got:?} is not the hue of {want:06x}: {off}");
        }
        // Selected text and fields highlight in the theme's selection; light keeps Rune's.
        assert_eq!(selection(&kit(true)), rgb(0x585858));
        assert_eq!(selection(&kit(false)), kit(false).selection());
        let light = kit(false).c;
        assert_eq!(light.page, Kit::neutral(false).c.page);
        assert_eq!(light.danger.fg, Kit::neutral(false).c.danger.fg);
    }
}

#[cfg(test)]
mod select_tests {
    use rune::{el, text};

    use super::*;

    /// The selection colour of each text under `e`.
    fn texts(e: &rune::El, out: &mut Vec<Color>) {
        out.extend(e.text.as_ref().map(|t| t.cold.selection));
        e.children.iter().for_each(|c| texts(c, out));
    }

    #[test]
    fn select_tree_sets_the_selection_of_every_text_under_it() {
        let tree = el()
            .child(el().child(text("a").selectable(true)))
            .child(text("b").selectable(true));
        let tree = select_tree(tree, &kit(true));
        let mut found = Vec::new();
        texts(&tree, &mut found);
        assert_eq!(found, vec![rgb(0x585858); 2]);
    }
}

#[cfg(test)]
mod wiring_tests {
    use std::path::Path;

    /// Every `.rs` file under `dir`, with its text up to its test module.
    fn sources(dir: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                sources(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let s = std::fs::read_to_string(&p).unwrap();
                let live = s.split("#[cfg(test)]").next().unwrap().to_owned();
                out.push((p.display().to_string(), live));
            }
        }
    }

    /// Rune's kit has no selection token, so a field takes the theme's by `selection_color`
    /// where it is built: a field built without it draws Rune's accent-derived highlight.
    /// Rune's Markdown takes `Kit::selection` and has no setter: each selectable one the app
    /// builds goes through `select_tree`, near where it is built.
    #[test]
    fn every_markdown_the_app_builds_takes_the_themes_selection() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui"),
            &mut files,
        );
        let (mut bare, mut seen) = (Vec::new(), 0);
        for (name, s) in &files {
            if name.ends_with("links.rs") || name.ends_with("theme.rs") {
                continue;
            }
            let lines: Vec<&str> = s.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                let built = (l.contains("Markdown::new(") || l.contains("links::drawn("))
                    && !l.trim_start().starts_with("//");
                if built {
                    seen += 1;
                    let near = lines[i.saturating_sub(3)..lines.len().min(i + 14)].join("\n");
                    if !near.contains("select_tree(") {
                        bare.push(format!("{name}:{}", i + 1));
                    }
                }
            }
        }
        assert!(
            seen >= 6,
            "found only {seen} Markdown builds: the scan is broken"
        );
        assert!(
            bare.is_empty(),
            "Markdown without the theme's selection: {bare:?}"
        );
    }

    #[test]
    fn every_field_the_app_builds_takes_the_themes_selection() {
        let mut files = Vec::new();
        sources(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui"),
            &mut files,
        );
        let mut bare = Vec::new();
        let mut seen = 0;
        for (name, s) in &files {
            let lines: Vec<&str> = s.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                // `compose::area` has no kit: its callers set the selection on what it returns.
                let field = [
                    "TextInput::new(",
                    "TextArea::new(",
                    "TextField::new(",
                    "compose::area(",
                ]
                .iter()
                .any(|f| l.contains(f))
                    && !l.contains("fn ");
                if field && !name.ends_with("compose.rs") {
                    seen += 1;
                    let near = lines[i..lines.len().min(i + 16)].join("\n");
                    if !near.contains("selection_color(crate::ui::theme::selection(k))") {
                        bare.push(format!("{name}:{}", i + 1));
                    }
                }
            }
        }
        assert!(seen >= 15, "found only {seen} fields: the scan is broken");
        assert!(
            bare.is_empty(),
            "fields without the theme's selection: {bare:?}"
        );
    }
}

#[cfg(test)]
mod choice_tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::settings::tests::reach;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, click, device_for, element, headless, home_settled, kept, on_screen,
        press, rect, runtime, settings_open, texts, until,
    };

    /// Settings on the iPhone, read, its "Theme" row on screen.
    fn settings(prefs: Prefs) -> Runtime<State> {
        let mut rt = runtime(&Arc::new(Fake::console()), prefs, PHONE);
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        settings_open(&mut rt);
        reach(&mut rt, "theme-choice");
        rt
    }

    /// Whether the screen is drawn dark, by the ink of the row's label.
    #[track_caller]
    fn drawn_dark(rt: &mut Runtime<State>) -> bool {
        // Rune eases a colour into its new value.
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let ink = on_screen(rt)
            .into_iter()
            .find(|e| e.text.as_deref() == Some("Theme"))
            .unwrap_or_else(|| panic!("no Theme in {:?}", texts(rt)))
            .text_color
            .expect("text has an ink");
        match ink {
            ink if ink == kit(true).c.text_base => true,
            ink if ink == kit(false).c.text_base => false,
            ink => panic!(
                "neither theme's ink: {ink:?}, {:?} {:?}",
                kit(true).c.text_base,
                kit(false).c.text_base
            ),
        }
    }

    /// The choices VoiceOver reads as chosen.
    fn chosen(rt: &Runtime<State>) -> Vec<String> {
        on_screen(rt)
            .into_iter()
            .filter(|e| e.role == "radio" && e.item_selected)
            .filter_map(|e| e.label)
            .collect()
    }

    #[test]
    fn each_choice_draws_over_a_light_and_a_dark_device_and_follows_its_changes() {
        let mut rt = settings(kept(KEPT));
        assert_eq!(chosen(&rt), ["System"], "until one is made");
        for (key, label, over_light, over_dark, bar) in [
            ("theme-light", "Light", false, false, StatusBarStyle::Dark),
            ("theme-dark", "Dark", true, true, StatusBarStyle::Light),
            ("theme-system", "System", false, true, StatusBarStyle::Auto),
        ] {
            click(&mut rt, key);
            assert_eq!(chosen(&rt), [label]);
            assert_eq!(rt.system_chrome().status_bar_style, bar, "{label}");
            // The device changes while the app is open.
            for (device, want) in [(false, over_light), (true, over_dark), (false, over_light)] {
                rt.set_system_dark(device);
                assert_eq!(drawn_dark(&mut rt), want, "{label} over dark={device}");
            }
        }
    }

    #[test]
    fn the_choice_is_kept_over_a_restart_and_the_app_opens_in_it() {
        let dir = std::env::temp_dir().join(format!("yard-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let prefs = || {
            let mut prefs = Prefs::at(&file);
            prefs.set("origin", KEPT).unwrap();
            prefs
        };
        for (key, theme, dark) in [
            ("theme-dark", ColorScheme::Dark, true),
            ("theme-light", ColorScheme::Light, false),
        ] {
            click(&mut settings(prefs()), key);
            assert_eq!(super::kept(&prefs()), theme);
            opens_in(prefs(), dark);
            assert_eq!(
                settings_dark(prefs(), !dark),
                dark,
                "{theme:?} after a restart"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The first frame of a fresh start, on a device the other way round, is drawn `dark` or
    /// not. Rune's headless runtime does not take the status bar an app launches with.
    #[track_caller]
    fn opens_in(prefs: Prefs, dark: bool) {
        let fake = Arc::new(Fake::console());
        let app = crate::ui::app(fake as _, prefs, device_for(PHONE));
        let mut rt = headless(app, PHONE);
        rt.set_system_dark(!dark);
        rt.frame(0.0);
        let inks: Vec<_> = on_screen(&rt)
            .into_iter()
            .filter_map(|e| e.text_color)
            .collect();
        let [chosen, other] = [dark, !dark].map(|dark| kit(dark).c.text_base);
        assert!(
            inks.contains(&chosen) && !inks.contains(&other),
            "dark={dark} on the first frame: {inks:?}"
        );
    }

    /// Settings of a fresh start on a device that is dark or not, as drawn.
    fn settings_dark(prefs: Prefs, device: bool) -> bool {
        let mut rt = settings(prefs);
        rt.set_system_dark(device);
        drawn_dark(&mut rt)
    }

    #[test]
    fn a_stored_value_that_does_not_read_is_system() {
        let mut prefs = kept(KEPT);
        prefs.set("theme", &2i64).unwrap();
        assert_eq!(super::kept(&prefs), ColorScheme::System, "not a word");
        prefs.set("theme", "Dark").unwrap();
        assert_eq!(super::kept(&prefs), ColorScheme::System, "not as written");
        let mut prefs = kept(KEPT);
        prefs.set("theme", "sepia").unwrap();
        let mut rt = settings(prefs);
        assert_eq!(chosen(&rt), ["System"]);
        for device in [false, true] {
            rt.set_system_dark(device);
            assert_eq!(drawn_dark(&mut rt), device);
        }
    }

    #[test]
    fn the_control_is_named_and_the_keyboard_chooses_in_it() {
        let mut rt = settings(kept(KEPT));
        let control = element(&rt, "theme-choice").expect("the control");
        assert_eq!(
            (control.role, control.label.as_deref()),
            ("radiogroup", Some("Theme"))
        );
        let names: Vec<_> = on_screen(&rt)
            .into_iter()
            .filter(|e| e.role == "radio")
            .filter_map(|e| e.label)
            .collect();
        assert_eq!(names, ["System", "Light", "Dark"]);
        // Tab reaches the chosen one; the arrows move the choice.
        let focused = |rt: &Runtime<State>| {
            on_screen(rt)
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.key)
        };
        for _ in 0..80 {
            if focused(&rt).as_deref() == Some("theme-system") {
                break;
            }
            press(&mut rt, Key::Tab);
        }
        assert_eq!(focused(&rt).as_deref(), Some("theme-system"));
        press(&mut rt, Key::Right);
        assert_eq!(chosen(&rt), ["Light"]);
        press(&mut rt, Key::Right);
        assert_eq!(chosen(&rt), ["Dark"]);
    }

    #[test]
    fn with_large_text_the_control_is_under_its_label_and_whole() {
        let mut rt = settings(kept(KEPT));
        for scale in [1.0, 2.0, 3.0] {
            rt.set_system_text_scale(scale);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            reach(&mut rt, "theme-choice");
            let row = rect(&rt, "settings-theme");
            let control = rect(&rt, "theme-choice");
            assert!(
                control[0] >= row[0] && control[0] + control[2] <= row[0] + row[2],
                "{scale}: {control:?} in {row:?}"
            );
            for key in ["theme-system", "theme-light", "theme-dark"] {
                let e = element(&rt, key).unwrap();
                assert_eq!(e.visible[2], e.rect[2], "{scale}: {key} is cut: {e:?}");
            }
            let label = on_screen(&rt)
                .into_iter()
                .find(|e| e.text.as_deref() == Some("Theme"))
                .unwrap()
                .rect;
            if scale > 2.5 {
                assert!(
                    control[1] >= label[1] + label[3],
                    "{scale}: {control:?} {label:?}"
                );
            }
        }
    }

    #[test]
    fn on_the_mac_the_choices_fit_the_card_not_the_window() {
        let mut prefs = kept(KEPT);
        prefs.set("text-size", &200u32).unwrap();
        let mut rt = runtime(&Arc::new(Fake::console()), prefs, MAC);
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        click(&mut rt, "side-settings");
        until(
            &mut rt,
            |st| matches!(st.top(), crate::ui::Screen::Settings(s) if s.read.is_some()),
        );
        rt.set_system_text_scale(3.0);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        reach(&mut rt, "theme-choice");
        // The three words do not fit in thirds of the card, though they would in the window's.
        let [system, light, dark] =
            ["theme-system", "theme-light", "theme-dark"].map(|key| rect(&rt, key));
        assert!(
            light[1] >= system[1] + system[3] && dark[1] >= light[1] + light[3],
            "not stacked: {system:?} {light:?} {dark:?}"
        );
    }
}
