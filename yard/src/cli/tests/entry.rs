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

#[test]
fn entry_reads_run_over_a_backup_copy_and_see_only_what_it_held() {
    let world = World::new("entry-backup");
    let set = |name: &str, text: &str| {
        world
            .yard(&[
                "entry", "set", "all", name, "--by", "surveyor", "--text", text,
            ])
            .unwrap()
    };
    set("first", "one");
    set("gone", "old");
    world
        .yard(&[
            "entry", "end", "all", "gone", "--by", "surveyor", "--why", "done",
        ])
        .unwrap();
    let token = crate::service::actor::generate(crate::service::actor::Kind::Role).unwrap();
    let new = crate::store::NewToken {
        identity: "role:surveyor".to_string(),
        hash: crate::service::actor::hash(&token),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    let copy = world.dir.join("yard-1000.db");
    world.store.backup_into(&copy).unwrap();
    let before = std::fs::read(&copy).unwrap();
    set("second", "two");

    let config = world.dir.join("yard.toml");
    let over = |args: &[&str]| {
        let all = [
            &[
                "yard",
                "--config",
                config.to_str().unwrap(),
                "--backup",
                copy.to_str().unwrap(),
            ][..],
            args,
        ]
        .concat();
        let cli = Cli::try_parse_from(all).unwrap();
        crate::cli::run_in(&cli, &|name| (name == "YARD_TOKEN").then(|| token.clone()))
    };
    let body = |out: Output| out.text.split_once('\n').unwrap().1.to_string();

    // The copy holds only the first entry.
    let listed = over(&["entry", "list"]).unwrap();
    assert!(listed.text.starts_with("backup: "), "{}", listed.text);
    let plain = body(listed);
    assert_eq!(plain.lines().count(), 1, "{plain}");
    assert!(plain.starts_with("all first v1 by surveyor"), "{plain}");
    assert!(
        !plain.contains("second") && !plain.contains("gone"),
        "{plain}"
    );
    let every = body(over(&["entry", "list", "--all"]).unwrap());
    assert_eq!(every.lines().count(), 2, "{every}");
    assert!(every.contains("all first v1"), "{every}");
    assert!(every.contains("all gone"), "{every}");
    assert!(!every.contains("second"), "{every}");
    assert!(body(over(&["entry", "show", "all", "first"]).unwrap()).ends_with("\n\none"));
    assert!(over(&["entry", "show", "all", "second"]).is_err());
    let history = body(over(&["entry", "history", "all", "first"]).unwrap());
    assert!(history.starts_with("v1 surveyor"), "{history}");
    assert!(
        over(&["entry", "history", "all", "second"])
            .map(|out| !out.text.contains("v1"))
            .unwrap_or(true)
    );
    // A write over the copy is refused, and the copy is never written.
    let refused = over(&[
        "entry", "set", "all", "third", "--by", "surveyor", "--text", "x",
    ])
    .unwrap_err();
    assert!(
        refused.to_string().contains("--backup runs only"),
        "{refused}"
    );
    let refused = over(&[
        "entry", "end", "all", "first", "--by", "surveyor", "--why", "done",
    ])
    .unwrap_err();
    assert!(
        refused.to_string().contains("--backup runs only"),
        "{refused}"
    );
    assert_eq!(std::fs::read(&copy).unwrap(), before);
    // With no token and no copy, the guard still refuses first.
    let missing = world.dir.join("none.db");
    let cli = Cli::try_parse_from([
        "yard",
        "--backup",
        missing.to_str().unwrap(),
        "entry",
        "end",
        "all",
        "name",
        "--by",
        "surveyor",
        "--why",
        "done",
    ])
    .unwrap();
    let refused = crate::cli::run_in(&cli, &|_| None).unwrap_err();
    assert!(
        refused.to_string().contains("--backup runs only"),
        "{refused}"
    );

    // The live store holds both.
    let live = world.yard(&["entry", "list"]).unwrap().text;
    assert_eq!(live.lines().count(), 2, "{live}");
    assert!(live.contains("all second v1"), "{live}");
}
