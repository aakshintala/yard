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

[iphone]
profile = "phone.mobileprovision"
"#;

/// A profile as Apple writes one: signed bytes around a plain XML property list. `ends` is a
/// fixed date, so no test depends on the clock of the host that runs it.
fn profile_ending(platform: &str, team: &str, app_id: &str, ends: &str) -> Vec<u8> {
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Platform</key><array><string>{platform}</string></array>
  <key>TeamIdentifier</key><array><string>{team}</string></array>
  <key>ExpirationDate</key><date>{ends}</date>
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

/// The Mac's profile, which ends in year 9999.
fn profile(team: &str, app_id: &str) -> Vec<u8> {
    profile_ending("OSX", team, app_id, "9999-12-31T00:00:00Z")
}

/// The iPhone's profile, which ends in year 9999.
fn phone_profile(team: &str, app_id: &str) -> Vec<u8> {
    profile_ending("iOS", team, app_id, "9999-12-31T00:00:00Z")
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

/// D-295-9: `console_host` is a host name only; a port is refused before anything is built or
/// written, and the exit status is non-zero.
#[test]
fn a_console_host_with_a_port_is_refused_and_nothing_is_written() {
    let dir = scratch("host-port");
    let file = dir.join("signing.toml");
    std::fs::write(
        &file,
        SETTINGS.replace("yard.test.internal", "yard.test.internal:8443"),
    )
    .unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let before = std::fs::read_dir(&dir).unwrap().count();
    // No `--check`: the full run must stop at the settings, before any build.
    let (ok, err) = install(&["mac", "--settings", file.to_str().unwrap()], &[]);
    assert!(!ok);
    assert!(
        err.contains("console_host is a host name with no port"),
        "{err}"
    );
    assert!(err.contains("port 443"), "{err}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);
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
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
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
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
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

/// The iPhone's profile is checked too, whichever platform is installed.
#[test]
fn installing_on_the_mac_checks_the_iphone_profile_too() {
    let dir = scratch("other");
    std::fs::write(dir.join("signing.toml"), SETTINGS).unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ZZZZZ99999", "ZZZZZ99999.org.other.app"),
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

/// Runs `install.install_mac` in python with `dest` as the Mac's Applications entry and a
/// `ditto` that fails; the script's own failure to copy is expected and swallowed.
fn failing_install_mac(dir: &Path, dest: &Path) {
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
}

fn write_app(dest: &Path) {
    std::fs::create_dir_all(dest.join("Contents")).unwrap();
    std::fs::write(
        dest.join("Contents/Info.plist"),
        b"<?xml version=\"1.0\"?><plist><dict><key>CFBundleIdentifier</key><string>org.test.yard</string></dict></plist>",
    )
    .unwrap();
}

/// A failed copy over an installed app leaves the installed app in place.
#[test]
fn a_failed_copy_leaves_the_installed_mac_app() {
    let dir = scratch("ditto");
    let dest = dir.join("Yard.app");
    write_app(&dest);
    failing_install_mac(&dir, &dest);
    assert!(
        dest.join("Contents/Info.plist").is_file(),
        "installed app was removed"
    );
    assert!(!dir.join("Yard.app.installing").exists());
    std::fs::remove_dir_all(dir).ok();
}

/// An install that stopped between its two renames left the working app as `Yard.app.old` and
/// nothing in place; the next install, even when its copy fails, puts the working app back.
#[test]
fn an_install_stopped_between_its_renames_is_undone_by_the_next() {
    let dir = scratch("stopped");
    let dest = dir.join("Yard.app");
    write_app(&dir.join("Yard.app.old"));
    failing_install_mac(&dir, &dest);
    assert!(
        dest.join("Contents/Info.plist").is_file(),
        "the working app was not put back"
    );
    assert!(!dir.join("Yard.app.old").exists());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_settings_file_may_use_single_quotes_and_escapes() {
    let dir = scratch("quotes");
    std::fs::write(
        dir.join("signing.toml"),
        "team = 'ABCDE12345'\nbundle_id = \"org.test\\u002eyard\" # a comment\n\
         console_host = \"yard.test.internal\"\n\
         [mac]\nprofile = 'mac.provisionprofile'\n[iphone]\nprofile = \"phone\\x2e\"\n",
    )
    .unwrap();
    // The escape \x is not TOML: that line is named, and nothing else is wrong with the file.
    let file = dir.join("signing.toml");
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(err.contains("line 7: unknown escape \\x"), "{err}");
    assert!(
        !err.contains("line 1:") && !err.contains("line 2:"),
        "{err}"
    );
    // With it fixed, the quoted values are read as the file means them.
    std::fs::write(
        dir.join("signing.toml"),
        "team = 'ABCDE12345'\nbundle_id = \"org.test\\u002eyard\" # a comment\n\
         console_host = \"yard.test.internal\"\n\
         [mac]\nprofile = 'mac.provisionprofile'\n[iphone]\nprofile = \"phone\\\\.mobileprovision\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ZZZZZ99999", "ZZZZZ99999.org.other.app"),
    )
    .unwrap();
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

/// One file holds both profiles: a file without the other platform's is refused.
#[test]
fn a_file_without_both_profiles_is_refused() {
    let dir = scratch("one-profile");
    let file = dir.join("signing.toml");
    std::fs::write(
        &file,
        SETTINGS.replace("[iphone]\nprofile = \"phone.mobileprovision\"\n", ""),
    )
    .unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(err.contains("[iphone] profile is missing"), "{err}");
    std::fs::remove_dir_all(dir).ok();
}

/// A profile that is broken XML is refused with a line, not a traceback.
#[test]
fn a_profile_with_malformed_xml_is_refused() {
    let dir = scratch("malformed");
    let file = dir.join("signing.toml");
    std::fs::write(&file, SETTINGS).unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        b"\x30\x82<?xml version=\"1.0\"?><plist><dict><key>Platform</key></plist>\xa0",
    )
    .unwrap();
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(!err.contains("Traceback"), "{err}");
    assert!(err.contains("The Mac profile at"), "{err}");
    assert!(err.contains("could not be read"), "{err}");
    std::fs::remove_dir_all(dir).ok();
}

/// A profile whose end has passed is refused, with the day it ended on. The script's clock is
/// set by `YARD_INSTALL_NOW`, so the test does not depend on the host's.
#[test]
fn an_ended_profile_is_refused() {
    let dir = scratch("ended");
    let file = dir.join("signing.toml");
    std::fs::write(&file, SETTINGS).unwrap();
    std::fs::write(
        dir.join("mac.provisionprofile"),
        profile_ending(
            "OSX",
            "ABCDE12345",
            "ABCDE12345.org.test.yard",
            "2000-01-02T00:00:00Z",
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let check = |now: &'static str| {
        install(
            &["mac", "--check", "--settings", file.to_str().unwrap()],
            &[("YARD_INSTALL_NOW", Path::new(now))],
        )
    };
    let (ok, err) = check("2000-06-01T00:00:00");
    assert!(!ok);
    assert!(
        err.contains("The Mac profile ended on 02 Jan 2000"),
        "{err}"
    );
    // The same profile, read on a clock before its end, has not ended.
    let (_, err) = check("1999-12-01T00:00:00");
    assert!(!err.contains("ended on"), "{err}");
    std::fs::remove_dir_all(dir).ok();
}

/// A profile whose `Entitlements` is not a dictionary is one that cannot be read, not a crash.
#[test]
fn a_profile_with_an_entitlements_list_is_refused_not_a_crash() {
    let dir = scratch("ents-list");
    let file = dir.join("signing.toml");
    std::fs::write(&file, SETTINGS).unwrap();
    let mut bytes = b"\x30\x82".to_vec();
    bytes.extend_from_slice(
        br#"<?xml version="1.0"?><plist version="1.0"><dict>
<key>Platform</key><array><string>OSX</string></array>
<key>TeamIdentifier</key><array><string>ABCDE12345</string></array>
<key>Entitlements</key><array><string>x</string></array>
</dict></plist>"#,
    );
    std::fs::write(dir.join("mac.provisionprofile"), bytes).unwrap();
    std::fs::write(
        dir.join("phone.mobileprovision"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(!err.contains("Traceback"), "{err}");
    assert!(
        err.contains("The Mac profile at")
            && err.contains("could not be read: Entitlements is not a dict"),
        "{err}"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// Runs python with `install` imported from the app directory and `body` after it, with the
/// programs of `bin` ahead of the host's on PATH; what it printed on stdout.
fn python_with(bin: &Path, body: &str) -> String {
    let code = format!(
        "import sys, pathlib\nsys.path.insert(0, {app:?})\nimport install\n{body}",
        app = app_dir().to_str().unwrap(),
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
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn fake_program(bin: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(bin).unwrap();
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The bundle embeds the profile that was checked, not whatever the file holds by the time the
/// build has finished.
#[test]
fn the_bundle_embeds_the_checked_profile_not_a_replacement() {
    let dir = scratch("embed");
    let bin = dir.join("bin");
    fake_program(&bin, "codesign", "exit 0");
    std::fs::write(dir.join("Yard"), b"binary").unwrap();
    std::fs::write(dir.join("mac.provisionprofile"), b"REPLACEMENT").unwrap();
    let out = python_with(
        &bin,
        &format!(
            "install.APP_DIR = pathlib.Path({dir:?})\n\
             install.info_plist = lambda *a: {{}}\n\
             install.add_icon = lambda *a: None\n\
             app = install.bundle('mac', {{'bundle_id': 'org.test.yard', 'team': 'T', 'console_host': 'h', \
             'profile': {profile:?}}}, pathlib.Path({binary:?}), 'ID', 'c', b'CHECKED')\n\
             print((app / 'Contents' / 'embedded.provisionprofile').read_bytes().decode())\n",
            dir = dir.to_str().unwrap(),
            profile = dir.join("mac.provisionprofile").to_str().unwrap(),
            binary = dir.join("Yard").to_str().unwrap(),
        ),
    );
    assert_eq!(out.lines().last(), Some("CHECKED"), "{out}");
    std::fs::remove_dir_all(dir).ok();
}

/// `devicectl list devices` that fails is reported with its own error, not as an unpaired
/// iPhone.
#[test]
fn a_failing_devicectl_is_reported_not_taken_for_no_iphone() {
    let dir = scratch("devicectl");
    let bin = dir.join("bin");
    fake_program(
        &bin,
        "xcrun",
        "echo 'CoreDevice service unavailable' >&2; exit 3",
    );
    let out = python_with(
        &bin,
        "try:\n    install.choose_device({}, {})\nexcept install.Refused as e:\n    print('; '.join(e.problems))\n",
    );
    assert!(out.contains("CoreDevice service unavailable"), "{out}");
    assert!(!out.contains("Pair one iPhone"), "{out}");
    std::fs::remove_dir_all(dir).ok();
}

/// The toolchain check is the same for both platforms: a Mac install reports a missing iOS
/// target too. `rustup` is a stand-in that has the toolchain and no target.
#[test]
fn the_mac_preflight_names_the_missing_ios_targets() {
    let dir = scratch("targets");
    let rustup = dir.join("rustup");
    std::fs::write(&rustup, "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&rustup, std::fs::Permissions::from_mode(0o755)).unwrap();
    let code = format!(
        "import sys\nsys.path.insert(0, {app:?})\nimport install\n\
         print('\\n'.join(install.toolchain_problems()))\n",
        app = app_dir().to_str().unwrap(),
    );
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    let out = Command::new("python3")
        .args(["-c", &code])
        .env("PATH", path)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        said.contains("target aarch64-apple-ios is missing"),
        "{said}"
    );
    assert!(
        said.contains("target aarch64-apple-ios-sim is missing"),
        "{said}"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// The scripts that build a bundle with no profile record the commit too, so About has it.
/// Their tools are stand-ins that do nothing.
#[test]
fn the_run_scripts_record_the_commit_in_the_bundle() {
    use std::os::unix::fs::PermissionsExt;
    for (script, plist, binary) in [
        (
            "run-mac.sh",
            "target/Yard.app/Contents/Info.plist",
            "target/debug/yard-app",
        ),
        (
            "run-ios.sh",
            "target/ios/Yard.app/Info.plist",
            "target/aarch64-apple-ios-sim/debug/yard-app",
        ),
    ] {
        let dir = scratch(&format!("run-{script}"));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for tool in ["cargo", "codesign", "open"] {
            std::fs::write(bin.join(tool), "#!/bin/sh\nexit 0\n").unwrap();
        }
        // actool's stand-in names the icon in the partial Info.plist it is asked for.
        std::fs::write(bin.join("xcrun"), ACTOOL_STAND_IN).unwrap();
        std::fs::write(
            bin.join("rustup"),
            "#!/bin/sh\necho aarch64-apple-ios-sim\n",
        )
        .unwrap();
        for tool in std::fs::read_dir(&bin).unwrap() {
            let path = tool.unwrap().path();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for file in [script, "install.py"] {
            std::fs::copy(app_dir().join(file), dir.join(file)).unwrap();
        }
        std::fs::create_dir_all(dir.join("icon")).unwrap();
        for look in ["light", "dark", "tinted"] {
            std::fs::write(dir.join(format!("icon/{look}.svg")), "").unwrap();
        }
        std::fs::create_dir_all(dir.join(binary).parent().unwrap()).unwrap();
        std::fs::write(dir.join(binary), "").unwrap();
        // The renderer's stand-in writes an empty image.
        let render = dir.join("target/debug/render-icon");
        std::fs::create_dir_all(render.parent().unwrap()).unwrap();
        std::fs::write(&render, "#!/bin/sh\n: > \"$2\"\n").unwrap();
        std::fs::set_permissions(&render, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = Command::new("bash")
            .arg(dir.join(script))
            .env("PATH", path)
            .env("UDID", "stand-in")
            .env("NO_GUI", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{script}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let info = std::fs::read_to_string(dir.join(plist)).unwrap();
        assert!(
            info.contains("<key>YardCommit</key>\n\t<string>unknown</string>"),
            "{script}: {info}"
        );
        assert!(
            info.contains("<key>CFBundleIconName</key>\n\t<string>AppIcon</string>"),
            "{script}: {info}"
        );
        std::fs::remove_dir_all(dir).ok();
    }
}

/// `xcrun actool` as a stand-in: the partial Info.plist it writes names the icon.
const ACTOOL_STAND_IN: &str = r#"#!/bin/sh
prev=
for arg in "$@"; do
  if [ "$prev" = --output-partial-info-plist ]; then
    printf '<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIconName</key><string>AppIcon</string></dict></plist>' > "$arg"
  fi
  prev=$arg
done
"#;

/// A PNG's width and height, from its header.
fn png_size(path: &Path) -> (u32, u32) {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(
        &bytes[..8],
        b"\x89PNG\r\n\x1a\n",
        "{} is no PNG",
        path.display()
    );
    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (word(16), word(20))
}

/// The icon's catalog is rendered from `app/icon/` by `render-icon`: the iPhone's holds each
/// drawing at 1024 pixels, light, dark and tinted; the Mac's holds the light one at every size it
/// lists. Each image the catalog names is there, at its size. Needs no Mac.
#[test]
fn the_icon_is_rendered_from_each_drawing_at_each_size() {
    for platform in ["mac", "iphone"] {
        let dir = scratch(&format!("icon-{platform}"));
        let out = python_with(
            &dir.join("bin"),
            &format!(
                "print(install.icon_catalog({platform:?}, pathlib.Path({dir:?}), pathlib.Path({render:?})))\n",
                dir = dir.to_str().unwrap(),
                render = env!("CARGO_BIN_EXE_render-icon"),
            ),
        );
        let icon = Path::new(out.trim()).join("AppIcon.appiconset");
        let contents: serde_json::Value =
            serde_json::from_slice(&std::fs::read(icon.join("Contents.json")).unwrap()).unwrap();
        let mut seen = Vec::new();
        for image in contents["images"].as_array().unwrap() {
            let name = image["filename"].as_str().unwrap();
            let points: u32 = image["size"]
                .as_str()
                .unwrap()
                .split('x')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let scale: u32 = image["scale"]
                .as_str()
                .map_or(1, |s| s.trim_end_matches('x').parse().unwrap());
            let pixels = points * scale;
            assert_eq!(
                png_size(&icon.join(name)),
                (pixels, pixels),
                "{platform}: {name}"
            );
            let look = image["appearances"][0]["value"].as_str().unwrap_or("light");
            assert!(
                name.starts_with(look),
                "{platform}: {name} is not the {look} drawing"
            );
            seen.push((look.to_string(), pixels));
        }
        let expected: Vec<(String, u32)> = if platform == "mac" {
            [16, 32, 32, 64, 128, 256, 256, 512, 512, 1024]
                .into_iter()
                .map(|p| ("light".to_string(), p))
                .collect()
        } else {
            ["light", "dark", "tinted"]
                .into_iter()
                .map(|l| (l.to_string(), 1024))
                .collect()
        };
        assert_eq!(seen, expected, "{platform}");
        std::fs::remove_dir_all(dir).ok();
    }
}

/// The icon step on a bundle as each script makes it: its Info.plist names the icon, and the
/// files it names are in the bundle. actool is Xcode's, so this runs on a Mac only.
#[cfg(target_os = "macos")]
#[test]
fn the_bundle_names_its_icon_and_holds_it() {
    for platform in ["mac", "iphone", "simulator"] {
        let dir = scratch(&format!("bundle-icon-{platform}"));
        let app = dir.join("Yard.app");
        let (info, resources) = if platform == "mac" {
            (
                app.join("Contents/Info.plist"),
                app.join("Contents/Resources"),
            )
        } else {
            (app.join("Info.plist"), app.clone())
        };
        std::fs::create_dir_all(info.parent().unwrap()).unwrap();
        std::fs::write(
            &info,
            b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleName</key><string>Yard</string></dict></plist>",
        )
        .unwrap();
        let out = python_with(
            &dir.join("bin"),
            &format!(
                "import json, plistlib\n\
                 install.add_icon({platform:?}, pathlib.Path({app:?}), pathlib.Path({render:?}))\n\
                 print(json.dumps(plistlib.loads(pathlib.Path({info:?}).read_bytes())))\n",
                app = app.to_str().unwrap(),
                render = env!("CARGO_BIN_EXE_render-icon"),
                info = info.to_str().unwrap(),
            ),
        );
        let plist: serde_json::Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
        assert_eq!(plist["CFBundleName"], "Yard", "{platform}: {plist}");
        assert!(
            resources.join("Assets.car").is_file(),
            "{platform}: no Assets.car"
        );
        if platform == "mac" {
            assert_eq!(plist["CFBundleIconName"], "AppIcon", "{platform}: {plist}");
            let file = plist["CFBundleIconFile"].as_str().unwrap();
            assert!(
                resources.join(format!("{file}.icns")).is_file(),
                "{platform}: {file}.icns missing"
            );
        } else {
            let primary = &plist["CFBundleIcons"]["CFBundlePrimaryIcon"];
            assert_eq!(
                primary["CFBundleIconName"], "AppIcon",
                "{platform}: {plist}"
            );
            let files = primary["CFBundleIconFiles"].as_array().unwrap();
            assert!(!files.is_empty(), "{platform}: {plist}");
            for file in files {
                let file = file.as_str().unwrap();
                assert!(
                    resources.join(format!("{file}@2x.png")).is_file(),
                    "{platform}: {file}@2x.png missing"
                );
            }
        }
        std::fs::remove_dir_all(dir).ok();
    }
}
