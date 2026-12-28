//! Owner posts that exceed the first-join message or subject budgets.

use super::*;

/// On first joining a long thread: the newest up to 8 KB, and any that
/// replies to the role's own post; the rest stay in yard's text.
#[test]
fn joining_a_long_thread_gives_the_newest_8_kb_and_replies_to_the_role() {
    let h = harness("");
    let long = |word: &str| format!("{word}\n\n{}", "word ".repeat(600));
    let root = say(&h, "surveyor", None, "A long thread");
    let own = say(&h, ROLE, Some(root), "Mine");
    let to_own = say(&h, "owner", Some(own), &long("TO-MINE"));
    let older = say(&h, "owner", Some(root), &long("OLDER"));
    let newer = say(&h, "owner", Some(root), &long("NEWER"));
    let newest = say(&h, "owner", Some(root), &long("NEWEST"));
    h.tick();
    let (text, messages) = started(&h);
    let ids: Vec<bool> = [to_own, older, newer, newest]
        .iter()
        .map(|id| {
            messages
                .iter()
                .any(|m| m.contains(&format!("post P-{id} by")))
        })
        .collect();
    assert_eq!(ids, [true, false, true, true]);
    assert!(text.contains("OLDER"), "{text}");
    for word in ["TO-MINE", "NEWER", "NEWEST"] {
        assert!(!text.contains(word), "{word}");
    }
}

#[test]
fn owner_posts_cut_from_a_joining_brief_are_not_acknowledged_and_return_on_resume() {
    let h = harness("");
    h.jobs.resumable();
    h.jobs.hold(true);
    let root = say(&h, "surveyor", None, "A long discussion");
    let replies: Vec<_> = (0..12)
        .map(|n| {
            let body = format!("OWNER-REPLY-{n:02}\n\n{}", "x".repeat(3000));
            (say(&h, "owner", Some(root), &body), body)
        })
        .collect();
    let [first] = h.tick().try_into().unwrap();
    let (text, messages) = started(&h);
    let omitted: Vec<_> = replies
        .iter()
        .filter(|(_, body)| {
            let marker = body.lines().next().unwrap();
            !text.contains(marker) && !messages.iter().any(|message| message.contains(marker))
        })
        .collect();
    assert!(
        !omitted.is_empty(),
        "The fixture must exceed the subject budget"
    );
    let given = h
        .store
        .posts_given(h.row(first).session_id.unwrap())
        .unwrap();
    for (id, _) in &omitted {
        assert!(!given.contains(id), "P-{id} was omitted but acknowledged");
    }
    answer_and_end(&h, root, "I have read the delivered replies.");
    say(&h, "surveyor", Some(root), "Please continue.");
    h.tick();
    let (_, messages) = resumed(&h);
    for (id, body) in omitted {
        assert!(
            messages
                .iter()
                .any(|message| message.contains(&format!("post P-{id} by owner"))
                    && message.ends_with(body)),
            "P-{id} did not return"
        );
    }
}

#[test]
fn omitted_owner_replies_return_on_a_failed_restart() {
    let h = harness("");
    h.jobs.resumable();
    h.jobs.use_tokens(Some(100));
    h.jobs
        .script(JobKind::Activation, JobState::Failed, JobOutput::None);
    h.jobs.hold(true);
    let root = say(&h, "surveyor", None, "A long discussion");
    let replies: Vec<_> = (0..12)
        .map(|n| {
            let body = format!("OWNER-REPLY-{n:02}\n\n{}", "x".repeat(3000));
            (say(&h, "owner", Some(root), &body), body)
        })
        .collect();
    h.tick();
    let (text, messages) = started(&h);
    let omitted: Vec<_> = replies
        .iter()
        .filter(|(_, body)| {
            let marker = body.lines().next().unwrap();
            !text.contains(marker) && !messages.iter().any(|message| message.contains(marker))
        })
        .collect();
    assert!(!omitted.is_empty());
    fail_and_restart(&h, None);
    let (_, messages) = resumed(&h);
    for (id, body) in omitted {
        assert!(
            messages.iter().any(|message| message.ends_with(body)),
            "P-{id} was lost"
        );
    }
}

/// One post past the limit still comes whole, as the newest.
#[test]
fn the_newest_owner_post_is_whole_past_the_limit() {
    let h = harness("");
    let body = format!("Long.\n\n{}END", "word ".repeat(3000));
    say(&h, "owner", None, &body);
    h.tick();
    let (_, messages) = started(&h);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].ends_with(&body));
}
