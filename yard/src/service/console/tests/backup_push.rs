//! `GET /api/system`'s nightly push: `backup.nightly_at`, `nightly_ok` and
//! the trouble a failed or stale push is (contracts.md, the store,
//! "Off-host push").

use super::*;
use crate::store::BackupPushed;

const HOUR: i64 = 60 * 60 * 1000;

fn pushed(world: &World, destination: &str, ok: bool, at: i64) {
    let row = BackupPushed {
        destination: destination.to_string(),
        file: format!("yard-{at}.db.zst"),
        ok,
        error: (!ok).then(|| "refused".to_string()),
        at: Timestamp(at),
        hourly: false,
    };
    world.store.record_backup_pushed(&row).unwrap();
}

fn system(world: &World) -> Value {
    serde_json::from_str(body(&owner_get(world, "/api/system"))).unwrap()
}

fn pushes(value: &Value) -> Vec<(String, Value, Value)> {
    value["trouble"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|line| line["kind"].as_str().unwrap().starts_with("backup_push"))
        .map(|line| {
            let kind = line["kind"].as_str().unwrap().to_string();
            (kind, line["count"].clone(), line["since"].clone())
        })
        .collect()
}

#[test]
fn api_system_reads_the_nightly_push_and_its_trouble_from_the_events() {
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[service]\n",
        "\n[service]\nbackup_push = [\"rclone:offsite:yard\", \"vault:yard\"]\n",
        1,
    );
    let world = world_from("backup-push", Duration::from_secs(5), None, None, &text);
    let start = world.clock.now().0;
    let value = system(&world);
    // Both keys are present and null, not left out.
    let backup = value["backup"].as_object().unwrap();
    assert_eq!(backup.get("nightly_at"), Some(&Value::Null));
    assert_eq!(backup.get("nightly_ok"), Some(&Value::Null));
    assert!(pushes(&value).is_empty());

    // Both worked; one destination is not configured and is not read.
    pushed(&world, "rclone:offsite:yard", true, start);
    pushed(&world, "vault:yard", true, start + 1);
    pushed(&world, "elsewhere:yard", false, start + 2);
    let value = system(&world);
    assert_eq!(value["backup"]["nightly_at"], start);
    assert_eq!(value["backup"]["nightly_ok"], true);
    assert!(pushes(&value).is_empty());

    // A day on, one fails: trouble at once, from that failure.
    let next = start + 24 * HOUR;
    world.clock.advance(Duration::from_secs(24 * 3_600));
    pushed(&world, "rclone:offsite:yard", true, next);
    pushed(&world, "vault:yard", false, next);
    let value = system(&world);
    assert_eq!(value["backup"]["nightly_at"], start + 1);
    assert_eq!(value["backup"]["nightly_ok"], false);
    assert_eq!(
        pushes(&value),
        [("backup_push".to_string(), json!(1), json!(next))]
    );

    // Still failing 26 hours on, nothing worked anywhere in 25 hours.
    world.clock.advance(Duration::from_secs(26 * 3_600));
    pushed(&world, "vault:yard", false, next + 26 * HOUR);
    assert_eq!(
        pushes(&system(&world)),
        [
            ("backup_push".to_string(), json!(1), json!(next)),
            ("backup_push_stale".to_string(), json!(1), json!(next)),
        ]
    );

    // A push there works: neither is trouble.
    pushed(&world, "vault:yard", true, next + 27 * HOUR);
    let value = system(&world);
    assert!(pushes(&value).is_empty());
    assert_eq!(value["backup"]["nightly_ok"], true);
}

#[test]
fn api_system_reads_the_newest_hourly_copy_of_any_ending_as_the_last_backup() {
    let world = world("backup-endings", Duration::from_secs(5));
    let backups = world.dir.join("backups");
    std::fs::create_dir_all(&backups).unwrap();
    // Each newest in turn, beside the `.partial` of a newer one.
    for (name, at) in [
        ("yard-500.db", 500),
        ("yard-900.db.gz", 900),
        ("yard-950.db.gz.partial", 900),
        ("yard-960.db.zst", 960),
        ("yard-970.db.zst.partial", 960),
        ("yard-980.db.gz", 980),
    ] {
        std::fs::write(backups.join(name), "").unwrap();
        assert_eq!(system(&world)["backup"]["last_at"], at, "after {name}");
    }
}

/// The nightly push is read from `backup_pushed` events, so a yardd that
/// starts again with nothing in memory still gives it.
#[test]
fn api_system_keeps_the_nightly_push_across_a_restart() {
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[service]\n",
        "\n[service]\nbackup_push = [\"vault:yard\"]\n",
        1,
    );
    let world = world_from(
        "backup-push-restart",
        Duration::from_secs(5),
        None,
        None,
        &text,
    );
    let start = world.clock.now().0;
    pushed(&world, "vault:yard", true, start);
    pushed(&world, "vault:yard", false, start + HOUR);
    // The restart: the original service's store connection and shared state
    // are dropped (only the temp dir, which holds the database file, stays);
    // a new console then opens the same file and holds nothing of the push.
    let World {
        dir,
        config,
        store,
        shared,
        lanes,
        clock,
        live,
        ..
    } = world;
    drop((store, shared, live));
    let console = Console {
        config: config.into(),
        clock,
        shared: Arc::new(crate::service::Shared::new(1)),
        lanes,
        timeout: Duration::from_secs(5),
    };
    let value = console.system().unwrap();
    assert_eq!(value["backup"]["nightly_at"], start);
    assert_eq!(value["backup"]["nightly_ok"], false);
    drop(dir);
}
