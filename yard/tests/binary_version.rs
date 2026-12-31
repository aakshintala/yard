//! Both release binaries expose the version stamped at build time.

use crate::hermetic;

#[test]
fn binaries_report_the_stamped_version() {
    assert_eq!(
        hermetic::compiled_yard_binary(),
        Some(env!("CARGO_BIN_EXE_yard")),
    );
    assert_eq!(
        hermetic::yard_binary(),
        std::path::PathBuf::from(env!("CARGO_BIN_EXE_yard")),
    );
    for binary in [env!("CARGO_BIN_EXE_yard"), env!("CARGO_BIN_EXE_yardd")] {
        let output = hermetic::command(binary).arg("--version").output().unwrap();
        assert!(output.status.success());
        let version = String::from_utf8(output.stdout).unwrap();
        assert!(version.contains(env!("YARD_VERSION")), "{version}");
    }
}
