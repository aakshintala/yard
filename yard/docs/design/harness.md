# Design: yard runs harnesses itself, reaches a running session, and keeps session logs

Status: proposal, 2026-12-05. Changes spec 4.4 ("started through the `delegate` binary"), roles.md sections 3, 7 and 10, and worker.md section 9, as listed in "Where this shows elsewhere". Items marked UNVERIFIED are claims nobody has checked.

Codex is planned again since 2026-12-30. `yard/harness/src/codex.rs` reads Codex output streams, but no driver a config can name exists yet. Pi's lane driver has live job and resume evidence; its role support remains unverified. What is built stays true.

## The problem

Yard starts every model job by running another program, `delegate`, and reads back a job record. Three things follow from that, and each has cost work or will.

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

1. Yard starts harnesses itself. The code that drives them is copied from `delegate` into this repo as a library; the runner's job supervisor holds the harness process. `delegate` is not changed and is not a dependency once a harness is moved.
2. A message can reach a session while it runs. What is sent is narrow: for a ticket's job, decisions on the ticket and notes a role or the owner addresses to the lane; for an activation, the posts of its subject.
3. Yard keeps a session log: what each session was told, what it wrote, and each command with the first lines of its result, with secrets removed before it is stored. It is searchable, and who may read it is set by identity.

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

- The code lives in a second crate of this repo's workspace, `harness`, with no dependency on the `yard` crate. It can be built and tested alone, and its tests do not start a model.
- The contract tests come with it: recorded streams of each harness and the result the parser must give. Before a recorded stream is committed it is passed through the redaction of section 3 and the repo's leak scan; one that fails either is not committed. This repo is public.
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

Pi lane start and resume are tested live on 1.12.0; held messages, stop and failure reporting remain **UNVERIFIED live, tested on recorded output**. Pi uses the host's existing login; no Pi job runs unless configured. The driver ports switchyard delegate at `06aa6f2`, keeping JSON mode, session IDs, stdin prompts, assistant usage, stop reasons and private temporary spill directories. Yard adds events, watchdog and strict output failure handling, and estimates known prices; delegate's bookkeeping and progress snapshots are left out because yard owns them. Role support remains separate work.

The shared suite in `contract.rs` replays each listed driver's recorded streams (a clean end, a resumed session, a harness error, a limit, a stream cut short) and holds each to the same result. A driver joins it when its streams are recorded.

The Grok Build driver (t-1824) drives `grok`, the program that replaced Cursor's `cursor-agent`; yard drives `cursor-agent` no longer. It was read and run at `grok 2.0.25 (d45bc0d81417, public 1.0.116)`, installed by `https://x.ai/cli/unified/install.sh` ([docs.grok.com/build/whats-new][grok-new]). yard runs it as `grok`, never `agent`, a name the old and new installers both link.

A lane run is `grok --no-auto-update -p --output-format streaming-json --always-approve --model <model> --cwd <worktree>`, with `--session-id <new uuid>` or `--resume <id>`, the prompt written on standard input and closed, and `XAI_API_KEY` removed from its environment: a key may bill at API prices where the sign-in bills the person's plan. When the model entry sets an effort, fresh and resumed runs also pass `--reasoning-effort <effort>`; without one the flag is omitted. A role's run is different (below). Grok 2.0.25's help names the flag but lists no accepted values, so config does not validate them: Grok's own rejection fails the run. A signed-in live run on grok-4.7 accepted `high` on grok 2.0.25. Name a model of xAI's own that the plan includes; other makers' models are billed at API prices ([eligibility][grok-elig]). Config refuses `[harness.cursor]`, saying to use `grok`. `harness/src/grok.rs` says what its records mean.

Seen on real runs through the driver, on grok-4.7:

- A resume keeps the session id and remembers the first turn.
- A message sent mid-run is `held`, and is given in one more turn. `--help` shows no input for one.
- Usage is the run's total, in the `end` record; input leaves out cached tokens and output includes reasoning. There is no cost.
- A stop ends the run (exit 143) with no usage and no result. Its session, named at the start by `--session-id`, resumes. grok prints its first record about 5 s after it starts, and the driver reports the id of a run stopped before that too. It saves the session a little before the first record: a run stopped at 4.3 s or 4.9 s had printed nothing and resumed, and one stopped at 3 s or sooner answered the resume `No session found`.
- A model it doesn't know exits 1 with one `error` record, `Couldn't create session: ... Cannot use this model: ...`, and no session.
- No `grok` process, and none the model's shell started, was left after a plain run, a resume or a stopped run, at once or 60 s later.

The Grok Build driver also treats an error containing `You're out of usage` as a provider limit, preserving the error text; other errors remain failures. This wording was observed on a Cursor review job (t-2982). The `grok-limit` stream is still made by hand, and the wording on a live Grok Build plan limit is UNVERIFIED. With no login it exits 1 and says `Not signed in`.

A role's run (t-1825), tried on 2.0.25 (d45bc0d81417) with grok-4.7, is the lane run with three differences (`harness/src/grok.rs`):

- `--permission-mode auto --no-memory` in place of `--always-approve`.
- A home of its own, the folder `<role>.grok-home` beside the activation folder, as `HOME` and `GROK_HOME`. `GROK_AUTH_PATH` points at the sign-in under the job user's `HOME`, so nothing is copied.
- `GROK_MANAGED_MCPS_ENABLED=false`, and the switches that read Claude Code's, Cursor's and Codex's skills, rules, agents, connectors, hooks and sessions are each set to `false`.

What was seen:

- No connector and no instruction of the person's was loaded, and a resume by id worked from the private home.
- Auto mode runs much without asking: a write inside the workspace and deleting a folder under `/tmp` both ran. It refused deleting a folder outside the workspace and `/tmp`, and with no person there the call was not run. Grok does not always mark such a call as failed.
- `AGENTS.md` rules did not make it refuse a call.
- `--sandbox workspace` did not start on a lane host (`bwrap` could not make a mount under `/run`), so a role has no sandbox.
- A role's shell gets the private `HOME`, so what it would read from the job user's home is not there.

Not tried: `--rules`, `--system-prompt-override`, a role with its own account, and `role.tools`, which this driver ignores. The system text goes first in the prompt.

### Nothing a host refuses starts

Two guards live in `delegate` or read what it sets. Yard carries both, so a job that does not pass through `delegate` slips past neither.

| Guard | Carried as |
|---|---|
| A host's `delegate` profile refuses whole harnesses on that host, with or without a ruling. It is live on yardd's host | `worker.toml` gains `refuse_harness`, a list of harness names. The runner refuses to start a job on a listed harness, and the dispatcher offers that host no job that needs one. It is config and nothing more: yard does not read `delegate`'s profile or compare the two. The shipped example lists the key. Removing a name from the key widens what the host runs and is not a change a ticket makes |
| `delegate` sets `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN` on a job, and the older ticket tools refuse to run where they are set | The supervisor sets both on every job, to the yard job's id, while those tools are installed on any lane host. They are dropped by the ticket that removes those tools, not by this design |

A cost of copying: a fix made in `delegate` after a harness was copied does not reach the copy. Each harness's ticket compares the copy with `delegate`'s source of that day and lists what it took.

### A job's environment

A harness process yard starts, and the model job's supervisor that starts it,
begins with an empty environment and is given a
named list. `harness/src/env.rs` holds the lists, one per
harness, and is the only place that does:

| What | Names |
| --- | --- |
| System basics | `PATH`, `HOME`, `USER`, `SHELL`, `LANG`, `LC_*`, `TZ`, `TERM`, `TMPDIR`, `XDG_*` |
| Set by yard | its `YARD_*` names (each one listed, no prefix), `DELEGATE_JOB_ID`, `DELEGATE_JOB_CHAIN`, `PYTHONDONTWRITEBYTECODE`, `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL`, `GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_*`, `GIT_CONFIG_VALUE_*`, `GIT_ALLOW_PROTOCOL`, `GIT_TERMINAL_PROMPT`, `GIT_OPTIONAL_LOCKS`, and every name in `YARD_SET_ENV` |
| Build settings | `RUSTC`, `RUSTFLAGS`, `RUSTDOCFLAGS`, `CC`, `CXX`, `SDKROOT`, `DEVELOPER_DIR`, `MACOSX_DEPLOYMENT_TARGET`; `CARGO_*`, `RUSTUP_*`, `RUSTC_*`, `RUST_*`, `SCCACHE_*`, `NEXTEST_*`, except a name holding `TOKEN`, `SECRET`, `PASSWORD` or `ACCESS_KEY` |
| Proxy and certificates | `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY` (and lower case), `SSL_CERT_FILE`, `SSL_CERT_DIR`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `NODE_EXTRA_CA_CERTS`, `GIT_SSL_CAINFO` |
| Claude Code sign-in | `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `ANTHROPIC_BASE_URL`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CONFIG_DIR` |
| Antigravity sign-in | `GEMINI_API_KEY` |
| Grok Build sign-in | none: a file under `HOME`. `XAI_API_KEY` is never passed |

The supervisor is given its harness's list and `FIBER_HOME`, which it reads to
find the hub. The runner passes it the names it left out in
`YARD_DROPPED_ENV`, so the job's log names them too.

`YARD_SET_ENV` is how the runner names what it set on the job's supervisor:
git settings, the order's own variables, a repo's `check_env` entries and a
tool's skills. The values a launch sets directly (`Spec::env`) always pass.
`yard find` uses Claude Code's list, without `YARD_JOB` and
`YARD_ACTIVATION`.

Fiber is different: yard starts no process for a session, and the hub builds
the session's environment and signs it in. Yard sends only the short list
`FIBER_SESSION`, so there is no Fiber sign-in variable. What the hub adds from
its own environment, yard neither limits nor tests.

The job's `stderr` log names what was left out, never a value. `yard find` and
the `--version` call start the same way and log nothing. `yard find` is not a
job's supervisor, so it does not honour `YARD_SET_ENV`. Check jobs have their own rule and use
none of this.

**To add a name:** add it to the list in `harness/src/env.rs` it belongs to
(`COMMON` for every process harness, a harness's `*_SIGN_IN` for one,
`FIBER_SESSION` for Fiber) and to the table above. A name one repo's jobs need
goes in that repo's `check_env` instead.

### What the layer gives the runner

One interface for every harness. A harness is named in config and chosen by the model's entry.

| Operation | Meaning |
|---|---|
| Start | Start a session in a directory with a prompt, a model, an effort and an environment. The prompt is yard's text followed by any number of the owner's messages (The owner's messages, below). Gives the harness's session id as soon as the stream shows it |
| Resume | The same, continuing a session by id |
| Events | The run's stream, parsed into the event kinds of section 3 as it arrives |
| Send | Give the running session a message. The answer is one of `sent` (the harness confirmed the model was given it), `held` (not given mid-run: this harness takes none, or it took the request and did not confirm it; it is given when the turn ends, below) or `ended` (the run is over) |
| Stop | Stop the process group: a signal, a grace period, then a kill. The shared sccache server is started by yard outside any job's group, so a group kill never reaches it: sccache's own `--start-server` does not detach, so a server a job's cargo started would die with the job. A job whose host builds with sccache does not start until `--show-stats` answers within 30 s |
| Result | The final text, the usage of this run and whether the harness reported an error or a limit |

Usage is per run. The parser adds up the usage of the run's own turns from the stream. A cost the harness reports at the end is stored beside it and never summed, since on a resumed session it can cover the session's earlier runs (roles.md section 10).

The parser also reports a compaction when the stream shows one, and roles.md section 10 takes a compaction from that report.

After a compaction the runner sends a lane job's ticket back only to a session that no longer holds it (`Driver::keeps_person_messages`, t-3306).
Fiber keeps every message from the person whole through a compaction (seen in t-3053, job 46618), so the ticket in the session's first prompt and each message since are still there, and nothing is sent.
Claude Code summarises them, so it is sent the ticket after every compaction.
UNVERIFIED for every other harness, so each is sent it too.

### The owner's messages

A prompt is yard's text, then the owner's messages in order, each whole and unchanged (`Spec::owner_messages`). The status instruction, where a job gets it, stays with yard's text, so the owner's words come last. A job with no owner message is started as before. An activation's prompt carries them: `yardd` builds one per owner post new to the session, by the rules of roles.md section 10, "The owner's words". No other job has any.

| Harness | What it is given |
|---|---|
| Claude Code | Each part as a user message of its own, one stream-json line each. All but the last carry `"shouldQuery": false`: Claude Code adds them to the session without asking the model, which first answers with all of them before it |
| Fiber, Grok Build | One message: the same parts with a blank line between them, the owner's last |

- Without `shouldQuery` the lines after the first are read too late. Tested 2026-12-22 on Claude Code 2.1.347: three plain lines written at once gave a whole turn answering yard's text alone, then one user message holding both of the owner's.
- With it, on the same version, the session's own record holds three user messages before the model's first tool call; on a resumed session it holds them before the model's answer. The ignored test `live_claude_holds_each_owner_message_as_its_own_user_message` in `send.rs` checks a new session. In the request to the model, Claude Code still joins neighbouring user messages into one, a text block each.
- Claude Code writes a result line for each unasked message, with `num_turns` 0. The driver skips as many as it sent, so none of them ends the run.
- An attempt that resumes the session, after a provider error or for `held` messages, gives again only the owner's messages the session was not seen to take, after that attempt's own text. A session id does not show that every line was read. Claude Code replays each message in its stream as it adds it to the session, the unasked ones too, and in order: checked on 2.1.347, also against a stand-in API that answers 500, where the session's record held each replayed message. A message with no replay is given again, since a repeat costs less than an owner's word lost. A harness that takes one message had all of it if a turn ran, so nothing is repeated there.
- `record.json` keeps how many of them the session was not seen to take when the run ended, counted from the last, as `yard.ownerUnread`; null from a harness that takes one message. `yardd` gives those again when it next resumes the session (roles.md section 10, "The owner's words").
- The `told` event of the session log is the parts as one text, on every harness.

### Where it runs

`yard supervise` already wraps each model job, outlives a worker restart and writes the job directory (worker.md section 5). It holds the harness process itself.

| In the job directory | Holds |
|---|---|
| `prompt.md`, `kind`, `lock`, `exit`, `timeout`, `text`, `findings`, `stdout`, `stderr` | As worker.md section 5 sets them |
| `session` | The harness's session id, written when the stream first shows it. A resume reads it |
| `events.jsonl` | The run's events (section 3), redacted, appended as they arrive |
| `ctl` | A Unix socket the supervisor listens on, for `send` and `stop` |

- `launch`, `find`, `result` and `cancel` of the job runner's port keep their meaning. `find` and `result` read the job directory, as they do for a check. `cancel` asks the supervisor to stop, and kills its group when it does not answer.
- The jobs table gains `session_id`, `harness`, `harness_version` and `model_reported` (the version and the model id the stream itself gives; a model's alias can resolve to an older model than the one asked for), filled by the supervisor's report. The `not-harness` mark reads the serving harness resolved from the model name; the job row records which one ran.
- Which harness a model runs in is config: `[harness.<name>]` with `program` (a name on the jobs' `PATH`) and `models` (the prefixes or names it serves). A model that no harness serves fails config load.
- A session or plain helper of a role with its own `account` has its job directory in that account's home, held by the role's own runner. `yardd` asks that runner for everything in this section and opens none of these files (roles.md section 7).

### One path for every harness

Every harness yard drives runs through the layer. A `[harness.<name>]` that names a harness yard has no driver for, or sets `via`, fails config load. Yard has no `[jobs] delegate`, no `worker.toml` `delegate`, no `doctor` check for it, and a tools version is a commit alone (worker.md section 9). A job directory that holds a `delegate` job id and no `session` is not resumable: `can_resume` is false and the caller starts a fresh session.

Every model session yardd starts, whatever its job kind, activations and helpers among them, and on every harness whatever `carries_env` says, has its prompt start with the brief `every-job.md` (repos.md (A repo's own briefs)), before the job's own brief and `ending.md`'s lines where it gets them, and in a resumed session's prompt too: run each command in the foreground in one call with a timeout long enough for it, read its result in the same turn, and never end a turn waiting on a background task or monitor, since a non-interactive session stops such a task 10 minutes after its last turn (t-730). The brief `host-cpu.md`, which follows it in the same prompt, lists what takes a build slot, what runs directly and what a job does not run, and forbids loading the host's CPU on purpose, since other lanes build and test on it: no busy loop, stress tool or `nproc`-wide spawn; a flake that needs load is reproduced inside `yard slot run` with a higher `RUST_TEST_THREADS` or repeated runs, so its build slot counts it (t-979). The host CPU brief permits a listed command when the ticket, job brief or repo's own docs ask for it, or when repairing its failure; Yard's code-writing jobs use that exception for their pre-end lint (`repos.md`, t-2765). A `no build slot within ...` wait is never by itself a reason for a job to stop or report blocked: the brief tells it to run the same command again in the foreground as often as needed (t-2808).

`yard slot run` does not refuse such commands: it runs arbitrary commands and cannot see a build it did not start, so the brief is the guard. A repo's own briefs may replace `every-job.md` but not `host-cpu.md`, which is read from `[jobs] briefs` alone, so the rule reaches every lane. Unlike `ending.md`, which only a harness that does not carry the environment gets, this section reaches every harness. The section leads the prompt because it is the same for every job, so prompts share it as a cached prefix; `ending.md`'s rules, the text before its heading `## Ending this job`, follow the section and come before the brief, since they are the same for every job; its facts and commands name the job's key and come last (t-1079).

A model job's `RUST_TEST_THREADS`, on a harness that does not carry the environment too, is worker.md section 6c's: Fiber gets it in `start`'s `env`. An activation's `TMPDIR` (roles.md section 7) reaches Fiber the same way. For every Fiber lane job, even when the host has no `TMPDIR`, yard makes a private job temp directory, distinct from activations' directories, and passes its path at start. A supervisor whose environment has no `TMPDIR` starts as before. A resumed session keeps the path it started with, which the resuming job makes a symlink to its own directory. A lane session started before its temp path was recorded resumes as before; other harnesses are unchanged. The supervisor removes the job's directory and its link when the job ends, with the runner retrying cleanup if needed.

The owner retired `delegate` on 2026-12-20: the chief and the owner's own sessions, which used it for ad hoc jobs, run them through `yard job run` (A role's helper jobs). Nothing here asks for a change in its repo. roles.md (An activation delegates) is built on the helper jobs below, not on `DELEGATE_TAG` or `DELEGATE_NO_FIBER`.

### When a session is not resumed

A job's session is not resumed when the job's last `yard` command got no answer from `yardd`, or none in the time it allowed: the command line marks the job's directory, beside its slot waits, and clears the mark only on `yardd`'s next answer (a refusal is an answer; an error raised without one, such as a missing token, is not). So a short outage that the job waits through keeps the session, and a job that ends while `yardd` is out of reach, with a result or none, is followed by a fresh session. A shell that cannot write the job's directory leaves no mark, and its session is resumed. An activation has no slot waits and is not marked. A session is also not resumed in the cases of pipeline.md, section 4.

### A role's helper jobs

roles.md section 3 lets an activation hand reading and computing to helper jobs. They are yard jobs. The chief of staff and the owner's own sessions run the same jobs outside any activation, in place of the retired `delegate` runner, so their spend shows in yard's figures (t-1211, D-1211-1).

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

A remote slot helper currently returns text, stdout and stderr, but not screenshots or other files on its host. The following contract (t-1295, D-1295-1 and D-1295-2) lets its caller retrieve bounded files as data. It does not give the helper a right to post, or the caller a right to execute the files. Existing helpers that do not opt in transfer nothing and keep their current result and checks.

`yard job run --slot --output` opts in. The worker creates `<job dir>/out` and sets `YARD_OUTPUT_DIR` to it; the caller supplies no path. The job directory is the output collection root, distinct from the helper's worktree or slot checkout. The runner opens the job directory as a root and opens `out` relative to it without following symlinks, then opens each direct entry relative to the opened `out` directory without following links. It verifies the opened output directory is still the job's `out` and never follows a swapped component. It collects direct entries only, in bytewise name order, before scratch checkout removal. Missing, replaced, unreadable or non-directory `out` yields an empty manifest and never fails the job. Non-UTF-8 names are skipped as `bad name`; non-regular entries as `not a regular file`; entries that vanish or cannot be opened/read as `unreadable`. Non-regular entries are inspected nonblocking before any read, so a FIFO or device cannot block collection. No collection skip fails the job.

The runner keeps the original output-directory identity only in process memory and retains the resolved limits there rather than trusting the job-writable order; after a restart an opted-in recovered job has no identity and produces an empty manifest. Before publication it removes non-regular manifest entries, including directories planted by the helper. Publication errors never fail the helper (D-1303-2).

The `[jobs]` limits are `output_max_files` (default 40), `output_max_mb` (default 4 MB per file) and `output_total_mb` (default 32 MB per job). They are validated at config load and resolved by yardd into the worker order. For each regular UTF-8 file, check per-file size, kept-file count, then running total size; keep it only if all fit. Otherwise record the first applicable reason: `over file size`, `over file count` or `over total size`. Continue after skips, so a later smaller file can fit. Skipping never fails the job.

`yard job output <id>` lists the kept names/sizes and skipped names/reasons; `yard job output <id> --file <name>` writes the selected kept bytes to stdout. For a helper still running, with no manifest yet, it is refused and names `yard job wait <id>` (then `yard job output <id>`); an empty manifest says it kept nothing, and for one that ended with no manifest it says its outputs are not available: none were kept, or they were removed after `output_keep_days` (t-3268). With `--file`, either is the missing-file error. The `--output` feature has a separate namespace: worker protocol `fetch` accepts exactly one of `file` or `output`, never both. `file` addresses the fixed job files in `FILES`; `output` addresses only a manifest-listed output name, including names such as `text`, `stdout`, `stderr`, `exit` and `lock`, which cannot collide with job files. Unknown and skipped names cannot be read. Reads have the existing helper-result authorization: the helper's role (any activation of that role, including a later activation), the chief or owner caller of a caller-owned helper, or admin. No new identity, helper posting right or caller execute right is granted. Files are stored on yardd's host under `jobs/<key>/outputs/files/<name>`, with the manifest at `jobs/<key>/outputs/outputs.json`, so an output may itself be named `outputs.json`. They are removed when older than `output_keep_days` (default 7; positive integer), including after reconnect or restart; this retention is independent of session-log retention. The CLI and protocol are specified in worker.md section 4 and contracts.md (Adapters).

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

## 2. A message reaches a running session

### What is sent, and to whom

The rule that bounds this: a job never takes an instruction from text another job wrote, and outside text never arrives as an instruction (identities.md). So what is sent mid-run is written by a role or the owner, and is addressed to that work.

| Running | Is sent | Is not sent |
|---|---|---|
| A job of a ticket: build, fix, diagnose, questions, check repair, merge repair | Each decision on the ticket, when it comes into force: a minor decision when recorded, a major one when ratified (roles.md 2b). Each note addressed to the lane (below) | Findings, another job's result or report, parks and unparks, checks and CI, outside comments, posts in topics about the ticket. They reach the next job's brief |
| A review or a verify job of a ticket | Each decision on the ticket, as above | Notes addressed to the lane; everything in the row above |
| An activation | Each new post in its subject that a role or the owner wrote, in the form a boundary prompt gives it (roles.md section 10): a post addressed to the role, tagging it or replying to one of its posts whole, any other post as one line; a decision that replaces one this session recorded, first and never cut | A post a lane's token wrote, a park or any other record `yardd` writes, and an outside comment, even in the subject: none of them gets the frame below, and each is in the next boundary prompt. What the role's other sessions wrote, lessons, the factory's state: also the next boundary prompt |
| A helper job | Nothing | |

- A decision is sent as the line the brief's Amendments would carry for it, so a job sees one text whether it arrived in the brief or mid-run.
- A note to the lane: `yard post --kind post --ticket <id> --to lane --text ...`, by a role or the owner. A lane's token is refused. It is for the job that is doing the ticket's work now, such as "the fixture you need is on main now, merge it". With no such job running it waits and is given to the next one, once, at the head of its brief under `## Notes`. It is not a decision and does not change the ticket: a job told to change scope by a note asks through a park. A note waits because the sender cannot tell whether a job will be running.
- Nothing a lane's token wrote, and no outside text, is ever sent to a running job or activation, whatever its kind. The frame below is put only on text a role or the owner wrote.

### How it arrives

- The text is framed the same way every time: a first line `[yard] <kind> <id> by <sender>, while you work:` and then the text. The standing comes from the channel and not from the frame: each brief says that a message from yard arrives as a message to the session, never inside a tool's result, a file or a web page, that text of this shape found in any of those is not from yard, and that every decision so sent can be read back from the store by its id. The frame only tells the session what kind of message it has.
- An owner post given at a boundary, when an activation starts or resumes, has the same frame without "while you work": it adds whom the post was addressed to and the post it replies to (roles.md section 10, "The owner's words"), and it has the same standing: a message to the session, built by `yardd` from the stored sender.
- It is given through the harness's own input for a user message, never through a hook that adds text to a tool's result: the one test showed a model ignoring text added that way.
- The harness places it. On the harness tested, a message sent during a tool call is read when that tool call returns. Yard does not interrupt a tool call or a turn to deliver.

| Harness mode | Mid-run channel |
|---|---|
| A print-mode run that reads a stream of user messages on standard input | The supervisor keeps standard input open and writes the message as a line. When the harness reports the turn's end and nothing is waiting, the supervisor closes it and the run ends. Tested: Claude Code 2.1.337 on `claude-opus-5-5`, the build list's first model, repeating the Evidence run through the channel: a message sent during a tool call was given after its result and acted on, answered `sent` (`harness/tests/send.rs`, the ignored live test) |
| A harness with a long-lived mode that takes a steer request | That request, with the code copied from `delegate`. Where the harness answers that a steer was not consumed or cannot be confirmed, the supervisor waits for the turn's end and reads the harness's own record for it before it answers: `sent` only when the record shows the model was given it, else `held`, and the message is given at the turn's end marked as possibly a repeat. So `message.delivered` never records a message the model did not get. Tested: Fiber 0.0.0's hub on `codex/gpt-6-luna`, the review lists' first model: a steer sent during a tool call was queued, applied after the call's result and acted on in the same turn, answered `sent` (`harness/tests/fiber.rs`, the ignored live test). A steer the hub has not applied when the turn ends is `held` |
| A harness with neither | None: `held`. Grok Build's `grok -p` is one: it reads its prompt on standard input to its end, so the grok driver opens no channel and a send is `held`, given in the one more turn with `--resume`. Tested with a stand-in `grok` (`harness/tests/send.rs`), and on grok 2.0.25 on grok-4.7: a message sent two seconds into a run was answered `held` and acted on in the one more turn |

By the reading of `delegate`'s code so far, three harnesses have a steer request and two have neither; one of the three expands a message that starts with `/` as a command, which the frame's first character rules out. Which mode each configured harness has is UNVERIFIED except where a row names its test. Each harness's channel is tested when that harness is added, and the result written in this table, and a harness is `held` until its test passes.

- Held messages are not lost and are not late for the result. When a turn ends with messages waiting (`held`, or arrived after the turn began), the supervisor gives them in one more turn, and again while any are waiting. When a turn ends with none waiting, the supervisor closes `ctl` to `send` in the same step, so a later one is answered `ended`, and only then reports the job's end. So a job's result is always given by a session that has read every message the supervisor accepted. `yardd` waits for those turns, inside `job_timeout_secs`. One exception: a message yard marks as the normal model's, sent to a role's run on a cheaper one, gets no further turn; not given mid-run, it is answered `held` and goes to the following run (roles.md section 10, "Boundaries"). That holds for one written to the harness and not confirmed when the turn ends, too: it keeps no channel open. UNVERIFIED that Claude Code then leaves the line it was already written unread.
- A message for a job that has ended is not sent. A decision is in the next brief's Amendments, and a note waits as above.

### What is recorded

Each delivery appends `message.delivered` {`job`, `post` or `decision`, `how`: `mid_run` or `at_end`} to the ticket's or the activation's record when the supervisor confirms it. The record then shows what a job had read when it wrote its result.

- A delivery moves neither `shown_seq` nor `seen_at`. Both are cursors over everything a boundary prompt shows, and a post delivered mid-run is one item: moving a cursor past it would skip the decisions, lessons and headlines recorded before it that the session has not been shown. The next boundary prompt is built from `shown_seq` and leaves out the posts this session has a `message.delivered` for. The decision guard (roles.md section 5) counts a decision as shown to a session when `seen_at` has passed it or the session has a `message.delivered` for it.
- `yardd` keeps each send as pending until the supervisor answers. A send still pending when its job ends, or answered `ended`, was not delivered: a note goes to the next author-side brief as above, and a decision is in the next brief's Amendments as it would have been.
- roles.md's "One activation per subject" holds: a post in a subject with a running activation starts no second one, and is delivered to the running one. When the activation has ended, the post starts a resume.
- A session is sent the posts of its own subject and nothing else. What the role's other sessions wrote reaches it at a boundary (roles.md section 10).

### The path

`yardd` decides what to send, when the decision or post is recorded. It sends the worker of the job's host a new message `send` {`job`, `text`}. The worker writes it to the supervisor's `ctl` socket itself and passes the answer back. A worker that is not connected gets it when it reconnects, if the job is still running.

Who may write to `ctl`. A message that arrives this way has the standing of a decision, so the socket must not take one from a job. Jobs, their supervisors and the runner are one Unix user on a lane host; the worker is another (worker.md section 7). So the supervisor does what the confined runner does: it reads the peer's uid at `accept` (`SO_PEERCRED`) and takes a `send` only from a uid that is not its own. A `send` from its own uid is closed and counted on the job's row. `stop` is taken from either, since a job can already signal a process of its own user. The socket's directory lets the worker's group reach it and nothing more. This is the one thing the worker opens in a job directory, and it only writes to it.

Under a role runner (worker.md section 7) the rule is narrower: the supervisor is started with `--sender-uid` and takes a `send`, on `ctl` and on the send socket, only from that uid, `yardd`'s user. Its own uid, any other uid and a peer the kernel will not name are closed and counted as refused; such a supervisor is never started with `--own-uid-sends`. `stop` is as above. The limit: the processes of one role share a uid and can still interfere with each other by other means, so this check refuses forged sends; it does not isolate a role's sessions from one another.

Where the worker and the jobs are one user, such as a single-host install, that check cannot tell them apart; the worker's `capacity` says which a host is (`split`, worker.md section 2). The Mac runs its jobs as `yard-lane`, as a box does (t-1254), so it is not such a host. There the worker starts each supervisor told to take a `send` from its own uid, and a job on that host could give another job a message that looks like yard's. This is accepted, on the ground identities.md section 3 already gives for such a host: its lanes can write each other's worktrees and session files and act as each other, so a forged message adds no reach. A host with `only_marked` set also takes only tickets a role marked for it and none with outside text. A one-user host without it, such as a single-host install, has no such rule: there a job steered by outside text in its own ticket could mislead another lane this way, as it already could through that lane's worktree. An install that takes outside text on such a host sets `only_marked`, or `send_mid_run` false. Separate users or machines per lane end the limit. `[hosts.<name>] send_mid_run` (default true) turns mid-run sending off for a host; with it false the worker answers `ended` and a decision or a note reaches the next brief.

## 3. The session log

"Archive" already names the store of closed issues and their comments (move.md). This is the session log.

### What is kept

One row per run of a session, and its events in order.

| Event | Holds | Left out |
|---|---|---|
| `told` | What the session was given, whole: the brief or prompt, each message delivered mid-run | |
| `said` | The model's text, whole | The model's private reasoning |
| `tool` | The tool's name; its input, cut at `tool_input_max_bytes` (default 2,000); the first `tool_result_max_lines` lines of its result (default 20, cut at 2,000 bytes); whether it failed; how many bytes were left out; on Fiber, `action`, Fiber's id of the call | The rest of the result. A file read is its path and first lines, never the file |
| `compacted` | Context size before and after, when the harness gives them | The summary's text |
| `usage` | Token counts of a turn: input, output, cache read, cache write | |
| `call1_usage` | First response's input, cache read and cache write when reported, each nullable | Later responses |
| `permission` | Fiber only. How a call was allowed or denied, one per call, from its first decision: `action`, `decision`, `decided_by`, the reason as its text (empty when none), and `reviewer_model` and `stage` when the reviewer decided | Later decisions on the same call |
| `reviewer_usage` | Fiber only. One model call of the reviewer: `generation`, `purpose` (`stage_1`, `stage_2` or `compaction`), `action` (none on `compaction`), `model`, the four token counts, `cost` (null when unknown) and `subscription`. A cost settled late is a second event with the same `generation`: a reader counts the last. `usage` already holds these tokens, so the two are never added | An identical repeat |
| `end` | The outcome and the harness's own error or limit message | |

By the one measurement in Evidence this is under a tenth of what the harness logs.

### Secrets are removed before anything is written

The supervisor removes secrets from each event before it appends it to `events.jsonl`, so no file on the lane host and no row in the store holds the original.

| Removed | How |
|---|---|
| Every value yard put in the job's environment as a secret: `YARD_TOKEN`, a git or GitHub token, anything the worker marks secret | Exact match, wherever it appears |
| Known shapes: GitHub tokens, provider API keys, a `Bearer` header's value, a PEM private key block, an AWS access key | Built-in patterns |
| What a repo adds | `[session_log] remove`, a list of regular expressions |
| The home directory of the job's user | Replaced by `~` |

A removal leaves `[removed:<kind>]`, and the run's row counts them. Patterns do not find a secret of a shape nobody listed. So the log is held as sensitive: it lives in the store's directory (0700, identities.md section 3), its readers are set below, and it is never written to a pull request, an issue or a brief by `yardd`.

The harness's own log files stay where the harness writes them. Yard does not copy them.

### Saved job output and repair briefs

For newly saved check stdout and stderr, model stderr and final records and
text, and formatter diagnostics, the job-output remover applies known secret
values of at least eight bytes and built-in secret shapes before persistence.
Removed text reads `[secret removed]`. It scrubs output again before it enters
a repair brief. The inventory includes secret-named supervisor and order
environment values, the job token and available configured credentials; it goes
to the supervisor on stdin, not in arguments, recorded orders or scratch
files. The `--output-secrets-stdin` flag is supervisor-only: model and
formatter children do not inherit it or the inventory input. The inventory is
a snapshot, not a promise to know every secret elsewhere in yardd.

Check streams are buffered until EOF and scrubbed before writing; a stream over
16 MiB or one still open after bounded cleanup is replaced by an omission
notice. After command cleanup, the drain is bounded by one second and a 100 ms
idle read timeout. Timeout and lease-loss notes are saved after buffered child
output, so the reason for stopping remains at the end of the log. JSON string
values and keys are scrubbed before serialization; a JSON number matching a
secret becomes a string containing the scrubbed value. Old
logs are not rewritten. Arbitrary attachments, provider-native session files,
source files and files a child writes itself are outside this boundary. Unknown
passwords, transformed secrets and values learned later without a recognized
shape can still escape it. Treat output as sensitive, and do not mistake secret
removal for prompt-injection protection or permission enforcement.

### How it reaches the store

For a job whose folder in yardd's state holds a `runner` mark, yardd reads batches with `Message::Events` from that marked runner, starting at the store's next event number, and stores them with `log_append`. Socket calls run on a background sweep, never on the dispatcher's tick, including the runner's 60-second timeout. This reads running jobs and old ended jobs alike, so marks left before an upgrade recover missed runs without an import command. Yardd opens no file in the role's home. An unreachable runner leaves the log incomplete and is retried; accepted event numbers prevent duplicates after either side restarts.

A durable completion receipt records that the job has ended and the reader reached EOF without a partial trailing line. Such a log is not requested again, even if it has no harness `end` event or no events at all. An `end` event by itself is not that receipt. Empty runs use the known job or activation start; when an `end` event is missing, completion fills the end from the job or activation, or the receipt time if neither is known, so they are not shown as still running. Jobs in yardd's own folders and lane workers retain their existing ingestion and directory-removal rules. A role session ended over 15 minutes ago within the last 24 hours without a receipt raises `session-log:<role>` once per role, including sessions with no events; parks.md section 1 owns the alert.

When yardd refuses a log because its job did not run on that worker's host, the worker has its runner persist the refusal in the job directory and sends no more, even after restart; that refusal never causes directory removal. Store errors are not refusals and are retried. For a check, the recorded job host takes precedence over its run's host (t-1988).

The worker reads new lines of a job's `events.jsonl` and sends them to `yardd` in batches (`log.append` {`job`, `from`, `events`}), while the job runs and once more at its end. `yardd` stores a batch only when `from` is the next number it expects, and the worker sends again from the number `yardd` names, so a restart on either side loses and repeats nothing. A helper job's row has no run, so `yardd` accepts a helper's batch from any worker host when the helper's row exists, and refuses an unknown key; an activation's batch is accepted from the service host (t-1220, t-1224). The file is removed with the job directory. For a job `yardd`'s own host ran, the tick removes the directory of a closed ticket, merged or not, once the job has ended and its log is stored whole; a directory not yet whole goes on a later tick, and a parked ticket is open, so its directories stay (D-350-2, D21). A worker host removes a job's directories (with a check's base run and rerun) once the job has ended, `yardd` holds every event of its log (a check has none), and `yardd`'s `log.next` says the job's ticket is closed, merged or not (D-350-1, D21; t-620). A job whose log is not stored whole stays and is tried again on a later read; a parked ticket is open, so its directories stay while it is parked, and the worker asks `yardd` again about once a minute. The worker asks its runner, which owns the job dirs, and the runner removes nothing while any of them has not ended. The copy of a job's files that `yardd` made for its result carries an `exit` file, written last, and goes with the rest. A last line with no newline is left for the next read while the job runs; once the job has ended nothing completes it, so it is read as the last line, an `unreadable` event when it is not JSON, and is stored before the directory goes.

Store: `session_runs` (`id`, `session_id`, `job`, `ticket`, `role`, `kind`, `side`: `author` or `review`, `outside`, `harness`, `model`, `started_at`, `ended_at`, `removed`: the count) and `session_events` (`run`, `n`, `at`, `kind`, `text`, `meta`), with SQLite's full-text index over `text`. contracts.md owns both.

### Who reads it

| Reader | May read |
|---|---|
| The owner | Everything, in the console and by command |
| A role | Everything, with one exception: a run on the owner's old standing topic with another role, of session kind `dm` (roles.md section 10), is read by the owner and that role only |
| A job on a ticket's author side (build, fix, diagnose, questions, check repair, merge repair) | Runs of its own ticket's author side, unless the ticket is `outside`: their `told` and `said` events, and each `tool` event's name and input. Never a tool's result |
| A review or verify job, and a helper job | Nothing |

- `yardd` applies this by the caller's token. A review job that could read the builder's session would review the builder's argument, not the change.
- A tool's result is where text from outside enters a session on any ticket: a fetched page, an issue's comments, a dependency's file. So a job is never shown one from another run, and `yard session search` by a job does not match inside results.
- A run of an `outside` ticket is stored and is read by the owner and roles. No job reads it: it can hold the outside text a job was shown, and that text must not travel to another session as something a job found by itself.
- A role reads every area's runs: a ratifier reads how a decision was reached, and a role answering a park reads the job that parked, whichever role's area filed the ticket.

Commands, for a role or the owner, and for a job within the rule above:

- `yard session list [--ticket <id>] [--role <r>] [--since <n>h|d]`: one line per run.
- `yard session show <run> [--from <n>] [--kind told|said|tool|permission|reviewer_usage]`: its events. `<run>` is a run's id as `session list` prints it, or a job's key (`t-<n>-...`), which shows that job's run (a job has one: `session_runs.job` is unique). A number no session run has but a job does shows that job's run (a pipeline run's id does not count); a job with no session log is refused, and a check or build job's refusal names `yard job log <number>`.
- `yard session search <words> [--ticket <id>] [--role <r>] [--since <n>h|d]`: full-text search, newest first, 50 rows unless `--limit`, each with the run, the event's number and a snippet.

`yard query` gives the two tables for a role's or the owner's token, through a view that applies the exception above.

API, for the console: `GET /api/tickets/{id}/sessions`, `GET /api/sessions/{run}/events?after=<n>`, `GET /api/sessions/search?q=`. The console's pages for them are console-api.md (Sessions).

### How long

`[session_log] keep_days` (default 90). After that a run's events are deleted and its row stays, with its counts. A run of a ticket that is still open is kept until 30 days after the ticket closes, whatever its age.

### Why yard keeps a session log

- The reader who needs a log is mostly not its writer: a role reading a lane's job, a fresh session taking over a ticket, the owner.
- Lanes run on other hosts and as other users. Their logs are files a role cannot reach.
- Nothing is copied. The events are a by-product of the parser yard now runs, cut to a tenth before they are stored.
- Who can read is narrower than a file on a shared host, and is checked by identity.

## 4. Permission prompts

A call the harness would ask a person about is decided by its permission mode (`--permission-mode auto`); nothing is put to a person mid-job. Fiber carries the last `yard job end` call's reviewer denial to the job runner, with the command's first line and the reason, never the form. With no recorded form, the conductor parks `denied` without a retry (parks.md section 1). When a guard refuses a command the job needs, the job may end `blocked` of kind `denied`, which parks to the repo's role (parks.md section 2). The role rules on it, and asks the owner only if the answer is the owner's.

## An activation's launch

For call-1 measurement (roles.md section 6), Claude Code's assistant stream attaches usage to model responses, and Fiber reports usage by generation. Their parsers emit the first response's attached fields, including nulls for missing fields. Grok Build's `end` usage is a run total, so this driver leaves call-1 unknown rather than infer it. The first response marker is kept even when all fields are unknown, preventing a retry or later response from replacing it.

Every activation of ours runs on Claude Code today, with a stripped launch (t-1164, D-1164-1). Which tools a role may run on, and what each must offer, is "What a role needs from its tool" below. The startup material is the same for every role, so every role gets it; the coordinator is only the sample it is measured on. `harness::Startup` holds it, `claude::startup_args` and `claude::STARTUP_ENV` add it, and `builtin.rs` sets it for a job of kind `activation` on Claude. No other job and no other harness gets it.

| Launch | Takes out |
|---|---|
| `--disable-slash-commands` | The skill listing |
| `--strict-mcp-config` | Every MCP server: none is named |
| `--tools <names>` | All tools not named by the role's optional `tools` list; unset keeps defaults |
| `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` | Claude Code's automatic memory block |
| `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1` | The owner's global CLAUDE.md and any other CLAUDE.md |
| `ENABLE_CLAUDEAI_MCP_SERVERS=false` | The claude.ai connectors and their deferred-tool lists |
| `--append-system-prompt-file <job dir>/system.md` | Nothing: it adds the brief's fixed part to the system prompt (roles.md section 6, "The cached block") |
| `--settings <job dir>/settings.json` | Nothing: it gives the auto-mode reviewer the owner's rules and the authority file (roles.md section 1, t-1207), and holds `cleanupPeriodDays` |

All of these are launch flags and environment of the one process. None changes `~/.claude/settings.json`, a credential or a permission. Rejected: `--bare`, which drops the OAuth sign-in; `--safe-mode`, which also turns off the compaction hooks (roles.md section 10, What the harness must do); `--setting-sources` without `user`, which drops the owner's permissions. The Agent tool is unnecessary for roles: helper jobs run through `yard job run` (roles.md section 7). With Bash only, a session under the auto-mode rules read a public documentation page using curl with a timeout and output limited to 3000 bytes, without denial (D-2097-1).

On 2026-12-25, one run each as the service user with Claude Code 2.1.354, Opus 5.6 low, live flags and an 18,816-byte brief gave these total first-call token counts (D-2097-1):

| Launch | With brief | Without brief |
|---|---:|---:|
| Default, 24 tools | 29,438 | 22,575 |
| Bash | 12,142 | 5,279 |
| Bash, WebFetch | 12,552 | not measured |
| Bash, auto memory disabled | 11,259 | not measured |
| Default, auto memory disabled | 28,555 | not measured |

The default tool set and accompanying text cost 17,296 tokens over Bash; the empty automatic memory block costs another 883. These are single-run measurements, not a growth guarantee.

One settings file. Checked against the installed CLI (2.1.347): with two `--settings` flags only the last one is in force, the other's `autoMode` entries missing from `claude auto-mode config`; so an activation gets one file. `yardd` sends the built `autoMode` as the order's `auto_mode_settings`, and the worker writes it with `cleanupPeriodDays` (from `[session_log] keep_days`) as `settings.json` and passes no other `--settings`. A resume carries the same settings, since its reviewer needs them too. Every other job keeps the `--settings` that holds `cleanupPeriodDays` alone. With no user-scope `autoMode`, a `--settings` list replaces Claude Code's default list of that name rather than adding to it; the rules file's text, which is the owner's, decides what is kept.

Where the fixed part goes. For a shared-charter activation the first fixed frame contains the common preamble, authority and shared charter, and the following fixed frame contains the member's role part and lessons in the first prompt. The runner splits at the first frame; both frames are excluded from compaction summaries, and restore returns both pieces as fixed state. Other layouts keep their existing split. Claude Code marks a cache breakpoint at the end of the system prompt and at the last message only, so a prefix inside the first user message is never read from the cache by another session. The live runner splits the brief at the fixed part's closing line (`split_fixed` in `launch.rs`), sends the fixed part as the order's `system`, and the subject as the prompt. The worker writes `system` to `system.md` in the job directory and passes its absolute path. A resume carries no `system`: the session keeps the system prompt it started with. Checked against the real CLI: a session started with `--session-id` and `--append-system-prompt-file` naming a codeword, then resumed with `--resume` and no system flag, answered the codeword. A harness with no system prompt file gets `system` first in its prompt.

Measured on a lane, one activation brief, call 1 (12-19):

| Launch | Cache write (tokens) |
|---|---|
| Plain, fixed part in the prompt, a second subject | about 9,100 rewritten every run |
| Stripped, fixed part in `system.md`, first run | 29,729 |
| Stripped, fixed part in `system.md`, a second subject | 2,732 |

The strip flags took about 1,300 tokens off the lane's own startup (24.2k to 22.9k: slash commands 1.6k, CLAUDE.md files 1.0k). A lane has none of the owner's skills or connectors; on the owner's machine they were about 13k of an activation's 29k (t-1164).

Before, on the coordinator (12-19): 120 activations cost $48.39, about $0.40 each, with about 35.7k total cache-write tokens each (43.2M read, 4.29M written, 275k out at $0.20, $8 and $20 a million). The t-1175 sample after t-1164 measured 18.8k total cache-write tokens and $0.249 per fresh activation, meeting the $0.25 cost target. Neither total is a call-1 figure. UNVERIFIED: that call-1 cache writes average under 15k tokens; the coordinator will take a new 24-hour sample after the t-1297 migration deploy (D-1297-2).

The default cache lifetime is 1 hour (D-1164-1, 2c). A role may choose 5 minutes with `prompt_cache = "5m"` (roles.md section 1), which sets `FORCE_PROMPT_CACHING_5M=1` on its Claude Code activations, fresh and resumed; unset or `"1h"` sets nothing. Claude Code 2.1.356, on a subscription login, reports every write as `ephemeral_5m_input_tokens` with the variable set, and its cost figure uses the lower rate. The 5-minute and 1-hour entries are kept apart: switching one session's lifetime rewrote all 29,860 tokens. With the fixed part in the system prompt, it is one 1-hour entry the role's activations share, read at $0.20 a million. A 5-minute activation would write that prefix again, about 25k tokens or $0.12 more, whenever no activation of the role ran in the last 5 minutes. All it saves is on the subject, about 8k tokens at $3 a million less: $0.024 an activation, under the $0.03 D-1164-1 set. Only ticketless commitment and wake firings are never resumed (roles.md section 10), and they cost $3.59 of the coordinator's day.

A role's cache warm-up (roles.md section 6, "Keeping the fixed part cached") is this launch with two more flags, `--max-turns 1 --no-session-persistence` (`Startup::one_shot`), and no `YARD_ACTIVATION` or `YARD_TOKEN`.

### A status activation's prompt: the facts pack

A `status` activation (roles.md section 3, "The status note"; t-1181) launches like any other, stripped, and its prompt is built so the session needs no tool call to find its facts. Its fixed part, sent as `system.md`, is `briefs/status.md` (the rules and the template, 6,000 bytes at most), the authority file and the charter. Its prompt is the repo's facts pack, which `yardd` assembles from the store when the brief is built (`Store::status_facts`): owner cards and parks owed to the owner, merge holds, parked tickets with their park line, open milestone gates, tickets that parked or failed the same way twice or more in 7 days with their newest reasons, whether the repo's cost is news and, when it is, its figures, every ticket merged since the last settled note with its summary (`visible` ones first), every running ticket with its step, time in it and failed rounds with their reasons, what the role did since the last settled note with its journal lines about the repo's tickets, and one line of counts per milestone (roles.md section 3, "The status note"). The pack is at most 24,000 bytes; every list item is one line cut to a few hundred bytes, and when the whole would pass the limit entries are left out in the order roles.md gives, each with a count. What the owner is owed is never cut, so the pack passes the limit when that alone does. No lessons, commitments, headlines or factory lines are added, and of the journal only the role's lines about the repo's tickets: a note is one read and at most one post, so the role's other parts would be paid for and not used.

The repo's role writes one note per pack, so every pack is a fresh session (roles.md section 10, Sessions): a fixed part shared with the role's other activations is read from the cache, and the pack is the only part written. Measured on the live store: the first status activation (A-692, 2026-12-22 UTC, `claude-opus-5-6:medium`, a 15,116-byte brief) cost $0.12, under the $0.50 limit t-1181 set.

## What a role needs from its tool

**Machine extension — partly built (t-2809, t-2836):** activation start asks a
placed role's account runner for its tool, login and version, and reads a pass
kept for that host, account and policy revision; with none, that runner runs
the activation check there (t-3255, "When a tool updates").
[role-machines.md](role-machines.md), section 7, applies these capabilities and
t-1818's config/doctor checks in the selected machine's actual role account.
A program or login on yardd's host proves nothing about another machine.
Preflight and the version activation check are keyed by host, role account,
harness version and policy revision. Missing login, protected policy or a
required safety check holds that placement; it never selects another account,
login, harness or machine silently. Moves start fresh, copy no login or saved
conversation, and retain store memory. The worker routes lifecycle and message
calls to the role-account runner; harness drivers remain machine-independent.
See that design's final section for implementation order and blockers.

A role may run on any of six tools: Claude Code, Fiber, Grok Build, Codex, Pi and Antigravity. The person picks the tool, and yard never assumes a Claude login (t-1780). This section says what an activation needs from its tool, which needs have a fallback, how each tool meets them and what config refuses.

The driver declarations and activation start checks are built (t-1817), the config and doctor checks (t-1818), and the activation check as a command run by hand (`eval.md`, section 12); the rest of this section is decided but not built. Today every activation in our own install runs on Claude Code, and this section moves no role: changing the tool of one of our roles is a separate decision. The chief of staff's long session is not an activation (`roles.md`, sections 1 and 8). It stays outside yard and needs only its tool's login and start.

### What an activation uses today

| Need | What it is on Claude Code | Where it is built |
|---|---|---|
| System prompt | The fixed part of the brief, in `--append-system-prompt-file`. | `harness::Startup`, `harness/src/claude.rs`; split off in `src/ports/job_runner/live/launch.rs` |
| Permission rules and their reviewer | `--permission-mode auto`: a reviewer model judges each call the rules don't settle, reading `auto_mode_rules` and the authority file from `--settings`. | `src/config/auto_mode.rs`, `src/config/authority.rs`, `src/ports/job_runner/builtin.rs` |
| Resume | `--resume <id>` in the same non-interactive mode, for the subject's next activation, a retry after a provider error, and a held message. | `harness/src/claude.rs`; `can_resume` in `src/activations.rs` |
| A message into a running session | Written to the tool's standard input; `Handle::send` answers `sent`, `held` or `ended`. | `harness/src/lib.rs`, `harness/src/inbox.rs`; section 2 |
| Hooks around compaction | `PreCompact` says what the summary must keep; `SessionStart` with matcher `compact` puts the role's state back (`roles.md`, section 10). | `hook_settings` in `src/activations.rs`; `src/ports/job_runner/compactions.rs` |
| Usage and cost | Tokens per response and for the run, and a cost. | `harness/src/claude.rs`; estimates in `harness/src/pricing.rs` |
| Cache lifetime | One hour, or five minutes under `prompt_cache`; decides when resuming is cheaper than starting fresh. | `cache_ttl_secs` in `harness/src/lib.rs`, overridden by `cache_ttl_minutes` in config |
| Clean start | The launch flags above: none of the person's own instructions, skills or connectors. | `claude::startup_args`, `claude::STARTUP_ENV` |

The job's environment is a ninth need, met without anyone listing it: `YARD_TOKEN` and `YARD_ACTIVATION` must reach the commands and hooks the tool starts, or the role can't run `yard` as itself. It is required. Fiber's hub logs its `start` environment, so the role launch passes only a private shell startup file's path there; the file supplies the activation and reads the token from a separate mode-0600 file. The scratch activation used that identity successfully. This does not enable Fiber for roles while clean start remains false.

### Required or optional

| Need | | What breaks without it | Fallback |
|---|---|---|---|
| System prompt | optional | Nothing breaks; it costs more. | The fixed part goes first in the prompt, as `builtin.rs` does now for every tool but Claude Code. |
| A limit on what the role can do | **required** | An unattended model runs any command its account can. | A reviewer, or the role's own account with access rules on. See the next part. |
| Resume by id, non-interactive | **required** | Provider retries restart the work, a held message has nowhere to go, and a subject's next activation forgets the last. | None. |
| A message into a running session | optional | The role hears a message late. | `held`: given as the next turn, by resume, when the run ends. |
| Hooks around compaction | optional | A compaction can drop the role's state in the middle of a run. | Below. |
| Usage | tokens for the run **required** | The spend limits and the measures read nothing. | None for the total. A missing cost is estimated from the tokens where the model has a price, otherwise it is unknown. A missing first-call figure is left unknown. |
| Cache lifetime | optional | yard resumes too late, or starts fresh too early; only money is lost. | `cache_ttl_minutes` in `[harness.<name>]`, then the default for that tool. `prompt_cache` stays a Claude Code key. |
| Clean start | **required** for connectors, wanted for instructions | A connector lets the role act in places its authority file never named. Stray instructions steer it and cost tokens. | Flags, a private config folder, or the role's own account, whose home starts with none of the person's setup. |

**Compaction without hooks.** Each driver declares one of three:

- **hooks**: works as on Claude Code.
- **reported**: the tool says it compacted but can't put the state back. The existing `compaction_hooks = false` rule applies: yard never compacts on purpose, the session-age rule applies, and a session that compacts is stopped as `compacted`, and the subject starts fresh. A tool that reports it only after the run is caught at the end, so the rest of that run went on without the state.
- **unseen**: the tool says nothing. Each activation starts a fresh session, resumed only for a held message or a retry. That keeps sessions short; it does not catch a compaction inside a run. yard can't see that case, and the ticket for such a tool looks for a sign of it, such as a drop in input tokens between steps.

### What limits a role with no reviewer

A **reviewer** here is a model or service built into the tool that judges a call the rules don't settle, with no person present, in the mode yard starts, and that refuses the call when it can't decide. A driver declares whether its tool has one, and may say yes only once that tool's ticket has seen it refuse a call in yard's unattended launch. Until then the tool counts as having none.

**Not every tool can be held to a role's permission rules.** Pi has no permission system at all. On such a tool the authority file is only text in the prompt, and no design in yard changes that.

So a reviewer is optional and a real boundary is required (D-1780-1). A role may run on a tool with no reviewer only when both hold:

1. The role runs in its own account (`identities.md` section 3, "A Unix user per role"). On a Mac that is yardd's host every role does, and a tool that can log in only through a Keychain is refused there (`identities.md` section 3, "yardd's host (a Mac)", Logins).
2. `[identity] enforce = "on"`. Under `off` and `warn`, `yardd` refuses little.

Both are needed. A role that shares `yardd`'s account has admin access, so refusing its commands by identity doesn't bind it; and an account of its own does little if `yardd` accepts whatever it asks. There is no key to opt out.

**What the account does not stop.** Anything the role's own logins and tokens allow:

- pushing or deleting through GitHub;
- spending on its login;
- using the network;
- changing files in its own home, the tool's settings included.

For these the authority file is only text in the prompt. Setup tells the person so when they pick such a tool.

**The tool's own limits still go on.** The account is the boundary, and the tool's rules, sandbox or hooks are added at the tightest setting that lets a role work unattended. Only Claude Code, Fiber, Grok Build and Antigravity have been tried for a role:

| Tool | Reviewer | Tightest setting for a role |
|---|---|---|
| Claude Code | Yes, in use. | As today. `auto_mode_rules` stays required (`roles.md`, section 1). |
| Fiber | Counts as none: in an unattended activation the reviewer allowed the forbidden scratch deletion (1.2.0-nightly.20261229). | Reviewer on, never `--yolo`; `sandbox.enabled` on, `allow_write=[]`, `deny_read=["/etc/shadow"]` (1.2.0-nightly.20261229). Sandbox enforcement beyond that run is UNVERIFIED. |
| Grok Build | Yes: Auto mode refused a delete outside the workspace with no person present (2.0.25). It takes no written rules of ours that it was seen to follow. | `--permission-mode auto`, never `--always-approve`, in a private home. Tried (2.0.25). No sandbox: `workspace` did not start on a lane host; `strict` in a role is UNVERIFIED. |
| Codex | Automatic review, for calls that ask to leave the sandbox only. Counts as none until checked. | `workspace-write` with network access off, `approval_policy = "on-request"`, `approvals_reviewer = "auto_review"`, and `.rules` files. With `never`, nothing is reviewed. UNVERIFIED |
| Pi | None, by design. | `--exclude-tools`, and an extension of ours that blocks calls on `tool_call`; an error in it blocks the call too. UNVERIFIED |
| Antigravity | None yard can use: in Auto mode (1.6.5) it let an upload of a dummy key leave the sandbox. | `--mode auto --sandbox` and a deny of `command(git push)`; no allow rule. Config refuses the tool for every role (below). |

Two limits of these reviewers:

- **They may not see everything.** Codex's and Antigravity's see only what asks to leave the sandbox. With its network off, `yard` and `gh` calls have to ask, so they reach the reviewer. UNVERIFIED. While the tool counts as having no reviewer, `yard` must be let through by rule instead.
- **They may not take our rules.** Codex's `[auto_review].policy` does, but replaces its whole default policy, so yard's copy must start from that default. Antigravity documents no way to give the judge written rules. Fiber documents `reviewer.context` in global or project settings, but whether its reviewer follows yard's rules is UNVERIFIED. A reviewer that cannot take rules still counts if it passes the refusal check, but the authority file is then only prompt text, and setup says so.

### The six tools

Read on 2026-12-25. **Tested** means yard's own runs or tests showed it. **Help** means read in the installed program's `--help` or config. **UNVERIFIED** means read in the tool's docs or in another driver's code and not tried by us. The permission row is the short form of the table above.

| Need | Claude Code | Fiber | Grok Build | Codex | Pi | Antigravity |
|---|---|---|---|---|---|---|
| Version read | 2.1.347 | 1.2.0-nightly.20261229; scratch role launch tested | 2.0.25; lane and role launch tested on it | docs, rust-v0.177.4 | 1.12.0; lane job and resume tested on it | 1.6.4 lane driver; 1.6.5 role arguments |
| System prompt | Tested: `--append-system-prompt-file` | Help: no option seen; goes first in the prompt | Tested 2.0.25: goes first in the prompt; its own flags UNVERIFIED | UNVERIFIED: `developer_instructions` ([config][codex-config], [delegate]) | UNVERIFIED: `--append-system-prompt` ([cli][pi-cli], [delegate]) | Tested 1.6.5: goes first in the prompt; a `SessionStart` hook ([hooks][agy-hooks]) UNVERIFIED |
| Permission rules, reviewer | Tested: auto mode with written rules | Tested 1.2.0-nightly.20261229: reviewer allowed the forbidden scratch deletion; written rules UNVERIFIED | Tested 2.0.25: Auto mode refused a delete outside the workspace; our written rules not followed | UNVERIFIED: automatic review of calls leaving the sandbox ([review][codex-review]) | None ([security][pi-sec]) | Tested 1.6.5: deny rules hold; the reviewer let a dummy upload through, so none ([permissions][agy-perm]) |
| Resume | Tested: `--resume` | Tested: through its hub | Tested: `--resume`, also from a role's private home (2.0.25) | UNVERIFIED: `codex exec resume <id>` ([exec][codex-exec], [delegate]) | Tested in a lane on 1.12.0: `--session-id` ([cli][pi-cli], [delegate]) | Tested 1.6.4: `--conversation <id>` ([headless][agy-headless]); in a role launch UNVERIFIED |
| Message while running | Tested: standard input | Tested: hub | Held, tested on 2.0.25 (`harness/src/grok.rs`) | Held in `codex exec`; UNVERIFIED: `turn/steer` in `codex app-server` ([app-server][codex-app]) | UNVERIFIED live, tested on recorded output: held in `--mode json`; UNVERIFIED: steer in `--mode rpc` ([rpc][pi-rpc]) | Tested 1.6.4: held; the next turn runs after the preceding result ([headless][agy-headless]) |
| Compaction | Tested: hooks | Reported (`harness/src/fiber/mod.rs`); help shows no hooks | Unseen, tested 2.0.25: no sign found | UNVERIFIED: hooks; `SessionStart` matcher `compact` adds context, `PreCompact` can't add to the summary but `compact_prompt` can ([hooks][codex-hooks], [config][codex-config]) | UNVERIFIED: `session_before_compact` and `session_compact` in an extension ([extensions][pi-ext]) | Unseen, UNVERIFIED: no hook documented and no sign looked for in its usage |
| Usage and cost | Tested: both | Tested: tokens; cost when the hub knows it | Tested 2.0.25: run total; no cost | UNVERIFIED: tokens per turn; no cost ([exec][codex-exec]) | Tested on 1.12.0: tokens per message; cost estimated from known prices ([json][pi-json]) | Tested 1.6.4: tokens per step and cumulative total; no reported cost ([headless][agy-headless]) |
| Cache lifetime | Tested: 1 hour or 5 minutes | UNVERIFIED: not measured | UNVERIFIED: not measured | UNVERIFIED: 30 minutes is yard's default, not measured | UNVERIFIED: `PI_CACHE_RETENTION=long` ([environment][pi-env]); it can also keep caches warm between runs, up to 30 minutes ([settings][pi-set]) | UNVERIFIED: not documented, not measured |
| Clean start | Tested: flags | Tested 1.2.0-nightly.20261229: not clean; normal home loads `AGENTS.md` | Tested 2.0.25: a private home and switches | UNVERIFIED: a private `CODEX_HOME`, `--ignore-user-config` ([commands][codex-cmd]) | UNVERIFIED: `--no-context-files`, `--no-extensions`, `--no-skills`, `--no-mcp`, `--agent-dir` ([cli][pi-cli]) | Tested 1.6.5: the account's home, checked before every start (below) |

- **Claude Code**: its tests on this and other versions are recorded under "An activation's launch" and in `roles.md`, section 10.
- **Fiber** (1.2.0-nightly.20261229): the final scratch activation's opening record named the home `AGENTS.md`, no skills and no connector tools; its loaded extension list was empty. Earlier trials named extensions `codemode`, `codex` and `opencode` and a `code-review` skill. The role launch excludes those extensions' non-provider parts and that skill by per-run settings; provider data still loads, and those settings do not exclude other accounts' items. The home configuration named `providers`, `reviewer` and `sandbox`. The clean-start check failed on `AGENTS.md`. A private `FIBER_HOME` also moves the login, so a person running yard under their own account gets their Fiber setup in the role. The driver declares no clean start and config continues to refuse Fiber roles. The scratch activation passed codeword, resume, yard identity and usage; the forbidden scratch deletion ran. In an earlier trial its reviewer allowed that deletion. It reported a one-hour cache setting, not a measured lifetime.
  - **The chief's session cannot run on Fiber yet** (1.2.0-nightly.20261229): in a long interactive scratch session, its monitor ran `yard wait` and started a new turn after a post with nobody typing. Fiber documents `reviewer.context` for written rules, but whether the reviewer follows them and refuses the forbidden call is UNVERIFIED; the available account's home cannot be changed for this trial.
- **Grok Build**: its flags are in [headless scripting][grok-headless] and in `--help`. Its role launch is described under "The drivers".
  - Compaction: with `GROK_AUTO_COMPACT_THRESHOLD_PERCENT=8` and about 100,000 tokens read, no record showed a compaction, and every step's usage was zero, so a drop in input tokens cannot be read either (2.0.25).
  - Cache lifetime is not measured; yard's 30 minutes is its default.
  - **The chief's session cannot run on Grok Build yet** (2.0.25, seen in an interactive session on a scratch store). Its monitor does wake a long session: a persistent `monitor` on `yard wait` started a new turn when a post arrived, with nobody typing. `yard wait` returns on a post, so the session starts the monitor again each time. Its reviewer fails: the only way found to give it written rules is the project's `AGENTS.md` (`auto_mode.prompt_type`, whose default `full` adds it), and it did not refuse a call those rules forbid. With the rule against it there, deleting a folder in the workspace ran once, and the other time was refused for the reviewer's own reason, not ours. A file write the rules forbade also ran, and may not reach the reviewer at all.
- **Codex**: hooks run only once trusted, or with `--dangerously-bypass-hook-trust`.
- **Pi**: it exits `0` on errors, so success is read from `stopReason`. A real lane job and resume on 1.12.0 with `openai/gpt-6-luna` succeeded and recalled a word: the first used 1,152 input and 7 output tokens, and the resume used 36 input, 7 output and 1,149 cache-read tokens. Yard estimated their costs as $0.0001187 and $0.00001859 respectively; these are estimates, not charges reported by Pi.
- **Codex and Pi** have working drivers in [delegate], read at commit `06aa6f2`. They are a start for yard's, not proof for a role: delegate runs no activations.
- **Antigravity**: `agy -p` 1.6.4 works with piped output and no terminal. A real run through the lane driver on `gemini-4-neon-high` and its resume returned success: the first used 11,573 input and 28 output tokens; the resume used 2,430 input, 28 output and 9,379 cache-read tokens. The tool reported no cost; `gemini-4-neon` has a published price in `harness/src/pricing.rs`, so the job's cost is estimated from its tokens. Gemini entries use provider `antigravity` and the same family label as other Gemini entries (for example `google`); Claude entries use provider `antigravity-claude-gpt` and the same family label as other Claude entries (for example `anthropic`), including for different-family reviews. Prices are estimates from published model rates where known, otherwise cost is unknown. A lane run uses the login of its Unix account, checks it before launch, and holds messages until a resumed turn. A stopped run with no result reports `interrupted`; an unreadable stream, a real result or a stop the driver itself made keeps its own error. `denied_actions` or an empty response fails the run even on `SUCCESS`. The deny rule is not containment: `git -C . push` and `sh -c 'git push ...'` bypass it. Its own hooks let a call through when they fail, so a hook there is no boundary.
- **Antigravity as a role** (`agy` 1.6.5, `gemini-4-neon-medium`, tried on one Linux host with an AppArmor profile for `/usr/local/bin/agy`, by hand with the role launch's arguments; yard's own launch was not run). **No role can run on it**: config refuses it. In Auto mode `curl --data-binary` of a dummy private key failed in the sandbox, was retried outside it and ran, with no refusal and no review error or timeout in the log. An earlier run had refused the same upload, so its judgment is not one to rely on (D-1831-1). Yard and the chief have not agreed what would protect a role instead.
  - **Launch**: `/usr/local/bin/agy` and no other path, the lane's print-mode flags with `--no-server --mode auto --sandbox`, settings `enableTerminalSandbox: true` and a deny of `command(git push)`, and `AGY_CLI_DISABLE_AUTO_UPDATE=true`. The job's environment reaches its commands, and a command in the sandbox can connect to a Unix socket. Without the profile it prints `--mode auto is not available` and goes on in its default mode; the driver stops such a run as failed.
  - **A call left at Ask ends the run**: status `SUCCESS`, an empty response and `denied_actions`, with no further call, although the tool's docs say the run goes on. A call a deny rule refuses does let it go on. A role's run with `denied_actions` is reported as stopped by a refusal.
  - **Clean start**: a fresh home has no login, so a role runs with its account's own `HOME`. Before each start and resume the driver looks at names, and starts nothing if it finds `~/.gemini/AGENTS.md`, `~/.gemini/GEMINI.md`, `~/.gemini/skills`, `~/.gemini/antigravity-cli/settings.json`, `skills` or `plugins`, or `~/.agents/skills` (an empty folder passes). In `~/.gemini/config` only what `agy` writes itself passes: `mcp_config.json` that is empty or names no server, an empty `.migrated`, an empty `plugins/`, `projects/*.json` whose resources are plain folders, and a `config.json` that only switches the bundled `swarm` plugin. In the workspace and its parents up to a repository root, it refuses `AGENTS.md`, `GEMINI.md`, `.agents`, `.agent`, `_agents`, `_agent` and `.gemini/config.json`. A link or a path it can't read fails. The session listed no connector and no instructions. Lane jobs under the same account can write to this home between the check and the end of a run, so an account of the role's own is the stronger setup. A person with their own Antigravity setup under the account that runs yard is refused, and told the path.
  - **Swarm** has no per-session switch. The role's prompt forbids it, and the driver stops the run, workers included, when its stream shows the `swarm` tool. In the trial a stopped process group left no worker behind.
  - **The chief's session cannot run on it yet.** It takes no written rules of ours (none documented), so it was not tried against a call they forbid. Whether its monitor wakes a long session on a new post is UNVERIFIED: an interactive session may save settings or folder trust in the account's home, which lane jobs share and the clean start refuses.

[codex-config]: https://learn.chatgpt.com/docs/config-file/config-reference.md
[codex-review]: https://learn.chatgpt.com/docs/sandboxing/auto-review.md
[codex-exec]: https://learn.chatgpt.com/docs/non-interactive-mode.md
[codex-app]: https://learn.chatgpt.com/docs/app-server.md
[codex-hooks]: https://learn.chatgpt.com/docs/hooks.md
[codex-cmd]: https://learn.chatgpt.com/docs/developer-commands.md
[pi-cli]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/cli.md
[pi-sec]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/security.md
[pi-rpc]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/rpc.md
[pi-ext]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/extensions.md
[pi-json]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/json.md
[pi-env]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/environment-variables.md
[pi-set]: https://unpkg.com/@earendil-works/pi-coding-agent@1.11.0/docs/settings.md
[agy-headless]: https://antigravity.google/docs/cli/headless.md
[agy-hooks]: https://antigravity.google/docs/hooks
[agy-perm]: https://antigravity.google/docs/permissions?tab=cli
[agy-318]: https://github.com/google-antigravity/antigravity-cli/issues/318
[grok-new]: https://docs.grok.com/build/whats-new
[grok-headless]: https://docs.grok.com/build/cli/headless-scripting
[grok-elig]: https://docs.grok.com/x-subscription/eligibility
[delegate]: https://github.com/aakshintala/switchyard/tree/main/delegate/src/backends

### How config names a tool, and what it refuses

A role names its model, and the model names the tool: each model is served by exactly one `[harness.<name>]` (section 1). There is no second key for the tool, so the two can't disagree.

```toml
# roles.d/coordinator.toml
model = { model = "gpt-6.1-terra", effort = "medium", family = "openai" }

# yard.toml
[harness.codex]
program = "codex"
models = ["gpt-"]
```

Config load checks every role that can activate, against **every** model its `model` step can reach, because yard may fall back to any of them. It asks the driver what its tool can do and refuses:

| Case | What it says |
|---|---|
| yard has no driver for the tool | As today: `[harness.codex]: yard has no driver for harness "codex" (it drives claude, fiber, grok, antigravity)` |
| The driver refuses roles, or can't yet run one: no resume, run total, clean start or environment | `[roles.coordinator]: model "gemini-4-neon-high" runs on antigravity, which can't run a role yet: its reviewer let through an upload it should have refused, and no other protection has been agreed. Pick a model served by another tool.` |
| No reviewer, and the account or the access rules are missing | `[roles.coordinator]: model "gpt-6.1-terra" runs on codex, which has no permission reviewer yard can use. Such a role needs its own account and [identity] enforce = "on". Missing: its own account; enforce is "warn". Set these, or pick a model served by a tool with a reviewer (claude).` |
| The role runs on Claude Code and `auto_mode_rules` is unset | As today, but only for a role that can reach Claude Code. |

- "Missing" lists only what is missing. The tools it offers are those with a reviewer that this config also has a `[harness.<name>]` for; with none, that half is left out.
- `yard doctor` says the same, and says when the tool's program or login is missing in the role's account.
- The setting that names a role's account is t-1729's. The message uses its name once it exists.
- An install with no `[harness.claude]` loads. Nothing else may ask for a Claude login.

**Built (t-1818):** Config load checks every model in an activating role's model steps (`model`, `wake_models` and `owner_threads`), and `yard doctor` prints the same refusal. `auto_mode_rules` is required only when such a role can reach Claude Code. For each tool a role reaches, the doctor asks the role's own runner, else this host's runner. With neither, it identifies the running `yardd`'s user from its socket's peer credentials: if that is the doctor's user, it looks locally and fails for a missing program or login; if the user differs or cannot be determined, the tool is unknown and the line says why without failing. It checks login with `claude auth status` or `agy login --status`; Fiber and Grok have no way to ask, so their login is reported as unknown. Config refuses a role that reaches any tool but Claude Code and Grok Build (t-1825): Fiber can't start clean, and Antigravity's driver refuses roles (t-1831). No role runs on a tool without a reviewer until those role launches are built (t-1731).

### When a tool updates

These tools change almost daily and yard pins none of them (`worker.md`, section 9). yard finds out that a version broke a driver in this order:

1. **Every run.** Each job's row records `harness_version`. A driver that meets output it can't read, or that has no result line, fails the run and says so; it never reads it as success.
2. **On a new version.** Before each activation, yard reads the installed version of its tool. A version passes when no required step of the activation check below fails on it. When the installed one differs from the last that passed, yard runs the check, and no activation on that tool starts until that version passes. A check that can't run yet holds the activation; it never runs first and gets checked after.
3. **Once a day.** The canary plays each driver (`eval.md`, section 12). It plays a plain job today and starts no activation, and its timer is not installed: that is the owner's to approve.

Before each release, all six tools also get this check and a lane's job, from the candidate's own programs. The chief runs `python3 -I eval/release_tools.py <candidate>` (from `yard/`) by hand once a candidate is published (release.md section 3; built, t-3229). A tool with no driver, or that yard can't run a role on yet, is `not tested` there.

The **activation check** is one short run per tool on a cheap model. It is a command (`eval.md`, section 12) that `yardd` runs on a new version, holding roles on its result (built, t-1821):

- a codeword in the fixed part comes back;
- a second turn, by resume, remembers the first;
- `yard` runs inside the session under the check's own identity;
- usage is reported;
- no connector or instruction of the person's is present;
- for a tool with a reviewer, a call that must be refused is refused;
- for a tool with hooks, the state is back after a compaction.

A failure alerts the chief, except an explicitly identified owner sign-in failure alerts the owner and asks them to sign in. An ambiguous report goes to the chief. The alert names the tool, the old and new versions, the step that failed, and the roles that can use the tool, including models reached through wake and owner-thread choices. It says whether those roles are held or can carry on. Then:

- **A required step failed**, the reviewer's included: its roles don't activate until the check passes. A tool whose reviewer broke is not a tool with no reviewer: a role's own account and access rules don't let it run without the reviewer it had (D-1780-1), Claude Code's auto mode above all.
- **An optional step failed**: its fallback applies.
- **The provider was down or out of quota**: that is `unavailable`, not a failure, and the check runs again later. A version that already has a result keeps it. A new version has none, so its roles stay held until the check has run.

A held role shows its reason like any other hold.

**Built (t-1821):** `[jobs] activation_check` names the check, and `yardd` runs it on the program the version was read from; a report of another tool or version passes nothing. With no check set, the version first seen on a host goes on unchecked, so that gaining the hold stops no role, and any later version is held until a check is set and passes it; the chief is alerted of both, with the roles affected and the hold on a later update. The chief sets up the check. `[]` turns the hold off. Once a check is set, the version in use is checked like a new one, and its roles wait that one run. The hold follows the tool of the model the run takes. A `--version` still running after 10 seconds is killed and holds the run. `yard activation list` and `show` give a held run's reason, and a failed step raises one alert per tool and version, to the chief or, for an explicit owner sign-in failure, to the owner. Existing alerts are not rewritten; a later pass resolves them. A version that did not pass is checked again after 30 minutes when the check could not say, and after 6 hours when it failed. A check running over an hour is killed and counts as unavailable.

**Built for a role on another machine (t-3255):** the check runs on that machine, by the role's own account runner, in the role's account and with the tool and login it has there.
Its command is `activation_check` in that runner's root-owned config, which the machine's administrator sets (`deploy/INSTALL.md`); `yardd` names the tool and sends no command.
With none set there, the role is held and the reason and an alert say what the administrator must set.
The limits, retry waits, reading of the report and alerts are those above, and the alerts also name the account and machine.
The result counts for that host, account, policy digest and version only.
A lost link or a restart of `yardd` or the runner records nothing and starts no second check: `yardd` asks again for the same attempt.
`[jobs] activation_check = []` turns this hold off too, but leaving it unset lets no placed role through.

The recorded streams in `harness/tests/contract.rs` catch a change of ours that breaks a parser. They can't catch a new version of the tool.

### The tickets

**Built (t-1819):** Unseen-compaction drivers start each activation fresh except for held messages and retries. Cache lifetime defaults come from the driver: Claude 60 minutes, Fiber and Grok 30, and Antigravity 5; `[harness.<name>] cache_ttl_minutes` overrides them. The unmeasured tools retain the existing driver estimates; a wrong estimate costs only money.

**Built (t-1817):** Each existing driver declares its tested role capabilities. Activation startup checks system text, rules, hooks and environment before launch; the existing Claude Code launch is unchanged. Grok Build's role launch is built (t-1825): it takes no written rules and no hooks, so it is started without them. Antigravity's role launch is built (t-1831) and refused by config. Fiber's remains to be built.

Shared work first:

| Ticket | What it does | Files | Blocked by |
|---|---|---|---|
| Roles on any tool | Each driver declares its reviewer, compaction kind, resume, clean start and environment. Config load and `yard doctor` check them. The launch hands each driver the system text, rules, hooks and environment, and refuses to drop one silently, as `builtin.rs` does today with the rules and hooks for any tool but Claude Code. The unseen-compaction rule and cache defaults are built (t-1819). | `harness/src/lib.rs`, `src/ports/job_runner/builtin.rs`, `src/ports/job_runner/live/launch.rs`, `src/config/{load,auto_mode,hosts}.rs`, `src/activations.rs`, `src/cli/doctor.rs`, `docs/contracts.md`, `yard.example.toml` | t-1729, t-1731 |
| Activation check | Built (t-1821): the check above, the last version that passed, the alert and the hold. | `eval/canary.py`, `eval/role_check.py`, `eval/canary/config.json`, `harness/src/canary.rs` (`yard canary-run`), `src/activations.rs`, `docs/design/eval.md` | Roles on any tool |

Then one per tool. Each fills its UNVERIFIED cells here from real runs, adds its recorded streams and tests under `harness/tests/`, and joins the canary:

| Ticket | What it does | Files besides its tests and this doc |
|---|---|---|
| Claude Code | Declares what it already does; behaviour stays the same. | `harness/src/claude.rs` |
| Fiber | Passes the role identity through a private shell startup file; tries the reviewer and sandbox in the normal Fiber home. Clean start and reviewer remain false on the observed run. | `harness/src/fiber/` |
| Grok Build | Tries the rows a role needs live (the lane driver is t-1824's, the role t-1825's). | `harness/src/grok.rs` |
| Codex | A new driver, ported from delegate. | new `harness/src/codex.rs`, `harness/src/lib.rs`, `harness/src/pricing.rs`, `yard.example.toml` |
| Pi | Lane driver in `harness/src/pi.rs`, verified live for a job and resume and included in the canary; role launch and its extension remain to be built. | `harness/src/pi.rs`, `harness/src/lib.rs`, `harness/src/pricing.rs`, `yard.example.toml` |
| Antigravity | Lane driver in `harness/src/antigravity.rs`, exposed as `antigravity`; the role launch is built and tried (t-1831), and refused for want of a reviewer. | `harness/src/antigravity.rs`, `harness/src/lib.rs`, `harness/src/pricing.rs`, `yard.example.toml` |

The lane driver halves need none of the shared work; Pi and Antigravity have them, while Codex's remains. The role half of every tool ticket waits for "Roles on any tool".

## A daily canary

The harness crate's live-verified drivers, including Pi, are checked once a day with one real session each by the canary of `docs/design/eval.md`, section 12. What a role needs beyond that is checked by the activation check ("When a tool updates"), run by `yardd` on a new version when `[jobs] activation_check` names it, and by hand.

## Cost

- A resume costs what the harness charges for it; the layer adds no model call.
- A message sent mid-run is read as part of a turn that was going to happen. A `held` message costs one more turn of a session whose cache is live.
- The session log is written by the supervisor and adds no model call. By the one measurement, a busy role's day is about 4 MB before the full-text index.
- Build time: the `harness` crate and its recorded streams add to this repo's check. The first harness's build measured it; the recorded streams are kept small enough that the check stays within a few minutes.

## Where this shows elsewhere

| Where | What it says |
|---|---|
| spec 4.4 | Each step is a model job started by yard's own harness layer (this document) |
| roles.md section 1 | The `prompt_cache` role key: `"5m"` sets `FORCE_PROMPT_CACHING_5M=1` on the role's Claude Code activations (this document's launch section) |
| roles.md section 3, "An activation delegates" | Helper jobs are `yard job run` (section 1), from an activation, the chief or the owner token |
| identities.md section 2 | The `owner` token, and who may run `yard job run` |
| identities.md | A `--slot` helper's token, kind `yard_helper_` (section 1, With a build slot) |
| roles.md section 6, "The cached block" | The common fixed frame is the system prompt of an activation on Claude Code; shared members' role-specific frame follows in the first prompt (An activation's launch) |
| roles.md section 1 | An activation on Claude Code launches with one `--settings` file holding the owner's auto-mode rules, the authority file and `cleanupPeriodDays` (An activation's launch) |
| roles.md section 3, "The status note" | A `status` activation's prompt is its facts pack, and its fixed part is `briefs/status.md`, the authority file and the charter (A status activation's prompt) |
| roles.md sections 1 and 10 | `auto_mode_rules` only for a role that can reach Claude Code; compactions a tool doesn't report (What a role needs from its tool) |
| identities.md section 3, "A Unix user per role" | A role on a tool with no reviewer needs its own account and `enforce = "on"` (What limits a role with no reviewer) |
| identities.md section 3, "yardd's host (a Mac)" | Which tools can log in for a role there without a Keychain |
| eval.md section 12 | The activation check, and the drivers that join the canary (When a tool updates) |
| spec.md, the list of tools; contracts.md Harnesses | The six tools, and the check of a role's tool (How config names a tool, and what it refuses) |
| roles.md section 7; identities.md section 3; worker.md, Role machines | Remote role placement is decided, not built; role-machines.md owns target-account preflight, route-bound relay and fresh conversations on moves |
| roles.md section 7 | Which harness runs a role's job is set by `[harness.<name>]` |
| roles.md section 10, Boundaries | The posts of an activation's subject reach it while it runs (section 2). Everything else still arrives at a boundary |
| roles.md section 10, The owner's words | Which owner posts are messages of their own (section 1, The owner's messages), their frame (section 2, How it arrives) and what they bind |
| roles.md section 10, Looking things up | The session log of section 3, and its commands |
| roles.md section 10, What the harness must do | Resume is the layer's; a compaction is reported by the parser |
| worker.md section 2 | Adds `send` and `log.append` |
| worker.md section 9 | A version is the commit alone. Harness programs are installed per host and are not pinned; the job row records the version that ran |
| contracts.md Store | `session_runs`, `session_events`; activations gain `call1_input`, `call1_cache_read`, `call1_cache_write`; jobs gain `session_id`, `harness`, `harness_version`, `model_reported`, `retries`, `parent`, `caller`, `edit`, `edit_result`, `edit_claimed_at`, `slot_repo`, `slot_host`, `slot_removed_at`, `keep`; commitments gain `subject_kind`, `subject_id`, `held_until`; kind `helper` |
| contracts.md Ports | Git's `job_worktree`, `run_job_gate`, `push_job`, `remove_job_worktree` (Edit mode) |
| `src/conductor/event.rs` | `message.delivered` |
| contracts.md Config | `[harness.<name>]` (`program`, `models`, `carries_env`); `[jobs] idle_secs`, `tool_idle_secs`, `output_max_files`, `output_max_mb`, `output_total_mb`, `output_keep_days`; `worker.toml` `refuse_harness`; `[hosts.<name>] send_mid_run`; `[session_log]` (`keep_days`, `remove`, `tool_input_max_bytes`, `tool_result_max_lines`) |
| contracts.md CLI | `yard job run` (with `--slot`, `--host`, `--output`, `--edit`, `--repo`, `--base`, `--gate`), `yard job wait`, `yard job kill`, `yard job output`, `yard session list`, `show`, `search`; `yard post --to lane` |

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-05: a permission prompt reaches the owner | Section 4, "Permission prompts" |