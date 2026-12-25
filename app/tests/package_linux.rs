//! Linux's installable packages, using the real pinned Rune CLI and a tiny stand-in
//! binary rather than a release build. The Python checks read both archive formats.

#[cfg(target_os = "linux")]
#[test]
fn linux_package_contents_and_rune_pin() {
    let result = std::process::Command::new("python3")
        .args([
            "-m",
            "unittest",
            "discover",
            "-s",
            "tests",
            "-p",
            "package_linux.py",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("python3 runs the package checks");
    assert!(result.success(), "Linux package checks failed: {result}");
}
