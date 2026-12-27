//! Portable stand-in tests for the Mac account installer.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

macro_rules! installer_tests {
    ($($name:ident),+ $(,)?) => {
        const METHODS: &[&str] = &[$(stringify!($name)),+];
        $(
            #[test]
            fn $name() {
                let status = hermetic::command("python3")
                    .arg("tests/macos_install_users.py")
                    .arg(concat!("Installer.", stringify!($name)))
                    .status()
                    .expect("python3 runs the installer test");
                assert!(status.success());
            }
        )+
    };
}

installer_tests! {
    test_lane_only,
    test_home_and_repeat,
    test_review_directories_reject_existing_links,
    test_account_folder_creates_and_preserves_a_correct_folder,
    test_socket_credential_drop_compiles,
    test_all_account_directories_reject_links_and_files,
    test_preflight_refuses_without_changes,
    test_invalid_role_names_under_utf8_locale,
}

#[test]
fn every_installer_method_has_a_rust_test() {
    let output = hermetic::command("python3")
        .args([
            "-c",
            "import runpy, unittest; m = runpy.run_path('tests/macos_install_users.py'); print('\\n'.join(unittest.defaultTestLoader.getTestCaseNames(m['Installer'])))",
        ])
        .output()
        .expect("python3 lists the installer tests");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actual = String::from_utf8(output.stdout).unwrap();
    let mut actual: Vec<_> = actual.lines().collect();
    let mut expected = METHODS.to_vec();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(
        actual, expected,
        "every Python method must have a Rust test"
    );
}
