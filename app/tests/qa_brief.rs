//! Who the daily app QA run's posts address (`app/qa/brief.md`, "Filing, activation only"): a
//! finding's screenshot goes to its ticket's lane, and only the run's report goes to the owner,
//! whose Inbox and notifications every post to them reaches (t-1490).

const BRIEF: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/qa/brief.md"));

#[test]
fn only_the_run_report_is_posted_to_the_owner() {
    // A command continued over lines with `\` is one command.
    let brief = BRIEF.replace("\\\n", " ");
    let posts = |to: &str| -> Vec<&str> {
        brief
            .lines()
            .filter(|l| l.contains("yard post ") && l.contains(to))
            .collect()
    };

    let owner = posts("--to owner");
    assert_eq!(owner.len(), 1, "posts to the owner: {owner:#?}");
    assert!(owner[0].contains("report.md"), "{}", owner[0]);

    let lane = posts("--to lane");
    assert_eq!(lane.len(), 1, "posts to the lane: {lane:#?}");
    for part in ["--ticket <new ticket id>", "--file \"$TMPDIR/<name>.png\""] {
        assert!(lane[0].contains(part), "no {part}: {}", lane[0]);
    }
}
