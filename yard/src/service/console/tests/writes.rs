//! The topic writes through a socket: reply, close, answer and note, with a
//! test per status code. Each is a session write, made in the session of an
//! enrolled passkey, but an answer to a keep-list question, which is signed.

use super::passkey::{Authenticator, enrolled, request, sign};
use super::topics::{Q2, Q95};
use super::*;
use crate::store::{NewPost, PostKind, Topic};

/// `body` posted as JSON to `path`, in `phone`'s session.
fn post_json(addr: SocketAddr, phone: &Authenticator, path: &str, body: &str) -> (String, Value) {
    let answer = request(addr, Some(&phone.session), "POST", path, body, None);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

fn root(world: &World, sender: &str, to: &str, kind: PostKind, body: &str) -> i64 {
    world
        .store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: Some(to.to_string()),
            kind,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap()
        .id
}

fn topic(world: &World, id: i64) -> Topic {
    world.store.topic(id).unwrap()
}

/// The status, and that the reply is `{"ok": false, "error": ...}`.
fn refused(addr: SocketAddr, phone: &Authenticator, path: &str, body: &str) -> String {
    let (status, value) = post_json(addr, phone, path, body);
    assert_eq!(value["ok"], false, "{path} {body}: {value}");
    assert!(value["error"].as_str().is_some_and(|e| !e.is_empty()));
    status
}

#[test]
fn a_reply_goes_to_the_other_party_and_returns_its_post() {
    let (world, phone) = enrolled("w-reply");
    let note = root(&world, "owner", "surveyor", PostKind::Note, "look at t-3");
    let theirs = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: None,
            kind: PostKind::Reply,
            ticket: None,
            reply_to: Some(note),
            body: "looked".to_string(),
        })
        .unwrap();

    // Any post in the topic names it.
    let path = format!("/api/topics/{}/reply", theirs.id);
    let (status, value) = post_json(world.addr, &phone, &path, r#"{"text": "thanks"}"#);
    assert_eq!(status, "200", "{value}");
    assert_eq!(value["ok"], true);
    assert!(value["text"].as_str().is_some());
    let written = world.store.post(value["post"].as_i64().unwrap()).unwrap();
    assert_eq!(
        (
            written.sender.as_str(),
            written.addressee.as_str(),
            written.kind,
            written.body.as_str(),
            written.topic,
            written.reply_to,
        ),
        (
            "owner",
            "surveyor",
            PostKind::Reply,
            "thanks",
            Some(note),
            Some(theirs.id)
        )
    );
    assert!(topic(&world, note).open);
}

#[test]
fn a_reply_is_refused_with_the_status_the_table_names() {
    let (world, phone) = enrolled("w-reply-refused");
    let note = root(&world, "owner", "surveyor", PostKind::Note, "hello");
    let path = format!("/api/topics/{note}/reply");
    for body in [
        r#"{"text": "  "}"#,
        r#"{"text": ""}"#,
        r#"{}"#,
        r#"["hi"]"#,
        r#"{"text": "hi", "extra": 1}"#,
        "not json",
    ] {
        assert_eq!(refused(world.addr, &phone, &path, body), "400", "{body}");
    }
    let between = root(&world, "flywheel", "surveyor", PostKind::Note, "roles");
    let path = format!("/api/topics/{between}/reply");
    assert_eq!(
        refused(world.addr, &phone, &path, r#"{"text": "hi"}"#),
        "403"
    );
    let report = root(&world, "surveyor", "owner", PostKind::Report, "done");
    for path in [
        "/api/topics/9999/reply".to_string(),
        "/api/topics/x/reply".to_string(),
        format!("/api/topics/{report}/reply"),
    ] {
        assert_eq!(
            refused(world.addr, &phone, &path, r#"{"text": "hi"}"#),
            "404"
        );
    }
    world.store.close_topic(note, "surveyor", None).unwrap();
    let path = format!("/api/topics/{note}/reply");
    assert_eq!(
        refused(world.addr, &phone, &path, r#"{"text": "hi"}"#),
        "409"
    );
    assert_eq!(topic(&world, note).replies.len(), 1, "nothing written");
    assert_eq!(topic(&world, between).replies.len(), 0, "nothing written");
}

/// The four write paths, each at a target that would take the write.
fn write_paths(world: &World) -> [(String, &'static str); 4] {
    let note = root(world, "owner", "surveyor", PostKind::Note, "hello");
    let closing = root(world, "owner", "flywheel", PostKind::Note, "hi");
    let question = root(world, "surveyor", "owner", PostKind::Question, Q95);
    [
        (format!("/api/topics/{note}/reply"), r#"{"text": "hi"}"#),
        (format!("/api/topics/{closing}/close"), "{}"),
        (
            format!("/api/questions/{question}/answer"),
            r#"{"option": "A"}"#,
        ),
        ("/api/roles/surveyor/notes".to_string(), r#"{"text": "hi"}"#),
    ]
}

/// The posts in every topic the owner is a party to, as a count.
fn posts(world: &World) -> usize {
    let open = world.store.open_topics("owner").unwrap();
    let closed = world.store.closed_topics("owner").unwrap();
    open.iter()
        .chain(&closed)
        .map(|t| 1 + t.replies.len())
        .sum()
}

#[test]
fn a_write_needs_json_under_the_size_limit_and_a_post() {
    let (world, phone) = enrolled("w-transport");
    let paths = write_paths(&world);
    let before = posts(&world);
    for (path, body) in &paths {
        for content_type in ["Content-Type: text/plain\r\n", ""] {
            let answer = send(
                world.addr,
                format!(
                    "POST {path} HTTP/1.1\r\nOrigin: http://{}\r\n{content_type}\
                     Cookie: yard_session={}\r\nContent-Length: {}\r\n\r\n{body}",
                    world.addr,
                    phone.session,
                    body.len()
                )
                .as_bytes(),
            );
            assert_eq!(status(&answer), "415", "{path} {content_type:?}");
            let value: Value = serde_json::from_str(self::body(&answer)).unwrap();
            assert_eq!(value["ok"], false);
        }

        let big = format!(
            "POST {path} HTTP/1.1\r\nOrigin: http://{}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n",
            world.addr,
            MAX_BODY + 1
        );
        let answer = send(world.addr, big.as_bytes());
        assert_eq!(status(&answer), "413", "{path}");
        let value: Value = serde_json::from_str(self::body(&answer)).unwrap();
        assert_eq!(value["ok"], false);

        let get = get(world.addr, path);
        assert_eq!(status(&get), "405", "{path}");
        assert_eq!(header(&get, "allow"), Some("POST"));
    }
    assert_eq!(posts(&world), before, "nothing written");

    let (path, body) = &paths[0];
    let charset = send(
        world.addr,
        format!(
            "POST {path} HTTP/1.1\r\nOrigin: http://{}\r\n\
             Content-Type: application/json; charset=utf-8\r\n\
             Cookie: yard_session={}\r\nContent-Length: {}\r\n\r\n{body}",
            world.addr,
            phone.session,
            body.len()
        )
        .as_bytes(),
    );
    assert_eq!(status(&charset), "200");
    assert_eq!(posts(&world), before + 1, "only the charset one");
}

#[test]
fn a_write_whose_body_ends_early_writes_nothing() {
    let (world, _phone) = enrolled("w-truncated");
    let paths = write_paths(&world);
    let before = posts(&world);
    for (path, body) in &paths {
        let mut stream = TcpStream::connect(world.addr).unwrap();
        let request = format!(
            "POST {path} HTTP/1.1\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len() + 8
        );
        stream.write_all(request.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert_eq!(status(&answer), "400", "{path}: {answer}");
    }
    assert_eq!(posts(&world), before, "nothing written");
}

#[test]
fn a_close_writes_a_closed_post_from_the_owner_with_or_without_text() {
    let (world, phone) = enrolled("w-close");
    let plain = root(&world, "surveyor", "owner", PostKind::Note, "fyi");
    let (status, value) = post_json(
        world.addr,
        &phone,
        &format!("/api/topics/{plain}/close"),
        "{}",
    );
    assert_eq!(status, "200", "{value}");
    assert_eq!(value["ok"], true);
    let closed = topic(&world, plain);
    assert!(!closed.open);
    let last = closed.replies.last().unwrap();
    assert_eq!(
        (
            last.sender.as_str(),
            last.addressee.as_str(),
            last.kind,
            last.body.as_str()
        ),
        ("owner", "surveyor", PostKind::Closed, "")
    );

    let worded = root(&world, "owner", "flywheel", PostKind::Note, "hi");
    let path = format!("/api/topics/{worded}/close");
    let (status, _) = post_json(world.addr, &phone, &path, r#"{"text": "done, thanks"}"#);
    assert_eq!(status, "200");
    assert_eq!(topic(&world, worded).replies[0].body, "done, thanks");
}

#[test]
fn a_close_is_refused_with_the_status_the_table_names() {
    let (world, phone) = enrolled("w-close-refused");
    let note = root(&world, "owner", "surveyor", PostKind::Note, "hello");
    let path = format!("/api/topics/{note}/close");
    for body in [
        r#"{"text": 3}"#,
        r#"{"text": null}"#,
        r#"{"other": "x"}"#,
        "[]",
        "",
    ] {
        assert_eq!(refused(world.addr, &phone, &path, body), "400", "{body}");
        assert!(topic(&world, note).open, "{body}");
    }
    // A topic for `all` someone else opened, and one between two roles.
    let theirs = root(&world, "surveyor", "all", PostKind::Note, "to all");
    let between = root(&world, "flywheel", "surveyor", PostKind::Note, "roles");
    for id in [theirs, between] {
        assert_eq!(
            refused(world.addr, &phone, &format!("/api/topics/{id}/close"), "{}"),
            "403"
        );
        assert!(topic(&world, id).open);
    }
    let report = root(&world, "surveyor", "owner", PostKind::Report, "done");
    for id in ["9999".to_string(), report.to_string()] {
        assert_eq!(
            refused(world.addr, &phone, &format!("/api/topics/{id}/close"), "{}"),
            "404"
        );
    }
    world.store.close_topic(note, "surveyor", None).unwrap();
    assert_eq!(refused(world.addr, &phone, &path, "{}"), "409");
    assert_eq!(topic(&world, note).replies.len(), 1, "nothing written");
}

#[test]
fn an_answer_writes_the_options_key_and_label_and_closes_the_question() {
    let (world, phone) = enrolled("w-answer");
    let question = root(&world, "surveyor", "owner", PostKind::Question, Q95);
    let path = format!("/api/questions/{question}/answer");
    let (status, value) = post_json(world.addr, &phone, &path, r#"{"option": "A"}"#);
    assert_eq!(status, "200", "{value}");
    assert_eq!(value["ok"], true);
    let answered = topic(&world, question);
    assert!(!answered.open);
    let answer = &answered.replies[0];
    assert_eq!(
        (
            answer.sender.as_str(),
            answer.addressee.as_str(),
            answer.kind,
            answer.body.as_str()
        ),
        ("owner", "surveyor", PostKind::Answer, "A. Pause on battery")
    );
}

#[test]
fn an_answer_is_refused_with_the_status_the_table_names() {
    let (world, phone) = enrolled("w-answer-refused");
    let question = root(&world, "surveyor", "owner", PostKind::Question, Q95);
    let path = format!("/api/questions/{question}/answer");
    for body in [
        r#"{"option": "C"}"#,
        r#"{"option": "a"}"#,
        r#"{}"#,
        "[\"A\"]",
    ] {
        assert_eq!(refused(world.addr, &phone, &path, body), "400", "{body}");
    }
    let to_all = root(&world, "surveyor", "all", PostKind::Question, Q95);
    let between = root(&world, "flywheel", "surveyor", PostKind::Question, Q95);
    for id in [to_all, between] {
        let path = format!("/api/questions/{id}/answer");
        assert_eq!(
            refused(world.addr, &phone, &path, r#"{"option": "A"}"#),
            "403"
        );
        assert!(topic(&world, id).open);
    }
    let note = root(&world, "surveyor", "owner", PostKind::Note, "fyi");
    let report = root(&world, "surveyor", "owner", PostKind::Report, "done");
    for id in [note.to_string(), report.to_string(), "9999".to_string()] {
        let path = format!("/api/questions/{id}/answer");
        assert_eq!(
            refused(world.addr, &phone, &path, r#"{"option": "A"}"#),
            "404"
        );
    }
    assert_eq!(topic(&world, note).replies.len(), 0);
    world.store.close_topic(question, "surveyor", None).unwrap();
    assert_eq!(
        refused(world.addr, &phone, &path, r#"{"option": "A"}"#),
        "409"
    );
    assert_eq!(topic(&world, question).replies.len(), 1, "nothing written");
}

#[test]
fn a_note_opens_a_topic_with_the_role_and_returns_its_id() {
    let (world, phone) = enrolled("w-note");
    let (status, value) = post_json(
        world.addr,
        &phone,
        "/api/roles/flywheel/notes",
        r#"{"text": "Check the Mac's disk."}"#,
    );
    assert_eq!(status, "200", "{value}");
    assert_eq!(value["ok"], true);
    let opened = topic(&world, value["topic"].as_i64().unwrap());
    assert!(opened.open);
    assert_eq!(
        (
            opened.root.sender.as_str(),
            opened.root.addressee.as_str(),
            opened.root.kind,
            opened.root.body.as_str()
        ),
        ("owner", "flywheel", PostKind::Note, "Check the Mac's disk.")
    );
    assert_eq!(opened.owes.as_deref(), Some("flywheel"));
}

#[test]
fn a_note_is_refused_with_the_status_the_table_names() {
    let (world, phone) = enrolled("w-note-refused");
    for body in [r#"{"text": " \n "}"#, r#"{}"#, r#"{"text": null}"#] {
        assert_eq!(
            refused(world.addr, &phone, "/api/roles/surveyor/notes", body),
            "400",
            "{body}"
        );
    }
    for name in ["nobody", "owner", "all", "lane:t-3"] {
        let path = format!("/api/roles/{name}/notes");
        assert_eq!(
            refused(world.addr, &phone, &path, r#"{"text": "hi"}"#),
            "404"
        );
    }
    assert!(world.store.open_topics("owner").unwrap().is_empty());
}

/// The write at `paths[at]` sent with no session: 401 `sign_in`, and nothing
/// written, even with a good assertion.
fn sessionless_writes_nothing(name: &str, at: usize) {
    let (world, phone) = enrolled(name);
    let (path, body) = &write_paths(&world)[at];
    let before = posts(&world);
    let assertion = sign(world.addr, &phone, path, body);
    for assertion in [None, Some(assertion.as_str())] {
        let answer = request(world.addr, None, "POST", path, body, assertion);
        assert_eq!(status(&answer), "401", "{path}: {answer}");
        let value: Value = serde_json::from_str(self::body(&answer)).unwrap();
        assert_eq!(value["error"], "sign_in", "{value}");
    }
    assert_eq!(posts(&world), before, "nothing written");
}

#[test]
fn a_reply_without_a_session_gets_401_and_writes_nothing() {
    sessionless_writes_nothing("w-reply-unsigned", 0);
}

#[test]
fn a_close_without_a_session_gets_401_and_writes_nothing() {
    sessionless_writes_nothing("w-close-unsigned", 1);
}

#[test]
fn an_answer_without_a_session_gets_401_and_writes_nothing() {
    sessionless_writes_nothing("w-answer-unsigned", 2);
}

#[test]
fn a_note_without_a_session_gets_401_and_writes_nothing() {
    sessionless_writes_nothing("w-note-unsigned", 3);
}

#[test]
fn session_writes_are_recorded_with_the_passkey_label_and_unsigned() {
    let (world, phone) = enrolled("w-recorded");
    let paths = write_paths(&world);
    for (path, body) in &paths {
        let (status, value) = post_json(world.addr, &phone, path, body);
        assert_eq!(status, "200", "{path}: {value}");
    }
    let answers = world.store.owner_answers("surveyor").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].passkey.as_deref(), Some("phone"));
    assert!(!answers[0].signed);
}

/// A keep-list question to the owner, and the path of its answer.
fn keep_list_question(world: &World) -> String {
    let question = root(world, "switchyard", "owner", PostKind::Question, Q2);
    format!("/api/questions/{question}/answer")
}

#[test]
fn a_session_alone_cannot_answer_a_keep_list_question_or_press_a_button() {
    let (world, phone) = enrolled("w-keep-list");
    let path = keep_list_question(&world);
    let before = posts(&world);
    let s = Some(phone.session.as_str());
    for (path, body) in [
        (path.as_str(), r#"{"option": "A"}"#),
        ("/api/actions/pause", "{}"),
        ("/api/actions/resume", "{}"),
        ("/api/actions/stop-lane", r#"{"ticket": "t-1"}"#),
    ] {
        let answer = request(world.addr, s, "POST", path, body, None);
        assert_eq!(status(&answer), "401", "{path}: {answer}");
        let value: Value = serde_json::from_str(self::body(&answer)).unwrap();
        assert_eq!(value["error"], "assertion_required", "{value}");
    }
    assert_eq!(posts(&world), before, "nothing written");
    assert!(!world.shared.lock().paused);
}

#[test]
fn a_signed_answer_to_a_keep_list_question_is_stored_signed() {
    let (world, phone) = enrolled("w-keep-list-signed");
    let path = keep_list_question(&world);
    let body = r#"{"option": "A"}"#;
    let assertion = sign(world.addr, &phone, &path, body);
    let s = Some(phone.session.as_str());
    let answer = request(world.addr, s, "POST", &path, body, Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");
    let answers = world.store.owner_answers("switchyard").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].post.body, "A. Install it now");
    assert_eq!(answers[0].passkey.as_deref(), Some("phone"));
    assert!(answers[0].signed);
}

#[test]
fn a_refused_signed_answer_leaves_its_challenge_for_a_retry() {
    let (world, phone) = enrolled("w-keep-list-retry");
    let path = keep_list_question(&world);
    let s = Some(phone.session.as_str());
    // An option the question lacks: the write fails, and nothing is consumed.
    let body = r#"{"option": "Z"}"#;
    let assertion = sign(world.addr, &phone, &path, body);
    let answer = request(world.addr, s, "POST", &path, body, Some(&assertion));
    assert_eq!(status(&answer), "400", "{answer}");
    let answer = request(world.addr, s, "POST", &path, body, Some(&assertion));
    assert_eq!(status(&answer), "400", "{answer}");
    assert!(world.store.owner_answers("switchyard").unwrap().is_empty());
}

#[test]
fn two_submissions_of_one_signed_answer_at_once_answer_once() {
    let (world, phone) = enrolled("w-keep-list-race");
    let path = keep_list_question(&world);
    let body = r#"{"option": "B"}"#;
    let assertion = sign(world.addr, &phone, &path, body);
    let (addr, s) = (world.addr, Some(phone.session.as_str()));
    let (path, assertion) = (path.as_str(), assertion.as_str());
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| scope.spawn(move || request(addr, s, "POST", path, body, Some(assertion))))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let ran = answers.iter().filter(|a| status(a) == "200").count();
    assert_eq!(ran, 1, "{answers:?}");
    assert_eq!(world.store.owner_answers("switchyard").unwrap().len(), 1);
}

#[test]
fn a_note_goes_only_to_a_role_the_config_names() {
    use super::super::writes::{Target, run};
    let (store, _) = crate::store::testing::store();
    let roles = ["coordinator"];
    let note = |name: &str| {
        run(
            &store,
            &roles,
            &Target::Note(name.to_string()),
            br#"{"text": "hi"}"#,
        )
    };
    assert!(note("coordinator").is_ok());
    assert_eq!(note("surveyor").unwrap_err().status, 404);
}

/// `POST /api/decisions/{id}/retract` is a session write: with a session it
/// retracts an owner answer recorded in session, once; without one it
/// writes nothing. A name that is no decision is 404.
#[test]
fn a_retraction_is_a_session_write() {
    let (world, phone) = enrolled("w-retract");
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let decision = world
        .store
        .record_owner_said(&crate::store::OwnerSaid {
            ticket: Some(id),
            topic: None,
            text: "Yes.",
            recorded_by: "surveyor",
            said_at: world.store.now(),
        })
        .unwrap();
    let path = format!("/api/decisions/{}/retract", decision.name());
    let answer = request(world.addr, None, "POST", &path, "{}", None);
    assert_eq!(status(&answer), "401", "{answer}");
    assert!(world.store.decisions(id).unwrap()[0].settled());

    let (status, value) = post_json(world.addr, &phone, &path, "{}");
    assert_eq!(status, "200", "{value}");
    assert_eq!(value["ok"], true);
    assert!(!world.store.decisions(id).unwrap()[0].settled());
    assert_eq!(refused(world.addr, &phone, &path, "{}"), "409");
    assert_eq!(
        refused(world.addr, &phone, "/api/decisions/D-9-9/retract", "{}"),
        "404"
    );
}
