//! Portable Mac service and installer tests, including the update gate.

use crate::hermetic;

#[test]
fn mac_home_services_and_installation() {
    let status = hermetic::command("python3")
        .arg("tests/macos_install_services.py")
        .status()
        .expect("python3 runs the Mac service tests");
    assert!(status.success());
}
