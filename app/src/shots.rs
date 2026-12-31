//! Tests only: PNGs of the screens the drawing tests render (t-911, D-911-1).
//!
//! `SCREENSHOTS=<dir> cargo test` writes `<dir>/<drawing name>.png` beside each drawing
//! [`crate::ui_tests::compare`] checks, from the same headless render the drawing's colours are
//! sampled from. The pixels come from the Linux rasteriser when run on a lane, so glyph edges may
//! differ slightly from the Mac.

use std::path::{Path, PathBuf};

use rune::Runtime;

use crate::ui::State;

/// The directory `SCREENSHOTS` names, and nothing when it is unset or empty.
pub(crate) fn dir() -> Option<PathBuf> {
    std::env::var_os("SCREENSHOTS")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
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
    use crate::fixtures::system::QUIET;
    use crate::ui::system_tests::system;
    use crate::ui_tests::{MAC, PHONE, WIDE, compare_with, field_settled, runtime, until};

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

    /// `SCREENSHOTS` itself: the drawing test run as its own process with the variable set writes
    /// the phone's and the Mac's PNGs at the drawing's pixel size, and one run without it writes
    /// none.
    #[test]
    fn the_environment_variable_makes_the_drawing_tests_write_pngs() {
        let dir = std::env::temp_dir().join(format!("yard-app-env-shots-{}", std::process::id()));
        let run = |shots: Option<&std::path::Path>| {
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
            cmd.args(["ui_tests::field::first_launch_shows_the_field", "--exact"])
                .env_remove("SCREENSHOTS");
            if let Some(d) = shots {
                cmd.env("SCREENSHOTS", d);
            }
            let out = cmd.output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
        };
        run(None);
        assert!(!dir.exists());
        run(Some(&dir));
        for (name, size) in [("field-phone", (780, 1688)), ("field-mac", (2200, 1440))] {
            let png = image::open(dir.join(format!("{name}.png"))).unwrap();
            assert_eq!((png.width(), png.height()), size, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The drawing tests' own path (`compare_with`, which `SCREENSHOTS` feeds) writes each kept
    /// drawing's PNG at the drawing's pixel size, light and dark, phone and Mac.
    #[test]
    fn compare_writes_each_kept_drawing_as_a_png_light_and_dark() {
        let dir = std::env::temp_dir().join(format!("yard-app-cmp-shots-{}", std::process::id()));
        let mut ink_of = std::collections::HashMap::new();
        for (size, on) in [(PHONE, "phone"), (WIDE, "mac")] {
            for dark in [false, true] {
                let shade = if dark { "dark" } else { "light" };
                let (_, mut rt) = system(QUIET, size);
                rt.set_system_dark(dark);
                rt.frame(1.0 / 60.0);
                let name = format!("system-quiet-{on}-{shade}");
                compare_with(&mut rt, &name, Some(dir.clone()));
                let image_name = if cfg!(target_os = "linux") && on == "mac" {
                    format!("{name}-linux")
                } else {
                    name.clone()
                };
                let png = image::open(dir.join(format!("{image_name}.png")))
                    .unwrap()
                    .to_rgba8();
                // The headless scale is 2: the drawing's points, doubled.
                assert_eq!(
                    (png.width(), png.height()),
                    ((size.0 * 2.0) as u32, (size.1 * 2.0) as u32),
                    "{name}"
                );
                ink_of.insert(name, *png.get_pixel(0, 0));
            }
        }
        for on in ["phone", "mac"] {
            let light = ink_of[&format!("system-quiet-{on}-light")];
            let dark = ink_of[&format!("system-quiet-{on}-dark")];
            assert!(
                dark.0[0] < light.0[0],
                "{on}: dark is not darker than light"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
