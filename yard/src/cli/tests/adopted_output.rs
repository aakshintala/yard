//! t-639: what `yard adopt` prints. `--rewritten` on a head that descends
//! from the last pushed commit adds one line saying no rewrite was needed.

use super::*;

/// The rows `yard adopt` appends, its `head.adopted` with `rewritten`.
fn rows(rewritten: bool) -> Vec<EventRow> {
    let row = |seq, name: &str, payload| EventRow {
        seq,
        ticket: TicketId(7),
        name: name.to_string(),
        payload,
        at: Timestamp(0),
    };
    vec![
        row(
            1,
            "head.adopted",
            json!({"from": "c1", "commit": "c2", "by": "flywheel", "note": "n",
                   "rewritten": rewritten, "abandoned": if rewritten { json!("c1") } else { Value::Null }}),
        ),
        row(2, "unparked", json!({"by": "flywheel"})),
    ]
}

const NO_REWRITE: &str =
    "the head c2 descends from the last pushed commit c1: no rewrite was needed";

#[test]
fn rewritten_on_a_head_that_descends_says_no_rewrite_was_needed() {
    let output = adopted(&rows(false), true).unwrap();
    let lines: Vec<&str> = output.text.lines().collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[2], NO_REWRITE);
}

#[test]
fn a_rewrite_or_no_flag_prints_only_the_rows() {
    for (rewritten, flag) in [(true, true), (false, false)] {
        let output = adopted(&rows(rewritten), flag).unwrap();
        assert_eq!(output.text.lines().count(), 2);
        assert!(!output.text.contains(NO_REWRITE));
    }
}
