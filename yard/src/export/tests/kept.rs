//! Kept-save handoffs must not leave a partially exported repo or close a
//! ticket before its workflow work can be handed back.

use super::*;
use crate::ports::git::WorkflowFile;

fn kept(w: &World, issue: i64, sha: &str) {
    w.store
        .append_event(
            w.id(issue),
            WIP_SAVED,
            &json!({"commit": sha, "kept": true, "after_job": 1}),
        )
        .unwrap();
    w.git.set_saved_workflows(
        CommitSha(sha.into()),
        vec![WorkflowFile {
            path: ".github/workflows/check.yml".into(),
            head: Some("name: changed\n".into()),
            remote: None,
            base: None,
        }],
    );
}

#[test]
fn return_refuses_before_writing_then_succeeds_after_the_exact_sha_is_pushed() {
    let w = world();
    let id = w.id(1);
    let branch = format!("yard/{id}");
    kept(&w, 1, "c11");
    let before_comments = w.comments(1);
    let before_labels = w.code_host.labels(IssueNumber(1));
    let error = return_ticket(
        &w.store,
        &w.config,
        &w.git,
        &w.code_host,
        id,
        "hand back",
        "surveyor",
    )
    .unwrap_err()
    .to_string();
    for expected in [
        id.to_string(),
        "c11".into(),
        branch.clone(),
        ".github/workflows/check.yml".into(),
        "holder of the workflows grant, else the owner".into(),
        "read the diff".into(),
        "unforced".into(),
        "run this command again".into(),
    ] {
        assert!(error.contains(&expected), "{error}");
    }
    assert_eq!(w.git.remote_branch(&branch), None);
    assert_eq!(w.comments(1), before_comments);
    assert_eq!(w.code_host.labels(IssueNumber(1)), before_labels);
    assert_eq!(w.store.ticket(id).unwrap().state, TicketState::Open);

    // Stand in for the grant holder's exact, unforced push.
    w.git
        .push_saved(REPO, id, &CommitSha("c11".into()), &branch)
        .unwrap();
    let report = return_ticket(
        &w.store,
        &w.config,
        &w.git,
        &w.code_host,
        id,
        "hand back",
        "surveyor",
    )
    .unwrap();
    assert!(!report.written[0].pushed);
    assert_eq!(w.store.ticket(id).unwrap().state, TicketState::Closed);
}

#[test]
fn export_lists_all_workflow_refusals_without_writing_any_ticket_then_succeeds() {
    let w = world();
    kept(&w, 3, "c31");
    kept(&w, 4, "c41");
    // A normal saved ticket must not be pushed ahead of the refused ones.
    w.save(1, "c11");
    let comments: Vec<_> = (1..=4).map(|n| w.comments(n)).collect();
    let labels: Vec<_> = (1..=4)
        .map(|n| w.code_host.labels(IssueNumber(n)))
        .collect();
    let error = w.export().unwrap_err().to_string();
    for expected in [
        w.id(3).to_string(),
        w.id(4).to_string(),
        "c31".into(),
        "c41".into(),
        "fix/four".into(),
        ".github/workflows/check.yml".into(),
    ] {
        assert!(error.contains(&expected), "{error}");
    }
    for n in 1..=4 {
        let ticket = w.store.ticket(w.id(n)).unwrap();
        let branch = ticket
            .branch
            .unwrap_or_else(|| format!("yard/{}", ticket.id));
        assert_eq!(w.git.remote_branch(&branch), None);
        assert_eq!(w.comments(n), comments[(n - 1) as usize]);
        assert_eq!(w.code_host.labels(IssueNumber(n)), labels[(n - 1) as usize]);
        assert_eq!(ticket.state, TicketState::Open);
    }
    for (n, sha) in [(1, "c11"), (3, "c31"), (4, "c41")] {
        let ticket = w.store.ticket(w.id(n)).unwrap();
        let branch = ticket
            .branch
            .unwrap_or_else(|| format!("yard/{}", ticket.id));
        w.git
            .push_saved(REPO, ticket.id, &CommitSha(sha.into()), &branch)
            .unwrap();
    }
    let report = w.export().unwrap();
    assert_eq!(report.written.len(), 4);
    assert!(report.written.iter().all(|written| !written.pushed));
}
