//! `scripts/test-isolated.sh` (t-905): a command run under it with the
//! recorder's address in `YARD_URL` or `YARD_CONFIG` fails when it
//! connects, and passes when it does not. A client with no address of its
//! own, no environment and an empty `HOME` errors and connects nowhere.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::Path;
use std::process::Output;

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn isolated(script: &str) -> Output {
    hermetic::command("bash")
        .arg(Path::new(CRATE).join("scripts/test-isolated.sh"))
        .args(["bash", "-c", script])
        .env("PATH", hermetic::path_with(&["python3", "lsof"]))
        .output()
        .unwrap()
}

#[test]
fn a_connection_to_the_inherited_url_is_caught_and_a_clean_run_passes() {
    let clean = isolated("exit 0");
    assert!(clean.status.success(), "{clean:?}");
    let url = isolated(
        "port=${YARD_URL##*:}; exec 3<>/dev/tcp/127.0.0.1/$port; echo hi >&3; sleep 0.2; exit 0",
    );
    assert_eq!(url.status.code(), Some(1), "{url:?}");
    let text = String::from_utf8_lossy(&url.stderr);
    assert!(text.contains("tcp connection from pid"), "{text}");
}

#[test]
fn a_connection_to_the_inherited_config_socket_is_caught() {
    let socket = isolated(
        "python3 -c 'import os,socket;s=socket.socket(socket.AF_UNIX);\
         s.connect(os.path.join(os.path.dirname(os.environ[\"YARD_CONFIG\"]),\"yardd.sock\"))'",
    );
    assert_eq!(socket.status.code(), Some(1), "{socket:?}");
    let text = String::from_utf8_lossy(&socket.stderr);
    assert!(text.contains("unix connection from pid"), "{text}");
}

#[test]
fn a_command_that_fails_keeps_its_own_status_when_nothing_connected() {
    let failed = isolated("exit 7");
    assert_eq!(failed.status.code(), Some(7), "{failed:?}");
}

#[test]
fn a_client_with_no_address_errors_and_connects_nowhere() {
    let home = hermetic::temp_path("no-address-home");
    std::fs::create_dir_all(&home).unwrap();
    let out = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("HOME", &home)
        .arg("status")
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains("name the config with --config or YARD_CONFIG"),
        "{text}"
    );
}
