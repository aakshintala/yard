//! Question cards through the command line (`console-cards.md`).

use super::*;

/// The design's card (console-cards.md, Example), as a role writes it.
const CARD: &str = r#"{"fields": [
    {"key": "day", "type": "date", "label": "Day"},
    {"key": "hosts", "type": "pick", "label": "Machines to restart", "many": true,
     "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]},
    {"key": "note", "type": "text", "label": "Anything to keep running", "lines": "many"}],
  "buttons": [
    {"id": "go", "label": "Schedule it", "says": "Schedule the maintenance window", "primary": true},
    {"id": "skip", "label": "Not this week", "says": "No maintenance window this week"}],
  "values": {"day": "2026-12-10", "hosts": ["box", "mac"], "note": ""}}"#;

const CARD_TEXT: &str = "Day: 2026-12-10\nMachines to restart (any of: The box, The Mac): \
    The box, The Mac\nAnything to keep running: (empty)\n[Schedule it] [Not this week]";

/// A question body with no options: with a card they may be empty.
const CARD_QUESTION: &str = r#"{"topic": "t", "keep_list": false, "title": "Schedule the window?", "context": ["Both machines have updates."], "options": [], "recommendation": "Thursday."}"#;

/// `yard post ... --card <file>` from `sender` to `to` of `kind`, as
/// `caller` when given.
fn post_card(
    world: &World,
    caller: Option<&str>,
    (sender, to, kind): (&str, &str, &str),
    card: &str,
) -> Result<Output, CliError> {
    let file = world.dir.join("card.json");
    std::fs::write(&file, card).unwrap();
    let file = file.to_str().unwrap();
    // A question's text is its card's JSON; any other post's first line
    // is its headline.
    let text = match kind {
        "question" => CARD_QUESTION.to_string(),
        _ => format!("Schedule the window\n{CARD_QUESTION}"),
    };
    let args = vec![
        "post", "--from", sender, "--to", to, "--kind", kind, "--text", &text, "--card", file,
    ];
    match caller {
        Some(caller) => world.yard_as(caller, &args),
        None => world.yard(&args),
    }
}

#[test]
fn a_card_on_a_question_to_the_owner_is_stored_with_its_version_and_read_as_text() {
    let world = World::new("card-post");
    let posted = post_card(&world, None, ("surveyor", "owner", "question"), CARD).unwrap();
    let id = posted.value["id"].as_i64().unwrap();
    let stored = world.store.post(id).unwrap();
    let card = stored.card.unwrap();
    assert_eq!(card["v"], 1);
    assert_eq!(card["buttons"][0]["id"], "go");
    assert_eq!(stored.card_text.as_deref(), Some(CARD_TEXT));
    assert_eq!(stored.card_answer, None);
    // `yard read` prints the text form under the question.
    let read = world.yard(&["read", "--topic", &id.to_string()]).unwrap();
    assert!(
        read.text.contains(&escape(&format!("Card:\n{CARD_TEXT}"))),
        "{}",
        read.text
    );
    // So does a read of the question by its id.
    let read = world.yard(&["read", "--id", &id.to_string()]).unwrap();
    assert!(
        read.text.contains(&format!("Card:\n{CARD_TEXT}")),
        "{}",
        read.text
    );
    // A JSON read keeps the card members, null where there is nothing.
    let note = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--kind",
            "post",
            "--reply-to",
            &id.to_string(),
            "--text",
            "ok",
        ])
        .unwrap();
    let topic = world.value(&["read", "--topic", &id.to_string(), "--json"]);
    let root = topic["root"].as_object().unwrap();
    assert_eq!(root["card"]["v"], 1);
    assert_eq!(root["card_text"], CARD_TEXT);
    assert!(root.contains_key("card_answer") && root["card_answer"].is_null());
    let reply = topic["replies"][0].as_object().unwrap();
    assert_eq!(reply["id"], note.value["id"]);
    for key in ["card", "card_text", "card_answer"] {
        assert!(reply.contains_key(key) && reply[key].is_null(), "{key}");
    }
    let read = world.yard(&["read", "--for", "owner"]).unwrap();
    assert!(
        read.text.contains("[Schedule it] [Not this week]"),
        "{}",
        read.text
    );
    // `yard card check` gives the same verdict and prints the text form.
    let file = world.dir.join("card.json");
    let checked = world
        .yard(&["card", "check", file.to_str().unwrap()])
        .unwrap();
    assert_eq!(checked.text, CARD_TEXT);
    assert_eq!(checked.value["card_text"], CARD_TEXT);
}

#[test]
fn a_card_is_refused_off_a_roles_question_to_the_owner_and_check_agrees() {
    let world = World::new("card-refused");
    for (caller, post, names) in [
        (Some("lane:t-1"), ("surveyor", "owner", "question"), "lane"),
        (None, ("surveyor", "owner", "post"), "post"),
    ] {
        let error = post_card(&world, caller, post, CARD)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("--card") && error.contains(names),
            "{post:?}: {error}"
        );
    }
    // A card the format refuses: the post and `yard card check` give
    // the same error, naming the key.
    let bad = CARD.replace(r#""id": "skip""#, r#""id": "go""#);
    let posted = post_card(&world, None, ("surveyor", "owner", "question"), &bad)
        .unwrap_err()
        .to_string();
    let file = world.dir.join("card.json");
    let checked = world
        .yard(&["card", "check", file.to_str().unwrap()])
        .unwrap_err()
        .to_string();
    assert!(posted.contains("two buttons have id `go`"), "{posted}");
    assert!(checked.contains("two buttons have id `go`"), "{checked}");
    // Nothing was posted.
    assert!(world.store.posts_since(Timestamp(0)).unwrap().is_empty());
}

#[test]
fn a_card_question_answered_in_session_has_no_card_answer() {
    let world = parked_on_questions("card-owner-said");
    let file = world.dir.join("card.json");
    std::fs::write(&file, CARD).unwrap();
    let file = file.to_str().unwrap();
    // The card question is about t-1, whose park `yard answer` answers.
    let post = |title: &str| {
        let text = CARD_QUESTION.replace("Schedule the window?", title);
        let posted = world
            .yard(&[
                "post", "--from", "surveyor", "--to", "owner", "--kind", "question", "--ticket",
                "t-1", "--text", &text, "--card", file,
            ])
            .unwrap();
        posted.value["id"].as_i64().unwrap()
    };
    let first = post("Schedule the window?");
    world
        .yard(&[
            "answer",
            "t-1",
            "--by",
            "surveyor",
            "--owner-said",
            "Thursday.",
        ])
        .unwrap();
    let said = world.store.session_answers("surveyor").unwrap();
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        said[0].record.asked.as_deref(),
        Some("Schedule the window?"),
        "yard answer answers the card question: {said:?}"
    );
    // `decision record --topic` answers a card question named by its topic.
    let second = post("Which machines?");
    let recorded = world
        .yard(&[
            "decision",
            "record",
            "--owner-said",
            "Thursday, both machines.",
            "--asked",
            "Which machines?",
            "--covers",
            "the move",
            "--life",
            "once",
            "--topic",
            &second.to_string(),
            "--by",
            "surveyor",
        ])
        .unwrap();
    assert_eq!(recorded.value["topic"], second, "{}", recorded.value);
    let said = world.store.session_answers("surveyor").unwrap();
    assert_eq!(said.len(), 2, "{said:?}");
    // `--owner-said` writes no answer post, card or not.
    for id in [first, second] {
        let card_question = world.store.post(id).unwrap();
        assert!(card_question.card.is_some(), "{card_question:?}");
        assert_eq!(card_question.card_answer, None, "{card_question:?}");
    }
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    assert!(
        posts.iter().all(|post| post.card_answer.is_none()),
        "{posts:?}"
    );
}

/// `yard answer --owner-said` on a keep-list question another role asked
/// leaves the ticket parked, says so, and the owner's confirmation frees it.
#[test]
fn a_keep_list_answer_in_session_frees_its_ticket_once_confirmed() {
    let world = parked_on_questions("keep-list-owner-said");
    let ask = CARD_QUESTION.replace(r#""keep_list": false"#, r#""keep_list": true"#);
    world
        .yard(&[
            "post", "--from", "flywheel", "--to", "owner", "--kind", "question", "--ticket", "t-1",
            "--text", &ask,
        ])
        .unwrap();
    let out = world
        .yard(&["answer", "t-1", "--by", "surveyor", "--owner-said", "Yes."])
        .unwrap();
    assert_eq!(
        out.text,
        "D-1-1 recorded; t-1 stays parked until the owner confirms it on the console"
    );
    let parked = || {
        let rows = world.store.events(TicketId(1)).unwrap();
        crate::store::open_stop(&rows).is_some()
    };
    assert!(parked());
    world.store.confirm_decision("D-1-1", "owner").unwrap();
    assert!(!parked());
}

/// What roles are told (console-cards.md): `briefs/cards.md` holds three
/// worked cards, a pick with a note, several values, and a date with a
/// number, and `yard card check` passes each.
#[test]
fn each_worked_card_in_the_briefs_passes_card_check() {
    let world = World::new("card-worked");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs/cards.md");
    let text = std::fs::read_to_string(path).unwrap();
    let cards: Vec<&str> = text
        .split("```json\n")
        .skip(1)
        .map(|block| &block[..block.find("```").unwrap()])
        .collect();
    assert_eq!(cards.len(), 3, "{cards:#?}");
    let mut types = Vec::new();
    for (n, card) in cards.iter().enumerate() {
        let file = world.dir.join(format!("worked-{n}.json"));
        std::fs::write(&file, card).unwrap();
        let checked = world
            .yard(&["card", "check", file.to_str().unwrap()])
            .unwrap_or_else(|error| panic!("card {}: {error}", n + 1));
        assert_eq!(checked.value["ok"], true);
        assert!(checked.text.contains('['), "{}", checked.text);
        let value: Value = serde_json::from_str(card).unwrap();
        let fields: Vec<String> = value["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_string())
            .collect();
        types.push(fields);
    }
    let has = |n: usize, kind: &str| types[n].iter().any(|t| t == kind);
    assert!(has(0, "pick") && has(0, "text"), "{:?}", types[0]);
    assert!(types[1].len() >= 3, "{:?}", types[1]);
    assert!(has(2, "date") && has(2, "number"), "{:?}", types[2]);
}

/// `yard activation brief` names the card guide for an ordinary subject and
/// the worked cards' path for improve.
#[test]
fn every_activation_brief_says_where_the_worked_cards_are() {
    let mut world = World::new("cards-brief-entries");
    let charter = world.dir.join("charter.md");
    world.config.authority.path = Some(crate::config::testing::authority_file(&world.dir));
    std::fs::write(&charter, "## Standing rules\n\n- Rule one.\n").unwrap();
    let briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    world.config.jobs.briefs = briefs.clone();
    let role = crate::config::Role {
        charter: Some(charter.clone()),
        ..crate::config::Role::default()
    };
    world.config.roles = Some([("coordinator".to_string(), role)].into());
    let note = world.value(&[
        "post",
        "--from",
        "surveyor",
        "--to",
        "coordinator",
        "--kind",
        "alert",
        "--text",
        "Down.",
    ]);
    let post = format!("post:{}", note["id"]);
    let named = format!(
        "Three worked cards: `{}`.",
        briefs.join("cards.md").display()
    );
    for subject in [post.as_str(), "improve"] {
        let printed = world
            .yard(&[
                "activation",
                "brief",
                "--role",
                "coordinator",
                "--subject",
                subject,
            ])
            .unwrap();
        let said = match subject {
            "improve" => named.as_str(),
            _ => "`question` (asking the owner)",
        };
        assert!(printed.text.contains(said), "{subject}: {}", printed.text);
        assert!(!printed.text.contains("{{cards}}"), "{subject}");
        let parsed = crate::store::Subject::parse(subject).unwrap();
        let built = crate::activations::brief_of(
            &world.store,
            &world.config,
            "coordinator",
            &charter,
            parsed,
            None,
            Default::default(),
            world.store.write_seq().unwrap(),
            false,
        )
        .unwrap();
        assert!(built.text().contains(said), "{subject}: {}", built.text());
        assert!(!built.text().contains("{{cards}}"), "{subject}");
    }
}

/// t-1188, D-1188-1: the asking role withdraws its own question with
/// `yard card withdraw`, ticket or none; the card shows "Withdrawn by <role>:
/// <why>", nothing is recorded as an answer, another role and the owner are
/// refused, and a second withdraw is refused as settled.
#[test]
fn the_asking_role_withdraws_its_own_question_and_no_other_can() {
    use crate::store::PostKind;

    let world = World::new("card-withdraw");
    let posted = post_card(&world, None, ("surveyor", "owner", "question"), CARD).unwrap();
    let id = posted.value["id"].as_i64().unwrap();
    let id_arg = id.to_string();
    let withdraw =
        |by: &str| world.yard(&["card", "withdraw", &id_arg, "--by", by, "--why", "Moot"]);

    // Another role's question is not its to withdraw.
    let refused = withdraw("flywheel").unwrap_err().to_string();
    assert!(refused.contains("only its own"), "{refused}");
    assert!(world.store.topic(id).unwrap().open);

    withdraw("surveyor").unwrap();
    let topic = world.store.topic(id).unwrap();
    assert!(!topic.open);
    assert!(topic.needs("owner").is_none());
    let last = topic.replies.last().unwrap();
    assert_eq!(
        (last.sender.as_str(), last.kind),
        ("yardd", PostKind::Event)
    );
    assert_eq!(last.body, "Withdrawn by surveyor: Moot");
    assert!(
        topic
            .replies
            .iter()
            .all(|post| post.kind != PostKind::Answer)
    );

    // Settled: a second withdraw changes nothing.
    assert!(withdraw("surveyor").is_err());
    assert_eq!(
        world.store.topic(id).unwrap().replies.len(),
        topic.replies.len()
    );

    // The ticket's own form, `yard card withdraw <id> --why <line>`: with no
    // `--by`, yardd names the caller from its token (F-5351).
    let bare = post_card(&world, None, ("surveyor", "owner", "question"), CARD).unwrap();
    let bare = bare.value["id"].as_i64().unwrap();
    let mut command = crate::cli::Cli::try_parse_from([
        "yard",
        "--config",
        "unused.toml",
        "card",
        "withdraw",
        &bare.to_string(),
        "--why",
        "Moot",
    ])
    .unwrap()
    .command;
    crate::cli::set_by(&mut command, "surveyor", false);
    world.yard_command(&command, "").unwrap();
    assert!(!world.store.topic(bare).unwrap().open);

    // An empty reason is refused.
    let again = post_card(&world, None, ("surveyor", "owner", "question"), CARD).unwrap();
    let again = again.value["id"].as_i64().unwrap().to_string();
    let error = world
        .yard(&[
            "card", "withdraw", &again, "--by", "surveyor", "--why", "  ",
        ])
        .unwrap_err()
        .to_string();
    assert!(error.contains("--why"), "{error}");
}

/// `yard read` puts yard's line before the note that closed a question, and
/// the owner's post keeps only their words.
#[test]
fn a_read_says_a_note_that_closed_a_question_is_no_answer() {
    let world = World::new("card-close-note");
    let posted = post_card(&world, None, ("surveyor", "owner", "question"), CARD).unwrap();
    let id = posted.value["id"].as_i64().unwrap();
    let note = world.store.close_with_note(id, "Neither.", &[]).unwrap().id;
    let line = "The owner closed your question without choosing an option. This is not an answer \
                or an approval.";
    let said = escape(&format!("{line}\nNeither."));
    for args in [
        ["read", "--topic", &id.to_string()],
        ["read", "--for", "surveyor"],
    ] {
        let read = world.yard(&args).unwrap();
        assert!(read.text.contains(&said), "{args:?}: {}", read.text);
    }
    let read = world.yard(&["read", "--id", &note.to_string()]).unwrap();
    assert!(read.text.contains(line), "{}", read.text);
    assert_eq!(world.store.post(note).unwrap().body, "Neither.");
}
