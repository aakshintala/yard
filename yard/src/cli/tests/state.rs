//! `yard state`, and the direct commands beside kept state of another version.

use super::*;
use crate::store::testing::execute as sql;

fn version(world: &World, by: i64) {
    sql(
        &world.store,
        "UPDATE ticket_state_version SET version = version + ?1",
        [by],
    );
}

#[test]
fn state_check_names_each_ticket_that_differs_and_exits_1() {
    let world = World::new("state-check");
    let kept = crate::store::testing::ticket(&world.store, "kept", &[]).id;
    let lost = crate::store::testing::ticket(&world.store, "lost", &[]).id;
    let edited = json!({"by": "owner"});
    for id in [kept, lost] {
        world
            .store
            .append_event(id, "ticket.edited", &edited)
            .unwrap();
    }
    let output = world.yard(&["state", "check"]).unwrap();
    assert_eq!(output.code, 0);
    assert_eq!(output.value, json!({"checked": 2, "differs": []}));

    sql(
        &world.store,
        "UPDATE ticket_state SET seq = seq + 1 WHERE ticket = ?1",
        [lost.0],
    );
    let output = world.yard(&["state", "check"]).unwrap();
    assert_eq!(output.code, 1);
    assert_eq!(output.value["checked"], 2);
    assert_eq!(output.value["differs"].as_array().unwrap().len(), 1);
    assert_eq!(output.value["differs"][0]["ticket"], json!(lost));
    assert!(output.text.contains(&format!("\n{lost}: ")));
    assert!(!output.text.contains(&format!("\n{kept}: ")));

    // `yardd` alone writes the state.
    for args in [
        &["state", "rebuild", "--all"][..],
        &["state", "rebuild", "t-1"],
    ] {
        assert!(matches!(
            world.yard(args),
            Err(CliError::NeedsService("state rebuild"))
        ));
    }
    let neither = Cli::try_parse_from(["yard", "state", "rebuild"]);
    assert!(neither.is_err());
}

/// A direct command that does not read the kept state works whichever version
/// kept it, and what it appends marks the ticket; one that reads it refuses.
#[test]
fn a_direct_command_beside_another_versions_state_works_unless_it_reads_it() {
    for by in [-1, 1] {
        let world = World::new("state-version");
        let ticket = crate::store::testing::ticket(&world.store, "kept", &[]).id;
        let id = ticket.to_string();
        version(&world, by);

        let edit = [
            "ticket",
            "edit",
            &id,
            "--title",
            "renamed",
            "--by",
            "switchyard",
            "--at",
            "1",
        ];
        world.yard(&edit).unwrap();
        assert_eq!(world.store.ticket(ticket).unwrap().title, "renamed");
        let shown = world.yard(&["ticket", "show", &id]).unwrap();
        assert!(shown.text.contains("renamed"));
        world.yard(&["ticket", "list"]).unwrap();

        let refused = world.yard(&["state", "check"]).unwrap_err().to_string();
        assert!(refused.contains("yard state rebuild --all"), "{refused}");

        // The build that kept the state starts again: only this mark tells it.
        version(&world, -by);
        assert_eq!(world.store.fill_states().unwrap(), 1);
        assert_eq!(world.yard(&["state", "check"]).unwrap().code, 0);
    }
}
