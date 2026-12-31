//! In-memory API proof: a chosen machine is not a running session.
use crate::store::{Activating, NewPost, ParkRouting, PostKind, RoleMapping, Started, Subject};
use crate::values::authority::Actor;

#[test]
fn api_role_thread_and_history_keep_intended_and_actual_routes_separate() {
    let (mut store, _) = crate::store::testing::store();
    let mut routing = ParkRouting {
        role_host: "lane-host".into(),
        roles: vec!["flywheel".into()],
        role_hosts: [("flywheel".into(), "lane-host".into())].into(),
        ..Default::default()
    };
    routing.activating.insert(
        "flywheel".into(),
        Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    store.set_routing(routing).unwrap();
    let root = store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: Some("owner".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "A thread".into(),
        })
        .unwrap();
    let subject = Subject::parse(&format!("topic:{}", root.id)).unwrap();
    store
        .set_role_subject_host(&Actor::Owner, "flywheel", subject, "lane-host")
        .unwrap();
    let row = store
        .start_activation("flywheel", subject, "owner")
        .unwrap();
    let roles = ["flywheel"];
    let list = super::super::roles::list(&store, &roles).unwrap();
    let active = &list["roles"][0]["machines"]["active"][0]["machines"];
    assert_eq!(active["selected_host"], "lane-host");
    assert!(active["actual_host"].is_null());
    assert_eq!(active["delivery_state"], "pending");
    let thread = super::super::topics::one(&store, &roles, root.id)
        .unwrap()
        .unwrap();
    assert_eq!(thread["role_machines"][0]["saved_override"], "lane-host");
    assert!(thread["role_machines"][0]["sessions"][0]["machines"]["actual_host"].is_null());
    let found = super::super::topics::search::answer(&store, &roles, "q=thread")
        .unwrap()
        .unwrap();
    assert_eq!(
        found["results"][0]["role_machines"],
        thread["role_machines"]
    );
    store
        .bind_role_route(
            &row,
            &RoleMapping {
                account: None,
                runner: None,
                remote: None,
                granted: true,
            },
            "lane-host",
        )
        .unwrap();
    store
        .mark_running(
            row.id,
            &Started {
                key: row.job_key(),
                ..Default::default()
            },
        )
        .unwrap();
    let sheet = super::super::roles::one(&store, &roles, &roles, "flywheel")
        .unwrap()
        .unwrap();
    let actual = &sheet["machines"]["active"][0]["machines"];
    assert_eq!(actual["actual_host"], "lane-host");
    assert_eq!(actual["actual_generation"], 1);
    assert_eq!(actual["account_label"], "legacy shared account");
    let history = super::super::roles::activations(&store, &roles, "flywheel", 1)
        .unwrap()
        .unwrap();
    assert_eq!(history["rows"][0]["machines"]["actual_host"], "lane-host");
}
