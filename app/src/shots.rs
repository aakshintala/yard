//! Tests only: PNGs of the screens the drawing tests render (t-911, D-911-1).
//!
//! `SCREENSHOTS=<dir> cargo test` writes `<dir>/<drawing name>.png` beside each drawing
//! [`crate::ui_tests::compare`] checks, from the same headless render the drawing's colours are
//! sampled from. The pixels come from the Linux rasteriser when run on a lane, so glyph edges may
//! differ slightly from the Mac.

use std::path::{Path, PathBuf};

use rune::Runtime;

use crate::ui::State;

/// Writes the screen to the directory `SCREENSHOTS` names, and nothing when it is unset or
/// empty.
pub(crate) fn when_asked(rt: &mut Runtime<State>, name: &str) {
    if let Some(dir) = std::env::var_os("SCREENSHOTS").filter(|d| !d.is_empty()) {
        write(rt, Path::new(&dir), name);
    }
}

/// Writes the screen as drawn now to `<dir>/<name>.png`, making `dir` when it is missing, and
/// returns the file's path.
pub(crate) fn write(rt: &mut Runtime<State>, dir: &Path, name: &str) -> PathBuf {
    let (w, h, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let path = dir.join(format!("{name}.png"));
    image::RgbaImage::from_raw(w, h, rgba)
        .expect("the render is width * height * 4 bytes")
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    path
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::prefs::Prefs;

    use crate::fixtures::Fake;
    use crate::ui_tests::{MAC, PHONE, field_settled, runtime, until};

    #[test]
    fn a_screen_is_written_as_a_png_at_its_drawing_size() {
        let dir = std::env::temp_dir().join(format!("yard-app-shots-{}", std::process::id()));
        for (size, name) in [(PHONE, "shot-phone"), (MAC, "shot-mac")] {
            let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), size);
            until(&mut rt, field_settled);
            let path = super::write(&mut rt, &dir, name);
            assert_eq!(path, dir.join(format!("{name}.png")));
            let png = image::open(&path).expect("a PNG that decodes").to_rgba8();
            let scale = png.width() as f32 / size.0;
            assert!(scale >= 1.0, "{name}: {} pixels wide", png.width());
            assert_eq!(png.height(), (size.1 * scale).round() as u32, "{name}");
            // Not one flat colour: the field's text is drawn.
            let first = *png.get_pixel(0, 0);
            assert!(png.pixels().any(|p| *p != first), "{name} is blank");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
