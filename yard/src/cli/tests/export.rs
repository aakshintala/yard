//! `yard export --topic` (contracts.md, Board).

use super::*;

/// A thread with a reply, a decision a standing decision replaces and a
/// yardd card with a headline and a detail.
fn thread(world: &World) -> String {
    let ticket = world.new_ticket("Export threads", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let post = |args: &[&str]| {
        world.clock.advance(Duration::from_secs(60));
        world.yard(&[&["post"][..], args].concat()).unwrap().text
    };
    let root = post(&[
        "--from",
        "surveyor",
        "--to",
        "flywheel",
        "--kind",
        "decision",
        "--ticket",
        &ticket,
        "--headline",
        "Threads leave yard as documents",
        "--text",
        "Ship the export.\n\nIt prints Markdown.",
    ]);
    post(&[
        "--from",
        "flywheel",
        "--kind",
        "reply",
        "--reply-to",
        &root,
        "--text",
        "Which format?",
    ]);
    post(&[
        "--from",
        "surveyor",
        "--to",
        "flywheel",
        "--kind",
        "decision",
        "--ticket",
        &ticket,
        "--replaces",
        &format!("P-{root}"),
        "--text",
        "Ship it as Markdown.",
    ]);
    world.clock.advance(Duration::from_secs(60));
    crate::store::testing::yardd_reply(
        &world.store,
        root.parse().unwrap(),
        "flywheel",
        (
            "The build is red",
            "The build failed on main.",
            "seen: error",
        ),
    );
    root
}

#[test]
fn export_topic_prints_the_thread_as_the_fixture() {
    let world = World::new("export-topic");
    let root = thread(&world);
    let output = world.yard(&["export", "--topic", &root]).unwrap();
    assert_eq!(
        output.text,
        include_str!("../../../tests/fixtures/export/thread.md")
    );
    assert_eq!(output.value["markdown"], json!(output.text));
}

/// `--out` as the client runs it: yardd answers the Markdown and the
/// caller writes the file.
fn export_out(world: &World, args: &[&str]) -> Result<Output, CliError> {
    let cli = Cli::try_parse_from([&["yard", "export"][..], args].concat()).unwrap();
    written(&cli.command, world.yard(&[&["export"][..], args].concat())?)
}

#[test]
fn export_topic_out_refuses_an_existing_file_without_force() {
    let world = World::new("export-out");
    let root = thread(&world);
    let out = world.dir.path().join("thread.md");
    let path = out.to_str().unwrap();
    let wrote = export_out(&world, &["--topic", &root, "--out", path]).unwrap();
    assert_eq!(wrote.text, format!("wrote {path}"));
    let markdown = std::fs::read_to_string(&out).unwrap();
    assert_eq!(
        markdown,
        include_str!("../../../tests/fixtures/export/thread.md")
    );
    std::fs::write(&out, "kept").unwrap();
    let refused = export_out(&world, &["--topic", &root, "--out", path])
        .unwrap_err()
        .to_string();
    assert!(refused.contains("--force"), "{refused}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "kept");
    export_out(&world, &["--topic", &root, "--out", path, "--force"]).unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), markdown);
}

#[test]
fn export_topic_refuses_an_unknown_topic_as_read_does() {
    let world = World::new("export-unknown");
    let read = world
        .yard(&["read", "--topic", "999"])
        .unwrap_err()
        .to_string();
    let export = world
        .yard(&["export", "--topic", "999"])
        .unwrap_err()
        .to_string();
    assert_eq!(export, read);
}

#[test]
fn export_takes_a_subcommand_or_topic_never_both() {
    let both = Cli::try_parse_from([
        "yard",
        "export",
        "--topic",
        "1",
        "github",
        "example/widgets",
    ])
    .unwrap_err();
    assert_eq!(both.exit_code(), 2);
    let none = Cli::try_parse_from(["yard", "export"]).unwrap_err();
    assert_eq!(none.exit_code(), 2);
}

/// A question root is rendered, not printed as its JSON, and the option
/// the owner answered is marked.
#[test]
fn export_topic_renders_a_question_and_marks_the_answer() {
    let world = World::new("export-question");
    let body = json!({
        "topic": "yard",
        "keep_list": false,
        "title": "Which format?",
        "context": ["Threads leave yard.", "Tools read them."],
        "options": [
            {"key": "A", "label": "Markdown", "recommended": true, "body": ["Readable."]},
            {"key": "B", "label": "JSON", "recommended": false, "body": ["Exact."]}
        ],
        "recommendation": "A: people read it."
    })
    .to_string();
    let question = world
        .yard(&[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "question", "--text", &body,
        ])
        .unwrap()
        .text;
    world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--kind",
            "answer",
            "--reply-to",
            &question,
            "--text",
            "A. Markdown",
        ])
        .unwrap();
    let text = world.yard(&["export", "--topic", &question]).unwrap().text;
    assert!(
        text.contains(
            "**Which format?**\n\nThreads leave yard. Tools read them.\n\n\
             - A. Markdown (recommended) **(chosen)**\n- B. JSON\n\n\
             Recommendation: A: people read it.\n"
        ),
        "{text}"
    );
}

/// A post is marked replaced only once its replacement stands, as
/// `read --decisions` counts it: a major one once ratified.
#[test]
fn export_topic_marks_the_newest_replacement_that_stands() {
    let world = World::new("export-stands");
    world.new_ticket("a", &[]);
    let decide = |text: &str, more: &[&str]| {
        let args = [
            &[
                "post", "--from", "surveyor", "--to", "flywheel", "--kind", "decision", "--ticket",
                "t-1", "--text", text,
            ][..],
            more,
        ]
        .concat();
        world.yard(&args).unwrap().text
    };
    let root = decide("Cap rounds at three.", &[]);
    let replaces = format!("P-{root}");
    let header = |root: &str| {
        let text = world.yard(&["export", "--topic", root]).unwrap().text;
        text.lines()
            .find(|line| line.starts_with("## "))
            .unwrap()
            .to_string()
    };
    let major = decide("Cap rounds at four.", &["--major", "--replaces", &replaces]);
    assert!(!header(&root).contains("replaced"), "{}", header(&root));
    // Ratified, the replacement stands.
    world
        .yard(&[
            "post",
            "--from",
            "flywheel",
            "--kind",
            "reply",
            "--reply-to",
            &major,
            "--headline",
            "Ratified",
            "--text",
            &format!("RATIFIED P-{major}"),
        ])
        .unwrap();
    let line = header(&root);
    assert!(line.ends_with(&format!("(replaced by #{major})")), "{line}");
}
