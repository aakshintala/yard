use std::path::Path;

use super::*;
use crate::store::Activating;
use crate::types::Timestamp;

/// A store whose flywheel, the role of `example/widgets`, activates, and
/// one note started for the repo. Returns the note's id.
fn noted() -> (Store, i64) {
    let (store, clock) = crate::store::testing::store();
    clock.step(Timestamp(10 * 24 * 60 * 60 * 1000));
    let mut routing = crate::store::testing::routing();
    routing.activating.insert(
        "flywheel".to_string(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let activation = store.note_status("example/widgets", OWNER).unwrap();
    let subject = store.activation(activation).unwrap().subject;
    let id = subject.strip_prefix("status:").unwrap().parse().unwrap();
    (store, id)
}

fn command(words: &str) -> Command {
    let words = std::iter::once("yard").chain(words.split(' '));
    <crate::cli::Cli as clap::Parser>::try_parse_from(words)
        .unwrap_or_else(|error| panic!("{error}"))
        .command
}

#[test]
fn the_brief_is_the_filled_preamble_the_charter_then_the_pack() {
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let (store, id) = noted();
    let brief = build(
        &store,
        &briefs,
        &Role::default(),
        id,
        &[],
        "",
        "# Flywheel\n",
    )
    .unwrap();
    let text = brief.text();
    assert!(!text.contains("{{"), "{text}");
    assert!(text.contains("You are flywheel, the role of example/widgets"));
    assert!(text.contains("--work widgets-status --text-file"));
    assert!(text.contains("## Charter\n\n# Flywheel\n"), "{text}");
    let pack = text
        .find("## The facts pack\n\nRepo example/widgets")
        .unwrap();
    assert!(pack > text.find("## Charter").unwrap());
    assert!(text[pack..].contains("### Milestones"));
    let preamble = whole(
        "x",
        &preamble(&briefs, &store.status_note(id).unwrap()).unwrap(),
        0,
    );
    assert!(preamble.text.len() <= PREAMBLE_MAX_BYTES);
}

#[test]
fn a_status_activation_reads_and_posts_only_its_note() {
    let (store, id) = noted();
    for allowed in [
        "read --for flywheel",
        "query --schema",
        "query SELECT",
        "ticket show t-1",
        "job log 1",
        "stats speed",
        "stats pipeline",
        "activation restore",
        "post --from flywheel --to owner --kind post --work widgets-status --text x",
    ] {
        assert_eq!(refusal(&store, id, &command(allowed)), None, "{allowed}");
    }
    for refused in [
        "post --from flywheel --to owner --kind post --work yard-status --text x",
        "post --from flywheel --to owner --kind question --work widgets-status --text x",
        "post --from flywheel --ask switchyard --kind post --work widgets-status --text x",
        "post --from flywheel --to owner --kind post --text x",
        "status --note example/widgets",
        "unpark t-1",
        "ticket new --repo example/widgets --title x --summary x",
        "job stop t-1 --why x",
    ] {
        assert!(
            refusal(&store, id, &command(refused)).is_some(),
            "{refused}"
        );
    }
}
