//! Capacity wait attribution as seen by the app, status and wait reports.

use super::*;

#[test]
fn ready_capacity_waits_are_global_unless_restricted_to_one_host() {
    let mut rig = rig_with("waits-any-lane", 0, |config| {
        let second = config.hosts[&config.service.host].clone();
        config.hosts.insert("other".into(), second);
    });
    let unrestricted = ticket(&rig.store, "anywhere", &[]).id;
    let marked = ticket(&rig.store, "marked", &[]).id;
    let host = rig.config.service.host.clone();
    rig.store
        .set_host_mark(marked, Some(&host), "surveyor")
        .unwrap();
    rig.tick();
    let open = rig.store.open_wait(unrestricted).unwrap().unwrap();
    assert_eq!(open.reason, "lane_cap");
    assert_eq!(open.cause.as_deref(), Some("unplaced"));
    assert_eq!(open.host, None, "yard waits must not charge a chosen host");
    assert_eq!(
        rig.store
            .open_wait(marked)
            .unwrap()
            .unwrap()
            .host
            .as_deref(),
        Some(host.as_str())
    );
    let console = crate::service::console::Console {
        config: rig.config.clone().into(),
        clock: rig.clock.clone(),
        shared: rig.shared.clone(),
        lanes: rig.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    let system = console.system().unwrap();
    assert_eq!(system["ready_any_lane"], 1);
    let clock: Arc<dyn Clock> = rig.clock.clone();
    let (status, text) = crate::service::server::status(&rig.config, &clock, &rig.shared).unwrap();
    for name in [host.as_str(), "other"] {
        let find = |value: &serde_json::Value| {
            value["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .find(|h| h["name"] == name)
                .unwrap()
                .clone()
        };
        let app = find(&system);
        let cli = find(&status);
        assert_eq!(app["waiting"]["lanes"], if name == host { 1 } else { 0 });
        assert_eq!(cli["lanes"]["waiting"], 0);
        assert_eq!(app["waiting"]["lanes"], cli["lane_cap_waiting"]);
        let count = if name == host { 1 } else { 0 };
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("host {name}:")))
            .unwrap();
        assert!(
            line.contains(&format!("; waiting for a lane {count}")),
            "{line}"
        );
    }
    // The report behind yard waits keeps the unrestricted minute unassigned.
    rig.advance(60);
    let report = rig.store.held_report(START).unwrap();
    let global = report
        .held
        .iter()
        .find(|r| r.reason == "lane_cap" && r.host.is_none())
        .unwrap();
    assert_eq!((global.tickets, global.total_secs), (1, 60));
    // A single eligible host is a restriction even without an explicit mark.
    rig.config.hosts.remove("other");
    rig.dispatcher
        .live
        .replace(rig.config.clone(), toml::Table::new());
    rig.tick();
    assert_eq!(
        rig.store
            .open_wait(unrestricted)
            .unwrap()
            .unwrap()
            .host
            .as_deref(),
        Some(host.as_str())
    );
}

#[test]
fn unplaced_job_cap_and_outranked_waits_do_not_name_an_arbitrary_host() {
    for ahead in [None, Some((TicketId(99), "share"))] {
        let mut rig = rig_with("waits-any-job", 1, |config| {
            let second = config.hosts[&config.service.host].clone();
            config.hosts.insert("other".into(), second);
        });
        let id = ticket(&rig.store, "anywhere", &[]).id;
        rig.script(
            id,
            vec![Outcome::Wait {
                step: Step::Build,
                on: Wait::Held(
                    Duration::from_secs(1),
                    HeldBy::JobCap {
                        ahead,
                        placed: false,
                        host: rig.config.service.host.clone(),
                    },
                ),
            }],
        );
        rig.tick();
        let open = rig.store.open_wait(id).unwrap().unwrap();
        assert_eq!(
            open.reason,
            if ahead.is_some() {
                "outranked"
            } else {
                "job_cap"
            }
        );
        assert_eq!(open.host, None);
    }
}

#[test]
fn an_unplaced_ticket_outranked_for_a_lane_does_not_name_the_chosen_host() {
    let mut rig = rig_with("waits-any-outranked", 1, |config| {
        let second = config.hosts[&config.service.host].clone();
        config.hosts.insert("other".into(), second);
    });
    for title in ["first", "second"] {
        let id = ticket(&rig.store, title, &[]).id;
        rig.script(id, vec![job_cap(); 100]);
    }
    let id = ticket(&rig.store, "anywhere", &[]).id;
    rig.tick();
    let open = rig.store.open_wait(id).unwrap().unwrap();
    assert_eq!(open.reason, "outranked");
    assert_eq!(open.host, None);
}
