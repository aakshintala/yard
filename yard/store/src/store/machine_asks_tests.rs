use super::decision_life::{AnswerSubject, KeepItem};
use super::machine_asks::{DeleteAsk, RentAsk};
use super::*;
use crate::store::testing;

fn rent() -> RentAsk {
    RentAsk {
        host: "rented-1".into(),
        service: "boat".into(),
        size: "default".into(),
        hourly_price: 0.036,
        storage_price: 0.0,
        plan: "$20 a month".into(),
        monthly_limit: 40.0,
    }
}

fn store() -> Store {
    testing::store().0.with_routing(testing::team())
}

fn ask(store: &Store, body: String) -> Result<i64, StoreError> {
    let post = store.new_post(&NewPost {
        sender: "surveyor".into(),
        addressee: Some(OWNER.into()),
        kind: PostKind::Question,
        ticket: None,
        reply_to: None,
        body,
    })?;
    Ok(post.id)
}

fn answer(store: &Store, sender: &str, question: i64, body: &str) -> Result<i64, StoreError> {
    let post = store.new_post(&NewPost {
        sender: sender.into(),
        addressee: None,
        kind: PostKind::Answer,
        ticket: None,
        reply_to: Some(question),
        body: body.into(),
    })?;
    Ok(post.id)
}

#[test]
fn rent_yes_with_host_redaction_records_the_asked_host() {
    let store = store().with_redactor(crate::values::redact::Known::new(
        vec![],
        None,
        vec!["rented-1".into()],
    ));
    let question = ask(&store, rent().question()).unwrap();
    assert_eq!(
        store.open_machine_ask(KeepItem::Spend, "rented-1").unwrap(),
        Some(question)
    );
    answer(&store, OWNER, question, "A. Yes, rent it").unwrap();
    assert!(
        store.live_rented_machine("rented-1").unwrap().is_some(),
        "asked host missing; masked row: {:?}",
        store.live_rented_machine("[host]").unwrap()
    );
    let machine = store.live_rented_machine("rented-1").unwrap().unwrap();
    let delete = DeleteAsk {
        host: "rented-1".into(),
        machine: machine.id,
        service: "boat".into(),
        size: "default".into(),
        lost: vec![],
    };
    let wrong = DeleteAsk {
        host: "other-host".into(),
        ..delete.clone()
    };
    assert!(ask(&store, wrong.question()).is_err());
    let question = ask(&store, delete.question()).unwrap();
    assert_eq!(
        store
            .open_machine_ask(KeepItem::Deletion, "rented-1")
            .unwrap(),
        Some(question)
    );
    answer(&store, OWNER, question, "A. Yes, delete it").unwrap();
    assert_eq!(
        store
            .live_rented_machine("rented-1")
            .unwrap()
            .unwrap()
            .wanted,
        "deleted"
    );
    let post = store
        .new_post(&NewPost {
            sender: "surveyor".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "rented-1".into(),
        })
        .unwrap();
    assert_eq!(post.body, "[host]");
}

#[test]
fn masked_phantom_migration_keeps_possible_real_machines() {
    let store = store();
    let q = ask(
        &store,
        RentAsk {
            host: "[host]".into(),
            ..rent()
        }
        .question(),
    )
    .unwrap();
    assert!(answer(&store, OWNER, q, "A. Yes, rent it").is_err());
    let q = ask(&store, rent().question()).unwrap();
    answer(&store, OWNER, q, "A. Yes, rent it").unwrap();
    store
        .conn
        .execute(
            "UPDATE rented_machines SET host = '[host]' WHERE host = 'rented-1'",
            [],
        )
        .unwrap();
    let phantom = store.live_rented_machine("[host]").unwrap().unwrap();
    store
        .conn
        .execute_batch(include_str!(
            "testdata/squashed/202701010600_masked_machine.sql"
        ))
        .unwrap();
    assert!(store.live_rented_machine("[host]").unwrap().is_none());
    assert!(store.rented_machine(phantom.id).unwrap().unwrap().gone);

    let q = ask(&store, rent().question()).unwrap();
    answer(&store, OWNER, q, "A. Yes, rent it").unwrap();
    store
        .conn
        .execute(
            "UPDATE rented_machines SET host = '[host]' WHERE host = 'rented-1'",
            [],
        )
        .unwrap();
    let live = store.live_rented_machine("[host]").unwrap().unwrap();
    store.begin_machine_op(live.id, "make", "key", 1).unwrap();
    store
        .conn
        .execute_batch(include_str!(
            "testdata/squashed/202701010600_masked_machine.sql"
        ))
        .unwrap();
    assert!(store.live_rented_machine("[host]").unwrap().is_some());
}

#[test]
fn the_rent_question_says_what_the_yes_covers() {
    let q = QuestionBody::parse(&rent().question()).unwrap();
    assert_eq!(q.title, "Rent a machine for yard?");
    assert!(q.keep_list);
    assert_eq!(
        q.context,
        [
            "Service boat, size `default`. $0.036 an hour while it runs, nothing while it sleeps. \
             Needs boat's $20 a month plan, which you buy yourself. \
             Yard will use at most $40 a month.",
            "Yard will start and stop it without asking, put it on your private network where it \
             can reach only yard, and give it a worker token for `rented-1` and yard's own access \
             to your repos. boat can read what is on its disk.",
            "Host: rented-1",
            "Service: boat",
            "Size: default",
            "Price an hour in dollars: 0.036",
            "Storage price a month in dollars: 0",
            "Plan: $20 a month",
            "Limit a month in dollars: 40",
        ]
    );
    assert_eq!(RentAsk::from_body(&rent().question()), Some(rent()));
}

#[test]
fn only_the_owners_yes_to_that_question_records_the_terms() {
    let store = store();
    // A no records nothing else.
    let no = ask(&store, rent().question()).unwrap();
    answer(&store, OWNER, no, "B. No").unwrap();
    // Neither does a yes with conditions, or a role's yes.
    let but = ask(&store, rent().question()).unwrap();
    answer(&store, OWNER, but, "A. Yes, rent it\n\nbut a smaller one").unwrap();
    let role = ask(&store, rent().question()).unwrap();
    let _ = answer(&store, "flywheel", role, "A. Yes, rent it");
    let approves = |id, item| store.approves(AnswerSubject::Topic(id), item).unwrap();
    for id in [no, but, role] {
        assert!(!approves(id, KeepItem::Spend), "P-{id}");
    }
    assert_eq!(store.live_rented_machine("rented-1").unwrap(), None);

    let yes = ask(&store, rent().question()).unwrap();
    answer(&store, OWNER, yes, "A. Yes, rent it").unwrap();
    assert!(approves(yes, KeepItem::Spend));
    assert!(!approves(yes, KeepItem::Deletion));
    assert!(!approves(no, KeepItem::Spend));
    let made = store.live_rented_machine("rented-1").unwrap().unwrap();
    assert_eq!(made.question, format!("P-{yes}"));
    assert_eq!(
        (
            made.service.as_str(),
            made.size.as_str(),
            made.plan.as_str()
        ),
        ("boat", "default", "$20 a month")
    );
    assert_eq!(
        (made.hourly_price, made.storage_price, made.monthly_limit),
        (0.036, 0.0, 40.0)
    );
    assert_eq!((made.wanted.as_str(), made.service_id), ("up", None));

    // New terms for the same machine keep its row.
    let more = RentAsk {
        monthly_limit: 60.0,
        ..rent()
    };
    let yes = ask(&store, more.question()).unwrap();
    answer(&store, OWNER, yes, "A. Yes, rent it").unwrap();
    let now = store.live_rented_machine("rented-1").unwrap().unwrap();
    assert_eq!((now.id, now.monthly_limit), (made.id, 60.0));

    // Deleting it is its own question, and its yes is what is recorded.
    let delete = DeleteAsk {
        host: "rented-1".into(),
        machine: made.id,
        service: "boat".into(),
        size: "default".into(),
        lost: vec!["t-7: commit abc is not pushed.".into()],
    };
    let q = QuestionBody::parse(&delete.question()).unwrap();
    assert_eq!(q.title, "Delete the rented machine rented-1 and its disk?");
    assert!(q.keep_list);
    assert_eq!(
        q.context,
        [
            "t-7: commit abc is not pushed.",
            "boat deletes the machine and its disk, and neither can be recovered. \
             Tickets placed there park as `host_lost`. Renting it again needs a new yes.",
            "Host: rented-1",
            &format!("Machine: {}", made.id),
            "Service: boat",
            "Size: default",
        ]
    );
    let options: Vec<_> = q
        .options
        .iter()
        .map(|o| (o.key.as_str(), o.label.as_str(), o.body.join(" ")))
        .collect();
    assert_eq!(
        options,
        [
            (
                "A",
                "Yes, delete it",
                "The disk is lost, with any work on it that is not pushed.".to_string()
            ),
            (
                "B",
                "No",
                "The machine and its disk stay as they are.".to_string()
            ),
        ]
    );
    let gone = ask(&store, delete.question()).unwrap();
    assert_eq!(
        store.live_rented_machine("rented-1").unwrap().unwrap(),
        now,
        "asking changes nothing"
    );
    answer(&store, OWNER, gone, "A. Yes, delete it").unwrap();
    assert!(approves(gone, KeepItem::Deletion));
    assert!(!approves(gone, KeepItem::Spend));
    let leaving = store.live_rented_machine("rented-1").unwrap().unwrap();
    assert_eq!(leaving.wanted, "deleted");

    // A yes to rent it, given while it leaves, is refused and not kept.
    let late = ask(&store, rent().question()).unwrap();
    assert!(answer(&store, OWNER, late, "A. Yes, rent it").is_err());
    assert!(!approves(late, KeepItem::Spend));
}

#[test]
fn nobody_else_can_file_change_or_answer_one() {
    let mut store = store();
    let id = ask(&store, rent().question()).unwrap();
    let reworded = rent().question().replace("at most $40", "at most $4");
    assert!(ask(&store, reworded).is_err());
    store.set_caller(Some("surveyor"));
    assert!(ask(&store, rent().question()).is_err());
    assert!(answer(&store, OWNER, id, "A. Yes, rent it").is_err());
    assert_eq!(store.live_rented_machine("rented-1").unwrap(), None);
}

/// A question asked inside a machine question's thread is another question:
/// the same words said to it rent nothing, and it holds no ended one open.
#[test]
fn a_question_inside_its_thread_neither_answers_it_nor_keeps_it_open() {
    let store = store();
    let id = ask(&store, rent().question()).unwrap();
    let body = serde_json::json!({
        "topic": "Plan", "keep_list": true, "title": "Is this the plan?",
        "context": [],
        "options": [
            {"key": "A", "label": "Yes, rent it", "recommended": false, "body": ["Go on."]},
            {"key": "B", "label": "No", "recommended": false, "body": ["Stop."]}
        ],
        "recommendation": "Either."
    });
    let inside = || {
        let question = NewPost {
            sender: "surveyor".into(),
            addressee: Some(OWNER.into()),
            kind: PostKind::Question,
            ticket: None,
            reply_to: Some(id),
            body: body.to_string(),
        };
        store.new_post(&question).unwrap().id
    };
    answer(&store, OWNER, inside(), "A. Yes, rent it").unwrap();
    let approved = store.approves(AnswerSubject::Topic(id), KeepItem::Spend);
    assert!(!approved.unwrap());
    assert_eq!(store.live_rented_machine("rented-1").unwrap(), None);
    let open = || store.open_machine_ask(KeepItem::Spend, "rented-1").unwrap();
    assert_eq!(open(), Some(id));

    answer(&store, OWNER, id, "B. No").unwrap();
    inside();
    assert!(store.topic(id).unwrap().open);
    assert_eq!(open(), None);
}
