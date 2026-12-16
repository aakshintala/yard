//! A thread read's `refs[]` (console-api.md, `GET /api/topics/{id}`): the
//! tickets a thread names and those filed from it, on a real store.

use super::passkey::enrolled_with;
use super::threads::{reply, thread};
use super::tickets::json_of;
use super::*;

/// A ticket titled `title` filed by a flywheel activation the thread `topic`
/// started, as a role's token files one (roles.md section 4).
fn filed_from(world: &World, topic: i64, title: &str) -> TicketId {
    let mut routing = crate::store::ParkRouting::default();
    let on = crate::store::Activating {
        wake_on: Vec::new(),
        max_parallel: 4,
        max_minutes: 60,
        max_tokens_per_day: None,
        improve_every_hours: 0,
        always_max_bytes: 8000,
    };
    routing.activating.insert("flywheel".to_string(), on);
    let store = Store::open(&world.config.database, world.clock.clone())
        .unwrap()
        .with_routing(routing);
    let subject = crate::store::Subject::parse(&format!("topic:{topic}")).unwrap();
    let id = store
        .start_activation("flywheel", subject, "owner")
        .unwrap()
        .id;
    let new = NewTicket {
        github_issue: None,
        repo: "example/yard".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    store
        .with_activation(id, "flywheel")
        .new_ticket(&new)
        .unwrap()
        .id
}

#[test]
fn a_thread_read_marks_only_the_ticket_it_filed_made_here() {
    let (world, _phone) = enrolled_with("threads-refs-made", false);
    let named = super::tickets::ticket(&world, "example/yard", "Named one", "", Some(31));
    let topic = thread(&world, "Filing one.");
    let made = filed_from(&world, topic, "Made one");
    let elsewhere = thread(&world, "Another thread.");
    filed_from(&world, elsewhere, "Made elsewhere");
    let text = format!("Like https://github.com/example/yard/issues/31 and t-{named}, t-999.");
    reply(&world, "owner", topic, &text);
    let read = json_of(&world, &format!("/api/topics/{topic}"));
    let row = |id: TicketId, title: &str, made_here: bool, shown: String| {
        json!({"id": id.to_string(), "title": title, "state": "ready", "made_here": made_here,
               "waits_on_owner": false, "ref": shown})
    };
    assert_eq!(
        read["refs"],
        json!([
            row(named, "Named one", false, "#31".to_string()),
            row(made, "Made one", true, made.to_string()),
        ]),
    );
}
