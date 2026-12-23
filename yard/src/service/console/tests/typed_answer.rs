//! The owner's typed yes or no to a keep-list question, through a socket
//! (`docs/design/identities.md` section 4): which replies are recorded as its
//! answer, and which stay replies.

use super::passkey::{Authenticator, enrolled_with, request};
use super::writes::{card_question, example_card, root};
use super::*;
use crate::store::{ActivationState, NewPost, PostKind};

/// A keep-list question with `options`, each a key and a label.
fn asks(options: &[(&str, &str)]) -> String {
    let options: Vec<Value> = options
        .iter()
        .map(|(key, label)| {
            json!({"key": key, "label": label, "recommended": *key == options[0].0,
                   "for": [], "against": []})
        })
        .collect();
    let recommendation = if options.is_empty() { "Yes." } else { "A" };
    json!({"topic": "Old backups", "keep_list": true, "title": "May I delete them?",
           "context": [], "options": options, "recommendation": recommendation})
    .to_string()
}

fn ask(world: &World, body: &str) -> i64 {
    root(world, "switchyard", "owner", PostKind::Question, body)
}

/// A question inside `thread`, as rows written before a question had to open
/// its own thread hold.
fn ask_inside(world: &World, thread: i64, body: &str) -> i64 {
    let new = NewPost {
        sender: "switchyard".to_string(),
        addressee: Some("owner".to_string()),
        kind: PostKind::Question,
        ticket: None,
        reply_to: Some(thread),
        body: body.to_string(),
    };
    world.store.insert_old_post(&new).unwrap().id
}

/// The owner's reply `text` in `thread`, naming `to` where given.
fn say(world: &World, phone: &Authenticator, thread: i64, to: Option<i64>, text: &str) -> Value {
    let mut body = json!({ "text": text });
    if let Some(to) = to {
        body["reply_to"] = json!(to);
    }
    let path = format!("/api/topics/{thread}/reply");
    let session = Some(phone.session.as_str());
    let answer = request(world.addr, session, "POST", &path, &body.to_string(), None);
    assert_eq!(status(&answer), "200", "{answer}");
    serde_json::from_str(super::body(&answer)).unwrap()
}

/// The posts under `thread`'s root, as kind and body.
fn replies(world: &World, thread: i64) -> Vec<(PostKind, String)> {
    let topic = world.store.topic(thread).unwrap();
    let posts = topic.replies.iter();
    posts.map(|post| (post.kind, post.body.clone())).collect()
}

/// That `text` in `thread` was kept as a reply and answered nothing.
fn stays_a_reply(world: &World, phone: &Authenticator, thread: i64, to: Option<i64>, text: &str) {
    let before = replies(world, thread).len();
    say(world, phone, thread, to, text);
    let after = replies(world, thread);
    assert_eq!(after.len(), before + 1, "{after:?}");
    assert_eq!(after[before], (PostKind::Post, text.to_string()));
    assert!(world.store.topic(thread).unwrap().open);
    assert!(world.store.owner_answers("switchyard").unwrap().is_empty());
}

#[test]
fn a_typed_yes_or_no_answers_the_keep_list_question_it_replies_to() {
    let (world, phone) = enrolled_with("typed-match", false);
    for (named, text, recorded) in [(true, "yes", "Yes"), (false, " No.\n", "No")] {
        let question = ask(&world, &asks(&[]));
        let value = say(&world, &phone, question, named.then_some(question), text);
        assert_eq!(
            value["text"],
            format!("Answered switchyard with {recorded}")
        );
        assert!(!world.store.topic(question).unwrap().open);
        let posts = replies(&world, question);
        assert_eq!(posts.len(), 2, "{posts:?}");
        assert_eq!(posts[0].0, PostKind::Post);
        assert_eq!(posts[0].1.trim(), text.trim());
        assert_eq!(posts[1], (PostKind::Answer, recorded.to_string()));
        let answers = world.store.owner_answers("switchyard").unwrap();
        let answer = answers.iter().find(|a| a.post.topic == Some(question));
        let answer = answer.expect("the answer is among the decisions");
        assert!(answer.approves);
        assert_eq!(answer.how(), "session");
        assert_eq!(answer.passkey.as_deref(), Some("phone"));
    }
}

#[test]
fn a_second_typed_yes_is_only_a_reply() {
    let (world, phone) = enrolled_with("typed-twice", false);
    let question = ask(&world, &asks(&[]));
    say(&world, &phone, question, None, "yes");
    say(&world, &phone, question, Some(question), "no");
    let posts = replies(&world, question);
    assert_eq!(posts.last().unwrap(), &(PostKind::Post, "no".to_string()));
    assert_eq!(world.store.owner_answers("switchyard").unwrap().len(), 1);
}

#[test]
fn a_reply_naming_no_post_counts_only_with_one_open_question() {
    let (world, phone) = enrolled_with("typed-unnamed", false);
    let thread = root(&world, "switchyard", "owner", PostKind::Post, "Backups.");
    let first = ask_inside(&world, thread, &asks(&[]));
    let second = ask_inside(&world, thread, &asks(&[]));
    stays_a_reply(&world, &phone, thread, None, "yes");
    // A yes to another post of the thread is for that post.
    stays_a_reply(&world, &phone, thread, Some(thread), "yes");
    let answered = |id: i64| {
        let topic = world.store.topic(thread).unwrap();
        let post = topic.replies.iter().find(|post| post.id == id).unwrap();
        topic.is_answered(post)
    };
    say(&world, &phone, thread, Some(second), "yes");
    assert!(answered(second) && !answered(first));
    // One is left open, so a reply that names no post is for it.
    say(&world, &phone, thread, None, "no");
    assert!(answered(first));
    // Each counts by its own question's `keep_list`, not the root's.
    let answers = world.store.owner_answers("switchyard").unwrap();
    assert_eq!(answers.len(), 2);
    for answer in answers {
        assert!(answer.approves, "{answer:?}");
        assert_eq!(answer.how(), "session");
    }
}

#[test]
fn a_question_with_choices_takes_yes_only_when_it_offers_it() {
    let (world, phone) = enrolled_with("typed-choices", false);
    let other = ask(&world, &asks(&[("A", "Delete them"), ("B", "Keep them")]));
    stays_a_reply(&world, &phone, other, Some(other), "yes");
    let offers = ask(&world, &asks(&[("A", "Yes"), ("B", "No")]));
    say(&world, &phone, offers, Some(offers), "No");
    // As the console's press of the option writes it.
    let answer = (PostKind::Answer, "B. No".to_string());
    assert_eq!(replies(&world, offers)[1], answer);
}

#[test]
fn a_longer_reply_leaves_the_question_open() {
    let (world, phone) = enrolled_with("typed-longer", false);
    let question = ask(&world, &asks(&[]));
    stays_a_reply(
        &world,
        &phone,
        question,
        Some(question),
        "yes, but shorten it",
    );
}

#[test]
fn a_typed_yes_to_a_question_without_keep_list_is_only_a_reply() {
    let (world, phone) = enrolled_with("typed-plain", false);
    let body = asks(&[]).replace("\"keep_list\":true", "\"keep_list\":false");
    let question = ask(&world, &body);
    stays_a_reply(&world, &phone, question, Some(question), "yes");
}

#[test]
fn with_signed_writes_on_a_typed_yes_is_only_a_reply() {
    let (world, phone) = enrolled_with("typed-signed", true);
    let question = ask(&world, &asks(&[]));
    stays_a_reply(&world, &phone, question, Some(question), "yes");
}

/// D-1418-1: only a button on its card answers it.
#[test]
fn a_typed_yes_never_answers_a_card() {
    let (world, phone) = enrolled_with("typed-card", false);
    let body = asks(&[]);
    let question = card_question(&world, "switchyard", &body, &example_card());
    stays_a_reply(&world, &phone, question, Some(question), "yes");
    stays_a_reply(&world, &phone, question, None, "yes");
}

/// A yes that answers the thread's root did approve something, whatever card
/// is open further down.
#[test]
fn a_typed_yes_that_answers_the_root_is_not_told_of_a_card_below() {
    let (world, phone) = enrolled_with("typed-root-card", false);
    let question = ask(&world, &asks(&[]));
    let inner = ask_inside(&world, question, &asks(&[]));
    let inner = world.store.post(inner).unwrap();
    world
        .store
        .put_card(inner, &example_card().to_string())
        .unwrap();
    say(&world, &phone, question, Some(question), "yes");
    let topic = world.store.topic(question).unwrap();
    assert!(topic.is_answered(&topic.root));
    let yes = topic.replies.iter().find(|post| post.body == "yes");
    let note = world.store.card_still_open(yes.unwrap()).unwrap();
    assert_eq!(note, None);
}

/// An answer to a question without `keep_list` approves nothing, whatever
/// the root of its thread asks.
#[test]
fn an_answer_inside_a_keep_list_thread_counts_by_its_own_question() {
    let (world, phone) = enrolled_with("typed-inner-plain", false);
    let thread = ask(&world, &asks(&[]));
    let choices = [("A", "Yes"), ("B", "No")];
    let body = asks(&choices).replace("\"keep_list\":true", "\"keep_list\":false");
    let inner = ask_inside(&world, thread, &body);
    let path = format!("/api/questions/{inner}/answer");
    let session = Some(phone.session.as_str());
    let sent = r#"{"option": "A"}"#;
    let answer = request(world.addr, session, "POST", &path, sent, None);
    assert_eq!(status(&answer), "200", "{answer}");
    let answers = world.store.owner_answers("switchyard").unwrap();
    assert_eq!(answers.len(), 1);
    assert!(!answers[0].approves);
}

/// D-1418-1 holds for a card on a question without `keep_list` too. Other
/// words to it are the role's to act on, so they carry no note.
#[test]
fn a_typed_yes_to_a_card_without_keep_list_is_told_it_is_still_open() {
    let (world, phone) = enrolled_with("typed-plain-card", false);
    let body = asks(&[]).replace("\"keep_list\":true", "\"keep_list\":false");
    let question = card_question(&world, "switchyard", &body, &example_card());
    let told = |text: &str| {
        let topic = world.store.topic(question).unwrap();
        let reply = topic.replies.iter().rev().find(|post| post.body == text);
        world.store.card_still_open(reply.unwrap()).unwrap()
    };
    let open = format!("Question P-{question} is still open, and only a button on its card");
    stays_a_reply(&world, &phone, question, Some(question), "yes");
    assert!(told("yes").is_some_and(|note| note.contains(&open)));
    stays_a_reply(&world, &phone, question, None, "No.");
    assert!(told("No.").is_some_and(|note| note.contains(&open)));
    stays_a_reply(&world, &phone, question, None, "Thursday suits me");
    assert_eq!(told("Thursday suits me"), None);
    // A yes that answers the thread's one keep-list question did approve
    // something, though the card is open.
    let inner = ask_inside(&world, question, &asks(&[]));
    say(&world, &phone, question, None, "Yes!");
    let topic = world.store.topic(question).unwrap();
    let asked = topic.replies.iter().find(|post| post.id == inner);
    assert!(topic.is_answered(asked.unwrap()));
    assert_eq!(told("Yes!"), None);
}

/// The same for such a card further down the thread, told of a yes that
/// names no post.
#[test]
fn a_typed_yes_naming_no_post_is_told_of_a_card_without_keep_list_below() {
    let (world, phone) = enrolled_with("typed-plain-below", false);
    let thread = root(&world, "switchyard", "owner", PostKind::Post, "Backups.");
    let body = asks(&[]).replace("\"keep_list\":true", "\"keep_list\":false");
    let inner = ask_inside(&world, thread, &body);
    let card = example_card().to_string();
    let post = world.store.post(inner).unwrap();
    world.store.put_card(post, &card).unwrap();
    stays_a_reply(&world, &phone, thread, None, "yes");
    let topic = world.store.topic(thread).unwrap();
    let yes = topic.replies.iter().find(|post| post.body == "yes");
    let note = world.store.card_still_open(yes.unwrap()).unwrap();
    let open = format!("Question P-{inner} is still open, and only a button on its card");
    assert!(note.is_some_and(|note| note.contains(&open)));
}

/// `world`'s store with activations on for `roles`.
fn activating(world: &World, roles: &[&str]) -> Store {
    let mut routing = crate::store::ParkRouting::default();
    for role in roles {
        let on = crate::store::Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_minutes: 60,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        };
        routing.activating.insert(role.to_string(), on);
    }
    Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(routing)
}

/// The owner's reply `text` to `question`, written through `store`.
fn reply_through(store: &Store, question: i64, text: &str) {
    use super::super::writes::{By, Target, run};
    let by = By {
        label: "phone",
        signed: false,
        signed_writes: false,
    };
    let limits = crate::store::SummaryLimits {
        reserve: 1,
        per_day: 1,
    };
    let target = Target::Reply(question.to_string());
    let body = json!({ "text": text }).to_string();
    let roles = ["switchyard"];
    run(
        store,
        &roles,
        "switchyard",
        &target,
        body.as_bytes(),
        by,
        limits,
    )
    .unwrap();
}

/// The subjects of the activations waiting to start, as role and subject.
fn queued(store: &Store) -> Vec<(String, String)> {
    let waiting = store.startable_activations().unwrap().into_iter();
    waiting
        .filter(|activation| activation.state == ActivationState::Queued)
        .map(|activation| (activation.role, activation.subject))
        .collect()
}

/// The asker is queued once, on the answer, not on the reply too.
#[test]
fn a_typed_yes_starts_the_role_once() {
    let (world, _phone) = enrolled_with("typed-start", false);
    let store = activating(&world, &["switchyard"]);
    let question = ask(&world, &asks(&[]));
    reply_through(&store, question, "yes");
    let topic = store.topic(question).unwrap();
    let answer = topic.replies.last().unwrap();
    assert_eq!(answer.kind, PostKind::Answer);
    let on_answer = ("switchyard".to_string(), format!("post:{}", answer.id));
    assert_eq!(queued(&store), [on_answer]);
}

/// Each session running on the thread is sent the owner's own words and then
/// the answer, and the asker still starts once.
#[test]
fn a_typed_no_reaches_the_running_sessions_in_the_owners_words() {
    let (world, _phone) = enrolled_with("typed-running", false);
    let store = activating(&world, &["switchyard", "flywheel"]);
    let question = ask(&world, &asks(&[("A", "Yes"), ("B", "No")]));
    let mut jobs = Vec::new();
    for role in ["switchyard", "flywheel"] {
        let subject = crate::store::Subject::parse(&format!("topic:{question}")).unwrap();
        let activation = store.start_activation(role, subject, "owner").unwrap();
        let started = crate::store::Started {
            key: activation.job_key(),
            ..Default::default()
        };
        store.mark_running(activation.id, &started).unwrap();
        jobs.push(activation.job_key());
    }
    reply_through(&store, question, " No.\n");
    let topic = store.topic(question).unwrap();
    let [reply, answer] = &topic.replies[..] else {
        panic!("{:?}", topic.replies)
    };
    assert_eq!(answer.body, "B. No");
    let asker = jobs[0].clone();
    for job in jobs {
        let sends = store.sends_for(&job).unwrap();
        let items: Vec<&str> = sends.iter().map(|send| send.item.as_str()).collect();
        let both = [format!("P-{}", reply.id), format!("P-{}", answer.id)];
        assert_eq!(items, both, "{job}");
        assert!(sends[0].text.contains("No."), "{}", sends[0].text);
    }
    // The asker has it whole.
    let whole = crate::store::frame("post", &format!("P-{}", reply.id), "owner", " No.");
    assert_eq!(store.sends_for(&asker).unwrap()[0].text, whole);
    let on_answer = ("switchyard".to_string(), format!("post:{}", answer.id));
    assert_eq!(queued(&store), [on_answer]);
}
