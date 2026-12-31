//! Prevent public posts without the owner's exact approval, duplicate sends,
//! altered text and disclosure of the owner's personal credential.
use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::github::live::stub::{Stub, reply};
use crate::store::{NewPost, OWNER, PostKind};

const KEY: &str = "outside-test-secret-do-not-disclose";
const TEXT: &str = "\nAI-written by surveyor. Exact & # café.\r\n\n";

fn open(path: &Path) -> Store {
    let mut routing = crate::store::testing::team();
    routing.outside_posts = true;
    routing.starting.push("surveyor".into());
    routing.budgeted.push("surveyor".into());
    routing.activating.insert(
        "surveyor".into(),
        crate::store::Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_tokens_per_day: Some(10000),
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    Store::open(
        path,
        Arc::new(FakeClock::new(crate::types::Timestamp(1_000))),
    )
    .unwrap()
    .with_routing(routing)
}
fn ask(store: &Store, issue: bool) -> i64 {
    ask_repo(store, issue, "other/project")
}
fn ask_repo(store: &Store, issue: bool, repo: &str) -> i64 {
    ask_in(store, None, issue, repo)
}
fn ask_in(store: &Store, reply_to: Option<i64>, issue: bool, repo: &str) -> i64 {
    let draft = OutsideDraft {
        repo: repo.into(),
        login: "posting-owner".into(),
        title: (!issue).then(|| "Bug & café".into()),
        issue: issue.then_some(42),
        text: TEXT.into(),
        why: Some("Private explanation, never send".into()),
    };
    store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Question,
            ticket: None,
            reply_to,
            body: draft.question(),
        })
        .unwrap()
        .id
}
fn answer(store: &Store, root: i64, sender: &str, kind: PostKind, body: &str) {
    store
        .new_post(&NewPost {
            sender: sender.into(),
            addressee: None,
            kind,
            ticket: None,
            reply_to: Some(root),
            body: body.into(),
        })
        .unwrap();
}
fn bodies(store: &Store, root: i64) -> String {
    store
        .topic(root)
        .unwrap()
        .replies
        .iter()
        .map(|p| p.body.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn started(store: &Store, root: i64) -> usize {
    store
        .activations(None, None)
        .unwrap()
        .iter()
        .filter(|a| {
            a.role == "surveyor"
                && a.subject == format!("topic:{root}")
                && a.state == crate::store::ActivationState::Queued
        })
        .count()
}

#[test]
fn approved_issue_and_comment_send_exact_bytes_once_and_keep_the_key_out_of_records() {
    for issue in [false, true] {
        let path = crate::testing::temp_path("outside-exact.db");
        let store = open(&path);
        let root = ask(&store, issue);
        answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
        let endpoint = if issue {
            "/repos/other/project/issues/42/comments"
        } else {
            "/repos/other/project/issues"
        };
        let github = Stub::start(vec![
            reply("GET /user", 200, r#"{"login":"posting-owner"}"#),
            reply(
                &format!("POST {endpoint}"),
                201,
                if issue {
                    r#"{"html_url":"https://github.com/other/project/issues/42#issuecomment-123"}"#
                } else {
                    r#"{"html_url":"https://github.com/other/project/issues/42"}"#
                },
            ),
        ]);
        assert_eq!(started(&store, root), 0);
        sweep(&store, &github.url, Some(KEY)).unwrap();
        assert_eq!(started(&store, root), 1);
        let sent = github.sent();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].authorization, format!("Bearer {KEY}"));
        let body: serde_json::Value = serde_json::from_str(&sent[1].body).unwrap();
        assert_eq!(body["body"], TEXT);
        if !issue {
            assert_eq!(body["title"], "Bug & café")
        }
        assert!(!sent[1].body.contains("Private explanation"));
        let expected = if issue {
            "Posted as posting-owner: https://github.com/other/project/issues/42#issuecomment-123"
        } else {
            "Posted as posting-owner: https://github.com/other/project/issues/42"
        };
        assert!(bodies(&store, root).contains(expected));
        assert!(!bodies(&store, root).contains(KEY));
        assert!(
            store
                .github_calls(crate::types::Timestamp(0))
                .unwrap()
                .is_empty()
        );
        drop(store);
        let store = open(&path);
        recover(&store).unwrap();
        sweep(&store, &github.url, Some(KEY)).unwrap();
        assert_eq!(github.sent().len(), 2);
        assert_eq!(started(&store, root), 1);
    }
}

/// Of two drafts asked in one thread, **Post it** on the second sends that
/// one alone, once, and the first still waits.
#[test]
fn post_it_on_one_of_two_drafts_in_a_thread_sends_only_that_one() {
    let store = open(&crate::testing::temp_path("outside-inside.db"));
    let root = store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some("surveyor".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "The upstream bug.".into(),
        })
        .unwrap()
        .id;
    let first = ask_in(&store, Some(root), false, "other/project");
    let second = ask_in(&store, Some(root), true, "other/project");
    answer(&store, second, OWNER, PostKind::Answer, "A. Post it");
    let github = Stub::start(vec![
        reply("GET /user", 200, r#"{"login":"posting-owner"}"#),
        reply(
            "POST /repos/other/project/issues/42/comments",
            201,
            r#"{"html_url":"https://github.com/other/project/issues/42#issuecomment-123"}"#,
        ),
    ]);
    sweep(&store, &github.url, Some(KEY)).unwrap();
    sweep(&store, &github.url, Some(KEY)).unwrap();
    assert_eq!(github.sent().len(), 2);
    let topic = store.topic(root).unwrap();
    assert_eq!(topic.owed(OWNER).map(|p| p.id).collect::<Vec<_>>(), [first]);
}

#[test]
fn restart_after_committed_intent_warns_without_sending_or_claiming_again() {
    for after_send in [false, true] {
        let path = crate::testing::temp_path("outside-intent.db");
        let store = open(&path);
        let root = ask(&store, false);
        answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
        let draft = store.outside_claim(root).unwrap().unwrap();
        assert!(store.outside_claim(root).unwrap().is_none());
        let github = Stub::start(if after_send {
            vec![
                reply("GET /user", 200, r#"{"login":"posting-owner"}"#),
                reply(
                    "POST /repos/other/project/issues",
                    201,
                    r#"{"html_url":"https://github.com/other/project/issues/42"}"#,
                ),
            ]
        } else {
            vec![]
        });
        if after_send {
            assert!(deliver(&github.url, Some(KEY), &draft).starts_with("Posted as"))
        }
        // Drop before saving the result, including a successful remote post.
        drop(store);
        let store = open(&path);
        recover(&store).unwrap();
        recover(&store).unwrap();
        sweep(&store, &github.url, Some(KEY)).unwrap();
        assert_eq!(github.sent().len(), if after_send { 2 } else { 0 });
        assert_eq!(bodies(&store, root).matches(UNCERTAIN).count(), 1);
        assert_eq!(started(&store, root), 1);
    }
}

#[test]
fn other_answers_and_closed_questions_never_reach_github() {
    let path = crate::testing::temp_path("outside-provenance.db");
    let store = open(&path);
    let github = Stub::start(vec![]);
    for (sender, kind, text) in [
        (OWNER, PostKind::Answer, "B. Don't post"),
        (OWNER, PostKind::Post, "Post it"),
        (OWNER, PostKind::Post, "yes, but"),
        ("surveyor", PostKind::Answer, "A. Post it"),
    ] {
        let root = ask(&store, false);
        answer(&store, root, sender, kind, text);
    }
    let root = ask(&store, false);
    store.close_with_note(root, "A. Post it", &[]).unwrap();
    sweep(&store, &github.url, Some(KEY)).unwrap();
    assert!(github.sent().is_empty());
}

#[test]
fn missing_rejected_wrong_login_refused_and_uncertain_results_are_honest_and_never_retried() {
    for issue in [false, true] {
        for case in [
            "missing",
            "rejected",
            "post rejected",
            "forbidden",
            "bad success",
            "wrong login",
            "refused",
            "uncertain",
            "server error",
            "redirect",
        ] {
            let path = crate::testing::temp_path("outside-result.db");
            let store = open(&path);
            let root = ask(&store, issue);
            answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
            let endpoint = if issue {
                "POST /repos/other/project/issues/42/comments"
            } else {
                "POST /repos/other/project/issues"
            };
            let mut script = vec![reply("GET /user", 200, r#"{"login":"posting-owner"}"#)];
            match case {
                "missing" => script.clear(),
                "rejected" => {
                    script = vec![reply(
                        "GET /user",
                        401,
                        &format!(r#"{{"message":"{KEY}"}}"#),
                    )]
                }
                "wrong login" => {
                    script = vec![reply("GET /user", 200, r#"{"login":"someone-else"}"#)]
                }
                "refused" => script.push(reply(
                    endpoint,
                    422,
                    &format!(r#"{{"message":"invalid {KEY}"}}"#),
                )),
                "post rejected" | "forbidden" => script.push(reply(
                    endpoint,
                    if case == "forbidden" { 403 } else { 401 },
                    &format!(r#"{{"message":"invalid {KEY}"}}"#),
                )),
                "bad success" => script.push(reply(
                    endpoint,
                    201,
                    r#"{"html_url":"https://github.com/other/project/issues/not-an-issue"}"#,
                )),
                "uncertain" => script.push(reply(endpoint, 201, "{}").cut()),
                "server error" => script.push(reply(endpoint, 500, "{}")),
                "redirect" => script.push(
                    reply(endpoint, 307, "{}").header("location", "https://github.com/elsewhere"),
                ),
                _ => unreachable!(),
            }
            let github = Stub::start(script);
            sweep(&store, &github.url, (case != "missing").then_some(KEY)).unwrap();
            let result = bodies(&store, root);
            assert!(!result.contains(KEY), "{case}: {result}");
            if matches!(
                case,
                "uncertain" | "server error" | "redirect" | "bad success"
            ) {
                assert!(result.contains(UNCERTAIN), "{result}");
            } else {
                assert!(result.contains("Nothing has been posted"), "{result}");
            }
            if matches!(case, "missing" | "rejected" | "post rejected" | "forbidden") {
                if issue {
                    assert!(result.contains(TEXT))
                } else {
                    assert!(result.contains("/issues/new?title="))
                }
            }
            if matches!(case, "refused" | "post rejected" | "forbidden") {
                assert!(result.contains("invalid [credential]"))
            }
            let count = github.sent().len();
            recover(&store).unwrap();
            sweep(&store, &github.url, Some(KEY)).unwrap();
            assert_eq!(github.sent().len(), count);
            assert_eq!(started(&store, root), 1);
        }
    }
}

#[test]
fn legacy_manual_asks_and_repositories_added_after_approval_do_not_post() {
    let path = crate::testing::temp_path("outside-legacy.db");
    let store = open(&path);
    let legacy = ask(&store, false);
    // Model a question persisted by the preceding release, not an edit API.
    let old = store.post(legacy).unwrap().body.replace(
        "Post this exact draft once if the optional owner key is available; otherwise prepare the manual GitHub link or text to paste.",
        "Prepare the manual GitHub link or text to paste. Nothing is posted automatically.");
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE posts SET body = ?1 WHERE id = ?2",
            rusqlite::params![old, legacy],
        )
        .unwrap();
    answer(&store, legacy, OWNER, PostKind::Answer, "A. Post it");
    assert!(bodies(&store, legacy).contains("Nothing has been posted"));
    let root = ask(&store, false);
    answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
    let mut routing = crate::store::testing::team();
    routing.outside_posts = true;
    routing
        .repo_roles
        .insert("OTHER/PROJECT".into(), "surveyor".into());
    let store = store.with_routing(routing);
    let github = Stub::start(vec![]);
    sweep(&store, &github.url, Some(KEY)).unwrap();
    assert!(github.sent().is_empty());
    assert!(bodies(&store, root).contains("now configured in yard"));
}

#[test]
fn canonical_repository_casing_reports_the_link_but_other_destinations_stay_uncertain() {
    for (repo, issue, url, accepted) in [
        (
            "Other/Project",
            false,
            "https://github.com/other/project/issues/42",
            true,
        ),
        (
            "other/project",
            false,
            "https://github.com/Other/Project/issues/42",
            true,
        ),
        (
            "Other/Project",
            true,
            "https://github.com/other/project/issues/42#issuecomment-123",
            true,
        ),
        (
            "other/project",
            true,
            "https://github.com/Other/Project/issues/42#issuecomment-123",
            true,
        ),
        (
            "Other/Project",
            true,
            "https://github.com/other/project/issues/41#issuecomment-123",
            false,
        ),
        (
            "Other/Project",
            false,
            "https://github.com/other/project/ISSUES/42",
            false,
        ),
        (
            "Other/Project",
            false,
            "https://github.com/someone/project/issues/42",
            false,
        ),
    ] {
        let path = crate::testing::temp_path("outside-canonical.db");
        let store = open(&path);
        let root = ask_repo(&store, issue, repo);
        answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
        let endpoint = if issue {
            format!("POST /repos/{repo}/issues/42/comments")
        } else {
            format!("POST /repos/{repo}/issues")
        };
        let github = Stub::start(vec![
            reply("GET /user", 200, r#"{"login":"posting-owner"}"#),
            reply(
                &endpoint,
                201,
                &serde_json::json!({"html_url":url}).to_string(),
            ),
        ]);
        tick(&store, &github.url, Some(KEY)).unwrap();
        let result = bodies(&store, root);
        if accepted {
            assert!(
                result.contains(&format!("Posted as posting-owner: {url}")),
                "{result}"
            );
            assert!(!result.contains(UNCERTAIN));
        } else {
            assert!(result.contains(UNCERTAIN), "{result}");
        }
        assert_eq!(started(&store, root), 1);
    }
}

#[test]
fn store_errors_do_not_stop_later_drafts_or_retry_an_uncertain_send() {
    use std::cell::Cell;
    let path = crate::testing::temp_path("outside-store-errors.db");
    let store = open(&path);
    let root = ask(&store, false);
    answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
    let conn = rusqlite::Connection::open(&path).unwrap();
    // Fail the result transaction after a successful remote send, then fail
    // its recovery once as well. Neither failure may cause another send.
    conn.execute_batch(
        "CREATE TRIGGER outside_result_failure BEFORE INSERT ON posts
        WHEN NEW.sender = 'yardd' AND NEW.kind = 'post'
        BEGIN SELECT RAISE(ABORT, 'temporary store failure'); END;",
    )
    .unwrap();
    let github = Stub::start(vec![
        reply("GET /user", 200, r#"{"login":"posting-owner"}"#),
        reply(
            "POST /repos/other/project/issues",
            201,
            r#"{"html_url":"https://github.com/other/project/issues/42"}"#,
        ),
        reply("GET /user", 200, r#"{"login":"posting-owner"}"#),
        reply(
            "POST /repos/other/project/issues",
            201,
            r#"{"html_url":"https://github.com/other/project/issues/43"}"#,
        ),
    ]);
    let unavailable = crate::testing::temp_path("outside-unavailable-db");
    std::fs::create_dir_all(&unavailable).unwrap();
    let pass = Cell::new(0);
    let later = Cell::new(None);
    run(
        || {
            if pass.get() == 0 {
                // An unopenable store on the first pass must not kill the sender.
                Store::open(&unavailable, Arc::new(SystemClock)).map(|_| ())
            } else {
                tick(&store, &github.url, Some(KEY))
            }
        },
        || {
            let next = pass.get() + 1;
            pass.set(next);
            if next == 3 {
                conn.execute_batch("DROP TRIGGER outside_result_failure;")
                    .unwrap();
                let root = ask(&store, false);
                answer(&store, root, OWNER, PostKind::Answer, "A. Post it");
                later.set(Some(root));
            }
            next < 4
        },
    );
    assert_eq!(pass.get(), 4);
    assert_eq!(
        github.lines(),
        [
            "GET /user",
            "POST /repos/other/project/issues",
            "GET /user",
            "POST /repos/other/project/issues"
        ]
    );
    assert_eq!(bodies(&store, root).matches(UNCERTAIN).count(), 1);
    assert_eq!(started(&store, root), 1);
    let later = later.get().unwrap();
    assert!(
        bodies(&store, later)
            .contains("Posted as posting-owner: https://github.com/other/project/issues/43")
    );
    assert_eq!(started(&store, later), 1);
    tick(&store, &github.url, Some(KEY)).unwrap();
    assert_eq!(github.sent().len(), 4);
}

#[test]
fn optional_credential_loading_accepts_absence_and_sentinel_without_exposing_contents() {
    let dir = crate::testing::temp_path("outside-credentials");
    std::fs::create_dir_all(&dir).unwrap();
    let text = crate::config::testing::full("yard.db")
        + "\n[github.outside]\nkey_credential = \"outside.token\"\n";
    let config = Config::parse(&text, &dir).unwrap();
    assert!(key_in(&config, None).is_none());
    assert!(key_in(&config, Some(&dir)).is_none());
    std::fs::write(dir.join("outside.token"), "not-connected\n").unwrap();
    assert!(
        super::super::daemon::load_keys_in(&config, Some(&dir))
            .unwrap()
            .is_empty()
    );
    std::fs::write(dir.join("outside.token"), format!("{KEY}\n")).unwrap();
    assert_eq!(
        super::super::daemon::load_keys_in(&config, Some(&dir)).unwrap(),
        ["outside"]
    );
    assert_eq!(key_in(&config, Some(&dir)).as_deref(), Some(KEY));
    for name in ["../outside.token", ".", "..", ""] {
        assert!(Config::parse(&text.replace("outside.token", name), &dir).is_err());
    }
}
