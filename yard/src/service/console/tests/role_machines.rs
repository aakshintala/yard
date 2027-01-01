//! In-memory API proof: a chosen machine is not a running session.
use super::tickets::json_of;
use super::*;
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

/// Every read names a role's whole list, first choice first, and no default;
/// a role without a list keeps its one default, and no line in `yard status`.
#[test]
fn a_listed_role_shows_its_list_and_another_its_default_in_every_read() {
    let world = world_config(
        "role-machine-list",
        "\n[roles]\nstandup_chair = \"flywheel\"\n\n[roles.flywheel]\n",
    );
    // Set past the load, which asks an account mapping of a second machine.
    let mut config = (*world.live.get()).clone();
    let role = config.roles.as_mut().unwrap().get_mut("flywheel").unwrap();
    role.hosts = Some(vec!["second".into(), "lane-host".into()]);
    world.live.replace(config.clone(), world.live.file());
    let listed = json!({"default_host": null, "hosts": ["second", "lane-host"],
        "placements": [], "active": []});
    let single = json!({"default_host": "lane-host", "placements": [], "active": []});

    let roles = json_of(&world, "/api/roles");
    assert_eq!(roles["roles"][0]["machines"], single);
    assert_eq!(roles["roles"][2]["machines"], listed);
    let sheet = json_of(&world, "/api/roles/flywheel");
    assert_eq!(sheet["machines"], listed);
    let system = json_of(&world, "/api/system");
    assert_eq!(
        system["role_machines"],
        json!([
            {"role": "surveyor", "default_host": "lane-host"},
            {"role": "switchyard", "default_host": "lane-host"},
            {"role": "flywheel", "default_host": null, "hosts": ["second", "lane-host"]},
        ])
    );

    let clock: Arc<dyn Clock> = world.clock.clone();
    let (_, text) = crate::service::server::status(&config, &clock, &world.shared).unwrap();
    let lines: Vec<&str> = text.lines().filter(|l| l.contains("new work")).collect();
    assert_eq!(
        lines,
        ["role flywheel: new work on the first free of second, lane-host"]
    );
}
