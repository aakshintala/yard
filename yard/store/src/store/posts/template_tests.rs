//! The one template every post `yardd` writes keeps (console-api.md, "One
//! template for every post `yardd` writes").

use super::*;
use crate::store::testing::store;

/// The headline and lines of `text` keep the budget.
fn within(text: &str) {
    let first = text.lines().next().unwrap_or_default();
    assert!(first.chars().count() <= TEMPLATE_HEADLINE_CHARS, "{first}");
    let lines: Vec<&str> = text
        .lines()
        .skip(1)
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert!(lines.len() <= TEMPLATE_LINES, "{text}");
    for line in lines {
        assert!(line.chars().count() <= TEMPLATE_LINE_CHARS, "{line}");
    }
    assert!(text.len() <= TEMPLATE_TEXT_BYTES, "{} bytes", text.len());
}

#[test]
fn a_template_headline_is_cut_to_69_characters_and_an_ellipsis() {
    assert_eq!(fit_template("t-5: CI\nqueued"), "t-5: CI queued");
    let at_limit = "y".repeat(TEMPLATE_HEADLINE_CHARS);
    assert_eq!(fit_template(&at_limit), at_limit);
    let cut = fit_template(&"é".repeat(200));
    assert_eq!(cut.chars().count(), TEMPLATE_HEADLINE_CHARS);
    assert!(cut.ends_with("é…"), "{cut}");
}

#[test]
fn a_text_within_the_budget_is_shown_as_it_is() {
    let text = "t-5: stopped in ci\n\nWhy it stopped.\n\nNext: fix it.\n- one";
    assert_eq!(fit_text(text), (text.to_string(), String::new()));
}

#[test]
fn lines_past_the_third_go_to_the_detail() {
    let text = "Head\n\nOne\n\nTwo\n\nThree\n\nFour\n- five";
    let (shown, over) = fit_text(text);
    assert_eq!(shown, "Head\n\nOne\n\nTwo\n\nThree");
    assert_eq!(over, "Four\n- five");
}

#[test]
fn a_long_headline_or_line_is_shown_cut_and_kept_whole_in_the_detail() {
    let head = "h".repeat(90);
    let line = "w ".repeat(80);
    let text = format!("{head}\n\n{}\n\nAfter", line.trim());
    let (shown, over) = fit_text(&text);
    within(&shown);
    let mut lines = shown.lines();
    assert_eq!(
        lines.next().unwrap().chars().count(),
        TEMPLATE_HEADLINE_CHARS
    );
    assert!(shown.ends_with("…\n\nAfter"), "{shown}");
    assert_eq!(over, format!("{head}\n\n{}", line.trim()));
}

#[test]
fn the_byte_budget_stops_what_is_shown() {
    let line = "x".repeat(TEMPLATE_LINE_CHARS);
    let text = format!("Head\n\n{line}\n\n{line}\n\n{line}");
    let (shown, over) = fit_text(&text);
    within(&shown);
    assert!(!over.is_empty(), "the third line does not fit whole");
    assert!(over.contains(&line));
}

#[test]
fn a_fence_ends_what_is_shown() {
    let text = "Head\n\nSeen:\n```\nerror\n```";
    let (shown, over) = fit_text(text);
    assert_eq!(shown, "Head\n\nSeen:");
    assert_eq!(over, "```\nerror\n```");
}

#[test]
fn fitting_twice_changes_nothing() {
    let text = format!("{}\n\n{}\n\nB\n\nC\n\nD", "h".repeat(90), "a".repeat(150));
    let (shown, _) = fit_text(&text);
    assert_eq!(fit_text(&shown), (shown.clone(), String::new()));
}

fn yardd(kind: PostKind, body: &str, detail: Option<&str>) -> Post {
    Post {
        id: 0,
        at: Timestamp(0),
        sender: crate::store::commitments::YARDD.to_string(),
        addressee: "owner".to_string(),
        kind,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
        topic: None,
        tags: Vec::new(),
        fyi: Vec::new(),
        decision: None,
        detail: detail.map(str::to_string),
        card: None,
        card_text: None,
        card_answer: None,
        turn: false,
        revision: 1,
        edited: false,
    }
}

#[test]
fn every_alert_park_and_due_yardd_writes_is_held_to_the_template() {
    let (store, _clock) = store();
    let long = format!("{}\n\nOne\n\nTwo\n\nThree\n\nFour", "h".repeat(90));
    for kind in [PostKind::Alert, PostKind::Park, PostKind::Due] {
        let made = store
            .insert_unrooted(yardd(kind, &long, Some("yard unpark t-5")))
            .unwrap();
        within(&made.body);
        assert_eq!(
            made.detail.as_deref(),
            Some(format!("{}\n\nFour\n\nyard unpark t-5", "h".repeat(90)).as_str()),
            "{kind:?}: nothing is lost"
        );
    }
    // A role's post, and yardd's own notes, keep their text.
    let note = store
        .insert_unrooted(yardd(PostKind::Post, &long, None))
        .unwrap();
    assert_eq!(note.body, long);
}

#[test]
fn a_70_character_headline_over_140_bytes_is_read_whole() {
    let (store, _clock) = store();
    // 70 characters of 3 bytes each: 210 bytes, within the template.
    let head = "語".repeat(70);
    let made = store
        .insert_unrooted(yardd(PostKind::Alert, &head, None))
        .unwrap();
    assert_eq!(made.headline(), head);
    assert_eq!(store.post(made.id).unwrap().headline(), head);
    // A role's post keeps the 140 bytes.
    let note = yardd(PostKind::Post, &head, None);
    assert!(note.headline().len() <= HEADLINE_MAX);
}

#[test]
fn a_long_spill_leaves_the_cards_own_detail_its_room() {
    use crate::store::cards::{Card, POST_MAX_BYTES};
    let card = Card {
        first: "t-5 stopped".to_string(),
        means: "x".repeat(3 * POST_MAX_BYTES),
        detail: Some("yard unpark t-5 --ruling <text>".to_string()),
        ..Card::default()
    };
    let detail = card.stored_detail();
    assert!(
        detail.contains("yard unpark t-5 --ruling <text>"),
        "{}",
        detail.len()
    );
    assert!(card.body().len() + detail.len() <= POST_MAX_BYTES);
}
