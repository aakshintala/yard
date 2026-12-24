//! What is sealed of a post's message for the app (app.md, Encrypted
//! notifications; D-1505-1), and that none of it is in the clear.

use serde_json::{Value, json};

use super::apns::{SETTINGS, TOKEN, app_bench, device_key, key_file, open, p8, payload};
use super::*;
use crate::push::apns::{self, PAYLOAD_MAX_BYTES};
use crate::store::FileLimits;

/// A bench with one keyed app device, sent every reply.
struct Phone {
    bench: Bench,
    private: <apns::Kem as hpke::Kem>::PrivateKey,
}

fn phone(name: &str) -> Phone {
    let (bench, _, _) = app_bench(name, 0o600);
    keyed(bench)
}

fn keyed(bench: Bench) -> Phone {
    let (private, key) = device_key();
    bench.keyed_app(TOKEN, "production", Some(&key));
    bench.switches(|s| s.replies = true);
    Phone { bench, private }
}

impl Phone {
    /// The one notification now due: its bytes and what the device opens.
    fn next(&mut self) -> (Vec<u8>, Value) {
        let got = self.bench.tick();
        assert_eq!(got.len(), 1);
        let opened = open(&payload(&got[0]), &self.private);
        (got[0].body.clone(), opened)
    }

    /// A new thread of the owner's, "Release notes", for a role to post in.
    fn thread(&mut self) -> i64 {
        let root = self
            .bench
            .post(OWNER, "surveyor", PostKind::Post, None, "Release notes");
        self.bench.tick();
        root
    }

    /// What is sealed for the role's post `body` in a new thread, with
    /// `files` on it. A file with an empty name is one sent without a name, as
    /// the app sends a pasted image.
    fn said(&mut self, body: &str, files: Files) -> (Vec<u8>, Value) {
        let root = self.thread();
        let post = self
            .bench
            .post("surveyor", OWNER, PostKind::Post, Some(root), body);
        let limits = FileLimits {
            floor_bytes: 0,
            ..FileLimits::default()
        };
        let ids: Vec<i64> = files
            .iter()
            .map(|(name, bytes)| {
                let store = &self.bench.store;
                let file = match name.is_empty() {
                    true => store.add_unnamed_file("pasted-1.png", bytes, "surveyor", &limits),
                    false => store.add_file(name, bytes, "surveyor", &limits),
                };
                file.unwrap().id
            })
            .collect();
        self.bench
            .store
            .attach_files(post, &ids, "surveyor")
            .unwrap();
        self.next()
    }
}

/// Each file's name and bytes.
type Files<'a> = &'a [(&'a str, &'a [u8])];

/// The text of `body` in a thread titled "Release notes".
fn text_of(phone: &mut Phone, body: &str) -> String {
    let (_, sealed) = phone.said(body, &[]);
    assert_eq!(sealed["subtitle"], "Release notes", "{sealed}");
    sealed["text"].as_str().unwrap().to_string()
}

#[test]
fn a_roles_post_a_question_and_a_card_are_sealed_with_what_they_say() {
    let mut phone = phone("text-kinds");
    let (_, sealed) = phone.said("The draft is ready.", &[]);
    assert_eq!(sealed["title"], "Release notes");
    assert_eq!(sealed["subtitle"], "Release notes");
    assert_eq!(sealed["text"], "The draft is ready.");

    phone.bench.post(
        "surveyor",
        OWNER,
        PostKind::Question,
        None,
        &json!({
            "topic": "yard",
            "keep_list": false,
            "title": "Which day do we ship?",
            "context": ["Monday has the review."],
            "options": [],
            "recommendation": "Tuesday.",
        })
        .to_string(),
    );
    let (_, sealed) = phone.next();
    assert_eq!(sealed["text"], "Which day do we ship?");
    assert!(sealed.get("subtitle").is_none(), "{sealed}");

    let root = phone.thread();
    crate::store::testing::yardd_reply(
        &phone.bench.store,
        root,
        OWNER,
        ("The build is **parked**", "It needs a key.", "detail"),
    );
    let (_, sealed) = phone.next();
    assert_eq!(sealed["text"], "The build is parked");
    assert_eq!(sealed["subtitle"], "Release notes");
}

#[test]
fn markdown_is_sealed_as_plain_words_and_a_long_post_is_cut_on_a_word() {
    let mut phone = phone("text-words");
    let text = text_of(
        &mut phone,
        "## Done\n\n- **Fixed** the [flaky test](https://example.com/run) in `push`\n\
         - ~~old~~ Vec<String>\n\n```\nsecret_code()\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n",
    );
    assert_eq!(text, "Done Fixed the flaky test in push old Vec<String>");

    let text = text_of(&mut phone, &"word ".repeat(200));
    assert!(text.len() <= 400, "{}", text.len());
    assert!(text.ends_with("word…"), "{text}");
}

#[test]
fn a_subtitle_that_the_title_or_the_message_says_is_left_out() {
    let mut phone = phone("text-repeats");
    let (_, sealed) = phone.said("  release NOTES are up", &[]);
    assert_eq!(sealed["text"], "release NOTES are up");
    assert!(sealed.get("subtitle").is_none(), "{sealed}");
}

#[test]
fn a_post_with_no_words_is_named_by_what_it_holds() {
    let mut phone = phone("text-holds");
    let code = "```\nlet x = 1;\n```";
    let table = "| a |\n|---|\n| 1 |";
    assert_eq!(text_of(&mut phone, code), "Code");
    assert_eq!(text_of(&mut phone, table), "Table");
    assert_eq!(text_of(&mut phone, &format!("{code}\n\n{table}")), "Code");
    assert_eq!(text_of(&mut phone, &format!("{table}\n\n{code}")), "Table");
    assert_eq!(text_of(&mut phone, &format!("See:\n\n{code}")), "See:");

    let png: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
    let note: &[u8] = b"note";
    let cases: [(&str, Files, &str); 10] = [
        ("---", &[("plan.txt", note)], "plan.txt"),
        (
            "---",
            &[("plan.txt", note), ("log.txt", note), ("shot.png", png)],
            "plan.txt and 2 more",
        ),
        ("---", &[("", png)], "Picture"),
        ("---", &[("", png), ("", png)], "2 pictures"),
        // A name its sender gave, though a client makes the same ones.
        ("---", &[("image.png", png)], "image.png"),
        ("---", &[("file.png", png)], "file.png"),
        ("---", &[("pasted-1.png", png)], "pasted-1.png"),
        (
            "---",
            &[("pasted-1.png", png), ("image.png", png)],
            "pasted-1.png and 1 more",
        ),
        (code, &[("plan.txt", note)], "plan.txt"),
        ("Here it is.", &[("plan.txt", note)], "Here it is."),
    ];
    for (body, files, expected) in cases {
        let (_, sealed) = phone.said(body, files);
        assert_eq!(sealed["text"], expected, "{body:?}");
    }

    // Nothing to say: the app leaves the fixed line as it came, under the
    // thread's title.
    let (_, sealed) = phone.said("---", &[]);
    assert_eq!(sealed["text"], "");
    assert_eq!(sealed["subtitle"], "Release notes");
}

#[test]
fn a_thread_inside_a_direct_conversation_shows_its_own_title() {
    let mut phone = phone("text-direct");
    phone
        .bench
        .store
        .open_standing_topics(&["flywheel"])
        .unwrap();
    phone.bench.tick();
    phone.bench.pass(Duration::from_secs(60));
    let standing = phone
        .bench
        .store
        .standing_topic("flywheel")
        .unwrap()
        .unwrap();
    phone.bench.post(
        "flywheel",
        "all",
        PostKind::Post,
        Some(standing),
        "Filed t-9.",
    );
    // The role's name is the title already.
    let (_, sealed) = phone.next();
    assert_eq!(sealed["text"], "Filed t-9.");
    assert!(sealed.get("subtitle").is_none(), "{sealed}");

    let message = phone.bench.post(
        OWNER,
        "all",
        PostKind::Post,
        Some(standing),
        "The Inbox row",
    );
    phone.bench.pass(Duration::from_secs(60));
    phone.bench.tick();
    phone
        .bench
        .post("flywheel", "all", PostKind::Post, Some(message), "On it.");
    let (_, sealed) = phone.next();
    assert_eq!(sealed["subtitle"], "The Inbox row");
    assert_eq!(sealed["text"], "On it.");
}

/// Neither words nor a file's name are in the clear, and a payload that would
/// pass Apple's limit has its message cut until it is within it.
#[test]
fn no_message_is_in_the_clear_and_the_largest_payload_is_within_apples_limit() {
    let mut phone = phone("text-limit");
    let words = "zebra ".repeat(200);
    let (bytes, sealed) = phone.said(&words, &[]);
    let (named, _) = phone.said("---", &[("zebra.txt", b"note")]);
    for bytes in [&bytes, &named] {
        let mut clear: Value = serde_json::from_slice(bytes).unwrap();
        let clear = clear.as_object_mut().unwrap();
        clear.remove("ct");
        clear.remove("enc");
        let clear = json!(clear).to_string();
        assert!(!clear.contains("zebra"), "{clear}");
    }
    assert!(bytes.len() <= PAYLOAD_MAX_BYTES, "{}", bytes.len());
    let whole = sealed["text"].as_str().unwrap().len();

    // Only a very long origin reaches the limit.
    let (pem, _) = p8();
    let mut phone = keyed(bench_with("text-limit-origin", move |dir| {
        let path = key_file(dir, &pem, 0o600);
        let host = format!("{}.", "a".repeat(60)).repeat(40);
        format!(
            "apns_key_file = {:?}\n{SETTINGS}origin = \"https://{host}example\"\n",
            path.display().to_string()
        )
    }));
    let (bytes, sealed) = phone.said(&words, &[]);
    assert!(bytes.len() <= PAYLOAD_MAX_BYTES, "{}", bytes.len());
    let text = sealed["text"].as_str().unwrap();
    assert!(text.len() < whole && text.ends_with("zebra…"), "{text}");
}

/// An origin that alone passes Apple's limit: no cut of the message helps, so
/// the role-only payload goes.
#[test]
fn an_origin_too_long_to_fit_leaves_the_role_only_payload() {
    let (pem, _) = p8();
    let mut phone = keyed(bench_with("text-limit-irreducible", move |dir| {
        let path = key_file(dir, &pem, 0o600);
        let host = format!("{}.", "a".repeat(60)).repeat(70);
        format!(
            "apns_key_file = {:?}\n{SETTINGS}origin = \"https://{host}example\"\n",
            path.display().to_string()
        )
    }));
    let root = phone.thread();
    phone.bench.post(
        "surveyor",
        OWNER,
        PostKind::Post,
        Some(root),
        &"zebra ".repeat(200),
    );
    let got = phone.bench.tick();
    assert_eq!(got.len(), 1);
    let bytes = &got[0].body;
    assert!(bytes.len() <= PAYLOAD_MAX_BYTES, "{}", bytes.len());
    let clear = payload(&got[0]);
    for key in ["ct", "enc"] {
        assert!(clear.get(key).is_none(), "{clear}");
    }
    assert!(clear["aps"].get("mutable-content").is_none(), "{clear}");
    assert!(!clear.to_string().contains("zebra"), "{clear}");
}
