//! What is known of a machine when asking whether it can take a role session
//! (role-machines.md, section 8).

use super::super::hosts::role_host_now;
use super::host_label::{connect_far, far_config};
use super::*;
use crate::activations::host_fit::HostNow;
use crate::gauges::{Gauges, Memory};
use crate::ports::clock::fake::FakeClock;

/// A machine out of memory, silent or gone must not look ready, and the
/// service host, whose roles need no worker, must not look gone.
#[test]
fn a_machines_connection_and_memory_are_read_as_they_are_now() {
    let (mut config, dir) = far_config("role-host-now");
    let service = config.service.host.clone();
    config.hosts.get_mut(&service).unwrap().worker_token = Some(dir.join("worker.token"));
    let shared = Shared::new(1);
    let store = Store::in_memory(Arc::new(FakeClock::new(Timestamp(1_000)))).unwrap();
    let ready = HostNow {
        connected: true,
        unread: false,
        memory: None,
        down_since: None,
    };
    assert_eq!(role_host_now(&store, &config, &shared, &service), ready);
    assert!(!role_host_now(&store, &config, &shared, "far-host").connected);

    let _peer = connect_far(&shared);
    assert_eq!(role_host_now(&store, &config, &shared, "far-host"), ready);

    let slots = shared.slots("far-host");
    slots.set_gauges(Some(Gauges {
        memory: Some(Memory {
            total_mb: 1000,
            avail_mb: 50,
        }),
        min_avail_mem_pct: 10,
        cpu_pressure: Some(90),
        max_cpu_pressure: Some(50),
        ..Default::default()
    }));
    assert_eq!(
        role_host_now(&store, &config, &shared, "far-host")
            .memory
            .as_deref(),
        Some("5% of memory is available, under the 10% floor")
    );
    slots.await_gauges();
    assert!(role_host_now(&store, &config, &shared, "far-host").unread);
}

/// A thread moved off a machine that was only restarting loses its
/// conversation for nothing, so only an unplanned absence that this run of
/// `yardd` saw counts (role-machines.md section 5).
#[test]
fn a_machine_is_down_only_for_the_time_nobody_planned() {
    let (config, _dir) = far_config("role-host-down");
    let shared = Shared::new(1);
    let started = shared.workers.started();
    let clock = Arc::new(FakeClock::new(Timestamp(started)));
    let store = Store::in_memory(clock.clone()).unwrap();
    let stamp = clock.clone();
    shared.workers.set_clock(Arc::new(move || stamp.now().0));
    let down = || role_host_now(&store, &config, &shared, "far-host").down_since;
    let drop_worker = || {
        let connection = shared.workers.get("far-host").unwrap();
        assert!(shared.workers.remove(&connection));
    };
    let minute = 60_000;
    let advance = |ms: i64| clock.advance(std::time::Duration::from_millis(ms as u64));

    // Not seen since `yardd` started: how long it was gone before is unknown.
    advance(minute);
    assert_eq!(down(), Some(started));

    let _first = connect_far(&shared);
    assert_eq!(down(), None);
    advance(minute);
    drop_worker();
    let dropped = clock.now().0;
    advance(minute);
    assert_eq!(down(), Some(dropped));

    // A restart it was asked for has ten minutes to end.
    let _second = connect_far(&shared);
    assert_eq!(down(), None);
    let asked = clock.now().0;
    assert!(shared.workers.restart("far-host"));
    drop_worker();
    assert_eq!(down(), Some(asked + 10 * minute));

    // The next drop is not that restart.
    let _third = connect_far(&shared);
    drop_worker();
    assert_eq!(down(), Some(asked));

    let deploy = store
        .begin_deploy_without("abc", &["box".into()], &[], None)
        .unwrap()
        .unwrap();
    advance(30 * minute);
    assert_eq!(down(), Some(clock.now().0));
    assert!(store.end_deploy(deploy.id, "done").unwrap());
    let ended = clock.now().0;
    advance(minute);
    assert_eq!(down(), Some(ended));
}
