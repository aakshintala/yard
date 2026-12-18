use super::*;
use crate::store::posts::{NewPost, PostKind};
use crate::store::testing::{execute, store, ticket};

fn root(store: &Store, sender: &str, body: &str) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some("switchyard".to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap()
        .id
}

fn reply(store: &Store, sender: &str, to: i64, body: &str) -> i64 {
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(to),
            body: body.to_string(),
        })
        .unwrap()
        .id
}

fn words(query: &str) -> Vec<String> {
    board_words(query)
}

fn roots(store: &Store, query: &str) -> Vec<i64> {
    let mut roots: Vec<i64> = store
        .search_topics(&words(query), None)
        .unwrap()
        .into_iter()
        .map(|hit| hit.root)
        .collect();
    roots.sort_unstable();
    roots
}

fn tickets(store: &Store, query: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = store
        .search_tickets(&words(query))
        .unwrap()
        .into_iter()
        .map(|hit| hit.id)
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
fn a_query_is_cut_into_words_at_anything_but_letters_and_digits() {
    assert_eq!(
        words(r#""NOT" OR (a*) t-315"#),
        ["NOT", "OR", "a", "t", "315"]
    );
    assert!(words(r#"-- "" * ( ) : ^"#).is_empty());
}

#[test]
fn a_decomposed_accent_stays_in_its_word() {
    let (store, _) = store();
    let a = root(&store, "surveyor", "Résumé of caffeine");
    let b = root(&store, "surveyor", "Un café noir");
    assert_eq!(words("re\u{301}sume\u{301}"), ["re\u{301}sume\u{301}"]);
    assert_eq!(roots(&store, "re\u{301}sume\u{301}"), [a]);
    assert_eq!(roots(&store, "cafe\u{301} noir"), [b]);
    assert_eq!(roots(&store, "caffeine"), [a]);
    assert_eq!(roots(&store, "caf\u{e9}ine"), Vec::<i64>::new());
}

#[test]
fn a_line_is_cut_around_the_match_and_not_from_its_start() {
    let (store, _) = store();
    let long = "abcdefghijklmnop ".repeat(30);
    let a = root(
        &store,
        "surveyor",
        &format!("Long line\n{long}needle {long}"),
    );
    let line = store.match_line(a, &words("needle")).unwrap().unwrap();
    assert!(line.contains("needle"), "{line}");
    assert!(line.len() <= 140, "{}", line.len());
    let wide = "é".repeat(100);
    let b = root(
        &store,
        "surveyor",
        &format!("Wide line\n{wide} needle {wide}"),
    );
    let line = store.match_line(b, &words("needle")).unwrap().unwrap();
    assert!(line.contains("needle") && line.len() <= 140, "{line}");
}

#[test]
fn every_word_must_be_in_the_thread_and_the_last_matches_a_start() {
    let (store, _) = store();
    let a = root(&store, "surveyor", "The merge queue stalls");
    reply(&store, "switchyard", a, "It waits on the box");
    let b = root(&store, "surveyor", "The merge button");
    assert_eq!(
        roots(&store, "merge box"),
        [a],
        "words in two posts of one thread"
    );
    assert_eq!(roots(&store, "merge"), [a, b]);
    assert_eq!(roots(&store, "merge qu"), [a], "the last word is a prefix");
    assert!(
        roots(&store, "mer box").is_empty(),
        "an earlier word is whole"
    );
    let hit = &store.search_topics(&words("merge box"), None).unwrap()[0];
    assert_eq!(hit.posts.len(), 2, "each post holding a word");
    assert!(!hit.in_title);
    assert!(store.search_topics(&words("merge stalls"), None).unwrap()[0].in_title);
}

#[test]
fn case_and_accents_are_ignored_and_events_are_not_searched() {
    let (store, _) = store();
    let a = root(&store, "surveyor", "Le Café est fermé");
    assert_eq!(roots(&store, "cafe FERME"), [a]);
    assert_eq!(roots(&store, "CAFÉ"), [a]);
    execute(
        &store,
        "INSERT INTO posts (at, sender, addressee, kind, reply_to, topic, body)
         VALUES (5, 'yardd', 'all', 'event', ?1, ?1, 'zebrafish renamed')",
        [a],
    );
    assert!(roots(&store, "zebrafish").is_empty());
}

#[test]
fn from_searches_only_that_senders_posts_and_not_the_title() {
    let (store, _) = store();
    let a = root(&store, "surveyor", "Disk floor");
    reply(&store, "switchyard", a, "The disk is full");
    assert_eq!(roots(&store, "disk"), [a]);
    let hits = store
        .search_topics(&words("full"), Some("switchyard"))
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(
        store
            .search_topics(&words("full"), Some("surveyor"))
            .unwrap()
            .is_empty()
    );
    // A title that matches does not rank a thread found by the sender's post.
    let b = root(&store, "surveyor", "Unrelated");
    reply(&store, "switchyard", b, "full of rust");
    store.rename_topic(b, "owner", "Full house").unwrap();
    let hits = store
        .search_topics(&words("full"), Some("switchyard"))
        .unwrap();
    assert!(hits.iter().all(|hit| !hit.in_title), "{hits:?}");
    assert!(
        store
            .search_topics(&words("floor"), Some("switchyard"))
            .unwrap()
            .is_empty(),
        "the title is not that sender's post"
    );
}

#[test]
fn a_rename_a_file_and_a_ticket_edit_are_indexed_in_their_write() {
    let (store, _) = store();
    let a = root(&store, "surveyor", "First words");
    store.rename_topic(a, "owner", "Quarry plan").unwrap();
    assert_eq!(roots(&store, "quarry"), [a]);
    let hit = &store.search_topics(&words("quarry"), None).unwrap()[0];
    assert!(hit.in_title && hit.posts.is_empty() && hit.best.is_none());
    execute(
        &store,
        "INSERT INTO files (post, name, kind, size, hash, by, at)
         VALUES (?1, 'gantt-chart.png', 'image/png', 1, 'h', 'owner', 1)",
        [a],
    );
    assert_eq!(roots(&store, "gantt"), [a], "a file's name");
    execute(&store, "UPDATE files SET removed = 1 WHERE post = ?1", [a]);
    assert!(roots(&store, "gantt").is_empty(), "a removed file is not");
    let t = ticket(&store, "Socket path", &[]);
    assert_eq!(tickets(&store, "socket"), [t.id.0]);
    assert_eq!(tickets(&store, &format!("t-{}", t.id.0)), [t.id.0]);
    store
        .edit_ticket(
            t.id,
            &crate::store::TicketEdit {
                title: Some("Long run folder"),
                body: Some("Nineteen characters deeper"),
                at: Some(t.revision),
                running: false,
                by: "owner",
            },
        )
        .unwrap();
    assert!(tickets(&store, "socket").is_empty());
    let hit = &store.search_tickets(&words("nineteen")).unwrap()[0];
    assert!(!hit.in_title);
    assert_eq!(hit.line.as_deref(), Some("Nineteen characters deeper"));
    assert!(store.search_tickets(&words("folder")).unwrap()[0].in_title);
}

#[test]
fn the_upgrade_indexes_the_posts_titles_files_and_tickets_already_stored() {
    let (store, _) = store();
    let a = root(&store, "surveyor", "Install the boot service");
    reply(&store, "switchyard", a, "Needs a slice ceiling");
    store.rename_topic(a, "owner", "Systemd unit").unwrap();
    execute(
        &store,
        "INSERT INTO files (post, name, kind, size, hash, by, at)
         VALUES (?1, 'unit-file.txt', 'text/plain', 1, 'h', 'owner', 1)",
        [a],
    );
    let t = ticket(&store, "Version skew", &[]);
    // A store from the build before: no index and no triggers.
    store
        .conn
        .execute_batch(
            "DROP TABLE board_text; DROP VIEW board_post_rows; DROP VIEW board_ticket_rows",
        )
        .unwrap();
    // Dropping the table dropped no trigger; the migration makes them again.
    let triggers: Vec<String> = store
        .conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'board_%'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for trigger in triggers {
        execute(&store, &format!("DROP TRIGGER {trigger}"), []);
    }
    execute(
        &store,
        "DELETE FROM migrations WHERE name = '202612181300_board_search'",
        [],
    );
    // The runner finds the migration unrecorded and applies it.
    store.migrate().unwrap();
    assert_eq!(roots(&store, "systemd"), [a], "the stored title");
    assert_eq!(roots(&store, "slice boot"), [a], "the posts");
    assert_eq!(roots(&store, "unit file"), [a], "a file's name");
    assert_eq!(tickets(&store, "skew"), [t.id.0]);
    let b = root(&store, "surveyor", "Afterwards");
    assert_eq!(
        roots(&store, "afterwards"),
        [b],
        "and the triggers write on"
    );
}

#[test]
fn a_question_is_searched_by_its_text_and_titled_by_its_title() {
    let (store, _) = store();
    let body = r#"{"topic": "fiber", "keep_list": false, "title": "Rename tabs how?", "context": ["Tooltip keeps the command"], "options": [{"key": "A", "label": "Name only", "recommended": true, "body": ["Short titles fit"]}], "recommendation": "A."}"#;
    let id = store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap()
        .id;
    assert_eq!(roots(&store, "tooltip short"), [id]);
    let hit = &store.search_topics(&words("rename tabs"), None).unwrap()[0];
    assert!(hit.in_title);
    assert!(roots(&store, "keep_list").is_empty(), "keys are not text");
    assert_eq!(
        store.matching_posts(&[id], &words("tooltip")).unwrap(),
        [id]
    );
    let line = store.match_line(id, &words("tooltip")).unwrap().unwrap();
    assert!(line.contains("Tooltip"), "{line}");
}

#[test]
fn a_word_past_the_fitted_headline_is_a_body_match_and_not_a_title_match() {
    let (store, _) = store();
    let long = format!("{}needle", "ordinary ".repeat(20));
    let a = root(&store, "owner", &long);
    let b = root(&store, "surveyor", "Needle in the body");
    let hits = store.search_topics(&words("needle"), None).unwrap();
    let of = |id: i64| hits.iter().find(|hit| hit.root == id).unwrap();
    assert!(!of(a).in_title, "needle is past byte 140 of the headline");
    assert!(of(b).in_title);
    let near = root(&store, "owner", &format!("Short needle\n\n{long}"));
    let hits = store.search_topics(&words("needle"), None).unwrap();
    assert!(hits.iter().find(|hit| hit.root == near).unwrap().in_title);
}

#[test]
fn separate_messages_of_a_direct_conversation_are_separate_results() {
    let (store, _) = store();
    store.open_standing_topic("flywheel").unwrap();
    let say = |body: &str| {
        store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: body.to_string(),
            })
            .unwrap()
            .id
    };
    let a = say("alpha apple");
    let b = say("beta banana");
    let reply = reply(&store, "flywheel", a, "gamma grape");
    assert!(roots(&store, "alpha beta").is_empty(), "two threads");
    assert_eq!(roots(&store, "alpha"), [a]);
    assert_eq!(roots(&store, "beta"), [b]);
    assert_eq!(roots(&store, "alpha gamma"), [a], "a thread's reply");
    let hit = &store.search_topics(&words("gamma"), None).unwrap()[0];
    assert_eq!((hit.root, hit.posts.clone()), (a, vec![reply]));
    assert!(hit.last_at > 0);
}
