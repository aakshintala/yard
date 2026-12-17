//! The subject a due commitment or post-commitment takes the ticket of, and
//! the longest names the config allows.

use super::*;

#[test]
fn a_due_subject_on_a_topic_or_a_post_trigger_takes_the_ticket_of_its_record() {
    let (store, _clock) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let other = ticket(&store, "other", &[]).id;
    decide(&store, Some(t1), "RULE ON T1", NewReach::default());
    decide(&store, Some(other), "RULE ON OTHER", NewReach::default());
    let root = write(&store, PostKind::Post, Some(t1), "A topic.");
    let on_topic = store
        .add_commitment(ROLE, &format!("topic:{}:closed", root.id), "follow up", 30)
        .unwrap();
    let on_post = store
        .add_commitment(ROLE, "post:post", "answer the note", 30)
        .unwrap();
    // The note that fires `post:post` is about `t1`.
    write(&store, PostKind::Post, Some(t1), "Another note.");
    store.resolve_topic(root.id, "yardd", None).unwrap();
    assert_eq!(store.commitment(on_topic.id).unwrap().ticket, None);
    assert_eq!(store.commitment(on_post.id).unwrap().ticket, None);
    for commitment in [on_post.id, on_topic.id] {
        let built = brief(&store, &format!("due:{commitment}"));
        let decisions = part(&built, "Decisions");
        assert!(
            decisions.contains("RULE ON T1"),
            "{commitment}: {decisions}"
        );
        assert!(!decisions.contains("RULE ON OTHER"), "{decisions}");
    }
}

#[test]
fn a_due_subject_on_a_topic_closed_by_a_ticketless_answer_takes_the_topics_ticket() {
    let (store, _clock) = store();
    let t1 = ticket(&store, "subject", &[]).id;
    let other = ticket(&store, "other", &[]).id;
    decide(&store, Some(t1), "RULE ON T1", NewReach::default());
    decide(&store, Some(other), "RULE ON OTHER", NewReach::default());
    let root = store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(t1),
            reply_to: None,
            body: "A topic?".to_string(),
        })
        .unwrap();
    let on_topic = store
        .add_commitment(ROLE, &format!("topic:{}:closed", root.id), "follow up", 30)
        .unwrap();
    // The answer names no ticket, though its topic is on `t1`.
    let answer = NewPost {
        sender: "owner".to_string(),
        addressee: Some("surveyor".to_string()),
        kind: PostKind::Answer,
        ticket: None,
        reply_to: Some(root.id),
        body: "Done.".to_string(),
    };
    store.new_post(&answer).unwrap();
    let fired = store.commitment(on_topic.id).unwrap();
    assert!(fired.fired_post.is_some());
    let built = brief(&store, &format!("due:{}", on_topic.id));
    let decisions = part(&built, "Decisions");
    assert!(decisions.contains("RULE ON T1"), "{decisions}");
    assert!(!decisions.contains("RULE ON OTHER"), "{decisions}");
}

#[test]
fn a_topic_closed_by_an_answer_naming_another_ticket_takes_the_topics_ticket() {
    let (store, _clock) = store();
    let a = ticket(&store, "subject", &[]).id;
    let b = ticket(&store, "other", &[]).id;
    decide(&store, Some(a), "RULE ON A", NewReach::default());
    decide(&store, Some(b), "RULE ON B", NewReach::default());
    let repo_rule_a = NewReach {
        repos: vec![REPO.to_string()],
        ..repo_rule(REPO)
    };
    decide(&store, Some(a), "REPO RULE", repo_rule_a);
    lesson(&store, &[&format!("ticket:{a}")], "LESSON ON A");
    lesson(&store, &[&format!("ticket:{b}")], "LESSON ON B");
    let root = store
        .new_post(&NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(a),
            reply_to: None,
            body: "A topic?".to_string(),
        })
        .unwrap();
    let on_topic = store
        .add_commitment(ROLE, &format!("topic:{}:closed", root.id), "follow up", 30)
        .unwrap();
    let answer = NewPost {
        sender: "owner".to_string(),
        addressee: Some("surveyor".to_string()),
        kind: PostKind::Answer,
        ticket: Some(b),
        reply_to: Some(root.id),
        body: "Done.".to_string(),
    };
    store.new_post(&answer).unwrap();
    let fired = store.commitment(on_topic.id).unwrap();
    assert!(fired.fired_post.is_some());
    assert_eq!(fired.ticket, None);
    let built = brief(&store, &format!("due:{}", on_topic.id));
    let decisions = part(&built, "Decisions");
    assert!(decisions.contains("RULE ON A"), "{decisions}");
    assert!(decisions.contains("REPO RULE"), "{decisions}");
    assert!(!decisions.contains("RULE ON B"), "{decisions}");
    let text = built.text();
    assert!(text.contains("LESSON ON A"), "{text}");
    assert!(!text.contains("LESSON ON B"), "{text}");
}

#[test]
fn a_post_commitment_fired_by_a_ticketed_post_takes_that_posts_ticket() {
    let (store, _clock) = store();
    let a = ticket(&store, "subject", &[]).id;
    let b = ticket(&store, "other", &[]).id;
    decide(&store, Some(a), "RULE ON A", NewReach::default());
    decide(&store, Some(b), "RULE ON B", NewReach::default());
    lesson(&store, &[&format!("ticket:{a}")], "LESSON ON A");
    lesson(&store, &[&format!("ticket:{b}")], "LESSON ON B");
    let on_post = store
        .add_commitment(ROLE, "post:post", "answer the note", 30)
        .unwrap();
    write(&store, PostKind::Post, Some(a), "A note.");
    let fired = store.commitment(on_post.id).unwrap();
    assert!(fired.fired_post.is_some());
    assert_eq!(fired.ticket, None);
    let built = brief(&store, &format!("due:{}", on_post.id));
    let decisions = part(&built, "Decisions");
    assert!(decisions.contains("RULE ON A"), "{decisions}");
    assert!(!decisions.contains("RULE ON B"), "{decisions}");
    let text = built.text();
    assert!(text.contains("LESSON ON A"), "{text}");
    assert!(!text.contains("LESSON ON B"), "{text}");
}

#[test]
fn the_longest_names_the_config_allows_keep_each_left_out_line_whole() {
    let role_name = "r".repeat(crate::config::MAX_NAME_BYTES);
    let repo = format!("example/{}", "w".repeat(crate::config::MAX_REPO_BYTES - 8));
    let (store, clock) = store();
    let t1 = store
        .new_ticket(&NewTicket {
            repo: repo.clone(),
            ..crate::store::testing::new_ticket("subject", &[])
        })
        .unwrap()
        .id;
    let evidence = write(&store, PostKind::Post, Some(t1), "evidence");
    for n in 0..200 {
        store
            .add_commitment(&role_name, "ticket:t-1:merged", &format!("c {n}"), 1000)
            .unwrap();
        let new = NewLesson {
            role: role_name.clone(),
            kind: LessonKind::Fact,
            scopes: vec!["ticket:t-1".to_string()],
            evidence: format!("P-{}", evidence.id),
            text: format!("lesson {n} {}", "x".repeat(60)),
            replaces: None,
        };
        store.add_lesson(&new, 8000).unwrap();
    }
    for n in 0..30 {
        clock.advance(Duration::from_secs(1));
        let reach = NewReach {
            repos: vec![repo.clone()],
            ..repo_rule(&repo)
        };
        decide(
            &store,
            Some(t1),
            &format!("repo rule {n} {}", "y".repeat(60)),
            reach,
        );
    }
    let min = crate::config::MIN_PART_BYTES;
    let role = Role {
        commitments_max_bytes: min,
        lessons_matched_max_bytes: min,
        decisions_max_bytes: min,
        ..Role::default()
    };
    let subject = Subject::parse(&format!("topic:{}", evidence.id)).unwrap();
    let built = build(
        &store,
        &role_name,
        &role,
        subject,
        PREAMBLE,
        AUTHORITY,
        CHARTER,
        &Triage::default(),
    )
    .unwrap();
    for (name, line) in [
        ("Commitments", format!("--role {role_name}`")),
        (
            "Lessons for this subject",
            format!("--role {role_name} --subject {subject}`"),
        ),
        ("Decisions", format!("--repo {repo}`")),
    ] {
        let text = part(&built, name);
        assert!(text.len() <= min, "{name}: {}", text.len());
        let last = text.trim_end().lines().last().unwrap();
        assert!(last.ends_with(&line), "{name}: {last}");
        assert!(
            last.split(' ').next().unwrap().parse::<usize>().is_ok(),
            "{last}"
        );
    }
}
