//! Exercises the tracked lane check's path selection and failure reporting.

use crate::hermetic;

#[test]
fn lane_check_script_tests() {
    let output = hermetic::command("python3")
        .args(["-B", "scripts/test_lane_check.py"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
