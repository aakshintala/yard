## Where roles run today

Today every role runs as a session outside yard: a harness session that reads the board (`yard read`, `yard wait`) and acts through `yard` commands under its role token.
Activations inside yard (section 3), with commitments, lessons, the stand-up and the self-improvement run, are built and on trial; no role runs on them alone yet.
They become the normal mode, and this paragraph changes, once two things hold: the resume tickets have landed (t-1074, t-1076, t-1082 to t-1086: a role or lane session resumed instead of started fresh, section 3 "Resume" and harness.md), and one role has run on activations for a week with no long session.
The chief of staff stays a session outside yard by design (section 8), whatever mode the repo roles run in.
Every other doc that names the mode a role runs in points here and does not restate it (2026-12-19, t-1100).

## The problem

A role today is one model session that runs for days.

| Fault | Cause |
|---|---|
| Rules drift | Each compaction paraphrases the role's rules |
| Operational lessons are lost | Compaction keeps what looks relevant now |
| The state file grows without bound | It is an append-only prose log, trimmed by hand |
| Orchestration state drifts | Live state is held as prose in the session, not in the store |
| An idle wake is expensive | After the cache lifetime, the whole context is written to the cache again |

State kept in the store with one writer does not drift.
State kept as prose does.
This design moves a role's durable state into `yardd` and makes each session short.

## Evidence

Measured from the transcripts of four long role sessions, one week or less each.
The classifier that sorted tool calls errs on about 10 to 16% of them.

| | Scheduling role | Triage and design role | Tooling role | Build coordinator |
|---|---|---|---|---|
| Window | 7 days | 2 days | 5.5 days | 23 hours |
| Turns or wakes | 14,215 turns | 572 wakes | 773 wakes | 829 turns |
| Tool calls | 11,924 | 2,996 | 3,977 | 715 |
| Compactions | 145 (every ~70 min) | 32 (every 18 wakes) | 39 (every 20 wakes) | 5 |
| Context re-read per turn | ~116k tokens | ~167k before compaction | ~167k before compaction | ~150k |
| Cache-read tokens | 1,649M | 351M | 478M | 124M |
| Calls a service could make with no model | ~55% (polling 34%, journal 11%, dispatch, git) | ~14%, plus 15% state logging | ~27% | ~57% (polling 24%, launch 19%, mechanical 14%) |
| Subjects per day | not measured | 58 to 83 | 18 to 66 | 39 to 59 |
| Median run on one subject | n/a | 1 wake | 1 wake | 3 turns |
| Subjects resumed after other work | n/a | 46% | 50% | 45% |

| Finding | What it means for this design |
|---|---|
| Cost follows the number of turns: every turn re-reads the whole context | Fewer turns and a smaller context per turn both cut cost. A brief of at most about 20k tokens is a sixth to an eighth of the measured context (section 6) |
| 14% to 57% of tool calls need no model | `yardd` takes them over (section "What yardd absorbs from a role") |
| The scheduling role causes 48% and 38% of the other two roles' wakes, mostly forwards and status relays | Forwards become topics a lane and a role share; status relays stop (section 3, "What an activation posts") |
| A subject runs for a median of 1 wake or 3 turns | Most activations are short; the brief, not the work, is most of an activation's tokens |
| About half of all subjects come back after other work, hours later | A returning subject is the main case, and it arrives past the cache lifetime (section 3, "A returning subject") |
| Rules in a state file were broken after compactions: one guard refusal recurred in 26 of 39 compaction periods; the state was re-read after 12 of 39 | Standing rules go in the charter, which opens every brief (section 1) |
| Lessons re-learned after compaction were shell quirks, a tool's guard, a model name and command forms; one 300-character polling command was retyped 9 times | Lessons have a kind for command forms and tool quirks (section 2c) |
| An append-only state log grows about 115 lines a day | No state file. Lessons are scoped: a brief carries the `always` set and the lessons that match its subject, each under a byte budget (section 2c) |
| The build coordinator sent 171 unprompted status messages in 23 hours; about 40% only restated state a dashboard shows, about 75% were mostly state | A role does not post status (section 3, "What an activation posts") |
| The owner asked 5 times in the window, across two roles, for a recap of a question they missed | Questions live on the board and the console's needs-you list, not in a session's scrollback |

## What yardd absorbs from a role

| Work a role does today | Share of calls (from Evidence) | What replaces it | State of that feature |
|---|---|---|---|
| Polling and status reads: PR checks, job state, waiting for a reply | 24% to 34% | The conductor drives each ticket and reads GitHub at step boundaries; `yard wait` sleeps until a post or event | Conductor exists; board and `yard wait` exist |
| Journalling: appending to a state log, logging state | 11% to 15% | The event log and posts are the record; commitments and lessons are the memory (section 2) | Event log and posts exist; commitments and lessons new in this document |
| Forwarding a lane's question to another role | Most of the scheduling role's wakes of others | A post to the role that is to answer starts its activation (section 3) | Topics designed (issue #66); activations new in this document |
| Dispatch and launch of lanes and jobs | 19% of the build coordinator's calls | The dispatcher starts conductors; the conductor starts jobs through the job runner | Exists |
| Mechanical git steps: merge main, rebuild, recheck, push | 14% of the build coordinator's calls | The conductor's steps, with one mechanical try at a merge conflict | Exists |
| Remembering to come back to something | Part of polling | Commitments fire on a ticket, post, topic or time trigger (section 2a) | New in this document |
| Status messages that restate state | 171 in 23 hours from the build coordinator | The console's needs-you list, ticket and role sheets, and activity tab | Console slice 1 exists; the API is designed (`console-api.md`) |

## 1. What a role is

`[roles.<name>.owner_threads]` may set `prompt_cache = "5m"` or `"1h"`; any other value is refused at config load.
When present it overrides wake and role cache settings for the owner's covered threads, including runs after a move to the normal model; when absent the existing wake and role settings apply.
It changes no other wake.
No role enables it by default.

| Part | What it is | Who writes it | Where it lives |
|---|---|---|---|
| Charter | Stable text: what the role is responsible for and what it may decide | The owner | A file named by `[roles.<name>] charter` |
| Identity | The role's name in records and its token | Admin issues the token | `docs/design/identities.md`, unchanged |
| Memory | Commitments, decisions and lessons (section 2) | The role, through `yard` commands | The store |
| Activations | Short sessions `yardd` starts, one per subject (section 3) | `yardd` | The `activations` table; jobs through yardd's local owner-side runner |

Nothing else outlives an activation but the role's journal and the harness's own log of each session (section 10).
A role keeps no state file.

An activating role's optional `[roles.<name>] tools` is a nonempty list of nonblank Claude Code tool names.
It is passed on fresh and resumed activations as `--tools`, joined by commas; unset leaves Claude Code's default tools.
Roles can use helper jobs through `yard job run` (section 7).
After this setting is deployed, the owner may set `tools = ["Bash"]` for each role (t-2097, D-2097-1).

### Standing rules live in the charter

A rule the role must follow every time, such as a guard it must not trip or a kind of decision it may not make, goes in the charter's section `## Standing rules`.
The charter is part 2 of every brief, so every activation reads it at its start.
Nothing is read once and then paraphrased.

A lesson is a fact, not a rule.
When the self-improvement run (section 4) sees one refusal or mistake recur across activations, it proposes the charter edit as a topic with the exact text change.
A role never edits its own charter.

Who may change a charter is split.
The section `## May decide`, which says what the role decides alone, with another role, or never, changes by the owner alone where the edit gives a role more power.
Narrowing or rewording it without adding power, and every other part of the charter, changes by a team decision: one role proposes the exact diff, which may be the role whose charter it is, and a different role ratifies it.
The ratifier is never the proposer and never the role whose charter it is.
For a `## May decide` edit the ratifier checks that no side gains power and objects if one does, and a proposer who cannot tell sends it to the owner.
The ratifier applies a diff to another part; a ratified reword of `## May decide` the chief installs by hand (below).
What is kept for the owner and how the roles decide as a team are the same for every role, so they are not in a charter at all.
They are in one authority file, named by `[roles] authority`, which sits with `yard.toml` like a charter, is read-only to every role, and is changed only by the owner.
It also holds the form a question to the owner takes.
Every brief carries it whole, before the charter; config load fails when it is missing or over `authority_max_bytes` (default 6000), and that budget counts in the brief's sum.
Config load warns, and does not fail, when a role that activates has a charter that, with the authority file, the two headings and the preamble's 3,500, passes 10,000 characters: the warning names the role, the total and how many characters to cut, and yardd starts; `yard role charter apply` refuses a diff that would take it there (t-2451).
A charter does not restate it: the ratifier of a charter edit rejects a diff that does, and where the two disagree the authority file wins, which the preamble says.

The authority file reaches an activation's model in its brief; it must also reach Claude Code's auto-mode permission reviewer, which takes approval rules only from `autoMode` entries in a settings file, not from the system prompt (t-1207, the owner, 2026-12-20).
So `[roles] auto_mode_rules` names a second owner-only file beside `yard.toml`, a JSON file whose `autoMode` object holds `environment` and `allow` entries.
Like the authority file it is read-only to every role and yard never writes it.
`[roles] authority` is required while any role with `activations` on has a charter, with or without a model: config load fails naming `authority` when it is unset.
While a role that can activate (activations on, a charter and a model) can reach Claude Code, through a model of its `model`, `wake_models` or `owner_threads`, it also fails naming `auto_mode_rules` when that is unset, and naming the file when it is missing, not valid JSON, has no `autoMode` object, or has an `environment`, `allow`, `soft_deny` or `hard_deny` that is not a list of strings.
With no such role `auto_mode_rules` is not needed.
What limits a role on another tool, and what config load refuses there, is harness.md, "What a role needs from its tool".
At each activation's launch `yardd` reads both files and builds the job's settings: the rules file's `autoMode` with one more `environment` entry, the authority file whole after the line "The owner's authority file, verbatim:".
The worker writes it to `settings.json` in the job's private directory, adds `cleanupPeriodDays` to it, and passes it with `--settings` (harness.md, An activation's launch).
Only a job of kind `activation` on Claude Code gets it: a lane, a helper and every other job never ratify.

`yard role charter apply <role> --decision <id>` applies a ratified diff.
`yardd` writes the file; it refuses when the decision is not ratified, when the ratifier is the proposer or the charter's own role, when the caller is not the ratifier, when the diff does not apply cleanly, when the decision was applied before (a decision changes a charter once), when a later decision replaces it (`--replaces`), when the target is the ratifier's own charter file (two roles may share one file), when the body is not a headed unified diff with a parsing hunk (a `---` and a `+++` line naming the same file, each hunk header closed by its `@@`, each hunk with lines), when the result is over `charter_max_bytes` or takes the fixed part past 10,000 characters (above), and when the diff adds, removes or changes a line in a section `## May decide` or its heading, or adds another such section.
It cannot tell an edit that gives more power from a reword, so it refuses both: the owner makes the first, by editing the file or from the console, and the chief installs a ratified reword by hand.
It applies one command at a time.
It first appends `charter.applying` {`role`, `by`, `decision`, `old`, `new`}, then replaces the file whole (a copy swapped in, so a hard link is not written, and the file the swap displaces is compared with the text the diff was applied to: an owner's edit at any point before is swapped back, kept, and the apply refused, naming the file; a host that cannot swap two files in one step is refused, since a compare then a rename would lose an edit made between them), and appends `charter.changed` once the file is written.
An apply cut short after the rename is finished by the next apply of the decision, which finds the file equal to the recorded `new` and appends only `charter.changed`; one cut short before it applies again from the file as it is; lines the diff leaves alone keep their line endings and a missing final newline.
A charter that is the authority file, by path or by link, fails config load.
A charter outside a shared-charter group with no `## May decide` section fails config load, naming the role; a group member's file is only its role part and need not have that section.
The shared file is not a target of the per-role apply command.
Each apply appends `charter.changed` {`role`, `by`, `decision`, `bytes`} and the old text is kept in the event.

A rule about a repo's code, not about the role's own conduct, is a `repo` decision (section 2b).
It belongs in the repo's documents, which lanes and reviewers read too, not in one role's charter.

### Areas

Each role has an area, and the authority file names them.
Who ratifies a major decision (section 2b) follows from who has the most context on it, which is usually the role whose area it touches (Ratifying, below).
There are two kinds of area: a repo, held by that repo's role, and the machines and tools, held by the chief of staff.
No area is split between two roles, so no role works from half a repo's context.
The roles' names are not chosen yet: each role names itself (below, "Naming"), and until then this document says "the repo's role" and "the chief of staff", and examples write `<role>`.

- **The repo's role.**
  Each configured repo has exactly one role, named by `[repos.<name>] role`.
  That role owns all of the repo: what it builds and its design, its tickets and triage, rulings, parks, process, pacing and merges under its merge rule.
  One role may own several repos.
  A repo with no `role` fails config load.
- **The chief of staff.**
  A long session outside yard (section 8) with a yard identity, `activations = false` and `chief = true` (the one role with that key, which lets it run `yard job run` outside an activation, harness.md section 1; t-1211, and with `--slot` to build on a host it may name with `--host`; t-2938).
  It owns the machines and the tools: hosts, `yardd`'s deploys, rollbacks and restarts, the harness, quota across repos, and the order between repos.
  It reaches the hosts by SSH, not through `yardd`, so it can work on a broken yard (identities.md section 1).
  It has no admin rights: deploys and rollbacks go through the update helper, and for a service change or a repair it writes the command and the person runs it.
  A person may grant their own chief more.
  Its account, folder and how it is opened are setup.md section 2.
  It acts for the owner within the authority file, and its answers are never owner answers.
- **Ratifying.**
  The authority file holds the owner's grant of who ratifies; this section says how yard applies it.
  A major decision is ratified by the role with the most context on it, and by default the chief of staff.
  A decision by the chief of staff is ratified by the role with the most context on it, never the chief of staff itself.
  A role never ratifies its own decision.
  When an objector objects a second time, the decision goes to the role that is neither the decider nor the objector (section 2b).
  Ruled: owner 2026-12-20, with the authority file's text.

An area is stated in yard's terms.
`yardd` fills a free lane, merges a ticket whose merge rule holds, holds merges onto a red base branch, and ends a ticket's claim at its merge or close, so none of these is a role's duty.

A brief and a document.
A brief points at a document's section, or quotes it word for word with its path.
It never paraphrases.
The repo's role adds, drops or re-points such a line alone.
A change to what the line requires is a change to the document, made there as a `repo` decision or a document change, never in the brief.
A restated line goes stale when the document changes, and could loosen it unseen.

Who may push a change to a CI workflow is not an area: it is the grant of identities.md section 5.

Where repo roles meet is the model quota and the GitHub API budget, which the chief of staff paces across repos: `yard activation cost` reports quota per role, and the budget left for each App at `yardd`'s last call.
Where the tools meet a repo is a deploy: a change to the tools reaching work in flight has cost a duplicate lane run.
Two things answer that.
A job keeps the tools it started with (worker.md), and a change to the factory that alters another role's running work is a major decision (section 2b).

Amended: owner 2026-12-19, one role per repo.
It replaces three roles with split areas (a scheduling role, a design role and a tooling role) and the line drawn between the first two.

### Naming

A new role names itself in its first activation or session, and sets its picture with `yard role picture <file>`.
Admin then writes the name into `roles.d` (below, "Where a role's table lives").
The role id in roles.d is fixed and has no rename command.
A role sets or changes the display name the owner sees with `yard role name` (console-api.md, "Display names").
The owner asked for the display name on 2026-12-22.

Amended: owner 2026-12-19, one role per repo.

### Config

One table per moved role, in `roles.d` (below, "Where a role's table lives").
A role with no `[roles.<name>]` table, or with `activations = false`, is a long session as today.

| Key | Default | Meaning |
|---|---|---|
| `activations` | `true` | `yardd` starts activations for this role |
| `charter` | required | Path of the charter file, relative to `yard.toml` |
| `charter_max_bytes` | `12000` | Config load fails when the charter, with the 14 bytes of its heading and blank lines, is larger |
| `model` | required | A step in the `[models]` form (models.md section 1): one table, a list, or a table of tiers. The entry picked from it gives the model and its effort, which go to the harness; the model picks the harness through `[harness.<name>]`. Which harnesses can run a role: harness.md, "What a role needs from its tool" |
| `owner_threads` | absent | A table `[roles.<name>.owner_threads]` with required `start` (`haiku`, `sonnet`, or `opus`) and optional `haiku` and `sonnet` entries in the form of `model`. `opus` means the role's own `model`, not an entry. Config load refuses unknown keys, a start without its entry, non-Claude model names (which must start `claude-`), and entries that `model` would reject. It is independent of `wake_models`, which does not apply to the threads this covers (section 10, "Owner threads") |
| `wake_models` | none | A table, `[roles.<name>.wake_models]`, naming a model by what woke the role: `reminder`, `alert`, `status`, `status_prep`, `post`, `topic`, `wake_on` and `park.<reason>` for any park reason. Each value has the form of `model`, and the first entry it gives at the normal tier is used. Config load refuses an unknown key or park reason, and an entry `model` itself would be refused for. A wake with no entry runs on `model` (section 10, "The model of a session") |
| `lessons_always_max_bytes` | `8000` | Budget for the rendered `always` lessons, the brief's part 3. Adding an `always` lesson past it is refused |
| `lessons_matched_max_bytes` | `8000` | Budget for the rendered matched lessons, part 5 |
| `commitments_cap` | `45` | Open commitments at most |
| `commitments_max_bytes` | `8000` | Budget for the rendered commitments, part 4 |
| `subject_max_bytes` | `26000` | Budget for the subject, part 6; at least 8192 for the triage role, whose triage brief keeps `briefs/triage.md` whole and a line for every role, each charter cut to fit (console-api.md (Where a new thread goes)) |
| `decisions_max_bytes` | `6000` | Budget for decisions, part 7: same-ticket decisions, those on joined tickets, then live `repo` decisions (section 2b) |
| `factory_max_bytes` | `4000` | Budget for the factory's state, part 8 |
| `parks` | `[]` | Park reasons this role takes and that start an activation for it, such as `["round_limit", "spend.stopped", "no_progress", "pass_failed"]`. A listed reason goes to this role ahead of the ticket's repo's role; a reason on no role's list goes to the repo's role (parks.md section 2, D-1064-1); two roles listing one reason fail config load |
| `wake_on` | `[]` | Standing triggers (section 2) set in config, such as `["ticket:*:new"]`. A role adds its own with a repeating commitment |
| `max_parallel` | `2` | Activations of this role running at once |
| `activation_max_minutes` | `30` | An activation running longer is stopped, end reason `timeout` |
| `max_tokens_per_day` | none | Past it, `yardd` starts no activation for the role and posts an alert to the role `[alerts] token_cap` names; console-api.md (Alerts a role acts on) says when the owner gets it. Required before the role may hold a repeating commitment |
| `compact_window_tokens` | `150000` | The context size at which the harness compacts a session of this role (section 10) |
| `command_output_max_chars` | unset | The characters of one command's output a session of this role reads inline, set as `BASH_MAX_OUTPUT_LENGTH` on each activation on Claude Code; unset leaves Claude Code's own limit. Past it Claude Code saves the output to a file in the session's directory and gives the model its path (`BASH_MAX_OUTPUT_LENGTH`, Claude Code's environment variables and tools reference). On a failed command only the start is kept, with no note or path (seen on Claude Code 2.1.354; `yard/eval/command_output_cap.py` checks it). Config load refuses a value under 4000 or over 150000. The brief's "Looking things up" says how to read the rest. Other harnesses ignore it. It does not apply to build or review jobs |
| `compaction_hooks` | `true` | Whether the role's harness runs the two compaction hooks of section 10. `false` applies the rule there for a harness that cannot |
| `wake_cache` | none | `[roles.<name>.wake_cache]` sets `5m` or `1h` by `reminder`, `alert`, `status`, `post`, `topic`, `wake_on`, or `park.<reason>`; an omitted key uses `prompt_cache`, never `post` for `topic`. Unknown keys, park reasons and values fail config load. The key is this run's wake, independent of its model (section 6) |
| `prompt_cache` | unset, which is `"1h"` | `"5m"` or `"1h"`: the lifetime of the prompt cache a role's Claude Code activations write. `"5m"` sets `FORCE_PROMPT_CACHING_5M=1` on each of them, fresh and resumed; unset or `"1h"` sets nothing, so the harness keeps its one-hour cache (section 6, "The cache lifetime"). Refused at config load when the value is another, or when no model in the role's `model` step runs on `[harness.claude]`. Each activation's row records the lifetime it ran with (section 6, "Recorded per activation"), and a resume is judged by it: `5m` is 5 minutes, `1h` the harness's `cache_ttl_minutes` (pipeline.md section 4) |
| `keep_cache_warm_minutes` | unset, which is off | How long after the role's last session `yardd` keeps its fixed part cached (section 6, "Keeping the fixed part cached"). `0` is refused at config load |
| `restore_posts_max_bytes` | `12000` | Budget for the newest posts of the session's subject put back after a compaction (section 10) |
| `headlines_max_bytes` | `3000` | Budget for headlines of what the role's other sessions wrote (section 10) |
| `journal_max_bytes` | `4000` | Budget for the role's newest journal lines in a brief (section 10) |
| `journal_session_max_bytes` | `2000` | Budget for the journal lines written on the brief's own session (section 10) |
| `improve_every_hours` | `24` | The self-improvement run (section 4); `0` turns it off |
| `brief_max_bytes` | `98304` | Hard cap on a brief (section 6) |
| `account` | none | The Unix account the role's sessions and plain helper jobs run in, such as `yard-role-coordinator`, through that account's own runner (section 7). Unset, they run as `yardd`'s user. A reload that changes it while one of them runs is refused, naming what runs |
| `runner` | `/run/<account>/runner.sock` | The socket of that account's runner, relative to `yard.toml`. Refused without `account` |
| `chief` | `false` | The chief of staff: the one role that runs `yard job run` outside an activation (harness.md section 1). Needs `activations = false`; config load refuses two roles with it |
| `improve_brief_max_bytes` | `147456` | Hard cap on a self-improvement run's brief (section 4) |

Config load also fails when a role name is over 64 bytes or a repo's `owner/name` over 140, because a left-out line names its role or repo and must fit the 512 bytes.
Config load fails when a variable part's budget (parts 3 to 8, except the fixed ones) is under 512 bytes, which a heading and its left-out lines need, or when the part budgets of section 6 sum to more than `brief_max_bytes`, or the input budgets of section 4 sum to more than `improve_brief_max_bytes`.
Each error names the budgets and their sum.
Rendering also cuts each part to its budget (section 6), so no stored content can push a brief past its cap.

The charter file sits with `yard.toml`, owned by `yard`.
`yard role add` writes it with mode 0640, so the config file's group reads it.
The role user can read it and cannot write it.

### Where a role's table lives

A role's table and charter live in `roles.d`, and two commands add and remove a role in one step.
They need `yard config reload` (settings.md (`yard config reload`)).

| Thing | Rule |
|---|---|
| The directory | `roles.d`, beside `yard.toml`, owned as `yard.toml` is |
| A role's table | `roles.d/<name>.toml` holds the keys of one `[roles.<name>]` table (section 1, Config), with no table header. The file's name is the role's name |
| A role's charter | `roles.d/<name>.md`. The file's `charter` key names it |
| Load | Config load reads `yard.toml`, then each `roles.d/*.toml` in name order. A role is the same to every reader whichever place holds it |
| A name in both places | Fails the load, naming the role and both paths |
| Kind of setting | Kept, in the sense of settings.md: the files only, written by admin, in force at a reload |

`roles.d` is the one place a role's table lives.
`[roles]` itself, with `standup_chair`, `authority` and the other keys that are no role's, stays in `yard.toml`.

### Moving a role's table out of `yard.toml`

The move is a hand edit, done once per role at the deploy that adds `yard role add` and `yard role remove`.
No command does it: it happens five times and never again.

| Step | Rule |
|---|---|
| Until the move | A `[roles.<name>]` table in `yard.toml` still loads, so a `yardd` that reads `roles.d` can be deployed first. Each such table prints one warning at load, naming the role and the path it moves to |
| The move | Admin cuts the table's lines from `yard.toml` into `roles.d/<name>.toml`, without the header, moves the charter to `roles.d/<name>.md` and sets `charter` to it. Then `yard config reload`, which checks the whole config first and changes nothing when it fails |
| The role | The same role: its name, tokens, memory and sessions are untouched. The reload's `config.reloaded` is the record |
| The end of the old form | A later release, not the one that adds those commands, refuses a `[roles.<name>]` table in `yard.toml` |

`yard.example.toml` and `deploy/INSTALL.md` show roles in `roles.d` only, and INSTALL.md gives the move's steps.

### `yard role add`

```
yard role add <name> --charter <file> --model <name> --max-tokens-per-day <n>
```

Admin only.
A role, a lane and the owner's console are refused.

| Step | Rule |
|---|---|
| The name | 1 to 32 bytes of `a-z`, `0-9` and `-`, starting with a letter. Refused: a configured role's name, and `owner`, `admin`, `yardd`, `all`, `lane`, `worker` and `review` |
| The charter | Copied to `roles.d/<name>.md`. It is checked as any charter is: its size against `charter_max_bytes`, and its `## May decide` section |
| The model | A model name the file's `[models]` lists or pool hold. It becomes the role's `model` |
| The cap | `max_tokens_per_day`, required: a role that starts by itself has a limit from its first day |
| Every other key | Left out of the file, so it takes its default: `activations` on, `parks` and `wake_on` empty |
| The check | The whole config is loaded with the new files. A failure removes both files, changes nothing and prints the load error |
| The reload | As `yard config reload`. The role is in force when the command returns |
| The record | `role.added` {`name`, `by`} |

No token is issued.
An activation gets its own, bound to it, as every role's does (identities.md).
A long session for the role needs `yard token issue`, unchanged.

From the reload the role can be addressed and tagged, a post to it starts an activation, and the console lists it under Direct with a derived mark (console-api.md (Direct)).
It takes no park and gets no alert until a config edit says so.

### `yard role remove`

```
yard role remove <name>
```

Admin only.

| Step | Rule |
|---|---|
| Which roles | One whose table is in `roles.d`. A role still in `yard.toml` is refused, with a line saying to move its table to `roles.d` first |
| Refused while | The role has a running activation, is the taker of an open park, or holds an open commitment. The refusal lists them |
| The check | The config is loaded without the role's files. A failure (a stand-up chair, an alert or a report owner that names the role) changes nothing and prints the load error |
| The files | Both move to `roles.d/removed/`, named `<name>-<ms>.toml` and `<name>-<ms>.md`. Nothing is deleted |
| Tokens | Every live token of the role is revoked |
| Its threads | Each open alert thread whose root is addressed to the role is resolved by `yardd`, with an `event` saying the role was removed; every other thread, its Direct threads included, stays open |
| The reload | As `yard config reload` |
| The record | `role.removed` {`name`, `by`, `tokens_revoked`, `topics_closed`}; `topics_closed` lists only the alerts resolved by this removal |
| One transaction | After the reload, the last check of the role's work, the revoking, the resolving and the record are one write transaction: a failure in any takes the role back |
| After it | A park or commitment written for the role is refused, naming it: the write reads the latest `config.reloaded` (its `roles`) or `role.removed` inside its own transaction, so a request that checked the config from before the removal cannot leave work nobody takes (t-731) |

The role's posts, decisions, lessons and journal stay in the store under its name.
A post to the name is refused as one to any name that is not a role.
The console drops its Direct row; its threads stay in search.

A role added again under a removed name is the same role to the store: its lessons and journal are in its briefs again.
It has its display name again too, unless another role took it meanwhile (console-api.md, "Display names").

### Where adding and removing a role shows elsewhere

| Where | Change |
|---|---|
| contracts.md Configuration | `roles.d/<name>.toml` and `roles.d/<name>.md`; the load order; the refusal of a name in both places |
| contracts.md commands | `yard role add`, `yard role remove`, their refusals |
| contracts.md events | `role.added`, `role.removed` |
| settings.md | `roles.d` is a kept setting |
