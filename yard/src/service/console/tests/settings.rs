//! Settings on the console (console-api.md, Amendment 13, ticket 47): the
//! read, the owner's `yard set` and its hold over a role's, and renaming
//! and removing a passkey.

use super::files::{call, upload, write};
use super::passkey::{Authenticator, code, enrol, enrolled_in, json_body};
use super::*;
use crate::store::OWNER;

/// A console whose file has a `[console]` table, so the file settings may
/// be set, and a client token file, which the read must not show; with a
/// passkey enrolled and signed in.
fn settings_world(name: &str) -> (World, Authenticator) {
    let text = crate::config::testing::full("yard.db").replace(
        "# token_file = \"surveyor.token\"",
        "token_file = \"keys/owner.token\"",
    ) + "\n[console]\nlisten = \"127.0.0.1:7878\"\n";
    enrolled_in(world_from(
        name,
        Duration::from_secs(5),
        None,
        Some(false),
        &text,
    ))
}

fn read(world: &World, session: &str) -> (String, Value) {
    let (head, body) = call(world, Some(session), "GET", "/api/settings", "", &[]);
    assert_eq!(status(&head), "200", "{head}");
    (
        String::from_utf8(body.clone()).unwrap(),
        serde_json::from_slice(&body).unwrap(),
    )
}

fn row<'a>(value: &'a Value, key: &str) -> &'a Value {
    value["operating"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == key)
        .unwrap_or_else(|| panic!("no {key} in {value}"))
}

#[test]
fn the_read_gives_every_operating_setting_and_the_kept_ones_the_rows_name_and_no_secret() {
    let (world, phone) = settings_world("settings-read");
    let (text, value) = read(&world, &phone.session);
    // Every key `yard settings` lists, with each field.
    let listed: Vec<String> = crate::settings::view(&world.config, &world.store)
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap().to_string())
        .collect();
    let operating = value["operating"].as_array().unwrap();
    let keys: Vec<&str> = operating
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, listed);
    for key in [
        "models.fix",
        "jobs.job_timeout_secs",
        "alerts.host",
        "console.file_max_bytes",
        "console.files_max_total_bytes",
        "console.file_kinds",
    ] {
        assert!(keys.contains(&key), "{key}: {keys:?}");
    }
    for row in operating {
        for field in [
            "key", "value", "default", "bound", "input", "set_by", "why", "at", "ignored",
        ] {
            assert!(row.get(field).is_some(), "{field} missing from {row}");
        }
    }
    let timeout = row(&value, "jobs.job_timeout_secs");
    assert_eq!(timeout["value"], world.config.jobs.job_timeout_secs);
    assert_eq!(timeout["default"], timeout["value"]);
    assert_eq!(timeout["bound"], "60 to 86400");
    assert_eq!(timeout["set_by"], Value::Null);
    assert_eq!(
        timeout["input"],
        json!({"kind": "int", "min": 60, "max": 86400, "unit": "seconds"})
    );
    assert_eq!(row(&value, "alerts.host")["input"]["kind"], "role");
    assert_eq!(row(&value, "models.fix")["input"]["kind"], "models");
    assert_eq!(row(&value, "console.file_kinds")["input"]["kind"], "kinds");
    let kinds = row(&value, "console.file_kinds");
    assert_eq!(kinds["value"].as_array().unwrap().len(), 11);
    // A step whose tiers differ is also listed tier by tier, each a list.
    assert_eq!(
        row(&value, "models.fix.deep")["value"],
        json!(["model-a-large"])
    );
    // Kept: exactly the script hosts, the push services and where backups
    // go, by host and directory.
    let kept: Vec<&str> = value["kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["key"].as_str().unwrap())
        .collect();
    assert_eq!(
        kept,
        [
            "console.file_script_hosts",
            "console.push_hosts",
            "service.backup_dir"
        ]
    );
    assert_eq!(value["kept"][0]["value"][0], "cdnjs.cloudflare.com");
    assert_eq!(value["kept"][1]["value"][0], "web.push.apple.com");
    let backup = &value["kept"][2]["value"];
    assert_eq!(backup["host"], "lane-host");
    assert_eq!(
        backup["directory"],
        world.config.service.backup_dir.display().to_string()
    );
    assert_eq!(value["files"]["used_bytes"], 0);
    // No key, no token, and no path to either.
    let github = world.config.github.as_ref().unwrap();
    let mut secrets: Vec<String> = [&github.agents, &github.reviewer]
        .into_iter()
        .filter_map(|app| app.key_path.as_ref())
        .map(|path| path.display().to_string())
        .collect();
    assert!(!secrets.is_empty(), "the example names key files");
    let token = world.config.client.token_file.as_ref().unwrap();
    secrets.push(token.display().to_string());
    secrets.extend(["keys/".into(), ".pem".into(), "owner.token".into()]);
    for secret in &secrets {
        assert!(!text.contains(secret.as_str()), "{secret} is in {text}");
    }
}

#[test]
fn the_owner_sets_and_clears_as_yard_set_does_and_a_role_cannot_change_the_value_until_cleared() {
    let (world, phone) = settings_world("settings-set");
    let s = &phone.session;
    let set = |body: Value| write(&world, s, "/api/settings", &body);
    let (code, reply) = set(json!({
        "key": "jobs.job_timeout_secs", "value": 7200, "why": "long builds this week",
    }));
    assert_eq!(code, "200", "{reply}");
    assert_eq!(reply["event"]["by"], OWNER);
    assert_eq!(reply["event"]["to"], "7200");
    let in_force = crate::settings::in_force(&world.config, &world.store).unwrap();
    assert_eq!(in_force.jobs.job_timeout_secs, 7200);
    let (_, value) = read(&world, s);
    let timeout = row(&value, "jobs.job_timeout_secs");
    assert_eq!(timeout["value"], 7200);
    assert_eq!(timeout["default"], world.config.jobs.job_timeout_secs);
    assert_eq!(timeout["set_by"], OWNER);
    assert_eq!(timeout["why"], "long builds this week");
    assert_eq!(timeout["at"], world.store.now().0);
    // A role's `yard set` is refused, naming the owner and when.
    let refused =
        |result: Result<crate::store::SettingEvent, crate::store::StoreError>| match result {
            Err(crate::store::StoreError::SettingRefused(why)) => why,
            other => panic!("not refused: {other:?}"),
        };
    let why = refused(crate::settings::set(
        &world.config,
        &world.store,
        "jobs.job_timeout_secs",
        Some("600"),
        "flywheel",
        "too long",
    ));
    assert!(why.contains("set by owner at "), "{why}");
    let why = refused(crate::settings::set(
        &world.config,
        &world.store,
        "jobs.job_timeout_secs",
        None,
        "flywheel",
        "too long",
    ));
    assert!(why.contains("set by owner at "), "{why}");
    // A blank why, and a value out of bound, with `yard set`'s words.
    let (code, reply) = set(json!({"key": "jobs.job_timeout_secs", "value": 600, "why": "  "}));
    assert_eq!(code, "400");
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("--why is required"),
        "{reply}"
    );
    let (code, reply) = set(json!({"key": "jobs.job_timeout_secs", "value": 30, "why": "w"}));
    assert_eq!(code, "400");
    let words = refused(crate::settings::set(
        &world.config,
        &world.store,
        "jobs.job_timeout_secs",
        Some("30"),
        OWNER,
        "w",
    ));
    assert_eq!(reply["error"], words);
    assert!(words.contains("from 60 to 86400"), "{words}");
    let (code, reply) = set(json!({"key": "jobs.path", "value": "x", "why": "w"}));
    assert_eq!(code, "400");
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("not an operating setting")
    );
    // A body with neither or both of value and clear.
    let (code, _) = set(json!({"key": "jobs.job_timeout_secs", "why": "w"}));
    assert_eq!(code, "400");
    let (code, _) =
        set(json!({"key": "jobs.job_timeout_secs", "value": 600, "clear": true, "why": "w"}));
    assert_eq!(code, "400");
    // Nothing above was written.
    assert_eq!(
        crate::settings::in_force(&world.config, &world.store)
            .unwrap()
            .jobs
            .job_timeout_secs,
        7200
    );
    // Cleared, the file's value is back and a role may set it again.
    let (code, reply) = set(json!({"key": "jobs.job_timeout_secs", "clear": true, "why": "done"}));
    assert_eq!(code, "200", "{reply}");
    assert_eq!(reply["event"]["to"], Value::Null);
    assert_eq!(
        row(&read(&world, s).1, "jobs.job_timeout_secs")["set_by"],
        Value::Null
    );
    crate::settings::set(
        &world.config,
        &world.store,
        "jobs.job_timeout_secs",
        Some("600"),
        "flywheel",
        "short",
    )
    .unwrap();
    // The owner may change a value a role set.
    let (code, _) = set(json!({"key": "jobs.job_timeout_secs", "value": 900, "why": "mine"}));
    assert_eq!(code, "200");
    // No session, no write.
    let (head, _) = call(
        &world,
        None,
        "POST",
        "/api/settings",
        "Content-Type: application/json\r\n",
        br#"{"key":"jobs.job_timeout_secs","clear":true,"why":"w"}"#,
    );
    assert_eq!(status(&head), "401");
}

#[test]
fn the_file_settings_are_set_within_their_bounds_and_the_upload_check_takes_them() {
    let (world, phone) = settings_world("settings-files");
    let s = &phone.session;
    let set = |key: &str, value: Value| {
        write(
            &world,
            s,
            "/api/settings",
            &json!({"key": key, "value": value, "why": "w"}),
        )
    };
    for (key, value) in [
        ("console.file_max_bytes", json!(1023)),
        ("console.file_max_bytes", json!(100 * 1024 * 1024 + 1)),
        (
            "console.files_max_total_bytes",
            json!(10_i64 * 1024 * 1024 * 1024 + 1),
        ),
        // Below the largest file in force, 10 MB.
        ("console.files_max_total_bytes", json!(9_000_000)),
        ("console.file_kinds", json!([])),
        ("console.file_kinds", json!(["png", "exe"])),
        ("console.file_kinds", json!(["png", "png"])),
    ] {
        let (code, reply) = set(key, value.clone());
        assert_eq!(code, "400", "{key} = {value}: {reply}");
    }
    let (_, reply) = set("console.files_max_total_bytes", json!(9_000_000));
    assert!(
        reply["error"]
            .as_str()
            .unwrap()
            .contains("below console.file_max_bytes"),
        "{reply}"
    );
    assert!(world.store.settings().unwrap().is_empty());
    for (key, value) in [
        ("console.file_max_bytes", json!(1024)),
        ("console.files_max_total_bytes", json!(1024)),
        ("console.file_kinds", json!(["text", "png"])),
    ] {
        let (code, reply) = set(key, value.clone());
        assert_eq!(code, "200", "{key} = {value}: {reply}");
    }
    // The upload check reads the values in force.
    let (code, reply) = upload(&world, s, "big.txt", &[b'a'; 2048]);
    assert_eq!(code, "413", "{reply}");
    let (code, reply) = upload(&world, s, "page.html", b"<p>hi</p>");
    assert_eq!(code, "400", "{reply}");
    assert_eq!(reply["error"], "kind");
    let (code, reply) = upload(&world, s, "note.txt", b"hello");
    assert_eq!(code, "200", "{reply}");
    let (_, value) = read(&world, s);
    assert_eq!(
        row(&value, "console.file_kinds")["value"],
        json!(["text", "png"])
    );
    assert_eq!(value["files"]["used_bytes"], 5);
}

#[test]
fn a_passkey_is_renamed_and_removed_and_the_last_one_is_not_removed() {
    let (world, phone) = settings_world("settings-passkeys");
    let s = &phone.session;
    let ids = |world: &World| -> Vec<(i64, String)> {
        world
            .store
            .owner_credentials()
            .unwrap()
            .into_iter()
            .map(|c| (c.id, c.label))
            .collect()
    };
    let phone_id = ids(&world)[0].0;
    // The last one cannot be removed.
    let (got, reply) = write(
        &world,
        s,
        &format!("/api/passkeys/{phone_id}"),
        &json!({"remove": true}),
    );
    assert_eq!(got, "409", "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("only passkey"));
    code(&world, "fghij-67890", "key");
    let answer = enrol(world.addr, &Authenticator::new(9), "fghij-67890");
    assert_eq!(status(&answer), "200", "{answer}");
    let key_id = ids(&world)[1].0;
    let (got, reply) = write(
        &world,
        s,
        &format!("/api/passkeys/{key_id}"),
        &json!({"label": " desk key "}),
    );
    assert_eq!(got, "200", "{reply}");
    assert_eq!(ids(&world)[1].1, "desk key");
    for body in [
        json!({"label": "  "}),
        json!({}),
        json!({"label": "x", "remove": true}),
    ] {
        let (got, _) = write(&world, s, &format!("/api/passkeys/{key_id}"), &body);
        assert_eq!(got, "400", "{body}");
    }
    let (got, _) = write(&world, s, "/api/passkeys/999", &json!({"label": "x"}));
    assert_eq!(got, "404");
    let (got, reply) = write(
        &world,
        s,
        &format!("/api/passkeys/{key_id}"),
        &json!({"remove": true}),
    );
    assert_eq!(got, "200", "{reply}");
    assert_eq!(ids(&world), [(phone_id, "phone".to_string())]);
    // Gone from System too, and the phone, now the last, stays.
    let passkeys = json_body(&owner_get(&world, "/api/system"))["passkeys"].clone();
    assert_eq!(passkeys.as_array().unwrap().len(), 1);
    let (got, _) = write(
        &world,
        s,
        &format!("/api/passkeys/{phone_id}"),
        &json!({"remove": true}),
    );
    assert_eq!(got, "409");
}

#[test]
fn with_no_console_table_the_read_gives_the_file_settings_defaults() {
    let world = world("settings-no-console", Duration::from_secs(5));
    assert!(world.config.console.is_none());
    let value = super::super::settings::read(&world.config, &world.store).unwrap();
    // The upload check's own defaults, so the two cannot drift.
    let limits = crate::store::FileLimits::default();
    let total = row(&value, "console.files_max_total_bytes");
    assert_eq!(total["value"], limits.max_total);
    assert_eq!(total["default"], limits.max_total);
    assert_eq!(total["set_by"], Value::Null);
    assert!(total["bound"].as_str().unwrap().contains(" to "), "{total}");
    assert_eq!(
        row(&value, "console.file_max_bytes")["value"],
        limits.max_bytes
    );
    let kinds: Vec<&str> = crate::store::FileKind::ALL
        .iter()
        .map(|k| k.word())
        .collect();
    assert_eq!(row(&value, "console.file_kinds")["value"], json!(kinds));
    assert_eq!(row(&value, "console.file_kinds")["default"], json!(kinds));
    // The kept script hosts are their default too.
    assert_eq!(value["kept"][0]["key"], "console.file_script_hosts");
    assert_eq!(value["kept"][0]["value"], json!(["cdnjs.cloudflare.com"]));
}
