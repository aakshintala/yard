//! The shared sccache server outlives a stopped job (sy#1909). The stub
//! `sccache` here starts its "server" as sccache does: a plain child left in
//! the starter's group and session, so it dies with a job's group unless
//! yard started it outside every job.

use std::fs;
use std::process::Command;

use super::*;

/// A stub `sccache` whose `--start-server` refuses when its server is alive,
/// as sccache's does, and otherwise leaves a background `sleep` as the
/// server and writes its pid to `server.pid` under the root.
fn server_stub(setup: &Setup) {
    let pid = setup.root.join("server.pid");
    let pid = p(&pid);
    let body = format!(
        "#!/bin/sh\n\
         [ \"$1\" = --start-server ] || exit 0\n\
         if [ -f {pid} ] && kill -0 \"$(cat {pid})\" 2>/dev/null; then exit 2; fi\n\
         sleep 600 </dev/null >/dev/null 2>&1 &\n\
         echo $! > {pid}.tmp && mv {pid}.tmp {pid}\n"
    );
    let path = setup.bin("sccache");
    fs::write(&path, body).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    setup.cargo_config("worktree", "config.toml", "sccache");
}

/// Kills the stub's server when the test ends, pass or fail.
struct Server(PathBuf);

impl Server {
    fn pid(&self) -> Option<String> {
        fs::read_to_string(&self.0)
            .ok()
            .map(|pid| pid.trim().to_string())
    }

    /// Whether the server's process is there and not a zombie.
    fn answers(&self) -> bool {
        let Some(pid) = self.pid() else {
            return false;
        };
        let out = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout);
        out.status.success() && !stat.trim().is_empty() && !stat.trim().starts_with('Z')
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            let _ = Command::new("kill").args(["-9", &pid]).status();
        }
    }
}

/// A check job whose cargo would start the shared server is stopped: the
/// server yard started before the run is outside the run's group and session,
/// so it still answers, and the check's own start was refused.
#[test]
fn a_stopped_check_leaves_the_shared_sccache_server_running() {
    let setup = Setup::new("sccache-stop-check");
    server_stub(&setup);
    let server = Server(setup.root.join("server.pid"));
    let started = setup.root.join("started");
    let mut config = setup.config();
    config.check = format!(
        "sccache --start-server; touch {}; sleep 30 & wait",
        p(&started)
    );
    let runner = LiveJobRunner::new(config);
    let key = "t-3-check-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Check)).unwrap();
    assert!(server.answers(), "yard started the server before the run");
    let before = server.pid();
    wait_for_file(&started);

    runner.stop(key).unwrap();

    assert_eq!(
        runner.wait_for(&job, Duration::ZERO).unwrap(),
        Some(JobState::Failed)
    );
    assert!(server.answers(), "the server died with the check");
    assert_eq!(
        server.pid(),
        before,
        "the check started a server of its own"
    );
}

/// A model job's tool run whose cargo would start the shared server is
/// stopped: yard started the server before the job, outside its group, so
/// it still answers.
#[test]
fn a_stopped_model_job_leaves_the_shared_sccache_server_running() {
    let setup = Setup::new("sccache-stop-model");
    server_stub(&setup);
    let server = Server(setup.root.join("server.pid"));
    setup.record("DONE", "Done.");
    // What a cargo in the job's tool run does when it finds no server.
    let pre = "sccache --start-server; touch \"$dir/pre.done\"\n";
    fs::write(setup.bin("claude.pre"), pre).unwrap();
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let runner = setup.runner();
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    assert!(server.answers(), "yard started the server before the job");
    let before = server.pid();
    wait_for_file(&setup.bin("pre.done"));

    runner.stop(key).unwrap();

    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert!(server.answers(), "the server died with the job");
    assert_eq!(server.pid(), before, "the job started a server of its own");
}
