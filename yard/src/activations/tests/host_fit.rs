//! Whether a machine can take a new role session: every signal read
//! together (role-machines.md, section 8).

use super::target_check::{ended, placed, report};
use super::*;
use crate::activations::host_fit::{HostNow, refusals};
use crate::activations::tool_check::holds;

fn up() -> HostNow {
    HostNow {
        connected: true,
        unread: false,
        memory: None,
        down_since: None,
    }
}

fn sql(tool: &super::tool_check::Tool, sql: &str) {
    crate::store::testing::connection(&tool.h.store)
        .execute(sql, [])
        .unwrap();
}

/// A full, held or unreachable machine must not be picked, and whoever waits
/// on it must be told everything that is wrong with it.
#[test]
fn a_machine_is_refused_for_every_reason_it_has_and_its_tool_is_asked_about_last() {
    let (mut tool, id) = placed();
    let mut second = tool.h.config.hosts.values().next().unwrap().clone();
    second.role_sessions = Some(1);
    tool.h.config.hosts.insert("second".to_string(), second);
    let key = tool.h.row(id).job_key();
    let why = |tool: &super::tool_check::Tool, now: &HostNow| {
        let h = &tool.h;
        refusals(&h.store, &h.config, "second", now, 0, || {
            let mut versions = Default::default();
            let role = (ROLE, &*key);
            holds(&h.store, &h.config, &h.jobs, role, "model-a", &mut versions)
                .map(|hold| hold.map(|hold| hold.detail))
        })
        .unwrap()
    };
    let capped = "it runs 1 role sessions and its role_sessions cap is 1";
    let held =
        "it is held after startup failures; yard activation resume --host second clears that";

    // A session there fills the cap, and a hold and a reading add to it.
    let other = tool.queue();
    sql(
        &tool,
        &format!("UPDATE activation_placements SET host = 'second' WHERE activation = {other}"),
    );
    sql(
        &tool,
        &format!("UPDATE activations SET state = 'running', started_at = 1 WHERE id = {other}"),
    );
    sql(
        &tool,
        "INSERT OR REPLACE INTO activation_hosts (host, failures, held) VALUES ('second', 3, 1)",
    );
    let low = HostNow {
        memory: Some("low memory".to_string()),
        ..up()
    };
    assert_eq!(why(&tool, &low), ["low memory", held, capped]);
    let unread = HostNow {
        unread: true,
        ..up()
    };
    assert_eq!(
        why(&tool, &unread)[0],
        "it has sent no memory reading since it connected"
    );
    let away = HostNow {
        connected: false,
        ..up()
    };
    assert_eq!(why(&tool, &away)[0], "it is not connected");
    tool.h.store.resume_activations_on("second").unwrap();
    assert_eq!(why(&tool, &up()), [capped]);
    assert!(tool.h.jobs.target_checks().is_empty());

    // With no cap the same machine has room, and only its tool is left.
    tool.h.config.hosts.get_mut("second").unwrap().role_sessions = None;
    assert_eq!(
        why(&tool, &up()),
        ["claude 1.0 is being checked for account yard-role on second"]
    );
    tool.h
        .jobs
        .target_checks_say(ended(Some(report("1.0", "passed"))));
    assert_eq!(why(&tool, &up()), Vec::<String>::new());
}
