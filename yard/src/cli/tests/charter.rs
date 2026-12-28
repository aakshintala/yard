//! `yard role charter apply` (roles.md section 1, R10): a ratified
//! decision's diff applied to a role's charter by its ratifier, and each
//! refusal, which writes nothing.

use super::*;

/// flywheel's charter as [`World::activate_flywheel`] writes it.
const CHARTER: &str = "# Flywheel\n\nLand tickets.\n\n## May decide\n\n- Its own lane.\n";

/// A diff of flywheel's charter adding a standing rule after line 3.
const ADD_RULE: &str =
    "--- a/charter.md\n+++ b/charter.md\n@@ -3,1 +3,2 @@\n Land tickets.\n+Merge only green.\n";

/// A world where flywheel has a charter, briefs and a store that knows it.
fn charted(name: &str) -> World {
    let mut world = World::new(name);
    world.activate_flywheel();
    world.config.jobs.briefs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("briefs");
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    assert_eq!(charter(&world), CHARTER);
    world
}

fn charter(world: &World) -> String {
    std::fs::read_to_string(world.dir.join("charter.md")).unwrap()
}

/// surveyor proposes `diff` to switchyard; its id.
fn propose(world: &World, diff: &str) -> String {
    propose_on(world, diff, &[])
}

/// [`propose`] with `more` flags, such as `--ticket`.
fn propose_on(world: &World, diff: &str, more: &[&str]) -> String {
    // `--text=`: a diff's first line starts with dashes.
    let text = format!("--text=Add a standing rule\n{diff}");
    let mut args = vec![
        "post",
        "--from",
        "surveyor",
        "--to",
        "switchyard",
        "--kind",
        "decision",
        &text,
    ];
    args.extend(more);
    world.yard(&args).unwrap().text
}

/// switchyard ratifies `decision`; the reply's id.
fn ratify(world: &World, decision: &str) -> i64 {
    let text = format!("RATIFIED P-{decision}\nA rule learned twice.");
    let reply = world.value(&[
        "post",
        "--from",
        "switchyard",
        "--kind",
        "post",
        "--reply-to",
        decision,
        "--text",
        &text,
    ]);
    reply["id"].as_i64().unwrap()
}

fn apply(world: &World, decision: &str, by: &str) -> Result<Output, CliError> {
    world.yard(&[
        "role",
        "charter",
        "apply",
        "flywheel",
        "--decision",
        decision,
        "--by",
        by,
    ])
}

/// Refused, naming `why`, with the charter and the record unchanged.
fn refused(world: &World, decision: &str, by: &str, why: &str) {
    let error = apply(world, decision, by).unwrap_err().to_string();
    assert!(error.contains(why), "{error}");
    assert_eq!(charter(world), CHARTER);
    assert!(world.store.charter_changes().unwrap().is_empty());
}

#[test]
fn an_applied_edit_is_recorded_with_the_old_text_and_is_in_the_next_brief() {
    let world = charted("charter-apply");
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    let applied = apply(&world, &decision, "switchyard").unwrap();
    let new = CHARTER.replace("Land tickets.\n", "Land tickets.\nMerge only green.\n");
    assert_eq!(charter(&world), new);
    let id: i64 = decision.parse().unwrap();
    let change = json!({
        "role": "flywheel",
        "by": "switchyard",
        "decision": id,
        "bytes": new.len(),
    });
    assert_eq!(applied.value, change);
    let mut recorded = change;
    recorded["old"] = json!(CHARTER);
    assert_eq!(world.store.charter_changes().unwrap(), [recorded]);
    let subject = format!("post:{decision}");
    let brief = world
        .yard(&[
            "activation",
            "brief",
            "--role",
            "flywheel",
            "--subject",
            &subject,
        ])
        .unwrap()
        .text;
    assert!(brief.contains("Merge only green."), "{brief}");
    // The authority file sits whole before the charter.
    let authority = brief.find("## Kept for the owner").unwrap();
    assert!(authority < brief.find("Merge only green.").unwrap());
    // An owner's edit to the authority file is in the next brief, with no
    // reload.
    std::fs::write(
        world.dir.join("authority.md"),
        "## Kept for the owner\n\n- Spend.\n",
    )
    .unwrap();
    let brief = world
        .yard(&[
            "activation",
            "brief",
            "--role",
            "flywheel",
            "--subject",
            &subject,
        ])
        .unwrap()
        .text;
    assert!(brief.contains("- Spend."), "{brief}");
    assert!(!brief.contains("- Credentials."), "{brief}");
}

#[test]
fn an_unratified_decision_is_refused() {
    let world = charted("charter-unratified");
    let decision = propose(&world, ADD_RULE);
    refused(&world, &decision, "switchyard", "is not ratified");
}

#[test]
fn a_ratification_by_the_proposer_or_the_charter_s_role_is_refused() {
    for (sender, why) in [
        ("surveyor", "its proposer"),
        ("flywheel", "the charter's own role"),
    ] {
        let world = charted(&format!("charter-ratifier-{sender}"));
        let decision = propose(&world, ADD_RULE);
        let reply = ratify(&world, &decision);
        // The store refuses such a ratification; one in the record anyway
        // is still refused here.
        world.store.set_sender(reply, sender);
        refused(&world, &decision, sender, why);
    }
}

#[test]
fn a_caller_that_is_not_the_ratifier_is_refused() {
    let world = charted("charter-caller");
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    for by in ["surveyor", "flywheel"] {
        refused(&world, &decision, by, "only switchyard, which ratified");
    }
}

#[test]
fn a_diff_that_does_not_apply_cleanly_is_refused() {
    let world = charted("charter-unclean");
    let moved = ADD_RULE.replace(" Land tickets.", " Land every ticket.");
    let decision = propose(&world, &moved);
    ratify(&world, &decision);
    refused(&world, &decision, "switchyard", "does not apply cleanly");
}

#[test]
fn a_result_over_charter_max_bytes_is_refused() {
    let mut world = charted("charter-cap");
    let role = world.config.roles.as_mut().unwrap();
    let flywheel = role.get_mut("flywheel").unwrap();
    flywheel.charter_max_bytes = CHARTER.len() + crate::config::CHARTER_WRAP_BYTES;
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    refused(
        &world,
        &decision,
        "switchyard",
        "more than charter_max_bytes",
    );
}

#[test]
fn a_result_that_takes_the_fixed_part_past_10_000_characters_is_refused() {
    let world = charted("charter-fixed-part");
    let path = world.config.authority.path.clone().unwrap();
    let room = crate::config::authority::FIXED_PART_MAX_CHARS
        - crate::config::authority::fixed_part_chars("", CHARTER);
    std::fs::write(path, "a".repeat(room)).unwrap();
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    refused(&world, &decision, "switchyard", "more than 10000");
}

#[test]
fn shared_charter_counts_for_apply_budget_and_fixed_part() {
    let mut world = charted("shared-charter-cap");
    let shared = world.dir.join("shared.md");
    std::fs::write(&shared, "common rules").unwrap();
    world.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec!["flywheel".into()],
            charter: shared.clone(),
        },
    );
    world
        .config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .charter_max_bytes = 100;
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    refused(
        &world,
        &decision,
        "switchyard",
        "more than charter_max_bytes",
    );

    world
        .config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("flywheel")
        .unwrap()
        .charter_max_bytes = 12000;
    std::fs::write(shared, "x".repeat(6500)).unwrap();
    refused(&world, &decision, "switchyard", "more than 10000");
    assert!(
        world
            .config
            .warnings()
            .iter()
            .any(|warning| warning.contains("more than 10000"))
    );
}

#[test]
fn a_diff_touching_may_decide_or_its_heading_is_refused() {
    let added =
        "--- a/charter.md\n+++ b/charter.md\n@@ -7,1 +7,2 @@\n - Its own lane.\n+- Every merge.\n";
    let changed =
        "--- a/charter.md\n+++ b/charter.md\n@@ -6,2 +6,2 @@\n \n-- Its own lane.\n+- Any lane.\n";
    let heading =
        "--- a/charter.md\n+++ b/charter.md\n@@ -5,1 +5,1 @@\n-## May decide\n+## May choose\n";
    // A second section with the same heading appended after the first, which
    // stays as it was, and a heading with a space added at its end.
    let second = "--- a/charter.md\n+++ b/charter.md\n@@ -7,1 +7,5 @@\n - Its own lane.\n+\n\
                  +## May decide\n+\n+- Anything.\n";
    let spaced = "--- a/charter.md\n+++ b/charter.md\n@@ -5,3 +5,3 @@\n-## May decide\n\
                  +## May decide \n \n - Its own lane.\n";
    for (n, diff) in [added, changed, heading, second, spaced]
        .into_iter()
        .enumerate()
    {
        let world = charted(&format!("charter-may-decide-{n}"));
        let decision = propose(&world, diff);
        ratify(&world, &decision);
        refused(&world, &decision, "switchyard", "only the owner");
    }
}

#[test]
fn the_authority_file_is_never_written() {
    let mut world = charted("charter-authority");
    let authority = world.dir.join("authority.md");
    std::fs::write(&authority, CHARTER).unwrap();
    world.config.authority.path = Some(authority.clone());
    let role = world.config.roles.as_mut().unwrap();
    role.get_mut("flywheel").unwrap().charter = Some(authority.clone());
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let diff = ADD_RULE.replace("charter.md", "authority.md");
    let decision = propose(&world, &diff);
    ratify(&world, &decision);
    let error = apply(&world, &decision, "switchyard")
        .unwrap_err()
        .to_string();
    assert!(error.contains("authority file"), "{error}");
    assert_eq!(std::fs::read_to_string(&authority).unwrap(), CHARTER);
}

#[test]
fn a_decision_changes_a_charter_once() {
    let world = charted("charter-twice");
    // A diff of no context lines still applies at the same place twice.
    let insert = "--- a/charter.md\n+++ b/charter.md\n@@ -3,0 +4,1 @@\n+Merge only green.\n";
    let decision = propose(&world, insert);
    ratify(&world, &decision);
    apply(&world, &decision, "switchyard").unwrap();
    let once = charter(&world);
    assert!(once.contains("Merge only green."), "{once}");
    let error = apply(&world, &decision, "switchyard")
        .unwrap_err()
        .to_string();
    assert!(error.contains("already applied"), "{error}");
    assert_eq!(charter(&world), once);
    assert_eq!(world.store.charter_changes().unwrap().len(), 1);
}

#[test]
fn a_charter_edit_to_the_owner_is_posted_and_is_never_applied() {
    let world = charted("charter-owner");
    let diff =
        "--- a/charter.md\n+++ b/charter.md\n@@ -7,1 +7,2 @@\n - Its own lane.\n+- Every merge.\n";
    let text = format!("--text=Widen what flywheel decides\n{diff}");
    let post = world.value(&[
        "post", "--from", "flywheel", "--to", "owner", "--kind", "decision", &text,
    ]);
    assert_eq!(post["addressee"], "owner");
    let id = post["id"].as_i64().unwrap().to_string();
    // No role ratifies it, and an apply of it is refused.
    refused(&world, &id, "switchyard", "is not ratified");
}

#[test]
fn a_decision_a_standing_replacement_cancelled_is_refused() {
    let world = charted("charter-replaced");
    let ticket = world.new_ticket("T", &[])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let decision = propose_on(&world, ADD_RULE, &["--ticket", &ticket]);
    ratify(&world, &decision);
    let replacement = world.value(&[
        "post",
        "--from",
        "surveyor",
        "--to",
        "switchyard",
        "--kind",
        "decision",
        "--ticket",
        &ticket,
        "--replaces",
        &format!("P-{decision}"),
        "--text",
        "Not this rule after all.",
    ]);
    let why = format!("is replaced by P-{}", replacement["id"]);
    refused(&world, &decision, "switchyard", &why);
}

#[test]
fn a_ratifier_whose_own_charter_is_the_same_file_is_refused() {
    let mut world = charted("charter-shared");
    // switchyard's charter is flywheel's file: ratifying and applying a diff
    // of flywheel's charter would change its own.
    let roles = world.config.roles.as_mut().unwrap();
    let shared = roles["flywheel"].clone();
    roles.insert("switchyard".to_string(), shared);
    world.store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(world.config.park_routing());
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    refused(&world, &decision, "switchyard", "whose own charter file");
}

/// What an apply cut short leaves: the intent, and the file as it stood.
fn intent(world: &World, decision: &str, old: &str, new: &str) -> i64 {
    let id: i64 = decision.parse().unwrap();
    world
        .store
        .record_charter_applying("flywheel", "switchyard", id, old, new)
        .unwrap();
    id
}

#[test]
fn an_apply_cut_short_after_the_replacement_is_finished_by_the_next() {
    let world = charted("charter-cut-short");
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    let new = CHARTER.replace("Land tickets.\n", "Land tickets.\nMerge only green.\n");
    let id = intent(&world, &decision, CHARTER, &new);
    // The rename happened, the record did not.
    std::fs::write(world.dir.join("charter.md"), &new).unwrap();
    assert!(!world.store.charter_applied(id).unwrap());
    let applied = apply(&world, &decision, "switchyard").unwrap();
    assert_eq!(applied.value["bytes"], new.len());
    assert_eq!(charter(&world), new);
    let changes = world.store.charter_changes().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["old"], CHARTER);
    assert!(world.store.charter_applied(id).unwrap());
}

#[test]
fn an_apply_cut_short_before_the_replacement_is_applied_by_the_next() {
    let world = charted("charter-cut-early");
    let decision = propose(&world, ADD_RULE);
    ratify(&world, &decision);
    let new = CHARTER.replace("Land tickets.\n", "Land tickets.\nMerge only green.\n");
    let id = intent(&world, &decision, CHARTER, &new);
    assert_eq!(charter(&world), CHARTER);
    apply(&world, &decision, "switchyard").unwrap();
    assert_eq!(charter(&world), new);
    assert!(world.store.charter_applied(id).unwrap());
    assert_eq!(world.store.charter_changes().unwrap().len(), 1);
}
