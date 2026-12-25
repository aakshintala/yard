//! Portable stand-in tests for the Mac account installer.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

#[test]
fn macos_install_users() {
    let status = hermetic::command("python3")
        .arg("tests/macos_install_users.py")
        .status()
        .expect("python3 runs the installer tests");
    assert!(status.success());
}
