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
        ..post(sender, "all", PostKind::Reply, body)
    }
}

fn answer(sender: &str, reply_to: i64, body: &str) -> NewPost {
    NewPost {
        kind: PostKind::Answer,
        ..reply(sender, reply_to, body)
    }
}

/// Who owes the next post in the topic of `id`, or none once closed.
fn owes(store: &Store, id: i64) -> Option<String> {
    store.topic(id).unwrap().owes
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
    use crate::ports::clock::SystemClock;
    use std::sync::Arc;
    let path = crate::testing::temp_path("alert-race.db");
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
                tier: crate::types::Tier::Normal,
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
        .new_post(&post("owner", "surveyor", PostKind::Note, "one"))
        .unwrap();
    let second = store
        .new_post(&post("owner", "all", PostKind::Alert, "two"))
        .unwrap();
    store
        .new_post(&post("owner", "flywheel", PostKind::Note, "three"))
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
        kind: Some(PostKind::Note),
        ..filter("surveyor")
    };
    assert_eq!(store.read_posts(&notes).unwrap(), vec![first]);
}

#[test]
fn a_stored_body_is_kept_exactly_as_given() {
    let (store, _) = store();
    let body = "  two lines\nand a tab\there \n";
    let made = store
        .new_post(&post("owner", "all", PostKind::Note, body))
        .unwrap();
    assert_eq!(store.post(made.id).unwrap().body, body);
}

#[test]
fn a_post_can_name_a_ticket_and_an_unknown_one_is_refused() {
    let (store, _) = store();
    let t = ticket(&store, "one", &[]).id;
    let about = NewPost {
        ticket: Some(t),
        ..post("owner", "all", PostKind::Report, "done")
    };
    assert_eq!(store.new_post(&about).unwrap().ticket, Some(t));
    let missing = NewPost {
        ticket: Some(TicketId(99)),
        ..post("owner", "all", PostKind::Report, "done")
    };
    assert!(matches!(
        store.new_post(&missing),
        Err(StoreError::NoTicket(TicketId(99)))
    ));
    assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
}

#[test]
fn names_must_be_lowercase_words_and_all_cannot_send() {
    let (store, _) = store();
    for bad in ["", "Owner", "1st", "-x", "_x", "a b", "lane t-12"] {
        assert!(
            matches!(
                store.new_post(&post("owner", bad, PostKind::Note, "x")),
                Err(StoreError::BadName(_))
            ),
            "addressee {bad:?}"
        );
        assert!(
            matches!(
                store.new_post(&post(bad, "all", PostKind::Note, "x")),
                Err(StoreError::BadName(_))
            ),
            "sender {bad:?}"
        );
    }
    // A configured role may have an underscore: it can be written to.
    store
        .new_post(&post("owner", "triage_ops", PostKind::Note, "x"))
        .unwrap();
    assert!(matches!(
        store.new_post(&post("all", "owner", PostKind::Note, "x")),
        Err(StoreError::ReservedSender)
    ));
    assert!(
        store
            .new_post(&post("lane-t-12", "all", PostKind::Note, "x"))
            .is_ok()
    );
    assert_eq!(store.read_posts(&filter("all")).unwrap().len(), 1);
}

#[test]
fn a_blank_body_is_refused_and_a_body_with_text_is_not_trimmed() {
    let (store, _) = store();
    for blank in ["", "   ", "\n\t \r\n"] {
        assert!(matches!(
            store.new_post(&post("owner", "all", PostKind::Note, blank)),
            Err(StoreError::BlankPost)
        ));
    }
    assert!(store.read_posts(&filter("all")).unwrap().is_empty());
}

#[test]
fn an_answer_replies_to_a_question_and_nothing_else_is_refused() {
    let (store, _) = store();
    let note = store
        .new_post(&post("owner", "all", PostKind::Note, "a note"))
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
        reply_to: Some(note.id),
        ..post("surveyor", "all", PostKind::Report, "re the note")
    };
    assert_eq!(
        store.new_post(&reply_to_note).unwrap().reply_to,
        Some(note.id)
    );
    assert!(matches!(
        store.new_post(&NewPost {
            reply_to: Some(99),
            ..post("owner", "all", PostKind::Note, "x")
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
    let leak = "yard on acme/app: ghp_loadedsecret1234 in /Users/someone/notes on LANE-HOST";
    let clean = "yard on acme/app: [redacted] in ~/notes on [host]";
    let note = store
        .new_post(&post("owner", "all", PostKind::Note, leak))
        .unwrap();
    assert_eq!(note.body, clean);
    assert_eq!(store.post(note.id).unwrap().body, clean);
    let headed = store
        .new_post_headed(
            &post("surveyor", "owner", PostKind::Note, "body"),
            &[],
            &[],
            Some(leak),
        )
        .unwrap();
    assert_eq!(
        store.post_headline(headed.id).unwrap().as_deref(),
        Some(clean)
    );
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
    assert_eq!(
        store.post_headline(asked.id).unwrap().as_deref(),
        Some(clean)
    );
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
        .new_post(&post("surveyor", "owner", PostKind::Note, "hi"))
        .unwrap();
    store
        .rename_topic(root.id, "owner", "token ghp_loadedsecret1234 here")
        .unwrap();
    assert_eq!(
        store.topic(root.id).unwrap().title(),
        "token [redacted] here"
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
        "[redacted] now"
    );
    assert_eq!(
        store.post_headline(asked.id).unwrap().as_deref(),
        Some("[redacted] now")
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
fn a_github_token_yardd_holds_is_redacted_from_a_post() {
    let (store, _) = store();
    let tokens = crate::ports::github::live::TokenCache::default();
    let held = "ghs_runtimeissued0123456789";
    tokens.hold(held, Timestamp(i64::MAX / 2));
    let store = store
        .with_redactor(Known::new(vec![], None, vec![]))
        .with_held_tokens(tokens);
    let leak = format!("token {held} here");
    let note = store
        .new_post(&post("surveyor", "owner", PostKind::Note, &leak))
        .unwrap();
    assert_eq!(note.body, "token [redacted] here");
    let headed = store
        .new_post_headed(
            &post("surveyor", "owner", PostKind::Note, "body"),
            &[],
            &[],
            Some(&leak),
        )
        .unwrap();
    assert_eq!(
        store.post_headline(headed.id).unwrap().as_deref(),
        Some("token [redacted] here")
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
    assert_eq!(stored.title, "token [redacted] here");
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
        kind: Some(PostKind::Note),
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
        .new_post(&post("owner", "all", PostKind::Note, "hi"))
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
        .new_post(&post("owner", "surveyor", PostKind::Note, "look at t-3"))
        .unwrap();
    clock.advance(minute * 30);
    let later = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "and t-4"))
        .unwrap();
    // flywheel was asked and answered: it owes nothing.
    let asked = store
        .new_post(&post("owner", "flywheel", PostKind::Note, "t-5?"))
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
        .new_post(&post("owner", "surveyor", PostKind::Note, "and t-6"))
        .unwrap();
    clock.advance(minute * 11);
    assert_eq!(
        store.silent(&roles, 10).unwrap(),
        [Silent {
            role: "surveyor".to_string(),
            since: again.at,
        }]
    );
    // A closed thread owes nothing.
    store.close_topic(again.id, "owner", None).unwrap();
    store.close_topic(later.id, "owner", None).unwrap();
    assert_eq!(store.silent(&roles, 10).unwrap(), []);
}

/// t-832: a role that posted a minute ago, anywhere, is not silent, and a
/// post to it older than the limit with nothing after shows that post's age.
#[test]
fn a_role_that_posted_a_minute_ago_is_not_silent() {
    let (store, clock) = store();
    let minute = std::time::Duration::from_secs(60);
    let asked = store
        .new_post(&post("owner", "coordinator", PostKind::Note, "look at t-3"))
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
            PostKind::Note,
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
        .new_post(&post("owner", "coordinator", PostKind::Note, "look at t-3"))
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
        .new_post(&post("owner", "surveyor", PostKind::Note, "not to it"))
        .unwrap();
    clock.advance(std::time::Duration::from_secs(60 * 60 * 24 * 30));
    assert_eq!(store.silent(&["coordinator"], 10).unwrap(), []);
}

#[test]
fn a_reply_goes_to_the_other_party_and_the_one_that_did_not_write_last_owes() {
    let (store, _) = store();
    let root = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "look at t-3"))
        .unwrap();
    assert_eq!(owes(&store, root.id).as_deref(), Some("surveyor"));
    let first = store
        .new_post(&reply("surveyor", root.id, "looked"))
        .unwrap();
    assert_eq!(
        (first.addressee.as_str(), first.topic),
        ("owner", Some(root.id))
    );
    // A plain reply to the owner asks it nothing: nobody owes.
    assert_eq!(owes(&store, root.id), None);
    let second = store.new_post(&reply("owner", first.id, "and?")).unwrap();
    assert_eq!(second.addressee, "surveyor");
    assert_eq!(owes(&store, root.id).as_deref(), Some("surveyor"));
    // Two posts in a row by one party: the other still owes.
    store.new_post(&reply("owner", root.id, "well?")).unwrap();
    assert_eq!(owes(&store, second.id).as_deref(), Some("surveyor"));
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
fn only_the_two_parties_may_reply_and_a_given_addressee_must_be_the_other() {
    let (store, _) = store();
    let root = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
        .unwrap();
    assert!(matches!(
        store.new_post(&reply("flywheel", root.id, "me too")),
        Err(StoreError::NotAParty { name, topic }) if name == "flywheel" && topic == root.id
    ));
    let to_self = NewPost {
        addressee: Some("owner".to_string()),
        ..reply("owner", root.id, "x")
    };
    assert!(matches!(
        store.new_post(&to_self),
        Err(StoreError::WrongAddressee { derived, .. }) if derived == "surveyor"
    ));
    let named = NewPost {
        addressee: Some("surveyor".to_string()),
        ..reply("owner", root.id, "x")
    };
    assert_eq!(store.new_post(&named).unwrap().addressee, "surveyor");
    assert_eq!(store.topic(root.id).unwrap().replies.len(), 1);
}

#[test]
fn a_reply_must_name_a_post_in_a_topic_and_closed_is_not_a_post_kind() {
    let (store, _) = store();
    let report = store
        .new_post(&post("owner", "surveyor", PostKind::Report, "done"))
        .unwrap();
    assert!(matches!(
        store.new_post(&reply("surveyor", report.id, "x")),
        Err(StoreError::NotInTopic(id)) if id == report.id
    ));
    assert!(matches!(
        store.new_post(&NewPost {
            reply_to: None,
            ..reply("surveyor", 0, "x")
        }),
        Err(StoreError::ReplyWithoutPost)
    ));
    assert!(matches!(
        store.new_post(&reply("surveyor", 99, "x")),
        Err(StoreError::NoPost(99))
    ));
    assert!(matches!(
        store.new_post(&NewPost {
            kind: PostKind::Closed,
            ..reply("owner", report.id, "x")
        }),
        Err(StoreError::CloseByPost)
    ));
    assert!(matches!(
        store.new_post(&NewPost {
            addressee: None,
            ..post("owner", "all", PostKind::Note, "x")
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
    assert!(matches!(
        store.new_post(&answer("flywheel", why.id, "normal")),
        Err(StoreError::NotAParty { .. })
    ));
    let made = store.new_post(&answer("owner", why.id, "normal")).unwrap();
    assert_eq!(
        (made.addressee.as_str(), made.topic),
        ("surveyor", Some(question.id))
    );
    let topic = store.topic(question.id).unwrap();
    assert!(!topic.open);
    assert_eq!(topic.owes, None);
    let note = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
        .unwrap();
    let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
    assert!(matches!(
        store.new_post(&answer("owner", in_note.id, "z")),
        Err(StoreError::NotAQuestion(id)) if id == in_note.id
    ));
}

#[test]
fn only_the_author_may_answer_a_question_for_all_because_an_answer_closes() {
    let (store, _) = store();
    let root = store
        .new_post(&post("owner", "all", PostKind::Question, "who?"))
        .unwrap();
    assert!(matches!(
        store.new_post(&answer("lane-t-3", root.id, "me")),
        Err(StoreError::MayNotClose { name, topic }) if name == "lane-t-3" && topic == root.id
    ));
    assert!(store.topic(root.id).unwrap().open);
    let made = store.new_post(&answer("owner", root.id, "none")).unwrap();
    assert_eq!(made.addressee, "all");
    assert!(!store.topic(root.id).unwrap().open);
}

#[test]
fn an_answer_on_a_closed_note_names_the_root_and_says_closed() {
    let (store, _) = store();
    let note = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
        .unwrap();
    let in_note = store.new_post(&reply("surveyor", note.id, "y")).unwrap();
    store.close_topic(note.id, "owner", None).unwrap();
    for target in [note.id, in_note.id] {
        let error = store.new_post(&answer("owner", target, "z")).unwrap_err();
        assert!(matches!(error, StoreError::TopicClosed(id) if id == note.id));
        assert_eq!(error.to_string(), format!("topic {} is closed", note.id));
    }
}

#[test]
fn a_post_outside_a_reply_serialises_without_a_topic_field() {
    let (store, _) = store();
    let root = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    let json = serde_json::to_value(&root).unwrap();
    // The card members stay as null, so a reader tells absent from null.
    assert_eq!(json.as_object().unwrap().len(), 11, "{json}");
    assert!(!json.as_object().unwrap().contains_key("topic"), "{json}");
    for key in ["card", "card_text", "card_answer"] {
        assert!(json[key].is_null() && json.as_object().unwrap().contains_key(key));
    }
    let reply = store.new_post(&reply("owner", root.id, "why?")).unwrap();
    assert_eq!(serde_json::to_value(&reply).unwrap()["topic"], root.id);
}

#[test]
fn the_author_or_the_recipient_may_close_a_topic_and_no_one_else() {
    let (store, _) = store();
    let one = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "one"))
        .unwrap();
    let two = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "two?"))
        .unwrap();
    assert!(matches!(
        store.close_topic(one.id, "flywheel", None),
        Err(StoreError::MayNotClose { name, topic }) if name == "flywheel" && topic == one.id
    ));
    let by_author = store.close_topic(one.id, "owner", Some("done")).unwrap();
    assert_eq!(
        (
            by_author.kind,
            by_author.addressee.as_str(),
            by_author.body.as_str(),
            by_author.topic
        ),
        (PostKind::Closed, "surveyor", "done", Some(one.id))
    );
    let first = store.new_post(&reply("owner", two.id, "hm")).unwrap();
    let by_recipient = store.close_topic(first.id, "owner", None).unwrap();
    assert_eq!(
        (
            by_recipient.sender.as_str(),
            by_recipient.addressee.as_str(),
            by_recipient.body.as_str(),
            by_recipient.reply_to,
            by_recipient.topic
        ),
        ("owner", "surveyor", "", Some(first.id), Some(two.id))
    );
    for id in [one.id, two.id] {
        let topic = store.topic(id).unwrap();
        assert!(!topic.open && topic.owes.is_none(), "{topic:?}");
    }
}

#[test]
fn every_write_on_a_closed_topic_is_refused_and_names_it() {
    let (store, _) = store();
    let question = store
        .new_post(&post("surveyor", "owner", PostKind::Question, "tier?"))
        .unwrap();
    let answered = store
        .new_post(&answer("owner", question.id, "deep"))
        .unwrap();
    let note = store
        .new_post(&post("owner", "surveyor", PostKind::Note, "x"))
        .unwrap();
    store.close_topic(note.id, "owner", None).unwrap();
    let before = store.read_posts(&filter("owner")).unwrap().len();
    for (root, error) in [
        (
            question.id,
            store.new_post(&reply("surveyor", answered.id, "ok")),
        ),
        (
            question.id,
            store.new_post(&answer("owner", question.id, "no")),
        ),
        (question.id, store.close_topic(question.id, "owner", None)),
        (note.id, store.new_post(&reply("owner", note.id, "x"))),
        (note.id, store.close_topic(note.id, "owner", None)),
    ] {
        let error = error.unwrap_err();
        assert!(matches!(error, StoreError::TopicClosed(id) if id == root));
        assert_eq!(error.to_string(), format!("topic {root} is closed"));
    }
    assert_eq!(store.read_posts(&filter("owner")).unwrap().len(), before);
    // A post of another kind may still point at it.
    let pointer = NewPost {
        reply_to: Some(note.id),
        ..post("owner", "surveyor", PostKind::Report, "see")
    };
    assert_eq!(store.new_post(&pointer).unwrap().topic, None);
}

#[test]
fn a_topic_for_all_takes_a_reply_from_anyone_and_only_its_author_closes_it() {
    let (store, _) = store();
    let root = store
        .new_post(&post("owner", "all", PostKind::Question, "who?"))
        .unwrap();
    assert_eq!(owes(&store, root.id).as_deref(), Some("all"));
    let from_lane = store.new_post(&reply("lane-t-3", root.id, "me")).unwrap();
    assert_eq!(from_lane.addressee, "owner");
    assert_eq!(owes(&store, root.id), None);
    let from_author = store.new_post(&reply("owner", from_lane.id, "ok")).unwrap();
    assert_eq!(from_author.addressee, "all");
    assert_eq!(owes(&store, root.id).as_deref(), Some("all"));
    assert!(matches!(
        store.close_topic(root.id, "lane-t-3", None),
        Err(StoreError::MayNotClose { .. })
    ));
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
    let closed = store.close_topic(root.id, "owner", None).unwrap();
    assert_eq!(closed.addressee, "all");
    assert!(names("owner").is_empty());
}

#[test]
fn open_topics_reads_roots_and_replies_in_one_snapshot() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::ports::clock::SystemClock;

    let path = crate::testing::temp_path("topics-snapshot.db");
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut store = Store::open(&path, Arc::new(SystemClock)).unwrap();
    let root = store
        .new_post(&post("owner", "surveyor", PostKind::Question, "one?"))
        .unwrap();
    // Another connection closes the topic at the k-th progress callback of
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
                        "INSERT INTO posts (at, sender, addressee, kind, reply_to, body, topic)
                             VALUES (0, 'owner', 'surveyor', 'closed', ?1, '', ?1)",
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
        store
            .conn
            .execute("DELETE FROM posts WHERE kind = 'closed'", [])
            .unwrap();
        calls.store(0, Ordering::SeqCst);
        fire_at.store(k, Ordering::SeqCst);
        for topic in store.open_topics("owner").unwrap() {
            assert!(topic.open, "closed topic listed at call {k}: {topic:?}");
            assert!(topic.owes.is_some(), "no one owes at call {k}: {topic:?}");
        }
    }
    fire_at.store(usize::MAX, Ordering::SeqCst);
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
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
        .new_post(&post("flywheel", "surveyor", PostKind::Note, "not owner's"))
        .unwrap();
    let answered = store
        .new_post(&post("owner", "surveyor", PostKind::Question, "done?"))
        .unwrap();
    store
        .new_post(&reply("surveyor", answered.id, "yes"))
        .unwrap();
    store.close_topic(answered.id, "owner", None).unwrap();
    store
        .new_post(&post("owner", "surveyor", PostKind::Report, "not a topic"))
        .unwrap();
    let second = store
        .new_post(&post("owner", "flywheel", PostKind::Note, "merge?"))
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
                topic.owes.clone(),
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
                Some("owner".to_string())
            ),
            (
                second.id,
                PostKind::Note,
                None,
                "flywheel".to_string(),
                None
            ),
        ]
    );
}

#[test]
fn a_question_closed_by_close_is_no_longer_an_open_question() {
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
    store.close_topic(question.id, "owner", None).unwrap();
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
        .new_post(&post("owner", "coordinator", PostKind::Note, "look at t-3"))
        .unwrap();
    clock.advance(minute * 200);
    store
        .new_post(&post(
            "coordinator",
            "owner",
            PostKind::Note,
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
        .new_post(&post("coordinator", "owner", PostKind::Note, "mine"))
        .unwrap();
    let asked = store
        .new_post(&post("owner", "coordinator", PostKind::Note, "look at t-3"))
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
    let taker = store.open_topics("flywheel").unwrap();
    let root = taker[0].root.clone();
    store
        .new_post(&post("flywheel", "owner", PostKind::Note, "elsewhere"))
        .unwrap();
    let more = store
        .new_post(&reply("owner", root.id, "and another"))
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
        .new_post(&post("owner", "coordinator", PostKind::Note, "look at t-3"))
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
        .new_post(&post("coordinator", "owner", PostKind::Note, "mine"))
        .unwrap();
    store
        .new_post(&post("owner", "coordinator", PostKind::Note, "look"))
        .unwrap();
    clock.advance(minute * 200);
    assert_eq!(store.silent(&["coordinator"], 120).unwrap().len(), 1);
    // The owed post comes first: the role's post clears it.
    let (store2, clock2) = crate::store::testing::store();
    store2
        .new_post(&post("owner", "coordinator", PostKind::Note, "look"))
        .unwrap();
    store2
        .new_post(&post("coordinator", "owner", PostKind::Note, "mine"))
        .unwrap();
    clock2.advance(minute * 200);
    assert_eq!(store2.silent(&["coordinator"], 120).unwrap(), []);
}
