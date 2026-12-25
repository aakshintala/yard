//! The starter files `deploy/INSTALL.md` installs, given to the real `yard`
//! binary as the guide gives them.

use super::*;

use std::process::Stdio;

#[test]
fn role_add_accepts_the_shipped_starter_files() {
    let starter = Path::new(env!("CARGO_MANIFEST_DIR")).join("deploy/starter");
    let roles = format!(
        "\n[roles]\nstandup_chair = \"surveyor\"\nauthority = {:?}\nauto_mode_rules = {:?}\n",
        starter.join("authority.md"),
        starter.join("auto-mode.json")
    );
    // `yardd` reads every brief when it reloads.
    let briefs = format!(
        "\nbriefs = {:?}\n",
        Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs")
    );
    let world = World::with("starter-role", |text| {
        text.replace("\nbriefs = \"briefs\"\n", &briefs) + &roles
    });
    let listener = yard::service::bind(&world.config().service.socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let yard = |args: &[&str], stdin: Stdio| {
        let output = hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .arg("--config")
            .arg(&world.config_path)
            .args(args)
            .stdin(stdin)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };

    let charter = std::fs::File::open(starter.join("charter.md")).unwrap();
    yard(
        &[
            "role",
            "add",
            "coordinator",
            "--charter",
            "-",
            "--model",
            "model-a",
            "--max-tokens-per-day",
            "2000000",
        ],
        charter.into(),
    );
    // A repo can then name the role.
    let text = std::fs::read_to_string(&world.config_path).unwrap();
    let switched = text.replace("\nrole = \"flywheel\"\n", "\nrole = \"coordinator\"\n");
    assert_ne!(switched, text);
    std::fs::write(&world.config_path, switched).unwrap();
    yard(&["config", "reload"], Stdio::null());

    // The starter auto-mode rules allow nothing extra.
    let rules = std::fs::read_to_string(starter.join("auto-mode.json")).unwrap();
    let rules: serde_json::Value = serde_json::from_str(&rules).unwrap();
    assert_eq!(rules, json!({"autoMode": {}}));
}
