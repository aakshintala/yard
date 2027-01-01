//! What is known of a machine when asking whether it can take a role session
//! (role-machines.md, section 8).

use super::super::hosts::role_host_now;
use super::host_label::{connect_far, far_config};
use super::*;
use crate::activations::host_fit::HostNow;
use crate::gauges::{Gauges, Memory};

/// A machine out of memory, silent or gone must not look ready, and the
/// service host, whose roles need no worker, must not look gone.
#[test]
fn a_machines_connection_and_memory_are_read_as_they_are_now() {
    let (mut config, dir) = far_config("role-host-now");
    let service = config.service.host.clone();
    config.hosts.get_mut(&service).unwrap().worker_token = Some(dir.join("worker.token"));
    let shared = Shared::new(1);
    let ready = HostNow {
        connected: true,
        unread: false,
        memory: None,
    };
    assert_eq!(role_host_now(&config, &shared, &service), ready);
    assert!(!role_host_now(&config, &shared, "far-host").connected);

    let _peer = connect_far(&shared);
    assert_eq!(role_host_now(&config, &shared, "far-host"), ready);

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
        role_host_now(&config, &shared, "far-host")
            .memory
            .as_deref(),
        Some("5% of memory is available, under the 10% floor")
    );
    slots.await_gauges();
    assert!(role_host_now(&config, &shared, "far-host").unread);
}
