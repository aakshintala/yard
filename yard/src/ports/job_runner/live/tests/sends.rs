//! Messages sent to a running session through the supervisor
//! (`docs/design/harness.md`, section 2).

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use super::*;

/// The stand-in's `claude.pre` for a send test: the recorded stream up to
/// its result, then one message line read from standard input into
/// `claude.read` and replayed as the model given it, then the result.
fn reading_one_message(setup: &Setup) {
    let stream = recorded("clean-end.stdout");
    let (result, before): (Vec<&str>, Vec<&str>) = stream
        .lines()
        .partition(|line| line.contains("\"type\":\"result\""));
    fs::write(setup.bin("claude.before"), before.join("\n") + "\n").unwrap();
    fs::write(setup.bin("claude.after"), result.join("\n") + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\n\
         IFS= read -r m\n\
         printf '%s\\n' \"$m\" > \"$dir/claude.read\"\n\
         printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n\
         cat \"$dir/claude.after\"\n\
         exit 0\n",
    )
    .unwrap();
}

const DECISION: &str = "[yard] decision P-1 by surveyor, while you work:\n\
                        - P-1 by surveyor: Use the new crate.";

/// harness.md section 2: where the worker and the jobs are different users,
/// the supervisor takes a `send` only from a uid not its own. One from its
/// own uid is closed unanswered and counted, and the session reads nothing.
#[test]
fn a_send_from_the_jobs_own_uid_is_refused_and_counted() {
    let setup = Setup::new("sendown");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    // Whatever reaches standard input before the stop is kept.
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let runner = LiveJobRunner::new(setup.harnessed(&[]));
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    let dir = setup.job_dir(key);
    wait_for_session(&dir);

    let refused = runner.send(&job, DECISION);
    assert!(refused.is_err(), "{refused:?}");
    runner.stop(key).unwrap();
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Failed)
    );
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(1));
}

/// worker.md section 7: under a role runner the supervisor takes a `send`
/// from the one user it was started with. Here that is another uid, so the
/// test, which is the supervisor's own user and not the named one, is
/// refused on `ctl` and on the send socket, even on a one-user host.
#[test]
fn a_role_sessions_supervisor_takes_a_send_from_the_named_user_alone() {
    let setup = Setup::new("sendrole");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    // SAFETY: geteuid cannot fail.
    config.sender_uid = Some(unsafe { libc::geteuid() }.wrapping_add(1));
    let sends = setup.root.join("sends");
    config.send_dir = Some(sends.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    let on_ctl = runner.send(&job, DECISION);
    assert!(on_ctl.is_err(), "{on_ctl:?}");
    let on_socket = builtin::post(&sends.join(key), DECISION).unwrap().answer();
    assert!(on_socket.is_err(), "{on_socket:?}");
    runner.stop(key).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(2));
}

/// harness.md section 2: where the worker and the jobs are one user, the
/// supervisor is started to take a `send` from its own uid, and a decision
/// reaches the running session before its result.
#[test]
fn on_a_one_user_host_a_decision_reaches_the_running_session() {
    let setup = Setup::new("send1");
    reading_one_message(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    assert_eq!(read["message"]["content"][0]["text"], DECISION);
    assert_eq!(runner.result(&job).unwrap().usage.sends_refused, Some(0));
    // The run is over: a later message is not taken.
    assert_eq!(runner.send(&job, "late").unwrap(), harness::Sent::Ended);
}

/// The stand-in's `claude.pre` for a send test that reads two messages, each
/// into `claude.read` and replayed, before the result.
fn reading_two_messages(setup: &Setup) {
    reading_one_message(setup);
    let pre = fs::read_to_string(setup.bin("claude.pre")).unwrap();
    let again = "IFS= read -r m\n\
                 printf '%s\\n' \"$m\" >> \"$dir/claude.read\"\n\
                 printf '%s\\n' \"$m\" | sed 's/^{/{\"isReplay\":true,/'\n";
    // The first message is read after the stream before the result.
    fs::write(
        setup.bin("claude.pre"),
        pre.replace("> \"$dir/claude.read\"\n", ">> \"$dir/claude.read\"\n")
            .replace(
                "cat \"$dir/claude.after\"",
                &format!("{again}cat \"$dir/claude.after\""),
            ),
    )
    .unwrap();
}

/// harness.md section 2, "The path": the supervisor also listens on a socket
/// in the send directory, which the worker enters when it cannot enter the
/// job's own directory, and takes a `send` there in the order it was
/// written.
#[test]
fn a_send_through_the_send_socket_reaches_the_session_in_order() {
    let setup = Setup::new("sendsock");
    reading_two_messages(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let sends = setup.root.join("sends");
    config.send_dir = Some(sends.clone());
    let runner = LiveJobRunner::new(config);
    let key = "t-3-build-1-1";
    let _witness = Witness::new(setup.job_dir(key));
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));
    let socket = sends.join(key);
    assert!(socket.exists(), "no send socket at {}", socket.display());
    assert!(
        !socket.starts_with(setup.job_dir(key)),
        "the send socket is in the job's own directory"
    );

    // Both are accepted before either is answered.
    let first = builtin::post(&socket, "first").unwrap();
    let second = builtin::post(&socket, "second").unwrap();
    assert_eq!(first.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(second.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(
        runner.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: Vec<String> = fs::read_to_string(setup.bin("claude.read"))
        .unwrap()
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["message"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(read, ["first", "second"]);
    assert!(!socket.exists(), "the send socket outlives the run");
}

/// t-1734: a job that outlives its runner keeps receiving through its send
/// socket once a new `yard runner` has bound the same runtime directory, as
/// after `yard-update` restarts the unit. The unit's directory is kept by
/// `RuntimeDirectoryPreserve=yes` (`deploy/systemd`, checked by
/// `tests/runner_units.rs`); systemd's removal itself is not run here.
#[test]
fn a_send_reaches_a_job_after_its_runner_is_replaced_on_the_same_send_dir() {
    let setup = Setup::new("sendrs");
    reading_one_message(&setup);
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    // The runner's socket and, beside it, the send directory, as in the
    // unit's runtime directory.
    let mut host =
        crate::worker::tests::worker_config(&setup.root, "127.0.0.1:1", "unused-by-a-runner");
    host.runner = setup.root.join("run/runner.sock");
    host.state = config.state.clone();
    config.send_dir = Some(host.send_dir());
    let key = "t-3-build-1-1";
    let _witness = Witness::new(setup.job_dir(key));

    let first = serving(&host);
    let jobs = LiveJobRunner::new(config);
    let job = jobs.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));
    // The runner stops; the job's supervisor keeps running.
    first.stop();
    let second = serving(&host);
    let socket = host.send_dir().join(key);
    assert!(socket.exists(), "no send socket at {}", socket.display());

    let posted = builtin::post(&socket, DECISION).unwrap();
    assert_eq!(posted.answer().unwrap(), harness::Sent::Sent);
    assert_eq!(
        jobs.wait_for(&job, wait::bound()).unwrap(),
        Some(JobState::Succeeded)
    );
    let read: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(setup.bin("claude.read")).unwrap()).unwrap();
    assert_eq!(read["message"]["content"][0]["text"], DECISION);
    second.stop();
}

/// A `yard runner` serving on its own thread until [`Serving::stop`].
struct Serving {
    runner: Arc<crate::worker::runner::Runner>,
    thread: thread::JoinHandle<std::io::Result<()>>,
}

impl Serving {
    fn stop(self) {
        self.runner.stop();
        self.thread.join().unwrap().unwrap();
    }
}

/// Bind and serve a runner for `host`, returning once it has answered a
/// call, so its start-up has run.
fn serving(host: &crate::worker::WorkerConfig) -> Serving {
    let runner = Arc::new(crate::worker::runner::Runner::new(host.clone()));
    let listener = runner.bind().unwrap();
    let serves = Arc::clone(&runner);
    let thread = thread::spawn(move || serves.serve(listener));
    let mut call = UnixStream::connect(&host.runner).unwrap();
    call.set_read_timeout(Some(wait::bound())).unwrap();
    let find = crate::worker::protocol::Message::Find {
        id: 1,
        key: "t-9-build-1-1".to_string(),
    };
    call.write_all(find.line().as_bytes()).unwrap();
    let mut reply = String::new();
    BufReader::new(call).read_line(&mut reply).unwrap();
    assert!(!reply.is_empty(), "the runner did not answer");
    Serving { runner, thread }
}

/// `[hosts.<name>] send_mid_run` false: a local runner answers `ended` too,
/// and nothing reaches the session.
#[test]
fn a_local_runner_with_send_mid_run_off_answers_ended() {
    let setup = Setup::new("sendoff");
    fs::write(setup.bin("claude.hold"), "").unwrap();
    let init = recorded("clean-end.stdout")
        .lines()
        .next()
        .unwrap()
        .to_string();
    fs::write(setup.bin("claude.before"), init + "\n").unwrap();
    fs::write(
        setup.bin("claude.pre"),
        "cat \"$dir/claude.before\"\ncat > \"$dir/claude.read\" &\n",
    )
    .unwrap();
    let mut config = setup.harnessed(&[]);
    config.own_uid_sends = true;
    let runner = LiveJobRunner::new(config).with_send_mid_run(false);
    let key = "t-3-build-1-1";
    let job = runner.start(key, &setup.spec(JobKind::Build)).unwrap();
    wait_for_session(&setup.job_dir(key));

    assert_eq!(runner.send(&job, DECISION).unwrap(), harness::Sent::Ended);
    runner.stop(key).unwrap();
    runner.wait_for(&job, wait::bound()).unwrap();
    assert_eq!(fs::read_to_string(setup.bin("claude.read")).unwrap(), "");
}
