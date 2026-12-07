//! A message to a running session (yard/docs/design/harness.md section 2),
//! with a stand-in harness that reads its standard input as Claude Code's
//! stream-json and replays each message it reads, as the real one does
//! with `--replay-user-messages`. No model is started.

use harness::{Driver, Handle, Sent, Spec};
use std::path::{Path, PathBuf};

use std::time::Duration;

/// One test at a time: see `run.rs`.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A scratch dir with a stand-in harness. Attempt N writes its argv to
/// `N.argv` and its prompt line to `N.stdin`, then runs `N.sh`, which has
/// these to hand: `say <line>`, `tool` (a tool call starts), `answered` (its
/// result), `take` (read one message line from stdin into `$m` and append
/// it to `N.read`), `replay` (show `$m` in the stream as the model given it),
/// `result <text>`, `mark <name>` and `wait_for <name>`. Every step is
/// appended to `trace`.
fn fake() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "harness-send-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("fake-claude");
    std::fs::write(
        &script,
        r#"#!/bin/sh
d="$(dirname "$0")"
n=$(( $(cat "$d/count" 2>/dev/null || echo 0) + 1 ))
echo $n > "$d/count"
printf '%s\n' "$@" > "$d/$n.argv"
IFS= read -r prompt
printf '%s\n' "$prompt" > "$d/$n.stdin"
trace() { printf '%s\n' "$n $1" >> "$d/trace"; }
say() { printf '%s\n' "$1"; }
mark() { : > "$d/$1"; }
wait_for() { while [ ! -f "$d/$1" ]; do sleep 0.02; done; }
tool() {
  say '{"type":"assistant","session_id":"s-1","message":{"id":"m'$n'","content":[{"type":"tool_use","id":"t1","name":"Bash"}]}}'
  trace tool_use
}
answered() {
  say '{"type":"user","session_id":"s-1","message":{"content":[{"type":"tool_result","tool_use_id":"t1"}]}}'
  trace tool_result
}
take() { IFS= read -r m; printf '%s\n' "$m" >> "$d/$n.read"; trace "read"; }
replay() {
  printf '%s\n' "$m" | sed 's/^{/{"isReplay":true,"session_id":"s-1",/'
  trace "given $(printf '%s' "$m" | sed 's/.*"text":"\([^"]*\)".*/\1/')"
}
result() {
  printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","session_id":"s-1"}\n' "$1"
  trace "result $1"
}
say '{"type":"system","subtype":"init","session_id":"s-1","claude_code_version":"9.9.9","model":"m"}'
[ -f "$d/$n.sh" ] && . "$d/$n.sh"
exit 0
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Claude,
        program: dir.join("fake-claude").display().to_string(),
        cwd: dir.to_path_buf(),
        model: "claude-sonnet-5-5".into(),
        effort: None,
        prompt: "do it".into(),
        env: Vec::new(),
        resume: None,
        idle: Duration::from_secs(60),
        tool_idle: Duration::from_secs(60),
        deadline: None,
        grace: Duration::from_secs(2),
    }
}

/// Attempt `n`'s script.
fn script(dir: &Path, n: u32, text: &str) {
    std::fs::write(dir.join(format!("{n}.sh")), text).unwrap();
}

fn wait_for(dir: &Path, name: &str) {
    for _ in 0..3000 {
        if dir.join(name).exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{name} never appeared");
}

fn mark(dir: &Path, name: &str) {
    std::fs::write(dir.join(name), "").unwrap();
}

fn trace(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("trace"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// The text of each stream-json line in `N.<file>`.
fn texts(dir: &Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join(file))
        .unwrap_or_default()
        .lines()
        .map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            v["message"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// Run the fake to its end on a thread.
fn start(dir: &Path) -> (Handle, std::thread::JoinHandle<harness::Finished>) {
    let handle = Handle::default();
    let (s, h) = (spec(dir), handle.clone());
    let run = std::thread::spawn(move || harness::run(&s, &h, &mut |_| {}));
    (handle, run)
}

fn send(handle: &Handle, text: &str) -> std::thread::JoinHandle<Sent> {
    let (handle, text) = (handle.clone(), text.to_string());
    std::thread::spawn(move || handle.send(&text))
}

#[test]
fn a_message_during_a_tool_call_is_read_after_its_result() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "tool\nmark in-tool\ntake\nanswered\nreplay\nresult 'ok\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "in-tool");
    let sent = send(
        &handle,
        "[yard] decision d-1 by surveyor, while you work: stop",
    )
    .join();
    let done = run.join().unwrap();
    assert_eq!(sent.unwrap(), Sent::Sent);
    assert_eq!(
        trace(&dir),
        [
            "1 tool_use",
            "1 read",
            "1 tool_result",
            "1 given [yard] decision d-1 by surveyor, while you work: stop",
            "1 result ok\\n\\nSTATUS: DONE",
        ]
    );
    assert_eq!(done.status, "DONE");
    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "1"
    );
    assert_eq!(handle.send("late"), Sent::Ended);
}

#[test]
fn two_messages_keep_their_order() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "tool\nmark in-tool\ntake\nmark one-read\ntake\nanswered\n\
         m=$(sed -n 1p \"$d/1.read\"); replay\nm=$(sed -n 2p \"$d/1.read\"); replay\n\
         result 'ok\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "in-tool");
    let one = send(&handle, "one");
    wait_for(&dir, "one-read");
    let two = send(&handle, "two");
    assert_eq!(one.join().unwrap(), Sent::Sent);
    assert_eq!(two.join().unwrap(), Sent::Sent);
    run.join().unwrap();
    assert_eq!(texts(&dir, "1.read"), ["one", "two"]);
    let given: Vec<String> = trace(&dir)
        .into_iter()
        .filter(|t| t.starts_with("1 given"))
        .collect();
    assert_eq!(given, ["1 given one", "1 given two"]);
}

#[test]
fn a_message_to_an_ended_run_answers_ended() {
    let _serial = serial();
    let dir = fake();
    script(&dir, 1, "result 'ok\\n\\nSTATUS: DONE'\n");
    let (handle, run) = start(&dir);
    run.join().unwrap();
    assert_eq!(handle.send("too late"), Sent::Ended);
    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "1"
    );
}

/// The session took the message and ended without reading it: it is held,
/// read in one more turn of the session, and the result is that turn's. A
/// message that arrives during that turn and is not read in it is read in
/// a further one.
#[test]
fn a_held_message_is_read_in_one_more_turn_and_a_later_one_in_a_further_turn() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "tool\nmark in-tool-1\ntake\nanswered\nresult 'first\\n\\nSTATUS: DONE'\n",
    );
    script(
        &dir,
        2,
        "tool\nmark in-tool-2\ntake\nanswered\nresult 'second\\n\\nSTATUS: DONE'\n",
    );
    script(
        &dir,
        3,
        "result 'third\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "in-tool-1");
    assert_eq!(send(&handle, "one").join().unwrap(), Sent::Held);
    wait_for(&dir, "in-tool-2");
    assert_eq!(send(&handle, "two").join().unwrap(), Sent::Held);
    let done = run.join().unwrap();

    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "3"
    );
    for n in [2, 3] {
        let argv = std::fs::read_to_string(dir.join(format!("{n}.argv"))).unwrap();
        assert!(argv.contains("--resume\ns-1\n"), "{argv}");
    }
    let second = &texts(&dir, "2.stdin")[0];
    assert!(second.starts_with("one\n\n"), "{second}");
    assert!(second.contains("STATUS: NEEDS_CONTEXT."), "{second}");
    let third = &texts(&dir, "3.stdin")[0];
    assert!(third.starts_with("two\n\n"), "{third}");
    // The result comes after the messages were read.
    assert_eq!(done.last.text, "third\n\nSTATUS: DONE");
    assert_eq!(done.retries, 0);
    assert_eq!(handle.send("after"), Sent::Ended);
}

/// Once a turn ended with nothing waiting, the inbox is closed in the same
/// step: a message after that is `ended`, though the process has not exited.
#[test]
fn a_send_after_the_inbox_was_found_empty_answers_ended() {
    let _serial = serial();
    let dir = fake();
    // Standard input closes when the supervisor finds nothing waiting.
    script(
        &dir,
        1,
        "result 'ok\\n\\nSTATUS: DONE'\ncat >/dev/null\nmark eof\nwait_for go\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "eof");
    assert_eq!(handle.send("after the end"), Sent::Ended);
    mark(&dir, "go");
    let done = run.join().unwrap();
    assert_eq!(done.status, "DONE");
    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "1"
    );
}

/// A message read while the model writes its final answer is read in a
/// further turn of the same process; the run ends after that turn.
#[test]
fn a_message_unread_at_a_turns_end_keeps_the_session_open_for_it() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "mark writing\nwait_for sent\nresult 'first\\n\\nSTATUS: DONE'\n\
         take\nreplay\nresult 'second\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "writing");
    let sent = send(&handle, "late news");
    // The message is in the pipe before the turn ends.
    std::thread::sleep(Duration::from_millis(200));
    mark(&dir, "sent");
    assert_eq!(sent.join().unwrap(), Sent::Sent);
    let done = run.join().unwrap();
    assert_eq!(done.last.text, "second\n\nSTATUS: DONE");
    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "1"
    );
}

/// The run in harness.md's Evidence, repeated through the channel: the real
/// Claude Code, on the model the build list names first, is sent a message
/// while a tool call runs; the message is `sent`, and the model acts on it.
/// Starts a model, so it runs only when asked:
/// `cargo test -p harness --test send -- --ignored`. `HARNESS_CLAUDE` names
/// the program (default `claude`) and `HARNESS_MODEL` the model.
#[test]
#[ignore = "starts a real model"]
fn live_claude_reads_a_message_sent_during_a_tool_call() {
    let _serial = serial();
    let dir = fake();
    let started = dir.join("started");
    let spec = Spec {
        program: std::env::var("HARNESS_CLAUDE").unwrap_or_else(|_| "claude".into()),
        model: std::env::var("HARNESS_MODEL").unwrap_or_else(|_| "claude-opus-5-5".into()),
        prompt: format!(
            "Run exactly this one shell command with your Bash tool and wait for it: \
             `touch {} && sleep 20`. When it returns, reply with one line: the code \
             word you were given while it ran, or NONE if you were given none.",
            started.display()
        ),
        ..spec(&dir)
    };
    let handle = Handle::default();
    let h = handle.clone();
    let run = std::thread::spawn(move || harness::run(&spec, &h, &mut |_| {}));
    for _ in 0..1200 {
        if started.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(started.exists(), "the tool call never started");
    let sent =
        handle.send("[yard] decision d-1 by surveyor, while you work:\nThe code word is PELICAN.");
    let done = run.join().unwrap();
    assert_eq!(sent, Sent::Sent);
    assert!(done.last.text.contains("PELICAN"), "{}", done.last.text);
    assert_eq!(handle.send("after the end"), Sent::Ended);
    eprintln!(
        "model {:?}, harness {:?}, status {}, text {:?}",
        done.last.model, done.last.version, done.status, done.last.text
    );
}
