//! The app's binary drawn at three text sizes through Rune's headless `--text-scale` flag, so a
//! broken path from the flag to the drawn screen fails here. The screen is the first one a clean
//! install shows; the screens past it are walked in process by `src/access_tests.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

#[path = "../src/access_walk.rs"]
mod access_walk;

/// The three sizes of the design: the default, the step a 17 pt body grows to at 23 pt, and the
/// largest the system offers.
const SIZES: [f32; 3] = [1.0, 23.0 / 17.0, 3.0];
const WIDTH: f64 = 390.0;
/// The app's own step on the Mac (`ui::text_size::first`), applied on top of the flag.
const APP_STEP: f64 = 1.15;
/// The largest scale the kit draws: Rune clamps `with_text_scale` to this.
const KIT_TOP: f64 = 3.0;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-text-scale-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The tree the binary writes for the first screen at `scale`. The preferences are an empty
/// directory, so no console is known and nothing is fetched.
fn drawn(scale: f32, dir: &Path) -> Value {
    let tree = dir.join("tree.json");
    let out = Command::new(env!("CARGO_BIN_EXE_yard-app"))
        .env("RUNE_PREFS_DIR", dir.join("prefs"))
        .arg("--snap")
        .arg(dir.join("screen.png"))
        .arg("--text-scale")
        .arg(scale.to_string())
        .args(["--size", "390x844", "--tree"])
        .arg(&tree)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&std::fs::read(&tree).unwrap()).unwrap()
}

fn height_of(tree: &Value, words: &str) -> f64 {
    tree["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["text"] == words)
        .unwrap_or_else(|| panic!("no text {words:?} drawn"))["rect"][3]
        .as_f64()
        .unwrap()
}

#[test]
fn the_flag_sets_the_size_each_control_is_named_and_none_runs_past_the_window() {
    let dir = scratch("flag");
    let mut heights = Vec::new();
    for scale in SIZES {
        let tree = drawn(scale, &dir);
        // Rune writes the scale only when it is not the default.
        let wrote = tree["text_scale"].as_f64().unwrap_or(1.0);
        assert!(
            (wrote - f64::from(scale)).abs() < 1e-3,
            "{scale}: wrote {wrote}"
        );
        assert_eq!(WIDTH, tree["viewport"][0].as_f64().unwrap_or(WIDTH));
        let loose = access_walk::unnamed(&tree["accessibility"]);
        assert!(loose.is_empty(), "at {scale}:\n{}", loose.join("\n"));
        for e in tree["elements"].as_array().unwrap() {
            if matches!(e["role"].as_str(), Some("button" | "textbox")) {
                let [x, w] = [
                    e["rect"][0].as_f64().unwrap(),
                    e["rect"][2].as_f64().unwrap(),
                ];
                assert!(
                    x >= -0.5 && x + w <= WIDTH + 0.5,
                    "at {scale}: {} runs past the window",
                    e["key"]
                );
            }
        }
        heights.push(height_of(&tree, "Yard"));
    }
    // The binary multiplies the flag by the app's own step (115%, the Mac's first), and the kit
    // holds the product to its top of 3.0 (`TEXT_SCALES`), so the heading's total scale is
    // `min(flag × 1.15, 3.0)` and its growth over the first size is that over `1.15`.
    for (scale, h) in SIZES.iter().zip(&heights) {
        let grown = h / heights[0];
        let total = |s: f64| (s * APP_STEP).min(KIT_TOP);
        let want = total(f64::from(*scale)) / total(f64::from(SIZES[0]));
        assert!(
            (grown - want).abs() < 0.1,
            "at {scale} the heading is {grown}× as tall, not {want}×: {heights:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
