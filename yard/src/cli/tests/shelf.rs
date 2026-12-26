//! `yard shelf ls|put|pin|unpin|rm` (console-api.md, The channel's shelf).

use super::*;

fn open_kiln(world: &World) {
    let open = [
        "work", "open", "--name", "Kiln", "--slug", "kiln", "--scope", "S", "--by", "flywheel",
    ];
    world.yard(&open).unwrap();
}

#[test]
fn put_ls_pin_unpin_and_rm_change_a_channels_shelf_or_generals() {
    let world = World::new("shelf");
    open_kiln(&world);
    let ticket = world.new_ticket("Fire it", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let yard = |args: &[&str]| world.yard(args).map(|out| out.text);

    assert_eq!(
        yard(&["shelf", "ls", "kiln"]).unwrap(),
        "the shelf is empty"
    );
    let put = world
        .yard(&[
            "shelf", "put", "kiln", "--ticket", &ticket, "--by", "flywheel",
        ])
        .unwrap();
    let id = put.value["id"].as_i64().unwrap();
    assert_eq!(put.text, format!("{id} {ticket} is on kiln's shelf"));
    assert_eq!(put.value["by"], "flywheel");
    let link = [
        "shelf",
        "put",
        "--general",
        "--url",
        "https://example.com/cones",
        "--title",
        "Cone chart",
        "--by",
        "surveyor",
    ];
    let general = world.yard(&link).unwrap();
    let link_id = general.value["id"].as_i64().unwrap();
    assert_eq!(
        general.text,
        format!("{link_id} https://example.com/cones is on General's shelf")
    );
    // The same ref twice on one shelf is refused.
    let again = yard(&link).unwrap_err().to_string();
    assert!(again.contains("already"), "{again}");

    assert_eq!(
        yard(&["shelf", "pin", &id.to_string(), "--by", "surveyor"]).unwrap(),
        format!("{id} is pinned by surveyor")
    );
    // Pinning again keeps the first pin.
    world.clock.advance(std::time::Duration::from_secs(60));
    assert_eq!(
        yard(&["shelf", "pin", &id.to_string(), "--by", "flywheel"]).unwrap(),
        format!("{id} is pinned by surveyor")
    );
    assert_eq!(
        yard(&["shelf", "ls", "kiln"]).unwrap(),
        format!("Pinned\n  {id} ticket {ticket} Fire it (by flywheel) [ready] pinned by surveyor")
    );
    assert_eq!(
        yard(&["shelf", "ls", "--general"]).unwrap(),
        format!(
            "From threads\n  {link_id} link https://example.com/cones Cone chart (by surveyor)"
        )
    );
    for _ in 0..2 {
        assert_eq!(
            yard(&["shelf", "unpin", &id.to_string(), "--by", "flywheel"]).unwrap(),
            format!("{id} is not pinned")
        );
    }
    assert_eq!(
        yard(&["shelf", "ls", "kiln"]).unwrap(),
        format!("Tickets\n  {id} ticket {ticket} Fire it (by flywheel) [ready]")
    );
    assert_eq!(
        yard(&["shelf", "rm", &id.to_string(), "--by", "flywheel"]).unwrap(),
        format!("{id} {ticket} is off the shelf")
    );
    assert_eq!(
        yard(&["shelf", "ls", "kiln"]).unwrap(),
        "the shelf is empty"
    );
    assert!(yard(&["shelf", "rm", &id.to_string(), "--by", "flywheel"]).is_err());
    assert!(yard(&["shelf", "pin", &id.to_string(), "--by", "flywheel"]).is_err());
}

#[test]
fn a_shelf_command_names_one_channel_and_one_kind_of_item() {
    let world = World::new("shelf-usage");
    open_kiln(&world);
    let ticket = world.new_ticket("Fire it", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let usage = |command: &Command| {
        let error = world.yard_command(command, "").unwrap_err();
        assert!(matches!(error, CliError::Usage(_)), "{error}");
    };
    // The socket skips clap's own checks, so the command checks them.
    let put = |work: Option<&str>,
               general: bool,
               ticket: Option<&str>,
               url: Option<&str>,
               title: Option<&str>| {
        Command::Shelf {
            command: ShelfCommand::Put {
                work: work.map(str::to_string),
                general,
                direct: Default::default(),
                ticket: ticket.map(str::to_string),
                url: url.map(str::to_string),
                title: title.map(str::to_string),
                by: Some("flywheel".to_string()),
            },
        }
    };
    let url = Some("https://example.com/a");
    usage(&put(Some("kiln"), true, Some(&ticket), None, None));
    usage(&put(None, false, Some(&ticket), None, None));
    usage(&put(Some("kiln"), false, None, None, None));
    usage(&put(Some("kiln"), false, Some(&ticket), url, Some("A")));
    usage(&put(Some("kiln"), false, None, url, None));
    usage(&put(Some("kiln"), false, Some(&ticket), None, Some("A")));
    usage(&Command::Shelf {
        command: ShelfCommand::Ls {
            work: Some("kiln".to_string()),
            general: true,
            direct: Default::default(),
        },
    });
    usage(&Command::Shelf {
        command: ShelfCommand::Ls {
            work: None,
            general: false,
            direct: Default::default(),
        },
    });
    // Clap refuses the same from the command line.
    for args in [
        &["shelf", "ls"][..],
        &["shelf", "ls", "kiln", "--general"],
        &[
            "shelf",
            "put",
            "kiln",
            "--url",
            "https://example.com/a",
            "--by",
            "x",
        ],
    ] {
        let line = [&["yard", "--config", "c"][..], args].concat();
        assert!(Cli::try_parse_from(line).is_err(), "{args:?}");
    }
    // The store's refusals: an unknown slug, ticket or scheme, a blank title.
    let refused = |args: &[&str]| world.yard(args).unwrap_err().to_string();
    let by = ["--by", "flywheel"];
    for args in [
        vec!["shelf", "ls", "nowhere"],
        [&["shelf", "put", "nowhere", "--ticket", &ticket][..], &by].concat(),
        [&["shelf", "put", "kiln", "--ticket", "t-999999"][..], &by].concat(),
        [
            &[
                "shelf",
                "put",
                "kiln",
                "--url",
                "ftp://example.com/a",
                "--title",
                "A",
            ][..],
            &by,
        ]
        .concat(),
        [
            &[
                "shelf",
                "put",
                "kiln",
                "--url",
                "https://example.com/a",
                "--title",
                " ",
            ][..],
            &by,
        ]
        .concat(),
    ] {
        let error = refused(&args);
        assert!(!error.is_empty(), "{args:?}");
    }
    assert_eq!(
        world.yard(&["shelf", "ls", "kiln"]).unwrap().text,
        "the shelf is empty"
    );
}

#[test]
fn ls_and_put_take_a_roles_direct_shelf() {
    let world = World::new("shelf-direct");
    let ticket = world.new_ticket("Fire it", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let yard = |args: &[&str]| world.yard(args).map(|out| out.text);
    let by = ["--by", "flywheel"];

    let put = world
        .yard(
            &[
                &["shelf", "put", "--direct", "flywheel", "--ticket", &ticket][..],
                &by,
            ]
            .concat(),
        )
        .unwrap();
    let id = put.value["id"].as_i64().unwrap();
    assert_eq!(
        put.text,
        format!("{id} {ticket} is on the Direct shelf of flywheel")
    );
    let listed = format!("Tickets\n  {id} ticket {ticket} Fire it (by flywheel) [ready]");
    assert_eq!(
        yard(&["shelf", "ls", "--direct", "flywheel"]).unwrap(),
        listed
    );
    assert_eq!(
        yard(&["shelf", "ls", "--general"]).unwrap(),
        "the shelf is empty"
    );
    let row = id.to_string();
    yard(&["shelf", "pin", &row, "--by", "flywheel"]).unwrap();
    let pinned = yard(&["shelf", "ls", "--direct", "flywheel"]).unwrap();
    assert!(pinned.starts_with("Pinned\n"), "{pinned}");
    yard(&["shelf", "unpin", &row, "--by", "flywheel"]).unwrap();
    assert_eq!(
        yard(&["shelf", "ls", "--direct", "flywheel"]).unwrap(),
        listed
    );
    // `--direct` before the subcommand is still the database flag.
    let cli = Cli::try_parse_from(["yard", "--direct", "shelf", "ls", "--direct", "lead"]).unwrap();
    assert!(cli.direct);
    let cli = Cli::try_parse_from(["yard", "shelf", "ls", "--direct", "lead"]).unwrap();
    assert!(!cli.direct);
    for args in [
        &["shelf", "ls", "kiln", "--direct", "lead"][..],
        &["shelf", "ls", "--general", "--direct", "lead"],
    ] {
        let line = [&["yard", "--config", "c"][..], args].concat();
        assert!(Cli::try_parse_from(line).is_err(), "{args:?}");
    }
    // What yardd reads from the socket keeps the role.
    let cli = Cli::try_parse_from(["yard", "shelf", "ls", "--direct", "lead"]).unwrap();
    let sent = serde_json::to_string(&cli.command).unwrap();
    let Command::Shelf {
        command: ShelfCommand::Ls { direct, .. },
    } = serde_json::from_str(&sent).unwrap()
    else {
        panic!("{sent}");
    };
    assert_eq!(direct.role.as_deref(), Some("lead"));

    // A retired role's shelf is read and unpinned, never put on.
    crate::store::legacy_standing_topic(&world.store, "glazer");
    world.store.move_direct_threads().unwrap();
    assert_eq!(
        yard(&["shelf", "ls", "--direct", "glazer"]).unwrap(),
        "the shelf is empty"
    );
    let old = crate::store::ShelfPut::Link {
        url: "https://example.com/old".to_string(),
        title: "Old".to_string(),
    };
    let place = crate::store::ShelfPlace::Direct("glazer");
    let old = world.store.put_on_shelf(place, &old, "owner").unwrap().id;
    let row = old.to_string();
    let listed = yard(&["shelf", "ls", "--direct", "glazer"]).unwrap();
    yard(&["shelf", "pin", &row, "--by", "flywheel"]).unwrap();
    let pinned = yard(&["shelf", "ls", "--direct", "glazer"]).unwrap();
    assert!(pinned.starts_with("Pinned\n"), "{pinned}");
    yard(&["shelf", "unpin", &row, "--by", "flywheel"]).unwrap();
    assert_eq!(
        yard(&["shelf", "ls", "--direct", "glazer"]).unwrap(),
        listed
    );
    for args in [
        [
            &["shelf", "put", "--direct", "glazer", "--ticket", &ticket][..],
            &by,
        ]
        .concat(),
        vec!["shelf", "ls", "--direct", "nobody"],
    ] {
        let error = yard(&args).unwrap_err().to_string();
        assert!(error.contains("role is named"), "{args:?}: {error}");
    }
}
