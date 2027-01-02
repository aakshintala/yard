//! The topic writes through a socket: reply, answer and note, with a
//! test per status code. Each is a session write, made in the session of an
//! enrolled passkey, but an answer to a keep-list question, which is signed.

use super::passkey::{
    Authenticator, enrolled, enrolled_in, enrolled_with, request, send_with, sign,
};
use super::topics::{N100, Q2, Q95};
use super::*;
use crate::ports::PortError;
use crate::ports::job_runner::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick};
use crate::store::{NewPost, PostKind, PostSkill, Topic};

/// `body` posted as JSON to `path`, in `phone`'s session.
pub(super) fn post_json(
    addr: SocketAddr,
    phone: &Authenticator,
    path: &str,
    body: &str,
) -> (String, Value) {
    let answer = request(addr, Some(&phone.session), "POST", path, body, None);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

pub(super) fn root(world: &World, sender: &str, to: &str, kind: PostKind, body: &str) -> i64 {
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
fn a_reply_goes_to_the_threads_subscribers_and_returns_its_post() {
    let (world, phone) = enrolled("w-reply");
    let note = root(&world, "owner", "surveyor", PostKind::Post, "look at t-3");
    let theirs = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(note),
            body: "looked".to_string(),
        })
        .unwrap();

    // The removed summary route, which an older app still presses, is an
    // unknown route.
    let old = format!("/api/topics/{note}/summary");
    let (status, value) = post_json(world.addr, &phone, &old, "{}");
    assert_eq!(
        (status.as_str(), &value["error"]),
        ("404", &json!("not_found"))
    );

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
            PostKind::Post,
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
    let note = root(&world, "owner", "surveyor", PostKind::Post, "hello");
    let path = format!("/api/topics/{note}/reply");
    for body in [
        r#"{"text": "  "}"#,
        r#"{"text": ""}"#,
        r#"{}"#,
        r#"["hi"]"#,
        r#"{"text": "hi", "extra": 1}"#,
        // The owner's reply is never quiet (console-api.md ticket 21).
        r#"{"text": "hi", "quiet": true}"#,
        "not json",
    ] {
        assert_eq!(refused(world.addr, &phone, &path, body), "400", "{body}");
    }
    // The owner replies in any open topic, and is subscribed by it.
    let between = root(&world, "flywheel", "surveyor", PostKind::Post, "roles");
    let path = format!("/api/topics/{between}/reply");
    let (status, _) = post_json(world.addr, &phone, &path, r#"{"text": "hi"}"#);
    assert_eq!(status, "200");
    assert!(
        topic(&world, between)
            .subscribers
            .contains(&"owner".to_string())
    );
    for path in [
        "/api/topics/9999/reply".to_string(),
        "/api/topics/x/reply".to_string(),
    ] {
        assert_eq!(
            refused(world.addr, &phone, &path, r#"{"text": "hi"}"#),
            "404"
        );
    }
    // A thread never closes: one `yardd` resolved still takes a reply.
    world
        .store
        .resolve_topic(note, crate::store::YARDD, None)
        .unwrap();
    let path = format!("/api/topics/{note}/reply");
    let (status, _) = post_json(world.addr, &phone, &path, r#"{"text": "hi"}"#);
    assert_eq!(status, "200");
    let kinds: Vec<PostKind> = topic(&world, note)
        .replies
        .iter()
        .map(|post| post.kind)
        .collect();
    assert_eq!(kinds, [PostKind::Event, PostKind::Post]);
    assert_eq!(
        topic(&world, between).replies.len(),
        1,
        "the owner's reply only"
    );
}

/// A reply carrying `seen` (t-364): 409 `stale` with the newer posts and
/// the newest id while another wrote after it, nothing stored; stored when
/// it names the newest; 400 for a `seen` outside the thread.
#[test]
fn a_reply_with_a_stale_seen_gets_409_stale_and_a_bad_one_400() {
    let (world, phone) = enrolled("w-reply-seen");
    let note = root(&world, "owner", "surveyor", PostKind::Post, "which?");
    // The newer post brings a skill, which the stale reply shows as `read` does.
    let brought = PostSkill {
        name: "method".into(),
        repo: "example/pack".into(),
        version: "abc123".into(),
        blob: "0123456789012345678901234567890123456789".into(),
    };
    let theirs = world.store.with_skills("surveyor", vec![brought], || {
        world
            .store
            .new_post(&NewPost {
                sender: "surveyor".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(note),
                body: "A".to_string(),
            })
            .unwrap()
    });
    // A second newer post brings no skill: it shows `skills: []`, not none.
    let plain = world
        .store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(note),
            body: "A2".to_string(),
        })
        .unwrap();
    // A file on the newer post comes with it, as `read --topic` gives it.
    let chart = world
        .store
        .add_file(
            "chart.png",
            &crate::store::picture_samples::png(4, 3),
            "surveyor",
            &world.config.file_limits(),
        )
        .unwrap();
    world
        .store
        .attach_files(theirs.id, &[chart.id], "surveyor")
        .unwrap();
    let path = format!("/api/topics/{note}/reply");
    let stale = format!(r#"{{"text": "B", "seen": {note}}}"#);
    let (status, value) = post_json(world.addr, &phone, &path, &stale);
    assert_eq!(status, "409", "{value}");
    assert_eq!(value["error"], "stale");
    assert_eq!(value["seen"], plain.id);
    assert_eq!(value["newer"][0]["id"], theirs.id);
    assert_eq!(value["newer"][0]["body"], "A");
    assert_eq!(value["newer"][0]["files"][0]["id"], chart.id);
    assert_eq!(value["newer"][0]["files"][0]["name"], "chart.png");
    assert_eq!(value["newer"][0]["skills"], json!(["method"]));
    assert_eq!(value["newer"][1]["id"], plain.id);
    assert_eq!(value["newer"][1]["skills"], json!([]));
    assert_eq!(topic(&world, note).replies.len(), 2, "nothing written");

    let other = root(&world, "owner", "flywheel", PostKind::Post, "elsewhere");
    for seen in [9999, other] {
        let body = format!(r#"{{"text": "B", "seen": {seen}}}"#);
        assert_eq!(refused(world.addr, &phone, &path, &body), "400", "{seen}");
    }
    assert_eq!(topic(&world, note).replies.len(), 2, "nothing written");

    let fresh = format!(r#"{{"text": "B", "seen": {}}}"#, plain.id);
    let (status, value) = post_json(world.addr, &phone, &path, &fresh);
    assert_eq!(status, "200", "{value}");

    // A resolved thread takes a `seen` reply too: a thread never closes.
    world
        .store
        .resolve_topic(note, crate::store::YARDD, None)
        .unwrap();
    let newest = topic(&world, note).replies.last().unwrap().id;
    let after = format!(r#"{{"text": "hi", "seen": {newest}}}"#);
    let (status, value) = post_json(world.addr, &phone, &path, &after);
    assert_eq!(status, "200", "{value}");
    let body = r#"{"text": "hi", "seen": 9999}"#;
    assert_eq!(refused(world.addr, &phone, &path, body), "400");
}

/// The three write paths, each at a target that would take the write.
fn write_paths(world: &World) -> [(String, &'static str); 3] {
    let note = root(world, "owner", "surveyor", PostKind::Post, "hello");
    let question = root(world, "surveyor", "owner", PostKind::Question, Q95);
    [
        (format!("/api/topics/{note}/reply"), r#"{"text": "hi"}"#),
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
    let settled = world.store.settled_topics("owner").unwrap();
    open.iter()
        .chain(&settled)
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

        let get = owner_get(&world, path);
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
    // Only its author answers a question for `all`, one written before a
    // question went to the owner only (t-695).
    let to_all = world
        .store
        .insert_old_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("all".to_string()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: None,
            body: Q95.to_string(),
        })
        .unwrap()
        .id;
    let path_all = format!("/api/questions/{to_all}/answer");
    assert_eq!(
        refused(world.addr, &phone, &path_all, r#"{"option": "A"}"#),
        "403"
    );
    assert!(topic(&world, to_all).open);
    let note = root(&world, "surveyor", "owner", PostKind::Post, "fyi");
    let report = root(&world, "surveyor", "owner", PostKind::Post, "done");
    for id in [note.to_string(), report.to_string(), "9999".to_string()] {
        let path = format!("/api/questions/{id}/answer");
        assert_eq!(
            refused(world.addr, &phone, &path, r#"{"option": "A"}"#),
            "404"
        );
    }
    assert_eq!(topic(&world, note).replies.len(), 0);
    world.store.resolve_topic(question, "yardd", None).unwrap();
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
        ("owner", "flywheel", PostKind::Post, "Check the Mac's disk.")
    );
    assert!(opened.waiting_on("flywheel").is_some());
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
fn an_answer_without_a_session_gets_401_and_writes_nothing() {
    sessionless_writes_nothing("w-answer-unsigned", 1);
}

#[test]
fn a_note_without_a_session_gets_401_and_writes_nothing() {
    sessionless_writes_nothing("w-note-unsigned", 2);
}

/// Posts sent as `sender` in the topics the owner is a party to, as a count.
fn sent_by(world: &World, sender: &str) -> i64 {
    let open = world.store.open_topics("owner").unwrap();
    let settled = world.store.settled_topics("owner").unwrap();
    open.iter()
        .chain(&settled)
        .flat_map(|t| std::iter::once(&t.root).chain(t.replies.iter()))
        .filter(|post| post.sender == sender)
        .count() as i64
}

#[test]
fn only_a_request_in_the_owners_session_writes_a_post_sent_as_the_owner() {
    let (world, phone) = enrolled("w-owner-only");
    let paths = write_paths(&world);
    let before = sent_by(&world, "owner");
    // Not the owner's session: none, a forged token, a role's name.
    for session in [None, Some("forged-token"), Some("surveyor"), Some("")] {
        for (path, body) in &paths {
            let answer = request(world.addr, session, "POST", path, body, None);
            assert_eq!(status(&answer), "401", "{session:?} {path}: {answer}");
        }
    }
    assert_eq!(
        sent_by(&world, "owner"),
        before,
        "nothing sent as the owner"
    );
    // The owner's session: each write goes in, sent as the owner.
    for (path, body) in &paths {
        let (code, value) = post_json(world.addr, &phone, path, body);
        assert_eq!(code, "200", "{path}: {value}");
    }
    assert_eq!(sent_by(&world, "owner"), before + 3, "reply, answer, note");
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
        (
            "/api/actions/stop-lane",
            r#"{"ticket": "t-1", "why": "stuck"}"#,
        ),
    ] {
        let answer = request(world.addr, s, "POST", path, body, None);
        assert_eq!(status(&answer), "401", "{path}: {answer}");
        let value: Value = serde_json::from_str(self::body(&answer)).unwrap();
        assert_eq!(value["error"], "assertion_required", "{value}");
    }
    assert_eq!(posts(&world), before, "nothing written");
    assert!(!world.shared.lock().paused);
    assert_eq!(world.store.pause().unwrap(), None, "no pause stored");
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
    use super::super::writes::{By, Target, run};
    let (store, _) = crate::store::testing::store();
    let roles = ["coordinator"];
    let note = |name: &str| {
        run(
            &store,
            &roles,
            "coordinator",
            &Target::Note(name.to_string()),
            br#"{"text": "hi"}"#,
            By {
                label: "phone",
                signed: false,
                signed_writes: false,
            },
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

/// `POST /api/decisions/{id}/confirm` is one-use, as an answer to a
/// keep-list question is: without its challenge it writes nothing; with it
/// the pending record holds and approves its item, once. A record that is
/// not pending is 409, a name that is no decision 404.
#[test]
fn a_confirmation_is_a_one_use_write_that_makes_a_pending_record_approve() {
    use crate::store::{AnswerSubject, KeepItem, LifeState, Terms};
    let (world, phone) = enrolled_with("w-confirm", false);
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let decision = world
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Yes, push it.",
                recorded_by: "surveyor",
                said_at: world.store.now(),
            },
            &Terms {
                asked: Some("May I push the workflow change?"),
                covers: Some("the one push"),
                keep_list: Some(KeepItem::Permissions),
                for_roles: vec!["coordinator".into()],
                ..Terms::default()
            },
        )
        .unwrap();
    let path = format!("/api/decisions/{}/confirm", decision.name());
    let approves = || {
        world
            .store
            .approves(AnswerSubject::Ticket(id), KeepItem::Permissions)
            .unwrap()
    };
    let s = Some(phone.session.as_str());
    let (code, value) = with_challenge(world.addr, s, &path, "{}", None);
    assert_eq!(code, "401", "{value}");
    assert_eq!(value["error"], "challenge_required", "{value}");
    assert!(!approves());

    let (code, value) = press(&world, &phone, &path, "{}");
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["state"], "holds", "{value}");
    assert_eq!(
        world.store.answer_state(&decision).unwrap(),
        LifeState::Holds
    );
    assert!(approves());
    let (code, value) = press(&world, &phone, &path, "{}");
    assert_eq!(code, "409", "{value}");
    let (code, value) = press(&world, &phone, "/api/decisions/D-9-9/confirm", "{}");
    assert_eq!(code, "404", "{value}");
}

/// "Confirm" pressed twice confirms once: one `decision.confirmed`, one
/// alert to the role the record is for, and the second press is 409.
#[test]
fn confirm_twice_confirms_once() {
    use crate::store::{DECISION_CONFIRMED, FOR_HEADLINE, KeepItem, Terms};
    let (world, phone) = enrolled_with("w-confirm-twice", false);
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let decision = world
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: Some(id),
                topic: None,
                text: "Yes, rotate it.",
                recorded_by: "surveyor",
                said_at: world.store.now(),
            },
            &Terms {
                asked: Some("May the deploy key be rotated?"),
                covers: Some("rotating the deploy key"),
                keep_list: Some(KeepItem::Credentials),
                for_roles: vec!["coordinator".into()],
                ..Terms::default()
            },
        )
        .unwrap();
    let path = format!("/api/decisions/{}/confirm", decision.name());
    let (code, value) = press(&world, &phone, &path, "{}");
    assert_eq!(code, "200", "{value}");
    let (code, value) = press(&world, &phone, &path, "{}");
    assert_eq!(code, "409", "{value}");
    let confirmed = world
        .store
        .events(id)
        .unwrap()
        .into_iter()
        .filter(|row| row.name == DECISION_CONFIRMED)
        .count();
    assert_eq!(confirmed, 1);
    let alerts = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.headline() == FOR_HEADLINE)
        .count();
    assert_eq!(alerts, 1);
}

/// `POST /api/decisions/{id}/end` is a session write: without a session it
/// writes nothing; with one it ends a record that holds, appending
/// `decision.ended` with the owner as actor. A record that does not hold
/// (ended, pending, used, replaced) is refused 409, a name that is no
/// decision 404.
#[test]
fn end_is_a_session_write_refused_for_a_record_that_does_not_hold() {
    use crate::store::{DECISION_ENDED, KeepItem, Life, LifeState, Terms};
    let (world, phone) = enrolled("w-end");
    let said = |ticket, text: &'static str| crate::store::OwnerSaid {
        ticket: Some(ticket),
        topic: None,
        text,
        recorded_by: "surveyor",
        said_at: world.store.now(),
    };
    let rule = crate::store::testing::ticket(&world.store, "rule", &[]).id;
    let standing = world
        .store
        .record_owner_said_with(
            &said(rule, "From now on, yes."),
            &Terms {
                asked: Some("May docs merge on green?"),
                covers: Some("merging docs-only tickets on green"),
                life: Life::Standing,
                ..Terms::default()
            },
        )
        .unwrap();
    let path = format!("/api/decisions/{}/end", standing.name());
    let answer = request(world.addr, None, "POST", &path, "{}", None);
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(
        world.store.answer_state(&standing).unwrap(),
        LifeState::Holds
    );

    let (code, value) = post_json(world.addr, &phone, &path, "{}");
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["state"], "ended", "{value}");
    assert_eq!(
        world.store.answer_state(&standing).unwrap(),
        LifeState::Ended
    );
    let ended: Vec<_> = world
        .store
        .events(rule)
        .unwrap()
        .into_iter()
        .filter(|row| row.name == DECISION_ENDED)
        .collect();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].payload["by"], "owner");
    // With no why the default is true from the console or the app (D-1099-1).
    assert_eq!(ended[0].payload["why"], "the owner ended it");
    assert_eq!(refused(world.addr, &phone, &path, "{}"), "409");

    let wait = crate::store::testing::ticket(&world.store, "wait", &[]).id;
    let pending = world
        .store
        .record_owner_said_with(
            &said(wait, "Yes, rotate it."),
            &Terms {
                asked: Some("May I rotate the key?"),
                covers: Some("rotating the deploy key"),
                keep_list: Some(KeepItem::Credentials),
                for_roles: vec!["coordinator".into()],
                ..Terms::default()
            },
        )
        .unwrap();
    let path = format!("/api/decisions/{}/end", pending.name());
    assert_eq!(refused(world.addr, &phone, &path, "{}"), "409");

    let once = crate::store::testing::ticket(&world.store, "once", &[]).id;
    let used = world
        .store
        .record_owner_said_with(
            &said(once, "Yes, rerun it."),
            &Terms {
                asked: Some("May I rerun it?"),
                covers: Some("one rerun"),
                ..Terms::default()
            },
        )
        .unwrap();
    world
        .store
        .use_decision(&used.name(), "surveyor", "reran it")
        .unwrap();
    let path = format!("/api/decisions/{}/end", used.name());
    assert_eq!(refused(world.addr, &phone, &path, "{}"), "409");

    // `yard decision end` takes a replaced record; the owner's "End" does not.
    let replaced = world.store.record_owner_said(&said(once, "No.")).unwrap();
    world
        .store
        .record_owner_said(&said(once, "Yes after all."))
        .unwrap();
    assert_eq!(
        world.store.answer_state(&replaced).unwrap(),
        LifeState::Replaced
    );
    let path = format!("/api/decisions/{}/end", replaced.name());
    assert_eq!(refused(world.addr, &phone, &path, "{}"), "409");
    assert_eq!(
        refused(world.addr, &phone, "/api/decisions/D-9-9/end", "{}"),
        "404"
    );
}

/// The ids of the owner's unread threads, as `GET /api/inbox` gives them.
fn unread_ids(world: &World, phone: &Authenticator) -> Vec<i64> {
    let answer = request(
        world.addr,
        Some(&phone.session),
        "GET",
        "/api/inbox",
        "",
        None,
    );
    assert_eq!(status(&answer), "200", "{answer}");
    let page: Value = serde_json::from_str(body(&answer)).unwrap();
    let unread = page["unread"].as_array().unwrap();
    unread.iter().map(|e| e["id"].as_i64().unwrap()).collect()
}

/// A record with its own thread that counts at once is not unread for the
/// owner, nor is it after their own "Not what I said" or End, or a role's
/// reply that does not tag them; a reply that tags them is (D-1451-1).
#[test]
fn a_record_that_counts_at_once_is_unread_only_once_a_reply_tags_the_owner() {
    let (world, phone) = enrolled("w-record-unread");
    let record = |title| {
        world
            .store
            .record_owner_said_with(
                &crate::store::OwnerSaid {
                    ticket: None,
                    topic: None,
                    text: "Yes, install it.",
                    recorded_by: "surveyor",
                    said_at: world.store.now(),
                },
                &crate::store::Terms {
                    title: Some(title),
                    ..Default::default()
                },
            )
            .unwrap()
    };
    let none = Vec::<i64>::new();
    let (retracted, ended) = (record("Retracted"), record("Ended"));
    assert_eq!(unread_ids(&world, &phone), none, "after the records");

    for (decision, write) in [(&retracted, "retract"), (&ended, "end")] {
        let path = format!("/api/decisions/{}/{write}", decision.name());
        let (code, value) = post_json(world.addr, &phone, &path, "{}");
        assert_eq!(code, "200", "{value}");
        assert_eq!(unread_ids(&world, &phone), none, "after {write}");
    }

    let root = ended.topic.unwrap();
    let reply = |tags: &[String]| {
        let post = NewPost {
            sender: "surveyor".into(),
            addressee: None,
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: "Which box?".into(),
        };
        world.store.new_post_tagged(&post, tags).unwrap();
    };
    world.store.subscribe_topic(root, "flywheel").unwrap();
    reply(&[]);
    assert_eq!(unread_ids(&world, &phone), none, "after an untagged reply");
    reply(&["owner".to_string()]);
    assert_eq!(unread_ids(&world, &phone), [root], "after a tag");
}

/// A one-use challenge for `path` and `body` in `phone`'s session, with
/// `[console] signed_writes` off: its id.
fn bare_challenge(world: &World, phone: &Authenticator, path: &str, body: &str) -> String {
    let asked = json!({"method": "POST", "path": path, "body": body}).to_string();
    let (code, value) = post_json(world.addr, phone, "/auth/challenge", &asked);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["assertion"], false, "{value}");
    assert!(value.get("publicKey").is_none(), "{value}");
    value["id"].as_str().unwrap().to_string()
}

/// `body` posted to `path` in `session` with the challenge `id`, when given:
/// the status and the JSON reply.
fn with_challenge(
    addr: SocketAddr,
    session: Option<&str>,
    path: &str,
    body: &str,
    id: Option<&str>,
) -> (String, Value) {
    let header = id.map_or(String::new(), |id| format!("X-Yard-Challenge: {id}\r\n"));
    let answer = send_with(addr, session, "POST", path, body, &header);
    let value = serde_json::from_str(self::body(&answer)).unwrap_or(Value::Null);
    (status(&answer).to_string(), value)
}

/// Challenge, then send: the press as the app makes it with
/// `signed_writes` off.
fn press(world: &World, phone: &Authenticator, path: &str, body: &str) -> (String, Value) {
    let id = bare_challenge(world, phone, path, body);
    with_challenge(world.addr, Some(&phone.session), path, body, Some(&id))
}

#[test]
fn with_signed_writes_off_a_session_and_a_challenge_answer_a_keep_list_question_and_pause() {
    let (world, phone) = enrolled_with("w-off-session", false);
    let path = keep_list_question(&world);
    let (code, value) = press(&world, &phone, &path, r#"{"option": "A"}"#);
    assert_eq!(code, "200", "{value}");
    let answers = world.store.owner_answers("switchyard").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].passkey.as_deref(), Some("phone"));
    assert!(!answers[0].signed);
    assert!(
        answers[0].approves,
        "a session answer to a keep-list question counts"
    );
    assert_eq!(answers[0].how(), "session");

    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/pause",
        r#"{"reason": "box upgrade"}"#,
    );
    assert_eq!(code, "200", "{value}");
    assert!(world.shared.lock().paused);
    let system: Value = serde_json::from_str(body(&owner_get(&world, "/api/system"))).unwrap();
    assert_eq!(system["launching"]["on"], false, "{system}");
    assert_eq!(system["launching"]["reason"], "box upgrade", "{system}");
    // The press is stored, so a restarted yardd is still paused.
    let stored = world.store.pause().unwrap().expect("a stored pause");
    assert_eq!(stored.by, "owner");
    assert_eq!(stored.reason.as_deref(), Some("box upgrade"));
    assert_eq!(Some(stored.since), world.shared.lock().paused_since);
}

#[test]
fn with_signed_writes_off_a_one_use_write_without_its_challenge_is_refused() {
    let (world, phone) = enrolled_with("w-off-no-challenge", false);
    let path = keep_list_question(&world);
    let s = Some(phone.session.as_str());
    for (path, body) in [
        (path.as_str(), r#"{"option": "A"}"#),
        ("/api/actions/pause", "{}"),
    ] {
        let (code, value) = with_challenge(world.addr, s, path, body, None);
        assert_eq!(code, "401", "{path}: {value}");
        assert_eq!(value["error"], "challenge_required", "{value}");
        // A challenge for another request does not do.
        let other = bare_challenge(&world, &phone, path, r#"{"option": "B"}"#);
        let (code, value) = with_challenge(world.addr, s, path, body, Some(&other));
        assert_eq!(code, "401", "{path}: {value}");
        assert_eq!(value["error"], "challenge_required", "{value}");
    }
    assert!(world.store.owner_answers("switchyard").unwrap().is_empty());
    assert!(!world.shared.lock().paused);
}

#[test]
fn with_signed_writes_on_the_challenge_asks_for_the_passkey() {
    let (world, phone) = enrolled("w-on-challenge");
    let asked = json!({"method": "POST", "path": "/api/actions/pause", "body": "{}"}).to_string();
    let (code, value) = post_json(world.addr, &phone, "/auth/challenge", &asked);
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["assertion"], true, "{value}");
    assert!(value["publicKey"]["challenge"].is_string(), "{value}");
}

#[test]
fn a_one_use_write_with_no_session_is_refused_under_either_setting() {
    for signed_writes in [false, true] {
        let (world, phone) = enrolled_with(&format!("w-no-session-{signed_writes}"), signed_writes);
        let path = keep_list_question(&world);
        // A challenge from a live session, sent without its cookie.
        let id =
            (!signed_writes).then(|| bare_challenge(&world, &phone, "/api/actions/pause", "{}"));
        for (path, body) in [
            (path.as_str(), r#"{"option": "A"}"#),
            ("/api/actions/pause", "{}"),
        ] {
            let (code, value) = with_challenge(world.addr, None, path, body, id.as_deref());
            assert_eq!(code, "401", "{path}: {value}");
            assert_eq!(value["error"], "sign_in", "{value}");
        }
        assert!(world.store.owner_answers("switchyard").unwrap().is_empty());
        assert!(!world.shared.lock().paused);
    }
}

#[test]
fn with_signed_writes_off_one_challenge_sent_twice_runs_once() {
    let (world, phone) = enrolled_with("w-off-twice", false);
    let path = keep_list_question(&world);
    let body = r#"{"option": "A"}"#;
    let id = bare_challenge(&world, &phone, &path, body);
    let s = Some(phone.session.as_str());
    let (code, value) = with_challenge(world.addr, s, &path, body, Some(&id));
    assert_eq!(code, "200", "{value}");
    let (code, value) = with_challenge(world.addr, s, &path, body, Some(&id));
    assert_eq!(code, "401", "{value}");
    assert_eq!(value["error"], "challenge_required", "{value}");
    assert_eq!(world.store.owner_answers("switchyard").unwrap().len(), 1);

    // At once: one of four runs.
    let id = bare_challenge(&world, &phone, "/api/actions/pause", "{}");
    let (addr, id) = (world.addr, id.as_str());
    let ran = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(move || with_challenge(addr, s, "/api/actions/pause", "{}", Some(id)).0)
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|c| c == "200")
            .count()
    });
    assert_eq!(ran, 1);
}

#[test]
fn with_signed_writes_off_an_answer_to_a_question_without_keep_list_approves_nothing() {
    let (world, phone) = enrolled_with("w-off-plain", false);
    let question = root(&world, "surveyor", "owner", PostKind::Question, Q95);
    let path = format!("/api/questions/{question}/answer");
    // A session write: no challenge is needed.
    let (code, value) = post_json(world.addr, &phone, &path, r#"{"option": "A"}"#);
    assert_eq!(code, "200", "{value}");
    let answers = world.store.owner_answers("surveyor").unwrap();
    assert_eq!(answers.len(), 1);
    assert!(!answers[0].approves);
    assert_eq!(answers[0].how(), "unsigned");
}

#[test]
fn resume_on_a_red_base_or_after_a_paused_reason_runs_only_with_confirm() {
    let (world, phone) = enrolled_with("w-off-resume", false);
    world
        .shared
        .lock()
        .red
        .insert("example/widgets".to_string());
    let (code, value) = press(&world, &phone, "/api/actions/pause", "{}");
    assert_eq!(code, "200", "{value}");

    // The challenge of a 409 is spent: the same one sent again is refused.
    let id = bare_challenge(&world, &phone, "/api/actions/resume", "{}");
    let s = Some(phone.session.as_str());
    let (code, value) = with_challenge(world.addr, s, "/api/actions/resume", "{}", Some(&id));
    assert_eq!(code, "409", "{value}");
    assert_eq!(value["error"], "confirm", "{value}");
    assert_eq!(
        value["detail"],
        json!(["The base branch of example/widgets is red"])
    );
    assert!(world.shared.lock().paused);
    let (code, value) = with_challenge(world.addr, s, "/api/actions/resume", "{}", Some(&id));
    assert_eq!(code, "401", "{value}");
    assert!(world.shared.lock().paused);

    // Checked at the press: a reason given since is named too.
    world.shared.lock().pause_reason = Some("box upgrade".to_string());
    let (code, value) = press(&world, &phone, "/api/actions/resume", "{}");
    assert_eq!(code, "409", "{value}");
    assert_eq!(
        value["detail"],
        json!([
            "Launching was paused: box upgrade",
            "The base branch of example/widgets is red"
        ])
    );
    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/resume",
        r#"{"confirm": true}"#,
    );
    assert_eq!(code, "200", "{value}");
    let state = world.shared.lock();
    assert!(!state.paused);
    assert!(state.pause_reason.is_none());
    drop(state);

    // Green and with no reason, a resume is one press.
    world.shared.lock().red.clear();
    let (code, value) = press(&world, &phone, "/api/actions/pause", "{}");
    assert_eq!(code, "200", "{value}");
    let (code, value) = press(&world, &phone, "/api/actions/resume", "{}");
    assert_eq!(code, "200", "{value}");
    assert!(!world.shared.lock().paused);
}

/// Make the next delete of a challenge fail the transaction at commit: a
/// trigger inserts a row whose deferred foreign key matches nothing.
fn fail_commit_after_a_challenge(world: &World) {
    let conn = rusqlite::Connection::open(&world.config.database).unwrap();
    conn.execute_batch(
        "CREATE TABLE zz_parent (id INTEGER PRIMARY KEY);
         CREATE TABLE zz_child (p INTEGER REFERENCES zz_parent (id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER zz_fail AFTER DELETE ON webauthn_challenges
         BEGIN INSERT INTO zz_child VALUES (1); END;",
    )
    .unwrap();
}

#[test]
fn pause_and_resume_change_nothing_when_the_commit_fails() {
    let (world, phone) = enrolled_with("w-off-commit", false);
    fail_commit_after_a_challenge(&world);
    let (code, value) = press(&world, &phone, "/api/actions/pause", "{}");
    assert_ne!(code, "200", "{value}");
    assert!(!world.shared.lock().paused, "a failed pause must not pause");

    world.shared.lock().paused = true;
    let (code, value) = press(&world, &phone, "/api/actions/resume", "{}");
    assert_ne!(code, "200", "{value}");
    assert!(
        world.shared.lock().paused,
        "a failed resume must not resume"
    );
}

#[test]
fn a_pause_reason_is_one_line_of_at_most_200_bytes() {
    let (world, phone) = enrolled_with("w-off-reason", false);
    for reason in ["two\nlines", &"x".repeat(201)] {
        let body = json!({ "reason": reason }).to_string();
        let (code, value) = press(&world, &phone, "/api/actions/pause", &body);
        assert_eq!(code, "400", "{value}");
    }
    assert!(!world.shared.lock().paused);
    let body = json!({ "reason": "x".repeat(200) }).to_string();
    let (code, value) = press(&world, &phone, "/api/actions/pause", &body);
    assert_eq!(code, "200", "{value}");
}

fn json_of(answer: &str) -> Value {
    serde_json::from_str(body(answer)).unwrap()
}

/// The posts recording presses on the board, oldest first.
fn actions(world: &World) -> Vec<crate::store::Post> {
    let mut posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts.retain(|post| world.store.is_press(post).unwrap());
    posts.sort_by_key(|post| post.id);
    posts
}

#[test]
fn a_pause_from_the_console_reports_the_owner_and_each_press_is_an_action_post() {
    let (world, phone) = enrolled_with("w-action-pause", false);
    let body = r#"{"reason": "box upgrade"}"#;
    let (code, value) = press(&world, &phone, "/api/actions/pause", body);
    assert_eq!(code, "200", "{value}");
    let system = json_of(&owner_get(&world, "/api/system"));
    assert_eq!(system["launching"]["paused_by"], "owner", "{system}");
    assert_eq!(
        system["launching"]["since"],
        world.store.now().0,
        "{system}"
    );

    // A resume refused for its reason took no effect, so it is no post.
    let (code, _) = press(&world, &phone, "/api/actions/resume", "{}");
    assert_eq!(code, "409");
    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/resume",
        r#"{"confirm": true}"#,
    );
    assert_eq!(code, "200", "{value}");
    let system = json_of(&owner_get(&world, "/api/system"));
    assert_eq!(system["launching"]["paused_by"], Value::Null, "{system}");
    assert_eq!(system["launching"]["since"], Value::Null, "{system}");

    let posts = actions(&world);
    let lines: Vec<&str> = posts.iter().map(|post| post.body.as_str()).collect();
    assert_eq!(
        lines,
        ["Paused launching: box upgrade", "Resumed launching"]
    );
    for post in &posts {
        assert_eq!(
            (post.sender.as_str(), post.addressee.as_str()),
            ("owner", "all")
        );
        assert_eq!((post.ticket, post.topic, post.reply_to), (None, None, None));
    }
    let activity = json_of(&owner_get(&world, "/api/activity"));
    let texts: Vec<&Value> = activity["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["text"])
        .collect();
    assert!(
        texts.contains(&&json!("You paused launching: box upgrade")),
        "{activity}"
    );
}

/// t-431: the owner's Stop whose report to flywheel cannot be posted still
/// stops the lane, and the answer says the report was not posted.
#[test]
fn stop_lane_tells_the_owner_when_the_report_to_flywheel_was_not_posted() {
    let (world, phone) = enrolled_with("w-action-stop-report-fails", false);
    let running = world
        .store
        .new_ticket(&crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "running".to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    let mine = crate::service::holder(&world.config.service.host);
    world
        .store
        .claim(running, &mine, Duration::from_secs(600))
        .unwrap();
    let run = world.store.start_run(running, "test-host").unwrap();
    world
        .store
        .new_job(run, running, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    rusqlite::Connection::open(&world.config.database)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_flywheel_post BEFORE INSERT ON posts
             WHEN NEW.addressee = 'flywheel' AND NEW.kind = 'post'
             BEGIN SELECT RAISE(ABORT, 'database is busy'); END;",
        )
        .unwrap();

    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/stop-lane",
        &json!({"ticket": running.to_string(), "why": "wrong approach"}).to_string(),
    );

    assert_eq!(code, "200", "{value}");
    let text = value["text"].as_str().unwrap();
    assert!(
        text.starts_with(&format!("Stopped {running}; it is parked")),
        "{text}"
    );
    assert!(
        text.contains("report to the role that takes the park was not posted"),
        "{text}"
    );
    assert_eq!(world.lanes.stopped(), [running]);
}

/// A stop revokes the lane's token, so it waits for the deploy, as `yard
/// lane stop` does (worker.md, section 9a).
#[test]
fn stop_lane_is_refused_while_a_deploy_is_not_confirmed() {
    let (world, phone) = enrolled_with("w-action-deploy", false);
    let id = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let deploy = world.store.begin_deploy("abc123", &[]).unwrap().unwrap();
    world
        .store
        .deploy_step(deploy.id, crate::store::DeployStep::Workers)
        .unwrap();
    let body = json!({"ticket": id.to_string(), "why": "wrong approach"}).to_string();

    let (code, value) = post_json(world.addr, &phone, "/api/actions/stop-lane", &body);

    assert_eq!(code, "409", "{value}");
    assert!(value.to_string().contains(&deploy.name()), "{value}");
    assert!(world.lanes.stopped().is_empty());
    assert!(world.store.parks().unwrap().is_empty());
}

#[test]
fn stop_lane_parks_a_running_ticket_stopped_and_stops_its_jobs() {
    let (world, phone) = enrolled_with("w-action-stop", false);
    let new = |title: &str| crate::store::NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: crate::store::TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: crate::types::Tier::Normal,
    };
    let running = world.store.new_ticket(&new("running")).unwrap().id;
    let idle = world.store.new_ticket(&new("idle")).unwrap().id;
    let closed = world.store.new_ticket(&new("closed")).unwrap().id;
    let lease = Duration::from_secs(600);
    let mine = crate::service::holder(&world.config.service.host);
    world.store.claim(running, &mine, lease).unwrap();
    world.store.close_ticket(closed).unwrap();
    let run = world.store.start_run(running, "test-host").unwrap();
    let job = world
        .store
        .new_job(run, running, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    *world.lanes.4.lock().unwrap() = Some(crate::ports::git::WorktreeState {
        head: crate::types::CommitSha("abc123".to_string()),
        uncommitted: vec!["src/new.rs".to_string()],
    });
    // A stop with no reason, or a blank one, is refused and writes nothing.
    for body in [
        json!({"ticket": running.to_string()}),
        json!({"ticket": running.to_string(), "why": "  "}),
    ] {
        let (code, value) = press(&world, &phone, "/api/actions/stop-lane", &body.to_string());
        assert_eq!(code, "400", "{value}");
    }
    assert!(world.lanes.stopped().is_empty());
    assert_eq!(world.store.events(running).unwrap().len(), 0);
    let stop = |id: String| {
        press(
            &world,
            &phone,
            "/api/actions/stop-lane",
            &json!({"ticket": id, "why": "wrong approach"}).to_string(),
        )
    };

    let (code, value) = stop(running.to_string());
    assert_eq!(code, "200", "{value}");
    let events = world.store.events(running).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["reason"], "stopped", "{:?}", last.payload);
    // The same record `yard job stop` writes: the reason, the head and the
    // uncommitted paths, and a report to flywheel, who takes the park.
    let stopped = events
        .iter()
        .find(|event| event.name == "job.stopped")
        .expect("job.stopped");
    assert_eq!(stopped.payload["job"], job.id.0);
    assert_eq!(stopped.payload["by"], "owner");
    assert_eq!(stopped.payload["why"], "wrong approach");
    assert_eq!(stopped.payload["head"], "abc123");
    assert_eq!(stopped.payload["uncommitted"], json!(["src/new.rs"]));
    let reports = world
        .store
        .read_posts(&crate::store::PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(crate::store::PostKind::Post),
            open_questions: false,
        })
        .unwrap();
    // The press is a `post` to `all` too: the report is the one to flywheel.
    let reports: Vec<_> = reports
        .into_iter()
        .filter(|post| post.addressee == "flywheel")
        .collect();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].sender, "owner");
    assert!(
        reports[0].body.contains("wrong approach"),
        "{:?}",
        reports[0]
    );
    assert_eq!(world.lanes.stopped(), [running]);
    let posts = actions(&world);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].ticket, Some(running));
    assert_eq!(posts[0].body, format!("Stopped {running}"));

    // Parked, unclaimed or closed: 409, and nothing written or stopped.
    for id in [running, idle, closed] {
        let (code, value) = stop(id.to_string());
        assert_eq!(code, "409", "{id}: {value}");
    }
    let (code, value) = stop("t-999".to_string());
    assert_eq!(code, "404", "{value}");
    assert_eq!(actions(&world).len(), 1);
    assert_eq!(world.lanes.stopped(), [running]);
}

#[test]
fn restart_role_names_a_role_and_with_nothing_running_answers_409_and_writes_nothing() {
    let (world, phone) = enrolled_with("w-action-role", false);
    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/restart-role",
        r#"{"role": "nobody"}"#,
    );
    assert_eq!(code, "404", "{value}");
    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/restart-role",
        r#"{"role": "flywheel"}"#,
    );
    assert_eq!(code, "409", "{value}");
    assert_eq!(value["error"], "flywheel has nothing running");
    assert!(actions(&world).is_empty());

    let config = crate::service::activation_test::activation_config(
        world.dir.path(),
        &world.config.database,
    );
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    let jobs = crate::ports::job_runner::fake::FakeJobRunner::new();
    jobs.hold(true);
    let post = root(&world, "owner", "flywheel", PostKind::Post, "Please help");
    let subject = crate::store::Subject::parse(&format!("post:{post}")).unwrap();
    let run = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    assert_eq!(
        crate::activations::tick(&store, &config, &jobs).unwrap(),
        vec![run.id]
    );
    let (code, value) = press(
        &world,
        &phone,
        "/api/actions/restart-role",
        r#"{"role": "flywheel"}"#,
    );
    assert_eq!(code, "200", "{value}");
    let next = crate::activations::tick(&store, &config, &jobs).unwrap();
    assert_eq!(
        store.activation(run.id).unwrap().end_reason,
        Some(crate::store::EndReason::Stopped)
    );
    let [next] = next.as_slice() else {
        panic!("{next:?}")
    };
    let restarted = store.activation(*next).unwrap();
    assert_eq!(restarted.subject, format!("post:{post}"));
    assert_eq!(restarted.state, crate::store::ActivationState::Running);
    assert_eq!(actions(&world).len(), 1);
}

#[test]
fn restart_workers_with_none_connected_says_so_and_writes_nothing() {
    let (world, phone) = enrolled_with("w-action-workers", false);
    let (code, value) = press(&world, &phone, "/api/actions/restart-workers", "{}");
    assert_eq!(code, "200", "{value}");
    assert_eq!(value["text"], "No worker is connected");
    assert!(actions(&world).is_empty());
}

#[test]
fn restart_workers_sends_restart_to_each_connected_worker_in_config_order() {
    use crate::ports::job_runner::remote::Connection;
    use std::io::BufRead;
    let world = world("w-action-order", Duration::from_secs(5));
    let mut config = world.config.clone();
    let template = config.hosts.values().next().unwrap().clone();
    for name in ["lane-a", "lane-b", "lane-c"] {
        let mut host = template.clone();
        host.worker_token = Some(PathBuf::from("token"));
        config.hosts.insert(name.to_string(), host);
    }
    // lane-a and lane-c have a worker connected; lane-b's is down.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut far = Vec::new();
    for name in ["lane-c", "lane-a"] {
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        far.push((name, std::io::BufReader::new(listener.accept().unwrap().0)));
        assert!(
            world
                .shared
                .workers
                .insert(Arc::new(Connection::new(name, near)))
        );
    }
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    let (restarted, down) = console.workers_up();
    assert_eq!(restarted, ["lane-a", "lane-c"]);
    assert_eq!(down, ["lane-b"]);
    for (_, reader) in &mut far {
        reader.get_ref().set_nonblocking(true).unwrap();
        let mut line = String::new();
        let nothing = reader.read_line(&mut line).unwrap_err();
        assert_eq!(nothing.kind(), std::io::ErrorKind::WouldBlock, "sent early");
        reader.get_ref().set_nonblocking(false).unwrap();
    }
    console.restart_workers(&restarted);
    for (name, reader) in &mut far {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"type\":\"restart\"}\n", "{name}");
    }
}

#[test]
fn an_action_post_is_a_post_whose_first_line_is_its_headline() {
    let (world, phone) = enrolled_with("w-action-headline", false);
    let (code, value) = press(&world, &phone, "/api/actions/pause", r#"{"reason": "r"}"#);
    assert_eq!(code, "200", "{value}");
    let post = &actions(&world)[0];
    assert_eq!(post.kind, PostKind::Post);
    assert_eq!(post.headline(), "Paused launching: r");
    assert_eq!(post.body, "Paused launching: r");
}

#[test]
fn a_press_that_changes_nothing_writes_no_action_post() {
    let (world, phone) = enrolled_with("w-action-noop", false);
    // Resume while launching is on.
    let (code, value) = press(&world, &phone, "/api/actions/resume", "{}");
    assert_eq!(code, "200", "{value}");
    assert!(actions(&world).is_empty());
    // The same pause twice: one post.
    for _ in 0..2 {
        let (code, _) = press(&world, &phone, "/api/actions/pause", r#"{"reason": "x"}"#);
        assert_eq!(code, "200");
    }
    assert_eq!(actions(&world).len(), 1);
    // A different reason is a change.
    let (code, _) = press(&world, &phone, "/api/actions/pause", r#"{"reason": "y"}"#);
    assert_eq!(code, "200");
    assert_eq!(actions(&world).len(), 2);
}

#[test]
fn restart_workers_sends_nothing_when_the_commit_fails() {
    use crate::ports::job_runner::remote::Connection;
    use std::io::BufRead;
    let more = "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n";
    let (world, phone) = enrolled_in(world_at(
        "w-action-restart-fail",
        Duration::from_secs(5),
        None,
        Some(false),
        more,
    ));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut far = std::io::BufReader::new(listener.accept().unwrap().0);
    assert!(
        world
            .shared
            .workers
            .insert(Arc::new(Connection::new("lane-b", near)))
    );
    // The commit fails after the challenge: the press answers an error, and
    // the message, sent only after the commit, has not gone.
    fail_commit_after_a_challenge(&world);
    let (code, value) = press(&world, &phone, "/api/actions/restart-workers", "{}");
    assert_ne!(code, "200", "{value}");
    far.get_ref().set_nonblocking(true).unwrap();
    let mut line = String::new();
    let nothing = far.read_line(&mut line).unwrap_err();
    assert_eq!(nothing.kind(), std::io::ErrorKind::WouldBlock, "{line}");
    assert!(actions(&world).is_empty());
}

/// A restart orders the workers, so it waits for the deploy, as `yard restart
/// workers` does (worker.md, section 9a).
#[test]
fn restart_workers_is_refused_while_a_deploy_is_not_confirmed() {
    use crate::ports::job_runner::remote::Connection;
    use std::io::BufRead;
    let more = "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n";
    let (world, phone) = enrolled_in(world_at(
        "w-action-restart-deploy",
        Duration::from_secs(5),
        None,
        Some(false),
        more,
    ));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut far = std::io::BufReader::new(listener.accept().unwrap().0);
    let connection = Arc::new(Connection::new("lane-b", near));
    assert!(world.shared.workers.insert(connection));
    let deploy = world.store.begin_deploy("abc123", &[]).unwrap().unwrap();
    world
        .store
        .deploy_step(deploy.id, crate::store::DeployStep::Workers)
        .unwrap();

    let (code, value) = post_json(world.addr, &phone, "/api/actions/restart-workers", "{}");

    assert_eq!(code, "409", "{value}");
    assert!(value.to_string().contains(&deploy.name()), "{value}");
    far.get_ref().set_nonblocking(true).unwrap();
    let mut line = String::new();
    let nothing = far.read_line(&mut line).unwrap_err();
    assert_eq!(nothing.kind(), std::io::ErrorKind::WouldBlock, "{line}");
    assert!(actions(&world).is_empty());

    world.store.confirm_deploy(deploy.id).unwrap();
    let (code, value) = press(&world, &phone, "/api/actions/restart-workers", "{}");
    assert_eq!(code, "200", "{value}");
    far.get_ref().set_nonblocking(false).unwrap();
    far.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"type\":\"restart\"}\n");
}

#[test]
fn a_stop_whose_job_stop_fails_is_retried_and_says_so() {
    let (world, phone) = enrolled_with("w-action-stop-fail", false);
    let ours = stoppable(&world, "ours", None);
    let other = stoppable(&world, "other", None);
    let (code, value) = stop(&world, &phone, ours);
    assert_eq!(code, "200", "{value}");
    assert!(!value["text"].as_str().unwrap().contains("tries again"));

    // The whole stop fails before it lists a job.
    world
        .lanes
        .1
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (code, value) = stop(&world, &phone, other);
    assert_eq!(code, "200", "{value}");
    assert!(world.shared.lock().unlisted.contains(&other));
    assert!(value["text"].as_str().unwrap().contains("tries again"));
}

#[test]
fn a_stop_whose_runner_cannot_cancel_one_job_says_so_though_the_stop_returns_ok() {
    let (world, phone) = enrolled_with("w-action-stop-one", false);
    let id = stoppable(&world, "t", None);
    world
        .lanes
        .2
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (code, value) = stop(&world, &phone, id);
    assert_eq!(code, "200", "{value}");
    assert!(world.shared.lock().unstopped.values().any(|t| *t == id));
    let text = value["text"].as_str().unwrap();
    assert!(text.contains("did not stop yet"), "{text}");
    assert!(text.contains("tries again"), "{text}");
}

#[test]
fn a_stop_takes_any_live_claim_and_scans_for_jobs_under_its_fence() {
    let (world, phone) = enrolled_with("w-action-stop-any", false);
    // A lane on a worker host, and one a role holds.
    let remote = stoppable(&world, "remote", Some("run@lane-b"));
    let role = stoppable(&world, "role", Some("flywheel"));
    for id in [remote, role] {
        let (code, value) = stop(&world, &phone, id);
        assert_eq!(code, "200", "{id}: {value}");
        let events = world.store.events(id).unwrap();
        assert_eq!(events.last().unwrap().payload["reason"], "stopped");
    }
    assert_eq!(world.lanes.stopped(), [remote, role]);
    // The scan ran with the fence held, so no start slips in after an
    // unpark and has its new job stopped.
    assert_eq!(*world.lanes.3.lock().unwrap(), [remote, role]);
    assert!(!world.shared.starts.is_stopping(remote));
}

/// A ticket holding a live claim under `holder`, by default this host's.
fn stoppable(world: &World, title: &str, holder: Option<&str>) -> crate::types::TicketId {
    let id = world
        .store
        .new_ticket(&crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    let mine = crate::service::holder(&world.config.service.host);
    let lease = Duration::from_secs(600);
    world
        .store
        .claim(id, holder.unwrap_or(&mine), lease)
        .unwrap();
    id
}

fn stop(world: &World, phone: &Authenticator, id: crate::types::TicketId) -> (String, Value) {
    press(
        world,
        phone,
        "/api/actions/stop-lane",
        &json!({"ticket": id.to_string(), "why": "wrong approach"}).to_string(),
    )
}

#[test]
fn restart_workers_tells_a_worker_that_dropped_after_the_read_it_was_not_restarted() {
    use crate::ports::job_runner::remote::Connection;
    let more = "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n";
    let (world, phone) = enrolled_in(world_at(
        "w-action-restart-miss",
        Duration::from_secs(5),
        None,
        Some(false),
        more,
    ));
    // The connection is registered, but its socket cannot be written to.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _far = listener.accept().unwrap().0;
    near.shutdown(std::net::Shutdown::Write).unwrap();
    assert!(
        world
            .shared
            .workers
            .insert(Arc::new(Connection::new("lane-b", near)))
    );
    let (code, value) = press(&world, &phone, "/api/actions/restart-workers", "{}");
    assert_eq!(code, "200", "{value}");
    let text = value["text"].as_str().unwrap();
    assert!(!text.contains("Restarted"), "{text}");
    assert!(text.contains("not reached: lane-b"), "{text}");
    // Nothing took effect, so there is no post to say otherwise.
    assert!(actions(&world).is_empty());
}

#[test]
fn restart_workers_posts_after_the_sends_naming_the_hosts_reached_and_not() {
    use crate::ports::job_runner::remote::Connection;
    use std::io::BufRead;
    let more = "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n\
                [hosts.lane-c]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n";
    let (world, phone) = enrolled_in(world_at(
        "w-action-restart-mixed",
        Duration::from_secs(5),
        None,
        Some(false),
        more,
    ));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // lane-b takes the message; lane-c's socket cannot be written to.
    let b = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut b_far = std::io::BufReader::new(listener.accept().unwrap().0);
    let c = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _c_far = listener.accept().unwrap().0;
    c.shutdown(std::net::Shutdown::Write).unwrap();
    for (name, near) in [("lane-b", b), ("lane-c", c)] {
        assert!(
            world
                .shared
                .workers
                .insert(Arc::new(Connection::new(name, near)))
        );
    }
    let (code, value) = press(&world, &phone, "/api/actions/restart-workers", "{}");
    assert_eq!(code, "200", "{value}");
    let mut line = String::new();
    b_far.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"type\":\"restart\"}\n");
    let expected = "Restarted the workers on lane-b; not reached: lane-c";
    assert_eq!(value["text"], expected);
    // The post goes through the redactor: the hosts are configured ones.
    let lines: Vec<String> = actions(&world).into_iter().map(|p| p.body).collect();
    assert_eq!(
        lines,
        ["Restarted the workers on [host]; not reached: [host]"]
    );
}

#[test]
fn a_pass_that_began_before_a_stop_cannot_start_a_job_or_write_after_it() {
    let (world, phone) = enrolled_with("w-action-fence", false);
    let ticket = world
        .store
        .new_ticket(&crate::store::NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "t".to_string(),
            body: String::new(),
            kind: crate::store::TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    let holder = crate::service::holder(&world.config.service.host);
    let lease = Duration::from_secs(600);
    world.store.claim(ticket, &holder, lease).unwrap();
    let held = crate::store::Held {
        ticket,
        holder: &holder,
        lease,
    };
    let run = world
        .store
        .start_run(ticket, &world.config.service.host)
        .unwrap();
    world
        .store
        .append_held(held, "tier.set", &json!({}))
        .expect("a write before the stop lands");
    let body = json!({"ticket": ticket.to_string(), "why": "wrong approach"}).to_string();
    let (code, value) = press(&world, &phone, "/api/actions/stop-lane", &body);
    assert_eq!(code, "200", "{value}");
    let job = world
        .store
        .reserve_job(held, run, crate::ports::job_runner::JobKind::Build, true);
    assert!(
        matches!(job, Err(crate::store::StoreError::ClaimLost { .. })),
        "{job:?}"
    );
    let write = world
        .store
        .append_held(held, "parked", &json!({"reason": "job_failed"}));
    assert!(matches!(
        write,
        Err(crate::store::StoreError::ClaimLost { .. })
    ));
    assert_eq!(
        world.store.events(ticket).unwrap().last().unwrap().payload["reason"],
        "stopped"
    );
}

#[test]
fn a_cli_pause_by_an_actor_is_an_action_post_and_an_activity_line_naming_them() {
    let (world, _phone) = enrolled_with("w-action-actor", false);
    world
        .store
        .action_post("flywheel", None, "Paused launching: maintenance")
        .unwrap();
    let activity = json_of(&owner_get(&world, "/api/activity"));
    let texts: Vec<&Value> = activity["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["text"])
        .collect();
    assert!(
        texts.contains(&&json!("Flywheel paused launching: maintenance")),
        "{activity}"
    );
}

/// A press of Stop, from a thread of its own: the status and the reply.
type Press = Box<dyn FnOnce() -> (String, Value) + Send>;

/// A job runner over the fakes whose first start presses Stop on `ticket`
/// with `press`, on a thread of its own, while the start is under way: past
/// the gate's read of the record, before the job runs. It lets the press go
/// as far as it can (to its answer, or to waiting on the start), then starts
/// the job, noting for each start whether the ticket's record showed a stop
/// and whether Stop's scan for the ticket's jobs had run. A wait for a job
/// first waits for the press's answer, so the pass reads the record after it.
struct StopAtStart {
    jobs: crate::ports::job_runner::fake::FakeJobRunner,
    /// A connection of its own, to read the record at each start.
    store: Store,
    shared: Arc<Shared>,
    lanes: Arc<Stops>,
    ticket: TicketId,
    press: std::cell::RefCell<Option<Press>>,
    pressing: std::cell::RefCell<Option<std::thread::JoinHandle<(String, Value)>>>,
    answer: std::cell::RefCell<Option<(String, Value)>>,
    /// For each start: (the record showed a stop, Stop's scan had run).
    seen: std::cell::RefCell<Vec<(bool, bool)>>,
}

impl StopAtStart {
    fn new(world: &World, ticket: TicketId, press: (String, String, String)) -> StopAtStart {
        let (session, body, challenge) = press;
        let addr = world.addr;
        let press = move || {
            let path = "/api/actions/stop-lane";
            with_challenge(addr, Some(&session), path, &body, Some(&challenge))
        };
        StopAtStart {
            jobs: crate::ports::job_runner::fake::FakeJobRunner::new(),
            store: Store::open(&world.config.database, world.clock.clone()).unwrap(),
            shared: world.shared.clone(),
            lanes: world.lanes.clone(),
            ticket,
            press: std::cell::RefCell::new(Some(Box::new(press))),
            pressing: std::cell::RefCell::new(None),
            answer: std::cell::RefCell::new(None),
            seen: std::cell::RefCell::new(Vec::new()),
        }
    }

    /// The press's answer, once it has one.
    fn answer(&self) -> (String, Value) {
        if let Some(pressing) = self.pressing.take() {
            *self.answer.borrow_mut() = Some(pressing.join().unwrap());
        }
        self.answer.borrow().clone().expect("Stop was pressed")
    }
}

impl JobRunner for StopAtStart {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        if let Some(press) = self.press.take() {
            let returned = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (done, shared) = (returned.clone(), self.shared.clone());
            *self.pressing.borrow_mut() = Some(std::thread::spawn(move || {
                let answer = press();
                done.store(true, Ordering::SeqCst);
                shared.starts.wake();
                answer
            }));
            // A press that does not wait on this start answers first, so a
            // start that ran past a Stop fails below instead of hanging.
            self.shared
                .starts
                .until_a_stop_waits(self.ticket, || returned.load(Ordering::SeqCst));
        }
        let events = self.store.events(self.ticket).unwrap();
        let stopped = crate::dispatcher::stopped(&events).is_some();
        let scanned = !self.lanes.stopped().is_empty();
        self.seen.borrow_mut().push((stopped, scanned));
        self.jobs.start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.answer();
        self.jobs.wait(job)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

/// A ticket on `example/widgets` named `title`.
fn widget(world: &World, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket(&new).unwrap().id
}

/// The session, body and spent-on-use challenge of a Stop of `id`, asked
/// for now so a press from another thread needs nothing of the world.
fn stop_press(world: &World, phone: &Authenticator, id: TicketId) -> (String, String, String) {
    let body = json!({"ticket": id.to_string(), "why": "wrong approach"}).to_string();
    let challenge = bare_challenge(world, phone, "/api/actions/stop-lane", &body);
    (phone.session.clone(), body, challenge)
}

/// The reasons of the ticket's parks, oldest first.
fn park_reasons(world: &World, id: TicketId) -> Vec<String> {
    let events = world.store.events(id).unwrap();
    events
        .iter()
        .filter(|event| event.name == "parked")
        .map(|event| event.payload["reason"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_check_that_waited_for_its_slot_starts_before_a_stop_parks_it_or_not_at_all() {
    let (world, phone) = enrolled_with("w-stop-slot", false);
    let id = widget(&world, "build");
    let mine = crate::service::holder(&world.config.service.host);
    let lease = Duration::from_secs(600);
    world.store.claim(id, &mine, lease).unwrap();
    let run = world
        .store
        .start_run(id, &world.config.service.host)
        .unwrap();
    let job = world.store.new_job(run, id, JobKind::Check).unwrap();
    // The host's one build slot is taken, so the check waits for it.
    world
        .shared
        .slots(&world.config.service.host)
        .reserve("b0", None);
    let runner = StopAtStart::new(&world, id, stop_press(&world, &phone, id));
    let config = world.config.clone();
    let clock: Arc<dyn Clock> = world.clock.clone();
    let shared = world.shared.clone();
    let spec = move |kind| JobSpec {
        edit: false,
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: id,
        ticket_kind: TicketKind::Task,
        kind,
        worktree: PathBuf::from("w"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    };

    let building = std::thread::spawn(move || {
        let store = Store::open(&config.database, clock).unwrap();
        let slots = shared.slots(&config.service.host);
        let gate = crate::service::gate::Gated {
            jobs: &runner,
            slots: &slots,
            review_slots: None,
            starts: &shared.starts,
            apply_caps: &|| Ok(()),
            clear: &|| {},
            need: &|_| crate::service::gate::Need::default(),
            store: &store,
            holder: &mine,
            lease,
            queue: Duration::from_secs(600),
            retry: Duration::from_secs(60),
            spend_factor: crate::config::Limits::DEFAULT.spend_factor,
            host_check: None,
            remote: None,
            paused: &|| None,
        };
        let build = gate.start(&job.key, &spec(JobKind::Check));
        let answer = runner.answer();
        // Once Stop has parked the ticket, a start reads the park. (Not a
        // check: the one build slot is the first check's.)
        let again = gate.start("t-1-review-1-99", &spec(JobKind::Review));
        (build, answer, again, runner.seen.take())
    });
    world
        .shared
        .slots(&world.config.service.host)
        .until_queued(1);
    world
        .shared
        .slots(&world.config.service.host)
        .free_key("b0");
    let (build, (code, value), again, seen) = building.join().unwrap();

    assert_eq!(code, "200", "{value}");
    assert!(build.is_ok(), "{build:?}");
    // The check started before the park, and before Stop's scan for the
    // ticket's jobs, which so finds it.
    assert_eq!(seen, [(false, false)]);
    assert_eq!(world.lanes.stopped(), [id]);
    assert_eq!(park_reasons(&world, id), ["stopped"]);
    let again = again.unwrap_err();
    assert!(matches!(again, PortError::ClaimLost { .. }), "{again}");
}

#[test]
fn a_pass_starting_its_job_as_stop_is_pressed_starts_it_before_the_park_then_stops() {
    let (world, phone) = enrolled_with("w-stop-pass", false);
    let id = widget(&world, "pass");
    let runner = StopAtStart::new(&world, id, stop_press(&world, &phone, id));
    let config = world.config.clone();
    let clock: Arc<dyn Clock> = world.clock.clone();
    let shared = world.shared.clone();

    // The pass reads its position, claims the ticket and reserves its first
    // job; Stop is pressed as the job starts.
    let passing = std::thread::spawn(move || {
        let store = Store::open(&config.database, clock).unwrap();
        let github = crate::ports::github::fake::FakeCodeHost::new();
        let git = crate::ports::git::fake::FakeGit::new();
        let ports = crate::service::Ports {
            store: &store,
            code_host: &github,
            jobs: &runner,
            git: &git,
        };
        let result = crate::service::run_pass(ports, &config, &shared, &config.service.host, id);
        (result, runner.answer(), runner.seen.take())
    });
    let (result, (code, value), seen) = passing.join().unwrap();

    assert_eq!(code, "200", "{value}");
    assert_eq!(seen, [(false, false)]);
    assert_eq!(world.lanes.stopped(), [id]);
    // The pass finds the ticket stopped: it lost its claim, which counts
    // toward no error streak, and parks nothing of its own.
    let error = result.unwrap_err();
    assert!(error.claim_lost(), "{error}");
    let runs = world.store.runs(id).unwrap();
    assert_eq!(runs.last().unwrap().outcome.as_deref(), Some("claim_lost"));
    assert_eq!(park_reasons(&world, id), ["stopped"]);
}

/// A post that is missing or in another thread is a bad request; a database
/// error on the lookup is not one: it stays a server failure.
#[test]
fn a_failed_post_lookup_is_a_server_error_not_a_bad_request() {
    use super::super::writes::in_root;
    use crate::store::StoreError;
    assert!(!in_root(Err(StoreError::NoPost(9)), 1).unwrap());
    assert!(!in_root(Err(StoreError::NotInTopic(9)), 1).unwrap());
    let db = StoreError::from(rusqlite::Error::InvalidQuery);
    let error = in_root(Err(db), 1).unwrap_err();
    assert_eq!(super::super::writes::Refusal::from(error).status, 500);
    for code in [rusqlite::ffi::SQLITE_BUSY, rusqlite::ffi::SQLITE_LOCKED] {
        let error = StoreError::from(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ));
        let refusal = super::super::writes::Refusal::from(error);
        assert_eq!(refusal.status, 503);
        assert_eq!(refusal.error, "busy");
        assert_eq!(
            refusal.detail,
            Some(json!("Yard is busy. Please try again."))
        );
    }
}

/// The design's card (console-cards.md, Example).
pub(super) fn example_card() -> Value {
    json!({
        "fields": [
            {"key": "day", "type": "date", "label": "Day"},
            {"key": "hosts", "type": "pick", "label": "Machines to restart", "many": true,
             "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]},
            {"key": "note", "type": "text", "label": "Anything to keep running", "lines": "many"}
        ],
        "buttons": [
            {"id": "go", "label": "Schedule it", "says": "Schedule the maintenance window", "primary": true},
            {"id": "skip", "label": "Not this week", "says": "No maintenance window this week"}
        ],
        "values": {"day": "2026-12-10", "hosts": ["box", "mac"], "note": ""}
    })
}

/// A question from `sender` to the owner, with `body` and `card`: its id.
pub(super) fn card_question(world: &World, sender: &str, body: &str, card: &Value) -> i64 {
    let id = root(world, sender, "owner", PostKind::Question, body);
    let post = world.store.post(id).unwrap();
    world.store.put_card(post, &card.to_string()).unwrap().id
}

#[test]
fn a_press_writes_the_buttons_says_the_changed_fields_and_card_answer() {
    let (world, phone) = enrolled("w-card-press");
    let question = card_question(&world, "surveyor", Q95, &example_card());
    world.store.set_owner_availability(false).unwrap();
    let path = format!("/api/questions/{question}/answer");
    let body = json!({"source": "go", "values": {
        "day": "2026-12-10", "hosts": ["box"], "note": "the review lane on t-231"}});
    let (status, value) = post_json(world.addr, &phone, &path, &body.to_string());
    assert_eq!(status, "200", "{value}");
    let answered = topic(&world, question);
    assert!(!answered.open, "the answer closes the question");
    let answer = &answered.replies[0];
    let availability = world.store.owner_availability().unwrap();
    assert!(availability.available);
    assert_eq!(availability.changed_at, Some(answer.at.0));
    assert_eq!(world.store.owner_last_heard().unwrap(), Some(answer.at.0));
    assert_eq!(
        (
            answer.sender.as_str(),
            answer.addressee.as_str(),
            answer.kind
        ),
        ("owner", "surveyor", PostKind::Answer)
    );
    assert_eq!(
        answer.body,
        "Schedule the maintenance window\nMachines to restart: The box\n\
         Anything to keep running: the review lane on t-231"
    );
    let read = super::tickets::json_of(&world, &format!("/api/topics/{question}"));
    let posts = read["posts"].as_array().unwrap();
    assert_eq!(posts[0]["card"]["v"], 1, "{}", posts[0]);
    assert!(
        posts[0]["card_text"]
            .as_str()
            .unwrap()
            .ends_with("[Schedule it] [Not this week]")
    );
    assert_eq!(posts[0]["card_answer"], Value::Null);
    assert_eq!(
        posts[1]["card_answer"],
        json!({"source": "go", "values": {"day": "2026-12-10", "hosts": ["box"],
            "note": "the review lane on t-231"}, "changed": ["hosts", "note"], "signed": false})
    );
    assert_eq!(posts[1]["card"], Value::Null);
}

#[test]
fn a_press_that_leaves_a_pick_at_null_is_written() {
    let (world, phone) = enrolled("w-card-null");
    let card = json!({
        "fields": [{"key": "host", "type": "pick", "label": "Host",
            "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]}],
        "buttons": [{"id": "go", "label": "Go", "says": "Go ahead"}],
        "values": {"host": null}
    });
    let question = card_question(&world, "surveyor", Q95, &card);
    let path = format!("/api/questions/{question}/answer");
    let body = r#"{"source": "go", "values": {"host": null}}"#;
    let (status, value) = post_json(world.addr, &phone, &path, body);
    assert_eq!(status, "200", "{value}");
    let answer = world
        .store
        .post(topic(&world, question).replies[0].id)
        .unwrap();
    assert_eq!(answer.body, "Go ahead");
    assert_eq!(
        answer.card_answer.unwrap(),
        json!({"source": "go", "values": {"host": null}, "changed": [], "signed": false})
    );
}

#[test]
fn a_press_is_refused_400_naming_what_is_wrong_and_writes_nothing() {
    let (world, phone) = enrolled("w-card-refused");
    let card = json!({
        "fields": [
            {"type": "note", "text": "Read this first."},
            {"key": "t", "type": "text", "label": "T"},
            {"key": "n", "type": "number", "label": "N", "min": 0, "max": 10, "step": 2},
            {"key": "d", "type": "date", "label": "D", "min": "2026-01-01"},
            {"key": "c", "type": "check", "label": "C"},
            {"key": "p", "type": "pick", "label": "P",
             "options": [{"label": "A", "value": "a"}, {"label": "B", "value": "b"}]},
            {"key": "m", "type": "pick", "label": "M", "many": true,
             "options": [{"label": "A", "value": "a"}, {"label": "B", "value": "b"}]}
        ],
        "buttons": [{"id": "go", "label": "Go", "says": "Go"}],
        "values": {"t": "", "n": 4, "d": "2026-02-01", "c": false, "p": null, "m": []}
    });
    let question = card_question(&world, "surveyor", Q95, &card);
    let path = format!("/api/questions/{question}/answer");
    let good = json!({"t": "", "n": 4, "d": "2026-02-01", "c": false, "p": null, "m": []});
    let with = |key: &str, value: Value| {
        let mut values = good.clone();
        values[key] = value;
        json!({"source": "go", "values": values}).to_string()
    };
    let without_t = {
        let mut values = good.clone();
        values.as_object_mut().unwrap().remove("t");
        json!({"source": "go", "values": values}).to_string()
    };
    for (body, names) in [
        (without_t, "`t` is missing"),
        (with("x", json!(1)), "`x`"),
        (with("t", json!(1)), "`t`"),
        (with("n", json!(3)), "`n`"),
        (with("n", json!(12)), "`n`"),
        (with("n", json!("4")), "`n`"),
        (with("d", json!("2025-12-31")), "`d`"),
        (with("d", json!("tomorrow")), "`d`"),
        (with("c", json!("yes")), "`c`"),
        (with("p", json!("z")), "`p`"),
        (with("p", json!(["a"])), "`p`"),
        (with("m", json!(["a", "a"])), "`m`"),
        (with("m", json!("a")), "`m`"),
        (
            json!({"source": "stop", "values": good}).to_string(),
            "`stop`",
        ),
        (json!({"source": "go"}).to_string(), "values"),
        (
            json!({"source": "go", "values": good, "text": "hi"}).to_string(),
            "text",
        ),
        (json!({"option": "A"}).to_string(), "has a card"),
    ] {
        let (status, value) = post_json(world.addr, &phone, &path, &body);
        assert_eq!(status, "400", "{body}: {value}");
        let error = value["error"].as_str().unwrap();
        assert!(error.contains(names), "{body}: {error} should name {names}");
    }
    assert!(
        topic(&world, question).replies.is_empty(),
        "nothing written"
    );
    assert!(topic(&world, question).open);
    // A question with no card takes no `source` or `values`.
    let plain = root(&world, "surveyor", "owner", PostKind::Question, Q95);
    let path = format!("/api/questions/{plain}/answer");
    for body in [r#"{"source": "go"}"#, r#"{"option": "A", "values": {}}"#] {
        assert_eq!(refused(world.addr, &phone, &path, body), "400", "{body}");
    }
    assert!(topic(&world, plain).replies.is_empty());
}

/// A press of `card`'s button `go` whose body is `size` bytes as sent, with
/// the three text fields filled with quote marks and backslashes.
fn heavy_press(size: usize) -> String {
    let fill = |n: usize| -> String { "\"\\".repeat(n / 2) };
    let shape = |a: &str, b: &str, c: &str| {
        json!({"source": "go", "values": {"a": a, "b": b, "c": c}}).to_string()
    };
    let empty = shape("", "", "").len();
    // Each raw character is two bytes once escaped; a text holds 8 KB raw.
    let mut left = size - empty;
    let mut parts = Vec::new();
    for _ in 0..3 {
        let raw = (left / 2).min(8 * 1024) & !1;
        parts.push(fill(raw));
        left -= raw * 2;
    }
    // What is left (under 4 bytes) is plain letters.
    parts[2].push_str(&"x".repeat(left));
    let body = shape(&parts[0], &parts[1], &parts[2]);
    assert_eq!(body.len(), size);
    body
}

#[test]
fn a_keep_list_card_takes_the_same_tier_and_24_kb_of_escapes_fits_its_challenge() {
    let (world, phone) = super::passkey::enrolled_with("w-card-keep-list", false);
    let card = json!({
        "fields": [
            {"key": "a", "type": "text", "label": "A", "lines": "many"},
            {"key": "b", "type": "text", "label": "B", "lines": "many"},
            {"key": "c", "type": "text", "label": "C", "lines": "many"}
        ],
        "buttons": [{"id": "go", "label": "Go", "says": "Install it now"}],
        "values": {"a": "", "b": "", "c": ""}
    });
    let question = card_question(&world, "switchyard", Q2, &card);
    let path = format!("/api/questions/{question}/answer");
    // Without its challenge, as a keep-list question without a card.
    let fits = heavy_press(crate::store::ANSWER_MAX_BYTES);
    let s = Some(phone.session.as_str());
    let answer = request(world.addr, s, "POST", &path, &fits, None);
    assert_eq!(status(&answer), "401", "{answer}");
    // One byte over: its challenge is given, and the write refuses it.
    let over = heavy_press(crate::store::ANSWER_MAX_BYTES + 1);
    let (code, value) = super::threads::pressed(&world, &phone, &path, &over);
    assert_eq!(code, "400", "{value}");
    assert!(
        value["error"].as_str().unwrap().contains("24576"),
        "{value}"
    );
    assert!(topic(&world, question).replies.is_empty());
    let (code, value) = super::threads::pressed(&world, &phone, &path, &fits);
    assert_eq!(code, "200", "{value}");
    let answer = world
        .store
        .post(topic(&world, question).replies[0].id)
        .unwrap();
    assert_eq!(
        answer.card_answer.unwrap()["changed"],
        json!(["a", "b", "c"])
    );
}

#[test]
fn a_signed_press_on_a_keep_list_card_is_stored_signed() {
    let (world, phone) = enrolled("w-card-signed");
    let card = json!({
        "fields": [{"key": "a", "type": "text", "label": "A", "lines": "one"}],
        "buttons": [{"id": "go", "label": "Go", "says": "Install it now"}],
        "values": {"a": "x"}
    });
    let question = card_question(&world, "switchyard", Q2, &card);
    let path = format!("/api/questions/{question}/answer");
    let body = r#"{"source": "go", "values": {"a": "y"}}"#;
    let s = Some(phone.session.as_str());
    // The session alone is refused; the passkey's signature answers.
    let answer = request(world.addr, s, "POST", &path, body, None);
    assert_eq!(status(&answer), "401", "{answer}");
    let assertion = sign(world.addr, &phone, &path, body);
    let answer = request(world.addr, s, "POST", &path, body, Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");
    let answers = world.store.owner_answers("switchyard").unwrap();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].passkey.as_deref(), Some("phone"));
    assert!(answers[0].signed);
    let card_answer = world.store.post(answers[0].post.id).unwrap().card_answer;
    assert_eq!(card_answer.unwrap()["signed"], true);
}

#[test]
fn a_second_press_on_an_answered_question_inside_an_open_thread_is_409() {
    let (world, phone) = enrolled_with("w-card-twice", false);
    let thread = root(&world, "surveyor", "owner", PostKind::Post, N100);
    // A question inside a thread, as one written before t-695 stands.
    let inner = world
        .store
        .insert_old_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: Some(thread),
            body: Q95.to_string(),
        })
        .unwrap();
    let inner = world
        .store
        .put_card(inner, &example_card().to_string())
        .unwrap()
        .id;
    let path = format!("/api/questions/{inner}/answer");
    let body = json!({"source": "skip", "values": {
        "day": "2026-12-10", "hosts": ["box"], "note": ""}})
    .to_string();
    let (code, value) = post_json(world.addr, &phone, &path, &body);
    assert_eq!(code, "200", "{value}");
    assert!(topic(&world, thread).open, "the thread stays open");
    let before = topic(&world, thread).replies.len();
    let (code, value) = post_json(world.addr, &phone, &path, &body);
    assert_eq!(code, "409", "{value}");
    assert_eq!(value["error"], "answered", "{value}");
    assert_eq!(topic(&world, thread).replies.len(), before);
}
