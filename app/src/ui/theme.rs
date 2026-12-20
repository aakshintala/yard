//! The app's colours (app.md, The page in the app, "the colours"): light is Rune's neutral kit,
//! dark follows a terminal theme's colours, here Ghostty's "12-bit Rainbow". A theme is one
//! [`Theme`] of values; another is one more constant beside [`RAINBOW_12BIT`].
//!
//! Edit for: a theme's values, or how a kit is built from them.

use rune::Color;
use rune_kit::{Kit, PaletteFocus, PaletteSeed, StateColors, legible_on_all};

/// A theme's colours as 0xRRGGBB in sRGB, named for what the kit uses each for.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// The page, and the colour the layers step from.
    pub bg: u32,
    /// Text and icons.
    pub fg: u32,
    /// Links, accented text, the default button and the focus ring.
    pub accent: u32,
    pub danger: u32,
    pub success: u32,
    pub warning: u32,
    pub info: u32,
    /// The theme's text selection, drawn by [`selection`] in fields and selectable text (Rune's
    /// kit has no selection token: `Kit::selection` is the accent at 30%).
    pub selection: u32,
}

/// Ghostty's "12-bit Rainbow": background, foreground, bright cyan (12) for the accent, bright
/// red (9) for danger, green (2) for success, yellow (3) for warning, cyan (6) for info, and the
/// theme's selection.
pub const RAINBOW_12BIT: Theme = Theme {
    bg: 0x040404,
    fg: 0xfeffff,
    accent: 0x00b0c0,
    danger: 0xc06060,
    success: 0x40d080,
    warning: 0xe09040,
    info: 0x0090c0,
    selection: 0x606060,
};

/// The theme dark draws in.
pub const DARK: Theme = RAINBOW_12BIT;

/// The contrast a state's text keeps on its own fill and on the surfaces it is drawn over.
const STATE_TEXT: f32 = 4.5;

/// The kit the app draws in: Rune's neutral light, or [`DARK`].
pub fn kit(dark: bool) -> Kit {
    if dark {
        DARK.kit()
    } else {
        Kit::neutral(false)
    }
}

/// The highlight of selected text in a field or selectable text: dark's theme selection, light's
/// own `Kit::selection`. Set on each field (`selection_color`) and on selectable Markdown
/// ([`select_tree`]), as Rune's kit holds no token for it.
pub fn selection(k: &Kit) -> Color {
    if k.dark {
        rgb(DARK.selection)
    } else {
        k.selection()
    }
}

/// `el` and everything under it with the selection highlight of [`selection`]: Rune's Markdown
/// takes `Kit::selection` and offers no setter, so its text is set after it is built.
pub fn select_tree(mut el: rune::El, k: &Kit) -> rune::El {
    let kids = std::mem::take(&mut el.children);
    let mut el = el.selection_color(selection(k));
    el.extend_children(kids.into_iter().map(|c| select_tree(c, k)));
    el
}

/// `0xRRGGBB` in sRGB as a colour.
pub fn rgb(v: u32) -> Color {
    let [_, r, g, b] = v.to_be_bytes();
    Color::srgb_u8(r, g, b)
}

/// `t` of the way from `a` to `b` in OKLab, as Rune's palette mixes its state fills.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.to_oklab(), b.to_oklab());
    Color::from_oklab(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
}

impl Theme {
    /// The kit from the theme's background, foreground and accent (focus ring in the accent),
    /// with its four states in the theme's colours. A state's fill and border mix its colour
    /// into the surface as Rune's palette does; its text and icon are the colour, moved only as
    /// far as it must to read on its fill and on the page and first layer under it.
    pub fn kit(&self) -> Kit {
        let seed = PaletteSeed {
            bg: rgb(self.bg),
            fg: rgb(self.fg),
            accent: rgb(self.accent),
        };
        let mut k = Kit::from_palette_focus(seed, PaletteFocus::Accent);
        let (page, layer) = (k.c.page, k.c.layer_01);
        let state = |hue: u32, was: StateColors| {
            let hue = rgb(hue);
            // Rune's fill is `mix(surface, fg, 0.12)`, the surface being the page lifted off
            // pure black; it is not public, so it is recovered from the role Rune built.
            let base = mix(was.bg, was.fg, -0.12 / 0.88);
            let bg = mix(base, hue, 0.12);
            let border = mix(base, hue, 0.35);
            let fg = legible_on_all(hue, &[bg, page, layer], STATE_TEXT);
            StateColors {
                bg,
                fg,
                border,
                icon: fg,
            }
        };
        k.c.danger = state(self.danger, k.c.danger);
        k.c.success = state(self.success, k.c.success);
        k.c.warning = state(self.warning, k.c.warning);
        k.c.info = state(self.info, k.c.info);
        k
    }
}

#[cfg(test)]
mod tests {
    use rune::color::{srgb_decode, srgb_encode};

    use super::*;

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

    /// Each text the app draws with the surfaces it is drawn over, by name.
    fn pairs(k: &Kit) -> Vec<(&'static str, Color, Color)> {
        let c = &k.c;
        let mut out = Vec::new();
        let surfaces = [
            ("page", c.page),
            ("bg_base", c.bg_base),
            ("layer_01", c.layer_01),
            ("surface_raised", c.surface_raised),
            ("bg_deep", c.bg_deep),
            ("surface_hover", c.surface_hover),
        ];
        for (text, t) in [
            ("text_base", c.text_base),
            ("text_muted", c.text_muted),
            ("text_faint", c.text_faint),
            ("text_accent", c.text_accent),
        ] {
            for (_, s) in surfaces {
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

    /// The most a text is held to: WCAG AA for body text. Below it, a text keeps what neutral
    /// dark gives it.
    const AA: f32 = 4.5;

    #[test]
    fn every_text_keeps_the_contrast_neutral_dark_gives_it_up_to_aa_on_each_surface() {
        let (neutral, theme) = (Kit::neutral(true), kit(true));
        for ((name, a, b), (_, x, y)) in pairs(&neutral).into_iter().zip(pairs(&theme)) {
            let was = contrast(&neutral, a, b);
            let floor = was.min(AA) - 0.01;
            let now = contrast(&theme, x, y);
            assert!(
                now >= floor,
                "{name}: {now:.2} under {floor:.2} (neutral dark {was:.2})"
            );
        }
    }

    #[test]
    fn dark_draws_in_the_themes_colours_and_light_stays_neutral() {
        let c = kit(true).c;
        assert_eq!(c.page, rgb(0x040404));
        assert_eq!(c.text_base, rgb(0xfeffff));
        assert_eq!(c.text_accent, rgb(0x00b0c0));
        assert_eq!(c.border_focus, rgb(0x00b0c0));
        // A state colour that reads as it is stays the theme's own.
        assert_eq!(c.success.fg, rgb(0x40d080));
        assert_eq!(c.warning.icon, rgb(0xe09040));
        // Selected text and fields highlight in the theme's selection; light keeps Rune's.
        assert_eq!(selection(&kit(true)), rgb(0x606060));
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
        assert_eq!(found, vec![rgb(0x606060); 2]);
    }
}
