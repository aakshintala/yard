//! A backup restored onto a fresh home retains the records and attachment.

use std::fs;
use std::process::Output;
use std::time::{Duration, Instant};

use super::harness::{REPO, Yard};
use super::hermetic;
use yard::store::{NewTicket, TicketKind};
use yard::types::Tier;

fn yard(home: &Yard, args: &[&str]) -> Output {
    let out = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(home.root.join("yard.toml"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "yard {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

const BUSY: &str = "a backup or push is running, so no second one was started";

/// A scheduled backup may be running when the command is sent. Retry only
/// that refusal, and fail promptly on any other error.
fn backup_now(mut run: impl FnMut() -> Result<String, String>) -> Result<String, String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match run() {
            Err(error) if error.contains(BUSY) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

#[test]
fn backup_retries_a_busy_refusal_but_not_another_failure() {
    let mut attempts = 0;
    let result = backup_now(|| {
        attempts += 1;
        if attempts == 1 {
            Err(BUSY.into())
        } else {
            Ok("backup.db.zst".into())
        }
    });
    assert_eq!(result.unwrap(), "backup.db.zst");
    assert_eq!(attempts, 2);
    assert_eq!(
        backup_now(|| Err("disk full".into())).unwrap_err(),
        "disk full"
    );
}

#[test]
fn backup_restored_to_an_empty_home_keeps_ticket_posts_and_file() {
    let started = Instant::now();
    let mut original = Yard::new("backup-original", 0, |text| text);
    let ticket = original
        .store()
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.into(),
            title: "Keep the work".into(),
            body: "The saved ticket body.".into(),
            kind: TicketKind::Task,
            internal: true,
            blocked_by: vec![],
            tier: Tier::Normal,
        })
        .unwrap()
        .id
        .to_string();
    let attachment = original.root.join("note.txt");
    fs::write(&attachment, b"The saved attachment.\n").unwrap();
    original.start();
    let post = yard(
        &original,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "The saved post.",
            "--file",
            attachment.to_str().unwrap(),
        ],
    );
    let post = String::from_utf8(post.stdout).unwrap().trim().to_string();
    let other = yard(
        &original,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--text",
            "Another saved post.",
        ],
    );
    let other = String::from_utf8(other.stdout).unwrap().trim().to_string();
    let other_before = yard(&original, &["--json", "read", "--id", &other]);
    let ticket_before = yard(&original, &["--json", "ticket", "show", &ticket]);
    let before = yard(&original, &["--json", "read", "--id", &post]);
    let json: serde_json::Value = serde_json::from_slice(&before.stdout).unwrap();
    let file = json["files"][0]["id"]
        .as_i64()
        .expect("attached file")
        .to_string();
    let backup = backup_now(|| {
        let out = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .arg("--config")
            .arg(original.root.join("yard.toml"))
            .args(["backup", "now"])
            .output()
            .unwrap();
        if out.status.success() {
            Ok(String::from_utf8(out.stdout).unwrap())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    })
    .expect("yard backup now");
    let backup = backup.lines().next().unwrap().to_string();
    original.kill();

    let mut restored = Yard::new("backup-restored", 0, |text| text);
    let copy = original.config.service.backup_dir.join(backup);
    let status = hermetic::command("zstd")
        .env("PATH", hermetic::path_with(&["zstd"]))
        .args(["-d", "-f"])
        .arg(&copy)
        .arg("-o")
        .arg(&restored.config.database)
        .status()
        .unwrap();
    assert!(status.success(), "restore database");
    let files = original.config.service.backup_dir.join("files");
    let destination = restored.config.database.parent().unwrap().join("files");
    fs::create_dir_all(&destination).unwrap();
    for entry in fs::read_dir(files).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), destination.join(entry.file_name())).unwrap();
    }
    restored.start();
    let shown = yard(&restored, &["ticket", "show", &ticket]);
    let shown = String::from_utf8(shown.stdout).unwrap();
    assert!(
        shown.contains("Keep the work") && shown.contains("The saved ticket body."),
        "{shown}"
    );
    let ticket_after = yard(&restored, &["--json", "ticket", "show", &ticket]);
    let mut ticket_before: serde_json::Value =
        serde_json::from_slice(&ticket_before.stdout).unwrap();
    let mut ticket_after: serde_json::Value = serde_json::from_slice(&ticket_after.stdout).unwrap();
    // This is the last dispatcher's in-memory result, not saved ticket data;
    // either daemon may not have completed its first tick yet.
    ticket_before.as_object_mut().unwrap().remove("unplaced");
    ticket_after.as_object_mut().unwrap().remove("unplaced");
    assert_eq!(ticket_after, ticket_before);
    let other_after = yard(&restored, &["--json", "read", "--id", &other]);
    let other_before: serde_json::Value = serde_json::from_slice(&other_before.stdout).unwrap();
    let other_after: serde_json::Value = serde_json::from_slice(&other_after.stdout).unwrap();
    assert_eq!(other_after, other_before);
    let after = yard(&restored, &["--json", "read", "--id", &post]);
    let after: serde_json::Value = serde_json::from_slice(&after.stdout).unwrap();
    assert_eq!(after, json);
    let output = restored.root.join("retrieved.txt");
    yard(
        &restored,
        &["file", "get", &file, "--out", output.to_str().unwrap()],
    );
    assert_eq!(fs::read(output).unwrap(), b"The saved attachment.\n");
    eprintln!("backup and restore took {:?}", started.elapsed());
}
