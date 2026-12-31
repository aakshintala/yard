//! The sender against a fake push service that decrypts what it is sent
//! with each device's private key.

mod restart;

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};

use super::*;
use crate::config::Config;
use crate::ports::clock::fake::FakeClock;
use crate::store::{NewPost, OWNER, PostKind, Store};
use crate::types::Timestamp;

/// What the fake push service was sent.
struct Got {
    endpoint: String,
    headers: ureq::http::HeaderMap,
    body: Vec<u8>,
}

/// A push service that keeps every request and answers from a queue,
/// 201 when it is empty.
#[derive(Default)]
struct Fake {
    got: Mutex<Vec<Got>>,
    answers: Mutex<VecDeque<Result<Answer, String>>>,
}

impl Fake {
    fn answer(&self, status: u16, retry_after: Option<u64>) {
        self.answers.lock().unwrap().push_back(Ok(Answer {
            status,
            retry_after: retry_after.map(Duration::from_secs),
        }));
    }

    fn take(&self) -> Vec<Got> {
        std::mem::take(&mut *self.got.lock().unwrap())
    }
}

impl Transport for Fake {
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Answer, String> {
        let (parts, body) = request.into_parts();
        self.got.lock().unwrap().push(Got {
            endpoint: parts.uri.to_string(),
            headers: parts.headers,
            body,
        });
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(Answer {
                status: 201,
                retry_after: None,
            }))
    }
}

/// A browser's subscription: its private key, which only the device holds,
/// and what it hands the console.
struct Device {
    id: i64,
    endpoint: String,
    secret: p256::SecretKey,
    auth: [u8; 16],
}

impl Device {
    /// What `got` decrypts to with this device's key.
    fn open(&self, got: &Got) -> Value {
        let plain = web_push_native::decrypt(got.body.clone(), &self.secret, &self.auth).unwrap();
        serde_json::from_slice(&plain).unwrap()
    }
}

struct Bench {
    _dir: crate::testing::TempDir,
    config: Config,
    clock: Arc<FakeClock>,
    store: Store,
    hub: Arc<Hub>,
    fake: Arc<Fake>,
    pusher: Pusher,
}

const CONTACT: &str = "mailto:ops@example.com";

fn bench(name: &str) -> Bench {
    bench_with(name, |_| String::new())
}

/// A bench whose `[console]` table also holds what `more` gives for the
/// bench's directory.
fn bench_with(name: &str, more: impl FnOnce(&Path) -> String) -> Bench {
    let dir = crate::testing::TempDir::new("push", name);
    let text = crate::config::testing::full("yard.db")
        + &format!("\n[console]\nlisten = \"127.0.0.1:7878\"\npush_contact = \"{CONTACT}\"\n")
        + &more(&dir);
    let config = Config::parse(&text, &dir).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::team());
    let hub = Arc::new(Hub::default());
    let fake = Arc::new(Fake::default());
    let pusher = Pusher::new(
        config.clone(),
        clock.clone(),
        hub.clone(),
        fake.clone(),
        &store,
    )
    .unwrap();
    Bench {
        _dir: dir,
        config,
        clock,
        store,
        hub,
        fake,
        pusher,
    }
}

impl Bench {
    /// What a subscription made now is bound to.
    fn bound(&self) -> String {
        binding(
            &self.config,
            &PushKey::open(&key_path(&self.config)).unwrap(),
        )
    }

    fn device(&self, n: u8) -> Device {
        let secret = p256::SecretKey::from_slice(&[n; 32]).unwrap();
        let auth = [n; 16];
        let public = secret.public_key().to_sec1_bytes();
        let endpoint = format!("https://fcm.googleapis.com/fcm/send/device-{n}");
        let id = self
            .store
            .add_push_device(
                &endpoint,
                &URL_SAFE_NO_PAD.encode(public),
                &URL_SAFE_NO_PAD.encode(auth),
                &format!("device {n}"),
                &self.bound(),
                OWNER,
            )
            .unwrap();
        Device {
            id,
            endpoint,
            secret,
            auth,
        }
    }

    fn post(
        &self,
        sender: &str,
        to: &str,
        kind: PostKind,
        reply_to: Option<i64>,
        body: &str,
    ) -> i64 {
        self.store
            .new_post(&NewPost {
                sender: sender.to_string(),
                // A reply goes to everyone subscribed: it names no one.
                addressee: (kind != PostKind::Post || reply_to.is_none()).then(|| to.to_string()),
                kind,
                ticket: None,
                reply_to,
                body: body.to_string(),
            })
            .unwrap()
            .id
    }

    /// A post by surveyor that tags the owner, in the thread of `root`.
    fn tag(&self, root: Option<i64>, body: &str) -> i64 {
        self.store
            .new_post_tagged(
                &NewPost {
                    sender: "surveyor".to_string(),
                    addressee: root.is_none().then(|| "flywheel".to_string()),
                    kind: PostKind::Post,
                    ticket: None,
                    reply_to: root,
                    body: body.to_string(),
                },
                &[OWNER.to_string()],
            )
            .unwrap()
            .id
    }

    /// The owner writes in the thread of `root`, which answers each tag.
    fn owner_writes(&self, root: i64) {
        self.post(OWNER, "all", PostKind::Post, Some(root), "Seen");
    }

    fn tick(&mut self) -> Vec<Got> {
        self.pusher.tick(&self.store).unwrap();
        self.fake.take()
    }

    fn pass(&self, duration: Duration) {
        self.clock.advance(duration);
    }

    fn switches(&self, set: impl FnOnce(&mut PushSwitches)) {
        let mut switches = PushSwitches::default();
        set(&mut switches);
        self.store.set_push_switches(switches).unwrap();
    }
}

/// A question to the owner reaches every device as the role, the thread's
/// title and the thread's id, and nothing else, encrypted to each device's
/// key and sent `normal` for four hours.
#[test]
fn a_question_to_the_owner_sends_the_role_the_title_and_the_thread_to_every_device() {
    let mut bench = bench("question");
    let (phone, laptop) = (bench.device(1), bench.device(2));
    let root = bench.post(
        "surveyor",
        OWNER,
        PostKind::Question,
        None,
        "Ship the docs today?\nThe text below is private.",
    );
    let got = bench.tick();
    assert_eq!(got.len(), 2);
    for (got, device) in got.iter().zip([&phone, &laptop]) {
        assert_eq!(got.endpoint, device.endpoint);
        assert_eq!(
            device.open(got),
            json!({ "role": "surveyor", "title": "Ship the docs today?", "thread": root })
        );
        assert_eq!(got.headers["urgency"], "normal");
        assert_eq!(got.headers["ttl"], "14400");
        assert_eq!(got.headers["content-encoding"], "aes128gcm");
        let authorization = got.headers["authorization"].to_str().unwrap();
        assert!(authorization.starts_with("vapid t="), "{authorization}");
        // Neither the text nor the title is readable to the push service.
        let body = String::from_utf8_lossy(&got.body);
        assert!(!body.contains("Ship") && !body.contains("private"));
    }
    // The other device's key opens nothing.
    assert!(web_push_native::decrypt(got[0].body.clone(), &laptop.secret, &laptop.auth).is_err());
    let device = bench.store.push_device(phone.id).unwrap().unwrap();
    assert_eq!(device.last_sent_at, Some(bench.clock.now()));
}

#[test]
fn revoking_a_passkey_stops_sending_to_its_device() {
    let mut bench = bench("revoked-passkey");
    let enroll = |code: &str, label: &str| {
        bench
            .store
            .new_enrolment(code, label, Timestamp(2_000_000), OWNER)
            .unwrap();
        bench
            .store
            .finish_enrolment(code, code, "{}", 0)
            .unwrap()
            .unwrap()
    };
    let phone_key = enroll("phone", "phone");
    let laptop_key = enroll("laptop", "laptop");
    let phone = bench.device(1);
    let laptop = bench.device(2);
    bench
        .store
        .bind_push_device(phone.id, phone_key.id)
        .unwrap();
    bench
        .store
        .bind_push_device(laptop.id, laptop_key.id)
        .unwrap();
    let legacy = bench.device(3);
    assert!(
        bench
            .store
            .revoke_owner_credential(phone_key.id, OWNER)
            .unwrap()
    );
    assert!(bench.store.push_device(legacy.id).unwrap().is_none());
    let removals = bench
        .store
        .audit_rows()
        .unwrap()
        .into_iter()
        .filter(|(_, action, _)| action == "push.removed")
        .count();
    assert_eq!(removals, 2);
    let later_legacy = bench.device(4);
    assert!(
        !bench
            .store
            .revoke_owner_credential(phone_key.id, OWNER)
            .unwrap()
    );
    assert!(bench.store.push_device(later_legacy.id).unwrap().is_some());
    bench
        .store
        .remove_push_device(later_legacy.id, OWNER, "test")
        .unwrap();
    bench.post("surveyor", OWNER, PostKind::Question, None, "A question");
    let got = bench.tick();
    let endpoints: Vec<_> = got.iter().map(|send| send.endpoint.as_str()).collect();
    assert_eq!(
        endpoints,
        vec![laptop.endpoint.as_str()],
        "revoked device {} must not receive a push",
        phone.endpoint
    );
}

/// A long title is cut at 120 bytes, at a character's edge.
#[test]
fn a_title_is_cut_at_120_bytes() {
    let mut bench = bench("cut");
    let phone = bench.device(1);
    let title = "é".repeat(100);
    bench.post("surveyor", OWNER, PostKind::Question, None, &title);
    let got = bench.tick();
    let title = phone.open(&got[0])["title"].as_str().unwrap().to_string();
    assert_eq!(title, "é".repeat(60));
}

/// An alert to the owner or to all sends; a record waiting to be confirmed
/// sends; a post that tags the owner sends.
#[test]
fn an_alert_a_tag_and_a_record_to_confirm_each_send() {
    let mut bench = bench("sent");
    let phone = bench.device(1);
    let alert = bench.post("flywheel", OWNER, PostKind::Alert, None, "Main is red");
    let got = bench.tick();
    assert_eq!(
        phone.open(&got[0]),
        json!({ "role": "flywheel", "title": "Main is red", "thread": alert })
    );
    // An alert to all is in no thread: it goes with no thread id.
    bench.post(
        "switchyard",
        "all",
        PostKind::Alert,
        None,
        "The box is down",
    );
    let got = bench.tick();
    assert_eq!(
        phone.open(&got[0]),
        json!({ "role": "switchyard", "title": "The box is down", "thread": null })
    );
    let tagged = bench
        .store
        .new_post_tagged(
            &NewPost {
                sender: "surveyor".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "Which way for the docs?".to_string(),
            },
            &[OWNER.to_string()],
        )
        .unwrap();
    let got = bench.tick();
    assert_eq!(got.len(), 1, "a tag sends");
    assert_eq!(phone.open(&got[0])["thread"], tagged.id);
    let record = bench
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: None,
                topic: None,
                text: "Spend up to the plan.",
                recorded_by: "surveyor",
                said_at: bench.clock.now(),
            },
            &crate::store::Terms {
                keep_list: Some(crate::store::KeepItem::Spend),
                for_roles: vec!["coordinator".into()],
                title: Some("Spending"),
                ..crate::store::Terms::default()
            },
        )
        .unwrap();
    let got = bench.tick();
    assert_eq!(got.len(), 1, "a record to confirm sends");
    assert_eq!(
        phone.open(&got[0]),
        json!({
            "role": "surveyor",
            "title": "Needs you to confirm an answer",
            "thread": record.topic,
        })
    );
    // The owner's words are in the root post and nowhere in the notification.
    assert!(!String::from_utf8_lossy(&got[0].body).contains("Spend up"));
    assert!(!phone.open(&got[0]).to_string().contains("Spend up"));
}

/// A record that counts at once writes no post to the owner and sends
/// nothing; its thread's event line and its row in `recorded_answers[]` are
/// there.
#[test]
fn a_record_that_counts_at_once_sends_no_push_and_writes_no_post() {
    let mut bench = bench("record-counts");
    bench.device(1);
    let ticket = crate::store::testing::ticket(&bench.store, "one", &[]).id;
    let said = crate::store::OwnerSaid {
        ticket: Some(ticket),
        topic: None,
        text: "Yes, install it.",
        recorded_by: "surveyor",
        said_at: bench.clock.now(),
    };
    bench.store.record_owner_said(&said).unwrap();
    let in_thread = bench
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: None,
                ..said
            },
            &crate::store::Terms {
                title: Some("Install it"),
                ..crate::store::Terms::default()
            },
        )
        .unwrap();
    assert!(bench.tick().is_empty());
    let posts = bench.store.posts_since(Timestamp(0)).unwrap();
    assert!(posts.iter().all(|p| p.addressee != OWNER), "{posts:?}");
    let lines: Vec<&str> = posts
        .iter()
        .filter(|p| p.kind == PostKind::Event && p.topic == in_thread.topic)
        .map(|p| p.body.as_str())
        .collect();
    assert_eq!(
        lines,
        ["surveyor recorded your answer: \"Yes, install it.\""]
    );
    let listed = bench.store.recorded_answers(Timestamp(0)).unwrap();
    assert_eq!(listed.len(), 2);
}

/// The owner's own "Not what I said" or End on a record that counts at once
/// sends nothing, nor does a reply that does not tag them; a reply in its
/// thread that tags them is sent (D-1451-1).
#[test]
fn a_record_that_counts_at_once_sends_only_a_later_tag() {
    let mut bench = bench("record-tag");
    let phone = bench.device(1);
    // With replies on, a subscribed owner would be sent the untagged one.
    bench.switches(|s| s.replies = true);
    let record = |title| {
        bench
            .store
            .record_owner_said_with(
                &crate::store::OwnerSaid {
                    ticket: None,
                    topic: None,
                    text: "Yes, install it.",
                    recorded_by: "surveyor",
                    said_at: bench.clock.now(),
                },
                &crate::store::Terms {
                    title: Some(title),
                    ..crate::store::Terms::default()
                },
            )
            .unwrap()
    };
    let (retracted, ended) = (record("Retracted"), record("Ended"));
    bench
        .store
        .retract_decision(&retracted.name(), OWNER)
        .unwrap();
    bench
        .store
        .end_decision(&ended.name(), OWNER, "done")
        .unwrap();
    let root = ended.topic.unwrap();
    bench.store.subscribe_topic(root, "flywheel").unwrap();
    bench.post("surveyor", "all", PostKind::Post, Some(root), "Noted.");
    assert!(bench.tick().is_empty());

    bench.tag(Some(root), "Which box?");
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(phone.open(&got[0])["thread"], json!(root));
}

/// Nothing is sent for a post the owner wrote, an event line, a reply that
/// leaves the owner owing nothing (with the fourth switch off), anything in
/// a thread the owner left, or a post between roles the owner is not in.
#[test]
fn the_not_sent_cases_send_nothing() {
    let mut bench = bench("not-sent");
    bench.device(1);
    let root = bench.post(OWNER, "surveyor", PostKind::Post, None, "Look at the docs");
    assert!(bench.tick().is_empty(), "the owner's own post");
    bench.post("surveyor", OWNER, PostKind::Post, Some(root), "On it");
    assert!(
        bench.tick().is_empty(),
        "a reply that leaves the owner owing nothing"
    );
    // The owner tags flywheel in: the owner's own post.
    bench
        .store
        .new_post_tagged(
            &NewPost {
                sender: OWNER.to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(root),
                body: "Flywheel, look too".to_string(),
            },
            &["flywheel".to_string()],
        )
        .unwrap();
    assert!(bench.tick().is_empty(), "the owner's tagging reply");
    bench.post("surveyor", "flywheel", PostKind::Post, None, "Merge it?");
    assert!(bench.tick().is_empty(), "a thread the owner is not in");
    let left = bench.post("surveyor", OWNER, PostKind::Post, None, "Status");
    bench.tick();
    bench.store.unsubscribe_topic(left, OWNER).unwrap();
    bench.store.subscribe_topic(left, "flywheel").unwrap();
    bench.pass(ONE_PER_THREAD);
    // Not even with every reply switched on.
    bench.switches(|s| s.replies = true);
    bench.post("surveyor", OWNER, PostKind::Post, Some(left), "Still ok?");
    assert!(bench.tick().is_empty(), "a thread the owner left");
}

/// Each switch holds back its kind, and the third sends every reply in a
/// thread the owner is in.
#[test]
fn the_switches_hold_back_their_kind() {
    let mut bench = bench("switches");
    bench.device(1);
    bench.switches(|s| s.needs_you = false);
    bench.post("surveyor", OWNER, PostKind::Question, None, "Ship it?");
    assert!(bench.tick().is_empty(), "needs you off");
    bench.switches(|s| s.alerts = false);
    bench.post("flywheel", OWNER, PostKind::Alert, None, "Red");
    assert!(bench.tick().is_empty(), "alerts off");
    let root = bench.post(OWNER, "surveyor", PostKind::Post, None, "Look");
    bench.tick();
    bench.switches(|s| s.replies = true);
    bench.post("surveyor", OWNER, PostKind::Post, Some(root), "Done");
    assert_eq!(bench.tick().len(), 1, "every reply, when on");
}

/// A notification is titled by the role's display name where it has one.
#[test]
fn a_notification_calls_a_role_by_its_display_name() {
    let mut bench = bench("standing-named");
    let phone = bench.device(1);
    bench.switches(|s| s.replies = true);
    let thread = bench.post(OWNER, "flywheel", PostKind::Post, None, "The Inbox row");
    bench.tick();
    bench.pass(Duration::from_secs(60));
    bench
        .store
        .set_role_name("flywheel", "Lantern", &["flywheel"])
        .unwrap();
    bench.post(
        "flywheel",
        "all",
        PostKind::Post,
        Some(thread),
        "Filed t-9.",
    );
    let got = bench.tick();
    assert_eq!(
        phone.open(&got[0]),
        json!({ "role": "Lantern", "title": "The Inbox row", "thread": thread })
    );
    // So is a record to confirm there.
    bench.switches(|s| s.replies = false);
    bench.pass(Duration::from_secs(60));
    bench
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: None,
                topic: Some(thread),
                text: "Spend up to the plan.",
                recorded_by: "flywheel",
                said_at: bench.clock.now(),
            },
            &crate::store::Terms {
                keep_list: Some(crate::store::KeepItem::Spend),
                for_roles: vec!["coordinator".into()],
                ..crate::store::Terms::default()
            },
        )
        .unwrap();
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(
        phone.open(&got[0]),
        json!({ "role": "Lantern", "title": "Needs you to confirm an answer", "thread": thread })
    );
}

/// One notification per thread in 60 seconds.
#[test]
fn a_thread_is_sent_at_most_once_a_minute() {
    let mut bench = bench("minute");
    bench.device(1);
    // Each tag enters Needs you afresh: the owner writes in between.
    let root = bench.tag(None, "One?");
    assert_eq!(bench.tick().len(), 1);
    bench.owner_writes(root);
    bench.tick();
    bench.pass(Duration::from_secs(59));
    bench.tag(Some(root), "Two?");
    assert!(bench.tick().is_empty(), "within the minute");
    bench.owner_writes(root);
    bench.tick();
    bench.pass(Duration::from_secs(1));
    bench.tag(Some(root), "Three?");
    assert_eq!(bench.tick().len(), 1, "a minute on");
}

/// A device whose console was in view in the last 15 seconds is skipped;
/// the other device is sent to.
#[test]
fn only_the_device_in_view_is_skipped() {
    let mut bench = bench("in-view");
    let (phone, laptop) = (bench.device(1), bench.device(2));
    bench.hub.seen(laptop.id, bench.clock.monotonic());
    bench.pass(Duration::from_secs(14));
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    let got = bench.tick();
    assert_eq!(
        got.iter().map(|got| &got.endpoint).collect::<Vec<_>>(),
        [&phone.endpoint]
    );
    bench.pass(Duration::from_secs(1));
    bench.post("surveyor", OWNER, PostKind::Question, None, "Two?");
    assert_eq!(bench.tick().len(), 2, "15 seconds on");
}

/// "Send a test" reaches every device past every rule, as `yard` and
/// "Test notification" with no thread (D-287-1).
#[test]
fn a_test_reaches_every_device_past_every_rule() {
    let mut bench = bench("test");
    let (phone, laptop) = (bench.device(1), bench.device(2));
    bench
        .store
        .set_push_switches(PushSwitches {
            needs_you: false,
            alerts: false,
            replies: false,
        })
        .unwrap();
    bench.hub.seen(phone.id, bench.clock.monotonic());
    bench.hub.ask_test();
    bench.hub.ask_test();
    let got = bench.tick();
    assert_eq!(got.len(), 4);
    for (got, device) in got.iter().zip([&phone, &laptop, &phone, &laptop]) {
        assert_eq!(
            device.open(got),
            json!({ "role": "yard", "title": "Test notification", "thread": null })
        );
    }
    assert!(bench.tick().is_empty());
}

fn audit(store: &Store, action: &str) -> Vec<Value> {
    store
        .audit_rows()
        .unwrap()
        .into_iter()
        .filter(|(_, act, _)| act == action)
        .map(|(_, _, subject)| serde_json::from_str(&subject).unwrap())
        .collect()
}

/// A 404 or a 410 is "gone": the device is removed.
#[test]
fn a_gone_answer_removes_the_device() {
    let mut bench = bench("gone");
    let (phone, laptop) = (bench.device(1), bench.device(2));
    bench.fake.answer(410, None);
    bench.fake.answer(404, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 2);
    assert!(bench.store.push_devices().unwrap().is_empty());
    let removed = audit(&bench.store, crate::store::PUSH_REMOVED);
    assert_eq!(removed[0]["device"], phone.id);
    assert_eq!(removed[1]["device"], laptop.id);
    assert_eq!(removed[0]["why"], "gone");
    bench.pass(Duration::from_secs(600));
    assert!(bench.tick().is_empty(), "nothing is retried");
}

/// Another failure is retried three times over five minutes, marks the
/// device failing, raises `push.failed` with the device and status, and a
/// success clears it.
#[test]
fn another_failure_is_retried_three_times_and_marks_the_device_failing() {
    let mut bench = bench("retry");
    let phone = bench.device(1);
    for _ in 0..4 {
        bench.fake.answer(500, None);
    }
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 1);
    let failing = bench
        .store
        .push_device(phone.id)
        .unwrap()
        .unwrap()
        .failing_since;
    assert_eq!(failing, Some(bench.clock.now()));
    let mut tries = vec![0];
    for second in 1..=600 {
        bench.pass(Duration::from_secs(1));
        if !bench.tick().is_empty() {
            tries.push(second);
        }
    }
    assert_eq!(tries, [0, 30, 120, 300], "three retries over five minutes");
    let failed = audit(&bench.store, crate::store::PUSH_FAILED);
    assert_eq!(failed.len(), 4);
    assert_eq!(failed[0], json!({ "device": phone.id, "status": 500 }));
    // A later send that reaches the device clears it.
    bench.post("surveyor", OWNER, PostKind::Question, None, "Two?");
    assert_eq!(bench.tick().len(), 1);
    assert_eq!(
        bench
            .store
            .push_device(phone.id)
            .unwrap()
            .unwrap()
            .failing_since,
        None
    );
}

#[test]
fn an_owed_retry_survives_sender_restart() {
    let mut bench = bench("retry-restart");
    bench.device(1);
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 1);
    bench.pusher = Pusher::new(
        bench.config.clone(),
        bench.clock.clone(),
        bench.hub.clone(),
        bench.fake.clone(),
        &bench.store,
    )
    .unwrap();
    bench.pass(Duration::from_secs(30));
    assert_eq!(
        bench.tick().len(),
        1,
        "the owed retry is sent after restart"
    );
}

/// A 429 is tried again after the time its `Retry-After` gives.
#[test]
fn a_429_waits_for_its_retry_after() {
    let mut bench = bench("429");
    bench.device(1);
    bench.fake.answer(429, Some(120));
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 1);
    bench.pass(Duration::from_secs(119));
    assert!(bench.tick().is_empty());
    bench.pass(Duration::from_secs(1));
    assert_eq!(bench.tick().len(), 1);
    assert_eq!(
        audit(&bench.store, crate::store::PUSH_FAILED)[0]["status"],
        429
    );
}

/// An endpoint is taken only as `https` on port 443 with its host exactly
/// one listed: not another host, not a suffix of a listed one nor a listed
/// one under another name, not `http`, not another port.
#[test]
fn only_an_https_endpoint_on_443_on_a_listed_host_is_taken() {
    let hosts: Vec<String> = crate::config::DEFAULT_PUSH_HOSTS
        .iter()
        .map(|host| host.to_string())
        .collect();
    for good in [
        "https://fcm.googleapis.com/fcm/send/abc",
        "https://web.push.apple.com:443/QG",
        "https://updates.push.services.mozilla.com/wpush/v2/x",
    ] {
        assert!(check_endpoint(good, &hosts).is_ok(), "{good}");
    }
    for bad in [
        "https://example.com/fcm/send/abc",
        "https://evil.fcm.googleapis.com/x",
        "https://fcm.googleapis.com.evil.com/x",
        "https://googleapis.com/x",
        "https://fcm.googleapis.com./x",
        "http://fcm.googleapis.com/x",
        "https://fcm.googleapis.com:8443/x",
        "https://fcm.googleapis.com:80/x",
        "https://user@fcm.googleapis.com/x",
        "https://127.0.0.1/x",
        "fcm.googleapis.com/x",
    ] {
        assert!(check_endpoint(bad, &hosts).is_err(), "{bad}");
    }
}

/// A plain local server that answers each connection with `answer`, or
/// never when `None`; counts the connections.
fn server(answer: Option<&'static str>) -> (String, Arc<Mutex<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(Mutex::new(0));
    let counted = count.clone();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            *counted.lock().unwrap() += 1;
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            match answer {
                Some(answer) => {
                    let _ = stream.write_all(answer.as_bytes());
                }
                None => held.push(stream),
            }
        }
    });
    (format!("http://{addr}"), count)
}

fn plain_request(url: &str) -> ureq::http::Request<Vec<u8>> {
    ureq::http::Request::post(url).body(b"x".to_vec()).unwrap()
}

/// A send follows no redirect: the 3xx is its answer, and the address it
/// names is never called.
#[test]
fn a_redirect_is_not_followed() {
    let (target, called) = server(Some("HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n"));
    let redirect: &'static str = Box::leak(
        format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {target}/x\r\nContent-Length: 0\r\n\r\n"
        )
        .into_boxed_str(),
    );
    let (from, _) = server(Some(redirect));
    let answer = Live::new(Duration::from_secs(5)).send(plain_request(&format!("{from}/push")));
    assert!(
        !matches!(
            answer,
            Ok(Answer {
                status: 200..=299,
                ..
            })
        ),
        "{answer:?}"
    );
    // A followed redirect would have called the target before `send` returned.
    assert_eq!(*called.lock().unwrap(), 0);
}

/// A push service that never answers is given up on at the limit.
#[test]
fn a_send_to_a_service_that_never_answers_ends_at_its_limit() {
    let (silent, _) = server(None);
    // The send returns at all, with an error, only by giving up at its limit;
    // the channel bounds the wait so a send with no limit fails the test
    // instead of hanging it.
    let (done, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(Live::new(Duration::from_millis(300)).send(plain_request(&silent)));
    });
    let answer = answered.recv_timeout(Duration::from_secs(60)).unwrap();
    assert!(answer.is_err(), "{answer:?}");
    assert_eq!(SEND_LIMIT, Duration::from_secs(10));
}

/// The key pair is made once, as a 0600 file in a 0700 `keys/` beside the
/// database; opened again it is the same pair. Its private half is in no
/// store row, no request and no `Debug`. A rotate makes a new pair and
/// removes every device.
#[test]
fn the_key_is_made_once_as_a_0600_file_and_its_private_half_goes_nowhere() {
    use std::os::unix::fs::PermissionsExt;
    let mut bench = bench("key");
    let path = key_path(&bench.config);
    assert_eq!(
        path.parent().unwrap().parent(),
        bench.config.database.parent()
    );
    // The sender made it when it started, and opening it again makes none.
    assert!(path.exists());
    // Interrupted old-style first creation left an empty file. Recover it,
    // then keep the completed key unchanged on every later open.
    std::fs::write(&path, []).unwrap();
    let key = PushKey::open(&path).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert_eq!(PushKey::open(&path).unwrap().public(), key.public());
    let private = std::fs::read(&path).unwrap();
    assert_eq!(private.len(), 32);
    let shown = [
        URL_SAFE_NO_PAD.encode(&private),
        base64::engine::general_purpose::STANDARD.encode(&private),
        private
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    ];
    let debug = format!("{key:?}");
    let phone = bench.device(1);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    let mut seen = debug;
    for (name, value) in &got[0].headers {
        seen.push_str(&format!("{name}: {}\n", value.to_str().unwrap()));
    }
    seen.push_str(&String::from_utf8_lossy(
        &phone.open(&got[0]).to_string().into_bytes(),
    ));
    for row in bench.store.audit_rows().unwrap() {
        seen.push_str(&format!("{row:?}"));
    }
    for shown in &shown {
        assert!(!seen.contains(shown.as_str()));
    }
    // No byte run of the private half is in the database's files.
    drop(bench.store);
    for file in ["yard.db", "yard.db-wal"] {
        let bytes = std::fs::read(bench.config.database.with_file_name(file)).unwrap_or_default();
        assert!(!bytes.windows(32).any(|window| window == private), "{file}");
    }
    // A rotate: a new pair, and every device removed.
    let store = Store::open(&bench.config.database, bench.clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::team());
    device_in(&store, 2, &binding(&bench.config, &key));
    assert_eq!(rotate(&bench.config, &store, "admin").unwrap(), 2);
    assert!(store.push_devices().unwrap().is_empty());
    let new = PushKey::open(&path).unwrap();
    assert_ne!(new.public(), key.public());
    assert_ne!(new.fingerprint(), key.fingerprint());
    assert_eq!(mode(&path), 0o600);
}

fn device_in(store: &Store, n: u8, bound_to: &str) {
    {
        let secret = p256::SecretKey::from_slice(&[n; 32]).unwrap();
        store
            .add_push_device(
                &format!("https://fcm.googleapis.com/fcm/send/device-{n}"),
                &URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_bytes()),
                &URL_SAFE_NO_PAD.encode([n; 16]),
                "device",
                bound_to,
                OWNER,
            )
            .unwrap();
    }
}

/// A sender with no `push_contact` sends nothing.
#[test]
fn without_a_contact_nothing_is_sent() {
    let mut bench = bench("no-contact");
    bench.device(1);
    bench.pusher.config.console.as_mut().unwrap().push_contact = None;
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert!(bench.tick().is_empty());
}

/// A thread enters Needs you once. A later post in a thread the owner
/// already owes, a minute on, is an ordinary reply: sent only with the
/// fourth switch on. The owner writing, then a new tag, enters again.
#[test]
fn only_a_post_that_makes_the_owner_owe_enters_needs_you() {
    let mut bench = bench("enters");
    bench.device(1);
    let root = bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    bench.store.subscribe_topic(root, "flywheel").unwrap();
    assert_eq!(bench.tick().len(), 1);
    bench.pass(Duration::from_secs(120));
    bench.post("surveyor", OWNER, PostKind::Post, Some(root), "Any news?");
    assert!(
        bench.tick().is_empty(),
        "the owner already owed: a reply, and replies are off"
    );
    bench.switches(|s| s.replies = true);
    bench.pass(Duration::from_secs(120));
    bench.post("surveyor", OWNER, PostKind::Post, Some(root), "Still here");
    assert_eq!(bench.tick().len(), 1, "replies on sends it as a reply");
    bench.switches(|s| s.replies = false);
    // A tag, in a thread of its own: the owner writes, and is tagged again.
    let thread = bench.tag(None, "Look?");
    assert_eq!(bench.tick().len(), 1);
    bench.pass(Duration::from_secs(120));
    bench.tag(Some(thread), "And?");
    assert!(bench.tick().is_empty(), "already owed: not entered again");
    bench.owner_writes(thread);
    bench.tick();
    bench.pass(Duration::from_secs(120));
    bench.tag(Some(thread), "Now?");
    assert_eq!(bench.tick().len(), 1, "owing again is entering again");
}

/// The minute is spent by a notification that is sent. Nothing sent, because
/// the only device was in view, spends none of it.
#[test]
fn the_minute_is_spent_only_by_a_send() {
    let mut bench = bench("minute-spent");
    let phone = bench.device(1);
    bench.hub.seen(phone.id, bench.clock.monotonic());
    let root = bench.tag(None, "One?");
    assert!(bench.tick().is_empty(), "in view");
    bench.owner_writes(root);
    bench.tick();
    bench.pass(Duration::from_secs(15));
    bench.tag(Some(root), "Two?");
    assert_eq!(bench.tick().len(), 1, "first send, 15 seconds after");
    // And none is spent when there is no device at all.
    let mut bare = self::bench("minute-bare");
    let root = bare.tag(None, "One?");
    assert!(bare.tick().is_empty());
    bare.owner_writes(root);
    bare.tick();
    bare.device(1);
    bare.tag(Some(root), "Two?");
    assert_eq!(bare.tick().len(), 1);
}

/// A failed send is tried again only if the rules still send it: the kind's
/// switch, the owner's subscription and the device's console in view are asked
/// again.
#[test]
fn a_retry_asks_the_rules_again() {
    let failing = |name: &str| {
        let mut bench = bench(name);
        let phone = bench.device(1);
        bench.fake.answer(500, None);
        let root = bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
        assert_eq!(bench.tick().len(), 1);
        bench.pass(Duration::from_secs(29));
        (bench, phone, root)
    };
    let (mut bench, _, _) = failing("retry-switch");
    bench.switches(|s| s.needs_you = false);
    bench.pass(Duration::from_secs(1));
    assert!(bench.tick().is_empty(), "the switch went off");
    let (mut bench, _, root) = failing("retry-left");
    bench.store.unsubscribe_topic(root, OWNER).unwrap();
    bench.pass(Duration::from_secs(1));
    assert!(bench.tick().is_empty(), "the owner unsubscribed");
    let (mut bench, phone, _) = failing("retry-view");
    bench.hub.seen(phone.id, bench.clock.monotonic());
    bench.pass(Duration::from_secs(1));
    assert!(bench.tick().is_empty(), "the console was opened");
    // Nothing changed: the retry is sent.
    let (mut bench, _, _) = failing("retry-same");
    bench.pass(Duration::from_secs(1));
    assert_eq!(bench.tick().len(), 1);
}

/// A key that cannot be read for a tick loses no queued retry: once it is
/// back, the retry is sent.
#[test]
fn a_retry_survives_a_tick_whose_key_cannot_be_read() {
    let mut bench = bench("retry-key");
    bench.device(1);
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 1);
    let path = key_path(&bench.config);
    let good = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"short").unwrap();
    bench.pass(Duration::from_secs(30));
    assert!(
        bench.pusher.tick(&bench.store).is_err(),
        "the key is corrupt"
    );
    std::fs::write(&path, good).unwrap();
    assert_eq!(bench.tick().len(), 1, "the retry is still queued");
}

/// Rename a table from a second connection, so the next query on it fails.
fn rename_table(bench: &Bench, from: &str, to: &str) {
    let other = rusqlite::Connection::open(&bench.config.database).unwrap();
    other
        .execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
        .unwrap();
}

/// A database error while a due retry is handled loses neither it nor the
/// retries not yet tried: once the database is back, both are sent.
#[test]
fn a_database_error_mid_queue_keeps_every_due_retry() {
    let mut bench = bench("retry-mid-queue");
    bench.device(1);
    bench.device(2);
    bench.fake.answer(500, None);
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 2);
    bench.pass(Duration::from_secs(30));
    rename_table(&bench, "push_settings", "push_settings_away");
    assert!(bench.pusher.tick(&bench.store).is_err());
    assert!(bench.fake.take().is_empty());
    rename_table(&bench, "push_settings_away", "push_settings");
    assert_eq!(bench.tick().len(), 2, "both retries are still queued");
}

/// A database error in the key's cleanup loses no due retry either.
#[test]
fn a_database_error_in_key_cleanup_keeps_every_due_retry() {
    let mut bench = bench("retry-cleanup");
    bench.device(1);
    bench.device(2);
    bench.fake.answer(500, None);
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 2);
    bench.pass(Duration::from_secs(30));
    rename_table(&bench, "push_subscriptions", "push_subscriptions_away");
    assert!(bench.pusher.tick(&bench.store).is_err());
    rename_table(&bench, "push_subscriptions_away", "push_subscriptions");
    assert_eq!(bench.tick().len(), 2, "both retries are still queued");
}

/// A device's id is never given to another: a retry for a removed device
/// reaches nobody, and the replacement is not silenced by the old device's
/// console being in view.
#[test]
fn a_removed_devices_id_is_not_reused() {
    let mut bench = bench("reuse");
    let phone = bench.device(1);
    bench.fake.answer(500, None);
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert_eq!(bench.tick().len(), 1);
    bench.hub.seen(phone.id, bench.clock.monotonic());
    assert!(
        bench
            .store
            .remove_push_device(phone.id, OWNER, "owner")
            .unwrap()
    );
    let laptop = bench.device(2);
    assert_ne!(laptop.id, phone.id);
    bench.pass(Duration::from_secs(30));
    assert!(
        bench.tick().is_empty(),
        "the old device's retry goes nowhere"
    );
    bench.post("surveyor", OWNER, PostKind::Question, None, "Two?");
    let got = bench.tick();
    assert_eq!(got.len(), 1, "not silenced by the old device's view");
    assert_eq!(got[0].endpoint, laptop.endpoint);
}

/// A subscription made under another key pair or another console origin is
/// ended when the sender starts: a store restored without its key file, or a
/// console moved to another host. One made under the current pair stays.
#[test]
fn a_subscription_under_another_key_or_origin_ends_at_start() {
    let bench = bench("rebound");
    let phone = bench.device(1);
    let start = |bench: &Bench, config: &Config| {
        Pusher::new(
            config.clone(),
            bench.clock.clone(),
            bench.hub.clone(),
            bench.fake.clone(),
            &bench.store,
        )
        .unwrap();
    };
    start(&bench, &bench.config);
    assert_eq!(bench.store.push_devices().unwrap().len(), 1, "unchanged");
    // The store is moved without the key file: a new pair is made.
    std::fs::remove_file(key_path(&bench.config)).unwrap();
    start(&bench, &bench.config);
    assert!(bench.store.push_devices().unwrap().is_empty(), "new key");
    let removed = audit(&bench.store, crate::store::PUSH_REMOVED);
    assert_eq!(removed[0]["device"], phone.id);
    // The console is served under another origin.
    bench.device(2);
    let mut moved = bench.config.clone();
    moved.console.as_mut().unwrap().origin = Some("https://box.example.ts.net".to_string());
    start(&bench, &moved);
    assert!(bench.store.push_devices().unwrap().is_empty(), "new origin");
}

/// A rotate stopped after the new key is in place leaves old subscriptions,
/// which the next start removes; a subscription made under the new key in
/// between is not removed.
#[test]
fn an_interrupted_rotate_is_finished_and_a_new_subscription_survives_it() {
    let bench = bench("rotate-interrupted");
    let old = bench.device(1);
    PushKey::rotate(&key_path(&bench.config)).unwrap();
    let new = bench.device(2);
    assert_eq!(bench.store.push_devices().unwrap().len(), 2);
    Pusher::new(
        bench.config.clone(),
        bench.clock.clone(),
        bench.hub.clone(),
        bench.fake.clone(),
        &bench.store,
    )
    .unwrap();
    let left: Vec<i64> = bench
        .store
        .push_devices()
        .unwrap()
        .iter()
        .map(|device| device.id)
        .collect();
    assert_eq!(left, [new.id]);
    assert_ne!(old.id, new.id);
}

/// A cleanup that is waiting for the write lock while a rotation and a new
/// subscription are made reads the key after the wait, so it does not
/// remove the new subscription.
#[test]
fn a_cleanup_waiting_on_a_rotation_keeps_the_subscription_made_under_it() {
    let bench = bench("rotate-race");
    bench.device(1);
    let waiting = bench
        .store
        .atomically(|| {
            let config = bench.config.clone();
            let clock = bench.clock.clone();
            let waiting = std::thread::spawn(move || {
                let store = Store::open(&config.database, clock)
                    .unwrap()
                    .with_routing(crate::store::testing::team());
                end_stale(&config, &store, YARDD, "key or origin changed")
                    .unwrap()
                    .1
            });
            std::thread::sleep(Duration::from_millis(300));
            PushKey::rotate(&key_path(&bench.config)).unwrap();
            let new = bench.device(2);
            Ok::<_, StoreError>((waiting, new))
        })
        .unwrap();
    let (waiting, new) = waiting;
    assert_eq!(waiting.join().unwrap(), 1, "only the old subscription goes");
    let left: Vec<i64> = bench
        .store
        .push_devices()
        .unwrap()
        .iter()
        .map(|device| device.id)
        .collect();
    assert_eq!(left, [new.id]);
}
/// An error while making a notification leaves its post, and the tests asked
/// for, to the next tick.
#[test]
fn an_error_loses_neither_the_post_nor_the_tests() {
    let mut bench = bench("error");
    bench.device(1);
    let path = key_path(&bench.config);
    let good = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"not a key").unwrap();
    bench.hub.ask_test();
    bench.hub.ask_test();
    bench.post("surveyor", OWNER, PostKind::Question, None, "One?");
    assert!(bench.pusher.tick(&bench.store).is_err());
    assert!(bench.pusher.tick(&bench.store).is_err());
    assert!(bench.fake.take().is_empty());
    std::fs::write(&path, good).unwrap();
    assert_eq!(bench.tick().len(), 3, "two tests and the question");
    assert!(bench.tick().is_empty());
}

/// A record on `ticket` that waits for the owner to confirm it.
fn record_on(bench: &Bench, ticket: crate::types::TicketId) -> crate::store::Decision {
    bench
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: Some(ticket),
                topic: None,
                text: "Yes, rotate it.",
                recorded_by: "surveyor",
                said_at: bench.clock.now(),
            },
            &crate::store::Terms {
                asked: Some("May I rotate the key?"),
                covers: Some("rotating the deploy key"),
                keep_list: Some(crate::store::KeepItem::Credentials),
                for_roles: vec!["coordinator".into()],
                ..crate::store::Terms::default()
            },
        )
        .unwrap()
}

/// A record on a ticket in no topic is sent too: with the role, that the
/// owner is asked to confirm an answer, the question asked and no thread;
/// never the owner's words.
#[test]
fn a_record_in_no_thread_is_sent_with_no_thread() {
    let mut bench = bench("record-no-topic");
    let phone = bench.device(1);
    let ticket = crate::store::testing::ticket(&bench.store, "one", &[]).id;
    record_on(&bench, ticket);
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(
        phone.open(&got[0]),
        json!({
            "role": "surveyor",
            "title": "Needs you to confirm an answer: May I rotate the key?",
            "thread": null,
        })
    );
    assert!(!phone.open(&got[0]).to_string().contains("Yes, rotate"));
    assert!(bench.tick().is_empty(), "once");
}

/// A long question asked is put on one line and cut to a title's bytes, at
/// a character's edge.
#[test]
fn a_long_question_asked_is_cut_to_fit_the_push() {
    let mut bench = bench("record-long");
    let phone = bench.device(1);
    let asked = format!("May I\n\nrotate {}?", "é".repeat(100));
    bench
        .store
        .record_owner_said_with(
            &crate::store::OwnerSaid {
                ticket: Some(crate::store::testing::ticket(&bench.store, "one", &[]).id),
                topic: None,
                text: "Yes.",
                recorded_by: "surveyor",
                said_at: bench.clock.now(),
            },
            &crate::store::Terms {
                asked: Some(&asked),
                keep_list: Some(crate::store::KeepItem::Credentials),
                for_roles: vec!["coordinator".into()],
                ..crate::store::Terms::default()
            },
        )
        .unwrap();
    let got = bench.tick();
    let sent = phone.open(&got[0]);
    let title = sent["title"].as_str().unwrap();
    let lead = "Needs you to confirm an answer: May I rotate é";
    assert!(title.starts_with(lead), "{title}");
    assert!(title.ends_with('é'), "{title}");
    assert!(title.len() <= TITLE_MAX_BYTES && title.len() > TITLE_MAX_BYTES - 2);
}

/// Two records to confirm that come out of the order they were written in
/// (the wall clock stepped back) are both sent.
#[test]
fn records_out_of_row_order_are_each_sent() {
    let mut bench = bench("record-order");
    bench.device(1);
    let (one, two) = (
        crate::store::testing::ticket(&bench.store, "one", &[]).id,
        crate::store::testing::ticket(&bench.store, "two", &[]).id,
    );
    bench.clock.step(Timestamp(2_000_000));
    record_on(&bench, one);
    bench.clock.step(Timestamp(1_500_000));
    record_on(&bench, two);
    assert_eq!(bench.tick().len(), 2);
    assert!(bench.tick().is_empty());
}

/// `Retry-After` is whole seconds or an HTTP date; a date past is no wait.
#[test]
fn retry_after_is_seconds_or_an_http_date() {
    let at = UNIX_EPOCH + Duration::from_secs(784_111_777 - 60);
    assert_eq!(parse_retry_after("120", at), Some(Duration::from_secs(120)));
    assert_eq!(parse_retry_after(" 7 ", at), Some(Duration::from_secs(7)));
    assert_eq!(
        parse_retry_after("Sun, 06 Nov 1994 08:49:37 GMT", at),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        parse_retry_after(
            "Sun, 06 Nov 1994 08:49:37 GMT",
            UNIX_EPOCH + Duration::from_secs(784_111_800)
        ),
        Some(Duration::ZERO)
    );
    for bad in [
        "",
        "soon",
        "-5",
        "06 Nov 1994 08:49:37 GMT",
        "Sun, 06 Nov 1994 08:49:37 PST",
        "Sun, 32 Nov 1994 08:49:37 GMT",
        "Sun, 06 Foo 1994 08:49:37 GMT",
        "Sun, 06 Nov 1994 25:49:37 GMT",
    ] {
        assert_eq!(parse_retry_after(bad, at), None, "{bad:?}");
    }
}

/// The live transport reads `Retry-After` from the header in both forms.
#[test]
fn the_live_transport_reads_retry_after_in_both_forms() {
    let answered = |header: &str| {
        let answer: &'static str = Box::leak(
            format!(
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: {header}\r\nContent-Length: 0\r\n\r\n"
            )
            .into_boxed_str(),
        );
        let (url, _) = server(Some(answer));
        Live::new(Duration::from_secs(5))
            .send(plain_request(&url))
            .unwrap()
    };
    assert_eq!(answered("120").retry_after, Some(Duration::from_secs(120)));
    let later = answered("Fri, 31 Dec 9999 23:59:59 GMT");
    assert_eq!(later.status, 429);
    assert!(later.retry_after.unwrap() > Duration::from_secs(365 * 86_400));
}

/// A thread in a hidden channel that the owner owes sends its notification,
/// as from any channel (console-api.md, Amendment 2026-12-06 (10)).
#[test]
fn a_question_in_a_hidden_channel_is_sent() {
    let mut bench = bench("hidden");
    let phone = bench.device(1);
    bench
        .store
        .open_work(&crate::store::NewWork {
            slug: "design".to_string(),
            name: "Design".to_string(),
            scope: "The look".to_string(),
            keeper: None,
            by: OWNER.to_string(),
        })
        .unwrap();
    bench.store.set_hidden("design", true, OWNER).unwrap();
    let root = bench
        .store
        .new_post_placed(
            &NewPost {
                sender: "surveyor".to_string(),
                addressee: Some(OWNER.to_string()),
                kind: PostKind::Question,
                ticket: None,
                reply_to: None,
                body: "Ship the docs today?".to_string(),
            },
            &[],
            Some("design"),
            None,
        )
        .unwrap()
        .id;
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    assert_eq!(
        phone.open(&got[0]),
        json!({ "role": "surveyor", "title": "Ship the docs today?", "thread": root })
    );
    assert!(
        bench.store.work("design").unwrap().hidden,
        "the post does not show it"
    );
}

/// A question asked inside a thread of an archived channel, or one the owner
/// muted, is in Needs you and sends its notification (console-api/board.md,
/// One question's own state).
#[test]
fn a_question_inside_an_archived_or_muted_thread_is_listed_and_sent() {
    use crate::service::console::topics::{needs_you, needs_you_count};
    let mut bench = bench("inside-hidden");
    let phone = bench.device(1);
    bench
        .store
        .open_work(&crate::store::NewWork {
            slug: "design".to_string(),
            name: "Design".to_string(),
            scope: "The look".to_string(),
            keeper: None,
            by: OWNER.to_string(),
        })
        .unwrap();
    let status = NewPost {
        sender: "surveyor".to_string(),
        addressee: Some(OWNER.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Status".to_string(),
    };
    let archived = bench
        .store
        .new_post_placed(&status, &[], Some("design"), None)
        .unwrap()
        .id;
    let muted = bench.post("surveyor", OWNER, PostKind::Post, None, "Status");
    bench.store.set_hidden("design", true, OWNER).unwrap();
    bench.store.unsubscribe_topic(muted, OWNER).unwrap();
    bench.tick();
    bench.pass(ONE_PER_THREAD);
    assert_eq!(needs_you_count(&bench.store).unwrap(), 0);

    for (n, root) in [archived, muted].into_iter().enumerate() {
        let words = "Ship the docs today?";
        let asked = bench.post("surveyor", OWNER, PostKind::Question, Some(root), words);
        let got = bench.tick();
        assert_eq!(got.len(), 1);
        assert_eq!(
            phone.open(&got[0]),
            json!({
                "role": "surveyor", "title": words, "thread": root, "question": asked
            })
        );
        assert_eq!(needs_you_count(&bench.store).unwrap(), n + 1);
        let listed = needs_you(&bench.store).unwrap();
        let mut listed = listed["topics"].as_array().unwrap().iter();
        assert!(listed.any(|entry| entry["id"] == root && entry["question"] == asked));
    }
    assert!(bench.store.work("design").unwrap().hidden);
}

mod apns;
mod h2_live;
mod text;
