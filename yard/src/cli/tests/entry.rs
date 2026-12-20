//! `yard entry set|show|list|history|end` (roles.md, section 2d).

use super::*;

#[test]
fn set_show_history_end_and_revive_an_entry() {
    let world = World::new("entry");
    let yard = |args: &[&str]| world.yard(args).map(|out| out.text);

    let set = ["entry", "set", "all", "conventions", "--by", "surveyor"];
    let first = [&set[..], &["--text", "one"]].concat();
    assert_eq!(
        yard(&first).unwrap(),
        "entry all conventions is at version 1"
    );
    world.clock.advance(std::time::Duration::from_secs(86_400));
    let second = [&set[..], &["--text", "two", "--why", "clearer"]].concat();
    assert_eq!(
        yard(&second).unwrap(),
        "entry all conventions is at version 2"
    );

    let shown = yard(&["entry", "show", "all", "conventions"]).unwrap();
    assert!(
        shown.starts_with("all conventions v2 by surveyor at "),
        "{shown}"
    );
    assert!(shown.ends_with("\n\ntwo"), "{shown}");
    let old = yard(&["entry", "show", "all", "conventions", "--version", "1"]).unwrap();
    assert!(old.ends_with("\n\none"), "{old}");

    let end = [
        "entry",
        "end",
        "all",
        "conventions",
        "--by",
        "flywheel",
        "--why",
        "stale",
    ];
    yard(&end).unwrap();
    assert_eq!(yard(&["entry", "list"]).unwrap(), "no entries");
    let every = yard(&["entry", "list", "--all"]).unwrap();
    assert!(
        every
            .starts_with("all conventions v2 by surveyor 1970-01-02, ended 1970-01-02 by flywheel"),
        "{every}"
    );

    // Set on an ended entry revives it; history keeps the end between.
    let third = [&set[..], &["--text", "three"]].concat();
    assert_eq!(
        yard(&third).unwrap(),
        "entry all conventions is at version 3"
    );
    assert!(
        yard(&["entry", "list"])
            .unwrap()
            .starts_with("all conventions v3")
    );
    let history = yard(&["entry", "history", "all", "conventions"]).unwrap();
    let heads: Vec<_> = history
        .lines()
        .map(|line| line.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        heads,
        [
            "v1 surveyor",
            "v2 surveyor",
            "ended flywheel",
            "v3 surveyor"
        ]
    );
    assert!(
        history.lines().nth(1).unwrap().ends_with(" -- clearer"),
        "{history}"
    );
    assert!(
        history.lines().nth(2).unwrap().ends_with(" -- stale"),
        "{history}"
    );
}

#[test]
fn set_reads_the_text_from_a_file_or_stdin() {
    let world = World::new("entry-file");
    let path = world.dir.join("text.md");
    std::fs::write(&path, "from a file").unwrap();
    let path = path.to_str().unwrap();
    world
        .yard(&[
            "entry", "set", "surveyor", "notes", "--by", "surveyor", "--file", path,
        ])
        .unwrap();
    let shown = world.yard(&["entry", "show", "surveyor", "notes"]).unwrap();
    assert_eq!(shown.value["text"], "from a file");
    // To yardd, the client sends the file's text as stdin and `-` as the
    // path: yardd opens no caller's file.
    let cli = Cli::try_parse_from(["yard", "entry", "set", "all", "n", "--file", path]).unwrap();
    let sent = request(&cli.command).unwrap();
    assert!(matches!(
        &sent.command,
        Command::Entry { command: EntryCommand::Set { file: Some(file), .. } } if file.as_os_str() == "-"
    ));
    assert_eq!(sent.stdin, "from a file");
    world
        .yard_with_stdin(
            &[
                "entry", "set", "surveyor", "notes", "--by", "surveyor", "--file", "-",
            ],
            "from stdin",
        )
        .unwrap();
    let shown = world.yard(&["entry", "show", "surveyor", "notes"]).unwrap();
    assert_eq!(
        (
            shown.value["version"].as_i64(),
            shown.value["text"].as_str()
        ),
        (Some(2), Some("from stdin"))
    );
}

#[test]
fn the_write_rule_names_who_may_write_each_scope() {
    let world = World::new("entry-rule");
    let set = |scope: &str, by: &str| {
        world.yard(&["entry", "set", scope, "notes", "--by", by, "--text", "x"])
    };
    // A repo's role in its repo; another role is refused.
    set("example/widgets", "flywheel").unwrap();
    let refused = set("example/widgets", "surveyor").unwrap_err().to_string();
    assert!(
        refused.contains("may not write an entry in example/widgets"),
        "{refused}"
    );
    // A role in its own scope only.
    set("surveyor", "surveyor").unwrap();
    let refused = set("surveyor", "flywheel").unwrap_err().to_string();
    assert!(
        refused.contains("may not write an entry in surveyor"),
        "{refused}"
    );
    // Any role in all; the owner anywhere.
    set("all", "switchyard").unwrap();
    set("surveyor", "owner").unwrap();
    // Ending holds to the same rule.
    let end = |by: &str| {
        world.yard(&[
            "entry", "end", "surveyor", "notes", "--by", by, "--why", "done",
        ])
    };
    assert!(end("flywheel").is_err());
    end("surveyor").unwrap();
    // A scope the config does not name is refused.
    let unknown = set("nobody/here", "owner").unwrap_err().to_string();
    assert!(unknown.contains("names no repo or role"), "{unknown}");
    let unknown = set("stranger", "owner").unwrap_err().to_string();
    assert!(unknown.contains("names no repo or role"), "{unknown}");
}
