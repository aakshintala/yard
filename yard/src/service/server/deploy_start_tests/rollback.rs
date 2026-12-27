//! `yard deploy rollback` through the server: what it refuses, and the record
//! it makes.

use super::*;

/// [`world`] after a kept deploy that put in [`RUNNING`] over [`OLDER`].
fn deployed(name: &str) -> World {
    let mut world = kept(name);
    world.connect("lane-b");
    world
}

/// [`deployed`] with `lane-b` not connected.
fn kept(name: &str) -> World {
    let world = unconnected(name);
    world.before(Some(OLDER));
    let deploy = world.store.begin_deploy(RUNNING, &[]).unwrap().unwrap();
    world.clock.advance(Duration::from_secs(60));
    // Kept, as a deploy is once every host is back.
    let conn = rusqlite::Connection::open(world.dir.path().join("yard.db")).unwrap();
    conn.execute("UPDATE deploys SET step = 'workers'", [])
        .unwrap();
    assert!(world.store.confirm_deploy(deploy.id).unwrap());
    assert!(world.store.end_deploy(deploy.id, "done").unwrap());
    world
}

impl World {
    /// Have the helper on yardd's host keep `commit` as the build before.
    fn before(&self, commit: Option<&str>) {
        let state = serde_json::json!({"installed": RUNNING, "previous": commit, "slot": 0});
        std::fs::write(self.dir.path().join("state.json"), state.to_string()).unwrap();
    }

    /// `rollback` with `args` is refused in words that hold each of `said`,
    /// and nothing new is recorded.
    fn stays(&self, args: &[&str], said: &[&str]) {
        let args = [&["rollback"], args].concat();
        let error = self.deploy(&args).unwrap_err();
        for said in said {
            assert!(error.contains(said), "{args:?}: {said}: {error}");
        }
        assert!(self.store.deploy().unwrap().is_none(), "{args:?}");
    }

    /// A copy made at `stamp` of a store that has `migrations`, named as
    /// yardd names it.
    fn copy(&self, stamp: &str, migrations: &[&str]) -> String {
        let dir = self.server.config.get().service.backup_dir.clone();
        std::fs::create_dir_all(&dir).unwrap();
        let last = migrations.iter().max().unwrap();
        let name = format!("yard-before-{last}-{stamp}.db");
        let partial = dir.join(format!("{name}.partial"));
        let conn = rusqlite::Connection::open(&partial).unwrap();
        conn.execute_batch("CREATE TABLE migrations (name TEXT PRIMARY KEY)")
            .unwrap();
        for migration in migrations {
            conn.execute("INSERT INTO migrations VALUES (?1)", [migration])
                .unwrap();
        }
        drop(conn);
        let packed = crate::store::compress_copy(&partial).unwrap();
        packed.file_name().unwrap().to_string_lossy().into_owned()
    }

    /// A migration ran in this store since the deploy: it began with one less.
    fn migrate(&self) {
        let conn = rusqlite::Connection::open(self.dir.path().join("yard.db")).unwrap();
        conn.execute("UPDATE deploys SET schema_before = '0/1/0000_baseline'", [])
            .unwrap();
    }
}

#[test]
fn rollback_records_a_rollback_to_the_build_before() {
    let world = deployed("rollback");
    let started = world.deploy(&["rollback"]).unwrap();
    assert_eq!(started.value["sha"], OLDER);
    assert_eq!(started.value["rollback"], true);
    let deploy = world.store.deploy().unwrap().unwrap();
    assert_eq!(started.value["deploy"], deploy.name());
    assert_eq!((deploy.commit.as_str(), deploy.rollback), (OLDER, true));
    assert_eq!(deploy.step, DeployStep::Fetch);
    let compared = world.repo.compared.lock().unwrap().clone();
    assert_eq!(compared[1..3], [&RUNNING[..12], OLDER]);

    let status = world.deploy(&["status"]).unwrap();
    assert_eq!(status.value["rollback"], true);
    assert!(status.text.contains("a rollback to"), "{}", status.text);
    let error = world.deploy(&["start"]).unwrap_err();
    assert!(error.contains("already runs, as a rollback to"), "{error}");
}

/// The units are compared in yard's own repo, on GitHub.
#[test]
fn rollback_says_github_is_not_connected() {
    let mut world = deployed("rollback-no-github");
    world.disconnect();
    world.stays(&[], &["deploy rollback: GitHub is not connected"]);
    assert!(world.repo.compared.lock().unwrap().is_empty());
}

#[test]
fn rollback_runs_with_two_repos_and_yards_own_named() {
    let mut world = deployed("rollback-own-repo");
    world.serve_two(Some("example/gears"));
    world.deploy(&["rollback"]).unwrap();
    assert!(world.store.deploy().unwrap().unwrap().rollback);
    assert_eq!(world.repo.compared.lock().unwrap()[0], "example/gears");
}

/// A build from before `[service] own_repo` refuses the key, so going back to
/// it means taking the key out first.
#[test]
fn rollback_runs_with_two_repos_and_no_key_once_the_hand_step_is_done() {
    let mut world = deployed("rollback-no-key");
    world.serve_two(None);
    world.stays(
        &[],
        &["[service] own_repo", "INSTALL.md", "--units-by-hand"],
    );
    world.deploy(&["rollback", "--units-by-hand"]).unwrap();
    assert!(world.store.deploy().unwrap().unwrap().rollback);
    assert!(world.repo.compared.lock().unwrap().is_empty());
}

#[test]
fn rollback_refuses_after_a_migration_and_names_the_stores_copy_and_its_age() {
    let world = deployed("rollback-migration");
    world.migrate();
    world.stays(&[], &["a migration ran since", "is not in", "INSTALL.md"]);

    // Copies from before the deploy, of it, and from after it was kept.
    // The deploy started at 2027-01-15T08:00:00Z and took a minute.
    world.copy("20270115T075900Z", &["0000_baseline"]);
    let of = world.copy("20270115T080030Z", &["0000_baseline"]);
    world.copy("20270115T090000Z", &["0000_baseline"]);
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    world.stays(&[], &[&of, "made 3 hours ago", "INSTALL.md"]);
    // The hand step for units does not stand in for the store.
    world.stays(&["--units-by-hand"], &["a migration ran since"]);
}

#[test]
fn rollback_names_the_copy_of_a_migration_that_ran_after_the_deploy_was_kept() {
    let world = deployed("rollback-migration-later");
    world.migrate();
    let dir = world.server.config.get().service.backup_dir.clone();
    let write = |stamp: &str, migrations: &[&str]| world.copy(stamp, migrations);
    // From before the deploy, which started at 2027-01-15T08:00:00Z, and two
    // that hold a migration made since. The second of them ran out of order,
    // so its copy is named like one without it.
    let baseline = "0000_baseline";
    write("20270115T075900Z", &[baseline]);
    write(
        "20270115T100000Z",
        &[baseline, "202612230100_deploy_rollback"],
    );
    let late = write("20270115T093000Z", &[baseline, "0000_a_late_one"]);
    assert!(late.starts_with("yard-before-0000_baseline-"));
    std::fs::write(
        dir.join("yard-before-0000_baseline-20270115T091500Z.db.gz"),
        "cut short",
    )
    .unwrap();
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    world.stays(&[], &["is not in `[service] backup_dir`"]);

    // The newest of the unmigrated copies holds the most records.
    // One as a build before zstd left it: its schema is read all the same.
    let old = write("20270115T083000Z", &[baseline]);
    let unpacked = dir.join("old.db.partial");
    crate::store::unpack_copy(&dir.join(&old), &unpacked).unwrap();
    let old_gz = crate::store::gzip_copy(&unpacked).unwrap();
    std::fs::rename(old_gz, dir.join(old.replace(".zst", ".gz"))).unwrap();
    std::fs::remove_file(dir.join(&old)).unwrap();
    world.stays(&[], &[&old.replace(".zst", ".gz"), "INSTALL.md"]);
    let newest = write("20270115T090000Z", &[baseline]);
    world.stays(&[], &[&newest, "made 2 hours ago", "INSTALL.md"]);
    // Each copy unpacked to read its schema is gone again.
    let files = std::fs::read_dir(&dir).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    assert!(
        names
            .into_iter()
            .all(|name| name.ends_with(".db.zst") || name.ends_with(".db.gz"))
    );
}

/// Retention keeps the newest three copies, so after retries only copies made
/// once a migration had committed may be left from the deploy.
#[test]
fn rollback_names_no_migrated_copy_made_during_the_deploy() {
    let world = deployed("rollback-pruned");
    world.migrate();
    let migrated = ["0000_baseline", "202612230100_deploy_rollback"];
    for stamp in ["20270115T080020Z", "20270115T080030Z", "20270115T080040Z"] {
        world.copy(stamp, &migrated);
    }
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    world.stays(&[], &["is not in `[service] backup_dir`"]);
}

/// A host's helper may keep an older build than yardd's, so its fallback
/// fetches, with no `[service] own_repo` to say from where.
#[test]
fn a_rollback_with_no_key_keeps_the_own_repo_of_the_deploy_before() {
    let mut world = unconnected("rollback-kept-repo");
    world.before(Some(OLDER));
    let deploy = world
        .store
        .begin_deploy_without(RUNNING, &[], &[], Some("example/gears"))
        .unwrap()
        .unwrap();
    let conn = rusqlite::Connection::open(world.dir.path().join("yard.db")).unwrap();
    conn.execute("UPDATE deploys SET step = 'workers'", [])
        .unwrap();
    assert!(world.store.confirm_deploy(deploy.id).unwrap());
    assert!(world.store.end_deploy(deploy.id, "done").unwrap());
    world.connect("lane-b");
    world.serve_two(None);
    world.deploy(&["rollback", "--units-by-hand"]).unwrap();
    let rollback = world.store.deploy().unwrap().unwrap();
    assert_eq!(rollback.own_repo.as_deref(), Some("example/gears"));
}

#[test]
fn rollback_refuses_changed_units_unless_the_hand_step_is_done() {
    let world = deployed("rollback-units");
    let unit = "yard/deploy/systemd/yardd.service";
    *world.repo.differ.lock().unwrap() = vec![unit.to_string()];
    world.stays(&[], &["deploy rollback:", unit, "--units-by-hand"]);
    world.deploy(&["rollback", "--units-by-hand"]).unwrap();
    assert!(world.store.deploy().unwrap().unwrap().rollback);
}

#[test]
fn rollback_refuses_a_host_it_cannot_leave_out_or_reach() {
    let world = kept("rollback-hosts");
    let own = world.server.config.get().service.host.clone();
    world.stays(&["--without", &own], &["yardd's own host"]);
    let said = ["lane-b is not connected", "--without lane-b"];
    world.stays(&[], &said);
    world.deploy(&["rollback", "--without", "lane-b"]).unwrap();
    assert_eq!(world.store.deploy().unwrap().unwrap().without, ["lane-b"]);
}

#[test]
fn rollback_refuses_with_no_build_before_or_no_deploy_of_the_running_one() {
    let world = deployed("rollback-none");
    world.before(None);
    world.stays(&[], &["keeps no build from before"]);
    std::fs::remove_file(world.dir.path().join("state.json")).unwrap();
    world.stays(&[], &["does not say which build was before"]);

    let by_hand = super::world("rollback-by-hand");
    by_hand.before(Some(OLDER));
    by_hand.stays(&[], &["no deploy put in the build that runs"]);
}

#[test]
fn a_role_that_is_not_the_chief_cannot_roll_back() {
    let world = deployed("rollback-role");
    let surveyor = actor::Actor::Identity("role:surveyor".into());
    let error = world.deploy_as(surveyor, &["rollback"]).unwrap_err();
    assert!(error.contains("only the chief's role and admin"), "{error}");
    assert!(world.store.deploy().unwrap().is_none());
}
