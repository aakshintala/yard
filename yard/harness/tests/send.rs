//! A message to a running session (yard/docs/design/harness.md section 2),
//! with a stand-in harness that reads its standard input as Claude Code's
//! stream-json and replays each message it reads, as the real one does
//! with `--replay-user-messages`, and a stand-in `grok`, which
//! takes no message mid-run. No model is started.

use crate::hermetic;
use crate::serial;

use harness::{Driver, Handle, Sent, Spec};
use std::path::{Path, PathBuf};

use std::time::Duration;

/// A scratch dir with a stand-in harness. Attempt N writes its argv to
/// `N.argv` and its prompt line to `N.stdin`, then runs `N.sh`, which has
/// these to hand: `say <line>`, `tool` (a tool call starts), `answered` (its
/// result), `take` (read one message line from stdin into `$m` and append
/// it to `N.read`), `replay` (show `$m` in the stream as the model given it),
/// `unasked` (the result line of a message sent without asking the model),
/// `result <text>`, `mark <name>` and `wait_for <name>`. Every step is
/// appended to `trace`.
fn fake() -> PathBuf {
    let dir = hermetic::temp_path("harness-send");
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
unasked() {
  say '{"type":"result","subtype":"success","is_error":false,"num_turns":0,"result":"","session_id":"s-1","total_cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0},"model_usage_since_last_result":{}}'
  trace unasked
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
        owner_messages: Vec::new(),
        keep_days: None,
        compact_tokens: None,
        startup: None,
        resume_same_level: false,
        status: true,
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
    let handle = Handle::default();
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let run = {
        let (s, h, told) = (spec(&dir), handle.clone(), std::sync::Arc::clone(&told));
        std::thread::spawn(move || {
            harness::run(&s, &h, &mut |e| {
                if let harness::Event::Told(text) = e {
                    told.lock().unwrap().push(text.clone());
                }
            })
        })
    };
    wait_for(&dir, "in-tool");
    let sent = send(
        &handle,
        "[yard] decision d-1 by surveyor, while you work: stop",
    )
    .join();
    let done = run.join().unwrap();
    assert_eq!(sent.unwrap(), Sent::Sent);
    // The prompt, then the message given in the middle of the run: each once.
    let told = told.lock().unwrap().clone();
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(
        told[1],
        "[yard] decision d-1 by surveyor, while you work: stop"
    );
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
        "mark writing\ntake\nmark taken\nwait_for sent\nresult 'first\\n\\nSTATUS: DONE'\n\
         replay\nresult 'second\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "writing");
    let sent = send(&handle, "late news");
    // The harness has the message, and so the inbox has it written, before
    // the turn ends.
    wait_for(&dir, "taken");
    mark(&dir, "sent");
    assert_eq!(sent.join().unwrap(), Sent::Sent);
    let done = run.join().unwrap();
    assert_eq!(done.last.text, "second\n\nSTATUS: DONE");
    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "1"
    );
}

/// A replay after the first result starts another turn in the same process.
#[test]
fn a_second_turn_that_goes_silent_reports_a_model_request() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "mark writing\ntake\nmark taken\nwait_for sent\nresult 'first\\n\\nSTATUS: DONE'\n\
         replay\nmark second-turn\nwait_for never\n",
    );
    let handle = Handle::default();
    let mut s = spec(&dir);
    s.idle = Duration::from_secs(5);
    s.grace = Duration::from_millis(100);
    let h = handle.clone();
    let run = std::thread::spawn(move || harness::run(&s, &h, &mut |_| {}));
    wait_for(&dir, "writing");
    let sent = send(&handle, "late news");
    wait_for(&dir, "taken");
    mark(&dir, "sent");
    assert_eq!(sent.join().unwrap(), Sent::Sent);
    wait_for(&dir, "second-turn");
    let done = run.join().unwrap();
    assert_eq!(done.last.ended, harness::Ended::Idle);
    assert_eq!(
        done.last.in_flight,
        Some(harness::InFlight::ModelRequest { after_tool: None })
    );
}

/// A message too big for the pipe, to a harness that does not read it: the
/// stream's reader and the watchdog are not held by the write, so the idle
/// window still ends the run, and the message is held.
#[test]
fn a_message_the_harness_does_not_read_does_not_hold_the_watchdog() {
    let _serial = serial();
    let dir = fake();
    // One byte read says the write began; the rest of it cannot fit the pipe.
    script(
        &dir,
        1,
        "mark ready\ndd bs=1 count=1 of=/dev/null 2>/dev/null\n\
         result 'ok\\n\\nSTATUS: DONE'\nmark resulted\nwait_for never\n",
    );
    let handle = Handle::default();
    let mut spec = spec(&dir);
    spec.idle = Duration::from_secs(2);
    spec.grace = Duration::from_millis(200);
    let (h, s) = (handle.clone(), spec);
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(harness::run(&s, &h, &mut |_| {}));
    });
    wait_for(&dir, "ready");
    let sent = send(&handle, &"x".repeat(8 << 20));
    let finished = finished
        .recv_timeout(Duration::from_secs(60))
        .expect("the run never ended: the watchdog was held");
    assert_eq!(finished.last.ended, harness::Ended::Idle);
    assert_eq!(finished.last.in_flight, Some(harness::InFlight::Neither));
    assert_eq!(sent.join().unwrap(), Sent::Held);
}

/// A provider error the run resumes from is not the job's end: a message
/// sent while the failed attempt winds down, or during the resumed one, is
/// held and read in the resumed attempt, not answered `ended`.
#[test]
fn a_message_during_a_retried_attempt_is_held_and_read_in_it() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "printf '%s\\n' '{\"type\":\"result\",\"subtype\":\"error\",\"is_error\":true,\
         \"api_error_status\":500,\"result\":\"overloaded\",\"session_id\":\"s-1\"}'\n\
         cat >/dev/null\nmark eof\nwait_for go\n",
    );
    script(
        &dir,
        2,
        "take\nreplay\nresult 'ok\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let (handle, run) = start(&dir);
    wait_for(&dir, "eof");
    assert_eq!(handle.send("while it retries"), Sent::Held);
    mark(&dir, "go");
    let done = run.join().unwrap();
    assert_eq!(done.retries, 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(texts(&dir, "2.read"), ["while it retries"]);
    assert_eq!(handle.send("after"), Sent::Ended);
}

/// A run with two owner messages: Claude Code is written yard's text and
/// each message as a user message of its own, and only the last asks the
/// model. The result line of an unasked message ends no turn, so a message
/// sent later still reaches the run.
#[test]
fn claude_gets_each_owner_message_as_its_own_user_message() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "take\ntake\nunasked\nunasked\ntool\nmark in-tool\ntake\nanswered\nreplay\n\
         result 'ok\\n\\nSTATUS: DONE'\ncat >/dev/null\n",
    );
    let handle = Handle::default();
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let spec = Spec {
        owner_messages: vec!["Yes, go.\n\nBut not on Friday. ".into(), "/ship it".into()],
        ..spec(&dir)
    };
    let run = {
        let (h, told) = (handle.clone(), std::sync::Arc::clone(&told));
        std::thread::spawn(move || {
            harness::run(&spec, &h, &mut |e| {
                if let harness::Event::Told(text) = e {
                    told.lock().unwrap().push(text.clone());
                }
            })
        })
    };
    wait_for(&dir, "in-tool");
    assert_eq!(send(&handle, "mid-run").join().unwrap(), Sent::Sent);
    let done = run.join().unwrap();
    assert_eq!(done.last.text, "ok\n\nSTATUS: DONE");
    assert_eq!(done.status, "DONE");

    let yards = harness::status::with_instruction("do it");
    assert_eq!(texts(&dir, "1.stdin"), std::slice::from_ref(&yards));
    assert_eq!(
        texts(&dir, "1.read"),
        ["Yes, go.\n\nBut not on Friday. ", "/ship it", "mid-run"]
    );
    let asks = |file: &str| -> Vec<bool> {
        std::fs::read_to_string(dir.join(file))
            .unwrap()
            .lines()
            .map(|line| {
                let v: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(v["message"]["content"].as_array().unwrap().len(), 1);
                v["shouldQuery"] != false
            })
            .collect()
    };
    assert_eq!(asks("1.stdin"), [false]);
    assert_eq!(asks("1.read"), [false, true, true]);
    assert_eq!(
        *told.lock().unwrap(),
        [
            format!("{yards}\n\nYes, go.\n\nBut not on Friday. \n\n/ship it"),
            "mid-run".to_string()
        ]
    );
}

/// A further attempt resumes a session that was seen to take the owner's
/// message, so it does not give it again.
#[test]
fn a_retried_attempt_does_not_repeat_the_owner_messages() {
    let _serial = serial();
    let dir = fake();
    script(
        &dir,
        1,
        "m=$prompt\nreplay\nunasked\ntake\nreplay\nprintf '%s\\n' '{\"type\":\"result\",\"subtype\":\"error\",\
         \"is_error\":true,\"api_error_status\":500,\"num_turns\":0,\
         \"result\":\"overloaded\",\"session_id\":\"s-1\"}'\ncat >/dev/null\n",
    );
    script(
        &dir,
        2,
        "result 'ok\\n\\nSTATUS: DONE'\ncat > \"$d/2.rest\"\n",
    );
    let spec = Spec {
        owner_messages: vec!["Yes, go.".into()],
        ..spec(&dir)
    };
    let done = harness::run(&spec, &Handle::default(), &mut |_| {});
    assert_eq!(done.retries, 1);
    assert_eq!(done.status, "DONE");
    assert_eq!(texts(&dir, "1.read"), ["Yes, go."]);
    assert_eq!(texts(&dir, "2.stdin").len(), 1);
    assert!(!texts(&dir, "2.stdin")[0].contains("Yes, go."));
    assert_eq!(std::fs::read_to_string(dir.join("2.rest")).unwrap(), "");
}

/// An attempt that ends on a provider error before the session took every
/// owner message: the next gives those it did not take, and only those, and
/// again while they stay untaken.
#[test]
fn a_retried_attempt_gives_the_owner_messages_the_session_did_not_take() {
    let _serial = serial();
    let dir = fake();
    let error = "printf '%s\\n' '{\"type\":\"result\",\"subtype\":\"error\",\
         \"is_error\":true,\"api_error_status\":500,\"num_turns\":0,\
         \"result\":\"overloaded\",\"session_id\":\"s-1\"}'\n";
    script(
        &dir,
        1,
        &format!("m=$prompt\nreplay\nunasked\ntake\nreplay\n{error}"),
    );
    // Its session takes the retry's own text, then fails too.
    script(&dir, 2, &format!("m=$prompt\nreplay\nunasked\n{error}"));
    script(
        &dir,
        3,
        "m=$prompt\nreplay\nunasked\ntake\nreplay\nresult 'ok\\n\\nSTATUS: DONE'\n\
         cat > \"$d/3.rest\"\n",
    );
    let spec = Spec {
        owner_messages: vec!["Yes, go.".into(), "Not on Friday.".into()],
        ..spec(&dir)
    };
    let mut told = Vec::new();
    let done = harness::run(&spec, &Handle::default(), &mut |e| {
        if let harness::Event::Told(text) = e {
            told.push(text.clone());
        }
    });
    assert_eq!(done.retries, 2);
    assert_eq!(done.status, "DONE");
    assert_eq!(texts(&dir, "1.read"), ["Yes, go."]);
    let retry = harness::status::with_instruction(harness::RETRY_PROMPT);
    assert_eq!(texts(&dir, "3.stdin"), std::slice::from_ref(&retry));
    assert_eq!(texts(&dir, "3.read"), ["Not on Friday."]);
    assert_eq!(std::fs::read_to_string(dir.join("3.rest")).unwrap(), "");
    let again = format!("{retry}\n\nNot on Friday.");
    assert_eq!(told[1..], [again.clone(), again]);
}

/// A scratch dir with a stand-in `grok`. `--version` prints a version.
/// Attempt N writes its argv to `N.argv` and its whole standard input to
/// `N.stdin` (grok reads the prompt to its end), then runs `N.sh`, which has
/// `tool` (a shell call starts), `answered` (its result), `result <text>`,
/// `mark <name>` and `wait_for <name>` to hand.
fn fake_grok() -> PathBuf {
    let dir = hermetic::temp_path("harness-send-grok");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("grok");
    std::fs::write(
        &script,
        r#"#!/bin/sh
d="$(dirname "$0")"
if [ "$2" = "--version" ]; then echo "grok-stub"; exit 0; fi
n=$(( $(cat "$d/count" 2>/dev/null || echo 0) + 1 ))
echo $n > "$d/count"
printf '%s\n' "$@" > "$d/$n.argv"
cat > "$d/$n.stdin"
say() { printf '%s\n' "$1"; }
mark() { : > "$d/$1"; }
wait_for() { while [ ! -f "$d/$1" ]; do sleep 0.02; done; }
tool() { say '{"type":"tool_call","toolCallId":"t'$n'","toolName":"run_terminal_command","rawInput":{"command":"true"}}'; }
answered() { say '{"type":"tool_call_update","toolCallId":"t'$n'","status":"completed","content":[]}'; }
result() {
  printf '{"type":"text","data":"%s"}\n' "$1"
  say '{"type":"end","stopReason":"end_turn","sessionId":"c-1"}'
}
say '{"type":"available_commands"}'
[ -f "$d/$n.sh" ] && . "$d/$n.sh"
exit 0
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn grok_spec(dir: &Path) -> Spec {
    Spec {
        driver: Driver::Grok,
        program: dir.join("grok").display().to_string(),
        model: "grok-4.7".into(),
        ..spec(dir)
    }
}

/// Grok Build takes no message mid-run: one sent during a tool call is `held`
/// at once, and every message held is given, in order, in one more turn of
/// the same session, whose result is the run's.
#[test]
fn a_message_to_a_grok_run_is_held_and_given_in_one_more_turn() {
    let _serial = serial();
    let dir = fake_grok();
    script(
        &dir,
        1,
        "tool\nmark in-tool\nwait_for sent\nanswered\nresult 'first\\n\\nSTATUS: DONE'\n",
    );
    script(&dir, 2, "result 'second\\n\\nSTATUS: DONE'\n");
    let handle = Handle::default();
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let run = {
        let (s, h, told) = (
            grok_spec(&dir),
            handle.clone(),
            std::sync::Arc::clone(&told),
        );
        std::thread::spawn(move || {
            harness::run(&s, &h, &mut |e| {
                if let harness::Event::Told(text) = e {
                    told.lock().unwrap().push(text.clone());
                }
            })
        })
    };
    wait_for(&dir, "in-tool");
    assert_eq!(handle.send("one"), Sent::Held);
    assert_eq!(handle.send("two"), Sent::Held);
    mark(&dir, "sent");
    let done = run.join().unwrap();

    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "2"
    );
    let argv = std::fs::read_to_string(dir.join("2.argv")).unwrap();
    assert!(argv.ends_with("--resume\nc-1\n"), "{argv}");
    let held = harness::held_prompt(&["one".into(), "two".into()], true);
    assert_eq!(std::fs::read_to_string(dir.join("2.stdin")).unwrap(), held);
    assert_eq!(told.lock().unwrap().last(), Some(&held));
    assert_eq!(done.last.text, "second\n\nSTATUS: DONE");
    assert_eq!(done.status, "DONE");
    assert_eq!(done.retries, 0);
    assert_eq!(handle.send("after"), Sent::Ended);
}

/// A message to a Grok Build run that has ended is `ended`, and starts no turn.
#[test]
fn a_message_to_an_ended_grok_run_answers_ended() {
    let _serial = serial();
    let dir = fake_grok();
    script(&dir, 1, "result 'ok\\n\\nSTATUS: DONE'\n");
    let handle = Handle::default();
    let done = harness::run(&grok_spec(&dir), &handle, &mut |_| {});
    assert_eq!(done.status, "DONE");
    assert_eq!(handle.send("too late"), Sent::Ended);
    assert_eq!(
        std::fs::read_to_string(dir.join("count")).unwrap().trim(),
        "1"
    );
}

/// Grok Build takes one message: yard's text, then the owner's messages in
/// order, theirs last.
#[test]
fn a_grok_run_gets_the_owner_messages_last_in_its_one_message() {
    let _serial = serial();
    let dir = fake_grok();
    script(&dir, 1, "result 'ok\\n\\nSTATUS: DONE'\n");
    let spec = Spec {
        owner_messages: vec!["Yes, go.".into(), "Not on Friday.".into()],
        ..grok_spec(&dir)
    };
    let done = harness::run(&spec, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE");
    assert_eq!(
        std::fs::read_to_string(dir.join("1.stdin")).unwrap(),
        format!(
            "{}\n\nYes, go.\n\nNot on Friday.",
            harness::status::with_instruction("do it")
        )
    );
}

/// The real Claude Code holds each owner message as a user message of its
/// own, before the model's first tool call: read from the session's own
/// record, not the stream. Starts a model, so it runs only when asked, as
/// the test below.
#[test]
#[ignore = "starts a real model"]
fn live_claude_holds_each_owner_message_as_its_own_user_message() {
    let _serial = serial();
    let dir = std::fs::canonicalize(fake()).unwrap();
    let parts = [
        "This is yard's text. The owner's messages follow.",
        "Run `echo PELICAN` with your Bash tool, then reply with the word it printed.",
        "Also run `echo HERON` with your Bash tool, and reply with both words.",
    ];
    let spec = Spec {
        program: hermetic::opt_in("HARNESS_CLAUDE").unwrap_or_else(|| "claude".into()),
        model: hermetic::opt_in("HARNESS_MODEL").unwrap_or_else(|| "claude-opus-5-5".into()),
        prompt: parts[0].into(),
        owner_messages: parts[1..].iter().map(|p| p.to_string()).collect(),
        status: false,
        ..spec(&dir)
    };
    let done = harness::run(&spec, &Handle::default(), &mut |_| {});
    assert_eq!(done.status, "DONE", "{:?}", done.last.error);
    let text = &done.last.text;
    assert!(text.contains("PELICAN") && text.contains("HERON"), "{text}");

    let record = harness::claude::sessions_dir(&dir, &hermetic::opt_in)
        .unwrap()
        .join(format!("{}.jsonl", done.last.session_id.unwrap()));
    let mut held = Vec::new();
    let mut called = false;
    for line in std::fs::read_to_string(record).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        let content = &v["message"]["content"];
        if v["type"] == "assistant" {
            called = content
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["type"] == "tool_use"));
            if called {
                break;
            }
        } else if v["type"] == "user" {
            // One entry per user message, with all its text blocks.
            held.push(match content.as_str() {
                Some(text) => vec![text.to_string()],
                None => (content.as_array().unwrap().iter())
                    .map(|item| item["text"].as_str().unwrap_or_default().to_string())
                    .collect(),
            });
        }
    }
    assert!(called, "the model called no tool");
    assert_eq!(held, parts.map(|part| vec![part.to_string()]));
    eprintln!("harness {:?}, held {held:?}", done.last.version);
}

/// The run in harness.md's Evidence, repeated through the channel: the real
/// Claude Code, on the model the build list names first, is sent a message
/// while a tool call runs; the message is `sent`, and the model acts on it.
/// Starts a model, so it runs only when asked:
/// `cargo test -p harness --test suite send:: -- --ignored`. `HARNESS_CLAUDE` names
/// the program (default `claude`) and `HARNESS_MODEL` the model.
#[test]
#[ignore = "starts a real model"]
fn live_claude_reads_a_message_sent_during_a_tool_call() {
    let _serial = serial();
    let dir = fake();
    let started = dir.join("started");
    let spec = Spec {
        program: hermetic::opt_in("HARNESS_CLAUDE").unwrap_or_else(|| "claude".into()),
        model: hermetic::opt_in("HARNESS_MODEL").unwrap_or_else(|| "claude-opus-5-5".into()),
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
