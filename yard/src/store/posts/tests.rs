use super::*;
use crate::store::testing::{store, ticket};

fn post(sender: &str, addressee: &str, kind: PostKind, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(addressee.to_string()),
        kind,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn reply(sender: &str, reply_to: i64, body: &str) -> NewPost {
    NewPost {
        addressee: None,
        reply_to: Some(reply_to),
        ..post(sender, "all", PostKind::Post, body)
    }
}

fn answer(sender: &str, reply_to: i64, body: &str) -> NewPost {
    NewPost {
        kind: PostKind::Answer,
        ..reply(sender, reply_to, body)
    }
}

fn filter(addressee: &str) -> PostFilter<'_> {
    PostFilter {
        addressee,
        after: 0,
        kind: None,
        open_questions: false,
    }
}

#[test]
fn passes_racing_for_one_key_write_one_owner_alert() {
    use crate::values::clock::SystemClock;
    use std::sync::Arc;
    let path = crate::store::testing::temp_path("alert-race.db");
    let _ = std::fs::remove_file(&path);
    let ticket = {
        let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
        store
            .new_ticket(&crate::store::NewTicket {
                github_issue: None,
                repo: "example/yard".to_string(),
                title: "t".to_string(),
                body: "b".to_string(),
                kind: crate::store::TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: crate::values::ids::Tier::Normal,
            })
            .unwrap()
            .id
    };
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (path, barrier) = (path.clone(), barrier.clone());
            std::thread::spawn(move || {
                let store = Store::open(&path, Arc::new(SystemClock)).unwrap();
                barrier.wait();
                store
                    .alert_owner_once(Some(ticket), "head abc", "red head abc")
                    .unwrap()
            })
        })
        .collect();
    let wrote = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .filter(|wrote| *wrote)
        .count();
    assert_eq!(wrote, 1);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[test]
fn a_post_is_numbered_and_read_back_oldest_first_for_its_addressee_and_all() {
    let (store, _) = store();
    let first = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "one"))
        .unwrap();
    let second = store
        .new_post(&post("owner", "all", PostKind::Alert, "two"))
        .unwrap();
    store
        .new_post(&post("owner", "flywheel", PostKind::Post, "three"))
        .unwrap();
    assert_eq!((first.id, second.id), (1, 2));
    let for_surveyor = store.read_posts(&filter("surveyor")).unwrap();
    assert_eq!(for_surveyor, vec![first.clone(), second.clone()]);
    let after_one = PostFilter {
        after: 1,
        ..filter("surveyor")
    };
    assert_eq!(store.read_posts(&after_one).unwrap(), vec![second]);
    let notes = PostFilter {
        kind: Some(PostKind::Post),
        ..filter("surveyor")
    };
    assert_eq!(store.read_posts(&notes).unwrap(), vec![first]);
}

#[test]
fn a_stored_body_is_kept_exactly_as_given() {
    let (store, _) = store();
    let body = "  two lines\nand a tab\there \n";
    let made = store
        .new_post(&post("owner", "all", PostKind::Post, body))
        .unwrap();
    assert_eq!(store.post(made.id).unwrap().body, body);
}

#[test]
fn a_post_can_name_a_ticket_and_an_unknown_one_is_refused() {
    let (store, _) = store();
    let t = ticket(&store, "one", &[]).id;
    let about = NewPost {
        ticket: Some(t),
        ..post("owner", "all", PostKind::Post, "done")
    };
    assert_eq!(store.new_post(&about).unwrap().ticket, Some(t));
    let missing = NewPost {
        ticket: Some(TicketId(99)),
        ..post("owner", "all", PostKind::Post, "done")
    };
    assert!(matches!(
        store.new_post(&missing),
        Err(StoreError::NoTicket(TicketId(99)))
    ));
    assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
}

#[test]
fn a_reply_cannot_claim_another_threads_ticket() {
    let (store, _) = store();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    let root = store
        .new_post(&NewPost {
            ticket: Some(first),
            ..post("owner", "all", PostKind::Post, "root")
        })
        .unwrap();
    let result = store.new_post(&NewPost {
        ticket: Some(second),
        ..reply("owner", root.id, "reply")
    });
    assert!(result.is_err(), "mismatched reply was accepted: {result:?}");
    let error = result.unwrap_err().to_string();
    assert!(error.contains(&first.to_string()), "{error}");
    assert!(error.contains(&second.to_string()), "{error}");
    assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
}

#[test]
fn a_reply_can_name_its_roots_ticket_or_omit_it() {
    let (store, _) = store();
    let first = ticket(&store, "first", &[]).id;
    let second = ticket(&store, "second", &[]).id;
    let root = store
        .new_post(&NewPost {
            ticket: Some(first),
            ..post("owner", "all", PostKind::Post, "root")
        })
        .unwrap();
    let matching = store
        .new_post(&NewPost {
            ticket: Some(first),
            ..reply("owner", root.id, "matching")
        })
        .unwrap();
    assert_eq!(matching.ticket, Some(first));
    assert_eq!(matching.topic, Some(root.id));
    let omitted = store
        .new_post(&reply("owner", matching.id, "omitted"))
        .unwrap();
    assert_eq!(omitted.ticket, None);
    assert_eq!(omitted.topic, Some(root.id));
    let error = store
        .new_post(&NewPost {
            ticket: Some(second),
            ..reply("owner", omitted.id, "nested mismatch")
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains(&first.to_string()), "{error}");
    assert!(error.contains(&second.to_string()), "{error}");
}

#[test]
fn a_reply_cannot_add_a_ticket_to_a_thread_without_one() {
    let (store, _) = store();
    let t = ticket(&store, "first", &[]).id;
    let root = store
        .new_post(&post("owner", "all", PostKind::Post, "root"))
        .unwrap();
    let error = store
        .new_post(&NewPost {
            ticket: Some(t),
            ..reply("owner", root.id, "mismatch")
        })
        .unwrap_err()
        .to_string();
    assert!(error.contains(&t.to_string()), "{error}");
    assert!(error.contains("no ticket"), "{error}");
}

#[test]
fn names_must_be_lowercase_words_and_all_cannot_send() {
    let (store, _) = store();
    for bad in ["", "Owner", "1st", "-x", "_x", "a b", "lane t-12"] {
        assert!(
            matches!(
                store.new_post(&post("owner", bad, PostKind::Post, "x")),
                Err(StoreError::BadName(_))
            ),
            "addressee {bad:?}"
        );
        assert!(
            matches!(
                store.new_post(&post(bad, "all", PostKind::Post, "x")),
                Err(StoreError::BadName(_))
            ),
            "sender {bad:?}"
        );
    }
    // A configured role may have an underscore: it can be written to.
    store
        .new_post(&post("owner", "triage_ops", PostKind::Post, "x"))
        .unwrap();
    assert!(matches!(
        store.new_post(&post("all", "owner", PostKind::Post, "x")),
        Err(StoreError::ReservedSender)
    ));
    assert!(
        store
            .new_post(&post("lane-t-12", "all", PostKind::Post, "x"))
            .is_ok()
    );
    assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
}

#[test]
fn a_blank_body_is_refused_and_a_body_with_text_is_not_trimmed() {
    let (store, _) = store();
    for blank in ["", "   ", "\n\t \r\n"] {
        assert!(matches!(
            store.new_post(&post("owner", "all", PostKind::Post, blank)),
            Err(StoreError::BlankPost)
        ));
    }
    assert!(store.read_posts(&filter("all")).unwrap().is_empty());
}

#[test]
fn an_answer_replies_to_a_question_and_nothing_else_is_refused() {
    let (store, _) = store();
    let note = store
        .new_post(&post("owner", "all", PostKind::Post, "a note"))
        .unwrap();
    let question = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    let answer = |reply_to: Option<i64>| NewPost {
        reply_to,
        ..post("owner", "surveyor", PostKind::Answer, "normal")
    };
    assert!(matches!(
        store.new_post(&answer(None)),
        Err(StoreError::AnswerWithoutQuestion)
    ));
    assert!(matches!(
        store.new_post(&answer(Some(note.id))),
        Err(StoreError::NotAQuestion(id)) if id == note.id
    ));
    assert!(matches!(
        store.new_post(&answer(Some(99))),
        Err(StoreError::NoPost(99))
    ));
    let replied = store.new_post(&answer(Some(question.id))).unwrap();
    assert_eq!(replied.reply_to, Some(question.id));
    let reply_to_note = NewPost {
        addressee: None,
        reply_to: Some(note.id),
        ..post("surveyor", "all", PostKind::Post, "re the note")
    };
    assert_eq!(
        store.new_post(&reply_to_note).unwrap().reply_to,
        Some(note.id)
    );
    assert!(matches!(
        store.new_post(&NewPost {
            reply_to: Some(99),
            ..post("owner", "all", PostKind::Post, "x")
        }),
        Err(StoreError::NoPost(99))
    ));
    // Only the two posts addressed to all were written; the refused ones left no row.
    assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 2);
}

#[test]
fn a_post_body_headline_and_title_are_redacted_on_write() {
    let (store, _) = store();
    let store = store.with_redactor(Known::new(
        vec!["ghp_loadedsecret1234".to_string()],
        None,
        vec!["lane-host".to_string()],
    ));
    let key = format!("sk-ant-{}", "a1B2".repeat(8));
    let leak = format!("yard on acme/app: {key} in /Users/someone/notes on LANE-HOST");
    let leak = leak.as_str();
    let clean = "yard on acme/app: [secret removed] in ~/notes on [host]";
    let note = store
        .new_post(&post("owner", "all", PostKind::Post, leak))
        .unwrap();
    assert_eq!(note.body, clean);
    assert_eq!(store.post(note.id).unwrap().body, clean);
    let headed = store
        .new_post_headed(
            &post("surveyor", "owner", PostKind::Post, "body"),
            &[],
            leak,
        )
        .unwrap();
    assert_eq!(store.post(headed.id).unwrap().headline(), clean);
    let question = serde_json::json!({
        "topic": "yard", "keep_list": false, "title": leak, "context": [],
        "options": [], "recommendation": "r",
    });
    let asked = store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Question,
            &question.to_string(),
        ))
        .unwrap();
    let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
    assert_eq!(stored.title, clean);
    assert_eq!(store.post(asked.id).unwrap().headline(), clean);
}

#[test]
fn a_renamed_title_is_redacted_like_a_post() {
    let (store, _) = store();
    let store = store.with_redactor(Known::new(
        vec!["ghp_loadedsecret1234".to_string()],
        None,
        vec![],
    ));
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Post, "hi"))
        .unwrap();
    store
        .rename_topic(root.id, "owner", "token ghp_loadedsecret1234 here")
        .unwrap();
    assert_eq!(
        store.topic(root.id).unwrap().title(),
        "token [secret removed] here"
    );
}

fn question_json(title: &str, context: &str) -> String {
    serde_json::json!({
        "topic": "yard", "keep_list": false, "title": title, "context": [context],
        "options": [{"key": "A", "label": context, "recommended": true,
                     "for": [context], "against": []}],
        "recommendation": "r",
    })
    .to_string()
}

#[test]
fn a_question_is_redacted_by_field_so_json_escapes_and_paths_cannot_slip_through() {
    let (store, _) = store();
    let store = store.with_redactor(Known::new(
        vec!["ghp_loadedsecret1234".to_string()],
        Some(std::path::Path::new("/srv/worktrees")),
        vec![],
    ));
    // The token's first letter as a JSON escape: the serialized text never
    // holds the token, the decoded title does.
    let escaped = question_json("X", "c").replace('X', "\\u0067hp_loadedsecret1234 now");
    assert!(!escaped.contains("ghp_loadedsecret1234"));
    let asked = store
        .new_post(&post("surveyor", "owner", PostKind::Question, &escaped))
        .unwrap();
    let stored = store.post(asked.id).unwrap().body;
    assert!(!stored.contains("loadedsecret"), "{stored}");
    assert_eq!(
        QuestionBody::parse(&stored).unwrap().title,
        "[secret removed] now"
    );
    assert_eq!(
        store.post(asked.id).unwrap().headline(),
        "[secret removed] now"
    );
    // Escaped slashes in a home path.
    let home = question_json("Look in", "see HOME").replace("HOME", "\\/Users\\/someone\\/notes");
    assert!(home.contains("\\/Users"));
    let asked = store
        .new_post(&post("surveyor", "owner", PostKind::Question, &home))
        .unwrap();
    let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
    assert_eq!(stored.context, ["see ~/notes"]);
    assert_eq!(stored.options[0].for_.as_deref().unwrap(), ["see ~/notes"]);
    // A title ending in the worktree path leaves the JSON whole.
    let ending = question_json("Edit /srv/worktrees/acme/app/t-1", "c");
    let asked = store
        .new_post(&post("surveyor", "owner", PostKind::Question, &ending))
        .unwrap();
    let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
    assert!(!stored.title.contains("/srv/worktrees"), "{}", stored.title);
    assert_eq!(stored.options.len(), 1);
    assert_eq!(stored.recommendation, "r");
    // A clean question is stored as written.
    let clean = question_json("Merge it?", "c");
    let asked = store
        .new_post(&post("surveyor", "owner", PostKind::Question, &clean))
        .unwrap();
    assert_eq!(store.post(asked.id).unwrap().body, clean);
}

#[test]
fn github_tokens_are_removed_by_shape_as_well_as_by_value_from_a_post() {
    let (store, _) = store();
    let store = store
        .with_redactor(Known::new(vec![], None, vec![]))
        .with_held_tokens(crate::values::tokens::TokenCache::<()>::default());
    let token = format!("ghs_{}", "a1B2".repeat(9));
    let note = store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Post,
            &format!("token {token} here"),
        ))
        .unwrap();
    assert_eq!(
        store.post(note.id).unwrap().body,
        "token [secret removed] here"
    );
}

#[test]
fn a_github_token_yardd_holds_is_redacted_from_a_post() {
    let (store, _) = store();
    let tokens = crate::values::tokens::TokenCache::<()>::default();
    let held = "ghs_runtimeissued0123456789";
    let store = store
        .with_redactor(Known::new(vec![], None, vec![]))
        .with_held_tokens(tokens.clone());
    // Mint after storage takes its view: a snapshot would leak this token.
    tokens.hold(held, Timestamp(i64::MAX / 2));
    let leak = format!("token {held} here");
    let note = store
        .new_post(&post("surveyor", "owner", PostKind::Post, &leak))
        .unwrap();
    assert_eq!(note.body, "token [secret removed] here");
    let headed = store
        .new_post_headed(
            &post("surveyor", "owner", PostKind::Post, "body"),
            &[],
            &leak,
        )
        .unwrap();
    assert_eq!(
        store.post(headed.id).unwrap().headline(),
        "token [secret removed] here"
    );
    let asked = store
        .new_post(&post(
            "surveyor",
            "owner",
            PostKind::Question,
            &question_json(&leak, "c"),
        ))
        .unwrap();
    let stored = QuestionBody::parse(&store.post(asked.id).unwrap().body).unwrap();
    assert_eq!(stored.title, "token [secret removed] here");
}

#[test]
fn a_question_is_open_until_an_answer_replies_to_it() {
    let (store, _) = store();
    let first = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
        .unwrap();
    let second = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "two?"))
        .unwrap();
    let open = PostFilter {
        open_questions: true,
        ..filter("owner")
    };
    assert_eq!(
        store.read_posts(&open).unwrap(),
        vec![first.clone(), second.clone()]
    );
    store
        .new_post(&NewPost {
            reply_to: Some(first.id),
            ..post("owner", "surveyor", PostKind::Answer, "yes")
        })
        .unwrap();
    assert_eq!(store.read_posts(&open).unwrap(), vec![second]);
    let not_questions = PostFilter {
        kind: Some(PostKind::Post),
        ..open
    };
    assert!(matches!(
        store.read_posts(&not_questions),
        Err(StoreError::OpenNotQuestion)
    ));
}

#[test]
fn a_post_by_id_is_found_and_an_unknown_one_fails() {
    let (store, _) = store();
    let made = store
        .new_post(&post("owner", "all", PostKind::Post, "hi"))
        .unwrap();
    assert_eq!(store.post(made.id).unwrap(), made);
    assert!(matches!(store.post(42), Err(StoreError::NoPost(42))));
}

/// A role is silent while a post it owes on has waited longer than the
/// minutes given; `since` is the oldest such post (console-api.md
/// Amendment 23, "A silent role").
#[test]
fn a_role_is_silent_once_a_post_it_owes_on_waits_longer_than_the_minutes() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    let roles = ["surveyor", "flywheel"];
    let first = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "look at t-3"))
        .unwrap();
    clock.advance(minute * 30);
    let later = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "and t-4"))
        .unwrap();
    // flywheel was asked and answered: it owes nothing.
    let asked = store
        .new_post(&post("owner", "flywheel", PostKind::Post, "t-5?"))
        .unwrap();
    store
        .new_post(&reply("flywheel", asked.id, "on it"))
        .unwrap();
    clock.advance(minute * 89);
    // 119 minutes on the oldest: not yet silent at 120.
    assert_eq!(store.silent(&roles, 120).unwrap(), []);
    clock.advance(minute * 2);
    let silent = Silent {
        role: "surveyor".to_string(),
        since: first.at,
    };
    assert_eq!(
        store.silent(&roles, 120).unwrap(),
        std::slice::from_ref(&silent)
    );
    // The bound is the one given: at 10 minutes, already silent.
    assert_eq!(store.silent(&roles, 10).unwrap(), [silent]);
    // Answering the oldest settles the later one too: a post by the role
    // clears every owed post older than it, in any topic (t-832).
    store
        .new_post(&reply("surveyor", first.id, "looked"))
        .unwrap();
    assert_eq!(store.silent(&roles, 10).unwrap(), []);
    // A post after that is owed again, from its own time.
    clock.advance(minute);
    let again = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "and t-6"))
        .unwrap();
    clock.advance(minute * 11);
    assert_eq!(
        store.silent(&roles, 10).unwrap(),
        [Silent {
            role: "surveyor".to_string(),
            since: again.at,
        }]
    );
    // A resolved thread owes nothing.
    store
        .resolve_topic(again.id, crate::store::YARDD, None)
        .unwrap();
    store
        .resolve_topic(later.id, crate::store::YARDD, None)
        .unwrap();
    assert_eq!(store.silent(&roles, 10).unwrap(), []);
}

/// t-832: a role that posted a minute ago, anywhere, is not silent, and a
/// post to it older than the limit with nothing after shows that post's age.
#[test]
fn a_role_that_posted_a_minute_ago_is_not_silent() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    let asked = store
        .new_post(&post("owner", "coordinator", PostKind::Post, "look at t-3"))
        .unwrap();
    clock.advance(minute * 200);
    assert_eq!(
        store.silent(&["coordinator"], 120).unwrap(),
        [Silent {
            role: "coordinator".to_string(),
            since: asked.at,
        }]
    );
    store
        .new_post(&post(
            "coordinator",
            "surveyor",
            PostKind::Post,
            "elsewhere",
        ))
        .unwrap();
    clock.advance(minute);
    assert_eq!(store.silent(&["coordinator"], 120).unwrap(), []);
}

/// t-832: a command the role runs over the socket, which uses its token,
/// clears an older owed post as a post would.
#[test]
fn a_socket_command_by_the_role_clears_an_older_owed_post() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    let token = store
        .issue_token(
            &crate::store::NewToken {
                identity: "role:coordinator".to_string(),
                hash: "ab".repeat(32),
                scope: serde_json::json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    let asked = store
        .new_post(&post("owner", "coordinator", PostKind::Post, "look at t-3"))
        .unwrap();
    clock.advance(minute * 200);
    assert_eq!(
        store.silent(&["coordinator"], 120).unwrap(),
        [Silent {
            role: "coordinator".to_string(),
            since: asked.at,
        }]
    );
    assert!(store.token_used(token.id, "socket:1000").unwrap());
    clock.advance(minute);
    assert_eq!(store.silent(&["coordinator"], 120).unwrap(), []);
}

/// t-832: a role sent nothing is idle, not silent, however long it says
/// nothing.
#[test]
fn a_role_sent_nothing_is_never_silent() {
    let (store, clock) = store();
    store
        .new_post(&post("owner", "surveyor", PostKind::Post, "not to it"))
        .unwrap();
    clock.advance(std::time::Duration::from_secs(60 * 60 * 24 * 30));
    assert_eq!(store.silent(&["coordinator"], 10).unwrap(), []);
}

#[test]
fn a_reply_goes_to_all_and_answers_what_waited_on_its_writer() {
    let (store, _) = store();
    let root = store
        .new_post(&post("flywheel", "surveyor", PostKind::Post, "look at t-3"))
        .unwrap();
    let waits = |name| {
        store
            .topic(root.id)
            .unwrap()
            .waiting_on(name)
            .map(|post| post.id)
    };
    assert_eq!(waits("surveyor"), Some(root.id));
    let first = store
        .new_post(&reply("surveyor", root.id, "looked"))
        .unwrap();
    assert_eq!(
        (first.addressee.as_str(), first.topic),
        ("all", Some(root.id))
    );
    // A reply to everyone waits on no one.
    assert_eq!(waits("surveyor"), None);
    assert_eq!(waits("flywheel"), None);
    let second = store
        .new_post(&reply("flywheel", first.id, "and?"))
        .unwrap();
    assert_eq!(
        (second.addressee.as_str(), second.topic),
        ("all", Some(root.id))
    );
}

#[test]
fn a_reply_to_a_reply_joins_the_roots_topic() {
    let (store, _) = store();
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    let first = store.new_post(&reply("owner", root.id, "why?")).unwrap();
    let second = store
        .new_post(&reply("surveyor", first.id, "deep paths"))
        .unwrap();
    assert_eq!(
        (second.reply_to, second.topic),
        (Some(first.id), Some(root.id))
    );
    let topic = store.topic(second.id).unwrap();
    assert_eq!(topic.root, root);
    assert_eq!(topic.replies, vec![first, second]);
    assert!(topic.open);
    assert_eq!(store.topic(root.id).unwrap(), topic);
}

#[test]
fn any_configured_role_may_reply_and_a_reply_names_no_addressee() {
    let (store, _) = store();
    let root = store
        .new_post(&post("switchyard", "surveyor", PostKind::Post, "x"))
        .unwrap();
    let joined = store
        .new_post(&reply("flywheel", root.id, "me too"))
        .unwrap();
    assert_eq!(joined.addressee, "all");
    assert!(store.is_subscribed(root.id, "flywheel").unwrap());
    let named = NewPost {
        addressee: Some("surveyor".to_string()),
        ..reply("owner", root.id, "x")
    };
    assert!(matches!(
        store.new_post(&named),
        Err(StoreError::Board(message)) if message.contains("drop --to")
    ));
    assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
}

#[test]
fn a_reply_must_name_a_post_in_a_topic_and_closed_is_not_a_post_kind() {
    let (store, _) = store();
    // A press of a button is a `post` in no thread: nothing replies to it.
    let report = store.action_post("owner", None, "Stopped t-1").unwrap();
    assert!(matches!(
        store.new_post(&reply("surveyor", report.id, "x")),
        Err(StoreError::NotInTopic(id)) if id == report.id
    ));
    assert!(matches!(
        store.new_post(&NewPost {
            reply_to: None,
            ..reply("surveyor", 0, "x")
        }),
        Err(StoreError::NoAddressee)
    ));
    assert!(matches!(
        store.new_post(&reply("surveyor", 99, "x")),
        Err(StoreError::NoPost(99))
    ));
    assert!(matches!(
        store.new_post(&NewPost {
            kind: PostKind::Event,
            ..reply("owner", report.id, "x")
        }),
        Err(StoreError::Board(_))
    ));
    assert!(matches!(
        store.new_post(&NewPost {
            addressee: None,
            ..post("owner", "all", PostKind::Post, "x")
        }),
        Err(StoreError::NoAddressee)
    ));
    assert!(matches!(
        store.topic(report.id),
        Err(StoreError::NotInTopic(_))
    ));
}

#[test]
fn an_answer_closes_a_question_and_may_name_any_post_in_its_topic() {
    let (store, _) = store();
    let question = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    let why = store
        .new_post(&reply("owner", question.id, "why?"))
        .unwrap();
    let refused = store.new_post(&answer("flywheel", why.id, "normal"));
    assert!(
        matches!(&refused, Err(StoreError::Board(why)) if why.contains("may not answer")),
        "{refused:?}"
    );
    let made = store.new_post(&answer("owner", why.id, "normal")).unwrap();
    assert_eq!(
        (made.addressee.as_str(), made.topic),
        ("surveyor", Some(question.id))
    );
    let topic = store.topic(question.id).unwrap();
    assert!(!topic.open);
    let note = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "x"))
        .unwrap();
    let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
    assert!(matches!(
        store.new_post(&answer("owner", in_note.id, "z")),
        Err(StoreError::NotAQuestion(id)) if id == in_note.id
    ));
}

#[test]
fn a_question_is_a_root_to_the_owner_only() {
    let (store, _) = store();
    let note = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "x"))
        .unwrap();
    let before = store.posts_since(Timestamp(0)).unwrap().len();
    for refused in [
        post("owner", "all", PostKind::Question, "who?"),
        post("flywheel", "surveyor", PostKind::Question, "tier?"),
        NewPost {
            reply_to: Some(note.id),
            ..post("surveyor", "owner", PostKind::Question, "tier?")
        },
    ] {
        match store.new_post(&refused) {
            Err(StoreError::Board(why)) => {
                assert!(why.contains("a root to the owner only"), "{why}")
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(store.posts_since(Timestamp(0)).unwrap().len(), before);
    let made = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    assert_eq!((made.addressee.as_str(), made.reply_to), ("owner", None));
}

#[test]
fn a_post_outside_a_reply_serialises_without_a_topic_field() {
    let (store, _) = store();
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    let json = serde_json::to_value(&root).unwrap();
    // The card members stay as null, so a reader tells absent from null.
    assert_eq!(json.as_object().unwrap().len(), 13, "{json}");
    assert_eq!(json["revision"], 1);
    assert_eq!(json["edited"], false);
    assert!(!json.as_object().unwrap().contains_key("topic"), "{json}");
    for key in ["card", "card_text", "card_answer"] {
        assert!(json[key].is_null() && json.as_object().unwrap().contains_key(key));
    }
    let reply = store.new_post(&reply("owner", root.id, "why?")).unwrap();
    assert_eq!(serde_json::to_value(&reply).unwrap()["topic"], root.id);
}

#[test]
fn only_yardd_resolves_a_thread_and_a_role_its_own_alert() {
    let (store, _) = store();
    let one = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "one"))
        .unwrap();
    for by in ["owner", "surveyor", "flywheel"] {
        match store.resolve_topic(one.id, by, None) {
            Err(StoreError::Board(why)) => assert!(why.contains("a thread never closes"), "{why}"),
            other => panic!("{other:?}"),
        }
    }
    let resolved = store
        .resolve_topic(one.id, crate::store::YARDD, Some("done"))
        .unwrap();
    assert_eq!(
        (
            resolved.kind,
            resolved.addressee.as_str(),
            resolved.body.as_str(),
            resolved.topic
        ),
        (PostKind::Event, "all", "done", Some(one.id))
    );
    assert!(crate::store::resolves(&resolved));
    assert!(!store.topic(one.id).unwrap().open);
    // `yardd`'s alert to a role whose end `yardd` cannot see: the role
    // resolves it, and no other.
    let alert = store
        .new_post(&post(
            "yardd",
            "surveyor",
            PostKind::Alert,
            "The activation failed",
        ))
        .unwrap();
    assert!(store.resolve_topic(alert.id, "flywheel", None).is_err());
    let by_role = store
        .resolve_topic(alert.id, "surveyor", Some("rerun it"))
        .unwrap();
    assert_eq!(by_role.sender, "yardd");
    assert_eq!(by_role.body, "Surveyor resolved this: rerun it");
    assert!(!store.topic(alert.id).unwrap().open);
}

#[test]
fn a_resolved_thread_still_takes_posts_and_stays_resolved() {
    let (store, _) = store();
    let question = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    store
        .new_post(&answer("owner", question.id, "deep"))
        .unwrap();
    let note = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "x"))
        .unwrap();
    store
        .resolve_topic(note.id, crate::store::YARDD, None)
        .unwrap();
    // A second answer and a second resolution are refused.
    let error = store
        .new_post(&answer("owner", question.id, "no"))
        .unwrap_err();
    assert!(error.to_string().contains("answered already"), "{error}");
    let error = store
        .resolve_topic(note.id, crate::store::YARDD, None)
        .unwrap_err();
    assert!(
        matches!(error, StoreError::Settled(id) if id == note.id),
        "{error}"
    );
    // A post lands in either thread, which stays settled.
    for root in [question.id, note.id] {
        let made = store.new_post(&reply("owner", root, "one more")).unwrap();
        assert_eq!(made.topic, Some(root));
        assert!(!store.topic(root).unwrap().open);
    }
}

#[test]
fn a_topic_for_all_takes_a_reply_from_anyone() {
    let (store, _) = store();
    let root = store
        .new_post(&post("owner", "all", PostKind::Post, "who?"))
        .unwrap();
    let from_lane = store.new_post(&reply("lane-t-3", root.id, "me")).unwrap();
    assert_eq!(from_lane.addressee, "all");
    let from_author = store.new_post(&reply("owner", from_lane.id, "ok")).unwrap();
    assert_eq!(from_author.addressee, "all");
    let names = |name| -> Vec<i64> {
        let topics = store.open_topics(name).unwrap();
        topics.iter().map(|topic| topic.root.id).collect()
    };
    assert_eq!(names("lane-t-3"), vec![root.id]);
    assert_eq!(names("owner"), vec![root.id]);
    assert!(names("surveyor").is_empty());
    let topic = &store.open_topics("lane-t-3").unwrap()[0];
    assert_eq!(topic.others("lane-t-3"), "owner");
    // Once someone else has written, its writers are named.
    assert_eq!(topic.others("owner"), "lane-t-3");
    let resolved = store
        .resolve_topic(root.id, crate::store::YARDD, None)
        .unwrap();
    assert_eq!(resolved.addressee, "all");
    assert!(names("owner").is_empty());
}

#[test]
fn removing_or_changing_a_settling_post_restores_the_live_root() {
    let (store, _) = store();
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
        .unwrap();
    store.conn.execute("INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic, detail) VALUES (0, 'yardd', 'all', 'event', ?1, 'Resolved', ?1, 'card resolved')", [root.id]).unwrap();
    let settled = store.conn.last_insert_rowid();
    for delete in [false, true] {
        store
            .conn
            .execute("DELETE FROM live_roots WHERE root = ?1", [root.id])
            .unwrap();
        if delete {
            store
                .conn
                .execute("DELETE FROM posts WHERE id = ?1", [settled])
                .unwrap();
        } else {
            store
                .conn
                .execute(
                    "UPDATE posts SET detail = 'changed' WHERE id = ?1",
                    [settled],
                )
                .unwrap();
        }
        assert_eq!(store.open_topics("owner").unwrap().len(), 1);
        if !delete {
            store
                .conn
                .execute(
                    "UPDATE posts SET detail = 'card resolved' WHERE id = ?1",
                    [settled],
                )
                .unwrap();
        }
    }
}

#[test]
fn open_topics_reads_roots_and_replies_in_one_snapshot() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::values::clock::SystemClock;

    let path = crate::store::testing::temp_path("topics-snapshot.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
        .unwrap();
    // Another connection resolves the topic at the k-th progress callback of
    // `open_topics`, for every k the call reaches. A listed topic must be
    // open whatever k is: roots and replies come from one snapshot.
    let other = rusqlite::Connection::open(&path).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let fire_at = Arc::new(AtomicUsize::new(usize::MAX));
    let (counter, target) = (calls.clone(), fire_at.clone());
    let root_id = root.id;
    let _ = store.conn.progress_handler(
        1,
        Some(move || {
            if counter.fetch_add(1, Ordering::SeqCst) + 1 == target.load(Ordering::SeqCst) {
                other
                    .execute(
                        "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic, detail)
                             VALUES (0, 'yardd', 'all', 'event', ?1, 'Resolved', ?1, 'card resolved')",
                        [root_id],
                    )
                    .unwrap();
            }
            false
        }),
    );
    assert_eq!(store.open_topics("owner").unwrap().len(), 1);
    let total = calls.load(Ordering::SeqCst);
    assert!(total > 1);
    for k in 1..=total {
        fire_at.store(usize::MAX, Ordering::SeqCst);
        store
            .conn
            .execute("DELETE FROM posts WHERE kind = 'event'", [])
            .unwrap();
        calls.store(0, Ordering::SeqCst);
        fire_at.store(k, Ordering::SeqCst);
        for topic in store.open_topics("owner").unwrap() {
            assert!(topic.open, "closed topic listed at call {k}: {topic:?}");
        }
    }
    fire_at.store(usize::MAX, Ordering::SeqCst);
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
}

#[test]
fn incremental_topic_read_does_not_skip_a_concurrent_reply() {
    use crate::values::clock::SystemClock;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = crate::store::testing::TempDir::new("topics", "incremental-snapshot");
    let path = dir.join("yard.db");
    let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Post, "root"))
        .unwrap();
    let other = rusqlite::Connection::open(&path).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let fire_at = Arc::new(AtomicUsize::new(usize::MAX));
    let (counter, target) = (calls.clone(), fire_at.clone());
    let root_id = root.id;
    store
        .conn
        .progress_handler(
            1,
            Some(move || {
                if counter.fetch_add(1, Ordering::SeqCst) + 1 == target.load(Ordering::SeqCst) {
                    other
                        .execute(
                            "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic)
                 VALUES (0, 'surveyor', 'owner', 'post', ?1, 'new reply', ?1)",
                            [root_id],
                        )
                        .unwrap();
                }
                false
            }),
        )
        .unwrap();
    store.topic_after(root.id, root.id).unwrap();
    let total = calls.load(Ordering::SeqCst);
    for k in 1..=total {
        fire_at.store(usize::MAX, Ordering::SeqCst);
        store
            .conn
            .execute("DELETE FROM posts WHERE topic = ?1", [root.id])
            .unwrap();
        calls.store(0, Ordering::SeqCst);
        fire_at.store(k, Ordering::SeqCst);
        let (topic, seen) = store.topic_after(root.id, root.id).unwrap();
        fire_at.store(usize::MAX, Ordering::SeqCst);
        let (next, _) = store.topic_after(root.id, seen).unwrap();
        assert_eq!(
            topic.replies.len() + next.replies.len(),
            1,
            "reply skipped or repeated at callback {k}; seen={seen}"
        );
    }
}

#[test]
fn open_topics_are_the_ones_a_name_takes_part_in_oldest_first() {
    let (store, _) = store();
    let t = ticket(&store, "one", &[]).id;
    let first = store
        .new_post(&NewPost {
            ticket: Some(t),
            ..post(
                "surveyor",
                "owner",
                PostKind::Question,
                "tier?\nlong context",
            )
        })
        .unwrap();
    store
        .new_post(&post("flywheel", "surveyor", PostKind::Post, "not owner's"))
        .unwrap();
    let answered = store
        .new_post(&post("owner", "surveyor", PostKind::Post, "done?"))
        .unwrap();
    store
        .new_post(&reply("surveyor", answered.id, "yes"))
        .unwrap();
    store
        .resolve_topic(answered.id, crate::store::YARDD, None)
        .unwrap();
    // A press is a `post` in no thread.
    store.action_post("owner", None, "not a thread").unwrap();
    let second = store
        .new_post(&post("owner", "flywheel", PostKind::Post, "merge?"))
        .unwrap();
    store
        .new_post(&reply("flywheel", second.id, "after CI"))
        .unwrap();
    let topics = store.open_topics("owner").unwrap();
    let rows: Vec<_> = topics
        .iter()
        .map(|topic| {
            (
                topic.root.id,
                topic.root.kind,
                topic.root.ticket,
                topic.others("owner"),
                topic.needs("owner").is_some(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        vec![
            (
                first.id,
                PostKind::Question,
                Some(t),
                "surveyor".to_string(),
                true
            ),
            (
                second.id,
                PostKind::Post,
                None,
                "flywheel".to_string(),
                false
            ),
        ]
    );
}

#[test]
fn a_resolved_question_is_no_longer_an_open_question() {
    let (store, _) = store();
    let question = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "one?"))
        .unwrap();
    let open = PostFilter {
        open_questions: true,
        ..filter("owner")
    };
    store.new_post(&reply("owner", question.id, "hm")).unwrap();
    assert_eq!(store.read_posts(&open).unwrap(), vec![question.clone()]);
    store
        .resolve_topic(question.id, crate::store::YARDD, None)
        .unwrap();
    assert!(store.read_posts(&open).unwrap().is_empty());
}

#[test]
fn a_question_body_is_an_object_not_a_positional_array() {
    let object = r#"{"topic": "yard", "keep_list": false, "title": "T", "context": [], "options": [{"key": "A", "label": "L", "recommended": true, "for": [], "against": []}], "recommendation": "A"}"#;
    assert!(QuestionBody::parse(object).is_ok());
    let array = r#"["yard", false, "Title", [], [], "A"]"#;
    assert!(QuestionBody::parse(array).is_err());
    let option_array = r#"{"topic": "yard", "keep_list": false, "title": "T", "context": [], "options": [["A", "L", true, [], []]], "recommendation": "A"}"#;
    assert!(QuestionBody::parse(option_array).is_err());
}

/// t-832: a later post from the role in another topic clears an older owed post.
#[test]
fn a_post_by_the_role_in_another_topic_clears_an_older_owed_post() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    store
        .new_post(&post("owner", "coordinator", PostKind::Post, "look at t-3"))
        .unwrap();
    clock.advance(minute * 200);
    store
        .new_post(&post(
            "coordinator",
            "owner",
            PostKind::Post,
            "unrelated topic",
        ))
        .unwrap();
    clock.advance(minute);
    assert_eq!(store.silent(&["coordinator"], 120).unwrap(), []);
}

/// t-832: a role's post sent in the same millisecond as the owed post that
/// follows it does not clear that newer post.
#[test]
fn a_post_sent_after_the_roles_last_post_in_the_same_millisecond_stays_owed() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    store
        .new_post(&post("coordinator", "owner", PostKind::Post, "mine"))
        .unwrap();
    let asked = store
        .new_post(&post("owner", "coordinator", PostKind::Post, "look at t-3"))
        .unwrap();
    clock.advance(minute * 200);
    assert_eq!(
        store.silent(&["coordinator"], 120).unwrap(),
        [Silent {
            role: "coordinator".to_string(),
            since: asked.at,
        }]
    );
}

/// t-832: in an open park the owner took, a reply the owner sends after the
/// role's last act is owed even though the root is cleared.
#[test]
fn a_reply_in_a_taken_park_after_the_roles_last_act_is_owed() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    let id = ticket(&store, "one", &[]).id;
    store
        .append_event(
            id,
            "parked",
            &serde_json::json!({"step": "build", "reason": "job_failed", "seen": "x", "logs": []}),
        )
        .unwrap();
    // A park thread of old: a park opens none now (t-697).
    let root = store.old_park_root(id).unwrap();
    store
        .new_post(&post("flywheel", "owner", PostKind::Post, "elsewhere"))
        .unwrap();
    let more = store
        .new_post(&reply("owner", root, "and another"))
        .unwrap();
    clock.advance(minute * 200);
    assert_eq!(
        store.silent(&["flywheel"], 120).unwrap(),
        [Silent {
            role: "flywheel".to_string(),
            since: more.at,
        }]
    );
}

/// t-832, D-832-2: a command in the millisecond of an owed post does not
/// clear it.
#[test]
fn a_command_in_the_millisecond_of_an_owed_post_does_not_clear_it() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    let token = store
        .issue_token(
            &crate::store::NewToken {
                identity: "role:coordinator".to_string(),
                hash: "cd".repeat(32),
                scope: serde_json::json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    let asked = store
        .new_post(&post("owner", "coordinator", PostKind::Post, "look at t-3"))
        .unwrap();
    assert!(store.token_used(token.id, "socket:1000").unwrap());
    clock.advance(minute * 200);
    assert_eq!(
        store.silent(&["coordinator"], 120).unwrap(),
        [Silent {
            role: "coordinator".to_string(),
            since: asked.at,
        }]
    );
}

/// t-832, D-832-2: a post and the role's post in one millisecond are
/// ordered by id, both orders.
#[test]
fn posts_in_one_millisecond_are_ordered_by_id() {
    let minute = std::time::Duration::from_secs(60);
    // The role's post comes first: the later owed post stays owed.
    let (store, clock) = crate::store::testing::store();
    store
        .new_post(&post("coordinator", "owner", PostKind::Post, "mine"))
        .unwrap();
    store
        .new_post(&post("owner", "coordinator", PostKind::Post, "look"))
        .unwrap();
    clock.advance(minute * 200);
    assert_eq!(store.silent(&["coordinator"], 120).unwrap().len(), 1);
    // The owed post comes first: the role's post clears it.
    let (store2, clock2) = crate::store::testing::store();
    store2
        .new_post(&post("owner", "coordinator", PostKind::Post, "look"))
        .unwrap();
    store2
        .new_post(&post("coordinator", "owner", PostKind::Post, "mine"))
        .unwrap();
    clock2.advance(minute * 200);
    assert_eq!(store2.silent(&["coordinator"], 120).unwrap(), []);
}

#[test]
fn live_topics_is_read_only() {
    let (mut store, _) = store();
    store
        .new_post(&post(OWNER, "flywheel", PostKind::Post, "Root"))
        .unwrap();
    let counted = crate::store::testing::count_operation(&mut store);
    assert_eq!(store.live_topics().unwrap().len(), 1);
    let taken = counted.taken();
    assert_eq!(taken.writes, 0, "write tables: {:?}", taken.write_tables);
}

#[test]
fn stale_live_roots_are_hidden_before_upkeep_and_pruned_afterwards() {
    let (store, _) = store();
    let root = store
        .new_post(&post(OWNER, "flywheel", PostKind::Post, "Root"))
        .unwrap()
        .id;
    store
        .resolve_topic(root, crate::store::YARDD, None)
        .unwrap();
    let reply = store
        .new_post(&reply("flywheel", root, "Later"))
        .unwrap()
        .id;
    assert!(
        store
            .live_topics()
            .unwrap()
            .iter()
            .any(|t| t.root.id == root)
    );
    store.mark_read(root, reply).unwrap();
    // Simulate a stale candidate left by deferred pruning.
    store
        .conn
        .execute(
            "INSERT OR IGNORE INTO live_roots (root) VALUES (?1)",
            [root],
        )
        .unwrap();
    let open = store
        .new_post(&post(OWNER, "flywheel", PostKind::Post, "Still open"))
        .unwrap()
        .id;
    assert!(
        !store
            .live_topics()
            .unwrap()
            .iter()
            .any(|t| t.root.id == root)
    );
    assert_eq!(store.prune_live_roots().unwrap(), 1);
    assert!(
        store
            .live_topics()
            .unwrap()
            .iter()
            .any(|t| t.root.id == open)
    );
    let count: i64 = store
        .conn
        .query_row(
            "SELECT COUNT(*) FROM live_roots WHERE root = ?1",
            [root],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn a_post_is_saved_with_each_of_2000_held_tokens_removed() {
    let (store, _) = store();
    let tokens = crate::values::tokens::TokenCache::<()>::default();
    let store = store
        .with_redactor(Known::new(vec![], None, vec![]))
        .with_held_tokens(tokens.clone());
    // No known shape, so only the held value can match.
    let held: Vec<String> = (0..2_000)
        .map(|n| format!("held-{n:04}-{}", "x".repeat(40)))
        .collect();
    for token in &held {
        tokens.hold(token, Timestamp(i64::MAX / 2));
    }
    let saved = store
        .new_post(&post("surveyor", "owner", PostKind::Post, &held.join(" ")))
        .unwrap();
    assert_eq!(
        store.post(saved.id).unwrap().body,
        vec!["[secret removed]"; 2_000].join(" ")
    );
}

/// Every post in the store, as its sender, addressee and text.
fn all_posts(store: &Store) -> Vec<(String, String, String)> {
    let mut rows = store
        .conn
        .prepare("SELECT sender, addressee, body FROM posts ORDER BY id")
        .unwrap();
    rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_failed_remover_refuses_the_post_and_alerts_the_chief_once() {
    let (store, _) = store();
    let mut store = store.with_redactor(Known::new(vec![], None, vec![]).unbuildable());
    store.chief = Some("surveyor".to_string());
    for _ in 0..2 {
        let refused = store.new_post(&post("yard", "owner", PostKind::Post, "uncleaned text"));
        assert!(
            matches!(refused, Err(StoreError::RemoverFailed(_))),
            "{refused:?}"
        );
    }
    let posts = all_posts(&store);
    assert_eq!(posts.len(), 1, "{posts:?}");
    let (sender, addressee, body) = &posts[0];
    assert_eq!((sender.as_str(), addressee.as_str()), ("yardd", "surveyor"));
    assert!(
        body.starts_with("Yard cannot remove secrets from text."),
        "{body}"
    );
}

#[test]
fn a_job_runner_that_could_not_build_the_remover_alerts_the_chief() {
    let (store, _) = store();
    let failed = |why: &str| -> Result<(), crate::ports::PortError> {
        Err(crate::ports::PortError::Failed {
            port: "job runner",
            message: why.to_string(),
        })
    };
    store
        .heed_remover(failed("the worker dropped"))
        .unwrap_err();
    assert_eq!(all_posts(&store), vec![]);
    store
        .heed_remover(failed(&format!(
            "write log: {}",
            crate::values::redact::RemoverFailed
        )))
        .unwrap_err();
    assert_eq!(all_posts(&store).len(), 1);
}
