//! One GitHub App with a repo while review trust is off (t-3236): the real
//! `yardd` refuses to start and says how to turn trust on.

use crate::hermetic;

use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

#[test]
fn yardd_does_not_start_on_one_app_with_a_repo_while_review_trust_is_off() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-one-app-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["clones", "worktrees", "jobs", "tmp", "backups"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let reviewer = "[github.reviewer]\napp_id = 2\nkey_path = \"keys/reviewer.pem\"\n";
    let example = include_str!("../yard.example.toml");
    assert!(example.contains(reviewer));
    let text = example
        .replace(reviewer, "")
        .replace("worker_token = \"keys/lane-host.token\"\n", "")
        .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
        .replace(
            "briefs = \"briefs\"",
            &format!("briefs = {:?}", briefs.display().to_string()),
        );
    std::fs::write(dir.join("yard.toml"), text).unwrap();
    let mut yardd = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A `yardd` that starts never exits by itself.
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = yardd.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = yardd.kill();
            let _ = yardd.wait();
            panic!("yardd started");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut stderr = String::new();
    let mut pipe = yardd.stderr.take().unwrap();
    pipe.read_to_string(&mut stderr).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!status.success(), "{stderr}");
    assert!(stderr.contains("[github] has one App"), "{stderr}");
    assert!(stderr.contains("yard review trust-on"), "{stderr}");
}
