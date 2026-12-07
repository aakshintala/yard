//! The install script's preflight (`install.py`): it refuses the example settings file, a
//! missing one, and a profile whose team or identifier differs from the file's, and says which.
//! These need no Mac: the settings and the profile are read before the build.

use std::path::{Path, PathBuf};
use std::process::Command;

fn app_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Runs the script with `args`, with no settings path in the environment; its exit status and
/// what it wrote to stderr.
fn install(args: &[&str], env: &[(&str, &Path)]) -> (bool, String) {
    let mut cmd = Command::new("python3");
    cmd.arg(app_dir().join("install.py"))
        .args(args)
        .env_remove("YARD_APP_SIGNING");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("python3 runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-install-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SETTINGS: &str = r#"
team = "ABCDE12345"
bundle_id = "org.test.yard"
console_host = "yard.test.internal"

[mac]
profile = "mac.provisionprofile"
"#;

/// A profile as Apple writes one: signed bytes around a plain XML property list.
fn profile(team: &str, app_id: &str) -> Vec<u8> {
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Platform</key><array><string>OSX</string></array>
  <key>TeamIdentifier</key><array><string>{team}</string></array>
  <key>ExpirationDate</key><date>9999-12-31T00:00:00Z</date>
  <key>Entitlements</key><dict>
    <key>com.apple.application-identifier</key><string>{app_id}</string>
    <key>com.apple.developer.aps-environment</key><string>development</string>
    <key>com.apple.developer.associated-domains</key><string>*</string>
  </dict>
</dict></plist>"#
    );
    let mut bytes = vec![0x30, 0x82, 0x2a, 0x1b, 0x06, 0x09];
    bytes.extend_from_slice(plist.as_bytes());
    bytes.extend_from_slice(&[0xa0, 0x82, 0x0f, 0x00]);
    bytes
}

#[test]
fn the_example_settings_file_is_refused() {
    let example = app_dir().join("signing.example.toml");
    for platform in ["mac", "iphone"] {
        let (ok, err) = install(
            &[platform, "--check", "--settings", example.to_str().unwrap()],
            &[],
        );
        assert!(!ok, "{err}");
        for line in [
            r#"team still holds the example's value "TEAMID0000""#,
            r#"bundle_id still holds the example's value "com.example.yard""#,
            r#"console_host still holds the example's value "yard.example.ts.net""#,
            r#"[mac] profile still holds the example's value"#,
            r#"[iphone] profile still holds the example's value"#,
        ] {
            assert!(err.contains(line), "{line:?} missing from:\n{err}");
        }
    }
}

#[test]
fn an_example_value_left_in_an_otherwise_real_file_is_refused() {
    let dir = scratch("one-left");
    let file = dir.join("signing.toml");
    std::fs::write(
        &file,
        SETTINGS.replace(
            "[mac]",
            "identity = \"Apple Development: Example Name (EXAMPLE000)\"\n[mac]",
        ),
    )
    .unwrap();
    let (ok, err) = install(&["mac", "--check"], &[("YARD_APP_SIGNING", &file)]);
    assert!(!ok);
    assert!(
        err.contains("identity still holds the example's value"),
        "{err}"
    );
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_missing_settings_file_says_where_it_looked() {
    let missing = scratch("missing").join("signing.toml");
    let (ok, err) = install(&["iphone", "--check"], &[("YARD_APP_SIGNING", &missing)]);
    assert!(!ok);
    assert!(
        err.contains(&format!("No settings file at {}", missing.display())),
        "{err}"
    );
    assert!(err.contains("signing.example.toml"), "{err}");
}

#[test]
fn a_profile_for_another_team_and_identifier_says_which_differs() {
    let dir = scratch("differs");
    std::fs::write(dir.join("signing.toml"), SETTINGS).unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ZZZZZ99999", "ZZZZZ99999.org.other.app"),
    )
    .unwrap();
    let file = dir.join("signing.toml");
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(
        err.contains("The Mac profile is for team ZZZZZ99999; the settings file says ABCDE12345"),
        "{err}"
    );
    assert!(
        err.contains(
            "The Mac profile is for identifier org.other.app; the settings file says org.test.yard"
        ),
        "{err}"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// On a host that is not a Mac, a matching profile leaves only the host to refuse.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_matching_profile_passes_the_settings_check() {
    let dir = scratch("matches");
    std::fs::write(dir.join("signing.toml"), SETTINGS).unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let file = dir.join("signing.toml");
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert_eq!(
        err.trim(),
        "install.py mac: refused:\n- The app is built and signed only on a Mac"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// The iPhone's profile is checked too when the file names one, whichever platform is installed.
#[test]
fn installing_on_the_mac_checks_the_iphone_profile_too() {
    let dir = scratch("other");
    std::fs::write(
        dir.join("signing.toml"),
        format!("{SETTINGS}\n[iphone]\nprofile = \"phone.mobileprovision\"\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    std::fs::write(
        dir.join("phone.mobileprovision"),
        profile("ZZZZZ99999", "ZZZZZ99999.org.other.app"),
    )
    .unwrap();
    let file = dir.join("signing.toml");
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(
        err.contains(
            "The iPhone profile is for team ZZZZZ99999; the settings file says ABCDE12345"
        ),
        "{err}"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// A failed copy over an installed app leaves the installed app in place.
#[test]
fn a_failed_copy_leaves_the_installed_mac_app() {
    let dir = scratch("ditto");
    let dest = dir.join("Yard.app");
    std::fs::create_dir_all(dest.join("Contents")).unwrap();
    std::fs::write(
        dest.join("Contents/Info.plist"),
        b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key><string>org.test.yard</string></dict></plist>",
    )
    .unwrap();
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ditto = bin.join("ditto");
    std::fs::write(&ditto, "#!/bin/sh\nmkdir -p \"$2\"\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&ditto, std::fs::Permissions::from_mode(0o755)).unwrap();
    let code = format!(
        "import sys, pathlib, subprocess\nsys.path.insert(0, {app:?})\nimport install\n\
         install.MAC_DEST = pathlib.Path({dest:?})\n\
         try:\n    install.install_mac(pathlib.Path({dir:?}), {{'bundle_id': 'org.test.yard'}})\n\
         except subprocess.CalledProcessError:\n    pass\n",
        app = app_dir().to_str().unwrap(),
        dest = dest.to_str().unwrap(),
        dir = dir.to_str().unwrap(),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = Command::new("python3")
        .args(["-c", &code])
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        dest.join("Contents/Info.plist").is_file(),
        "installed app was removed"
    );
    assert!(!dir.join("Yard.app.installing").exists());
    std::fs::remove_dir_all(dir).ok();
}
