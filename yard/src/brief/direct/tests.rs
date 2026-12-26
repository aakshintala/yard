use super::super::Subject;
use super::*;
use crate::config::Role;
use crate::store::testing::store;
use crate::store::{NewPost, NewWork, OWNER, PostKind};

const ROLE: &str = "flywheel";

fn say(store: &Store, sender: &str, reply_to: Option<i64>, body: &str) -> i64 {
    let to = match sender {
        OWNER => ROLE,
        _ => OWNER,
    };
    store
        .new_post(&NewPost {
            sender: sender.to_string(),
            addressee: reply_to.is_none().then(|| to.to_string()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: body.to_string(),
        })
        .unwrap()
        .id
}

/// The whole brief a new session on the thread of `root` gets.
fn brief(store: &Store, subject_max_bytes: usize, root: i64) -> super::super::Brief {
    let role = Role {
        subject_max_bytes,
        ..Role::default()
    };
    super::super::build(
        store,
        ROLE,
        &role,
        Subject::parse(&format!("post:{root}")).unwrap(),
        "preamble",
        "## Kept for the owner\n",
        "# Flywheel\n",
        &super::super::Triage::default(),
    )
    .unwrap()
}

fn subject(brief: &super::super::Brief) -> &str {
    let part = brief.parts.iter().find(|part| part.name == "Subject");
    let part = part.unwrap();
    assert!(part.text.len() <= part.budget, "{}", part.text);
    &part.text
}

fn at(text: &str, wanted: &str) -> usize {
    text.find(wanted)
        .unwrap_or_else(|| panic!("no {wanted:?} in:\n{text}"))
}

#[test]
fn a_new_thread_shows_the_owners_five_newest_messages_oldest_first_and_counts_the_rest() {
    let (store, _) = store();
    // Too long to fit in what the pairs leave, so only counted.
    let long = "word ".repeat(1_700);
    let first = say(&store, OWNER, None, &long);
    let mut tops = Vec::new();
    for n in 1..=5 {
        let top = say(&store, OWNER, None, &format!("message {n}."));
        if n != 3 {
            say(&store, ROLE, Some(top), &format!("older reply {n}."));
            say(&store, ROLE, Some(top), &format!("newest reply {n}."));
        }
        tops.push(top);
    }
    let note = say(&store, OWNER, None, "the new one");
    let built = brief(&store, Role::default().subject_max_bytes, note);
    let text = subject(&built);
    assert!(!text.contains(&format!("P-{first} from")), "{text}");
    let mut last = 0;
    for (n, top) in (1..).zip(&tops) {
        let here = at(text, &format!("P-{top} from owner, "));
        assert!(here > last, "{text}");
        last = here;
        match n {
            3 => at(text, &format!("No reply from you to P-{top} yet.")),
            _ => at(text, &format!("newest reply {n}.")),
        };
    }
    // The other posts that fit, whole, then what was left out; the thread's
    // own post comes after the block.
    assert!(at(text, "older reply 5.") > 0);
    let left = at(text, "1 other posts left out; `yard read --for flywheel");
    assert!(
        last < left && left < at(text, &format!("### P-{note} ")),
        "{text}"
    );
}

#[test]
fn with_fewer_than_five_messages_all_are_shown_and_nothing_is_marked_shown_or_read() {
    let (store, _) = store();
    let top = say(&store, OWNER, None, "only one");
    let own = say(&store, ROLE, None, "my own message");
    let answer = say(&store, OWNER, Some(own), "an answer");
    let note = say(&store, OWNER, None, "the new one");
    let states = || [top, own, note].map(|root| store.read_of(root).unwrap());
    let before = states();
    let built = brief(&store, Role::default().subject_max_bytes, note);
    let text = subject(&built);
    at(text, "only one");
    at(text, "my own message");
    at(text, &format!("P-{answer} from owner in thread P-{own}, "));
    assert!(!text.contains("left out"), "{text}");
    assert_eq!(states(), before);
    let shown = super::super::shown_posts(&built.text());
    assert!(shown.contains(&note), "{shown:?}");
    assert!(![top, own, answer].iter().any(|id| shown.contains(id)));
}

#[test]
fn five_pairs_over_the_cuts_fit_at_the_default_and_a_lower_budget_drops_the_oldest() {
    let (store, _) = store();
    let long = "é".repeat(2_000);
    let mut tops = Vec::new();
    for _ in 0..5 {
        let top = say(&store, OWNER, None, &long);
        tops.push((top, say(&store, ROLE, Some(top), &long)));
    }
    let note = say(&store, OWNER, None, "the new one");
    let default = Role::default().subject_max_bytes;
    let built = brief(&store, default, note);
    let text = subject(&built);
    for (top, reply) in &tops {
        at(text, &format!("[`yard read --id {top}`]"));
        at(text, &format!("[`yard read --id {reply}`]"));
    }
    assert!(!text.contains("left out"), "{text}");
    let whole = block(&store, ROLE, note, default).unwrap();
    assert!(whole.len() <= BLOCK_MAX, "{}", whole.len());

    let built = brief(&store, 12_000, note);
    let text = subject(&built);
    let shown = |(top, _): &&(i64, i64)| text.contains(&format!("P-{top} from owner"));
    let kept: Vec<_> = tops.iter().filter(shown).collect();
    assert_eq!(kept, [&tops[3], &tops[4]], "{text}");
    at(text, "6 other posts left out;");
    at(text, &format!("### P-{note} "));
    assert!(block(&store, ROLE, note, 12_000).unwrap().len() <= 4_000);
    // The least a role may set holds no block, and still builds.
    let built = brief(&store, crate::config::MIN_PART_BYTES, note);
    assert!(!subject(&built).contains("Recent posts"));
}

#[test]
fn room_left_after_dropped_pairs_goes_to_another_recent_post() {
    let (store, _) = store();
    let other = say(&store, ROLE, None, "a short one of mine.");
    let long = "é".repeat(2_000);
    for _ in 0..5 {
        let top = say(&store, OWNER, None, &long);
        say(&store, ROLE, Some(top), &long);
    }
    let note = say(&store, OWNER, None, "the new one");
    let text = block(&store, ROLE, note, 12_000).unwrap();
    at(&text, &format!("P-{other} from flywheel, "));
    // The three pairs that do not fit are counted, two posts each.
    at(&text, "6 other posts left out;");
    assert!(text.len() <= 4_000);
}

#[test]
fn a_thread_in_a_channel_is_not_in_the_block_and_gets_none() {
    let (store, _) = store();
    store
        .open_work(&NewWork {
            slug: "design".to_string(),
            name: "The design".to_string(),
            scope: "Designs".to_string(),
            keeper: None,
            by: OWNER.to_string(),
        })
        .unwrap();
    let placed = say(&store, OWNER, None, "moved to a channel");
    store.place_topic(placed, Some("design"), OWNER).unwrap();
    say(&store, OWNER, None, "still in Direct");
    let note = say(&store, OWNER, None, "the new one");
    let default = Role::default().subject_max_bytes;
    let text = block(&store, ROLE, note, default).unwrap();
    at(&text, "still in Direct");
    assert!(!text.contains("moved to a channel"), "{text}");
    assert_eq!(block(&store, ROLE, placed, default).unwrap(), "");
}
