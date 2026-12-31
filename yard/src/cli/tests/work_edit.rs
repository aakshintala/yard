//! `yard work edit`: caller identity, channel permissions and removed flags.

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

#[test]
fn owner_and_opener_edit_but_other_roles_cannot() {
    let world = World::new("edit-permissions");
    world
        .yard(&[
            "work", "open", "--name", "Kiln", "--slug", "kiln", "--scope", "S", "--by", "flywheel",
        ])
        .unwrap();
    assert_eq!(
        edit(&world, "owner", &["kiln", "--name", "Ovens"]).unwrap(),
        "Channel Ovens saved"
    );
    edit(&world, "flywheel", &["kiln", "--scope", "Firing."]).unwrap();
    for caller in ["surveyor", "lane:t-1"] {
        let error = edit(&world, caller, &["kiln", "--name", "Other"]).unwrap_err();
        assert!(error.contains("only the owner"), "{error}");
    }
    let work = world.store.work("kiln").unwrap();
    assert_eq!(
        (work.name.as_str(), work.scope.as_str()),
        ("Ovens", "Firing.")
    );
    assert_eq!(world.store.work_events().unwrap().len(), 2);
}

#[test]
fn answer_flags_set_clear_and_refuse_unknown_roles_without_opening() {
    let world = World::new("answers-cli");
    let error = world
        .yard(&[
            "work",
            "open",
            "--name",
            "Kiln",
            "--slug",
            "kiln",
            "--scope",
            "S",
            "--by",
            "flywheel",
            "--answers",
            "missing",
        ])
        .unwrap_err()
        .to_string();
    assert!(error.contains("missing"), "{error}");
    assert!(world.store.find_work("kiln").unwrap().is_none());
    let opened = world
        .yard(&[
            "--json",
            "work",
            "open",
            "--name",
            "Kiln",
            "--slug",
            "kiln",
            "--scope",
            "S",
            "--by",
            "flywheel",
            "--answers",
            "surveyor",
        ])
        .unwrap();
    assert_eq!(opened.value["answers"], "surveyor");
    assert_eq!(opened.text, "kiln");
    assert_eq!(
        world.store.work("kiln").unwrap().answers.as_deref(),
        Some("surveyor")
    );
    edit(&world, "owner", &["kiln", "--no-answers"]).unwrap();
    assert_eq!(world.store.work("kiln").unwrap().answers, None);
    assert!(
        Cli::try_parse_from([
            "yard",
            "work",
            "edit",
            "kiln",
            "--answers",
            "surveyor",
            "--no-answers"
        ])
        .is_err()
    );
}

#[test]
fn keeper_options_are_not_accepted() {
    for args in [
        vec![
            "yard", "work", "open", "--name", "Kiln", "--slug", "kiln", "--scope", "S", "--keeper",
            "flywheel",
        ],
        vec!["yard", "work", "edit", "kiln", "--keeper", "flywheel"],
        vec!["yard", "work", "edit", "kiln", "--no-keeper"],
    ] {
        assert!(Cli::try_parse_from(args).is_err());
    }
}

#[test]
fn invalid_edits_are_refused_without_writing() {
    let world = World::new("edit-invalid");
    world
        .yard(&[
            "work", "open", "--name", "Kiln", "--slug", "kiln", "--scope", "S", "--by", "flywheel",
        ])
        .unwrap();
    let long = "x".repeat(141);
    for (args, why) in [
        (&["kiln", "--name", " "][..], "--name"),
        (&["kiln", "--scope", &long], "over 140 bytes"),
        (&["kiln", "--name", "inbox"], "already a place in Yard"),
        (&["general", "--name", "Ovens"], "General cannot be edited"),
        (&["gone", "--name", "Ovens"], "gone"),
    ] {
        let error = edit(&world, "admin", args).unwrap_err();
        assert!(error.contains(why), "{args:?}: {error}");
    }
    assert!(world.store.work_events().unwrap().is_empty());
}
