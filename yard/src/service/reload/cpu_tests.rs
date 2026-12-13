//! `max_cpu_pressure` and `build_threads` on `yard config reload` for a
//! host that runs in `yardd` (repos.md, Amendment 2026-12-12): the next
//! reading carries the ceiling now in force, and the next check is ordered
//! with the threads now in force; a key taken out of the file clears.

use std::path::PathBuf;
use std::sync::Arc;

use super::tests::{RedMain, live, spec, write};
use crate::gauges::Limit;
use crate::service::Shared;
use crate::testing::TempDir;

fn edit(keys: &'static str) -> impl Fn(String) -> String {
    move |text| {
        text.replace("required_checks = [\"ci\"]\n", "")
            .replace("main_checks = [\"ci\"]\n", "")
            .replacen(
                "[hosts.lane-host]\n",
                &format!("[hosts.lane-host]\n{keys}"),
                1,
            )
    }
}

#[test]
fn a_reload_sets_and_clears_the_cpu_ceiling_and_build_threads_of_an_in_process_host() {
    use crate::ports::job_runner::JobKind;

    let dir = TempDir::new("reload", "cpu-keys");
    let path = write(&dir, edit(""));
    let live = live(&path);
    let host = live.get().service.host.clone();
    assert_eq!(host, "lane-host");
    let (store, clock) = crate::store::testing::store();
    let id = crate::store::testing::ticket(&store, "t", &[]).id;
    let shared = Arc::new(Shared::new(1));
    shared.read_local_gauges();
    let mut dispatcher =
        crate::dispatcher::Dispatcher::new(&live, clock, Arc::new(RedMain), shared.clone())
            .unwrap();
    shared.lock().paused = true;
    let lanes = super::super::LiveLanes {
        config: live.clone(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(super::super::Workers::default()),
        tokens: Default::default(),
        lane_tokens: Default::default(),
    };
    // The next check's threads, from the config in force when it is ordered,
    // and whether the host, read at 80, is past its CPU limit on the
    // ceiling the next tick's reading carries.
    let threads = || {
        let jobs = lanes
            .pass_ports(&live.get(), "example/widgets", &host)
            .unwrap()
            .jobs;
        jobs.prepare(&spec(JobKind::Check, id))
            .unwrap()
            .check
            .unwrap()
            .build_threads
    };
    let past_at_80 = |dispatcher: &mut crate::dispatcher::Dispatcher| {
        dispatcher.tick().unwrap();
        let slots = shared.slots(&host);
        let mut reading = slots.gauges().unwrap();
        reading.cpu_pressure = Some(80);
        slots.set_gauges(Some(reading));
        slots
            .past_a_limit()
            .is_some_and(|(limit, _)| limit == Limit::Cpu)
    };
    assert_eq!(threads(), None);
    assert!(!past_at_80(&mut dispatcher), "no ceiling set");

    write(&dir, edit("max_cpu_pressure = 40\nbuild_threads = 6\n"));
    super::super::reload::reload(&live, &store, &shared, "admin").unwrap();
    assert_eq!(threads(), Some(6));
    assert!(past_at_80(&mut dispatcher), "a ceiling of 40, read at 80");

    write(&dir, edit("max_cpu_pressure = 90\nbuild_threads = 3\n"));
    super::super::reload::reload(&live, &store, &shared, "admin").unwrap();
    assert_eq!(threads(), Some(3));
    assert!(!past_at_80(&mut dispatcher), "a ceiling of 90, read at 80");

    write(&dir, edit(""));
    super::super::reload::reload(&live, &store, &shared, "admin").unwrap();
    assert_eq!(threads(), None);
    assert!(!past_at_80(&mut dispatcher), "the ceiling is cleared");
}
