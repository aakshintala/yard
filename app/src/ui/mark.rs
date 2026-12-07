//! A role's mark (console-api.md, Role marks): one glyph from the console's `marks.json`, filled
//! in the role's colour, light or dark by the device's setting.

use std::sync::OnceLock;

use rune::shape::Shape;
use rune::{El, FillRule, el, text};
use rune_kit::Kit;
use serde::Deserialize;

use crate::client::nav::Mark;

/// The file `yardd` embeds and the page draws from; the app draws from the same file.
const MARKS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../yard/console/marks.json"
));

#[derive(Deserialize)]
struct File {
    glyphs: Vec<Glyph>,
    colours: Vec<Colour>,
}

#[derive(Deserialize)]
struct Glyph {
    name: String,
    /// SVG path data in a 24 by 24 box, filled even-odd.
    path: String,
}

#[derive(Deserialize)]
struct Colour {
    name: String,
    light: String,
    dark: String,
}

fn file() -> &'static File {
    static FILE: OnceLock<File> = OnceLock::new();
    FILE.get_or_init(|| serde_json::from_str(MARKS).expect("marks.json is the console's own file"))
}

/// The glyph's path and the colour of `mark`, when the file holds both names.
fn lookup(mark: &Mark, dark: bool) -> Option<(&'static str, rune::Color)> {
    let f = file();
    let glyph = f.glyphs.iter().find(|g| g.name == mark.glyph)?;
    let colour = f.colours.iter().find(|c| c.name == mark.colour)?;
    let hex = if dark { &colour.dark } else { &colour.light };
    Some((&glyph.path, rune::color::hex(hex)?))
}

/// The mark of `role` at `size` points, keyed `mark-<role>`. A name the file does not hold, or
/// no mark, draws the role's initial. `running` adds the dot of a session running.
pub fn view(mark: Option<&Mark>, role: &str, size: f32, running: bool, k: &Kit) -> El {
    let drawn = match mark.and_then(|m| lookup(m, k.dark)) {
        Some((path, colour)) => {
            el().w(size)
                .h(size)
                .shape(Shape::new().view_box(24.0, 24.0).fill_svg_with(
                    path,
                    FillRule::EvenOdd,
                    colour,
                ))
        }
        None => el()
            .w(size)
            .h(size)
            .radius(size / 2.0)
            .fill(k.c.bg_deep)
            .center()
            .child(
                text(
                    role.chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_default(),
                )
                .font(k.ty.small_medium)
                .color(k.c.text_base),
            ),
    };
    let mut out = drawn.key(format!("mark-{role}")).a11y_hidden();
    if running {
        let dot = size * 0.4;
        out = out.child(
            el().key(format!("running-{role}"))
                .pin(None, None, Some(-2.0), Some(-2.0))
                .w(dot)
                .h(dot)
                .radius(dot / 2.0)
                .fill(k.c.success.icon)
                .border(1.5, k.c.bg_base),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mark_in_the_fixtures_is_in_the_file() {
        let nav: crate::client::nav::Nav = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        for d in &nav.direct {
            let m = d.mark.as_ref().unwrap();
            assert!(lookup(m, false).is_some(), "{m:?}");
            assert!(lookup(m, true).is_some(), "{m:?}");
        }
    }

    #[test]
    fn an_unknown_name_has_no_drawing() {
        let m = Mark {
            glyph: "nothing".into(),
            colour: "green".into(),
        };
        assert!(lookup(&m, false).is_none());
    }
}
