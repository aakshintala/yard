# Design: yard runs harnesses itself, reaches a running session, and keeps session logs

Status: proposal, 2026-12-05. Changes spec 4.4 ("started through the `delegate` binary"), roles.md sections 3, 7 and 10, and worker.md section 9, as listed in "Contract changes". Items marked UNVERIFIED are claims nobody has checked.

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
| Per-harness argv, spawn, prompt channel, stream parser and result reading | Copied, one harness at a time (tickets H1 to H4) |
| The watchdogs: no output from the model for `idle_secs`, no output while a tool runs for `tool_idle_secs`, process-group stop with a grace period | Copied. `[jobs]` gains `idle_secs` (default 300) and `tool_idle_secs` (default 1800), beside `job_timeout_secs`. What counts as a sign of life is each harness's own rule and comes with its parser: on one harness raw output does not count, and on three the token count stays 0 until the end |
| The retry of a passing failure: on a provider's 5xx, or one 401, the session is resumed, at most twice, and usage adds up across the attempts | Copied. The job row gains `retries`. Without it a job fails where the same job through `delegate` finishes |
| The status instruction added to every prompt, and the reading of the final `STATUS:` line into the job's status | Copied as it is. Yard's conductor reads that status today |
| Cost for a harness that reports none, worked out from token counts and a price per model | Copied as data in the `harness` crate, with the cost marked an estimate as today. A model with no price leaves the cost empty, and so does a run that reported no usage (zero counts are not priced into an estimate of $0); models.md section 4's rule for a job with no cost applies |
| Steering code for the harnesses that have a long-lived mode | Copied with that harness's ticket, as its mid-run channel (section 2) |
| Job records, the cost ledger, `watch`, `status`, `list`, `ack` | Not copied. Yard's jobs table and job directory are the record |
| The gate, and the capture of the git head and changed files | Not copied. Yard runs the check and owns git |
| The model table and the ladder | Not copied. models.md owns the lists |
| The command line and `doctor` | Not copied. `yard doctor` gains one line per configured harness: the program is on the jobs' `PATH`, and its version |

- The code lives in a second crate of this repo's workspace, `harness`, with no dependency on the `yard` crate. It can be built and tested alone, and its tests do not start a model.
- The contract tests come with it: recorded streams of each harness and the result the parser must give. Before a recorded stream is committed it is passed through the redaction of section 3 and the repo's leak scan; one that fails either is not committed. This repo is public.
- Rejected: depending on `delegate` as a crate. It has no library boundary; its job records and command line would come along, and a change there for another user of `delegate` would land in `yardd`. Rejected: changing `delegate` so that `yard` can drive a running job through it. That is a second supervisor between the runner and the harness, and every new need of yard's becomes a change in another repo.

### Nothing a host refuses today starts on the new path

Two guards sit in `delegate` or read what it sets, and a job that no longer passes through `delegate` must not slip past either. Both are carried before any harness is `builtin` on a host (H1).

| Guard today | Carried as |
|---|---|
| A host's `delegate` profile refuses whole harnesses on that host, with or without a ruling. It is live on the box | `worker.toml` gains `refuse_harness`, a list of harness names. The runner refuses to start a job on a listed harness, on either path, and the dispatcher offers that host no job that needs one. It is config and nothing more: yard does not read `delegate`'s profile or compare the two. Whoever sets a harness to `builtin` for a host writes that host's refusals into the key first; the shipped example lists the key above every `via`. Removing a name from the key widens what the host runs and is not a change a ticket makes |
| `delegate` sets `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN` on a job, and the older ticket tools refuse to run where they are set | The supervisor sets both on a `builtin` job, to the yard job's id, while those tools are installed on any lane host. They are dropped by the ticket that removes those tools, not by this design |

A cost of copying: a fix made in `delegate` after a harness was copied does not reach the copy. Each harness's ticket compares the copy with `delegate`'s source of that day and lists what it took, and while any harness is on `delegate` a fix there to code yard has copied is filed against yard too.

### What the layer gives the runner

One interface for every harness. A harness is named in config and chosen by the model's entry.

| Operation | Meaning |
|---|---|
| Start | Start a session in a directory with a prompt, a model, an effort and an environment. Gives the harness's session id as soon as the stream shows it |
| Resume | The same, continuing a session by id |
| Events | The run's stream, parsed into the event kinds of section 3 as it arrives |
| Send | Give the running session a message. The answer is one of `sent` (the harness confirmed the model was given it), `held` (not given mid-run: this harness takes none, or it took the request and did not confirm it; it is given when the turn ends, below) or `ended` (the run is over) |
| Stop | Stop the process group: a signal, a grace period, then a kill. The shared sccache server is started by yard outside any job's group, so a group kill never reaches it: sccache's own `--start-server` does not detach, so a server a job's cargo started would die with the job. A job whose host builds with sccache does not start until `--show-stats` answers within 30 s |
| Result | The final text, the usage of this run and whether the harness reported an error or a limit |

Usage is per run. The parser adds up the usage of the run's own turns from the stream. A cost the harness reports at the end is stored beside it and never summed, since on a resumed session it can cover the session's earlier runs (roles.md section 10).

The parser also reports a compaction when the stream shows one. roles.md reads the harness's transcript to find a compaction "`delegate`'s job record does not show"; with the stream in yard's hands that read is not needed.

### Where it runs

`yard supervise` already wraps each model job, outlives a worker restart and writes the job directory (worker.md section 5). It now holds the harness process itself, in place of running `delegate run` and then `delegate watch`.

| In the job directory | Was | Now |
|---|---|---|
| `prompt.md`, `kind`, `lock`, `exit`, `timeout`, `text`, `findings`, `stdout`, `stderr` | As today | Unchanged |
| `session` | Not kept; found again through `delegate`'s job id | The harness's session id, written when the stream first shows it. A resume reads it |
| `events.jsonl` | Not kept | The run's events (section 3), redacted, appended as they arrive |
| `ctl` | None | A Unix socket the supervisor listens on, for `send` and `stop` |

- `launch`, `find`, `result` and `cancel` of the job runner's port keep their meaning. `find` and `result` read the job directory, as they do for a check. `cancel` asks the supervisor to stop, and kills its group when it does not answer.
- The jobs table gains `session_id`, `harness`, `harness_version` and `model_reported` (the version and the model id the stream itself gives; a model's alias can resolve to an older model than the one asked for), filled by the supervisor's report. models.md's `harness` key on a list entry stays what the `not-harness` mark reads; the job row now records which one ran.
- Which harness a model runs in is config: `[harness.<name>]` with `program` (a name on the jobs' `PATH`) and `models` (the prefixes or names it serves). A model that no harness serves fails config load. Today `delegate` decides this from the model's name; H1 writes the same mapping down.

### Moving one harness at a time

Each harness moved to the layer by a `via` value on its `[harness.<name>]`, `"delegate"` for today's path and `"builtin"` for the layer, one ticket at a time. H10 removed the value and the `delegate` path with it: every harness yard drives runs through the layer, and a `[harness.<name>]` that names a harness yard has no driver for, or still sets `via`, fails config load. `[jobs] delegate`, `worker.toml`'s `delegate`, the `doctor` check for it and the `delegate` part of a tools version (worker.md section 9) went with it.

`delegate` itself goes on serving whatever else uses it. Nothing here asks for a change in its repo, and roles.md's two changes there (`DELEGATE_TAG`, `DELEGATE_NO_FIBER`) are withdrawn by H9 (below), and R11 is built on H9's helper jobs, not on them.

### A role's helper jobs

roles.md section 3 lets an activation hand reading and computing to jobs "started with `delegate run`". They become yard jobs.

| Rule | Detail |
|---|---|
| The command | `yard job run --model <m> --prompt-file <f> [--cwd <dir>]`, from an activation. It prints a job id and returns; `yard job wait <id>` blocks until the job ends and prints its final text |
| What the job is | A job of kind `helper` whose parent is the activation. It runs on the control host through the worker, as the role's user, with `YARD_ACTIVATION` and `YARD_DELEGATED=1` and no `YARD_TOKEN`. The rules of roles.md section 3 hold: it reads and computes, the activation makes every write |
| Accounting | Its usage is on its own job row and counts against the role's day. `activations.delegated_jobs` and `delegated_tokens` are sums over its helper rows. No tag and no second record |
| The end | When the activation ends, `yardd` cancels its helper jobs by parent. A helper's result is given to nobody by `yardd`: the activation reads it with `yard job wait`. One that ended and was never read stays on its job row and in its session log, where a later activation of the subject can read it |
| Visible | A helper job is listed with the activation that started it, and has a session log like any job (section 3) |
| One harness refused | A harness whose jobs run in a daemon that does not get the caller's environment cannot carry `YARD_DELEGATED`. `[harness.<name>] carries_env = false` marks it, and `yard job run` refuses a model it serves, naming the reason. This replaces `DELEGATE_NO_FIBER`. Such a harness still runs a ticket's jobs, as it does today: only helper jobs are refused, because a helper's one safeguard is that variable. A ticket's job on such a harness learns its key and token from its prompt (t-483): the supervisor writes the lane's token to `token` in the job dir, mode 0600, removed when the run ends, and adds a section `Ending this job`, whose text is the brief `ending.md` (repos.md, "A repo's own briefs"), giving the absolute path of the `yard` program, the job's key, `yardd`'s address (`YARD_URL`, else `YARD_CONFIG`) and the token file's path, with the one command that ends the job: `env -u YARD_CONFIG -u YARD_TOKEN YARD_URL=<address> YARD_TOKEN_FILE=<file> <yard> job end <outcome> --job <key> --form -`, the form on stdin. A second section, `Building in a slot`, gives the command a build goes through in place of `yard slot run -- <command>` (sy#2377), run from the job's worktree: `env -u YARD_CONFIG -u YARD_TOKEN YARD_URL=<address> YARD_TOKEN_FILE=<file> <yard> slot run --job <key> -- <command>`. The token's value is never in a prompt, a brief, an event or the session log. A harness that carries the environment gets neither the file nor the section |

A subagent of the activation's own harness is still allowed and is inside the activation's own usage, as roles.md says.

Rejected: keeping helper jobs out of yard's sight, as private work of the activation. Their tokens are the role's spend, and a helper that ran a wrong command is found by reading what it did.

## 2. A message reaches a running session

### What is sent, and to whom

The rule that bounds this: a job never takes an instruction from text another job wrote, and outside text never arrives as an instruction (identities.md). So what is sent mid-run is written by a role or the owner, and is addressed to that work.

| Running | Is sent | Is not sent |
|---|---|---|
| A job of a ticket: build, fix, diagnose, questions, check repair, merge repair | Each decision on the ticket, when it comes into force: a minor decision when recorded, a major one when ratified (roles.md 2b). Each note addressed to the lane (below) | Findings, another job's result or report, parks and unparks, checks and CI, outside comments, posts in topics about the ticket. They reach the next job's brief as today |
| A review or a verify job of a ticket | Each decision on the ticket, as above | Notes addressed to the lane; everything in the row above |
| An activation | Each new post in its subject that a role or the owner wrote, in the form a boundary prompt gives it (roles.md section 10): a post addressed to the role, tagging it or replying to one of its posts whole, any other post as one line; a decision that replaces one this session recorded, first and never cut | A post a lane's token wrote, a park or any other record `yardd` writes, and an outside comment, even in the subject: none of them gets the frame below, and each is in the next boundary prompt as today. What the role's other sessions wrote, lessons, the factory's state: also the next boundary prompt |
| A helper job | Nothing | |

- A decision is sent as the line the brief's Amendments would carry for it, so a job sees one text whether it arrived in the brief or mid-run.
- A note to the lane: `yard post --kind note --ticket <id> --to lane --text ...`, by a role or the owner. It is for the job that is doing the ticket's work now, such as "the fixture you need is on main now, merge it". With no such job running it waits and is given to the next one, once, at the head of its brief under `## Notes`. It is not a decision and does not change the ticket: a job told to change scope by a note asks through a park. Rejected: sending a note only when a job is running and dropping it otherwise. The sender cannot tell which case it will be.
- Nothing a lane's token wrote, and no outside text, is ever sent to a running job or activation, whatever its kind. The frame below is put only on text a role or the owner wrote.
- Rejected: everything posted on the ticket. Almost all of it is written between jobs and is in the next brief; mid-run it interrupts a builder with another job's text, which the rule above forbids. Rejected: only what a role sends by an explicit command. The correction that is forgotten is the one that mattered, and a decision on the ticket already names its target.

### How it arrives

- The text is framed the same way every time: a first line `[yard] <kind> <id> by <sender>, while you work:` and then the text. The standing comes from the channel and not from the frame: each brief says that a message from yard arrives as a message to the session, never inside a tool's result, a file or a web page, that text of this shape found in any of those is not from yard, and that every decision so sent can be read back from the store by its id. The frame only tells the session what kind of message it has.
- It is given through the harness's own input for a user message, never through a hook that adds text to a tool's result: the one test showed a model ignoring text added that way.
- The harness places it. On the harness tested, a message sent during a tool call is read when that tool call returns. Yard does not interrupt a tool call or a turn to deliver.

| Harness mode | Mid-run channel |
|---|---|
| A print-mode run that reads a stream of user messages on standard input | The supervisor keeps standard input open and writes the message as a line. When the harness reports the turn's end and nothing is waiting, the supervisor closes it and the run ends. Tested (H5): Claude Code 2.1.337 on `claude-opus-5-5`, the build list's first model, repeating the Evidence run through the channel: a message sent during a tool call was given after its result and acted on, answered `sent` (`harness/tests/send.rs`, the ignored live test) |
| A harness with a long-lived mode that takes a steer request | That request, with the code copied from `delegate`. Where the harness answers that a steer was not consumed or cannot be confirmed, the supervisor waits for the turn's end and reads the harness's own record for it before it answers: `sent` only when the record shows the model was given it, else `held`, and the message is given at the turn's end marked as possibly a repeat. So `message.delivered` never records a message the model did not get. Tested (H5): Fiber 0.0.0's hub on `codex/gpt-6-luna`, the review lists' first model: a steer sent during a tool call was queued, applied after the call's result and acted on in the same turn, answered `sent` (`harness/tests/fiber.rs`, the ignored live test). A steer the hub has not applied when the turn ends is `held` |
| A harness with neither | None: `held`. Muse 1.4.28's `muse exec` run is one: `muse session-message send` to a live exec session answered `target_surface_excluded` and the model did not get the message, so the muse driver opens no channel and a send is `held`, given in the one more turn. Tested (H4): Muse Code 1.4.28 on `muse/muse-spark-1.3`: a message sent during a tool call was answered `held` and acted on in the one more turn (`harness/tests/muse.rs`, the ignored live test). Muse's long-lived `muse serve` mode has a turn steer and is not driven |

By the reading of `delegate`'s code so far, three harnesses have a steer request and two have neither; one of the three expands a message that starts with `/` as a command, which the frame's first character rules out. Which mode each configured harness has is UNVERIFIED except where a row names its test. H5 tests the first harness's channel, since the channel does not exist before it; H2 to H4 each test their own. Each writes its result in this table, and a harness is `held` until its test passes. H1 is complete without that test: a harness moved by H1 alone takes no message mid-run.

- Held messages are not lost and are not late for the result. When a turn ends with messages waiting (`held`, or arrived after the turn began), the supervisor gives them in one more turn, and again while any are waiting. When a turn ends with none waiting, the supervisor closes `ctl` to `send` in the same step, so a later one is answered `ended`, and only then reports the job's end. So a job's result is always given by a session that has read every message the supervisor accepted. `yardd` waits for those turns, inside `job_timeout_secs`.
- A message for a job that has ended is not sent. A decision is in the next brief's Amendments as today, and a note waits as above.

### What is recorded

Each delivery appends `message.delivered` {`job`, `post` or `decision`, `how`: `mid_run` or `at_end`} to the ticket's or the activation's record when the supervisor confirms it. The record then shows what a job had read when it wrote its result.

- A delivery moves neither `shown_seq` nor `seen_at`. Both are cursors over everything a boundary prompt shows, and a post delivered mid-run is one item: moving a cursor past it would skip the decisions, lessons and headlines recorded before it that the session has not been shown. The next boundary prompt is built from `shown_seq` as today and leaves out the posts this session has a `message.delivered` for. The decision guard (roles.md section 5) counts a decision as shown to a session when `seen_at` has passed it or the session has a `message.delivered` for it.
- `yardd` keeps each send as pending until the supervisor answers. A send still pending when its job ends, or answered `ended`, was not delivered: a note goes to the next author-side brief as above, and a decision is in the next brief's Amendments as it would have been.
- roles.md's "One activation per subject" stays: a post in a subject with a running activation starts no second one. It no longer waits for the run's end to be read. When the activation has ended, the post starts a resume as today.
- roles.md rejected "pushing every sibling write into every live session as it happens". That stays rejected. This design sends a session the posts of its own subject and nothing else.

### The path

`yardd` decides what to send, when the decision or post is recorded. It sends the worker of the job's host a new message `send` {`job`, `text`}. The worker writes it to the supervisor's `ctl` socket itself and passes the answer back. A worker that is not connected gets it when it reconnects, if the job is still running.

Who may write to `ctl`. A message that arrives this way has the standing of a decision, so the socket must not take one from a job. Jobs, their supervisors and the runner are one Unix user on a lane host; the worker is another (worker.md section 7). So the supervisor does what the confined runner does: it reads the peer's uid at `accept` (`SO_PEERCRED`) and takes a `send` only from a uid that is not its own. A `send` from its own uid is closed and counted on the job's row. `stop` is taken from either, since a job can already signal a process of its own user. The socket's directory lets the worker's group reach it and nothing more. This is the one thing the worker opens in a job directory, and it only writes to it.

Where the worker and the jobs are one user, a single-host install or a Mac lane host, that check cannot tell them apart. There the worker starts each supervisor told to take a `send` from its own uid, and a job on that host could give another job a message that looks like yard's. This is accepted, on the ground identities.md section 3 already gives for such a host: its lanes can write each other's worktrees and session files and act as each other, so a forged message adds no reach. A host with `only_marked` set, as a Mac lane host has, also takes only tickets a role marked for it and none with outside text. A one-user host without it, such as a single-host install, has no such rule: there a job steered by outside text in its own ticket could mislead another lane this way, as it already could through that lane's worktree. An install that takes outside text on such a host sets `only_marked`, or `send_mid_run` false. Separate users or machines per lane end the limit. `[hosts.<name>] send_mid_run` (default true) turns mid-run sending off for a host; with it false the worker answers `ended` and a decision or a note reaches the next brief.

Rejected: sending nothing mid-run on a one-user host. It withholds a correction from the lanes most closely watched, to close one route among several that stay open. Rejected: a channel the supervisor inherits at launch, with no socket to connect to. It closes the forged message alone, and a worker restart leaves every running job unreachable.

## 3. The session log

"Archive" already names the store of closed issues and their comments (move.md). This is the session log.

### What is kept

One row per run of a session, and its events in order.

| Event | Holds | Left out |
|---|---|---|
| `told` | What the session was given, whole: the brief or prompt, each message delivered mid-run | |
| `said` | The model's text, whole | The model's private reasoning |
| `tool` | The tool's name; its input, cut at `tool_input_max_bytes` (default 2,000); the first `tool_result_max_lines` lines of its result (default 20, cut at 2,000 bytes); whether it failed; how many bytes were left out | The rest of the result. A file read is its path and first lines, never the file |
| `compacted` | Context size before and after, when the harness gives them | The summary's text |
| `usage` | Token counts of a turn: input, output, cache read, cache write | |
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

The harness's own log files stay where the harness writes them, as roles.md says. Yard does not copy them.

### How it reaches the store

The worker reads new lines of a job's `events.jsonl` and sends them to `yardd` in batches (`log.append` {`job`, `from`, `events`}), while the job runs and once more at its end. `yardd` stores a batch only when `from` is the next number it expects, and the worker sends again from the number `yardd` names, so a restart on either side loses and repeats nothing. The file is removed with the job directory. A worker host removes a job's directories (with a check's base run and rerun) once the job has ended, `yardd` holds every event of its log (a check has none), and `yardd`'s `log.next` says the job's ticket is closed, merged or not (D-350-1, D21; t-620). A job whose log is not stored whole stays and is tried again on a later read; a parked ticket is open, so its directories stay while it is parked, and the worker asks `yardd` again about once a minute. The worker asks its runner, which owns the job dirs, and the runner removes nothing while any of them has not ended.

Store: `session_runs` (`id`, `session_id`, `job`, `ticket`, `role`, `kind`, `side`: `author` or `review`, `outside`, `harness`, `model`, `started_at`, `ended_at`, `removed`: the count) and `session_events` (`run`, `n`, `at`, `kind`, `text`, `meta`), with SQLite's full-text index over `text`. contracts.md owns both.

### Who reads it

| Reader | May read |
|---|---|
| The owner | Everything, in the console and by command |
| A role | Everything, with one exception: a run in the owner's standing topic with another role (roles.md section 10) is read by the owner and that role only |
| A job on a ticket's author side (build, fix, diagnose, questions, check repair, merge repair) | Runs of its own ticket's author side, unless the ticket is `outside`: their `told` and `said` events, and each `tool` event's name and input. Never a tool's result |
| A review or verify job, and a helper job | Nothing |

- `yardd` applies this by the caller's token. A review job that could read the builder's session would review the builder's argument, not the change.
- A tool's result is where text from outside enters a session on any ticket: a fetched page, an issue's comments, a dependency's file. So a job is never shown one from another run, and `yard session search` by a job does not match inside results.
- A run of an `outside` ticket is stored and is read by the owner and roles. No job reads it: it can hold the outside text a job was shown, and that text must not travel to another session as something a job found by itself.
- Rejected: a role reading only the runs of its own area. A ratifier reads how a decision was reached, and a role answering a park reads the job that parked, whichever role's area filed the ticket.

Commands, for a role or the owner, and for a job within the rule above:

- `yard session list [--ticket <id>] [--role <r>] [--since <n>h|d]`: one line per run.
- `yard session show <run> [--from <n>] [--kind told|said|tool]`: its events.
- `yard session search <words> [--ticket <id>] [--role <r>] [--since <n>h|d]`: full-text search, newest first, 50 rows unless `--limit`, each with the run, the event's number and a snippet.

roles.md's `yard session show <id>`, which "prints the path of each log of the session", is replaced by these. `yard query` gains the two tables for a role's or the owner's token, through a view that applies the exception above.

API, for the console: `GET /api/tickets/{id}/sessions`, `GET /api/sessions/{run}/events?after=<n>`, `GET /api/sessions/search?q=`. The console's pages for them are a console ticket (H11) and a section of console-api.md written with it.

### How long

`[session_log] keep_days` (default 90). After that a run's events are deleted and its row stays, with its counts. A run of a ticket that is still open is kept until 30 days after the ticket closes, whatever its age.

### Why now

roles.md section 10 rejected "an archive that copies session logs into a database of its own, with secrets removed on the way in", for now. Its reasons were that the role that wrote a log has already seen it, and that a copy widens who can read a transcript. What changed:

- The reader who needs a log is mostly not its writer: a role reading a lane's job, a fresh session taking over a ticket, the owner.
- Lanes run on other hosts and as other users. Their logs are files a role cannot reach.
- Nothing is copied. The events are a by-product of the parser yard now runs, cut to a tenth before they are stored.
- Who can read is narrower than a file on a shared host, and is checked by identity.

## Cost

- A resume costs what it does today; the layer adds no model call.
- A message sent mid-run is read as part of a turn that was going to happen. A `held` message costs one more turn of a session whose cache is live.
- The session log is written by the supervisor and adds no model call. By the one measurement, a busy role's day is about 4 MB before the full-text index.
- Build time: the `harness` crate and its recorded streams add to this repo's check. H1 measures it and reports the number; the recorded streams are kept small enough that the check stays within a few minutes.

## Contract changes

| Where | Was | Becomes |
|---|---|---|
| spec 4.4 | "Each step is a fresh model job started through the `delegate` binary (`run`, `watch`, `status`, `cancel`, `resume`, and the job record JSON)" | Each step is a model job started by yard's own harness layer (this document) |
| roles.md section 3, "An activation delegates" | Helper jobs "started with `delegate run`"; "Two things in `delegate` come first" (`DELEGATE_TAG`, `DELEGATE_NO_FIBER`) | Helper jobs are `yard job run` (section 1). The two changes in `delegate` are withdrawn |
| roles.md section 7 | "Which harness runs it is set by `model`, through `delegate`" | Set by `[harness.<name>]` |
| roles.md section 10, Boundaries | "State reaches a live session only at a boundary. Nothing is pushed while an activation runs." | The posts of an activation's subject reach it while it runs (section 2). Everything else still arrives at a boundary |
| roles.md section 10, Looking things up | Session logs are "the harness's own log files"; `yard session show` prints their paths; the archive is rejected for now | The session log of section 3, and its commands |
| roles.md section 10, What the harness must do | "Resume a session by id: `delegate resume`"; a compaction is found by reading the transcript | Resume is the layer's; a compaction is reported by the parser |
| worker.md section 2 | | Adds `send` and `log.append` |
| worker.md section 9 | A version is a commit "with the `delegate` program of that moment"; "`delegate`'s job records are such a state" | A version is the commit alone (H10). Harness programs are installed per host and are not pinned; the job row records the version that ran |
| contracts.md Store | | `session_runs`, `session_events`; jobs gain `session_id`, `harness`, `harness_version`, `model_reported`, `retries`, `parent`; kind `helper` |
| contracts.md Events | | `message.delivered` |
| contracts.md Config | `[jobs] delegate` | `[harness.<name>]` (`program`, `models`, `carries_env`; `via` until H10); `[jobs] idle_secs`, `tool_idle_secs`; `worker.toml` `refuse_harness`; `[hosts.<name>] send_mid_run`; `[session_log]` (`keep_days`, `remove`, `tool_input_max_bytes`, `tool_result_max_lines`) |
| contracts.md CLI | | `yard job run`, `yard job wait`, `yard session list`, `show`, `search`; `yard post --to lane` |

## Decided

1. How yard reaches a harness. Chosen: its own layer, copied from `delegate`. Rejected: `delegate` as a crate; a change in `delegate` to drive running jobs.
2. What is carried. Chosen: what faces a harness. Rejected: `delegate`'s job records, gate, model table and command line, which yard has its own of.
3. The move. Chosen: one harness at a time, by a config value, with `delegate` as the path until then. Rejected: one switch for all, which makes the first harness wait for the last.
4. What a running job is sent. Chosen: decisions on its ticket, and notes a role or the owner addresses to the lane. Rejected: everything posted on the ticket; only an explicit send.
5. How a message is given. Chosen: the harness's own input for a user message, and a turn at the run's end where a harness has none. Rejected: a hook that adds text to a tool's result.
6. Session logs. Chosen: events from the parser, cut and with secrets removed on the host that ran the job, stored with a full-text index. Rejected: copying the harness's log files; leaving logs as files on each host.
7. Who reads a session log. Chosen: the owner and roles everything, but for the owner's standing topic with another role; an author-side job its own ticket's author side; a review job nothing.
8. Helper jobs. Chosen: yard jobs, visible, counted on their own rows. Rejected: private to the activation.

## Tickets

Each ticket is done when its boxes are. H1 comes first; the edges are in each heading.

### H1. The harness crate, with the first harness, and the supervisor holds the run

- [ ] A `harness` crate in the workspace with the operations of section 1 and one harness: the one most of this repo's build and fix lists name. It depends on nothing in the `yard` crate.
- [ ] `[harness.<name>]` with `program`, `models`, `via`, `carries_env`; a model no harness serves fails config load; the shipped example maps every model of the example's lists.
- [ ] With `via = "builtin"`, `yard supervise` starts and resumes the harness itself, writes `session` and `events.jsonl` (unredacted text is never written; H7 adds the removal, and until it lands `events.jsonl` holds `usage` events and an `end` event with the outcome alone, without the harness's message), listens on `ctl` for `stop`, and applies `idle_secs`, `tool_idle_secs` and `job_timeout_secs`. With `via = "delegate"` nothing changes.
- [ ] `worker.toml` `refuse_harness`: the runner refuses a listed harness on either path and the dispatcher offers the host no such job. Yard reads nothing of `delegate`'s own settings. A `builtin` job carries `DELEGATE_JOB_ID` and `DELEGATE_JOB_CHAIN`. Tests for each, the refusal before any `via = "builtin"` in the shipped example.
- [ ] The status instruction and the `STATUS:` reading, the retry of a passing failure (`retries` on the job row, usage summed over attempts), and the estimate of a cost the harness does not report. The report lists what was taken from `delegate` and at which commit.
- [ ] The jobs table gains `session_id`, `harness`, `harness_version`, `model_reported`; usage is the sum of the run's own turns; a resumed run's usage does not include the session's earlier runs. Test with a recorded stream of a resumed session.
- [ ] Contract tests from recorded streams: a clean end, a harness error, a limit message, a compaction, a stream cut short. Each recorded stream passes the leak scan. For the harness-error stream, the test asserts that the error's text is in no file of the job directory but `stderr`.
- [ ] `yard doctor` prints each configured harness's program and version.
- [ ] The report gives the check's time before and after.

### H2. A second harness (after H1)

A deployment whose review lists name the harness of H3 has no H2: one harness is built once, by H3, and H2's second box is H3's. That is the case where this repo is built, so H2's ticket closed into H3's. The boxes below stand for a deployment whose review lists name a harness that runs as a child process.

- [ ] The harness the review lists name, by the same boxes as H1's third to fifth.
- [ ] A test of its mid-run channel against the real program: a message sent during a tool call is read in that run, or the harness is `held`. The result is written in its row of section 2's table. When H5 has not landed, this box moves to H5.

### H3. A harness whose jobs run in a daemon (after H1)

- [ ] The client of that daemon is copied; `carries_env = false` is set for it in the example; start, resume, stop and result pass the same contract tests against a fake daemon.
- [ ] A test of its steer request against the real daemon, with the result in its row of section 2's table, as in H2.

### H4. The remaining harnesses (after H1)

- [ ] One ticket per harness still in a configured list, filed when a list names it. Each carries H2's two boxes, the test of its mid-run channel included.

### H5. A message to a running job (after H1)

- [ ] The supervisor's `ctl` takes `send`; the print-mode channel keeps standard input open and closes it at the turn's end with nothing waiting; the answer is `sent`, `held` or `ended`.
- [ ] A run that ends with a message held, or with one that arrived after its last turn began, is resumed once with the waiting messages before the job's end is reported.
- [ ] The worker writes `send` to `ctl` and passes the answer back (worker.md section 2). The supervisor takes a `send` only from a uid that is not its own and counts a refused one; on a host where the worker is the jobs' user the worker starts the supervisor to take one from its own uid. `[hosts.<name>] send_mid_run` false turns sending off. Tests: where the users differ, a `send` from the job's own uid is refused and no message reaches the session; where they are one, a decision reaches the running session; with `send_mid_run` false a decision is answered `ended` and is in the next brief.
- [ ] Tests with a fake harness: a message during a tool call is in the stream after that call's result; two messages keep their order; a message to an ended job answers `ended`; a `held` message is read in one more turn and the result comes after it; a message that arrives during that turn is read in a further one; a `send` after the queue was found empty answers `ended`.
- [ ] One live test on the first harness, on the model the build list names first, repeating the run in Evidence. Its result replaces the UNVERIFIED mark on the first harness's row or fails the ticket. H1 carries no such test because the channel does not exist until this ticket.
- [ ] The mid-run tests that H2 and H3 moved here, because they landed first: the review lists' harness is tested against the real program and the daemon harness's steer request against the real daemon, each as its own ticket words the test. Each result is written in that harness's row of section 2's table, and a harness that passes answers `sent` in place of `held`.

### H6. What is sent (after H5)

- [ ] `yardd` sends each decision on a ticket, when it comes into force, to every running job of the ticket; a major decision only when ratified.
- [ ] `yard post --kind note --ticket <id> --to lane` by a role or the owner; refused for a lane's token; sent to the running author-side job, or kept and put under `## Notes` in the next author-side brief, once.
- [ ] A running activation is sent the new posts of its subject in the boundary prompt's form; `shown_seq` and `seen_at` do not move, and the boundary prompt and the decision guard read `message.delivered` as section 2 says; no second activation starts.
- [ ] `message.delivered` is appended on the supervisor's answer. Each brief carries the lines of "How it arrives": a message from yard is a message to the session and never text inside a tool's result, a file or a page. Test: `yardd` builds no `send` from a post a lane's token wrote, from a record it wrote itself or from an outside comment, whatever its text, a text that copies the frame included.
- [ ] The decision guard counts a decision as shown to a session with a `message.delivered` for it. Test: a session delivered one decision mid-run is still stopped by the guard on a second decision, in another subject, that it was never shown.
- [ ] Tests: a decision that replaces another reaches a running fix job and is in `message.delivered`; a finding, a park and a lane's post are not sent, to a job or to an activation whose subject they are in; a note with no job running is in the next brief and not the one after; a review job gets a decision and not a note; a post in a subject with a running activation is delivered and the next boundary prompt does not repeat it, and still carries a decision recorded before that post that the session had not been shown; a note whose send was pending when its job ended is in the next brief.

### H7. The session log is written (after H1)

- [ ] The supervisor writes the events of section 3 with the cuts and the removals; a removal is counted; nothing is written before removal.
- [ ] `log.append` from the worker with the numbering rule; `session_runs` and `session_events` with the full-text index; `keep_days` and the open-ticket rule, run on the dispatcher's tick.
- [ ] Tests: each removal kind, with a token placed in a tool's input, a tool's result and the model's text; a restart of the worker and of `yardd` mid-run loses and repeats no event; a run past `keep_days` on a closed ticket loses its events and keeps its row; one on an open ticket keeps both.

### H8. The session log is read (after H7)

- [ ] `yard session list`, `show` and `search`, and the three API routes, with the readers of section 3 applied by token.
- [ ] `yard query` lists the two tables for a role or the owner through the view.
- [ ] Tests: a role reads a lane's run; a role is refused another role's run in the owner's standing topic; a build job reads its ticket's earlier build run without any tool result and is refused another ticket's; a job's search does not match text that is only in a tool's result; a review job and a helper job are refused; no job reads a run of an `outside` ticket.

### H9. Helper jobs (after H1)

- [ ] `yard job run` and `yard job wait` from an activation; kind `helper`, `parent` set; the environment of section 1; refused for a harness with `carries_env = false`, for a lane's token and outside an activation.
- [ ] `delegated_jobs` and `delegated_tokens` are sums over helper rows; ending the activation cancels them.
- [ ] `briefs/activation.md` names the two commands. roles.md's R11 is built to this ticket and not to `DELEGATE_TAG`.

As built (D-223-1): `yard job run` prints the job's id. `yard job wait <id>`, for the role whose activation started it, prints a helper that ended done's final text and exits 0, or with no text prints nothing and says "the helper ended with no text" on stderr; one that failed or was cancelled prints nothing, exits 1 and says `failed: <reason>` or `cancelled: <why>` on stderr. A helper's row has `run_id` NULL, `parent` set and `reason` saying why it did not end done. A helper that reported no usage adds 0 to the day cap and is counted apart in the activation's delegated sums, which show `at least <n> tokens (<k> of them unknown)` or `unknown tokens`, never 0. `briefs/activation.md`'s budget rose from 6,000 to 6,500 bytes to hold the two commands.

### H10. The last of `delegate` in yard (after every harness in a configured list is `builtin`)

- [ ] `via` and the `delegate` path are removed; `[jobs] delegate`, `worker.toml`'s `delegate` and the `doctor` check go; a tools version is named by its commit alone.
- [ ] The docs named in "Contract changes" are brought into line.
- [ ] Cutover: H10 is deployed with no model job running through `delegate` on any host, since the supervisor no longer reads a `delegate` job id and a dir whose `exit` records only that `delegate run` started would read as ended. A job dir that holds a `delegate` job id and no `session` is not resumable: `can_resume` is false and the caller starts a fresh session.

### H11. Sessions on the console (after H8)

- [ ] A section of console-api.md for a ticket's sessions and a search, and the pages for them.

## Amendment 2026-12-05: a permission prompt reaches the owner

A role's session runs with nobody at its terminal. When its harness asks "may I run this", nobody can answer, and the call is refused or the run stalls. With the harness started by yard (section 1), yard can take the question and put it to the owner on the console.

### What is routed

| Case | Rule |
|---|---|
| A role's activation, on a `builtin` harness that can hand a prompt to a tool | The prompt goes to the owner as a card (console-api.md, Amendment 2026-12-05 (8)). The session waits for the answer |
| A ticket job on a lane | Started with no prompt tool, so the harness itself refuses a call that would prompt, as it does today. A lane never holds a worker on a person. The refusal is in the session log; yard stores no request |
| A harness still run through `delegate`, or one with no such hook | As today: yard is not asked |
| A call the harness decides without asking: its deny rules, its allow rules, its permission mode, a hook that runs before a tool, or its safety classifier | Never reaches yard. Yard sees the outcome only in the session log. The flags and settings a session is started with therefore decide how often the owner is asked at all, and this design changes none of them |
| A prompt from a subagent of the session | It reaches the tool (H12, below), and is a request like any other. The call does not say which subagent made it; the session's stream does, by the `parent_tool_use_id` of its lines |

Yard does not change the harness's own settings or rules. It only answers what the harness would have asked a person.

### How

For Claude Code the hook is its permission prompt tool, an MCP tool. In print mode the harness is started with `--permission-prompt-tool mcp__<server>__<tool>` and an MCP config that holds that server; where a session is started with a strict MCP config, yard's server is in it. The harness calls the tool with the tool name and input it wants to use and takes back one text block of JSON: `{"behavior":"allow","updatedInput":{...}}`, where yard returns the input it was given, unchanged, or `{"behavior":"deny","message":"..."}`. H12 ran this on Claude Code 2.1.340 and found it as stated:
- The flag is left out of `--help` and works. The call's arguments are `{tool_name, input, tool_use_id}`; the answer is one text block holding the JSON above.
- A deny ends the call as a tool error with the message, and the result's `permission_denials` lists it. A JSON-RPC error, a result with `isError`, or a call past the MCP client's timeout is a tool error the model may retry, which is why the timeout is set above the wait.
- Calls the model makes in one turn come as separate `tools/call` requests, each answered on its own.
- A subagent's prompt reaches the tool too.
- The deny and allow rules, the permission mode (yard starts a session with `--permission-mode auto`, whose classifier allows most calls) and hooks decide first; only what is left reaches the tool.

- `yard supervise` serves that MCP server to the session it started. The tool sends the request to `yardd` with the activation's token: the harness tool's name, its input, the session's id, and a `reason`: the last text the model wrote before the call, cut at 300 bytes. The reason is the role's own words and is shown as such; yard writes no explanation of its own.
- `yardd` stores a `permission` request and writes a post of kind `permission` from the role, in the role's direct thread with the owner, which the owner owes. The input shown has passed the secret removal of section 3, and the request stores how many values were removed. `allow` runs the input as the session asked it, so the card says when the owner is not seeing all of it.
- The owner answers `allow` or `deny`, with a note on a deny. The message a deny returns to the model is: "Denied by the owner<: note>. Do not retry this action in another form or in parts. Say what you could not do." No answer and a limit are not the owner's refusal and are worded apart from one, below. Only the owner's console session may answer. No role, admin token or CLI command can.
- `allow` lets that one call run, with the input exactly as asked. Nothing is stored as a rule, and the next identical call asks again. There is no "always".
- With no answer in `[owner] permission_wait_secs`, default 600, the request is `expired` with `why` `timeout`. A request also expires when its activation ends (`session_ended`), when its worker goes (`worker_gone`), and every waiting request expires when `yardd` starts (`restart`) (D-283-1). Its card then reads "Not answered", and an answer to it is refused with 409 `answered`, as a second answer is. The harness has to be told `deny` to carry on, and the message says what happened: "The owner has not answered in 10 minutes. This is not a refusal. Do not retry it in this session, in this form or another; say what you could not do. It may be asked again in a later session." An expired request is never recorded or counted as the owner's deny, so a rule about a second refusal being final does not apply to it. A request denied for a limit is worded the same way.
- The deadline is enforced by `yardd`, not by the session's client. An owner's answer that arrives after `expires_at` is refused with 409 `answered` and the request is kept as `expired` with `why` `timeout`, whether or not anything has polled it; and `yardd` expires every request past its wait on each tick, so a card for a call that was already denied does not stay open when the client's polling has failed. The client gives up on an unreachable `yardd` a few seconds after the wait, and the supervisor ends an ask command that has not returned 30 seconds after it, each answering the session the expiry message, both well inside the 60 seconds by which the MCP timeout exceeds the wait.
- An activation that is to put its prompts to the owner and cannot bind the supervisor's prompt socket (a job directory path past the platform's limit for a socket, for one) does not start; it fails and the harness never runs.
- The wait is not idleness: the `tool_idle_secs` watchdog does not count it. It does count toward the activation's timeout, so `permission_wait_secs` above the activation's timeout is refused at config load.
- A session may have several requests open, since a harness can ask for several calls in one turn; each is its own card. At most `[owner] permission_open` requests, default 5, are open across all sessions. Past that, nothing is stored or posted and no card is made: the session is told the expired message with its first sentence replaced by "Too many requests are waiting for the owner; try again later.", and the activation counts the refusal, shown in its log line as "<n> permission requests refused" (D-283-1).
- An MCP tool call has a client timeout of its own. The session is started with that timeout set above `permission_wait_secs`, so the wait ends by yard's deny and never by the call failing, which the harness would treat as an error.

The owner learns of a waiting card from Needs you. The console has no way yet to reach a phone that is not open on it, so until it does, a request made while the owner is away expires, and that is the expected outcome: a role told "no answer" says what it could not do and the owner sees it later. A notification for a waiting permission card belongs to the console's notifications, which are not designed.

Rejected: allowing on no answer. Rejected: "always allow" on the card: a standing rule is a widening of permission and is not made by a tap on a phone. Rejected: one role answering another's prompt.

### Contract changes

| Where | Change |
|---|---|
| Events | `permission.asked` (activation, role, tool, a hash of the input), `permission.answered` (answer, by, waited ms), `permission.expired` (`why`), each a record in `audit` |
| Config | `[owner] permission_wait_secs`, `[owner] permission_open`: kept settings in the sense of settings.md, read from the file only. A role cannot change how long or how many requests may wait on the owner |
| Store | `permission_requests`: id, activation, role, tool, input as shown, values removed, reason, session, post, asked at, expires at, state, note, `why`, answered at |

### H12. A permission prompt is put to the owner (after H1)

Done when:
- [ ] A note in the PR states what the installed Claude Code version does with a prompt tool: the flag, the request and the answer shapes, and what it does when the call times out or errors, which rules and modes decide before the tool is asked, and whether a subagent's prompt reaches it. Built only if it matches the section above.
- [ ] An activation on a `builtin` harness whose session asks for a tool gets a stored request and a `permission` post the owner owes; `allow` runs the call with the input unchanged and `deny` returns the note (tests with a fake harness).
- [ ] The stored request holds the count of removed values; the deny text is as ruled; two prompts from one turn make two requests (tests).
- [ ] No answer in `permission_wait_secs` denies; the idle watchdog does not fire during the wait; the open limits deny (tests).
- [ ] A lane job is started with no prompt tool, and no request is stored for it (test). The session's MCP timeout is above `permission_wait_secs` (test).
- [ ] An answer from a role token, the admin token or the CLI is refused (tests). The three events are written.
