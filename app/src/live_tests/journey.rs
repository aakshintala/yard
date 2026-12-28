//! One ticket to its merge, as the app shows it (journeys.md lines 8 and 9): a real `yardd`, worker
//! and jobs, with the fake GitHub and stand-in model of yard's pass kit, which
//! `yard/tests/restarts/app_rig.rs` serves. Edit it for: that path, start to finish.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout};

use super::*;

/// The running rig. Its stdin closing ends it and what it started.
struct Rig {
    child: Child,
    out: BufReader<ChildStdout>,
    /// The lock of `yard-live`: the rig starts programs from there, so no test rebuilds them
    /// while it runs.
    _lock: File,
}

impl Rig {
    fn start() -> Rig {
        let target = target();
        let lock = lock(&target);
        let built = build_command(&target).output().unwrap();
        assert!(
            built.status.success(),
            "yard did not build:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let out = String::from_utf8(built.stdout).unwrap();
        let suite = out.lines().last().expect("where yard's suite is");
        let mut command = Command::new(suite);
        command
            .args([
                "restarts::app_rig::serve_one_ticket_to_the_app",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(tmp) = std::env::var_os("TMPDIR") {
            command.env("TMPDIR", tmp);
        }
        let mut child = command.spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Rig {
            child,
            out,
            _lock: lock,
        }
    }

    /// The words of the rig's next line. If it ends instead, the panic holds how it ended and what
    /// it printed; its failure is also on stderr.
    fn line(&mut self) -> Vec<String> {
        let mut read = String::new();
        loop {
            let start = read.len();
            if self.out.read_line(&mut read).unwrap() == 0 {
                let status = self.child.wait();
                panic!("the rig ended early ({status:?}); it printed:\n{read}");
            }
            if let Some(words) = read[start..].strip_prefix("RIG ") {
                return words.split_whitespace().map(str::to_owned).collect();
            }
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        // Read to the end, so the rig never blocks on a full pipe as it stops.
        let _ = std::io::copy(&mut self.out, &mut std::io::sink());
        let _ = self.child.wait();
    }
}

#[test]
fn a_ticket_followed_to_its_merge_shows_its_state_and_the_stores_cost() {
    let mut rig = Rig::start();
    let [origin, session, ticket] = <[String; 3]>::try_from(rig.line()).unwrap();
    let http = Arc::new(Http::new());
    http.set_token(&origin, Some(session));
    let mut app = app_at(http, &origin, PHONE, true);
    app.update(|st, _| ui::ticket::open_runs(st, ticket.clone()));

    // Each step is held until the app has shown it, with the cost of the jobs ended by then.
    // Both reviews read "In review": the cost tells them apart.
    for (state, cost, release) in [
        ("Question pass", None, "go"),
        ("Building", Some("$0.25"), "go"),
        ("Checking locally", Some("$0.50"), "go"),
        ("In review", Some("$0.50"), "go"),
        ("In review", Some("$0.75"), "go"),
        ("Waiting on CI", Some("$1.00"), "ci"),
    ] {
        let state = format!("{state} on lane-host");
        let cost = cost.map(|c| format!("{c} so far"));
        redrawn(&mut app, &format!("{state}, {cost:?}"), |rt| {
            shows(rt, &state)
                && match &cost {
                    Some(cost) => shows(rt, cost),
                    None => !shows(rt, "so far"),
                }
        });
        writeln!(rig.child.stdin.as_mut().unwrap(), "{release}").unwrap();
    }

    let [standing, cost] = <[String; 2]>::try_from(rig.line()).unwrap();
    // Four model jobs at 0.25 each: questions, build, review and the behaviour review.
    assert_eq!((standing.as_str(), cost.as_str()), ("merged", "1.00"));
    redrawn(&mut app, "the merged ticket", |rt| {
        let merged = |t: &String| t.starts_with("Merged ") && t.ends_with("after 1 review round.");
        texts(rt).iter().any(merged) && shows(rt, &format!("${cost} in all"))
    });
}
