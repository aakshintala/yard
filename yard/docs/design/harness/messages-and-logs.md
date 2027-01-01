## 2. A message reaches a running session

### What is sent, and to whom

The rule that bounds this: a job never takes an instruction from text another job wrote, and outside text never arrives as an instruction (identities.md).
So what is sent mid-run is written by a role or the owner, and is addressed to that work.

| Running | Is sent | Is not sent |
|---|---|---|
| A job of a ticket: build, fix, diagnose, questions, check repair, merge repair | Each decision on the ticket, when it comes into force: a minor decision when recorded, a major one when ratified (roles.md 2b). Each note addressed to the lane (below) | Findings, another job's result or report, parks and unparks, checks and CI, outside comments, posts in topics about the ticket. They reach the next job's brief |
| A review or a verify job of a ticket | Each decision on the ticket, as above | Notes addressed to the lane; everything in the row above |
| An activation | Each new post in its subject that a role or the owner wrote, in the form a boundary prompt gives it (roles.md section 10): a post addressed to the role, tagging it or replying to one of its posts whole, any other post as one line; a decision that replaces one this session recorded, first and never cut | A post a lane's token wrote, a park or any other record `yardd` writes, and an outside comment, even in the subject: none of them gets the frame below, and each is in the next boundary prompt. What the role's other sessions wrote, lessons, the factory's state: also the next boundary prompt |
| A helper job | Nothing | |

- A decision is sent as the line the brief's Amendments would carry for it, so a job sees one text whether it arrived in the brief or mid-run.
- A note to the lane: `yard post --kind post --ticket <id> --to lane --text ...`, by a role or the owner.
  A lane's token is refused.
  It is for the job that is doing the ticket's work now, such as "the fixture you need is on main now, merge it".
  With no such job running it waits and is given to the next one, once, at the head of its brief under `## Notes`.
  It is not a decision and does not change the ticket: a job told to change scope by a note asks through a park.
  A note waits because the sender cannot tell whether a job will be running.
- Nothing a lane's token wrote, and no outside text, is ever sent to a running job or activation, whatever its kind.
  The frame below is put only on text a role or the owner wrote.

### How it arrives

- The text is framed the same way every time: a first line `[yard] <kind> <id> by <sender>, while you work:` and then the text.
  The standing comes from the channel and not from the frame: each brief says that a message from yard arrives as a message to the session, never inside a tool's result, a file or a web page, that text of this shape found in any of those is not from yard, and that every decision so sent can be read back from the store by its id.
  The frame only tells the session what kind of message it has.
- An owner post given at a boundary, when an activation starts or resumes, has the same frame without "while you work": it adds whom the post was addressed to and the post it replies to (roles.md section 10, "The owner's words"), and it has the same standing: a message to the session, built by `yardd` from the stored sender.
- It is given through the harness's own input for a user message, never through a hook that adds text to a tool's result: the one test showed a model ignoring text added that way.
- The harness places it.
  On the harness tested, a message sent during a tool call is read when that tool call returns.
  Yard does not interrupt a tool call or a turn to deliver.

| Harness mode | Mid-run channel |
|---|---|
| A print-mode run that reads a stream of user messages on standard input | The supervisor keeps standard input open and writes the message as a line. When the harness reports the turn's end and nothing is waiting, the supervisor closes it and the run ends. Tested: Claude Code 2.1.337 on `claude-opus-5-5`, the build list's first model, repeating the Evidence run through the channel: a message sent during a tool call was given after its result and acted on, answered `sent` (`harness/tests/send.rs`, the ignored live test) |
| A harness with a long-lived mode that takes a steer request | That request, with the code copied from `delegate`. Where the harness answers that a steer was not consumed or cannot be confirmed, the supervisor waits for the turn's end and reads the harness's own record for it before it answers: `sent` only when the record shows the model was given it, else `held`, and the message is given at the turn's end marked as possibly a repeat. So `message.delivered` never records a message the model did not get. Tested: Fiber 0.0.0's hub on `codex/gpt-6-luna`, the review lists' first model: a steer sent during a tool call was queued, applied after the call's result and acted on in the same turn, answered `sent` (`harness/tests/fiber.rs`, the ignored live test). A steer the hub has not applied when the turn ends is `held` |
| A harness with neither | None: `held`. Grok Build's `grok -p` is one: it reads its prompt on standard input to its end, so the grok driver opens no channel and a send is `held`, given in the one more turn with `--resume`. Tested with a stand-in `grok` (`harness/tests/send.rs`), and on grok 2.0.25 on grok-4.7: a message sent two seconds into a run was answered `held` and acted on in the one more turn |

By the reading of `delegate`'s code so far, three harnesses have a steer request and two have neither; one of the three expands a message that starts with `/` as a command, which the frame's first character rules out.
Which mode each configured harness has is UNVERIFIED except where a row names its test.
Each harness's channel is tested when that harness is added, and the result written in this table, and a harness is `held` until its test passes.

- Held messages are not lost and are not late for the result.
  When a turn ends with messages waiting (`held`, or arrived after the turn began), the supervisor gives them in one more turn, and again while any are waiting.
  When a turn ends with none waiting, the supervisor closes `ctl` to `send` in the same step, so a later one is answered `ended`, and only then reports the job's end.
  So a job's result is always given by a session that has read every message the supervisor accepted.
  `yardd` waits for those turns, inside `job_timeout_secs`.
  One exception: a message yard marks as the normal model's, sent to a role's run on a cheaper one, gets no further turn; not given mid-run, it is answered `held` and goes to the following run (roles.md section 10, "Boundaries").
  That holds for one written to the harness and not confirmed when the turn ends, too: it keeps no channel open.
  UNVERIFIED that Claude Code then leaves the line it was already written unread.
- A message for a job that has ended is not sent.
  A decision is in the next brief's Amendments, and a note waits as above.

### What is recorded

Each delivery appends `message.delivered` {`job`, `post` or `decision`, `how`: `mid_run` or `at_end`} to the ticket's or the activation's record when the supervisor confirms it.
The record then shows what a job had read when it wrote its result.

- A delivery moves neither `shown_seq` nor `seen_at`.
  Both are cursors over everything a boundary prompt shows, and a post delivered mid-run is one item: moving a cursor past it would skip the decisions, lessons and headlines recorded before it that the session has not been shown.
  The next boundary prompt is built from `shown_seq` and leaves out the posts this session has a `message.delivered` for.
  The decision guard (roles.md section 5) counts a decision as shown to a session when `seen_at` has passed it or the session has a `message.delivered` for it.
- `yardd` keeps each send as pending until the supervisor answers.
  A send still pending when its job ends, or answered `ended`, was not delivered: a note goes to the next author-side brief as above, and a decision is in the next brief's Amendments as it would have been.
- roles.md's "One activation per subject" holds: a post in a subject with a running activation starts no second one, and is delivered to the running one.
  When the activation has ended, the post starts a resume.
- A session is sent the posts of its own subject and nothing else.
  What the role's other sessions wrote reaches it at a boundary (roles.md section 10).

### The path

`yardd` decides what to send, when the decision or post is recorded.
It sends the worker of the job's host a new message `send` {`job`, `text`}.
The worker writes it to the supervisor's `ctl` socket itself and passes the answer back.
A worker that is not connected gets it when it reconnects, if the job is still running.

Who may write to `ctl`.
A message that arrives this way has the standing of a decision, so the socket must not take one from a job.
Jobs, their supervisors and the runner are one Unix user on a lane host; the worker is another (worker.md section 7).
So the supervisor does what the confined runner does: it reads the peer's uid at `accept` (`SO_PEERCRED`) and takes a `send` only from a uid that is not its own.
A `send` from its own uid is closed and counted on the job's row.
`stop` is taken from either, since a job can already signal a process of its own user.
The socket's directory lets the worker's group reach it and nothing more.
This is the one thing the worker opens in a job directory, and it only writes to it.

Under a role runner (worker.md section 7) the rule is narrower: the supervisor is started with `--sender-uid` and takes a `send`, on `ctl` and on the send socket, only from that uid, `yardd`'s user.
Its own uid, any other uid and a peer the kernel will not name are closed and counted as refused; such a supervisor is never started with `--own-uid-sends`.
`stop` is as above.
The limit: the processes of one role share a uid and can still interfere with each other by other means, so this check refuses forged sends; it does not isolate a role's sessions from one another.

Where the worker and the jobs are one user, such as a single-host install, that check cannot tell them apart; the worker's `capacity` says which a host is (`split`, worker.md section 2).
The Mac runs its jobs as `yard-lane`, as a box does (t-1254), so it is not such a host.
There the worker starts each supervisor told to take a `send` from its own uid, and a job on that host could give another job a message that looks like yard's.
This is accepted, on the ground identities.md section 3 already gives for such a host: its lanes can write each other's worktrees and session files and act as each other, so a forged message adds no reach.
A host with `only_marked` set also takes only tickets a role marked for it and none with outside text.
A one-user host without it, such as a single-host install, has no such rule: there a job steered by outside text in its own ticket could mislead another lane this way, as it already could through that lane's worktree.
An install that takes outside text on such a host sets `only_marked`, or `send_mid_run` false.
Separate users or machines per lane end the limit.
`[hosts.<name>] send_mid_run` (default true) turns mid-run sending off for a host; with it false the worker answers `ended` and a decision or a note reaches the next brief.

## 3. The session log

"Archive" already names the store of closed issues and their comments (move.md).
This is the session log.

### What is kept

One row per run of a session, and its events in order.

| Event | Holds | Left out |
|---|---|---|
| `told` | What the session was given, whole: the brief or prompt, each message delivered mid-run | |
| `said` | The model's text, whole | The model's private reasoning |
| `tool` | The tool's name; its input, cut at `tool_input_max_bytes` (default 2,000), except that a guard-refused call is kept whole; the first `tool_result_max_lines` lines of its result (default 20, cut at 2,000 bytes); whether it failed; how many bytes were left out; on Fiber, `action`, Fiber's id of the call | The rest of the result. A file read is its path and first lines, never the file |
| `compacted` | Context size before and after, when the harness gives them | The summary's text |
| `usage` | Token counts of a turn: input, output, cache read, cache write | |
| `call1_usage` | First response's input, cache read and cache write when reported, each nullable | Later responses |
| `permission` | Fiber only. How a call was allowed or denied from its first decision: `action`, `decision`, `decided_by`, the reason as its text (empty when none), and `reviewer_model` and `stage` when the reviewer decided. A denied completion with no recorded guard denial adds a `completion` denial before the tool event | Later decisions on the same call |
| `reviewer_usage` | Fiber only. One model call of the reviewer: `generation`, `purpose` (`stage_1`, `stage_2` or `compaction`), `action` (none on `compaction`), `model`, the four token counts, `cost` (null when unknown) and `subscription`. A cost settled late is a second event with the same `generation`: a reader counts the last. `usage` already holds these tokens, so the two are never added | An identical repeat |
| `end` | The outcome and the harness's own error or limit message | |

### Secrets are removed before anything is written

The supervisor removes secrets from each event before it appends it to `events.jsonl`, so no file on the lane host and no row in the store holds the original.

| Removed | How |
|---|---|
| Every value yard put in the job's environment as a secret: `YARD_TOKEN`, a git or GitHub token, anything the worker marks secret | Exact match, wherever it appears |
| Known shapes: GitHub tokens, provider API keys, a `Bearer` header's value, a PEM private key block, an AWS access key | Built-in patterns |
| What a repo adds | `[session_log] remove`, a list of regular expressions |
| The home directory of the job's user | Replaced by `~` |

A removal leaves `[removed:<kind>]`, and the run's row counts them.
Patterns do not find a secret of a shape nobody listed.
So the log is held as sensitive: it lives in the store's directory (0700, identities.md section 3), its readers are set below, and it is never written to a pull request, an issue or a brief by `yardd`.

The harness's own log files stay where the harness writes them.
Yard does not copy them.
The one exception is a read on the job's host to verify a refused call when correcting an open denied park; the transcript remains in memory there and is not copied, sent or logged.
The host rebuilds the call with the harness adapter, removes current known secrets and configured patterns, and compares both retained prefixes and the combined omitted length against the stored event before accepting a command.
A mismatch, missing event, secret marker, or removal from the input refuses correction without exposing transcript text.
This cannot detect a formerly known secret of exactly its removal marker's length (16 bytes for `[removed:secret]`) that has since changed and matches no known shape; yard's own tokens are longer.
For a refused command the supervisor verifies that replacing each `~` with the job user's home reconstructs the original before marking it verified.
A retry brief tells the job to write that home directory in full in place of each `~`; an ambiguous original tilde makes the command unverified.

### Saved job output and repair briefs

For newly saved check stdout and stderr, model stderr and final records and text, and formatter diagnostics, the job-output remover applies known secret values of at least eight bytes and built-in secret shapes before persistence.
Removed text reads `[secret removed]`.
It scrubs output again before it enters a repair brief.
The inventory includes secret-named supervisor and order environment values, the job token and available configured credentials; it goes to the supervisor on stdin, not in arguments, recorded orders or scratch files.
The `--output-secrets-stdin` flag is supervisor-only: model and formatter children do not inherit it or the inventory input.
The inventory is a snapshot, not a promise to know every secret elsewhere in yardd.

Check streams are buffered until EOF and scrubbed before writing; a stream over 16 MiB or one still open after bounded cleanup is replaced by an omission notice.
After command cleanup, the drain is bounded by one second and a 100 ms idle read timeout.
Timeout and lease-loss notes are saved after buffered child output, so the reason for stopping remains at the end of the log.
JSON string values and keys are scrubbed before serialization; a JSON number matching a secret becomes a string containing the scrubbed value.
Old logs are not rewritten.
Arbitrary attachments, provider-native session files, source files and files a child writes itself are outside this boundary.
Unknown passwords, transformed secrets and values learned later without a recognized shape can still escape it.
Treat output as sensitive, and do not mistake secret removal for prompt-injection protection or permission enforcement.

### How it reaches the store

For a job whose folder in yardd's state holds a `runner` mark, yardd reads batches with `Message::Events` from that marked runner, starting at the store's next event number, and stores them with `log_append`.
For a remote mark, the saved route sends the result and event calls through that host's worker to the provisioned account runner, with the same route and account checks as the run.
A disconnected worker leaves the log incomplete without a repeated read error; the sweep resumes from the stored event number when it reconnects.
Socket calls run on a background sweep, never on the dispatcher's tick, including the runner's 60-second timeout.
This reads running jobs and old ended jobs alike, so marks left before an upgrade recover missed runs without an import command.
Yardd opens no file in the role's home.
An unreachable runner leaves the log incomplete and is retried; accepted event numbers prevent duplicates after either side restarts.
A runner mark whose bytes do not parse (empty or malformed) is reported once per `yardd` start and not read again until its bytes change (t-3542).
A runner mark whose file cannot be read is tried again on every pass, and its error is printed each time.

A durable completion receipt records that the job has ended and the reader reached EOF without a partial trailing line.
Such a log is not requested again, even if it has no harness `end` event or no events at all.
An `end` event by itself is not that receipt.
Empty runs use the known job or activation start; when an `end` event is missing, completion fills the end from the job or activation, or the receipt time if neither is known, so they are not shown as still running.
Jobs in yardd's own folders and lane workers retain their existing ingestion and directory-removal rules.
For local jobs, yardd remembers a successfully recorded completion receipt while it runs, so later ticks need not read or record that log again.
It still checks for ticket closure and retries logs whose receipt was not recorded, including after a restart.
A role session ended over 15 minutes ago within the last 24 hours without a receipt raises `session-log:<role>` once per role, including sessions with no events; parks.md section 1 owns the alert.

When yardd refuses a log because its job did not run on that worker's host, the worker has its runner persist the refusal in the job directory and sends no more, even after restart; that refusal never causes directory removal.
Store errors are not refusals and are retried.
For a check, the recorded job host takes precedence over its run's host (t-1988).

The worker reads new lines of a job's `events.jsonl` and sends them to `yardd` in batches (`log.append` {`job`, `from`, `events`}), while the job runs and once more at its end.
`yardd` stores a batch only when `from` is the next number it expects, and the worker sends again from the number `yardd` names, so a restart on either side loses and repeats nothing.
A helper job's row has no run, so `yardd` accepts a helper's batch from any worker host when the helper's row exists, and refuses an unknown key; an activation's batch is accepted from the service host (t-1220, t-1224).
The file is removed with the job directory.
For a job `yardd`'s own host ran, the tick removes the directory of a closed ticket, merged or not, once the job has ended and its log is stored whole; a directory not yet whole goes on a later tick, and a parked ticket is open, so its directories stay (D-350-2, D21).
A worker host removes a job's directories (with a check's base run and rerun) once the job has ended, `yardd` holds every event of its log (a check has none), and `yardd`'s `log.next` says the job's ticket is closed, merged or not (D-350-1, D21; t-620).
A job whose log is not stored whole stays and is tried again on a later read; a parked ticket is open, so its directories stay while it is parked, and the worker asks `yardd` again about once a minute.
The worker asks its runner, which owns the job dirs, and the runner removes nothing while any of them has not ended.
The copy of a job's files that `yardd` made for its result carries an `exit` file, written last, and goes with the rest.
A last line with no newline is left for the next read while the job runs; once the job has ended nothing completes it, so it is read as the last line, an `unreadable` event when it is not JSON, and is stored before the directory goes.

Store: `session_runs` (`id`, `session_id`, `job`, `ticket`, `role`, `kind`, `side`: `author` or `review`, `outside`, `harness`, `model`, `started_at`, `ended_at`, `removed`: the count) and `session_events` (`run`, `n`, `at`, `kind`, `text`, `meta`), with SQLite's full-text index over `text`.
contracts.md owns both.

### Who reads it

| Reader | May read |
|---|---|
| The owner | Everything, in the console and by command |
| A role | Everything, with one exception: a run on the owner's old standing topic with another role, of session kind `dm` (roles.md section 10), is read by the owner and that role only |
| A job on a ticket's author side (build, fix, diagnose, questions, check repair, merge repair) | Runs of its own ticket's author side, unless the ticket is `outside`: their `told` and `said` events, and each `tool` event's name and input. Never a tool's result |
| A review or verify job, and a helper job | Nothing |

- `yardd` applies this by the caller's token.
  A review job that could read the builder's session would review the builder's argument, not the change.
- A tool's result is where text from outside enters a session on any ticket: a fetched page, an issue's comments, a dependency's file.
  So a job is never shown one from another run, and `yard session search` by a job does not match inside results.
- A run of an `outside` ticket is stored and is read by the owner and roles.
  No job reads it: it can hold the outside text a job was shown, and that text must not travel to another session as something a job found by itself.
- A role reads every area's runs: a ratifier reads how a decision was reached, and a role answering a park reads the job that parked, whichever role's area filed the ticket.

Commands, for a role or the owner, and for a job within the rule above:

- `yard session list [--ticket <id>] [--role <r>] [--since <n>h|d]`: one line per run.
- `yard session show <run> [--from <n>] [--kind told|said|tool|permission|reviewer_usage]`: its events.
  `<run>` is a run's id as `session list` prints it, or a job's key (`t-<n>-...`), which shows that job's run (a job has one: `session_runs.job` is unique).
  A number no session run has but a job does shows that job's run (a pipeline run's id does not count); a job with no session log is refused, and a check or build job's refusal names `yard job log <number>`.
- `yard session search <words> [--ticket <id>] [--role <r>] [--since <n>h|d]`: full-text search, newest first, 50 rows unless `--limit`, each with the run, the event's number and a snippet.

`yard query` gives the two tables for a role's or the owner's token, through a view that applies the exception above.

API, for the console: `GET /api/tickets/{id}/sessions`, `GET /api/sessions/{run}/events?after=<n>`, `GET /api/sessions/search?q=`.
The console's pages for them are console-api.md (Sessions).

### How long

`[session_log] keep_days` (default 90).
After that a run's events are deleted and its row stays, with its counts.
Yardd prunes at startup and at least daily thereafter, retrying a failed sweep on a later tick.
A run of a ticket that is still open is kept until 30 days after the ticket closes, whatever its age.

### Why yard keeps a session log

- The reader who needs a log is mostly not its writer: a role reading a lane's job, a fresh session taking over a ticket, the owner.
- Lanes run on other hosts and as other users.
  Their logs are files a role cannot reach.
- Nothing is copied.
  The events are a by-product of the parser yard now runs, cut to a tenth before they are stored.
- Who can read is narrower than a file on a shared host, and is checked by identity.

## 4. Permission prompts

A call the harness would ask a person about is decided by its permission mode (`--permission-mode auto`); nothing is put to a person mid-job.
Fiber carries the last `yard job end` call's reviewer denial to the job runner, with the command's first line and the reason, never the form.
With no recorded form, the conductor parks `denied` without a retry (parks.md section 1).
When a guard refuses a command the job needs, the job may end `blocked` of kind `denied`, which parks to the repo's role (parks.md section 2).
The role rules on it, and asks the owner only if the answer is the owner's.
