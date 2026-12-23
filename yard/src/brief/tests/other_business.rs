//! The role's other business in a brief (t-1472): commitments off the
//! subject on one line, headlines of the subject alone, and the factory's
//! state about the subject's ticket.

use super::*;
use crate::store::journal_tests::running;

/// The store as another activation of the role on `ticket` writes in it.
fn another_session(store: Store, ticket: TicketId) -> Store {
    let activation = running(&store, ROLE, "park:1", Some(ticket.0));
    store.with_activation(activation, ROLE)
}

/// The role's own post: a topic on `ticket`, or a reply to `reply_to`.
fn said(store: &Store, ticket: TicketId, reply_to: Option<i64>, body: &str) -> i64 {
    let new = NewPost {
        sender: ROLE.to_string(),
        addressee: reply_to.is_none().then(|| "surveyor".to_string()),
        kind: PostKind::Post,
        ticket: Some(ticket),
        reply_to,
        body: body.to_string(),
    };
    store.new_post_headed(&new, &[], HEADLINE).unwrap().id
}

fn ruled(store: &Store, ticket: TicketId, body: &str) -> i64 {
    let new = NewPost {
        sender: ROLE.to_string(),
        addressee: Some("surveyor".to_string()),
        kind: PostKind::Decision,
        ticket: Some(ticket),
        reply_to: None,
        body: body.to_string(),
    };
    store
        .new_post_with(&new, &[], (None, None), Some(&NewReach::default()))
        .unwrap()
        .id
}

fn park(store: &Store, ticket: TicketId) -> i64 {
    store
        .append_event(ticket, "parked", &json!({"reason": "questions"}))
        .unwrap()
        .seq
}

#[test]
fn a_commitment_on_the_subject_is_whole_and_another_is_one_line() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let long = format!("first line\nsecond line {} TAIL", "y".repeat(100));
    let here = store
        .add_commitment(ROLE, "ticket:t-1:merged", &long, 30)
        .unwrap();
    let there = store
        .add_commitment(ROLE, "ticket:t-2:merged", &long, 30)
        .unwrap();
    let built = brief(&store, &format!("park:{}", park(&store, t1)));
    let part = part(&built, "Commitments");
    let whole = part
        .lines()
        .find(|line| line.starts_with(&format!("- {} ", here.name())))
        .unwrap();
    assert!(
        whole.contains("when ticket:t-1:merged: first line"),
        "{part}"
    );
    assert!(part.contains("TAIL"), "{part}");
    let short = part
        .lines()
        .find(|line| line.starts_with(&format!("- {} ", there.name())))
        .unwrap();
    let text = format!("first line second line {}", "y".repeat(57));
    assert_eq!(text.chars().count(), 80);
    assert_eq!(
        short,
        format!(
            "- {} (open) when ticket:t-2:merged, {t2}: {text}",
            there.name()
        )
    );
    assert!(
        part.contains("Full text: `yard commitment list --role coordinator`\n"),
        "{part}"
    );
}

#[test]
fn headlines_keep_what_other_sessions_did_on_the_subject_and_nothing_else() {
    let (store, clock) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let asked = write(&store, PostKind::Post, Some(t1), "Look.").id;
    let parked = park(&store, t1);
    let store = another_session(store, t1);
    let tick = || clock.advance(Duration::from_secs(60));
    let root = said(&store, t1, None, "A thread.");
    tick();
    let opened = said(&store, t1, None, "KEPT topic");
    tick();
    let reply = said(&store, t1, Some(root), "KEPT reply");
    tick();
    let elsewhere = said(&store, t2, None, "UNRELATED topic");
    let line = store.add_journal("held: a journal line", None).unwrap();
    store.label(t1, "a-label", false).unwrap();
    store.append_event(t1, "unparked", &json!({})).unwrap();
    store.append_event(t2, "unparked", &json!({})).unwrap();
    let ruling = ruled(&store, t1, "Read at: none.\nThe ruling.");
    let built = brief(&store, &format!("post:{asked}"));
    let headlines = part(&built, HEADLINES);
    assert!(
        headlines.contains(&format!("topic opened P-{opened}")),
        "{headlines}"
    );
    assert!(
        headlines.contains(&format!("reply P-{reply}")),
        "{headlines}"
    );
    assert!(headlines.contains("unparked"), "{headlines}");
    assert!(
        !headlines.contains(&format!("P-{elsewhere}")),
        "{headlines}"
    );
    assert!(!headlines.contains(&format!("{t2}")), "{headlines}");
    assert!(
        !headlines.contains(&format!("J-{}", line.id)),
        "{headlines}"
    );
    assert!(!headlines.contains("label"), "{headlines}");
    // The decision is in the subject's decisions, and only there.
    let decisions = part(&built, "Decisions");
    assert!(decisions.contains(&format!("P-{ruling}")), "{decisions}");
    assert!(!headlines.contains(&format!("P-{ruling}")), "{headlines}");
    // The park's subject lists the ticket's events, the unpark among them.
    let built = brief(&store, &format!("park:{parked}"));
    assert!(part(&built, "Subject").contains(" unparked: "));
    let headlines = part(&built, HEADLINES);
    assert!(!headlines.contains("unparked"), "{headlines}");
}

#[test]
fn split_work_lists_a_joined_tickets_decision_first() {
    let (store, clock) = store();
    let t1 = ticket(&store, "slice two", &[]).id;
    let t2 = ticket(&store, "slice one", &[]).id;
    store.block(t1, t2).unwrap();
    let seq = park(&store, t1);
    let store = another_session(store, t2);
    let joined = ruled(&store, t2, "Read at: none.\nThe shared shape.");
    clock.advance(Duration::from_secs(60));
    let shown = ruled(&store, t2, "Read at: none.\nAnother shape.");
    clock.advance(Duration::from_secs(60));
    let newer = said(&store, t1, None, "A newer topic.");
    // No room for the two in the decisions part, so headlines are all that
    // can tell of them.
    let role = Role {
        decisions_max_bytes: 100,
        ..Role::default()
    };
    let subject = format!("park:{seq}");
    let built = brief_with(&store, &role, &subject);
    let headlines = part(&built, HEADLINES);
    assert!(!headlines.contains(&format!("P-{joined}")), "{headlines}");

    store
        .append_event(t1, crate::store::TICKET_SPLIT, &json!({"parent": "t-9"}))
        .unwrap();
    let built = brief_with(&store, &role, &subject);
    let headlines = part(&built, HEADLINES);
    let at = |id: i64| headlines.find(&format!("P-{id}")).expect(headlines);
    assert!(at(joined) < at(newer), "{headlines}");
    assert!(at(shown) < at(newer), "{headlines}");
}

#[test]
fn the_factory_keeps_to_the_subjects_ticket_and_counts_the_rest() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let t2 = ticket(&store, "other", &[]).id;
    let seq = park(&store, t1);
    park(&store, t2);
    let built = brief(&store, &format!("park:{seq}"));
    let factory = part(&built, "The factory now");
    assert!(factory.contains("- parked t-1: questions"), "{factory}");
    assert!(!factory.contains("t-2"), "{factory}");
    assert!(
        factory.contains("elsewhere: 0 running, 1 parked,")
            && factory.contains("; yard status for the rest\n"),
        "{factory}"
    );
    // A subject with no ticket keeps the whole list.
    let note = write(&store, PostKind::Post, None, "Look.");
    let built = brief(&store, &format!("post:{}", note.id));
    let factory = part(&built, "The factory now");
    assert!(factory.contains("parked t-1"), "{factory}");
    assert!(factory.contains("parked t-2"), "{factory}");
    assert!(!factory.contains("elsewhere:"), "{factory}");
}

#[test]
fn the_factory_shows_a_red_main_of_the_tickets_repo_and_no_other() {
    let (store, _) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let seq = park(&store, t1);
    let subject = format!("park:{seq}");
    store.record_main(REPO, false).unwrap();
    store.record_main("example/other", true).unwrap();
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(!factory.contains(REPO), "{factory}");
    assert!(!factory.contains("example/other"), "{factory}");
    store.record_main(REPO, true).unwrap();
    let built = brief(&store, &subject);
    let factory = part(&built, "The factory now");
    assert!(factory.contains(REPO), "{factory}");
    assert!(!factory.contains("example/other"), "{factory}");
}

/// One fixed store: the role has commitments on other tickets, another
/// session of it wrote about them, and they are parked. Run with
/// `--nocapture` to read the size of the brief of a park on the one ticket:
/// 14375 bytes before t-1472, 10376 with it.
#[test]
fn the_size_of_one_fixed_stores_brief() {
    let (store, clock) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let others: Vec<TicketId> = (0..8)
        .map(|n| ticket(&store, &format!("other {n}"), &[]).id)
        .collect();
    let parked = store
        .append_event(t1, "parked", &json!({"reason": "questions"}))
        .unwrap()
        .seq;
    for other in &others {
        store
            .append_event(*other, "parked", &json!({"reason": "questions"}))
            .unwrap();
        store
            .add_commitment(
                ROLE,
                &format!("ticket:{other}:merged"),
                &"Check what the change left behind and say so. ".repeat(8),
                30,
            )
            .unwrap();
    }
    let activation = running(&store, ROLE, "park:1", Some(others[0].0));
    let store = store.with_activation(activation, ROLE);
    for other in &others {
        clock.advance(Duration::from_secs(60));
        said(
            &store,
            *other,
            None,
            &"Held until the base is fixed. ".repeat(5),
        );
    }
    let bytes = brief(&store, &format!("park:{parked}")).text().len();
    println!("fixed store brief: {bytes} bytes");
}
