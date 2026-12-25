//! `yard status --note`: what it says when a preparation run comes before
//! the note.

use super::*;

#[test]
fn status_note_names_the_preparation_run_and_says_the_note_follows() {
    let mut world = World::new("status-note-prep");
    let charter = world.dir.join("charter.md");
    world.config.authority.path = Some(crate::config::testing::authority_file(&world.dir));
    std::fs::write(&charter, "Land tickets.\n").unwrap();
    let role: crate::config::Role = toml::from_str(&format!(
        "charter = {:?}\nmodel = {{ model = \"m\", family = \"f\" }}\n\
             max_tokens_per_day = 1000000\n",
        charter.display().to_string()
    ))
    .unwrap();
    world.config.roles = Some([("flywheel".to_string(), role)].into());
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let parked = serde_json::json!({"step": "build", "reason": "ci_failed", "for": "flywheel"});
    world.store.append_event(id, "parked", &parked).unwrap();
    crate::store::testing::execute(
        &world.store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled'",
        [],
    );

    let out = world
        .yard(&["status", "--note", "example/widgets", "--by", "owner"])
        .unwrap();

    let prep = out.value["activation"].as_i64().unwrap();
    assert!(world.store.is_status_prep(prep).unwrap());
    assert_eq!(out.value["preparation"], true);
    assert_eq!(
        out.text,
        format!(
            "A-{prep}, the preparation run: example/widgets's status note follows when it ends"
        )
    );
}
