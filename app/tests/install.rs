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

/// Yard's config, whose `[console] rp_id` is `rp_id`, among the tables a real one has: a key of
/// the same name in another table is not taken.
fn yard_config(dir: &Path, rp_id: &str) -> PathBuf {
    let file = dir.join("yard.toml");
    std::fs::write(
        &file,
        format!(
            "database = \"yard.db\"\n\n[service]\nrp_id = \"not.this.one\"\n\n\
             [console]\nlisten = \"127.0.0.1:7878\"\norigin = \"https://{rp_id}\"\n\
             rp_id = \"{rp_id}\"  # the passkeys' host\n\n[[models.pool]]\nrp_id = \"nor.this\"\n"
        ),
    )
    .unwrap();
    file
}

/// The settings with no `console_host`, and both profiles matching them.
fn settings_without_host(dir: &Path) -> PathBuf {
    let file = dir.join("signing.toml");
    std::fs::write(
        &file,
        SETTINGS.replace("console_host = \"yard.test.internal\"\n", ""),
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
    file
}

/// t-1222: the console's host is `[console] rp_id` in yard's config; the settings file need not
/// name it, and the associated domain and the app's `Info.plist` both carry it.
#[test]
fn the_console_host_is_read_from_yard_config() {
    let dir = scratch("yard-config");
    let file = settings_without_host(&dir);
    let config = yard_config(&dir, "yard.tail0.ts.net");
    let out = python_with(
        &dir.join("bin"),
        &format!(
            "s = install.load_settings(pathlib.Path({file:?}), 'mac', pathlib.Path({config:?}))\n\
             print('HOST', s['console_host'])\n\
             print('DOMAINS', install.entitlements('iphone', s)['com.apple.developer.associated-domains'])\n\
             print('PLIST', install.info_plist('mac', s, 'c')['YardConsoleHost'])\n",
            file = file.to_str().unwrap(),
            config = config.to_str().unwrap(),
        ),
    );
    assert!(out.contains("HOST yard.tail0.ts.net\n"), "{out}");
    assert!(
        out.contains("DOMAINS ['webcredentials:yard.tail0.ts.net?mode=developer']"),
        "{out}"
    );
    assert!(out.contains("PLIST yard.tail0.ts.net\n"), "{out}");
    std::fs::remove_dir_all(dir).ok();
}

/// t-1222: a `console_host` in the settings file that differs from yard's `rp_id` is refused
/// before any build, naming both.
#[test]
fn a_console_host_that_differs_from_yard_rp_id_is_refused() {
    let dir = scratch("host-differs");
    let file = settings_without_host(&dir);
    std::fs::write(&file, SETTINGS).unwrap();
    let config = yard_config(&dir, "yard.tail0.ts.net");
    for platform in ["mac", "iphone"] {
        let (ok, err) = install(
            &[
                platform,
                "--settings",
                file.to_str().unwrap(),
                "--yard-config",
                config.to_str().unwrap(),
            ],
            &[],
        );
        assert!(!ok);
        let line = format!(
            r#"console_host "yard.test.internal" in the settings file differs from [console] rp_id "yard.tail0.ts.net" in {}"#,
            config.display()
        );
        assert!(err.contains(&line), "{line:?} missing from:\n{err}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// On a host that is not a Mac, settings and yard's config that agree leave only the host to
/// refuse, as do yard's config with no `console_host` in the settings.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_console_host_that_matches_yard_rp_id_passes() {
    let dir = scratch("host-matches");
    let bare = settings_without_host(&dir);
    let both = dir.join("both.toml");
    std::fs::write(&both, SETTINGS).unwrap();
    let config = yard_config(&dir, "yard.test.internal");
    for file in [&bare, &both] {
        let (ok, err) = install(
            &[
                "mac",
                "--check",
                "--settings",
                file.to_str().unwrap(),
                "--yard-config",
                config.to_str().unwrap(),
            ],
            &[],
        );
        assert!(!ok);
        assert_eq!(
            err.trim(),
            "install.py mac: refused:\n- The app is built and signed only on a Mac"
        );
    }
    std::fs::remove_dir_all(dir).ok();
}

/// With neither yard's config nor `console_host` the install is refused saying how to give it;
/// a config with no `[console] rp_id`, or none at the path, is refused naming it.
#[test]
fn a_console_host_from_nowhere_is_refused() {
    let dir = scratch("no-host");
    let file = settings_without_host(&dir);
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(
        err.contains("The console's host is not given: name yard's config with --yard-config"),
        "{err}"
    );
    let config = dir.join("yard.toml");
    std::fs::write(
        &config,
        "[console]\nlisten = \"127.0.0.1:7878\"\n[web]\nrp_id = \"x\"\n",
    )
    .unwrap();
    let missing = dir.join("absent.toml");
    for (path, line) in [
        (
            &config,
            format!("{} has no [console] rp_id", config.display()),
        ),
        (&missing, format!("No yard config at {}", missing.display())),
    ] {
        let (ok, err) = install(
            &[
                "mac",
                "--check",
                "--settings",
                file.to_str().unwrap(),
                "--yard-config",
                path.to_str().unwrap(),
            ],
            &[],
        );
        assert!(!ok);
        assert!(err.contains(&line), "{line:?} missing from:\n{err}");
    }
    std::fs::remove_dir_all(dir).ok();
}

/// A `[console] rp_id = ""` is no host: refused, not built with an empty YardConsoleHost.
#[test]
fn an_empty_yard_rp_id_is_refused() {
    let dir = scratch("empty-rp-id");
    let file = settings_without_host(&dir);
    let config = dir.join("yard.toml");
    std::fs::write(&config, "[console]\nrp_id = \"\"\n").unwrap();
    let (ok, err) = install(
        &[
            "mac",
            "--check",
            "--settings",
            file.to_str().unwrap(),
            "--yard-config",
            config.to_str().unwrap(),
        ],
        &[],
    );
    assert!(!ok);
    assert!(err.contains("rp_id in"), "{err}");
    assert!(err.contains("is empty"), "{err}");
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

/// What `install_over_app` ran: the script's output, and the calls the stubs logged, in order.
struct Ran {
    out: std::process::Output,
    calls: Vec<String>,
}

/// Runs `install_mac` over an installed app (marked by `Contents/old-marker`; the new copy has no
/// marker). `stubs` are the programs on `PATH`, as shell bodies, over `ditto`'s copy; each logs
/// its calls with `log` to `$LOG`. `before` is Python run before the install, with `install`
/// imported, to replace its clock or `run`. A refusal exits 1 with its problems on stderr, as
/// `main` does.
fn install_over_app(dir: &Path, stubs: &[(&str, String)], before: &str) -> Ran {
    use std::os::unix::fs::PermissionsExt;
    let dest = dir.join("Yard.app");
    write_app(&dest);
    std::fs::write(dest.join("Contents/old-marker"), "").unwrap();
    let new = dir.join("new");
    write_app(&new);
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("calls.log");
    // `ditto` logs whether the app was still running when it copied.
    let mut all = vec![(
        "ditto",
        "log ditto $([ -e '$RUN' ] && echo while-running); cp -R \"$1\" \"$2\"".to_string(),
    )];
    all.extend(stubs.iter().map(|(n, b)| (*n, b.clone())));
    for (name, body) in all {
        let f = bin.join(name);
        let body = body.replace("$RUN", &dir.join("running").display().to_string());
        std::fs::write(
            &f,
            format!(
                "#!/bin/sh\nlog() {{ echo \"$*\" >> '{}'; }}\n{body}\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let code = format!(
        "import sys, pathlib, subprocess\nsys.path.insert(0, {app:?})\nimport install\n\
         install.MAC_DEST = pathlib.Path({dest:?})\n{before}\n\
         try:\n    install.install_mac(pathlib.Path({new:?}), {{'bundle_id': 'org.test.yard'}})\n\
         except install.Refused as e:\n    print(*e.problems, file=sys.stderr)\n    sys.exit(1)\n",
        app = app_dir().to_str().unwrap(),
        dest = dest.to_str().unwrap(),
        new = new.to_str().unwrap(),
    );
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = Command::new("python3")
        .args(["-c", &code])
        .env("PATH", path)
        .output()
        .unwrap();
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    Ran { out, calls }
}

/// A `pgrep` that reports the app while `$RUN` exists, and logs the pattern it was given.
const PGREP: &str = "log pgrep \"$@\"; [ -e '$RUN' ]";

/// Python that replaces the clock and the pause with a fake one that the pause advances, so the
/// wait runs with no time passing, and prints the fake time at the end.
const FAKE_CLOCK: &str = "t = [0.0]\ninstall.CLOCK = lambda: t[0]\n\
     def nap(s):\n    t[0] += s\ninstall.SLEEP = nap\n\
     import atexit\natexit.register(lambda: print('elapsed', t[0]))\n";

/// Installing over a running app asks it to quit first, replaces the bundle only once it is
/// gone, and opens the new copy last (t-827). The stubs keep state: `pgrep` finds the app while
/// `$RUN` exists and only `osascript`'s quit request removes it, and each call logs what it saw.
#[test]
fn an_install_over_a_running_app_quits_replaces_and_opens_in_that_order() {
    let dir = scratch("running");
    std::fs::write(dir.join("running"), "").unwrap();
    let stubs = [
        ("pgrep", PGREP.to_string()),
        (
            "osascript",
            "log osascript \"$@\"; rm -f '$RUN'".to_string(),
        ),
        (
            "open",
            "log open \"$@\" marker=$([ -e \"$1/Contents/old-marker\" ] && echo old || echo new)"
                .to_string(),
        ),
    ];
    let ran = install_over_app(&dir, &stubs, "");
    assert!(
        ran.out.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.out.stderr)
    );
    let dest = dir.join("Yard.app");
    let exe = dest.join("Contents/MacOS/yard-app");
    // The calls that are not lookups, in order: quit while running, copy with it gone, open the
    // new bundle in place.
    let acts: Vec<&str> = ran
        .calls
        .iter()
        .filter(|c| !c.starts_with("pgrep"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        acts,
        [
            "osascript -e tell application id \"org.test.yard\" to quit",
            "ditto",
            &format!("open {} marker=new", dest.display()),
        ],
        "calls: {:?}",
        ran.calls
    );
    // The lookup is by the installed executable's path, not the process name.
    assert!(
        ran.calls
            .iter()
            .any(|c| c.starts_with("pgrep") && c.ends_with(&exe.display().to_string())),
        "calls: {:?}",
        ran.calls
    );
    assert!(!dest.join("Contents/old-marker").exists());
    std::fs::remove_dir_all(dir).ok();
}

/// With the app not running the install goes straight on: no quit request, and nothing opened.
#[test]
fn an_install_with_the_app_not_running_goes_straight_on() {
    let dir = scratch("not-running");
    let stubs = [
        ("pgrep", PGREP.to_string()),
        ("osascript", "log osascript".to_string()),
        ("open", "log open".to_string()),
    ];
    let ran = install_over_app(&dir, &stubs, "");
    assert!(
        ran.out.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.out.stderr)
    );
    assert!(
        ran.calls
            .iter()
            .all(|c| !c.starts_with("osascript") && !c.starts_with("open")),
        "a quit or open with the app not running: {:?}",
        ran.calls
    );
    assert!(
        !dir.join("Yard.app/Contents/old-marker").exists(),
        "the new copy was not installed"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// An app still running after the wait stops the install with status 1 and says so, and the
/// installed bundle is left as it was (D-827-1). The install never kills it. The clock is a fake
/// one that the polling pause advances, so the 10 seconds pass at once and are read off it.
#[test]
fn an_app_that_does_not_quit_stops_the_install_and_keeps_its_bundle() {
    let dir = scratch("still-running");
    std::fs::write(dir.join("running"), "").unwrap();
    let stubs = [
        ("pgrep", PGREP.to_string()),
        // A quit request the app ignores: it stays running.
        ("osascript", "log osascript \"$@\"".to_string()),
        ("open", "log open".to_string()),
    ];
    let ran = install_over_app(&dir, &stubs, FAKE_CLOCK);
    assert_eq!(ran.out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&ran.out.stderr);
    assert!(
        err.contains(
            "Yard is still running and did not quit; quit it, then run install.py mac again"
        ),
        "{err}"
    );
    let said = String::from_utf8_lossy(&ran.out.stdout);
    assert!(
        said.contains("elapsed 10.0"),
        "the wait was not the 10 seconds: {said}"
    );
    let acts: Vec<&String> = ran
        .calls
        .iter()
        .filter(|c| !c.starts_with("pgrep"))
        .collect();
    assert_eq!(
        acts,
        ["osascript -e tell application id \"org.test.yard\" to quit"],
        "one quit request and nothing copied or opened"
    );
    assert!(
        dir.join("Yard.app/Contents/old-marker").exists(),
        "the installed bundle was replaced"
    );
    assert!(!dir.join("Yard.app.installing").exists());
    assert!(!dir.join("Yard.app.old").exists());
    std::fs::remove_dir_all(dir).ok();
}

/// A quit request that never gets an answer (a hung app does not reply to the Apple event) is
/// cut off by the same 10 seconds, so the install exits 1 instead of waiting on `osascript`.
/// `run` is wrapped to record the time limit it gives `osascript`, and to time out as a hung
/// request would.
#[test]
fn a_quit_request_that_gets_no_answer_is_cut_off_by_the_wait() {
    let dir = scratch("hung-quit");
    std::fs::write(dir.join("running"), "").unwrap();
    let stubs = [
        ("pgrep", PGREP.to_string()),
        ("osascript", "log osascript".to_string()),
        ("open", "log open".to_string()),
    ];
    let before = format!(
        "{FAKE_CLOCK}real = install.run\n\
         def hung(*cmd, **kw):\n    if cmd[0] == 'osascript':\n\
         \x20       print('limit', kw.get('timeout'))\n\
         \x20       t[0] += kw['timeout']\n\
         \x20       raise subprocess.TimeoutExpired(cmd, kw['timeout'])\n\
         \x20   return real(*cmd, **kw)\n\
         install.run = hung\n"
    );
    let ran = install_over_app(&dir, &stubs, &before);
    assert_eq!(ran.out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&ran.out.stdout);
    assert!(said.contains("limit 10.0"), "no limit on the quit: {said}");
    // The request used the whole wait, so there was nothing left to poll for.
    assert!(said.contains("elapsed 10.0"), "{said}");
    assert!(
        String::from_utf8_lossy(&ran.out.stderr).contains("did not quit"),
        "{}",
        String::from_utf8_lossy(&ran.out.stderr)
    );
    assert!(dir.join("Yard.app/Contents/old-marker").exists());
    std::fs::remove_dir_all(dir).ok();
}

/// When the new copy cannot be opened after it is installed, the install fails: it does not
/// report success with no instance running.
#[test]
fn a_failed_relaunch_fails_the_install() {
    let dir = scratch("open-fails");
    std::fs::write(dir.join("running"), "").unwrap();
    let stubs = [
        ("pgrep", PGREP.to_string()),
        ("osascript", "rm -f '$RUN'".to_string()),
        ("open", "echo 'no such app' >&2; exit 1".to_string()),
    ];
    let ran = install_over_app(&dir, &stubs, "");
    assert_eq!(ran.out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&ran.out.stderr);
    assert!(
        err.contains("did not open") && err.contains("no such app"),
        "{err}"
    );
    assert!(
        !dir.join("Yard.app/Contents/old-marker").exists(),
        "the bundle was installed first"
    );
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

/// With `keychain` set, the identity is looked up in that keychain alone, so a certificate the
/// search list holds twice is one there, and every signing call names the keychain. With none
/// set, neither program is given one. `security` and `codesign` are stand-ins that record what
/// they were asked; `security` lists the certificate twice unless it is given a keychain.
#[test]
fn a_named_keychain_is_the_only_one_searched_and_every_signing_names_it() {
    let dir = scratch("keychain");
    let bin = dir.join("bin");
    // The SHA-1 of `cert`.
    let line = r#"  1) CD1B5069963D9878F92F1CFBE77F8912CDD5B2ED \"Apple Development: Test\""#;
    fake_program(
        &bin,
        "security",
        &format!(
            "echo \"$*\" >> '{log}'\n[ \"$1\" = find-identity ] || exit 0\necho \"{line}\"\n[ $# -gt 4 ] || echo \"{line}\"",
            log = dir.join("security.log").display(),
        ),
    );
    fake_program(
        &bin,
        "codesign",
        &format!("echo \"$*\" >> '{}'", dir.join("codesign.log").display()),
    );
    std::fs::write(dir.join("yard-app"), b"app").unwrap();
    std::fs::write(dir.join("yard-notify"), b"extension").unwrap();
    std::fs::write(dir.join("plain.toml"), SETTINGS).unwrap();
    std::fs::write(
        dir.join("named.toml"),
        format!("keychain = \"signing.keychain-db\"\n{SETTINGS}"),
    )
    .unwrap();
    let out = python_with(
        &bin,
        &format!(
            "import os\n\
             os.chdir({dir:?})\n\
             install.APP_DIR = pathlib.Path({dir:?})\n\
             install.info_plist = lambda *a: {{'CFBundleShortVersionString': '1', 'CFBundleVersion': '1'}}\n\
             install.add_icon = lambda *a: None\n\
             for name in ('named.toml', 'plain.toml'):\n\
             \x20   settings = install.load_settings(pathlib.Path(name), 'iphone')\n\
             \x20   try:\n\
             \x20       identity = install.choose_identity(settings, {{'DeveloperCertificates': [b'cert']}}, 'iphone')\n\
             \x20   except install.Refused as e:\n\
             \x20       print('; '.join(e.problems))\n\
             \x20       identity = 'ID'\n\
             \x20   install.bundle('iphone', settings, pathlib.Path('yard-app').resolve(), identity, 'c', b'APP', b'NOTIFY')\n",
            dir = dir.to_str().unwrap(),
        ),
    );
    // The script's own working directory, as python resolves it.
    let keychain = dir.canonicalize().unwrap().join("signing.keychain-db");
    let keychain = keychain.to_str().unwrap();
    let asked = std::fs::read_to_string(dir.join("security.log")).unwrap();
    // The search list is read and written only for the run that names a keychain.
    assert_eq!(
        asked.lines().collect::<Vec<_>>(),
        [
            format!("find-identity -v -p codesigning {keychain}"),
            "list-keychains -d user".to_owned(),
            format!("list-keychains -d user -s {keychain}"),
            "list-keychains -d user -s".to_owned(),
            "find-identity -v -p codesigning".to_owned(),
        ],
    );
    // Only the run with no keychain finds two.
    assert_eq!(out.matches("more than one certificate").count(), 1, "{out}");
    let signed = std::fs::read_to_string(dir.join("codesign.log")).unwrap();
    let signs: Vec<&str> = signed.lines().collect();
    assert_eq!(signs.len(), 4, "{signed}");
    let named = format!("--force --timestamp=none --keychain {keychain} --sign CD1B");
    assert!(signs[..2].iter().all(|s| s.starts_with(&named)), "{signed}");
    assert!(signs[0].ends_with("YardNotify.appex"), "{signed}");
    assert!(signs[1].ends_with("Yard.app"), "{signed}");
    assert!(!signs[2..].join("\n").contains("--keychain"), "{signed}");
    std::fs::remove_dir_all(dir).ok();
}

const LIST: &str = "/k/login.keychain-db\n/k/with space.keychain-db\n";

/// Signs a Mac bundle and its extension with the keychain `/k/signing.keychain-db`, over the
/// search list `LIST`. `security` is a stand-in that keeps the list in a file, one entry a line,
/// and fails the call numbered `failing_set` that sets it; `codesign` is one that records the list
/// it runs under and then does `during`. What the script printed, the list left, and the list as
/// each signing saw it.
fn sign_over_search_list(tag: &str, during: &str, failing_set: u32) -> (String, String, String) {
    let dir = scratch(tag);
    let bin = dir.join("bin");
    let (list, seen, sets) = (dir.join("list"), dir.join("seen"), dir.join("sets"));
    std::fs::write(&list, LIST).unwrap();
    fake_program(
        &bin,
        "security",
        &format!(
            r#"if [ "$4" = -s ]; then
  echo >> '{sets}'
  [ "$(wc -l < '{sets}')" -eq {failing_set} ] && {{ echo 'no write' >&2; exit 1; }}
  shift 4
  : > '{list}'
  for k; do echo "$k" >> '{list}'; done
else
  sed 's/.*/    "&"/' '{list}'
fi"#,
            sets = sets.display(),
            list = list.display(),
        ),
    );
    fake_program(
        &bin,
        "codesign",
        &format!(
            "cat '{}' >> '{}'\necho -- >> '{}'\n{during}",
            list.display(),
            seen.display(),
            seen.display()
        ),
    );
    std::fs::write(dir.join("yard-app"), b"app").unwrap();
    std::fs::write(dir.join("yard-notify"), b"extension").unwrap();
    let out = python_with(
        &bin,
        &format!(
            "import signal, subprocess\n\
             install.APP_DIR = pathlib.Path({dir:?})\n\
             install.info_plist = lambda *a: {{'CFBundleShortVersionString': '1', 'CFBundleVersion': '1'}}\n\
             install.add_icon = lambda *a: None\n\
             try:\n\
             \x20   install.bundle('mac', {{'bundle_id': 'org.test.yard', 'team': 'T', 'console_host': 'h', \
             'keychain': '/k/signing.keychain-db'}}, pathlib.Path({binary:?}), 'ID', 'c', b'APP', b'NOTIFY')\n\
             \x20   print('signed')\n\
             except subprocess.CalledProcessError:\n\
             \x20   print('codesign failed')\n\
             except install.Interrupted as e:\n\
             \x20   print('stopped by', signal.Signals(e.signum).name)\n\
             except install.Refused as e:\n\
             \x20   print('; '.join(e.problems))\n",
            dir = dir.to_str().unwrap(),
            binary = dir.join("yard-app").to_str().unwrap(),
        ),
    );
    let left = std::fs::read_to_string(&list).unwrap();
    let seen = std::fs::read_to_string(&seen).unwrap();
    std::fs::remove_dir_all(dir).ok();
    (out, left, seen)
}

/// The named keychain is first while `codesign` runs, and the list is as before afterwards:
/// after a success, a failing `codesign`, and each signal that can stop the script while it signs.
#[test]
fn the_named_keychain_is_first_while_signing_and_the_list_is_then_put_back() {
    let first = format!("/k/signing.keychain-db\n{LIST}--\n");
    for (tag, during, said, signings) in [
        ("list-ok", "exit 0", "signed", 2),
        ("list-fails", "exit 1", "codesign failed", 1),
        (
            "list-int",
            "kill -INT $PPID; exec sleep 30",
            "stopped by SIGINT",
            1,
        ),
        (
            "list-term",
            "kill -TERM $PPID; exec sleep 30",
            "stopped by SIGTERM",
            1,
        ),
        (
            "list-hup",
            "kill -HUP $PPID; exec sleep 30",
            "stopped by SIGHUP",
            1,
        ),
    ] {
        let (out, left, seen) = sign_over_search_list(tag, during, 0);
        assert_eq!(out.lines().last(), Some(said), "{tag}: {out}");
        assert_eq!(seen, first.repeat(signings), "{tag}");
        assert_eq!(left, LIST, "{tag}");
    }
}

/// A list that cannot be put back fails the install and says how to put it back by hand.
#[test]
fn a_search_list_that_cannot_be_put_back_is_refused_with_the_command() {
    let (out, _, _) = sign_over_search_list("list-stuck", "exit 0", 2);
    assert!(
        out.contains(
            "Put it back with: security list-keychains -d user -s /k/login.keychain-db '/k/with space.keychain-db'"
        ),
        "{out}"
    );
    assert!(!out.contains("signed\n"), "{out}");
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

/// The iPhone, paired or named in the settings, must be in the extension's profile as well as the
/// app's: a phone the extension's profile leaves out will not run the embedded extension. `xcrun` is a stand-in that
/// lists one paired iPhone, UDID-1.
#[test]
fn an_iphone_the_extension_profile_does_not_list_is_refused() {
    let dir = scratch("device-notify");
    let bin = dir.join("bin");
    fake_program(
        &bin,
        "xcrun",
        r#"out=; while [ $# -gt 0 ]; do [ "$1" = --json-output ] && out=$2; shift; done
printf '%s' '{"result":{"devices":[{"identifier":"ID-1","hardwareProperties":{"platform":"iOS","udid":"UDID-1"},"connectionProperties":{"pairingState":"paired"},"deviceProperties":{"name":"Test phone"}}]}}' > "$out""#,
    );
    let out = python_with(
        &bin,
        r#"def pick(app, notify, device=None):
    try:
        print(install.choose_device({'device': device} if device else {}, {'ProvisionedDevices': app}, notify))
    except install.Refused as e:
        print('; '.join(e.problems))
pick(['UDID-1'], {'ProvisionedDevices': ['UDID-2']})
pick(['UDID-1'], {'ProvisionedDevices': ['UDID-1']})
pick(['UDID-1'], None)
pick(['UDID-2'], {'ProvisionedDevices': ['UDID-1']})
pick(['UDID-1'], {'ProvisionedDevices': ['UDID-2']}, 'UDID-1')
pick(['UDID-1'], {'ProvisionedDevices': ['UDID-2']}, 'Test phone')
pick(['UDID-2'], {'ProvisionedDevices': ['UDID-1']}, 'ID-1')
pick(['UDID-1'], {'ProvisionedDevices': ['UDID-1']}, 'Test phone')
pick(['UDID-1'], None, 'Other phone')
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "Test phone is not in the notification extension profile: register it, then make the profile again",
            "ID-1",
            "ID-1",
            "Test phone is not in the iPhone profile: register it, then make the profile again",
            // A phone named in the settings is held to the same profiles.
            "Test phone is not in the notification extension profile: register it, then make the profile again",
            "Test phone is not in the notification extension profile: register it, then make the profile again",
            "Test phone is not in the iPhone profile: register it, then make the profile again",
            "ID-1",
            // One devicectl does not list is passed on for devicectl to report.
            "Other phone",
        ],
        "{out}"
    );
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
        std::fs::create_dir_all(dir.join("icon/AppIcon.icon")).unwrap();
        std::fs::create_dir_all(dir.join(binary).parent().unwrap()).unwrap();
        std::fs::write(dir.join(binary), "").unwrap();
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
        // actool compiles the Icon Composer file itself, and names the icon after it.
        let log = std::fs::read_to_string(bin.join("xcrun.log")).unwrap();
        // The script runs from the resolved path (macOS temp dirs sit behind /var -> /private/var).
        let icon = dir.canonicalize().unwrap().join("icon/AppIcon.icon");
        assert!(
            log.lines().any(
                |l| l.starts_with(&format!("actool {} --compile", icon.display()))
                    && l.contains("--app-icon AppIcon ")
            ),
            "{script}: {log}"
        );
        std::fs::remove_dir_all(dir).ok();
    }
}

/// `xcrun actool` as a stand-in: the partial Info.plist it writes names the icon. Each call's
/// arguments go to xcrun.log beside it.
const ACTOOL_STAND_IN: &str = r#"#!/bin/sh
echo "$*" >> "$(dirname "$0")/xcrun.log"
prev=
for arg in "$@"; do
  if [ "$prev" = --output-partial-info-plist ]; then
    printf '<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIconName</key><string>AppIcon</string></dict></plist>' > "$arg"
  fi
  prev=$arg
done
"#;

/// The Icon Composer file's layers, front first as icon.json lists them (its groups front
/// first, each group's layers front first): each layer's name and its SVG in each look.
fn icon_layers() -> Vec<(String, [String; 3])> {
    let icon = app_dir().join("icon/AppIcon.icon");
    let doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(icon.join("icon.json")).unwrap()).unwrap();
    let mut out = Vec::new();
    for group in doc["groups"].as_array().unwrap() {
        for layer in group["layers"].as_array().unwrap() {
            // Xcode reads a layer's image only from this list, whose first entry names no
            // appearance and is the light image; a bare "image-name" key is ignored for the dark
            // and tinted looks.
            assert!(
                layer.get("image-name").is_none(),
                "{layer}: bare image-name"
            );
            let special = |look: Option<&str>| {
                let found = layer["image-name-specializations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["appearance"].as_str() == look)
                    .unwrap_or_else(|| panic!("{layer}: no {look:?} image"));
                found["value"].as_str().unwrap().to_string()
            };
            out.push((
                layer["name"].as_str().unwrap().to_string(),
                [
                    special(None),
                    special(Some("dark")),
                    special(Some("tinted")),
                ],
            ));
        }
    }
    out
}

/// The icon is an Icon Composer file whose layers are flat SVGs: the background, the Y, the inner
/// Y and the sleepers, each in a light, dark and tinted look, with no blur or shadow drawn in
/// (the system adds the glass). Stacked, each look reads as the drawing did: a dark Y on a light
/// ground, a light Y on a dark ground, and greys alone when tinted. No PNG is kept. Needs no Mac.
#[test]
fn the_icon_file_holds_each_layer_in_each_look() {
    use resvg::{tiny_skia, usvg};
    let layers = icon_layers();
    let names: Vec<&str> = layers.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["sleepers", "inner-y", "y", "background"]);
    let assets = app_dir().join("icon/AppIcon.icon/Assets");
    for (look, i) in [("light", 0), ("dark", 1), ("tinted", 2)] {
        let mut pixmap = tiny_skia::Pixmap::new(1024, 1024).unwrap();
        for (name, files) in layers.iter().rev() {
            let svg = std::fs::read_to_string(assets.join(&files[i])).unwrap();
            assert!(
                !svg.contains("<filter") && !svg.contains("<mask"),
                "{look} {name}: draws its own glass"
            );
            // The Y is stroked in straight segments, one per subpath: Icon Composer fills the
            // gap between the arms when a light Y is one open path through both arm tops.
            if name == "y" {
                assert_eq!(
                    svg.matches('M').count(),
                    svg.matches('L').count(),
                    "{look} {name}: a subpath with more than one segment"
                );
            }
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            assert_eq!(tree.size().width(), 1024.0, "{look} {name}");
            resvg::render(
                &tree,
                tiny_skia::Transform::identity(),
                &mut pixmap.as_mut(),
            );
        }
        // The old drawing of this look, redrawn without its shadow and highlight blur. Its
        // highlight stays clipped to the Y, so a layer that spills outside the Y, or a missing
        // sleeper or arm, shows as a difference.
        let (b0, b1, i0, i1, io, hl, ho, sl) = [
            (
                "#f4f8fc", "#cfdff0", "#3a4c60", "#141d27", ".92", "#fff", ".2", "#e6ebf0",
            ),
            (
                "#4a5566", "#262d38", "#ffffff", "#e3eaf2", "1", "#33445a", ".38", "#323a47",
            ),
            (
                "#2b2b2e", "#111113", "#f2f2f2", "#b8b8b8", ".92", "#fff", ".2", "#1a1a1c",
            ),
        ][i];
        let grad = |id: &str, c0: &str, c1: &str| {
            format!(
                "<linearGradient id='{id}' gradientUnits='userSpaceOnUse' x1='0' y1='140' x2='0' y2='884'><stop offset='0' stop-color='{c0}'/><stop offset='1' stop-color='{c1}'/></linearGradient>"
            )
        };
        let (g1, g2) = (grad("b", b0, b1), grad("i", i0, i1));
        let y = "M300 190 L512 560 L724 190 M512 560 L512 860";
        let stroke = "fill='none' stroke-linecap='round' stroke-linejoin='round'";
        let reference = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1024 1024'><defs>{g1}{g2}\
             <mask id='m' maskUnits='userSpaceOnUse' x='0' y='0' width='1024' height='1024'><path d='{y}' {stroke} stroke='#fff' stroke-width='168'/></mask></defs>\
             <rect width='1024' height='1024' fill='url(#b)'/>\
             <path d='{y}' {stroke} stroke='url(#i)' stroke-opacity='{io}' stroke-width='168'/>\
             <g mask='url(#m)'><path d='{y}' {stroke} stroke='{hl}' stroke-opacity='{ho}' stroke-width='50.4' transform='translate(0,-50.4)'/></g>\
             <g stroke='{sl}' stroke-opacity='.9' stroke-width='24'><path d='M370 435 L475 375 M328 361 L433 301 M286 287 L391 227 M549 375 L654 435 M591 301 L696 361 M633 227 L738 287 M572 665 L452 665 M572 734 L452 734 M572 803 L452 803'/></g></svg>"
        );
        let tree = usvg::Tree::from_str(&reference, &usvg::Options::default()).unwrap();
        let mut want = tiny_skia::Pixmap::new(1024, 1024).unwrap();
        resvg::render(&tree, tiny_skia::Transform::identity(), &mut want.as_mut());
        let off = pixmap
            .data()
            .iter()
            .zip(want.data())
            .filter(|(a, b)| a.abs_diff(**b) > 6)
            .count();
        assert!(
            off < 200,
            "{look}: {off} channel values differ from the old drawing"
        );
        if look == "tinted" {
            for p in pixmap.pixels() {
                let c = p.demultiply();
                let v = [c.red(), c.green(), c.blue()];
                assert!(
                    v.iter().max().unwrap() - v.iter().min().unwrap() <= 4,
                    "{look}: {v:?}"
                );
            }
        }
    }
    let mut stack = vec![app_dir().join("icon")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            // Linux needs committed raster exports; the package tests check their exact
            // sizes and contents. Apple icon sources must still contain no PNG copies.
            if path == app_dir().join("icon/linux") {
                continue;
            }
            assert_ne!(
                path.extension().and_then(|e| e.to_str()),
                Some("png"),
                "{}",
                path.display()
            );
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
}

/// The icon step on a bundle as each script makes it: its Info.plist names the icon, and the
/// files it names are in the bundle: the images actool flattens from the Icon Composer file for
/// systems before 26 (macOS 13, iOS 15). actool is Xcode's, so this runs on a Mac only.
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
                 install.add_icon({platform:?}, pathlib.Path({app:?}))\n\
                 print(json.dumps(plistlib.loads(pathlib.Path({info:?}).read_bytes())))\n",
                app = app.to_str().unwrap(),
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

/// The Mac bundle's compiled icon has a dark rendition, so the Mac shows the dark icon in dark
/// mode: `assetutil --info` lists an AppIcon rendition in the dark appearance. macOS only.
#[cfg(target_os = "macos")]
#[test]
fn the_mac_bundle_holds_a_dark_icon() {
    let dir = scratch("bundle-icon-dark");
    let app = dir.join("Yard.app");
    let info = app.join("Contents/Info.plist");
    std::fs::create_dir_all(info.parent().unwrap()).unwrap();
    std::fs::write(
        &info,
        b"<?xml version=\"1.0\"?><plist version=\"1.0\"><dict></dict></plist>",
    )
    .unwrap();
    python_with(
        &dir.join("bin"),
        &format!(
            "install.add_icon('mac', pathlib.Path({app:?}))\n",
            app = app.to_str().unwrap()
        ),
    );
    let car = app.join("Contents/Resources/Assets.car");
    let out = Command::new("xcrun")
        .args(["assetutil", "--info"])
        .arg(&car)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let entries: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let dark = entries.as_array().unwrap().iter().any(|e| {
        e["Name"] == "AppIcon" && e["Appearance"].as_str().is_some_and(|a| a.contains("Dark"))
    });
    assert!(dark, "no dark AppIcon rendition in Assets.car: {entries:#}");
    // The dark looks' own drawings are compiled in, not only the light ones.
    for layer in ["background", "y", "inner-y", "sleepers"] {
        let name = format!("AppIcon_Assets/{layer}-dark");
        assert!(
            entries
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["Name"] == name.as_str()),
            "no {name} in Assets.car: {entries:#}"
        );
    }
    std::fs::remove_dir_all(dir).ok();
}

/// Writes the settings with `[iphone] notify_profile` and the three profiles: the Mac's and the
/// iPhone's matching, the extension's for `notify_id`. The settings file's path.
fn with_notify_profile(tag: &str, notify_id: &str) -> PathBuf {
    let dir = scratch(tag);
    std::fs::write(
        dir.join("signing.toml"),
        SETTINGS.replace(
            "profile = \"phone.mobileprovision\"\n",
            "profile = \"phone.mobileprovision\"\nnotify_profile = \"notify.mobileprovision\"\n",
        ),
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
    std::fs::write(
        dir.join("notify.mobileprovision"),
        phone_profile("ABCDE12345", notify_id),
    )
    .unwrap();
    dir.join("signing.toml")
}

/// The extension's profile must be for `<bundle_id>.notify`: one for the app's own identifier
/// is refused before the build, and says what it must be.
#[test]
fn a_notification_extension_profile_for_another_identifier_is_refused() {
    let file = with_notify_profile("notify-differs", "ABCDE12345.org.test.yard");
    let (ok, err) = install(
        &["iphone", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(
        err.contains(
            "The iPhone notification extension profile is for identifier org.test.yard; \
             it must be org.test.yard.notify"
        ),
        "{err}"
    );
    std::fs::remove_dir_all(file.parent().unwrap()).ok();
}

/// A named extension profile that is not there is refused, not skipped.
#[test]
fn a_missing_notification_extension_profile_is_refused() {
    let file = with_notify_profile("notify-missing", "ABCDE12345.org.test.yard.notify");
    std::fs::remove_file(file.with_file_name("notify.mobileprovision")).unwrap();
    let (ok, err) = install(
        &["iphone", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(
        err.contains("The iPhone notification extension profile is not at"),
        "{err}"
    );
    std::fs::remove_dir_all(file.parent().unwrap()).ok();
}

/// A matching extension profile adds no problem of its own: what is left is the host's.
#[test]
fn a_matching_notification_extension_profile_passes_the_settings_check() {
    let file = with_notify_profile("notify-matches", "ABCDE12345.org.test.yard.notify");
    let (ok, err) = install(
        &["iphone", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!err.contains("notification extension"), "{err}");
    if !cfg!(target_os = "macos") {
        assert!(!ok);
        assert_eq!(
            err.trim(),
            "install.py iphone: refused:\n- The app is built and signed only on a Mac"
        );
    }
    std::fs::remove_dir_all(file.parent().unwrap()).ok();
}

/// The Mac's `[mac] notify_profile` is checked as the iPhone's is, against the Mac: one made for
/// the iPhone, or for the app's own identifier, is refused before the build and says so.
#[test]
fn a_mac_notification_extension_profile_for_the_iphone_or_another_identifier_is_refused() {
    let file = with_notify_profile("mac-notify-differs", "ABCDE12345.org.test.yard.notify");
    std::fs::write(
        &file,
        SETTINGS.replace(
            "profile = \"mac.provisionprofile\"\n",
            "profile = \"mac.provisionprofile\"\nnotify_profile = \"mac-notify.provisionprofile\"\n",
        ),
    )
    .unwrap();
    std::fs::write(
        file.with_file_name("mac-notify.provisionprofile"),
        phone_profile("ABCDE12345", "ABCDE12345.org.test.yard"),
    )
    .unwrap();
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!ok);
    assert!(
        err.contains("The Mac notification extension profile is for iOS, not the Mac"),
        "{err}"
    );
    assert!(
        err.contains(
            "The Mac notification extension profile is for identifier org.test.yard; \
             it must be org.test.yard.notify"
        ),
        "{err}"
    );
    std::fs::remove_dir_all(file.parent().unwrap()).ok();
}

/// The Mac's extension profile must list this Mac, as the iPhone's lists the phone: macOS will not
/// run the embedded extension on a Mac the profile leaves out. `system_profiler` is a stand-in that
/// prints one Mac, UDID-1.
#[test]
fn a_mac_the_notification_extension_profile_does_not_list_is_refused() {
    let dir = scratch("mac-notify-device");
    let bin = dir.join("bin");
    fake_program(
        &bin,
        "system_profiler",
        "printf '    Hardware UUID: HW-1\n    Provisioning UDID: UDID-1\n'",
    );
    let out = python_with(
        &bin,
        r#"print(install.this_mac_udid())
def check(held):
    print(install.mac_notify_problem(install.this_mac_udid(), {'ProvisionedDevices': held}))
check(['UDID-2'])
check(['UDID-1', 'UDID-2'])
check(['HW-1'])
print(install.mac_notify_problem(None, {'ProvisionedDevices': ['UDID-2']}))
print(install.mac_notify_problem('UDID-1', {}))
"#,
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "UDID-1",
            "This Mac is not in the Mac notification extension profile: register it, then make the profile again",
            "None",
            // The hardware UUID is not the provisioning UDID when the Mac prints both.
            "This Mac is not in the Mac notification extension profile: register it, then make the profile again",
            // A Mac whose UDID cannot be read, or a profile with no device list, is let through.
            "None",
            "None",
        ],
        "{out}"
    );
    std::fs::remove_dir_all(dir).ok();
}

/// A matching Mac extension profile adds no problem of its own.
#[test]
fn a_matching_mac_notification_extension_profile_passes_the_settings_check() {
    let file = with_notify_profile("mac-notify-matches", "ABCDE12345.org.test.yard.notify");
    std::fs::write(
        &file,
        SETTINGS.replace(
            "profile = \"mac.provisionprofile\"\n",
            "profile = \"mac.provisionprofile\"\nnotify_profile = \"mac-notify.provisionprofile\"\n",
        ),
    )
    .unwrap();
    std::fs::write(
        file.with_file_name("mac-notify.provisionprofile"),
        profile("ABCDE12345", "ABCDE12345.org.test.yard.notify"),
    )
    .unwrap();
    let (ok, err) = install(
        &["mac", "--check", "--settings", file.to_str().unwrap()],
        &[],
    );
    assert!(!err.contains("notification extension"), "{err}");
    if !cfg!(target_os = "macos") {
        assert!(!ok);
        assert_eq!(
            err.trim(),
            "install.py mac: refused:\n- The app is built and signed only on a Mac"
        );
    }
    std::fs::remove_dir_all(file.parent().unwrap()).ok();
}

/// Bundles for the iPhone with `notify` and returns what the script printed: the signings in
/// order, each `path entitlements-json`, then the extension's Info.plist as JSON when there is one.
fn iphone_bundle(tag: &str, notify: &str) -> (PathBuf, Vec<String>) {
    bundle_with("iphone", tag, notify)
}

/// Bundles for `platform` (mac or iphone) with `notify`, as [`iphone_bundle`] says. The
/// extension's files are read where that platform keeps them: on the Mac under the appex's
/// Contents, its executable under Contents/MacOS.
fn bundle_with(platform: &str, tag: &str, notify: &str) -> (PathBuf, Vec<String>) {
    let (appex, inner, exe, embedded) = if platform == "mac" {
        (
            "app / 'Contents' / 'PlugIns' / 'YardNotify.appex'",
            "appex / 'Contents'",
            "appex / 'Contents' / 'MacOS' / 'yard-notify'",
            "embedded.provisionprofile",
        )
    } else {
        (
            "app / 'PlugIns' / 'YardNotify.appex'",
            "appex",
            "appex / 'yard-notify'",
            "embedded.mobileprovision",
        )
    };
    let dir = scratch(tag);
    std::fs::write(dir.join("yard-app"), b"app").unwrap();
    std::fs::write(dir.join("yard-notify"), b"extension").unwrap();
    let out = python_with(
        &dir.join("bin"),
        &format!(
            "import json, plistlib\n\
             install.APP_DIR = pathlib.Path({dir:?})\n\
             install.info_plist = lambda *a: {{'CFBundleShortVersionString': '1.2', 'CFBundleVersion': '7'}}\n\
             install.add_icon = lambda *a: None\n\
             install.sign = lambda identity, ents, path, keychain: print('SIGN', path.name, json.dumps(ents, sort_keys=True))\n\
             app = install.bundle('{platform}', {{'bundle_id': 'org.test.yard', 'team': 'ABCDE12345', \
             'console_host': 'h'}}, pathlib.Path({binary:?}), 'ID', 'c', b'APP', {notify})\n\
             appex = {appex}\n\
             if appex.exists():\n\
             \x20   print('INFO', json.dumps(plistlib.loads(({inner} / 'Info.plist').read_bytes()), sort_keys=True))\n\
             \x20   print('EXE', ({exe}).read_bytes().decode())\n\
             \x20   print('PROFILE', ({inner} / '{embedded}').read_bytes().decode())\n",
            dir = dir.to_str().unwrap(),
            binary = dir.join("yard-app").to_str().unwrap(),
        ),
    );
    (dir, out.lines().map(str::to_owned).collect())
}

/// With the extension's profile, the iPhone bundle holds the extension: its executable, its
/// checked profile and an Info.plist naming the service point and the Rust principal class; it
/// is signed before the app, under its own identifier, and both list the app's Keychain group.
#[test]
fn the_iphone_bundle_holds_the_notification_extension_signed_first() {
    let (dir, lines) = iphone_bundle("bundle-notify", "b'NOTIFY'");
    let signs: Vec<&String> = lines.iter().filter(|l| l.starts_with("SIGN ")).collect();
    assert_eq!(signs.len(), 2, "{lines:#?}");
    let group = r#""keychain-access-groups": ["ABCDE12345.org.test.yard"]"#;
    assert!(signs[0].starts_with("SIGN YardNotify.appex "), "{lines:#?}");
    assert!(
        signs[0].contains(r#""application-identifier": "ABCDE12345.org.test.yard.notify""#),
        "{lines:#?}"
    );
    assert!(signs[0].contains(group), "{lines:#?}");
    assert!(signs[1].starts_with("SIGN Yard.app "), "{lines:#?}");
    assert!(signs[1].contains(group), "{lines:#?}");
    let info = lines.iter().find_map(|l| l.strip_prefix("INFO ")).unwrap();
    let info: serde_json::Value = serde_json::from_str(info).unwrap();
    assert_eq!(info["CFBundleIdentifier"], "org.test.yard.notify");
    assert_eq!(info["CFBundleExecutable"], "yard-notify");
    assert_eq!(info["CFBundlePackageType"], "XPC!");
    assert_eq!(info["CFBundleShortVersionString"], "1.2");
    assert_eq!(info["CFBundleVersion"], "7");
    assert_eq!(
        info["NSExtension"]["NSExtensionPointIdentifier"],
        "com.apple.usernotifications.service"
    );
    assert_eq!(
        info["NSExtension"]["NSExtensionPrincipalClass"],
        "YardNotificationService"
    );
    assert!(lines.contains(&"EXE extension".to_owned()), "{lines:#?}");
    assert!(lines.contains(&"PROFILE NOTIFY".to_owned()), "{lines:#?}");
    std::fs::remove_dir_all(dir).ok();
}

/// The class the extension's Info.plist names is the one the extension registers.
#[test]
fn the_principal_class_is_the_one_the_extension_registers() {
    let script = std::fs::read_to_string(app_dir().join("install.py")).unwrap();
    let source = std::fs::read_to_string(app_dir().join("src/bin/notify.rs")).unwrap();
    assert!(
        script.contains(r#"PRINCIPAL = "YardNotificationService""#),
        "install.py names another class"
    );
    assert!(
        source.contains(r#"c"YardNotificationService""#),
        "src/bin/notify.rs registers another class"
    );
}

/// With no extension profile, the iPhone bundle has no extension and only the app is signed.
#[test]
fn the_iphone_bundle_without_an_extension_profile_has_no_extension() {
    let (dir, lines) = iphone_bundle("bundle-no-notify", "None");
    let signs: Vec<&String> = lines.iter().filter(|l| l.starts_with("SIGN ")).collect();
    assert_eq!(signs.len(), 1, "{lines:#?}");
    assert!(signs[0].starts_with("SIGN Yard.app "), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.starts_with("INFO ")), "{lines:#?}");
    std::fs::remove_dir_all(dir).ok();
}

/// With the Mac's extension profile, the Mac bundle holds the extension in Contents/PlugIns, laid
/// out as a Mac bundle, signed before the app under its own identifier and in the App Sandbox,
/// which the system requires of a Mac extension; the app and the extension list the same
/// Keychain group, and the app stays outside the sandbox.
#[test]
fn the_mac_bundle_holds_the_notification_extension_signed_first() {
    let (dir, lines) = bundle_with("mac", "mac-bundle-notify", "b'NOTIFY'");
    let signs: Vec<&String> = lines.iter().filter(|l| l.starts_with("SIGN ")).collect();
    assert_eq!(signs.len(), 2, "{lines:#?}");
    let group = r#""keychain-access-groups": ["ABCDE12345.org.test.yard"]"#;
    assert!(signs[0].starts_with("SIGN YardNotify.appex "), "{lines:#?}");
    assert!(
        signs[0]
            .contains(r#""com.apple.application-identifier": "ABCDE12345.org.test.yard.notify""#),
        "{lines:#?}"
    );
    assert!(
        signs[0].contains(r#""com.apple.security.app-sandbox": true"#),
        "{lines:#?}"
    );
    assert!(signs[0].contains(group), "{lines:#?}");
    assert!(signs[1].starts_with("SIGN Yard.app "), "{lines:#?}");
    assert!(signs[1].contains(group), "{lines:#?}");
    assert!(!signs[1].contains("app-sandbox"), "{lines:#?}");
    let info = lines.iter().find_map(|l| l.strip_prefix("INFO ")).unwrap();
    let info: serde_json::Value = serde_json::from_str(info).unwrap();
    assert_eq!(info["CFBundleIdentifier"], "org.test.yard.notify");
    assert_eq!(info["CFBundleExecutable"], "yard-notify");
    assert_eq!(info["CFBundlePackageType"], "XPC!");
    assert_eq!(info["CFBundleVersion"], "7");
    assert_eq!(info["LSMinimumSystemVersion"], "13.0");
    assert!(info.get("UIDeviceFamily").is_none(), "{info}");
    assert_eq!(
        info["NSExtension"]["NSExtensionPointIdentifier"],
        "com.apple.usernotifications.service"
    );
    assert_eq!(
        info["NSExtension"]["NSExtensionPrincipalClass"],
        "YardNotificationService"
    );
    assert!(lines.contains(&"EXE extension".to_owned()), "{lines:#?}");
    assert!(lines.contains(&"PROFILE NOTIFY".to_owned()), "{lines:#?}");
    std::fs::remove_dir_all(dir).ok();
}

/// With no Mac extension profile, the Mac bundle has no extension and only the app is signed.
#[test]
fn the_mac_bundle_without_an_extension_profile_has_no_extension() {
    let (dir, lines) = bundle_with("mac", "mac-bundle-no-notify", "None");
    let signs: Vec<&String> = lines.iter().filter(|l| l.starts_with("SIGN ")).collect();
    assert_eq!(signs.len(), 1, "{lines:#?}");
    assert!(signs[0].starts_with("SIGN Yard.app "), "{lines:#?}");
    assert!(!lines.iter().any(|l| l.starts_with("INFO ")), "{lines:#?}");
    std::fs::remove_dir_all(dir).ok();
}
