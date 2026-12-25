//! Portable stand-in tests for the Mac account installer.

use std::process::Command;

#[test]
fn macos_install_users() {
    let status = Command::new("python3")
        .arg("tests/macos_install_users.py")
        .status()
        .expect("python3 runs the installer tests");
    assert!(status.success());
}
