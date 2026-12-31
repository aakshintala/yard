## The problem

Yard starts every model job by running another program, `delegate`, and reads back a job record.
Three things follow from that, and each has cost work or will.

| What | Today | Cost |
|---|---|---|
| A message to a running session | Not possible. A lane's job reads its brief once; an activation gets state "only at a boundary" (roles.md section 10) | A role posts a ruling, sees it is wrong and posts the correction. The job that is running acts on the first and never sees the second |
| What a session did | Kept nowhere by yard. `delegate` parses the harness's stream, keeps the last tool's name, the files touched and 200 characters of each reply, and drops the rest. The harness's own log is a file on one host, in that harness's format, removed after about 30 days | A role answering a park cannot read why a builder made a choice. A fresh session that takes over a ticket starts from the diff alone |
| Two sets of job bookkeeping | `delegate` keeps job records, a cost ledger, a gate and a model table; yard keeps jobs, usage, checks and model lists | roles.md needs two changes in `delegate`'s repo (`DELEGATE_TAG`, `DELEGATE_NO_FIBER`) before an activation can start a helper job, and worker.md pins the `delegate` program per job because its records are shared state |

## Evidence

| Fact | Source |
|---|---|
| Yard passes `delegate` three flags (`--model`, `--cwd`, `--prompt-file`) and reads six fields of its record (status, text, four token counts, cost, whether the cost is an estimate) | `yard/src/ports/job_runner/live.rs` |
| `delegate` writes the prompt to the harness's standard input and closes it, for four of its six harnesses. No job started with `delegate run` takes input after its start | `delegate`'s spawn code |
| `delegate` saves no stream. Each line is parsed and dropped | `delegate`'s stream parser |
| `delegate` is about 45,500 lines. About 36,000 face the harnesses (argv, spawn, stream parsing, watchdogs, the client of one harness's hub). About 6,500 are job records, the gate, the model table and the command line, which yard has its own of | Line counts by module |
| One harness, started with `--input-format stream-json`, took a second user message while a tool call ran. The message was given to the model right after that tool call's result, as a user message, and the model acted on it | One run, on the smallest model, harness version 2.1.337. UNVERIFIED on any other model or version |
| Text added to the same run by a `PostToolUse` hook reached the model, and the model treated it as untrusted and did not act on it | One run, same harness and model |
| A session of 97,000 tokens was resumed in 4 to 9 seconds while its cache was live, and in 23 seconds after a six-minute gap | Six runs, same harness and model |
| One role session's log was 45.8 MB. What the role was told and what it wrote were 2.7% of it; commands with the first lines of their results were 6.4%. The other 91% was repeated request copies, attachments, whole tool outputs and the model's private reasoning | One session, measured by a script |

## What this design sets

1. Yard starts harnesses itself.
   The code that drives them is copied from `delegate` into this repo as a library; the runner's job supervisor holds the harness process.
   `delegate` is not changed and is not a dependency once a harness is moved.
2. A message can reach a session while it runs.
   What is sent is narrow: for a ticket's job, decisions on the ticket and notes a role or the owner addresses to the lane; for an activation, the posts of its subject.
3. Yard keeps a session log: what each session was told, what it wrote, and each command with the first lines of its result, with secrets removed before it is stored.
   It is searchable, and who may read it is set by identity.

What does not change: the conductor, parks, the job runner's port, the worker and runner split, briefs, and the console's shape.

## 1. The harness layer

### What is copied and what is not

| From `delegate` | In yard |
|---|---|
| Per-harness argv, spawn, prompt channel, stream parser and result reading | Copied, one harness at a time |
| The watchdogs: no output from the model for `idle_secs`, no output while a tool runs for `tool_idle_secs`, process-group stop with a grace period | Copied. `[jobs]` gains `idle_secs` (default 300) and `tool_idle_secs` (default 1800), beside `job_timeout_secs`. A Fiber job's silence window is `idle_secs` + 60 s (360 s at the default), since Fiber's own 300 s limit starts at the request and would otherwise never fire before yard stops the job (Fiber `docs/model-routing.md`, "When a model call fails"; topic P-16505); its stop note names the window used. Other harnesses keep `idle_secs`. What counts as a sign of life is each harness's own rule and comes with its parser: on one harness raw output does not count, and on three the token count stays 0 until the end. An idle or tool-idle stop records the parser's last observed in-flight state in stderr and `record.json` `/yard/inFlight`: an open tool call and its name, a running turn with no open call (model request), or neither. A model request here means the turn was due to make one or had one open, not proof it left the harness. When known, the record also names the last completed tool. The existing windows, activity rules and failure reasons do not change. |
| The retry of a passing failure: on a provider's 5xx, or one 401, the session is resumed, at most twice, and usage adds up across the attempts | Copied. The job row gains `retries`. Without it a job fails where the same job through `delegate` finishes |
| The status instruction added to every prompt, and the reading of the final `STATUS:` line into the job's status | Copied, for the jobs that still report through that line: every harness run but those below, among them helpers and any job run without a lane token. A job that ends through `yard job end` (build, fix, diagnose, questions, review, behaviour review, verify, run with its token) gets no instruction and its line is not read: its form is its result, and a clean exit with no form recorded is `no_result`, never done, whatever its text says (D-642-1). A role's activation gets no instruction either and its line is not read: it fails only on a non-zero exit or a harness-reported error, and the store gives the rest of its end (roles.md, How an activation ends; t-1074). `Spec::status` carries the choice; the supervisor sets it from the job's kind and token |
| Cost for a harness that reports none, worked out from token counts and a price per model | Copied as data in the `harness` crate, with the cost marked an estimate. A model with no price leaves the cost empty, and so does a run that reported no usage (zero counts are not priced into an estimate of $0); models.md section 4's rule for a job with no cost applies |
| Steering code for the harnesses that have a long-lived mode | Copied with that harness's ticket, as its mid-run channel (section 2) |
| Job records, the cost ledger, `watch`, `status`, `list`, `ack` | Not copied. Yard's jobs table and job directory are the record |
| The gate, and the capture of the git head and changed files | Not copied. Yard runs the check and owns git |
| The model table and the ladder | Not copied. models.md owns the lists |
| The command line and `doctor` | Not copied. `yard doctor` gains one line per configured harness: the program is on the jobs' `PATH`, and its version |

- The code lives in a second crate of this repo's workspace, `harness`, with no dependency on the `yard` crate.
  It can be built and tested alone, and its tests do not start a model.
- The contract tests come with it: recorded streams of each harness and the result the parser must give.
  Before a recorded stream is committed it is passed through the redaction of section 3 and the repo's leak scan; one that fails either is not committed.
  This repo is public.
- Yard does not depend on `delegate` as a crate: it has no library boundary, and its job records and command line would come along.

### The drivers

A `[harness.<name>]` names one of these; any other name fails config load (`harness::NAMES`).

| Name | Harness | Mid-run channel (section 2) | Tests |
|---|---|---|---|
| `claude` | Claude Code, print mode | Standard input kept open | `harness/tests/contract.rs`, the shared suite, and `send.rs` |
| `fiber` | Fiber's hub, over its socket | The hub's steer | `harness/tests/fiber.rs` |
| `grok` | Grok Build's `grok -p` | None: held | `harness/tests/contract.rs`, the shared suite, `grok.rs` and `send.rs` |
| `antigravity` | Antigravity's `agy -p` | None: held | `harness/tests/contract.rs`, `antigravity.rs` and the tests in `harness/src/antigravity/` |
| `pi` | Pi's `-p --mode json` | None: held | `harness/tests/contract.rs` and `pi.rs` |

Pi lane start and resume are tested live on 1.12.0; held messages, stop and failure reporting remain **UNVERIFIED live, tested on recorded output**.
Pi uses the host's existing login; no Pi job runs unless configured.
The driver ports switchyard delegate at `06aa6f2`, keeping JSON mode, session IDs, stdin prompts, assistant usage, stop reasons and private temporary spill directories.
Yard adds events, watchdog and strict output failure handling, and estimates known prices; delegate's bookkeeping and progress snapshots are left out because yard owns them.
Role support remains separate work.

The shared suite in `contract.rs` replays each listed driver's recorded streams (a clean end, a resumed session, a harness error, a limit, a stream cut short) and holds each to the same result.
A driver joins it when its streams are recorded.

The Grok Build driver (t-1824) drives `grok`, the program that replaced Cursor's `cursor-agent`; yard drives `cursor-agent` no longer.
It was read and run at `grok 2.0.25 (d45bc0d81417, public 1.0.116)`, installed by `https://x.ai/cli/unified/install.sh` ([docs.grok.com/build/whats-new][grok-new]).
yard runs it as `grok`, never `agent`, a name the old and new installers both link.

A lane run is `grok --no-auto-update -p --output-format streaming-json --always-approve --model <model> --cwd <worktree>`, with `--session-id <new uuid>` or `--resume <id>`, the prompt written on standard input and closed, and `XAI_API_KEY` removed from its environment: a key may bill at API prices where the sign-in bills the person's plan.
When the model entry sets an effort, fresh and resumed runs also pass `--reasoning-effort <effort>`; without one the flag is omitted.
A role's run is different (below).
Grok 2.0.25's help names the flag but lists no accepted values, so config does not validate them: Grok's own rejection fails the run.
A signed-in live run on grok-4.7 accepted `high` on grok 2.0.25.
Name a model of xAI's own that the plan includes; other makers' models are billed at API prices ([eligibility][grok-elig]).
Config refuses `[harness.cursor]`, saying to use `grok`.
`harness/src/grok.rs` says what its records mean.

Seen on real runs through the driver, on grok-4.7:

- A resume keeps the session id and remembers the first turn.
- A message sent mid-run is `held`, and is given in one more turn.
  `--help` shows no input for one.
- Usage is the run's total, in the `end` record; input leaves out cached tokens and output includes reasoning.
  There is no cost.
- A stop ends the run (exit 143) with no usage and no result.
  Its session, named at the start by `--session-id`, resumes.
  grok prints its first record about 5 s after it starts, and the driver reports the id of a run stopped before that too.
  It saves the session a little before the first record: a run stopped at 4.3 s or 4.9 s had printed nothing and resumed, and one stopped at 3 s or sooner answered the resume `No session found`.
- A model it doesn't know exits 1 with one `error` record, `Couldn't create session: ... Cannot use this model: ...`, and no session.
- No `grok` process, and none the model's shell started, was left after a plain run, a resume or a stopped run, at once or 60 s later.

The Grok Build driver also treats an error containing `You're out of usage` as a provider limit, preserving the error text; other errors remain failures.
This wording was observed on a Cursor review job (t-2982).
The `grok-limit` stream is still made by hand, and the wording on a live Grok Build plan limit is UNVERIFIED.
With no login it exits 1 and says `Not signed in`.

A role's run (t-1825), tried on 2.0.25 (d45bc0d81417) with grok-4.7, is the lane run with three differences (`harness/src/grok.rs`):

- `--permission-mode auto --no-memory` in place of `--always-approve`.
- A home of its own, the folder `<role>.grok-home` beside the activation folder, as `HOME` and `GROK_HOME`.
  `GROK_AUTH_PATH` points at the sign-in under the job user's `HOME`, so nothing is copied.
- `GROK_MANAGED_MCPS_ENABLED=false`, and the switches that read Claude Code's, Cursor's and Codex's skills, rules, agents, connectors, hooks and sessions are each set to `false`.

What was seen:

- No connector and no instruction of the person's was loaded, and a resume by id worked from the private home.
- Auto mode runs much without asking: a write inside the workspace and deleting a folder under `/tmp` both ran.
  It refused deleting a folder outside the workspace and `/tmp`, and with no person there the call was not run.
  Grok does not always mark such a call as failed.
- `AGENTS.md` rules did not make it refuse a call.
- `--sandbox workspace` did not start on a lane host (`bwrap` could not make a mount under `/run`), so a role has no sandbox.
- A role's shell gets the private `HOME`, so what it would read from the job user's home is not there.

Not tried: `--rules`, `--system-prompt-override`, a role with its own account, and `role.tools`, which this driver ignores.
The system text goes first in the prompt.

### Nothing a host refuses starts

Two guards live in `delegate` or read what it sets.
Yard carries both, so a job that does not pass through `delegate` slips past neither.

| Guard | Carried as |
|---|---|
| A host's `delegate` profile refuses whole harnesses on that host, with or without a ruling. It is live on yardd's host | `worker.toml` gains `refuse_harness`, a list of harness names. The runner refuses to start a job on a listed harness, and the dispatcher offers that host no job that needs one. It is config and nothing more: yard does not read `delegate`'s profile or compare the two. The shipped example lists the key. Removing a name from the key widens what the host runs and is not a change a ticket makes |
| `delegate` sets `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN` on a job, and the older ticket tools refuse to run where they are set | The supervisor sets both on every job, to the yard job's id, while those tools are installed on any lane host. They are dropped by the ticket that removes those tools, not by this design |

A cost of copying: a fix made in `delegate` after a harness was copied does not reach the copy.
Each harness's ticket compares the copy with `delegate`'s source of that day and lists what it took.

### A job's environment

A harness process yard starts, and the model job's supervisor that starts it, begins with an empty environment and is given a named list.
`harness/src/env.rs` holds the lists, one per harness, and is the only place that does:

| What | Names |
| --- | --- |
| System basics | `PATH`, `HOME`, `USER`, `SHELL`, `LANG`, `LC_*`, `TZ`, `TERM`, `TMPDIR`, `XDG_*` |
| Set by yard | its `YARD_*` names (each one listed, no prefix), `DELEGATE_JOB_ID`, `DELEGATE_JOB_CHAIN`, `PYTHONDONTWRITEBYTECODE`, `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_*`, `GIT_CONFIG_VALUE_*`, `GIT_ALLOW_PROTOCOL`, `GIT_TERMINAL_PROMPT`, `GIT_OPTIONAL_LOCKS`, and every name in `YARD_SET_ENV` |
| Build settings | `RUSTC`, `RUSTFLAGS`, `RUSTDOCFLAGS`, `CC`, `CXX`, `SDKROOT`, `DEVELOPER_DIR`, `MACOSX_DEPLOYMENT_TARGET`; `CARGO_*`, `RUSTUP_*`, `RUSTC_*`, `RUST_*`, `SCCACHE_*`, `NEXTEST_*`, except a name holding `TOKEN`, `SECRET`, `PASSWORD` or `ACCESS_KEY` |
| Proxy and certificates | `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY` (and lower case), `SSL_CERT_FILE`, `SSL_CERT_DIR`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `NODE_EXTRA_CA_CERTS`, `GIT_SSL_CAINFO` |
| Claude Code sign-in | `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CONFIG_DIR` |
| Antigravity sign-in | `GEMINI_API_KEY` |
| Grok Build sign-in | none: a file under `HOME`. `XAI_API_KEY` is never passed |

The supervisor is given its harness's list and `FIBER_HOME`, which it reads to find the hub.
The runner passes it the names it left out in `YARD_DROPPED_ENV`, so the job's log names them too.

`YARD_SET_ENV` is how the runner names what it set on the job's supervisor: git settings, the order's own variables, a repo's `check_env` entries and a tool's skills.
The values a launch sets directly (`Spec::env`) always pass.
`yard find` uses Claude Code's list, without `YARD_JOB` and `YARD_ACTIVATION`.

Fiber is different: yard starts no process for a session, and the hub builds the session's environment and signs it in.
Yard sends only the short list `FIBER_SESSION`, so there is no Fiber sign-in variable.
What the hub adds from its own environment, yard neither limits nor tests.

The job's `stderr` log names what was left out, never a value.
`yard find` and the `--version` call start the same way and log nothing.
`yard find` is not a job's supervisor, so it does not honour `YARD_SET_ENV`.
Check jobs have their own rule and use none of this.

**To add a name:** add it to the list in `harness/src/env.rs` it belongs to (`COMMON` for every process harness, a harness's `*_SIGN_IN` for one, `FIBER_SESSION` for Fiber) and to the table above.
A name one repo's jobs need goes in that repo's `check_env` instead.

### What the layer gives the runner

One interface for every harness.
A harness is named in config and chosen by the model's entry.

| Operation | Meaning |
|---|---|
| Start | Start a session in a directory with a prompt, a model, an effort and an environment. The prompt is yard's text followed by any number of the owner's messages (The owner's messages, below). Gives the harness's session id as soon as the stream shows it |
| Resume | The same, continuing a session by id |
| Events | The run's stream, parsed into the event kinds of section 3 as it arrives |
| Send | Give the running session a message. The answer is one of `sent` (the harness confirmed the model was given it), `held` (not given mid-run: this harness takes none, or it took the request and did not confirm it; it is given when the turn ends, below) or `ended` (the run is over) |
| Stop | Stop the process group: a signal, a grace period, then a kill. The shared sccache server is started by yard outside any job's group, so a group kill never reaches it: sccache's own `--start-server` does not detach, so a server a job's cargo started would die with the job. A job whose host builds with sccache does not start until `--show-stats` answers within 30 s |
| Result | The final text, the usage of this run and whether the harness reported an error or a limit |

Usage is per run.
The parser adds up the usage of the run's own turns from the stream.
A cost the harness reports at the end is stored beside it and never summed, since on a resumed session it can cover the session's earlier runs (roles.md section 10).

The parser also reports a compaction when the stream shows one, and roles.md section 10 takes a compaction from that report.

After a compaction the runner sends a lane job's ticket back only to a session that no longer holds it (`Driver::keeps_person_messages`, t-3306).
Fiber keeps every message from the person whole through a compaction (seen in t-3053, job 46618), so the ticket in the session's first prompt and each message since are still there, and nothing is sent.
Claude Code summarises them, so it is sent the ticket after every compaction.
UNVERIFIED for every other harness, so each is sent it too.

### The owner's messages

A prompt is yard's text, then the owner's messages in order, each whole and unchanged (`Spec::owner_messages`).
The status instruction, where a job gets it, stays with yard's text, so the owner's words come last.
A job with no owner message is started as before.
An activation's prompt carries them: `yardd` builds one per owner post new to the session, by the rules of roles.md section 10, "The owner's words".
No other job has any.

| Harness | What it is given |
|---|---|
| Claude Code | Each part as a user message of its own, one stream-json line each. All but the last carry `"shouldQuery": false`: Claude Code adds them to the session without asking the model, which first answers with all of them before it |
| Fiber, Grok Build | One message: the same parts with a blank line between them, the owner's last |

- Without `shouldQuery` the lines after the first are read too late.
  Tested 2026-12-22 on Claude Code 2.1.347: three plain lines written at once gave a whole turn answering yard's text alone, then one user message holding both of the owner's.
- With it, on the same version, the session's own record holds three user messages before the model's first tool call; on a resumed session it holds them before the model's answer.
  The ignored test `live_claude_holds_each_owner_message_as_its_own_user_message` in `send.rs` checks a new session.
  In the request to the model, Claude Code still joins neighbouring user messages into one, a text block each.
- Claude Code writes a result line for each unasked message, with `num_turns` 0.
  The driver skips as many as it sent, so none of them ends the run.
- An attempt that resumes the session, after a provider error or for `held` messages, gives again only the owner's messages the session was not seen to take, after that attempt's own text.
  A session id does not show that every line was read.
  Claude Code replays each message in its stream as it adds it to the session, the unasked ones too, and in order: checked on 2.1.347, also against a stand-in API that answers 500, where the session's record held each replayed message.
  A message with no replay is given again, since a repeat costs less than an owner's word lost.
  A harness that takes one message had all of it if a turn ran, so nothing is repeated there.
- `record.json` keeps how many of them the session was not seen to take when the run ended, counted from the last, as `yard.ownerUnread`; null from a harness that takes one message.
  `yardd` gives those again when it next resumes the session (roles.md section 10, "The owner's words").
- The `told` event of the session log is the parts as one text, on every harness.

### Where it runs

`yard supervise` already wraps each model job, outlives a worker restart and writes the job directory (worker.md section 5).
It holds the harness process itself.

| In the job directory | Holds |
|---|---|
| `prompt.md`, `kind`, `lock`, `exit`, `timeout`, `text`, `findings`, `stdout`, `stderr` | As worker.md section 5 sets them |
| `session` | The harness's session id, written when the stream first shows it. A resume reads it |
| `events.jsonl` | The run's events (section 3), redacted, appended as they arrive |
| `ctl` | A Unix socket the supervisor listens on, for `send` and `stop` |

- `launch`, `find`, `result` and `cancel` of the job runner's port keep their meaning.
  `find` and `result` read the job directory, as they do for a check.
  `cancel` asks the supervisor to stop, and kills its group when it does not answer.
- The jobs table gains `session_id`, `harness`, `harness_version` and `model_reported` (the version and the model id the stream itself gives; a model's alias can resolve to an older model than the one asked for), filled by the supervisor's report.
  The `not-harness` mark reads the serving harness resolved from the model name; the job row records which one ran.
- Which harness a model runs in is config: `[harness.<name>]` with `program` (a name on the jobs' `PATH`) and `models` (the prefixes or names it serves).
  A model that no harness serves fails config load.
- A session or plain helper of a role with its own `account` has its job directory in that account's home, held by the role's own runner.
  `yardd` asks that runner for everything in this section and opens none of these files (roles.md section 7).

### One path for every harness

Every harness yard drives runs through the layer.
A `[harness.<name>]` that names a harness yard has no driver for, or sets `via`, fails config load.
Yard has no `[jobs] delegate`, no `worker.toml` `delegate`, no `doctor` check for it, and a tools version is a commit alone (worker.md section 9).
A job directory that holds a `delegate` job id and no `session` is not resumable: `can_resume` is false and the caller starts a fresh session.

Every model session yardd starts, whatever its job kind, activations and helpers among them, and on every harness whatever `carries_env` says, has its prompt start with the brief `every-job.md` (repos.md (A repo's own briefs)), before the job's own brief and `ending.md`'s lines where it gets them, and in a resumed session's prompt too: run each command in the foreground in one call with a timeout long enough for it, read its result in the same turn, and never end a turn waiting on a background task or monitor, since a non-interactive session stops such a task 10 minutes after its last turn (t-730).
The brief `host-cpu.md`, which follows it in the same prompt, lists what takes a build slot, what runs directly and what a job does not run, and forbids loading the host's CPU on purpose, since other lanes build and test on it: no busy loop, stress tool or `nproc`-wide spawn; a flake that needs load is reproduced inside `yard slot run` with a higher `RUST_TEST_THREADS` or repeated runs, so its build slot counts it (t-979).
The host CPU brief permits a listed command when the ticket, job brief or repo's own docs ask for it, or when repairing its failure; Yard's code-writing jobs use that exception for their pre-end lint (`repos.md`, t-2765).
A `no build slot within ...`
wait is never by itself a reason for a job to stop or report blocked: the brief tells it to run the same command again in the foreground as often as needed (t-2808).

`yard slot run` does not refuse such commands: it runs arbitrary commands and cannot see a build it did not start, so the brief is the guard.
A repo's own briefs may replace `every-job.md` but not `host-cpu.md`, which is read from `[jobs] briefs` alone, so the rule reaches every lane.
Unlike `ending.md`, which only a harness that does not carry the environment gets, this section reaches every harness.
The section leads the prompt because it is the same for every job, so prompts share it as a cached prefix; `ending.md`'s rules, the text before its heading `## Ending this job`, follow the section and come before the brief, since they are the same for every job; its facts and commands name the job's key and come last (t-1079).

A model job's `RUST_TEST_THREADS`, on a harness that does not carry the environment too, is worker.md section 6c's: Fiber gets it in `start`'s `env`.
An activation's `TMPDIR` (roles.md section 7) reaches Fiber the same way.
For every Fiber lane job, even when the host has no `TMPDIR`, yard makes a private job temp directory, distinct from activations' directories, and passes its path at start.
A supervisor whose environment has no `TMPDIR` starts as before.
A resumed session keeps the path it started with, which the resuming job makes a symlink to its own directory.
A lane session started before its temp path was recorded resumes as before; other harnesses are unchanged.
The supervisor removes the job's directory and its link when the job ends, with the runner retrying cleanup if needed.

The owner retired `delegate` on 2026-12-20: the chief and the owner's own sessions, which used it for ad hoc jobs, run them through `yard job run` (A role's helper jobs).
Nothing here asks for a change in its repo.
roles.md (An activation delegates) is built on the helper jobs below, not on `DELEGATE_TAG` or `DELEGATE_NO_FIBER`.

### When a session is not resumed

A job's session is not resumed when the job's last `yard` command got no answer from `yardd`, or none in the time it allowed: the command line marks the job's directory, beside its slot waits, and clears the mark only on `yardd`'s next answer (a refusal is an answer; an error raised without one, such as a missing token, is not).
So a short outage that the job waits through keeps the session, and a job that ends while `yardd` is out of reach, with a result or none, is followed by a fresh session.
A shell that cannot write the job's directory leaves no mark, and its session is resumed.
An activation has no slot waits and is not marked.
A session is also not resumed in the cases of pipeline.md, section 4.

### A role's helper jobs

roles.md section 3 lets an activation hand reading and computing to helper jobs.
They are yard jobs.
The chief of staff and the owner's own sessions run the same jobs outside any activation, in place of the retired `delegate` runner, so their spend shows in yard's figures (t-1211, D-1211-1).

| Rule | Detail |
|---|---|
| Who runs one | `yard job run` is taken from three callers: an activation (its token names it), the chief (the one role whose table says `chief = true`, which needs `activations = false`; by its role token, outside any activation) and an `owner` token (identities.md section 2, from wherever the owner's sessions run). It is refused for a lane's token, a worker's, a reviewer's, admin's and any other role's outside an activation, under every `[authz] enforce`. The job's caller is the activation's role, `chief`'s name or `owner` |
| The command | `yard job run --model <m> --prompt-file <f> [--cwd <dir>] [--keep]`. It prints a job id and returns; `--keep` is below (A kept helper). `yard job wait <id>`, for its caller (the role whose activation started it, the chief or the owner token) or admin, blocks until the job ends. `yard job kill <id>`, for the same callers, cancels it, and its waiter reads `cancelled: by <who>`. A helper that ended done prints its final text and exits 0, or with no text prints nothing and says "the helper ended with no text" on stderr. One that failed or was cancelled prints nothing, exits 1 and says `failed: <reason>` or `cancelled: <why>` on stderr. A helper's row has `run_id` NULL, `parent` set for an activation's or `caller` set for the chief's and the owner's (`jobs.caller`), and `reason` saying why it did not end done. `yard guide commands` names the two commands |
| What the job is | A job of kind `helper` whose parent is the activation. It runs on the control host, as the role's sessions do: through the role's own runner when the role has an `account` (roles.md section 7), else in `yardd`'s own runner. A `--edit` job is the exception (Edit mode). A `--slot` helper runs on its lane host whatever the role's account. It has `YARD_ACTIVATION` and `YARD_DELEGATED=1` and no `YARD_TOKEN`; a helper of a role placed on another machine runs there and holds a read-only token for its relay (role-machines.md section 2). The rules of roles.md section 3 hold: it reads and computes, the activation makes every write. A caller's job is the same job with no `YARD_ACTIVATION`: the same safeguards (`YARD_DELEGATED=1`, no `YARD_TOKEN`, read and compute only, `carries_env = false` refused) and the same model rules. Without `--slot` it runs on the control host, in `--cwd` or else the chief's charter directory, or yard's state directory for the owner; the chief's `--slot` job runs on a lane host (With a build slot) |
| Accounting | Its usage is on its own job row and counts against the role's day. A chief's job counts against the chief's `max_tokens_per_day`, and a chief at its cap is refused a new one; a chief with no cap set is uncapped, and its jobs are still counted. The owner's jobs are uncapped and counted. `yard activation cost` shows a caller's jobs under the caller (`owner` among the rows by default), on the day each job ended, as delegated jobs and as cost of kind `helper`; the console's `GET /api/roles` lists `owner` under `callers`, and `GET /api/roles/{name}/activations` takes the chief and `owner` and shows them as delegated jobs and tokens, with no dollars, as it shows none for any role. `activations.delegated_jobs` and `delegated_tokens` are sums over its helper rows. A helper that reported no usage adds 0 to the day cap and is counted apart in the delegated sums, which show `at least <n> tokens (<k> of them unknown)` or `unknown tokens`, never 0. No tag and no second record |
| The end | When the activation ends, `yardd` cancels its helper jobs by parent, except the kept ones (next row). A caller's job has no activation to end with: nothing ends it but its own end, the normal job timeout (`[jobs] job_timeout_secs`, in place of an activation's limit) or `yard job kill` by its caller or admin. `yardd`'s tick records its end whether or not anyone waits, so its usage counts. A helper's result is given to nobody by `yardd`: the activation reads it with `yard job wait`. One that ended and was never read stays on its job row and in its session log, where a later activation of the subject can read it |
| A kept helper | `yard job run --keep` (t-1446, D-1446-1), from an activation only, alone or with `--slot` and `--output`, starts a helper that goes on running when its activation ends. The store call that writes the job (`jobs.keep`) also writes a `job:<id>:ended` commitment that holds the activation's subject, so the job cannot end before the commitment exists, and the command prints the job id and, on stderr, that the commitment is recorded. A job that does not start drops it. The job's limit is `[jobs] job_timeout_secs`, before and after its activation ends. `yard activation stop` stops it with its activation and drops the commitment; every other end, `timeout` and `failed` among them, leaves it running, and `yardd`'s tick polls it as it polls a caller's job, across a restart too. Its end, for any reason, starts the role on that subject again, and roles.md section 3 (An activation delegates) says when and what settles it. A role has at most `max_parallel` of them running: one more is refused, naming the running ones. Its tokens count in its activation's delegated sums and the role's day whenever it ends. `--keep` is refused for the chief and the `owner` token, whose jobs outlive the command already, and with `--edit` |
| Visible | A helper job is listed with the activation that started it, and a caller's job under its caller (its session run's role is `chief`'s name or `owner`), and has a session log like any job (section 3) |
| With a build slot | `yard job run --slot [--repo <r>] [--host <name>]` (t-1224, D-1224), for a helper that must build, such as the daily app QA walk (`app/qa/README.md`). `--repo` names the repo it builds, and may be left out when the config has one. A daily ticket was rejected for this: such a run has nothing to build into a PR, review or merge. `yardd` places the job on the connected host with the most free build slots that serves the repo and is not `only_marked`, ties going by name; with none free it still starts, on the first by name of those with the fewest builds waiting or running. It refuses the command when no host qualifies. `--host <name>` (t-2938; `--slot` only, never with `--edit`) places it on that host instead, `only_marked` or not, since naming it is the mark. A host that is not in the config, is not connected, does not serve the repo or has no build slots is refused with its name and that reason, and no other host is tried; a host's `refuse_harness` still refuses the job. The command names the host on stderr, stdout stays the id alone, and `yard job show <id>` shows it. The job gets a fresh checkout of `origin/<base_branch>` on that host (a scratch checkout, as a check's), runs there, and the tick removes the checkout once the job has ended. It runs with a token minted for its own job (identity `helper:<key>`, kind `yard_helper_`, scope `{"job": <key>}`, revoked when the job ends; a kept helper's is bound to no activation, so it outlives the one that started it) and its key as `YARD_JOB`, so `yard slot run -- <command>` works as written: yardd counts it against that host's build slots like a lane's build, so it waits for a free slot and never runs outside one, and what the build writes is copied back to the job's checkout. The chief may use `--slot` outside an activation (t-2938), with or without `--host`, `--repo` and `--output` but never `--keep`: a caller's job, with no `YARD_ACTIVATION`, the job timeout, the chief's day cap (refused before a checkout is made) and the same token, bound to no activation; its `job wait`, `kill` and `output` are a caller's. The owner token is still refused `--slot`. `--slot` gives a place to build, not write rights. The token may send `slot run` for its own job and only those reads the authorization table permits to a helper; it cannot read the session log, role-only reads such as the ledger, or admin-only token listings. A slot helper is given no credential that can push or open a PR, and the host's runner and lane users hold none. A `git push` from it fails for want of a credential, as a lane job's does today (the job token gets 403; yardd pushes with its own, after the check). This depends on the runner user holding no push credential; an unconfined host whose runner user holds one gives a helper whatever that user holds. On a remote host, if the repo cannot be fetched without a credential the checkout refuses with `cannot fetch` before making a worktree; a private-repo read credential for that checkout is not yet available. It still ends by its final text, read with `yard job wait`. A helper without `--slot`, and a lane's job, run as before |
| One harness refused | A harness whose jobs run in a daemon that does not get the caller's environment cannot carry `YARD_DELEGATED`. `[harness.<name>] carries_env = false` marks it, and `yard job run` refuses a model it serves, naming the reason. Such a harness still runs a ticket's jobs: only helper jobs are refused, because a helper's one safeguard is that variable. A ticket's job on such a harness gets what its `yard` needs from the supervisor (t-483, t-2268): it writes the lane's token to `token` in the job dir, mode 0600, removed when the run ends, and adds the brief `ending.md` (repos.md (A repo's own briefs)): a section `Ending this job`, with the absolute path of the `yard` program, the job's key and the one command that ends the job, and a section `Building in a slot`, with the command a build goes through in place of `yard slot run -- <command>` (sy#2377), run from the job's worktree. The brief says the prompt asks the job to end itself, with whichever outcome is true, `blocked` and `question` included, and that `yard job end` only records the job's own result, since a harness's reviewer refuses a call nobody asked for. A new Fiber session is started with `YARD_URL` (else `YARD_CONFIG`), `YARD_TOKEN_FILE`, `YARD_WORKTREE`, the slot waits' variable and an empty `YARD_TOKEN`, so the end command is `<yard> job end <outcome> --job <key> --form -`, with the form on stdin, and other `yard` commands work plainly. `YARD_JOB` is not among them, since a resumed session keeps the pairs it started with. A new Fiber session with a conversation path gets `YARD_SLOT_JOB_FILE` pointing through it to a file containing the running job's key; its build command is `<yard> slot run -- <command>`, identical across jobs on that host. A resume whose record predates this pair keeps the keyed build command. An explicit `--job`, then `YARD_JOB`, takes precedence over the file, and yardd still refuses a key that is not a running job of the lane. `yard job end` keeps `--job`. For the same reason `YARD_TOKEN_FILE` and the slot waits name a path that belongs to the conversation, a symlink in `.sessions/` beside the job dirs that leads to the running job's dir: a resume points it at the new job's dir before the session goes on, and a job's end removes it only while it still leads to that job's dir. The job dir records it as `fiber-session-env`, and a resume copies the record. A session with no record was started without the pairs: its prompt also gives `yardd`'s address and the token file's path, and both commands begin `env -u YARD_CONFIG -u YARD_TOKEN YARD_URL=<address> YARD_TOKEN_FILE=<file>`. The token's value is never in a prompt, a brief, an event or the session log. A harness that carries the environment gets neither the file nor the sections |

### Bounded helper output files (contract; not yet implemented)

A remote slot helper currently returns text, stdout and stderr, but not screenshots or other files on its host.
The following contract (t-1295, D-1295-1 and D-1295-2) lets its caller retrieve bounded files as data.
It does not give the helper a right to post, or the caller a right to execute the files.
Existing helpers that do not opt in transfer nothing and keep their current result and checks.

`yard job run --slot --output` opts in.
The worker creates `<job dir>/out` and sets `YARD_OUTPUT_DIR` to it; the caller supplies no path.
The job directory is the output collection root, distinct from the helper's worktree or slot checkout.
The runner opens the job directory as a root and opens `out` relative to it without following symlinks, then opens each direct entry relative to the opened `out` directory without following links.
It verifies the opened output directory is still the job's `out` and never follows a swapped component.
It collects direct entries only, in bytewise name order, before scratch checkout removal.
Missing, replaced, unreadable or non-directory `out` yields an empty manifest and never fails the job.
Non-UTF-8 names are skipped as `bad name`; non-regular entries as `not a regular file`; entries that vanish or cannot be opened/read as `unreadable`.
Non-regular entries are inspected nonblocking before any read, so a FIFO or device cannot block collection.
No collection skip fails the job.

The runner keeps the original output-directory identity only in process memory and retains the resolved limits there rather than trusting the job-writable order; after a restart an opted-in recovered job has no identity and produces an empty manifest.
Before publication it removes non-regular manifest entries, including directories planted by the helper.
Publication errors never fail the helper (D-1303-2).

The `[jobs]` limits are `output_max_files` (default 40), `output_max_mb` (default 4 MB per file) and `output_total_mb` (default 32 MB per job).
They are validated at config load and resolved by yardd into the worker order.
For each regular UTF-8 file, check per-file size, kept-file count, then running total size; keep it only if all fit.
Otherwise record the first applicable reason: `over file size`, `over file count` or `over total size`.
Continue after skips, so a later smaller file can fit.
Skipping never fails the job.

`yard job output <id>` lists the kept names/sizes and skipped names/reasons; `yard job output <id> --file <name>` writes the selected kept bytes to stdout.
For a helper still running, with no manifest yet, it is refused and names `yard job wait <id>` (then `yard job output <id>`); an empty manifest says it kept nothing, and for one that ended with no manifest it says its outputs are not available: none were kept, or they were removed after `output_keep_days` (t-3268).
With `--file`, either is the missing-file error.
The `--output` feature has a separate namespace: worker protocol `fetch` accepts exactly one of `file` or `output`, never both.
`file` addresses the fixed job files in `FILES`; `output` addresses only a manifest-listed output name, including names such as `text`, `stdout`, `stderr`, `exit` and `lock`, which cannot collide with job files.
Unknown and skipped names cannot be read.
Reads have the existing helper-result authorization: the helper's role (any activation of that role, including a later activation), the chief or owner caller of a caller-owned helper, or admin.
No new identity, helper posting right or caller execute right is granted.
Files are stored on yardd's host under `jobs/<key>/outputs/files/<name>`, with the manifest at `jobs/<key>/outputs/outputs.json`, so an output may itself be named `outputs.json`.
They are removed when older than `output_keep_days` (default 7; positive integer), including after reconnect or restart; this retention is independent of session-log retention.
The CLI and protocol are specified in worker.md section 4 and contracts.md (Adapters).

A subagent of the activation's own harness is still allowed and is inside the activation's own usage, as roles.md says.

Helper jobs are in yard's sight, not private to the activation: their tokens are the role's spend, and a helper that ran a wrong command is found by reading what it did.

### Edit mode

The owner decided on 2026-12-20 that yard absorbs `delegate` whole: a caller's job may also edit code, not only read and compute, so a session never calls a harness directly (t-1211, P-9442).

| Rule | Detail |
|---|---|
| Who | Only the chief and an `owner` token add `--edit`. An activation, a lane, a worker, a reviewer, admin and any other role are refused it, as they are refused a caller's job |
| The command | `yard job run --edit --repo <owner/repo> [--base <ref>] [--gate "<command>"] --model <m> --prompt-file <f>`. `--repo` must be a repo the config names. `--base` defaults to the repo's `base_branch`, and is any ref the remote holds: a branch (`main` or `refs/heads/main`), a tag, a full ref or a commit id. Yard resolves it to a commit after its fetch, and the branch's diff and "nothing changed" are taken against that commit `--cwd` does not go with `--edit` |
| The worktree | The service host's Git adapter fetches its clone of the repo and makes a fresh worktree `<worktrees>/<owner>/<name>/job-<id>` on a new branch `job/<id>` from that commit, as a lane's worktree is made. A branch `job/<id>` already on the remote refuses it: a job's branch is never reused. Yard records the edit and the worktree's path before it makes the worktree. A worktree that cannot be made ends the job failed. A start cut short before the worktree was recorded as made (yardd stopped) ends the job failed with a reason naming the folder; yardd does not start it again, runs no gate, pushes nothing and leaves the folder as it is, clean or not. A folder left by an older yardd, which recorded it only afterwards, is not found. The job runs in it and may edit and build there |
| What it may do | Every helper rule still holds (`YARD_DELEGATED=1`, no `YARD_TOKEN`, the control host only, `carries_env = false` refused, the same model rules, the chief's cap). So the job cannot write to the store, and it cannot push: the worktree has no credential helper of its own, and `yard credential` refuses a delegated job. Lane and helper permissions are otherwise unchanged |
| After the job | Once the job ended, by itself, at the job timeout or by `yard job kill`, `yardd` runs the gate in the worktree if one was given (not for a cancelled job): `sh -c`, with the environment cleared to `[jobs] path` (the worker's `path` on a worker-backed host), `HOME`, `TMPDIR` and `YARD_DELEGATED=1`, for at most the job timeout. Then it commits whatever the job left (`--no-verify`) and pushes the branch `job/<id>` from the service host's protected clone (the worker's bare repo when worker-backed), a push of a new branch that must not exist on the remote (in-process only: a branch already at this very commit, which an earlier finish cut short by a restart pushed, is accepted without another push) (a lease on an empty ref, so a branch made meanwhile is never fast-forwarded): never main, never forced, and nothing when the job changed nothing. It records the result, then removes the worktree and the branch stays; when the push fails the worktree is kept, so nothing the job left is lost, and the result says so |
| The result | `yard job wait <id>` waits for that, then adds to the helper's own result the branch and commit pushed (or `branch: none pushed`), the diff stat against the base, `gate: passed` or `gate: failed` with the last 40 lines of its output, and any step that went wrong. It exits 1 when the job failed, the gate failed or a step went wrong. Yard opens no PR and merges nothing; the caller decides |
| Where it is kept | `jobs.edit` holds what the job was asked and its worktree, `jobs.edit_result` what `yardd` did, `jobs.edit_claimed_at` when a tick took it in hand. The result is recorded before the worktree is removed, with `unremoved` set until it is; each tick claims ended edit jobs with no result and finishes them off the tick's thread, and claims those with `unremoved` set to remove the worktree again (a removal that fails is in the result's `error` and tried again); a claim made before this `yardd` started, or older than the job timeout and 10 minutes, is taken again |
| Where it runs | Edit mode runs on `[service] host`, in-process or through its worker. On a worker-backed host the runner makes and removes the credential-free worktree under its own roots, runs the gate as yard-lane and commits and bundles the job branch; the worker validates that the bundle names only that branch and commit, then pushes from its protected bare repo. If the runner cannot fetch the repo without a credential, it refuses the edit job before making the worktree with `edit job refused: repository cannot be fetched`; private repositories needing authentication await an owner-approved credential. A remote `job/<id>` already present is refused, even at the same commit. Startup, finish and cleanup retries all use that host's Git port, with no in-process fallback. An edit job runs on the service host's runner whatever its caller's `account` says (t-2000), so it does not block a change to that account. In-process that is `yardd`'s own runner and account. On a worker-backed host it is the worker's, and the job runs as yard-lane, the account that owns its worktree and that alone can enter it (t-2339): its start, polls, wait and kill go there, also after `yardd` restarts |
| Known limits | A gate runs without a build slot, so a heavy gate competes with the host's slots. A job that ended while `yardd` was down is finished when it is back |

<!-- Link definitions copied by split_docs.py. -->
[grok-new]: https://docs.grok.com/build/whats-new
[grok-elig]: https://docs.grok.com/x-subscription/eligibility
