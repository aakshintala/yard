//! Repo setting approvals exercised through the owning role's token.
use super::*;
use crate::store::{NewPost, NewReach, PostKind};

impl World {
    fn decide(&self, sender: &str, body: &str, major: bool, replaces: Option<i64>) -> i64 {
        let ticket = match replaces {
            Some(id) => self.store.post(id).unwrap().ticket.unwrap(),
            None => crate::store::testing::ticket(&self.store, "setting decision", &[]).id,
        };
        self.store
            .new_post_with(
                &NewPost {
                    sender: sender.into(),
                    addressee: Some(
                        if sender == "surveyor" {
                            "switchyard"
                        } else {
                            "surveyor"
                        }
                        .into(),
                    ),
                    kind: PostKind::Decision,
                    ticket: Some(ticket),
                    reply_to: None,
                    body: format!("Read at: none.\n{body}"),
                },
                &[],
                (None, None),
                Some(&NewReach {
                    major,
                    replaces,
                    ..NewReach::default()
                }),
            )
            .unwrap()
            .id
    }

    fn verdict(&self, id: i64, sender: &str, verdict: &str) -> i64 {
        self.store
            .new_post_with(
                &NewPost {
                    sender: sender.into(),
                    addressee: None,
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: Some(id),
                    body: format!("{verdict} P-{id}"),
                },
                &[],
                (None, None),
                None,
            )
            .unwrap()
            .id
    }

    fn approved(&self, key: &str, value: Option<&str>, decision: i64) -> Result<String, String> {
        let id = decision.to_string();
        let mut args = vec!["set", key];
        args.extend(match value {
            Some(value) => vec![value],
            None => vec!["--clear"],
        });
        args.extend(["--why", "approved change", "--decision", &id]);
        self.run(Some("flywheel"), &args)
    }

    fn approval(&self, key: &str, value: Option<&str>) -> i64 {
        let mut args = vec!["set", key];
        args.extend(match value {
            Some(value) => vec![value],
            None => vec!["--clear"],
        });
        args.push("--dry-run");
        let preview = self.run(Some("flywheel"), &args).unwrap();
        assert!(preview.contains("will need --decision"), "{preview}");
        let line = preview.lines().nth(1).unwrap();
        let id = self.decide("flywheel", &format!("  `{line}`  "), true, None);
        self.verdict(id, "surveyor", "RATIFIED");
        id
    }
}

#[test]
fn new_alone_keys_set_and_clear_at_next_use_without_touching_the_file() {
    for enforce in ["off", "warn", "on"] {
        let world = World::new(&format!("alone-{enforce}"), enforce);
        let file = std::fs::read(&world.path).unwrap();
        for (field, value) in [
            ("pull_requests.labels", "['review-me']"),
            ("split_lines", "456"),
            ("merge_method", "'merge'"),
            ("close_issue", "'never'"),
            ("file_flake_tickets", "false"),
            ("merge_skip_repeat", "true"),
            (
                "alert_workflows",
                "[{ workflow = 'nightly.yml', events = ['schedule'], jobs = ['tests'] }]",
            ),
        ] {
            let key = format!("{WIDGETS}.{field}");
            let before = world.widgets();
            world.set("flywheel", &key, value).unwrap();
            let after = world.widgets();
            match field {
                "pull_requests.labels" => assert_eq!(after.pull_requests.labels, ["review-me"]),
                "split_lines" => assert_eq!(after.split_lines, 456),
                "merge_method" => {
                    assert_eq!(after.merge_method, crate::ports::github::MergeMethod::Merge)
                }
                "close_issue" => assert_eq!(after.close_issue, crate::config::CloseIssue::Never),
                "file_flake_tickets" => assert!(!after.file_flake_tickets),
                "merge_skip_repeat" => assert!(after.merge_skip_repeat),
                "alert_workflows" => assert_eq!(after.alert_workflows[0].workflow, "nightly.yml"),
                _ => unreachable!(),
            }
            assert!(
                world
                    .approved(&key, Some(value), 1)
                    .unwrap_err()
                    .contains("needs no decision")
            );
            assert!(
                world
                    .set("switchyard", &key, value)
                    .unwrap_err()
                    .contains("chief's")
            );
            world.clear("flywheel", &key).unwrap();
            assert_eq!(world.widgets(), before);
            let events = world.store.setting_events().unwrap();
            assert!(events.last().unwrap().payload["decision"].is_null());
        }
        for value in ["false", "[{workflow='x', events=[]}]", "[{jobs=['x']}]"] {
            assert!(
                world
                    .set("flywheel", &format!("{WIDGETS}.alert_workflows"), value)
                    .is_err()
            );
        }
        assert_eq!(std::fs::read(&world.path).unwrap(), file);
    }
}

#[test]
fn deep_paths_additions_need_none_and_removals_need_approval_but_file_entries_stay() {
    let world = World::new("deep", "on");
    let key = format!("{WIDGETS}.deep_paths");
    // Give the file a required entry, then reload before changing overrides.
    let file = std::fs::read_to_string(&world.path).unwrap();
    let file = file
        .lines()
        .map(|line| {
            if line.starts_with("deep_paths = ") {
                "deep_paths = ['file/**']"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&world.path, &file).unwrap();
    world.run(None, &["config", "reload"]).unwrap();
    assert_eq!(world.widgets().deep_paths, ["file/**"]);
    world
        .set("flywheel", &key, "['file/**', 'added/**']")
        .unwrap();
    assert_eq!(world.widgets().deep_paths, ["file/**", "added/**"]);
    assert!(
        world
            .set("flywheel", &key, "['file/**']")
            .unwrap_err()
            .contains("--decision")
    );
    assert!(
        world
            .clear("flywheel", &key)
            .unwrap_err()
            .contains("--decision")
    );
    let rows = world.rows();
    for decision in [None, Some(1)] {
        let error = match decision {
            None => world.set("flywheel", &key, "['added/**']"),
            Some(id) => world.approved(&key, Some("['added/**']"), id),
        }
        .unwrap_err();
        assert!(error.contains("chief's"), "{error}");
        assert_eq!(world.rows(), rows);
    }
    let id = world.approval(&key, Some("['file/**']"));
    world.approved(&key, Some("['file/**']"), id).unwrap();
    world.clear("flywheel", &key).unwrap(); // Drops nothing in force.
    world
        .set("flywheel", &key, "['file/**', 'added/**']")
        .unwrap();
    let id = world.approval(&key, None);
    world.approved(&key, None, id).unwrap();
    assert_eq!(world.widgets().deep_paths, ["file/**"]);
    assert_eq!(std::fs::read_to_string(&world.path).unwrap(), file);
}

#[test]
fn every_draft_approval_refusal_writes_nothing_and_a_valid_post_applies() {
    for field in ["pull_requests.draft", "pull_requests.draft_checks"] {
        for enforce in ["off", "warn", "on"] {
            let world = World::new(&format!("draft-{field}-{enforce}"), enforce);
            let key = format!("{WIDGETS}.{field}");
            let value = if field.ends_with("draft") {
                "false"
            } else {
                "['build']"
            };
            let preview = world
                .run(Some("flywheel"), &["set", &key, value, "--dry-run"])
                .unwrap();
            let line = preview.lines().nth(1).unwrap();
            let before = world.store.setting_events().unwrap();
            assert!(
                world
                    .set("flywheel", &key, value)
                    .unwrap_err()
                    .contains("--decision")
            );
            for case in [
                "minor",
                "promoted minor",
                "other author",
                "unratified",
                "self ratified",
                "wrong ratifier",
                "objected",
                "replaced",
                "another value",
                "another key",
                "not whole line",
            ] {
                let body = match case {
                    "another value" => format!(
                        "{} = {}",
                        line.rsplit_once(" = ").unwrap().0,
                        if field.ends_with("draft") {
                            "true"
                        } else {
                            "[\"other\"]"
                        }
                    ),
                    "another key" => line.replace(field, "pull_requests.labels"),
                    "not whole line" => format!("approve {line}"),
                    _ => line.to_string(),
                };
                let author = if case == "other author" {
                    "switchyard"
                } else {
                    "flywheel"
                };
                let id = world.decide(
                    author,
                    &body,
                    !matches!(case, "minor" | "promoted minor"),
                    None,
                );
                if case != "unratified" && case != "minor" {
                    let ratification = world.verdict(id, "surveyor", "RATIFIED");
                    if case == "self ratified" {
                        world.store.set_sender(ratification, "flywheel");
                    }
                    if case == "wrong ratifier" {
                        world.store.set_sender(ratification, "switchyard");
                    }
                }
                if case == "objected" {
                    world.verdict(id, "switchyard", "OBJECTION");
                }
                if case == "replaced" {
                    world.decide("flywheel", line, false, Some(id));
                }
                let error = world.approved(&key, Some(value), id).unwrap_err();
                let expected = match case {
                    "minor" | "promoted minor" => "posted as major",
                    "other author" => "caller's own",
                    "unratified" => "not ratified",
                    "self ratified" | "wrong ratifier" => "ratifier",
                    "objected" => "standing objection",
                    "replaced" => "is replaced",
                    _ => "whole line",
                };
                assert!(error.contains(expected), "{field}: {case}: {error}");
                assert_eq!(world.rows(), 0, "{field}: {case}");
                assert_eq!(
                    world.store.setting_events().unwrap(),
                    before,
                    "{field}: {case}"
                );
            }
            let id = world.approval(&key, Some(value));
            world.approved(&key, Some(value), id).unwrap();
            let events = world.store.setting_events().unwrap();
            assert_eq!(events.last().unwrap().payload["decision"], id);
            let text = world.run(Some("flywheel"), &["settings"]).unwrap();
            assert!(text.contains(&format!("decision P-{id}")), "{text}");
            let response = world.server.answer_from(
                &Request {
                    command: crate::cli::Command::Settings,
                    stdin: String::new(),
                    token: Some("flywheel".into()),
                },
                actor::own_uid() + 1,
            );
            let Response::Ok(output) = response else {
                panic!("settings read failed");
            };
            let row = output.value["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["key"] == key)
                .unwrap();
            assert_eq!(row["set"]["decision"], id);
            let file = world.server.config.get();
            let json = crate::settings::operating(&file, &world.store).unwrap();
            let row = json.iter().find(|row| row["key"] == key).unwrap();
            assert_eq!(row["decision"], id);
            assert!(
                world
                    .approved(&key, Some(value), id)
                    .unwrap_err()
                    .contains("last change")
            );
            assert_eq!(world.store.setting_events().unwrap(), events);
            // A clear must be approved only if it changes what is in force.
            if field.ends_with("draft_checks") {
                assert!(
                    world
                        .clear("flywheel", &key)
                        .unwrap_err()
                        .contains("--decision")
                );
                let clear = world.approval(&key, None);
                world.approved(&key, None, clear).unwrap();
                assert!(world.approved(&key, Some(value), id).is_err());
            } else {
                world.clear("flywheel", &key).unwrap();
            }
        }
    }
}

#[test]
fn admin_needs_no_decision_and_an_unneeded_decision_is_refused_on_clear() {
    let world = World::new("admin-approval", "on");
    let key = format!("{WIDGETS}.pull_requests.draft_checks");
    world
        .run(None, &["set", &key, "['build']", "--why", "admin tuning"])
        .unwrap();
    assert_eq!(world.widgets().pull_requests.draft_checks, ["build"]);
    assert!(
        world
            .store
            .setting_events()
            .unwrap()
            .last()
            .unwrap()
            .payload["decision"]
            .is_null()
    );
    world
        .run(None, &["set", &key, "--clear", "--why", "restore"])
        .unwrap();
    assert!(world.widgets().pull_requests.draft_checks.is_empty());
    // The key is at the file's value, so a role's clear needs no decision.
    assert!(
        world
            .approved(&key, None, 1)
            .unwrap_err()
            .contains("needs no decision")
    );
    world.clear("flywheel", &key).unwrap();
}

#[test]
fn changing_and_clearing_draft_true_needs_a_decision() {
    let world = World::new("draft-true", "on");
    let checks = format!("{WIDGETS}.pull_requests.draft_checks");
    let draft = format!("{WIDGETS}.pull_requests.draft");
    let id = world.approval(&checks, Some("['build']"));
    world.approved(&checks, Some("['build']"), id).unwrap();
    let id = world.approval(&draft, Some("true"));
    world.approved(&draft, Some("true"), id).unwrap();
    assert!(world.widgets().pull_requests.draft);
    assert!(
        world
            .clear("flywheel", &draft)
            .unwrap_err()
            .contains("--decision")
    );
    let id = world.approval(&draft, None);
    world.approved(&draft, None, id).unwrap();
    assert!(!world.widgets().pull_requests.draft);
}
