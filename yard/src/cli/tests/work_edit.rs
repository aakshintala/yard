//! `yard work edit` (console-api.md, "Channels", Editing and names). The
//! writer is the one yardd reads from the caller's token, so these set it as
//! yardd does.

use super::*;
use crate::cli::set_by;

fn edit(world: &World, caller: &str, args: &[&str]) -> Result<String, String> {
    let args = ["yard", "--config", "unused.toml", "work", "edit"]
        .iter()
        .chain(args);
    let mut command = Cli::try_parse_from(args).unwrap().command;
    set_by(&mut command, caller, true);
    world
        .yard_command(&command, "")
        .map(|out| out.text)
        .map_err(|error| error.to_string())
}

/// `kiln`, opened by flywheel and kept by `keeper`.
fn kiln(name: &str, keeper: Option<&str>) -> World {
    let world = World::new(name);
    let mut open = vec![
        "work", "open", "--name", "Kiln", "--slug", "kiln", "--scope", "S", "--by", "flywheel",
    ];
    if let Some(keeper) = keeper {
        open.extend(["--keeper", keeper]);
    }
    world.yard(&open).unwrap();
    world
}

fn held(world: &World) -> (String, String, Option<String>) {
    let work = world.store.work("kiln").unwrap();
    (work.name, work.scope, work.keeper)
}

#[test]
fn the_owner_changes_name_purpose_and_keeper() {
    let world = kiln("edit-owner", None);
    let all = [
        "kiln",
        "--name",
        "Ovens",
        "--scope",
        "Firing.",
        "--keeper",
        "switchyard",
    ];
    assert_eq!(edit(&world, "admin", &all).unwrap(), "Channel Ovens saved");
    assert_eq!(
        held(&world),
        ("Ovens".into(), "Firing.".into(), Some("switchyard".into()))
    );
    edit(&world, "owner", &["kiln", "--no-keeper"]).unwrap();
    assert_eq!(held(&world).2, None);
    let events = world.store.work_events().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].payload["by"], "admin");
    assert_eq!(events[1].payload["by"], "owner");
}

#[test]
fn a_role_changes_the_name_and_purpose_of_a_channel_it_opened_or_keeps() {
    let world = kiln("edit-role", Some("switchyard"));
    for (role, name) in [("flywheel", "Ovens"), ("switchyard", "Hearth")] {
        edit(&world, role, &["kiln", "--name", name, "--scope", role]).unwrap();
        assert_eq!(held(&world).0, name);
        assert_eq!(held(&world).1, role);
        let event = world.store.work_events().unwrap().pop().unwrap();
        assert_eq!(event.payload["by"], role);
    }
}

#[test]
fn a_former_keeper_who_did_not_open_the_channel_is_refused() {
    let world = kiln("edit-former", Some("switchyard"));
    edit(&world, "admin", &["kiln", "--keeper", "surveyor"]).unwrap();
    let error = edit(&world, "switchyard", &["kiln", "--name", "Ovens"]).unwrap_err();
    assert!(
        error.contains("only the owner, its keeper surveyor or flywheel, who opened it, may"),
        "{error}"
    );
    assert_eq!(held(&world).0, "Kiln");
}

#[test]
fn a_keeper_option_from_a_role_refuses_the_whole_command() {
    let world = kiln("edit-keeper", Some("switchyard"));
    for role in ["flywheel", "switchyard"] {
        // Naming the keeper it has is refused too.
        for keeper in [&["--keeper", "switchyard"][..], &["--no-keeper"]] {
            let args = [&["kiln", "--name", "Ovens", "--scope", "T"], keeper].concat();
            let error = edit(&world, role, &args).unwrap_err();
            assert!(error.contains("only the owner may"), "{error}");
        }
    }
    assert_eq!(
        held(&world),
        ("Kiln".into(), "S".into(), Some("switchyard".into()))
    );
    assert!(world.store.work_events().unwrap().is_empty());
}

#[test]
fn another_role_or_a_job_is_refused_and_told_who_may() {
    let world = kiln("edit-other", None);
    for caller in ["surveyor", "lane:t-1"] {
        let error = edit(&world, caller, &["kiln", "--name", "Ovens"]).unwrap_err();
        assert!(error.contains("only the owner"), "{error}");
    }
    assert_eq!(held(&world).0, "Kiln");
}

#[test]
fn it_refuses_what_the_consoles_write_refuses() {
    let world = kiln("edit-refused", None);
    let long = "x".repeat(141);
    for (args, why) in [
        (&["kiln", "--name", " "][..], "--name"),
        (&["kiln", "--scope", &long], "over 140 bytes"),
        (&["kiln", "--keeper", "nobody"], "not a configured role"),
        (&["kiln", "--name", "inbox"], "already a place in Yard"),
        (&["general", "--name", "Ovens"], "General cannot be edited"),
        (&["gone", "--name", "Ovens"], "gone"),
    ] {
        let error = edit(&world, "admin", args).unwrap_err();
        assert!(error.contains(why), "{args:?}: {error}");
    }
    assert!(world.store.work_events().unwrap().is_empty());
}

#[test]
fn a_first_keeper_says_how_many_tickets_stay() {
    let world = kiln("edit-staying", None);
    let ticket = world.new_ticket("Fire it", &[])["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    world.store.set_ticket_work(ticket, "kiln").unwrap();
    assert_eq!(
        edit(&world, "admin", &["kiln", "--keeper", "switchyard"]).unwrap(),
        "1 ticket stays in this channel; new ones can't be added"
    );
}
