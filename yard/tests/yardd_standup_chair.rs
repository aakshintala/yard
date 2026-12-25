//! A `standup_chair` that names no configured role (t-1066): the real
//! `yardd` refuses to start and names the key, as `yard role add` does.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::PathBuf;
use std::process::Stdio;

#[test]
fn yardd_refuses_a_standup_chair_that_names_no_role_and_names_the_key() {
    let dir = PathBuf::from("/tmp").join(format!("yardd-chair-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = include_str!("../yard.example.toml").replacen(
        "\nstandup_chair = \"surveyor\"\n",
        "\nstandup_chair = \"nobody\"\n",
        1,
    ) + "\n[roles.design]\nmax_parallel = 1\n";
    assert!(text.contains("\"nobody\""));
    std::fs::write(dir.join("yard.toml"), &text).unwrap();
    let out = hermetic::command(env!("CARGO_BIN_EXE_yardd"))
        .arg("--config")
        .arg(dir.join("yard.toml"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!out.status.success(), "yardd started: {out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("standup_chair"), "{stderr}");
    assert!(stderr.contains("not a configured role"), "{stderr}");
}
