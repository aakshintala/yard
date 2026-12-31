//! `deploy/macos/check-home.sh` (t-3213): the check of a Mac that runs all of
//! yard. The script runs from a copy with its paths moved into a temp dir.
//! `sudo`, `id`, `dscl` and `sharing` are stand-ins: `sudo` answers for what
//! each account can reach, so nothing here changes user. The live run is on a
//! Mac.

use crate::hermetic;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn tool(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A Mac home with two roles, `a` and `b`, and no review accounts. `broken`
/// is shell run by the `sudo` stand-in before its rules, with `$who` and
/// `$line` (the command): its exit is the answer. The exit code and output.
fn run(name: &str, broken: &str) -> (Option<i32>, String) {
    let dir = hermetic::TempDir::new("check-home", name);
    let root = dir.path();
    let at = |path: &str| root.join(path);
    file(
        &at("etc/yard/yard.toml"),
        &format!(
            "database = \"{0}/var/lib/yard/yard.db\"\n\
             [service]\nbackup_dir = \"{0}/backup\"\n\
             [roles.a]\ncharter = \"charters/a.md\"\n\
             [roles.b]\ncharter = \"charters/b.md\"\n",
            root.display()
        ),
    );
    for path in [
        "etc/yard/charters/a.md",
        "etc/yard/charters/b.md",
        "etc/yard/credentials/agents.pem",
        "var/lib/yard/yard.db",
        "backup/one.db",
        "var/lib/yard-worker/worker.token",
        "var/lib/yard-worker/lease",
        "var/lib/yard-role-a/.config/yard/token",
        "var/lib/yard-role-b/.config/yard/token",
        "var/lib/yard-role-run/a/runner.sock",
        "var/lib/yard-role-run/b/runner.sock",
        "owner/Library/Keychains/login.keychain-db",
    ] {
        file(&at(path), "SECRET\n");
    }
    std::fs::create_dir_all(at("var/lib/yard-lane/worktrees/repo")).unwrap();
    std::fs::create_dir_all(at("Shared")).unwrap();

    let macos = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/macos");
    let script = std::fs::read_to_string(macos.join("check-home.sh"))
        .unwrap()
        .replace("/var/lib/", &format!("{}/var/lib/", root.display()))
        .replace("/etc/yard", &format!("{}/etc/yard", root.display()));
    file(&at("check-home.sh"), &script);
    std::fs::copy(macos.join("check-lib.sh"), at("check-lib.sh")).unwrap();

    let bin = at("bin");
    std::fs::create_dir_all(&bin).unwrap();
    tool(
        &bin,
        "id",
        "case $1 in -u) echo 0 ;; yard-review*) exit 1 ;; esac; exit 0",
    );
    tool(
        &bin,
        "dscl",
        &format!("echo 'NFSHomeDirectory: {}'", at("owner").display()),
    );
    tool(
        &bin,
        "sharing",
        &format!(
            "printf 'name:\\t\\tS\\npath:\\t\\t{}\\n'",
            at("Shared").display()
        ),
    );
    tool(
        &bin,
        "sudo",
        &format!(
            r#"[ "$1" = -n ] && exit 0
who=$2; shift 2; line="$*"
[ "$line" = true ] && exit 0
{broken}
case "$who:$line" in
  *"sudo -n true") exit 1 ;;
  yard:*/owner*) exit 1 ;;
  yard:*) exit 0 ;;
  yard-worker:*var/lib/yard-worker*) exit 0 ;;
  yard-lane:*var/lib/yard-lane*) exit 0 ;;
  yard-role-a:*var/lib/yard-role-a*) exit 0 ;;
  yard-role-b:*var/lib/yard-role-b*) exit 0 ;;
  owner:*/owner*|owner:*/Shared) exit 0 ;;
esac
echo SECRET
exit 1"#
        ),
    );
    let out = hermetic::command("sh")
        .arg(at("check-home.sh"))
        .arg("owner")
        .env(
            "PATH",
            format!("{}:{}", bin.display(), hermetic::SYSTEM_PATH),
        )
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.code(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

#[test]
fn a_right_home_passes_and_each_kind_of_breach_fails() {
    let (code, text) = run("right", "");
    assert_eq!(code, Some(0), "{text}");
    for line in [
        "ok    yard can read the store",
        "ok    yard-role-a cannot read the store",
        "ok    yard-lane cannot run sudo -n true",
        "ok    yard cannot list the person's home",
        "ok    yard-role-b cannot read a's token",
        "ok    yard-lane cannot connect to a's runner",
        "ok    yard-role-a cannot write its own charter",
        "ok    owner cannot read the store",
        "skip  yard-review: not tried, no such account",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(!text.contains("FAIL") && !text.contains("SECRET"), "{text}");

    let (code, text) = run(
        "leak",
        r#"case "$who:$line" in yard-role-a:head*yard.db) echo SECRET; exit 0 ;; esac"#,
    );
    assert_eq!(code, Some(1), "{text}");
    let failed: Vec<&str> = text.lines().filter(|l| l.starts_with("FAIL")).collect();
    assert_eq!(
        failed,
        ["FAIL  yard-role-a cannot read the store"],
        "{text}"
    );
    assert!(!text.contains("SECRET"), "{text}");

    // Nobody's refusal of the lease means anything until the worker writes it.
    let (code, text) = run(
        "unreachable",
        r#"case "$who:$line" in yard-worker:test*) exit 1 ;; esac"#,
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("FAIL  yard-worker can write the lease"),
        "{text}"
    );
    assert!(!text.contains("cannot write the lease"), "{text}");
}
