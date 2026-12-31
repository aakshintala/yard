//! `deploy/macos/check-lane.sh` (t-1254): the Mac's isolation check. The Mac
//! tools it calls are stand-ins in a directory ahead of `PATH`; a `sudo` that
//! refuses everything makes each negative probe pass, so what these tests
//! read is which path the script probes, and that it stops when the owner's
//! home is not a directory. Fiber's hub status and the Mac's JSON extraction
//! tool are stand-ins too: the check must run as the lane user, require a live
//! reply, and skip only a refused Fiber. The live run is the owner's.

use crate::hermetic;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// A stand-in tool: `body` as a shell script.
fn tool(bin: &Path, name: &str, body: &str) {
    let path = bin.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The file the script sources, beside its copy.
fn copy_lib(dir: &Path) {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/macos/check-lib.sh");
    std::fs::copy(lib, dir.join("check-lib.sh")).unwrap();
}

/// Stand in for the lane identity switch, while leaving config parsing to Perl.
/// The lane can list its own controls but cannot access protected paths.
fn lane_perl(bin: &Path) {
    tool(
        bin,
        "perl",
        r#"case "$2" in
  *abort_drop*)
    while [ "$1" != -- ]; do shift; done
    shift 2
    case "$1:$2" in
      ls:*/tmp|ls:*/clones) exit 0 ;;
      env:FIBER_HOME=/var/lib/yard-lane/.fiber)
        case "$3" in */fiber) ;; *) exit 1 ;; esac
        echo "cmd:$*" >> "$PROBE_LOG"
        shift 2
        exec "$@" ;;
      *) exit 1 ;;
    esac ;;
  *) exec /usr/bin/perl "$@" ;;
esac"#,
    );
}

/// The script run as "root" for the owner `owner`, whose `dscl` answer is
/// `dscl_body`: its exit code and its output.
fn run(name: &str, dscl_body: &str) -> (Option<i32>, String) {
    let (code, text, _) = run_with_hub(name, dscl_body, Some(""), "exit 1");
    (code, text)
}

/// As `run`, with `ps` answering `ps_body`.
fn run_with_ps(name: &str, dscl_body: &str, ps_body: &str) -> (Option<i32>, String) {
    let (code, text, _) = run_with_probes(name, dscl_body, Some(""), "exit 1", ps_body);
    (code, text)
}

/// Run with a worker config and a status-command body. The returned trace
/// records only hub probes made with the exact user, group, home and binary.
fn run_with_hub(
    name: &str,
    dscl_body: &str,
    config: Option<&str>,
    hub_body: &str,
) -> (Option<i32>, String, String) {
    run_with_probes(name, dscl_body, config, hub_body, "exit 1")
}

fn run_with_probes(
    name: &str,
    dscl_body: &str,
    config: Option<&str>,
    hub_body: &str,
    ps_body: &str,
) -> (Option<i32>, String, String) {
    let dir = hermetic::TempDir::new("check-lane", name);
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    tool(
        &bin,
        "id",
        "case $1 in -u) echo 0 ;; -G) echo 450 ;; esac; exit 0",
    );
    tool(&bin, "dscl", dscl_body);
    lane_perl(&bin);
    tool(
        &bin,
        "fiber",
        &format!(
            r#"[ "$*" = 'hub status --json' ] || exit 2
echo hub >> "$PROBE_LOG"
{hub_body}"#
        ),
    );
    tool(
        &bin,
        "plutil",
        r#"[ "$*" = '-extract running raw -expect bool -o - -' ] || exit 2
case $(cat) in
  '{"running":true}') echo true ;;
  '{"running":false}') echo false ;;
  *) exit 1 ;;
esac"#,
    );
    tool(&bin, "ps", ps_body);
    for name in ["launchctl", "dseditgroup", "stat"] {
        tool(&bin, name, "exit 1");
    }
    let path = format!("{}:{}", bin.display(), hermetic::SYSTEM_PATH);
    let config_path = dir.path().join("worker.toml");
    if let Some(config) = config {
        std::fs::write(&config_path, config).unwrap();
    }
    let probe_log = dir.path().join("probes");
    std::fs::write(&probe_log, "").unwrap();
    let script = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/macos/check-lane.sh"),
    )
    .unwrap()
    .replace(
        "/var/lib/yard-lane/.local/bin/fiber",
        &bin.join("fiber").display().to_string(),
    );
    let script_path = dir.path().join("check-lane.sh");
    std::fs::write(&script_path, script).unwrap();
    copy_lib(script_path.parent().unwrap());
    let output = hermetic::command("sh")
        .arg(&script_path)
        .arg("owner")
        .arg("--worker-config")
        .arg(&config_path)
        .env("PROBE_LOG", &probe_log)
        .env("PATH", path)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (
        output.status.code(),
        text,
        std::fs::read_to_string(probe_log).unwrap(),
    )
}

/// A home whose path holds a space is probed whole, not cut at the space.
#[test]
fn a_home_with_a_space_is_probed_whole() {
    let dir = hermetic::TempDir::new("check-lane", "space-home");
    let home = dir.path().join("User Homes/owner");
    std::fs::create_dir_all(home.join("Library/Keychains")).unwrap();
    std::fs::write(home.join("Library/Keychains/login.keychain-db"), "").unwrap();
    let (_, text) = run(
        "space-run",
        &format!("echo 'NFSHomeDirectory: {}'", home.display()),
    );
    assert!(
        text.contains(&format!(
            "ok    yard-lane cannot list the owner's home ({})",
            home.display()
        )),
        "{text}"
    );
    assert!(
        text.contains("ok    yard-lane cannot read the owner's login Keychain file"),
        "{text}"
    );
    // No job is running in the stand-in: the check fails rather than skips.
    assert!(text.contains("FAIL  a job runs as yard-lane"), "{text}");
}

/// A failed lookup, and a home that is not there, stop the script before any
/// negative probe: a probe of a missing path "passes" and shows nothing.
#[test]
fn a_failed_lookup_or_a_missing_home_stops_before_probing() {
    for (name, body) in [
        ("lookup-fails", "exit 1".to_string()),
        (
            "home-missing",
            "echo 'NFSHomeDirectory: /nonexistent/User Homes/owner'".to_string(),
        ),
    ] {
        let (code, text) = run(name, &body);
        assert_eq!(code, Some(2), "{name}: {text}");
        assert!(text.contains("is not a directory"), "{name}: {text}");
        assert!(!text.contains("cannot list"), "{name}: {text}");
    }
}

/// A protected path that is not there is a FAIL, not a refusal: the Keychain
/// file missing from a home that exists.
#[test]
fn a_missing_keychain_is_not_an_isolation_pass() {
    let dir = hermetic::TempDir::new("check-lane", "no-keychain");
    let home = dir.path().join("owner");
    std::fs::create_dir_all(&home).unwrap();
    let (_, text) = run(
        "no-keychain-run",
        &format!("echo 'NFSHomeDirectory: {}'", home.display()),
    );
    assert!(
        text.contains("FAIL  yard-lane cannot read the owner's login Keychain file (no such path"),
        "{text}"
    );
    assert!(
        !text.contains("ok    yard-lane cannot read the owner's login Keychain"),
        "{text}"
    );
}

/// A successful status command must actually report a running hub. Neither a
/// stopped hub (exit 0), a failed command, nor a malformed answer is ready.
#[test]
fn fiber_requires_a_running_hub_answer_as_the_lane_user() {
    let script = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/macos/check-lane.sh"),
    )
    .unwrap();
    assert!(script.contains("getpwnam(\"yard-lane\")"));
    assert!(script.contains("getgrnam(\"yard-worker\")"));
    let dir = hermetic::TempDir::new("check-lane", "hub-owner");
    let dscl = format!("echo 'NFSHomeDirectory: {}'", dir.path().display());
    for (name, body, ready) in [
        ("running", "echo '{\"running\":true}'; exit 0", true),
        ("stopped", "echo '{\"running\":false}'; exit 0", false),
        ("no-socket", "exit 1", false),
        ("no-program", "exit 127", false),
        ("bad-answer", "echo not-json; exit 0", false),
        ("wrong-type", "echo '{\"running\":\"true\"}'; exit 0", false),
        ("failed-command", "echo '{\"running\":true}'; exit 1", false),
    ] {
        let (_, text, trace) = run_with_hub(name, &dscl, Some("refuse_harness = [\"muse\"]"), body);
        assert!(
            trace.starts_with("cmd:env FIBER_HOME=/var/lib/yard-lane/.fiber ")
                && trace.contains("/bin/fiber hub status --json\nhub\n"),
            "{name}: {text}; trace={trace:?}"
        );
        let verdict = if ready { "ok    " } else { "FAIL  " };
        assert!(
            text.contains(&format!("{verdict}Fiber hub answers as yard-lane")),
            "{name}: {text}"
        );
    }
}

#[test]
fn only_a_refused_fiber_skips_the_hub_probe() {
    let dir = hermetic::TempDir::new("check-lane", "refused-hub-owner");
    let dscl = format!("echo 'NFSHomeDirectory: {}'", dir.path().display());
    for config in [
        "refuse_harness = [\"fiber\", \"muse\"]\n",
        "refuse_harness = [\n # a comment\n 'fiber', # another comment\n \"muse\",\n]\n",
    ] {
        let (_, text, trace) = run_with_hub("refused", &dscl, Some(config), "exit 1");
        assert!(trace.is_empty(), "{text}");
        assert!(text.contains("skip  Fiber hub"), "{text}");
        assert!(!text.contains("FAIL  Fiber hub"), "{text}");
    }
    for config in [
        "",
        "# refuse_harness = [\"fiber\"]\n",
        "refuse_harness = [\"muse\"] # fiber\n",
        "refuse_harness = [\"not-fiber\"]\n",
        "[skills]\nfiber = \"\"\n",
    ] {
        let (_, text, trace) = run_with_hub("allowed", &dscl, Some(config), "exit 1");
        assert!(
            trace.starts_with("cmd:env FIBER_HOME=/var/lib/yard-lane/.fiber ")
                && trace.contains("/bin/fiber hub status --json\nhub\n"),
            "{config:?}: {text}; trace={trace:?}"
        );
        assert!(text.contains("FAIL  Fiber hub answers"), "{text}");
    }
}

#[test]
fn an_unreadable_worker_config_is_not_a_hub_pass() {
    let dir = hermetic::TempDir::new("check-lane", "no-config-owner");
    let dscl = format!("echo 'NFSHomeDirectory: {}'", dir.path().display());
    let (code, text, trace) = run_with_hub("no-config", &dscl, None, "exit 0");
    assert_eq!(code, Some(1), "{text}");
    assert!(trace.is_empty(), "{text}");
    assert!(
        text.contains("FAIL  Fiber hub check cannot read worker config"),
        "{text}"
    );
}

/// No job running as yard-lane is a FAIL and a non-zero exit, never a pass or
/// a skip (t-1261): with no job there is nothing to show a job is confined. A
/// job as yard-lane passes the line; a job as anyone else fails it.
#[test]
fn the_job_check_fails_unless_a_job_runs_as_yard_lane() {
    let dir = hermetic::TempDir::new("check-lane", "jobs");
    let home = dir.path().join("owner");
    std::fs::create_dir_all(&home).unwrap();
    let dscl = format!("echo 'NFSHomeDirectory: {}'", home.display());
    let daemons = "echo 'yard-lane /usr/local/bin/yard runner'; echo 'yard-worker /usr/local/bin/yard worker'";
    let none = daemons.to_string();
    let lane = format!("{daemons}; echo 'yard-lane /usr/local/bin/yard supervise --job 7'");
    let owner = format!("{daemons}; echo 'owner /usr/local/bin/yard supervise --job 7'");

    let (code, text) = run_with_ps("jobs-none", &dscl, &none);
    assert!(
        text.contains("ok    yard runner runs as yard-lane"),
        "{text}"
    );
    assert!(
        text.contains("FAIL  a job runs as yard-lane (no job is running"),
        "{text}"
    );
    assert!(!text.contains("skip  no job"), "{text}");
    assert_eq!(code, Some(1), "{text}");

    let (_, text) = run_with_ps("jobs-lane", &dscl, &lane);
    assert!(
        text.contains("ok    every running job (yard supervise) runs as yard-lane"),
        "{text}"
    );
    assert!(!text.contains("FAIL  a job runs"), "{text}");

    let (code, text) = run_with_ps("jobs-owner", &dscl, &owner);
    assert!(
        text.contains("FAIL  every running job runs as yard-lane (got: owner"),
        "{text}"
    );
    assert_eq!(code, Some(1), "{text}");
}

/// The exit status of the zero-job branch, alone: every other check passes
/// (a copy of the script with the worker's and lane's paths moved into a temp
/// dir, stand-ins that succeed where a healthy host does), so the only FAIL
/// is the missing job. With a job as yard-lane the same host exits 0.
#[test]
fn no_job_alone_makes_a_healthy_host_exit_1() {
    let dir = hermetic::TempDir::new("check-lane", "healthy");
    let root = dir.path();
    let home = root.join("owner");
    std::fs::create_dir_all(home.join("Library/Keychains")).unwrap();
    std::fs::write(home.join("Library/Keychains/login.keychain-db"), "").unwrap();
    let worker = root.join("worker");
    std::fs::create_dir_all(root.join("lane/clones")).unwrap();
    std::fs::create_dir_all(&worker).unwrap();
    std::fs::write(worker.join("worker.token"), "").unwrap();
    let script = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/macos/check-lane.sh"),
    )
    .unwrap()
    .replace("/var/lib/yard-worker", &worker.display().to_string())
    .replace(
        "/var/lib/yard-lane",
        &root.join("lane").display().to_string(),
    );
    let script_path = root.join("check-lane.sh");
    std::fs::write(&script_path, script).unwrap();
    copy_lib(script_path.parent().unwrap());
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    tool(
        &bin,
        "id",
        "case $1 in -u) echo 0 ;; -G) echo 450 ;; esac; exit 0",
    );
    tool(
        &bin,
        "dscl",
        &format!("echo 'NFSHomeDirectory: {}'", home.display()),
    );
    // The lane controls succeed; protected operations are refused.
    lane_perl(&bin);
    // Only `sudo -u yard-worker df` succeeds.
    tool(
        &bin,
        "sudo",
        "[ \"$2\" = yard-worker ] && [ \"$3\" = df ] && exit 0; exit 1",
    );
    tool(&bin, "launchctl", "exit 0");
    tool(&bin, "dseditgroup", "exit 1");
    tool(&bin, "stat", "exit 1");
    let daemons = "echo 'yard-lane /usr/local/bin/yard runner'; echo 'yard-worker /usr/local/bin/yard worker'";
    let path = format!("{}:{}", bin.display(), hermetic::SYSTEM_PATH);
    let config = root.join("worker.toml");
    std::fs::write(&config, "refuse_harness = [\"fiber\"]\n").unwrap();
    let run = |ps: String| {
        tool(&bin, "ps", &ps);
        let out = hermetic::command("sh")
            .arg(&script_path)
            .arg("owner")
            .arg("--worker-config")
            .arg(&config)
            .env("PATH", &path)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (code, text) = run(daemons.to_string());
    assert_eq!(text.matches("FAIL").count(), 1, "{text}");
    assert!(text.contains("FAIL  a job runs as yard-lane"), "{text}");
    assert_eq!(code, Some(1), "{text}");
    let (code, text) = run(format!(
        "{daemons}; echo 'yard-lane /usr/local/bin/yard supervise --job 7'"
    ));
    assert!(!text.contains("FAIL"), "{text}");
    assert_eq!(code, Some(0), "{text}");
}
