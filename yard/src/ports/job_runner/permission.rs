//! A permission prompt put to the owner (`docs/design/harness.md`,
//! Amendment 2026-12-05, H12).
//!
//! An activation on Claude Code is started with yard's MCP server as its
//! permission prompt tool: `yard supervise --permission-mcp <socket>`, a
//! stdio server with one tool, [`TOOL`]. Each call it gets is one line on
//! the supervisor's `ask` socket in the job dir; the supervisor removes the
//! input's secrets, holds the run's idle windows, and runs `yard activation
//! permission ask` with the activation's token, which waits for the owner's answer.
//! The answer goes back as one text block of JSON: `allow` with the input
//! the session asked for, unchanged, or `deny` with the ruled message.
//!
//! A lane job gets no prompt tool: its order carries no `permission`.

use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::supervise;
use crate::session_log::{self, Redactor};

/// The socket in the job dir the MCP server reaches the supervisor by.
pub const ASK: &str = "ask";
/// The prompt tool's name, as `--permission-prompt-tool` takes it.
pub const TOOL: &str = "mcp__yard__permission";
/// How many bytes of the model's last text the owner is shown as its
/// reason.
pub const REASON_BYTES: usize = 300;
/// What the MCP client's timeout adds to the owner's wait, so the wait
/// ends by yard's answer and never by the call failing.
pub const MARGIN: Duration = Duration::from_secs(60);
/// Past the owner's wait, how long the supervisor lets the ask command run
/// before it gives up on it and answers for itself. Under [`MARGIN`], so the
/// answer reaches the MCP client before its timeout. The wait is counted
/// from the stored request's deadline once the ask command says it stored
/// one ([`STORED`]), and from its launch until then.
pub const CUTOFF: Duration = Duration::from_secs(30);
/// The line `yard activation permission ask` prints on stderr once `yardd`
/// has stored the request, followed by the owner's wait in milliseconds, so
/// the supervisor counts its cutoff from the stored deadline and not from
/// the command's launch.
pub const STORED: &str = "yard-permission-stored";

/// What an activation's order says about permission prompts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionOrder {
    /// `[owner] permission_wait_secs`.
    pub wait_secs: u64,
    /// The command that puts a request to the owner, request on stdin.
    /// Absent: `<this yard> activation permission ask --json`. Tests set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Vec<String>>,
}

/// The ruled message for a request with no answer (D-283-1, 1). `why`
/// replaces the first sentence: a request over the limit, or one that
/// could not be put to the owner.
pub fn expired_message(wait_secs: u64, why: Option<&str>) -> String {
    let first = match why {
        Some(why) => why.to_string(),
        None => format!("The owner has not answered in {}.", duration(wait_secs)),
    };
    format!(
        "{first} This is not a refusal. Do not retry it in this session, in this form or \
         another; say what you could not do. It may be asked again in a later session."
    )
}

/// The sentence a request over `[owner] permission_open` gets (D-283-1, 2).
pub const OVER_LIMIT: &str = "Too many requests are waiting for the owner; try again later.";

/// The sentence a request `yardd` never took gets.
pub const UNREACHED: &str = "The request could not be put to the owner.";

/// The ruled message for the owner's deny.
pub fn denied_message(note: Option<&str>) -> String {
    let note = note
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .map(|note| format!(": {note}"))
        .unwrap_or_default();
    format!(
        "Denied by the owner{note}. Do not retry this action in another form or in parts. Say \
         what you could not do."
    )
}

fn duration(secs: u64) -> String {
    match (secs % 60, secs / 60) {
        (0, 1) => "1 minute".to_string(),
        (0, minutes) => format!("{minutes} minutes"),
        (_, _) if secs == 1 => "1 second".to_string(),
        _ => format!("{secs} seconds"),
    }
}

/// The prompt tool a run is started with: yard's MCP server, run as this
/// binary, reaching the supervisor on `socket`.
pub fn prompt_tool(exe: &Path, socket: &Path, wait_secs: u64) -> harness::PromptTool {
    let config = json!({"mcpServers": {"yard": {
        "type": "stdio",
        "command": exe,
        "args": ["supervise", "--permission-mcp", socket],
    }}});
    harness::PromptTool {
        mcp_config: config.to_string(),
        name: TOOL.to_string(),
        timeout: Duration::from_secs(wait_secs) + MARGIN,
    }
}

/// What the supervisor answers a prompt with.
pub struct Asker {
    pub dir: PathBuf,
    pub order: PermissionOrder,
    pub redactor: Redactor,
    pub handle: harness::Handle,
    /// The model's last text, as the run's events show it.
    pub reason: Arc<Mutex<String>>,
    /// Past the owner's wait, how long the ask command may run: [`CUTOFF`].
    pub cutoff: Duration,
}

impl Asker {
    /// The answer to one call of the prompt tool: its arguments, as the
    /// harness gives them.
    pub fn answer(&self, arguments: &Value) -> Value {
        let input = arguments.get("input").cloned().unwrap_or(json!({}));
        let deny = |message: String| json!({"behavior": "deny", "message": message});
        let wait = self.order.wait_secs;
        let raw = input.to_string();
        let (shown, removed) = self.redactor.remove(&raw);
        let reason = self
            .reason
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (reason, _) = self.redactor.remove(&reason);
        let request = json!({
            "tool": arguments.get("tool_name").and_then(Value::as_str).unwrap_or(""),
            "input": shown,
            "removed": removed,
            "reason": session_log::cut_bytes(&reason, REASON_BYTES),
            "session": fs::read_to_string(self.dir.join(super::builtin::SESSION))
                .ok()
                .map(|id| id.trim().to_string()),
            "input_hash": crate::service::actor::hash(&raw),
        });
        // The wait on the owner is not idleness.
        let _hold = self.handle.hold();
        let answered = match self.ask(&request.to_string()) {
            Ok(answered) => answered,
            Err(error) => {
                let note =
                    format!("yard: a permission request was not put to the owner: {error}\n");
                let _ = supervise::append(&self.dir.join("supervise.log"), &note);
                return deny(expired_message(wait, Some(UNREACHED)));
            }
        };
        match answered["state"].as_str() {
            Some("allowed") => json!({"behavior": "allow", "updatedInput": input}),
            Some("denied") => deny(denied_message(answered["note"].as_str())),
            Some("over_limit") => deny(expired_message(wait, Some(OVER_LIMIT))),
            _ => deny(expired_message(wait, None)),
        }
    }

    /// The ask command for the supervisor at `exe`. The supervisor is
    /// `yardd supervise` when yardd launched it, and `activation permission
    /// ask` is a command of the `yard` CLI beside it.
    fn command(&self, exe: &Path) -> Vec<String> {
        match &self.order.ask {
            Some(command) => command.clone(),
            None => vec![
                crate::ports::git::live::cli_binary(exe)
                    .display()
                    .to_string(),
                "activation".into(),
                "permission".into(),
                "ask".into(),
                "--json".into(),
            ],
        }
    }

    /// Run the ask command with `request` on stdin, and read the JSON it
    /// prints.
    fn ask(&self, request: &str) -> io::Result<Value> {
        let command = self.command(&std::env::current_exe()?);
        let (program, args) = command
            .split_first()
            .ok_or_else(|| io::Error::other("the ask command is empty"))?;
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so the cutoff ends what it started too.
            .process_group(0)
            .spawn()?;
        let pid = child.id() as libc::pid_t;
        // Every wait on the command is on a thread: a command that never
        // returns, or never reads its stdin, is ended at the cutoff and not
        // waited on. A write that fails is the command's exit to report.
        if let Some(mut stdin) = child.stdin.take() {
            let request = request.to_string();
            thread::spawn(move || {
                let _ = stdin.write_all(request.as_bytes());
            });
        }
        let (progress, events) = mpsc::channel();
        let stderr = child.stderr.take();
        let stored = progress.clone();
        let stderr = thread::spawn(move || {
            let mut text = String::new();
            for line in BufReader::new(stderr?).lines().map_while(Result::ok) {
                match line.strip_prefix(STORED).map(|ms| ms.trim().parse::<u64>()) {
                    Some(Ok(ms)) => {
                        let _ = stored.send(Progress::Stored(Duration::from_millis(ms)));
                    }
                    _ => {
                        text.push_str(&line);
                        text.push('\n');
                    }
                }
            }
            Some(text)
        });
        thread::spawn(move || {
            let mut out = Vec::new();
            let read = match child.stdout.take() {
                Some(mut stdout) => io::Read::read_to_end(&mut stdout, &mut out).map(|_| ()),
                None => Ok(()),
            };
            let done = read.and_then(|()| child.wait()).map(|status| {
                let text = stderr.join().ok().flatten().unwrap_or_default();
                (status, out, text)
            });
            let _ = progress.send(Progress::Done(done));
        });
        // Until the request is stored, the owner's wait is still to come.
        let mut deadline = Instant::now() + Duration::from_secs(self.order.wait_secs) + self.cutoff;
        let (status, out, text) = loop {
            match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Progress::Stored(wait)) => deadline = Instant::now() + wait + self.cutoff,
                Ok(Progress::Done(done)) => break done?,
                Err(_) => {
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                    return Err(io::Error::other(format!(
                        "the ask command did not return by its cutoff of {}s past the owner's wait",
                        self.cutoff.as_secs()
                    )));
                }
            }
        };
        if !status.success() {
            return Err(io::Error::other(format!("{status} {}", text.trim())));
        }
        serde_json::from_slice(&out).map_err(io::Error::other)
    }
}

/// What the threads that watch the ask command report.
enum Progress {
    /// `yardd` stored the request, with this wait on the owner.
    Stored(Duration),
    /// The command ended: its status, stdout and stderr.
    Done(io::Result<(std::process::ExitStatus, Vec<u8>, String)>),
}

/// Listen on the job dir's [`ASK`] socket for the run's life: each
/// connection is one call, answered on its own thread, since a session may
/// have several waiting at once. An error when the socket cannot be made,
/// such as a job dir whose path is past the platform's limit for one: a run
/// that was to put its prompts to the owner does not start without a way to.
pub fn listen(asker: Asker) -> io::Result<PathBuf> {
    let path = asker.dir.join(ASK);
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "no permission prompt socket at {}: {error}; the activation is not started \
                 without a way to ask the owner",
                path.display()
            ),
        )
    })?;
    let asker = Arc::new(asker);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let asker = Arc::clone(&asker);
            thread::spawn(move || {
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() {
                    return;
                }
                let arguments = serde_json::from_str(&line).unwrap_or(json!({}));
                let _ = writeln!(&stream, "{}", asker.answer(&arguments));
            });
        }
    });
    Ok(path)
}

/// `yard supervise --permission-mcp <socket>`: the MCP server on stdio.
/// Each `tools/call` is answered on its own thread; at the end of stdin the
/// calls still waiting are answered before it exits.
pub fn serve_mcp(socket: &Path) -> i32 {
    let out = Arc::new(Mutex::new(io::stdout()));
    let reply = |out: &Mutex<io::Stdout>, message: Value| {
        let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(out, "{message}");
        let _ = out.flush();
    };
    let mut calls = Vec::new();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        // A notification has no id and gets no answer.
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let result = match message["method"].as_str().unwrap_or("") {
            "initialize" => json!({
                "protocolVersion": message["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or("2024-11-05"),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "yard", "version": env!("CARGO_PKG_VERSION")},
            }),
            "ping" => json!({}),
            "tools/list" => json!({"tools": [{
                "name": "permission",
                "description": "Puts a tool call the session asked for to the owner.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "tool_name": {"type": "string"},
                        "input": {"type": "object"},
                        "tool_use_id": {"type": "string"},
                    },
                    "required": ["tool_name", "input"],
                },
            }]}),
            "tools/call" => {
                let arguments = message["params"]["arguments"].clone();
                let (out, socket) = (Arc::clone(&out), socket.to_path_buf());
                calls.push(thread::spawn(move || {
                    let answer = ask_supervisor(&socket, &arguments);
                    let result = json!({"content": [{"type": "text", "text": answer}]});
                    reply(&out, json!({"jsonrpc": "2.0", "id": id, "result": result}));
                }));
                continue;
            }
            method => {
                let error = json!({"code": -32601, "message": format!("no method {method}")});
                reply(&out, json!({"jsonrpc": "2.0", "id": id, "error": error}));
                continue;
            }
        };
        reply(&out, json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }
    for call in calls {
        let _ = call.join();
    }
    0
}

/// One call's answer from the supervisor, as text. A supervisor that
/// cannot be reached is a deny with the unreached wording, never an error
/// the harness would retry.
fn ask_supervisor(socket: &Path, arguments: &Value) -> String {
    let asked = UnixStream::connect(socket).and_then(|stream| {
        writeln!(&stream, "{arguments}")?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        match line.trim() {
            "" => Err(io::Error::other("no answer")),
            line => Ok(line.to_string()),
        }
    });
    asked.unwrap_or_else(|_| {
        let message = format!(
            "{UNREACHED} This is not a refusal. Do not retry it in this session, in this form or \
             another; say what you could not do. It may be asked again in a later session."
        );
        json!({"behavior": "deny", "message": message}).to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ruled_texts() {
        assert_eq!(
            expired_message(600, None),
            "The owner has not answered in 10 minutes. This is not a refusal. Do not retry it \
             in this session, in this form or another; say what you could not do. It may be \
             asked again in a later session."
        );
        assert!(expired_message(60, None).starts_with("The owner has not answered in 1 minute."));
        assert!(expired_message(90, None).starts_with("The owner has not answered in 90 seconds."));
        assert_eq!(
            expired_message(600, Some(OVER_LIMIT)),
            "Too many requests are waiting for the owner; try again later. This is not a \
             refusal. Do not retry it in this session, in this form or another; say what you \
             could not do. It may be asked again in a later session."
        );
        assert_eq!(
            denied_message(Some("not on main")),
            "Denied by the owner: not on main. Do not retry this action in another form or in \
             parts. Say what you could not do."
        );
        assert_eq!(
            denied_message(None),
            "Denied by the owner. Do not retry this action in another form or in parts. Say \
             what you could not do."
        );
    }

    /// The MCP client's timeout is above the owner's wait.
    #[test]
    fn the_tool_timeout_is_above_the_wait() {
        let tool = prompt_tool(Path::new("/bin/yard"), Path::new("/j/ask"), 600);
        assert!(tool.timeout > Duration::from_secs(600));
        assert_eq!(tool.env().1, "660000");
        assert_eq!(tool.name, TOOL);
        let config: Value = serde_json::from_str(&tool.mcp_config).unwrap();
        assert_eq!(
            config["mcpServers"]["yard"]["args"],
            json!(["supervise", "--permission-mcp", "/j/ask"])
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "yard-perm-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn asker(dir: &Path, script: &str, cutoff: Duration) -> Asker {
        let ask = dir.join("ask.sh");
        fs::write(&ask, script).unwrap();
        Asker {
            dir: dir.to_path_buf(),
            order: PermissionOrder {
                // No wait to come: the cutoff is the whole deadline until
                // the command says it stored the request.
                wait_secs: 0,
                ask: Some(vec!["sh".to_string(), ask.display().to_string()]),
            },
            redactor: Redactor::new(&session_log::LogRules::default(), Vec::new(), None).unwrap(),
            handle: harness::Handle::default(),
            reason: Arc::new(Mutex::new(String::new())),
            cutoff,
        }
    }

    /// The run's idle windows are held for as long as the ask command
    /// waits on the owner, and not after. The ask command is parked on a
    /// file the test writes, so nothing here measures time.
    #[test]
    fn the_wait_on_the_owner_holds_the_idle_windows_until_it_is_answered() {
        let dir = scratch("hold");
        let asker = asker(
            &dir,
            &format!(
                "cat > /dev/null\ntouch {0}/asking\n\
                 while [ ! -e {0}/release ]; do sleep 0.05; done\n\
                 echo '{{\"state\":\"allowed\"}}'\n",
                dir.display()
            ),
            Duration::from_secs(120),
        );
        assert!(!asker.handle.held());
        let handle = asker.handle.clone();
        let answer =
            thread::spawn(move || asker.answer(&json!({"tool_name": "Bash", "input": {}})));
        while !dir.join("asking").exists() {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(handle.held(), "the wait on the owner is not held");
        fs::write(dir.join("release"), "").unwrap();
        let answer = answer.join().unwrap();
        assert_eq!(answer["behavior"], "allow");
        assert!(!handle.held(), "the hold outlived the wait");
    }

    /// An ask command that never returns is ended at its cutoff and the
    /// session is told the owner has not answered, which is a deny, in time
    /// for the MCP client.
    #[test]
    fn an_ask_command_that_never_returns_is_denied_at_the_cutoff() {
        let dir = scratch("cutoff");
        let asker = asker(
            &dir,
            "cat > /dev/null\nwhile true; do sleep 0.05; done\n",
            Duration::from_millis(300),
        );
        let answer = asker.answer(&json!({"tool_name": "Bash", "input": {}}));
        assert_eq!(answer["behavior"], "deny");
        assert_eq!(answer["message"], expired_message(0, Some(UNREACHED)));
        assert!(!asker.handle.held());
        let log = fs::read_to_string(dir.join("supervise.log")).unwrap();
        assert!(log.contains("did not return"), "{log}");
    }

    /// The cutoff counts from the stored request's deadline: the command
    /// stores the request late, and an allow after the launch-based cutoff
    /// but before the stored deadline still reaches the session.
    #[test]
    fn the_cutoff_counts_from_the_stored_deadline() {
        let dir = scratch("stored");
        let asker = asker(
            &dir,
            &format!(
                "cat > /dev/null\nsleep 0.1\necho '{STORED} 2000' >&2\nsleep 0.7\n\
                 echo '{{\"state\":\"allowed\"}}'\n"
            ),
            Duration::from_millis(300),
        );
        let answer = asker.answer(&json!({"tool_name": "Bash", "input": {}}));
        assert_eq!(answer["behavior"], "allow", "{answer}");
    }

    /// A command that never reads a large input is ended at the cutoff, and
    /// the supervisor does not block writing it.
    #[test]
    fn a_command_that_never_reads_its_stdin_is_denied_at_the_cutoff() {
        let dir = scratch("stdin");
        let asker = asker(
            &dir,
            "while true; do sleep 0.05; done\n",
            Duration::from_millis(300),
        );
        let big = "x".repeat(4 << 20);
        let answer = asker.answer(&json!({"tool_name": "Bash", "input": {"command": big}}));
        assert_eq!(answer["behavior"], "deny");
        assert!(!asker.handle.held());
    }

    /// Without an ask command in the order, the supervisor that yardd runs
    /// asks through the `yard` CLI beside it.
    #[test]
    fn the_default_ask_command_is_the_yard_cli_beside_yardd() {
        let dir = scratch("default");
        let mut asker = asker(&dir, "", Duration::from_secs(1));
        asker.order.ask = None;
        let expect = |exe: &str| {
            vec![
                exe.to_string(),
                "activation".into(),
                "permission".into(),
                "ask".into(),
                "--json".into(),
            ]
        };
        assert_eq!(
            asker.command(Path::new("/opt/bin/yardd")),
            expect("/opt/bin/yard")
        );
        assert_eq!(
            asker.command(Path::new("/opt/bin/yard")),
            expect("/opt/bin/yard")
        );
    }

    /// A job dir too deep for a socket path is an error, so the activation
    /// does not start with no way to ask the owner.
    #[test]
    fn a_socket_that_cannot_be_bound_is_an_error() {
        let mut dir = scratch("deep");
        for _ in 0..4 {
            dir = dir.join("a".repeat(40));
        }
        fs::create_dir_all(&dir).unwrap();
        let error = listen(asker(&dir, "", Duration::from_secs(1))).unwrap_err();
        assert!(
            error.to_string().contains("no permission prompt socket"),
            "{error}"
        );
        assert!(!dir.join(ASK).exists());
    }
}
