//! Named saved work is prepared before a build sees its brief.
use super::*;

#[test]
fn build_is_told_when_named_saved_work_is_gone() {
    let world = World::new();
    let body = "Use refs/yard/closed/t-2084.";
    let ticket = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Use saved work".to_string(),
            body: body.to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    world
        .git
        .set_named_saved_missing(vec!["refs/yard/closed/t-2084".to_string()]);
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.git.named_saved_bodies(), [body]);
    let jobs = jobs_of(&world, JobKind::Build);
    let brief = &jobs[0].brief;
    assert!(
        brief.contains("These named refs are gone: refs/yard/closed/t-2084"),
        "{brief}"
    );
}
