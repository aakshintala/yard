//! `worker.toml`'s `max_cpu_pressure` and `build_threads` (repos.md,
//! Amendment 2026-12-12): none by default, and a `SIGHUP` rereads both.

use super::*;

#[test]
fn the_cpu_ceiling_and_build_threads_load_and_a_reread_takes_new_ones() {
    let dir = temp_dir("cpu-keys");
    let config = worker_config(&dir, "unused", RIGHT);
    assert_eq!(
        (config.max_cpu_pressure, config.build_threads),
        (None, None)
    );
    let file = dir.join("worker.toml");
    let text = |extra: &str| {
        format!(
            "yardd = \"unused\"\nhost = \"lane-host\"\npath = {:?}\ntoken_file = {:?}\nyard = {:?}\n\
             state = {:?}\ncheck_tmp = {:?}\nclones = {:?}\nworktrees = {:?}\n{extra}",
            config.path,
            config.token_file,
            config.yard,
            config.state,
            config.check_tmp,
            config.clones,
            config.worktrees,
        )
    };
    fs::write(&file, text("max_cpu_pressure = 40\nbuild_threads = 6\n")).unwrap();
    let loaded = WorkerConfig::load(&file).unwrap();
    assert_eq!(
        (loaded.max_cpu_pressure, loaded.build_threads),
        (Some(40), Some(6))
    );

    // The worker requires its bare root and the directory above it private: made so here, not left to
    // the runner's umask.
    let bare = config.bare.clone().unwrap();
    fs::create_dir_all(&bare).unwrap();
    for private in [&*dir, bare.parent().unwrap(), bare.as_path()] {
        fs::set_permissions(private, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    }
    let mut worker = Worker::new(config.clone()).unwrap();
    worker.path = Some(file.clone());
    let mut order = check_order(&dir);
    order.check.as_mut().unwrap().build_threads = Some(99);
    worker.set_build_threads(&mut order);
    assert_eq!(order.check.as_ref().unwrap().build_threads, None);
    assert_eq!(worker.gauges().max_cpu_pressure, None);

    worker.reload();
    assert_eq!(worker.gauges().max_cpu_pressure, Some(40));
    worker.set_build_threads(&mut order);
    assert_eq!(order.check.as_ref().unwrap().build_threads, Some(6));

    fs::write(&file, text("")).unwrap();
    worker.reload();
    assert_eq!(worker.gauges().max_cpu_pressure, None);
    worker.set_build_threads(&mut order);
    assert_eq!(order.check.as_ref().unwrap().build_threads, None);
}
