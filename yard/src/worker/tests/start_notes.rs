//! t-560: `yard worker` warns at startup, in `yard doctor`'s words, when its
//! `worker.toml` sets `clear_below_gb` under the lanes disk's `min_free_gb`.

use super::*;
use std::os::unix::fs::PermissionsExt;

/// `worker.toml` text with the lanes disk's floor and `clear_below_gb`
/// given, its paths read against the file's own directory.
fn worker_toml(min_free_gb: u64, clear_below_gb: u64) -> String {
    format!(
        "host = \"lane-host\"\n\
         yardd = \"127.0.0.1:1\"\n\
         token_file = \"token\"\n\
         yard = \"yard\"\n\
         state = \"worker-jobs\"\n\
         check_tmp = \"tmp\"\n\
         clones = \"clones\"\n\
         worktrees = \"worktrees\"\n\
         bare = \"bare\"\n\
         path = \"/usr/bin:/bin\"\n\
         clear_below_gb = {clear_below_gb}\n\
         [[disks]]\n\
         path = \"worktrees\"\n\
         min_free_gb = {min_free_gb}\n"
    )
}

#[test]
fn a_clear_below_gb_under_the_floor_warns_at_startup_and_the_worker_starts() {
    let dir = temp_dir("start-notes-under");
    // `bare` sits directly in `dir`, which `Worker::new` rejects when
    // group-writable: pin the mode so a umask of 0002 doesn't matter.
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join("token"), "t\n").unwrap();
    let path = dir.join("worker.toml");
    fs::write(&path, worker_toml(50, 30)).unwrap();
    let config = WorkerConfig::load(&path).unwrap();
    let notes = start_notes(&config);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].contains("clear_below_gb of 30 GB") && notes[0].contains("50 GB floor"),
        "{}",
        notes[0]
    );
    // The same words `yard doctor --worker` gives.
    let doctor = crate::cli::doctor::worker_checks(&config);
    assert_eq!(doctor[0].note.as_deref(), Some(notes[0].as_str()));
    // `Worker::run` writes the warning before its first connection. A
    // worker already told to restart returns once that connection fails.
    let worker = Arc::new(Worker::new(config).unwrap());
    worker.restart.store(true, Ordering::SeqCst);
    let mut out = Vec::new();
    worker.run_logging(&mut out).unwrap();
    let logged = String::from_utf8(out).unwrap();
    assert!(
        logged.starts_with(&format!("yard worker: {}\n", notes[0])),
        "{logged}"
    );
    assert!(logged.contains("30") && logged.contains("50"), "{logged}");
}

#[test]
fn a_clear_below_gb_at_or_above_the_floor_gives_no_startup_warning() {
    let dir = temp_dir("start-notes-over");
    for clear_below_gb in [50, 60] {
        let config = WorkerConfig::parse(&worker_toml(50, clear_below_gb), &dir).unwrap();
        assert_eq!(start_notes(&config), Vec::<String>::new());
        let mut out = Vec::new();
        log_start_notes(&config, &mut out);
        assert!(out.is_empty());
    }
}
