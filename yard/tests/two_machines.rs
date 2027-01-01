//! A role's thread on two real machines (`docs/design/role-machines.md`,
//! section 10): start, post, disconnect and reconnect, stop, move fresh, with
//! the board's memory and the old files kept and a local role running as before. It
//! drives an installed `yardd` with the `yard` commands an administrator
//! runs, so it makes no account and no machine. That `yardd` can be a test
//! one with an empty store: nothing here needs a live one. The same steps over a fake
//! link are `service::server::relay::tests::placed`.
//!
//! Opt in with every variable of [`NEEDS`], each `YARD_TEST_TWO_MACHINES_…`:
//! `URL` and `TOKEN_FILE` reach `yardd` as its owner or admin; `ROLE` is a
//! test role with an account mapping for `AWAY`, never a production one;
//! `LOCAL_ROLE` is a second test role with activations on and no host set,
//! posted to before and after; `HOME` is `[service] host` and `AWAY` the
//! second machine; `ACCOUNT` is the role's user there. `DISCONNECT` and
//! `RECONNECT` are shell commands that cut and restore the link to `AWAY`,
//! and `FILES` one that lists the files `ACCOUNT` holds there, a line each.
//! The three commands get `ACCOUNT` and `AWAY` in their environment.
//!
//! Enforcement is on, so `ROLE` also needs its own `account` and runner on
//! `HOME`, where the move takes it (`deploy/INSTALL.md`, "A role's own
//! runner"), and so does `LOCAL_ROLE`: no role runs on the shared account
//! under enforcement, so the in-process test covers that one.
//!
//! The run spends model tokens and leaves `ROLE` placed on `HOME`.

use std::collections::BTreeSet;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::hermetic;

const NEEDS: [&str; 10] = [
    "URL",
    "TOKEN_FILE",
    "ROLE",
    "LOCAL_ROLE",
    "HOME",
    "AWAY",
    "ACCOUNT",
    "DISCONNECT",
    "RECONNECT",
    "FILES",
];

struct Run {
    values: Vec<String>,
}

impl Run {
    fn get(&self, name: &str) -> &str {
        &self.values[NEEDS.iter().position(|need| *need == name).unwrap()]
    }

    fn yard(&self, args: &[&str]) -> String {
        let mut command = hermetic::command(hermetic::yard_binary());
        command
            .env("YARD_URL", self.get("URL"))
            .env("YARD_TOKEN_FILE", self.get("TOKEN_FILE"))
            .args(args);
        output(command, &args.join(" "))
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str(&self.yard(&args)).unwrap()
    }

    /// The administrator's command `name`, with their own home and SSH agent.
    fn hook(&self, name: &str) -> String {
        let mut command = hermetic::command("sh");
        for var in ["HOME", "PATH", "SSH_AUTH_SOCK"] {
            if let Some(value) = hermetic::opt_in(var) {
                command.env(var, value);
            }
        }
        command
            .env("ACCOUNT", self.get("ACCOUNT"))
            .env("AWAY", self.get("AWAY"))
            .args(["-c", self.get(name)]);
        output(command, name)
    }

    fn files(&self) -> BTreeSet<String> {
        self.hook("FILES").lines().map(str::to_string).collect()
    }

    /// The newest activation of `role` for the thread `root`.
    fn newest(&self, role: &str, root: i64) -> Option<Value> {
        let rows = self.json(&["activation", "list", "--role", role]);
        let subject = format!("topic:{root}");
        let mut rows = rows.as_array().unwrap().iter();
        rows.find(|row| row["subject"] == subject.as_str()).cloned()
    }

    fn row(&self, id: i64) -> Value {
        self.json(&["activation", "show", &format!("A-{id}")])
    }

    /// `role show`'s default machine for `role`.
    fn default_of(&self, role: &str) -> String {
        let text = self.yard(&["role", "show", role]);
        text.lines().next().unwrap().to_string()
    }

    fn thread(&self, root: i64) -> String {
        self.yard(&["read", "--topic", &root.to_string(), "--json"])
    }

    /// Post `request` to `role` from the other test role, as `yardd` takes
    /// no post from the owner on its socket; returns the post.
    fn post(&self, role: &str, reply_to: Option<i64>, request: &str) -> i64 {
        let text = format!("A test of this machine. {request}");
        let from = match role == self.get("ROLE") {
            true => self.get("LOCAL_ROLE"),
            false => self.get("ROLE"),
        };
        let mut args = vec!["post", "--from", from, "--ask", role];
        args.extend(["--kind", "post", "--text", &text]);
        let reply_to = reply_to.map(|id| id.to_string());
        if let Some(id) = &reply_to {
            args.extend(["--reply-to", id]);
        }
        self.json(&args)["id"].as_i64().unwrap()
    }

    /// Post to `role`, asking for an answer the request itself does not
    /// contain, and then for `after`. Returns the post and the answer.
    fn ask(&self, role: &str, word: &str, after: &str) -> (i64, String) {
        let nonce = std::process::id().to_string();
        let request = format!(
            "Reply in this thread with the word `{word}` and the number {nonce} joined by \
             one hyphen, and nothing else. {after}"
        );
        let post = self.post(role, None, &request);
        (post, format!("{word}-{nonce}"))
    }

    /// The local role answers, away from `AWAY`, with its default unchanged.
    fn runs_as_before(&self, word: &str, default: &str) {
        let role = self.get("LOCAL_ROLE");
        let (root, said) = self.ask(role, word, "");
        wait_for("local role's answer", || {
            self.thread(root).contains(&said).then_some(())
        });
        let row = self.newest(role, root).unwrap();
        let row = self.row(row["id"].as_i64().unwrap());
        assert_ne!(row["machines"]["actual_host"], self.get("AWAY"), "{row}");
        assert_eq!(self.default_of(role), default);
    }
}

/// Restores the link however the run ends.
struct Cut<'a>(&'a Run);

impl Drop for Cut<'_> {
    fn drop(&mut self) {
        self.0.hook("RECONNECT");
    }
}

fn output(mut command: Command, what: &str) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(900);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "no {what} within 15 minutes");
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn running_on(row: &Value, host: &str) -> bool {
    let machines = &row["machines"];
    machines["state"] == "running" && machines["actual_host"] == host
}

#[test]
fn a_thread_starts_away_survives_a_disconnect_and_moves_home_fresh() {
    let mut values = Vec::new();
    let mut missing = Vec::new();
    for need in NEEDS {
        let name = format!("YARD_TEST_TWO_MACHINES_{need}");
        match hermetic::opt_in(&name) {
            Some(value) if !value.is_empty() => values.push(value),
            _ => missing.push(name),
        }
    }
    if !missing.is_empty() {
        eprintln!("skipped: set {}", missing.join(", "));
        return;
    }
    let run = Run { values };
    let (role, home, away) = (run.get("ROLE"), run.get("HOME"), run.get("AWAY"));
    let local = run.default_of(run.get("LOCAL_ROLE"));

    run.runs_as_before("before", &local);

    // Start and post. The code word is said only here.
    let code = format!("kite{}", std::process::id());
    run.yard(&["role", "host", role, away]);
    let after = format!(
        "The code word of this thread is `{code}`; do not write it in your answer. Then run \
         `sleep 100` six times, one command at a time, before you end."
    );
    let (root, said) = run.ask(role, "started", &after);
    let first = wait_for("activation on the second machine", || {
        run.newest(role, root).filter(|row| running_on(row, away))
    });
    let first_id = first["id"].as_i64().unwrap();
    wait_for("answer", || run.thread(root).contains(&said).then_some(()));

    // Disconnect and reconnect: the same activation goes on.
    let cut = Cut(&run);
    run.hook("DISCONNECT");
    wait_for("sign of the lost link", || {
        (run.row(first_id)["machines"]["state"] != "running").then_some(())
    });
    drop(cut);
    wait_for("activation back", || {
        running_on(&run.row(first_id), away).then_some(())
    });
    assert_eq!(
        run.newest(role, root).unwrap()["id"],
        first_id,
        "no second start"
    );

    // Stop, then move.
    run.yard(&["activation", "stop", &format!("A-{first_id}")]);
    wait_for("stop", || {
        (run.row(first_id)["state"] == "ended").then_some(())
    });
    let old_files = run.files();
    assert!(!old_files.is_empty(), "FILES listed nothing");
    let subject = format!("topic:{root}");
    let mut args = vec!["role", "move", role, "--subject", &subject];
    args.extend(["--host", home, "--confirm"]);
    run.yard(&args);
    run.yard(&["role", "host", role, home]);

    // Fresh there, with the board's memory and the old files.
    let request = "Reply in this thread with the word `moved` and the code word the first \
                   message of this thread gave, joined by one hyphen, and nothing else.";
    run.post(role, Some(root), request);
    let again = format!("moved-{code}");
    let next = wait_for("activation after the move", || {
        run.newest(role, root).filter(|row| row["id"] != first_id)
    });
    wait_for("second answer", || {
        run.thread(root).contains(&again).then_some(())
    });
    let next = run.row(next["id"].as_i64().unwrap());
    assert_eq!(next["machines"]["actual_host"], home, "{next}");
    assert_eq!(next["resumed"], false, "{next}");
    assert!(run.thread(root).contains(&said), "the first answer is kept");
    let kept = run.files();
    let lost: Vec<_> = old_files.difference(&kept).collect();
    assert!(lost.is_empty(), "files gone from {away}: {lost:?}");
    run.runs_as_before("after", &local);
}
