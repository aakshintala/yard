# Design: roles as charter, memory and activations

Status: proposal, 2026-12-02. Changes spec 4.7 ("three persistent role agents") for any role moved to this model. Items marked UNVERIFIED are claims nobody has checked.

## Where roles run today

Today every role runs as a session outside yard: a harness session that reads the board (`yard read`, `yard wait`) and acts through `yard` commands under its role token. Activations inside yard (section 3), with commitments, lessons, the stand-up and the self-improvement run, are built and on trial; no role runs on them alone yet. They become the normal mode, and this paragraph changes, once two things hold: the resume tickets have landed (t-1074, t-1076, t-1082 to t-1086: a role or lane session resumed instead of started fresh, section 3 "Resume" and harness.md), and one role has run on activations for a week with no long session. The chief of staff stays a session outside yard by design (section 8), whatever mode the repo roles run in. Every other doc that names the mode a role runs in points here and does not restate it (2026-12-19, t-1100).

## The problem

A role today is one model session that runs for days.

| Fault | Cause |
|---|---|
| Rules drift | Each compaction paraphrases the role's rules |
| Operational lessons are lost | Compaction keeps what looks relevant now |
| The state file grows without bound | It is an append-only prose log, trimmed by hand |
| Orchestration state drifts | Live state is held as prose in the session, not in the store |
| An idle wake is expensive | After the cache lifetime, the whole context is written to the cache again |

State kept in the store with one writer does not drift. State kept as prose does. This design moves a role's durable state into `yardd` and makes each session short.

## Evidence

Measured from the transcripts of four long role sessions, one week or less each. The classifier that sorted tool calls errs on about 10 to 16% of them.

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

`[roles.<name>.owner_threads]` may set `prompt_cache = "5m"` or `"1h"`; any other value is refused at config load. When present it overrides wake and role cache settings for the owner's covered threads, including runs after a move to the normal model; when absent the existing wake and role settings apply. It changes no other wake. No role enables it by default.

| Part | What it is | Who writes it | Where it lives |
|---|---|---|---|
| Charter | Stable text: what the role is responsible for and what it may decide | The owner | A file named by `[roles.<name>] charter` |
| Identity | The role's name in records and its token | Admin issues the token | `docs/design/identities.md`, unchanged |
| Memory | Commitments, decisions and lessons (section 2) | The role, through `yard` commands | The store |
| Activations | Short sessions `yardd` starts, one per subject (section 3) | `yardd` | The `activations` table; jobs through yardd's local owner-side runner |

Nothing else outlives an activation but the role's journal and the harness's own log of each session (section 10). A role keeps no state file.

An activating role's optional `[roles.<name>] tools` is a nonempty list of nonblank Claude Code tool names. It is passed on fresh and resumed activations as `--tools`, joined by commas; unset leaves Claude Code's default tools. Roles can use helper jobs through `yard job run` (section 7). After this setting is deployed, the owner may set `tools = ["Bash"]` for each role (t-2097, D-2097-1).

### Standing rules live in the charter

A rule the role must follow every time, such as a guard it must not trip or a kind of decision it may not make, goes in the charter's section `## Standing rules`. The charter is part 2 of every brief, so every activation reads it at its start. Nothing is read once and then paraphrased.

A lesson is a fact, not a rule. When the self-improvement run (section 4) sees one refusal or mistake recur across activations, it proposes the charter edit as a topic with the exact text change. A role never edits its own charter.

Who may change a charter is split. The section `## May decide`, which says what the role decides alone, with another role, or never, changes by the owner alone where the edit gives a role more power. Narrowing or rewording it without adding power, and every other part of the charter, changes by a team decision: one role proposes the exact diff, which may be the role whose charter it is, and a different role ratifies it. The ratifier is never the proposer and never the role whose charter it is. For a `## May decide` edit the ratifier checks that no side gains power and objects if one does, and a proposer who cannot tell sends it to the owner. The ratifier applies a diff to another part; a ratified reword of `## May decide` the chief installs by hand (below). What is kept for the owner and how the roles decide as a team are the same for every role, so they are not in a charter at all. They are in one authority file, named by `[roles] authority`, which sits with `yard.toml` like a charter, is read-only to every role, and is changed only by the owner. It also holds the form a question to the owner takes. Every brief carries it whole, before the charter; config load fails when it is missing or over `authority_max_bytes` (default 6000), and that budget counts in the brief's sum. Config load warns, and does not fail, when a role that activates has a charter that, with the authority file, the two headings and the preamble's 3,500, passes 10,000 characters: the warning names the role, the total and how many characters to cut, and yardd starts; `yard role charter apply` refuses a diff that would take it there (t-2451). A charter does not restate it: the ratifier of a charter edit rejects a diff that does, and where the two disagree the authority file wins, which the preamble says.

The authority file reaches an activation's model in its brief; it must also reach Claude Code's auto-mode permission reviewer, which takes approval rules only from `autoMode` entries in a settings file, not from the system prompt (t-1207, the owner, 2026-12-20). So `[roles] auto_mode_rules` names a second owner-only file beside `yard.toml`, a JSON file whose `autoMode` object holds `environment` and `allow` entries. Like the authority file it is read-only to every role and yard never writes it. `[roles] authority` is required while any role with `activations` on has a charter, with or without a model: config load fails naming `authority` when it is unset. While a role that can activate (activations on, a charter and a model) can reach Claude Code, through a model of its `model`, `wake_models` or `owner_threads`, it also fails naming `auto_mode_rules` when that is unset, and naming the file when it is missing, not valid JSON, has no `autoMode` object, or has an `environment`, `allow`, `soft_deny` or `hard_deny` that is not a list of strings. With no such role `auto_mode_rules` is not needed. What limits a role on another tool, and what config load refuses there, is harness.md, "What a role needs from its tool". At each activation's launch `yardd` reads both files and builds the job's settings: the rules file's `autoMode` with one more `environment` entry, the authority file whole after the line "The owner's authority file, verbatim:". The worker writes it to `settings.json` in the job's private directory, adds `cleanupPeriodDays` to it, and passes it with `--settings` (harness.md, An activation's launch). Only a job of kind `activation` on Claude Code gets it: a lane, a helper and every other job never ratify.

`yard role charter apply <role> --decision <id>` applies a ratified diff. `yardd` writes the file; it refuses when the decision is not ratified, when the ratifier is the proposer or the charter's own role, when the caller is not the ratifier, when the diff does not apply cleanly, when the decision was applied before (a decision changes a charter once), when a later decision replaces it (`--replaces`), when the target is the ratifier's own charter file (two roles may share one file), when the body is not a headed unified diff with a parsing hunk (a `---` and a `+++` line naming the same file, each hunk header closed by its `@@`, each hunk with lines), when the result is over `charter_max_bytes` or takes the fixed part past 10,000 characters (above), and when the diff adds, removes or changes a line in a section `## May decide` or its heading, or adds another such section. It cannot tell an edit that gives more power from a reword, so it refuses both: the owner makes the first, by editing the file or from the console, and the chief installs a ratified reword by hand. It applies one command at a time. It first appends `charter.applying` {`role`, `by`, `decision`, `old`, `new`}, then replaces the file whole (a copy swapped in, so a hard link is not written, and the file the swap displaces is compared with the text the diff was applied to: an owner's edit at any point before is swapped back, kept, and the apply refused, naming the file; a host that cannot swap two files in one step is refused, since a compare then a rename would lose an edit made between them), and appends `charter.changed` once the file is written. An apply cut short after the rename is finished by the next apply of the decision, which finds the file equal to the recorded `new` and appends only `charter.changed`; one cut short before it applies again from the file as it is; lines the diff leaves alone keep their line endings and a missing final newline. A charter that is the authority file, by path or by link, fails config load. A charter outside a shared-charter group with no `## May decide` section fails config load, naming the role; a group member's file is only its role part and need not have that section. The shared file is not a target of the per-role apply command. Each apply appends `charter.changed` {`role`, `by`, `decision`, `bytes`} and the old text is kept in the event.

A rule about a repo's code, not about the role's own conduct, is a `repo` decision (section 2b). It belongs in the repo's documents, which lanes and reviewers read too, not in one role's charter.

### Areas

Each role has an area, and the authority file names them. Who ratifies a major decision (section 2b) follows from who has the most context on it, which is usually the role whose area it touches (Ratifying, below). There are two kinds of area: a repo, held by that repo's role, and the machines and tools, held by the chief of staff. No area is split between two roles, so no role works from half a repo's context. The roles' names are not chosen yet: each role names itself (below, "Naming"), and until then this document says "the repo's role" and "the chief of staff", and examples write `<role>`.

- **The repo's role.** Each configured repo has exactly one role, named by `[repos.<name>] role`. That role owns all of the repo: what it builds and its design, its tickets and triage, rulings, parks, process, pacing and merges under its merge rule. One role may own several repos. A repo with no `role` fails config load.
- **The chief of staff.** A long session outside yard (section 8) with a yard identity, `activations = false` and `chief = true` (the one role with that key, which lets it run `yard job run` outside an activation, harness.md section 1; t-1211, and with `--slot` to build on a host it may name with `--host`; t-2938). It owns the machines and the tools: hosts, `yardd`'s deploys, rollbacks and restarts, the harness, quota across repos, and the order between repos. It reaches the hosts by SSH, not through `yardd`, so it can work on a broken yard (identities.md section 1). It has no admin rights: deploys and rollbacks go through the update helper, and for a service change or a repair it writes the command and the person runs it. A person may grant their own chief more. Its account, folder and how it is opened are setup.md section 2. It acts for the owner within the authority file, and its answers are never owner answers.
- **Ratifying.** The authority file holds the owner's grant of who ratifies; this section says how yard applies it. A major decision is ratified by the role with the most context on it, and by default the chief of staff. A decision by the chief of staff is ratified by the role with the most context on it, never the chief of staff itself. A role never ratifies its own decision. When an objector objects a second time, the decision goes to the role that is neither the decider nor the objector (section 2b). Ruled: owner 2026-12-20, with the authority file's text.

An area is stated in yard's terms. `yardd` fills a free lane, merges a ticket whose merge rule holds, holds merges onto a red base branch, and ends a ticket's claim at its merge or close, so none of these is a role's duty.

A brief and a document. A brief points at a document's section, or quotes it word for word with its path. It never paraphrases. The repo's role adds, drops or re-points such a line alone. A change to what the line requires is a change to the document, made there as a `repo` decision or a document change, never in the brief. A restated line goes stale when the document changes, and could loosen it unseen.

Who may push a change to a CI workflow is not an area: it is the grant of identities.md section 5.

Where repo roles meet is the model quota and the GitHub API budget, which the chief of staff paces across repos: `yard activation cost` reports quota per role, and the budget left for each App at `yardd`'s last call. Where the tools meet a repo is a deploy: a change to the tools reaching work in flight has cost a duplicate lane run. Two things answer that. A job keeps the tools it started with (worker.md), and a change to the factory that alters another role's running work is a major decision (section 2b).

Amended: owner 2026-12-19, one role per repo. It replaces three roles with split areas (a scheduling role, a design role and a tooling role) and the line drawn between the first two.

### Naming

A new role names itself in its first activation or session, and sets its picture with `yard role picture <file>`. Admin then writes the name into `roles.d` (below, "Where a role's table lives"). The role id in roles.d is fixed and has no rename command. A role sets or changes the display name the owner sees with `yard role name` (console-api.md, "Display names"). The owner asked for the display name on 2026-12-22.

Amended: owner 2026-12-19, one role per repo.

### Config

One table per moved role, in `roles.d` (below, "Where a role's table lives"). A role with no `[roles.<name>]` table, or with `activations = false`, is a long session as today.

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

Config load also fails when a role name is over 64 bytes or a repo's `owner/name` over 140, because a left-out line names its role or repo and must fit the 512 bytes. Config load fails when a variable part's budget (parts 3 to 8, except the fixed ones) is under 512 bytes, which a heading and its left-out lines need, or when the part budgets of section 6 sum to more than `brief_max_bytes`, or the input budgets of section 4 sum to more than `improve_brief_max_bytes`. Each error names the budgets and their sum. Rendering also cuts each part to its budget (section 6), so no stored content can push a brief past its cap.

The charter file sits with `yard.toml`, owned by `yard`. `yard role add` writes it with mode 0640, so the config file's group reads it. The role user can read it and cannot write it.

### Where a role's table lives

A role's table and charter live in `roles.d`, and two commands add and remove a role in one step. They need `yard config reload` (settings.md (`yard config reload`)).

| Thing | Rule |
|---|---|
| The directory | `roles.d`, beside `yard.toml`, owned as `yard.toml` is |
| A role's table | `roles.d/<name>.toml` holds the keys of one `[roles.<name>]` table (section 1, Config), with no table header. The file's name is the role's name |
| A role's charter | `roles.d/<name>.md`. The file's `charter` key names it |
| Load | Config load reads `yard.toml`, then each `roles.d/*.toml` in name order. A role is the same to every reader whichever place holds it |
| A name in both places | Fails the load, naming the role and both paths |
| Kind of setting | Kept, in the sense of settings.md: the files only, written by admin, in force at a reload |

`roles.d` is the one place a role's table lives. `[roles]` itself, with `standup_chair`, `authority` and the other keys that are no role's, stays in `yard.toml`.

### Moving a role's table out of `yard.toml`

The move is a hand edit, done once per role at the deploy that adds `yard role add` and `yard role remove`. No command does it: it happens five times and never again.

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

Admin only. A role, a lane and the owner's console are refused.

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

No token is issued. An activation gets its own, bound to it, as every role's does (identities.md). A long session for the role needs `yard token issue`, unchanged.

From the reload the role can be addressed and tagged, a post to it starts an activation, and the console lists it under Direct with a derived mark (console-api.md (Direct)). It takes no park and gets no alert until a config edit says so.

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

The role's posts, decisions, lessons and journal stay in the store under its name. A post to the name is refused as one to any name that is not a role. The console drops its Direct row; its threads stay in search.

A role added again under a removed name is the same role to the store: its lessons and journal are in its briefs again. It has its display name again too, unless another role took it meanwhile (console-api.md, "Display names").

### Where adding and removing a role shows elsewhere

| Where | Change |
|---|---|
| contracts.md Configuration | `roles.d/<name>.toml` and `roles.d/<name>.md`; the load order; the refusal of a name in both places |
| contracts.md commands | `yard role add`, `yard role remove`, their refusals |
| contracts.md events | `role.added`, `role.removed` |
| settings.md | `roles.d` is a kept setting |

## 2. Memory

### 2a. Commitments

A commitment is "when <trigger> then <text>". `yardd` watches for the trigger and fires the commitment.

Trigger forms. Each names something `yardd` already records.

| Trigger | Fires on |
|---|---|
| `ticket:<id>:closed` | `after_merge.done` on the ticket |
| `ticket:<id>:merged` | `merge.done` on the ticket |
| `ticket:<id>:parked` | The next `parked` on the ticket |
| `ticket:<id>:parked:<reason>` | The next `parked` with that reason |
| `ticket:*:new` | A new ticket (repeating commitments and `wake_on` only) |
| `post:<kind>` | The next post of that kind addressed to the role or `all` |
| `post:<kind>:<ticket id>` | The same, about that ticket |
| `live:<ticket>` | The start of the first `yardd` run whose build commit is the ticket's merge commit or a descendant of it on main. Yard reads the build's history before the run's store transaction and uses the same test when a reminder is added; if the commit or its place in main cannot be read, it logs the commit and reason once, fires no reminders on yard's own repo, and tries again at the next start. Only the repo yardd is built from uses this history; another repo's ticket keeps the earlier event-order rule. Waited after the close: a merged ticket's close does not fire it |
| `job:<id>:ended` | The end of that job, in the store call that writes it. `yard job run --keep` records one by itself, which starts the role on its subject again in place of a `due` post (section 3, An activation delegates) |
| `ticket:<id>:job_ended` | The end of the next job on the ticket |
| `ticket:<id>:ci_ended` | The end of CI on the ticket's current head: the draft checks while its PR is a draft, else the required checks (CI ending on a head, below) |
| `main:<owner>/<name>:green:<sha>` | main passing at that commit or a later one on that repo (main passing at a commit, below) |
| `run:<owner>/<name>:<run id>:ended` | The end of that workflow run (a workflow run ending, below) |
| `host:<name>:free` | The dispatcher's first tick that finds a lane or build slot free on that host, connected |
| `release:<ticket>`, `release:<ticket>:prerelease`, `release:<ticket>:nightly` | The first published release of the ticket's repo that contains its merge (below) |
| `deploy:done` | The start of a `yardd` run on another version than the last run's: a restart onto a new build |
| `at:<YYYY-MM-DDTHH:MM>`, `at:<YYYY-MM-DDTHH:MMZ>` | That time, on the dispatcher's tick. Without `Z` it is read in the owner's time zone (`[console] time_zone`), with `Z` in UTC; either way it is stored as `at:…Z` and printed in the zone (contracts.md, Printed times). A time skipped when the clocks go forward is refused; one that occurs twice means the first. The time as yard prints it (`at:2026-12-24 1:13 pm PST`) is accepted and stores the same instant, when its zone is the owner's zone on that date (contracts.md, Printed times). For a real deadline only, with `--no-event` (below) |
| `in:<n>m`, `in:<n>h`, `in:<n>d` | Stored as `at:` at add time |
| `every:<n>h`, `every:<n>d` | Each `n` hours or days from add time (repeating commitments only); at least 1 hour |
| `count:<n>`, with `--query "<SELECT>"` | The query's number reaching `n` (count commitments, below) |

A stop's `--until` (parks.md section 2) and a hold's (move.md) also take three forms that `yard commitment add` refuses: `question:<id>:answered` (the `answer` to that question), `ticket:<id>:unparked` (the next `unparked` on the ticket) and `alert:<id>:resolved` (that alert resolved, by the line that clears it; console-api.md, Alerts a role acts on).

Rules:
- A commitment fires once, unless it was added with `--repeat`. A repeating commitment is a standing wake the role sets for itself: it takes a trigger with `*` for the ticket (`ticket:*:new`, `ticket:*:parked:<reason>`), `post:<kind>` or `every:`, fires each time the trigger matches, and stays open until the role runs `drop`. `yard commitment add --repeat` refuses any other trigger, and its error lists the allowed forms: a trigger that can match once would leave a commitment open for ever. `yard commitment done` on a repeating commitment is refused, and its error says to end it with `yard commitment drop` and a reason. `post:due` is refused as a repeating trigger, and no post `yardd` writes when a commitment fires is matched against commitments, so a fire cannot fire another. A fire leaves the commitment `open`, not `fired`, so the 24-hour missed rule below does not apply to it. Four limits hold a role's wake rate:
  - `yard commitment add --repeat` is refused for a role with no `max_tokens_per_day`. The owner sets that number; it caps what the role's wakes can spend.
  - `every:` is at least one hour, so a role cannot rebuild a polling loop (Evidence: 34% of the scheduling role's calls were polls).
  - A role holds at most 10 repeating commitments. The eleventh `add` is refused, naming them.
  - Each one shows on the role sheet with its fire count and tokens, and the self-improvement run sees the same with the count of fires that ended with no write (section 4), and drops the ones that do nothing.
- `at:` (and `in:`) is for a deadline: a time that matters by itself, such as "at 09:00 send the day's report". It is not for "check whether X happened": a role that waits on a merge, a deploy, a job's end or a free host names that trigger, which fires when it happens, and does not wake on the clock to look (Evidence: 34 of the coordinator's 288 activations in a day, 12-19 to 12-20, came from `at:` checks like "at 03:00 check whether t-1165 merged and the live sha carries it" or "if job 24909 still has not ended, stop it", and 11 of them set another `at:` to look again; t-1270).
- A ticket or post trigger fires in the same transaction as the write that matches it. The match runs inside the store call that appends the event or the post, so no write is missed and none fires twice.
- `add` is refused when the trigger can no longer happen or has happened: the ticket is closed, the time is past, the job has ended or does not exist, the ticket of a `live:` closed unmerged, or it is live in the running build already. The error names the reason, so the role acts now instead. `live:` takes a closed ticket that merged.
- When a ticket closes, no commitment is left waiting on a ticket that is gone, and a reminder already met starts no run (t-1475, D-1468-1):
  - One waiting on `closed`, `merged` or `live` fires as before, one not yet matched with the line "ticket closed before <trigger>". On a ticket closed unmerged, `merged` and `live:` fire this way. A `live:` on a merged ticket stays open: its ticket goes live after it closes.
  - One waiting on anything else about the ticket (a park, a job's end, a post) becomes `met`: closed by `yardd` with "ticket closed before <trigger>", with no `due` post and no activation.
  - One added with `--even-if-closed` fires with that line whatever it waits for.
  - The rule covers commitments that were already open when it was built.
- Each `met` commitment is one line of the role's next brief, in part 4, between the fired and the open ones; a resumed session's prompt carries it under "Commitments met", the one-line prompt of a restart included. The line is used up only when an activation whose brief or prompt carried it ends `settled` or `waiting`; after any other end it shows again (D-1475-1). Two activations briefed before either ends may both show it.
- Firing writes a post of the new kind `due`, from `yardd` to the role, with the ticket, the commitment's id and text, the trigger and what matched it. A fired commitment also starts an activation (section 3).
- A fired commitment stays `fired` until the role runs `done` or `drop`. One left `fired` for 24 hours counts as missed (section 9).
- A timed reminder (`at:`, `in:`, `every:`) does not start a run on its fire: it waits for the role's next sweep, and all of a role's due ones share one run (section 3, Reminder sweeps; t-1476), with its alerts and event reminders when the shared sweep is on (section 3, The shared sweep; t-2202). `yard commitment add --on-time` starts one at once instead, for one real deadline, so it takes `at:` and `in:` only (D-1476-1). With `every:` it is refused: "--on-time works with at: or in: only; a repeating reminder waits for the next sweep". With an event trigger: "--on-time works with at: or in: only; an event reminder waits for the shared sweep, or with it off starts when the event happens". A refused add stores nothing.
- A reminder that needs the role's `model` whatever `wake_models` says is marked: `yard commitment add --normal-model`, or `yard commitment mark <id> --normal-model` on an open or fired one (`--clear` undoes it). `add` and `list` show a marked one as ", normal model". Who may `mark` is who may `done` and `drop`.
- A one-time timed reminder says what it stands in for: `yard commitment add` with `at:` or `in:` is refused without `--no-event "<what you are waiting for>"` (at most 400 bytes, not blank), and the refusal lists the event triggers to wait on instead. The text is kept in `commitments.no_event`, so `yard query` finds the events still missing. `--no-event` is refused on an event trigger and on `every:`; repeating reminders are unchanged (t-1581).

#### Count commitments

`yard commitment add --role <r> --when count:<n> --query "<SELECT>" --then <text>` registers a wait for a number to reach `n`, so a role does not start a session to count. `yardd` reads the number itself, with no model (t-2905).

- The SELECT returns one row with one whole number; NULL counts as 0. It reads what `yard query` lets that role read, by the same guard, whoever adds it, on a read-only connection stopped after 1 second.
- `add` runs it once and prints the number. It refuses: a SELECT that fails, runs past 1 second or does not return one whole number; `n` below 1; `count:` without `--query`, or `--query` with another trigger; `--no-event`, `--on-time`, `--even-if-closed` or `--ticket` with it; a one-time one whose number is already `n` or more, since the role can act now.
- With `--repeat` it fires when the number goes from below `n` to `n` or more, and again only after a check found it below. One added already at `n` is accepted and says it waits for the number to fall first.
- A role holds at most 10 open `count:` commitments; the eleventh is refused, naming them. `commitments_cap`, the limit of 10 repeating ones and the daily budget a repeating one needs hold as for others.
- `yard commitment list` shows the SELECT, the last number and when it was read.
- `yard park --until`, a hold's `--until` and `wake_on` refuse `count:`.
- `yardd` checks every open one at each shared-sweep boundary (`sweep_minutes`), or each ten-minute boundary with the shared sweep off. Boundaries missed while it was down are not made up, nor is the one it started in: the next one checks. Checks run one at a time on a thread beside the dispatcher's tick, which stores each result when it next runs. A boundary reached while checks still run is checked once they end.
- Each check is a `yard count-check` process of its own, so that its end stops a query past its second, one inside a built-in function too. A process that lives 10 seconds is killed, and that is a failed check.
- A one-time one fires once. A repeating one fires again only after a check found the number below `n`. Both facts are stored, so a restart fires nothing twice. A check below `n` writes no post, job or activation.
- A check that fails 3 times in a row fires with "count check failed 3 times in a row: <error>" (the error cut at 400 bytes). A one-time one is then `fired`. A repeating one stays open and reports again only after a check has worked and 3 more have failed.
- A fire is delivered as any other event reminder's: with the shared sweep on it waits for the next boundary, so it is read at one and delivered at the next; with it off it starts the role at once. Each fire of a repeating one is a member of its own. The `due` post's event line is "count is <number>, n is <n>".

#### CI ending on a head

`ticket:<id>:ci_ended` wakes a role once, with a result it can act on (t-1580, D-1469-1, D-1580-1). The check set is the one yard judges the head by, picked by the function the pipeline uses: `draft_checks` while the PR is a draft and `required_checks` once it is ready (move.md, Draft pull requests). yard's own `yard/ci` status is not waited for. The set is picked by the PR's state when the head's checks end, so a PR marked ready first goes on with `required_checks`. If the head moves first, the wait follows the new head.

The `due` post's event line says "draft checks" or "required checks", the head, pass or fail, and the failed checks. It is one-shot: a role that was told of the draft checks and also wants the full CI adds it again once the PR is ready.

Which of two cases applies is decided when the checks end, not at `add`:

- While yard is in its CI wait for the ticket (not parked or held, and at its wait, rerun or merge step), it fires on yard's own verdict for the head. A rerun means the checks haven't ended; a merge of main moves the head, and the wait follows it. Failures main already has don't count as failed: the post says pass and names them as "also failing on main". A verdict that fails fires for that head, also when a CI fix round then pushes a new one. A failure can park the ticket or send it to a fix while other checks in the set still run: that is not the end of CI, so nothing fires yet and the case below applies.
- Otherwise (parked, held or at another step) it fires when every check in the set has ended on the current head, with GitHub's results as they stand, and the post adds "yard has not judged this head". Closing the PR without closing the ticket does not end this wait: the ticket is parked, and its completed checks still fire the commitment. A verdict yard gave on the head before is not used: a rerun may have changed the result. A check that still shows the attempt before a rerun yard asked for has not ended, including a run cancelled to give a red main's fix a runner and then requeued. The dispatcher reads these PRs on its periodic refresh; when the ticket's record changed during the read, it fires nothing and looks again on the next one, since the head it read may be an old one.

`add` is refused, saying so:

- when the head's set is empty;
- when the head's checks have ended already: yard has given its verdict on it, or, while yard isn't waiting, every check in the set has ended;
- when the ticket is closed or merged, or GitHub shows its PR merged before yard has recorded it.

With no head pushed yet the add is accepted, and waits for the first one; it is refused only when both sets are empty. If the set that then applies is empty, it fires once and says there were no checks to wait for. A ticket that closes or merges before the commitment fires leaves it `met`, as the other `ticket:<id>:` triggers. `yard park --until` does not take this trigger; a merge hold's `--until` does (move.md, Merge holds). `yardd` keeps each verdict in table `ci_ends` (migration `202612232300_ci_ends`), by ticket, head and set.

#### Main passing at a commit

`main:<owner>/<name>:green:<sha>` wakes a role once main has passed at `<sha>` or a later commit of main (t-1581). `<sha>` is 7 to 40 lowercase hex digits. A commit passes when every push run listed on it has finished and each of the repo's `main_checks` (its `required_checks` when that is empty; repos.md section 4) is there and passed. A check that is missing leaves the commit not passed, since its workflow may not have started, so a repo that names a check which never runs on main never passes for this trigger. With both lists empty there is no name to look for, and the checks listed decide. A failed run does not count, so a wait stays open through it and fires on the next pass. On its PR refresh the dispatcher reads main back to `<sha>`, however far main has moved, so a pass while `yardd` was down is still found, and the `due` post's event line says "main passed at <sha>". `yard park --until` and `wake_on` do not take this trigger; a merge hold's `--until` takes it (move.md, Merge holds).

#### A release containing a ticket

`release:<ticket>` wakes a role once, on the first published release of the ticket's repo that contains the ticket's merge (t-2892, P-19977), so a role does not set a timed reminder to look. A release contains a ticket when the release tag's commit has the merge commit as an ancestor, as GitHub's compare of the two says. Which releases count is part of the trigger:

- `release:<ticket>`: full releases only;
- `release:<ticket>:prerelease`: full releases and pre-releases that are not nightly;
- `release:<ticket>:nightly`: every published release, nightlies and pre-releases included.

A release is a nightly when its tag contains "nightly", in any case, whether or not GitHub marks it a pre-release. Drafts never count.

A ticket not yet merged is accepted, and nothing is read until it merges. From then on the dispatcher reads the releases on its PR refresh, and no model runs before the fire. Releases are tried in the order they were published, every one of them, however old and however many. `yardd` keeps the commit each tag pointed at when it was found not to contain the merge (table `release_compared`), so a later read compares only new releases and moved tags. The `due` post's event line is "release <tag> of <owner>/<name> contains <ticket>".

A ticket closed without a merge fires the commitment on the next read, saying no release will contain it; this includes one already closed at `add`. A read that fails is tried again on the next refresh, and after 3 failures in a row the role gets one `due` post saying why; the commitment stays open. A rate limit is a failed read like any other.

`add` is refused for an unknown ticket, a repo with no releases, releases that cannot be read, and a ticket already in a release that counts, naming its tag. `yard park --until`, a merge hold's `--until` and `wake_on` do not take this trigger. yardd reads releases with the GitHub access it already has.

#### A workflow run ending

`run:<owner>/<name>:<run id>:ended` wakes a role once, when that run of a repo in yard's config ends (t-2188), so a role that started a run by hand does not guess a time. The `due` post's event line gives the run's conclusion (such as success, failure or cancelled) and its link. `add` is refused for a run that has ended, naming its conclusion, and for one that cannot be read. On its PR refresh the dispatcher reads the run; if it was deleted or can't be read, the role is told so and the wait ends. A rate limit or a GitHub outage is not that: the wait stays open. A rerun started before the read is waited for, since the run's newest attempt is what is read. `yard park --until`, a merge hold's `--until` and `wake_on` do not take this trigger: a hold would clear on a failed run.

`add` is refused, saying why, when the repo is not configured, when the commit is not on main, or when main has passed at it or after it already, so the role acts now instead. If a force push takes `<sha>` off main after the add, no commit of the new history is at or after it: the wait stays open and does not fire unless main holds `<sha>` again, and the role drops it and adds one on a commit of the new history.

Table `commitments`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `C-<id>` |
| `role` | Owning role |
| `trigger` | The trigger as written, after `in:` is turned into `at:` |
| `ticket` | Ticket the trigger names, or NULL |
| `about_ticket` | For a timed one, the ticket its run's brief gives facts of; NULL when none, and on an event one (section 3, Reminder sweeps) |
| `fire_at` | Ms, for `at:` triggers; NULL otherwise |
| `text` | What to do, at most 400 bytes |
| `state` | `open`, `fired`, `done`, `dropped`, `met` |
| `repeat` | 1 when added with `--repeat`, else 0. A repeating commitment stays `open` through its fires |
| `fires` | How many times it has fired |
| `even_if_closed` | 1 when added with `--even-if-closed`, else 0 |
| `on_time` | 1 when added with `--on-time`, else 0 |
| `no_event` | For a one-time `at:` or `in:` one, what it waits for; NULL otherwise and on older rows |
| `waiting_since` | For one waiting for a sweep (a timed one, or an event one with the shared sweep on), ms: its fire or return; NULL otherwise |
| `clean_runs` | How many clean runs left this `at:` or `in:` one open |
| `listed_at` | For a `met` one, ms: when an activation whose brief listed it ended cleanly; NULL until then. Table `commitment_listings` (`activation`, `commitment`) holds which activations' briefs listed which |
| `count_query` | For a `count:` one, its SELECT; NULL on every other, as are the four below |
| `count_last`, `count_read_at` | The last number read, and when, ms |
| `count_failures` | Checks failed in a row; a check that works sets it to 0 |
| `count_armed` | 1 when it may fire: the last number was below `n` |
| `created_at`, `created_by` | Ms; the actor |
| `activation` | Activation that added it, or NULL |
| `fired_at`, `fired_post` | Ms; the `due` post |
| `closed_at`, `closed_by`, `closed_text` | Set by `done` or `drop`, and by `yardd` for a `met` one |

Commands:

| Command | Effect |
|---|---|
| `yard commitment add --role <r> --when <trigger> --then <text> [--repeat \| --even-if-closed] [--on-time] [--no-event <text>] [--ticket <id>] [--query <SELECT>]` | Adds an open commitment. `--query` goes with `count:<n>` only (count commitments, above). Refused at `commitments_cap`. `--no-event` is required for a one-time `at:` or `in:` and refused otherwise. `--ticket` names the ticket a timed reminder is about (section 3, Reminder sweeps). With `--even-if-closed` its ticket's close fires it rather than leaving it `met`. With `--repeat` it fires on every match and is stored with `repeat` 1, under the limits above |
| `yard commitment list [--role <r>] [--state open\|fired\|all]` | Lists them, oldest first |
| `yard commitment done <id> [--text <s>]` | Marks it done. Refused on a repeating commitment, whose end is `drop`. Refused on an `at:` (or `in:`) commitment that has not fired, with "C-<n> is due at <T> and has not fired; finish it after it fires, or drop it with --why": for a time trigger the time is the point, and a role that reads the text in its brief must not act on it early (t-1070). A post, topic or ticket trigger may be done before it fires. Nothing about the commitment is hidden from the role |
| `yard commitment drop <id> --why <s>` | Marks it dropped |

`--role` is trusted text until identities enforcement is on, as `--by` is today. From then the role is the actor. Inside an activation the CLI sends `YARD_ACTIVATION`, and `yardd` takes the role from the activation.

### 2b. Decisions

Decisions stay where they are: decision posts on the board and the `decisions` table on tickets. Two things change: a decision post has a reach, below, and the guard of section 5.

A ruling on one ticket, such as "this crate may not depend on that one", is often a rule every later ticket in the repo must follow. A long session kept it in context until a compaction dropped it. An activation on another ticket, at the same time or a day later, never has it. In the sources, the longest reviews were ones where a ruling stayed in a conversation and never reached a ticket or a document.

| Reach | Means | Who sees it later |
|---|---|---|
| `ticket` (default) | It settles only this ticket | Activations on the same ticket, brief part 7 |
| `repo` | A rule other tickets in the repo must follow | Everyone who reads the repo's document, once the change to it merges. Until then, every activation whose subject is in the repo, brief part 7 (section 3) |

A `repo` decision is not finished until its document says it. The document is the lasting record: lanes, reviewers and later activations read documents, not old decisions.

`yard post --kind decision [--to <r>] [--ticket <id>] [--reach ticket|repo] [--repo <owner/name>] [--doc <path>] [--doc-ticket <id>] [--replaces <post>]`:
- `--reach repo` requires `--doc`: the document the rule belongs in, as a path from the repo root, such as `docs/contracts.md`. An absolute path or one containing `..` is refused. `--doc` and `--doc-ticket` are refused on a `ticket` decision.
- The repo is `--repo`, or else the ticket's repo. The post is refused when there is neither, when the two differ, or when the repo is not configured.
- The document change. `--doc-ticket <id>` names the open ticket in that repo whose PR makes the change; the subject's own ticket qualifies when its PR edits the document. Without it, `yardd` files a ticket in the repo in the same transaction as the post: title "Record decision P-<id> in <doc>", body the decision's text and the document, done-when "`<doc>` states the rule of P-<id>". A ticket that is closed, or in another repo, is refused.
- `--replaces <post>` names an earlier live `repo` decision in the same repo that this one supersedes, such as one whose document ticket closed unmerged. It is refused unless that decision is live. On a `ticket` decision it names an earlier `ticket` decision on the same ticket: a reading that was corrected, or a note that was wrong. A `repo` decision that names a major one, whether ratified, awaiting its ratifier or objected to, must itself carry `--major`: without it the post is refused, naming the decision and saying to add `--major --to <role>`, so one role alone never drops what two agreed or puts an objected rule in force. Once the new one stands (at once for a minor decision, at ratification for a major one), the replaced one is left out of every later brief, the lanes' Amendments included, so nobody reads both and has to work out which stands.
- Only a role, the owner or admin may post a decision. A lane's own decision would reach its ticket's later lanes as an amendment, and `--replaces` could remove a role's, as a lane's unpark note is refused for the same reason. A lane asks through its job's result.
- `yard answer` and `yard settle` record `ticket` decisions only. A ruling given there that binds other tickets is followed by a `repo` decision post.

Columns added to `posts`. All are NULL on posts of other kinds, and `reach` NULL on a decision from before the migration reads as `ticket`:

| Column | Meaning |
|---|---|
| `reach` | `ticket` or `repo`; set on every new decision post |
| `repo` | `owner/name`; `repo` decisions only |
| `doc` | The document's path; `repo` decisions only |
| `doc_ticket` | The ticket whose PR changes the document, filed or named; `repo` decisions only |
| `replaces` | The decision this one supersedes, or NULL |

A `repo` decision's state is derived from the store, not stored:

| State | When | Live |
|---|---|---|
| `pending` | Its `doc_ticket` has no `merge.done` and is not closed | Yes |
| `lapsed` | Its `doc_ticket` closed with no `merge.done` | Yes |
| `recorded` | Its `doc_ticket` has `merge.done` | No: the document carries it |
| `replaced` | A later decision that stands names it in `replaces`: a minor one, or a major one once ratified | No |

A live decision is in brief part 7 of every activation on the repo (section 3), on the role sheet (below, "What the owner sees") and in the self-improvement run's inputs (section 4). A `lapsed` decision stays live: its rule is in no document yet, so dropping it would lose it. It leaves only when a new decision replaces it with a new document ticket.

A split closes its ticket, but the rule that ticket was to write is still coming. So in the transaction that files the slices, `yardd` moves the `doc_ticket` of each live `repo` decision naming the parent to one slice: the first whose body names the decision's post id (`P-<id>`), else the first whose body names its document, as the path from the repo root, else the last in build order. The slice's own body is read, not the parent's problem copied under it. The decision's text and ratification stay, and it is recorded when that slice merges. A decision that is not live at the split, such as one awaiting its ratifier, keeps the parent.

### Minor and major decisions

Not every decision needs a second role.

| | Minor | Major |
|---|---|---|
| What | Anything in the role's own area that is cheap to undo, a rule for its whole repo included. The post says what changed, why and how to undo it. A repair that restores what a document already says is minor, even to the factory: it ships, and is then posted with the line it restores | Hard to undo; disrupts another role's work; would stop work already running or leave it stuck; weakens a check, a review or a merge rule; rewords a charter |
| Who | One role. It stands once posted | A second role agrees first: `--major --to <role>`. It takes effect when ratified |
| Example | A rule that a repo's new modules carry a header | A store migration |

The owner's list is outside both.

`yard post --kind decision` gains `--major`. `yardd` sets it itself only on a decision whose body is a charter diff, and a role sets it for the other kinds, which `yardd` cannot recognise: `--reach repo` does not make a decision major. `--to` is optional on a minor `repo` decision: with none it is to nobody, as a role's `--fyi` root is, so it starts no activation and nothing waits on it. A minor `ticket` decision still names one. Decisions stored before 2026-12-25 keep the `major` they have. A major decision is addressed with `--to` to the ratifier: the role with the most context on it (section 1, Ratifying). When `--to` is left out, `yard post` sends it to the role the decider's `[roles.<name>] ratifier` names, and unset, to the chief of staff, the default ratifier; the chief of staff, which never ratifies its own decision, names with `--to` the role with the most context on its decision; with no chief configured, a role with no `ratifier` must give `--to` (D-1708-1). Config load fails when a `ratifier` names the role itself or a role that is not configured. A charter edit goes to the role that is neither its proposer nor the charter's own (section 1), or by the same default when the proposer is the charter's role. This is the one case where the affected role is not the ratifier: section 1 keeps a role from ratifying a change to its own charter, and it may object like any other role. Only the addressed role's `RATIFIED` counts on a major decision; any role may object.

- Ratifying is a reply to the decision whose first line is exactly `RATIFIED <id>`, and objecting is one whose first line is exactly `OBJECTION <id>`, with the reason below. `<id>` is the decision's post id, `P-<n>` (or bare `<n>`), its linked ticket decision id `D-<ticket>-<n>`, or the name its text gives it, `DECISION-<word>-<n>` (letters, digits and dashes in the middle part; t-1010). A `D-` id binds only to the post linked to that exact decision. A name binds only to a thread whose root decision carries that exact name as a whole token in its title or text; a reply naming another is refused like a mismatched `P-<n>`, and the refusal names the decision the root carries (D-1010-1). A decision that never names itself is ratified by its `P-<n>`. There is no command for either. A bare `RATIFIED <id>` is accepted; a condition goes on the lines below it and is counted (section 9). A role never ratifies its own decision, and a lane never ratifies.
- A decision's opening paragraph is one line, and the line right under it, with no blank line between, is `Read at <12-hex sha>.`, naming the commit the role read: the branch's head for a ticket's code, the base branch's for a document. `Read at: none.` when it read no code.
- Until it is ratified, a major decision is shown in brief part 7 under "awaiting <role>" and is not in a lane's Amendments. An objection leaves it out of both until the decider replaces it. A decision it names in `--replaces` stays live until the new one is ratified. A minor decision is in part 7 and the Amendments from the moment it is recorded.
- It is a post addressed to the ratifier, so it starts an activation for that role, which replies, as with a question.
- What the ratifier of a factory change checks: what a job started before the change and a job started after it will each see, and which briefs or lessons must change first.
- A `RATIFIED <id>` reply to a decision stored minor, from any role but the decider, is accepted and recorded, and makes the decision major and ratified. `--major` stays the only way a decision is made major when posted: `yardd` infers nothing from its text, since a keyword list would misfire both ways. A ratification only adds scrutiny, so refusing it is the wrong default (D-1081-1).
- Any role may object to a minor decision at any time. The decision stays in force. The decider replies: it replaces the decision, or keeps it and says why. If the objector objects again, the role that is neither the decider nor the objector decides (section 1, Ratifying).
- Nothing here reaches the owner's list. A decision of the roles, ratified or not, is never an owner's answer and is never recorded or shown as one.

Amended: owner 2026-12-19, one role per repo (the default ratifiers); owner 2026-12-20, the ratifier is the role with the most context on it, by default the chief of staff, and a second objection goes to the role that is neither the decider nor the objector.

Amended: owner 2026-12-25, a role decides alone whatever is cheap to undo, a rule for its whole repo included (t-2112).

### 2c. Lessons

A lesson is one short operational fact the role learned. Most lessons re-learned after compaction were command forms and tool quirks, so a lesson has a kind:

| Kind | Holds | Example |
|---|---|---|
| `command` | An exact command form to copy, in one code span | `` `yard wait --for <role>` sleeps until a post to the role arrives; do not loop on `yard read` `` |
| `quirk` | How a tool, shell, guard or model name behaves | "`zsh` expands `?` in an unquoted URL; quote every URL" |
| `fact` | Anything else | "a `pass_failed` park after a `yardd` restart clears with `yard unpark`; do not file a ticket" |

Any activation of the role may add one, not only the self-improvement run, and it is in the next brief whose scope it matches. A quirk that stops three lanes in an afternoon is learned on the first and applied to the second. The daily run merges and prunes what the day added.

There is no count cap. A lesson costs bytes in a brief, and only the lessons whose scope matches an activation reach its brief.

#### Scope

Each lesson has a scope: `always`, or one or more of the forms below. A lesson with several scopes matches when any one matches.

| Scope | Matches an activation when |
|---|---|
| `always` | Always. It cannot be combined with another scope |
| `repo:<owner/name>` | The subject's ticket is in that repo |
| `tool:<name>` | `<name>`, a command name such as `gh` or `delegate`, appears as a whole word in the rendered subject (part 6 of the brief) |
| `kind:<subject kind>` | The activation's subject kind is that kind: `topic`, `post`, `park`, `due`, `alerts`, `improve`, `status` or `status_prep` (section 3) |
| `park:<reason>` | The activation's subject is a park with that reason, such as `questions` or `spec_gap`, or `denied` for a command a guard refused. Any reason parks.md defines is accepted. It is the scope for a lesson about how to rule on that kind of park; a lesson about a question passed to another role is scoped `kind:topic` |
| `ticket:<id>` | The subject's ticket is that ticket |

#### What is not a lesson

| It is | It goes |
|---|---|
| A rule the role must follow every time | The charter's `## Standing rules`, by a proposed charter edit (section 4) |
| A defect in yard, a tool or a script | A ticket (`yard ticket new`). Remembering a workaround leaves the defect in place |
| Something to do later | A commitment (section 2a) |
| A decision | A decision post (section 2b) |
| A rule for a repo's code | A `repo` decision, which files the change to its document (section 2b) |

#### Storage

Table `lessons`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `L-<id>` |
| `role` | Owning role |
| `kind` | `command`, `quirk` or `fact` |
| `text` | At most 400 bytes, one paragraph |
| `evidence` | What it was learned from: a post (`P-<id>`), an event (`E-<seq>`), a miss (`M-<id>`), an activation (`A-<id>`), a journal line (`J-<id>`) or a refusal (`R-<id>`). Required; `add` checks that it exists. A finding from a group of refusals cites one refusal of the group; a finding about cost cites an activation |
| `created_at`, `created_by`, `activation` | When it was added (ms), actor, activation or NULL |
| `last_applied_at`, `last_applied_activation` | The last time it was loaded into a brief, and that activation; NULL until then |
| `replaces` | The lesson this one replaced, or NULL |
| `retired_at`, `retired_by`, `retired_why` | Set when replaced or retired |

Table `lesson_scopes` (`lesson`, `scope`) holds one row per scope, written with the lesson and never changed.

How "applied" is recorded: when an activation moves to `running`, in the same transaction, `yardd` sets `last_applied_at` and `last_applied_activation` on every lesson rendered into its brief, in part 3 or part 5. Its limits:
- It records that the lesson was in front of the model, not that the model read it, acted on it, or that it helped.
- An `always` lesson is applied on every activation, so the field tells nothing about it.
- A matched lesson cut by the budget is not applied. The activation's `lessons_left_out` lists it (section 3).
- `yard activation brief` prints a brief and records nothing.

#### Rules

- `add` with scope `always`, and `rescope` to `always`, are refused when part 3 as the brief renders it, its heading and closing newline included, would exceed `lessons_always_max_bytes`. The error names `lessons_always_max_bytes`, its value and the set's current size.
- Lessons are never edited. `--replaces <id>` and `rescope` write a new row and retire the old one in the same transaction. Each is refused unless the old lesson is live and the role's own, so two activations changing one lesson cannot both succeed.
- A `command` lesson whose text holds no code span is refused.

#### In the brief

| Part | Holds | Order | Over budget |
|---|---|---|---|
| 3, stable | Live `always` lessons | By kind (`command`, `quirk`, `fact`), by id within each | Cannot happen through `add`. If `lessons_always_max_bytes` is lowered below the live set, whole lessons are kept in that order to the budget, then the line "<n> always lessons left out; `yard lesson list --role <r>`" |
| 5, variable | Live lessons, other than `always`, whose scope matches the subject | `last_applied_at` newest first; never-applied ones after, newest added first; then by id | Each lesson is cut to 300 characters, then a line names `yard lesson list --role <r> --subject <kind>:<id>` for the full text. Cut lessons are kept in that order to `lessons_matched_max_bytes`, then the line "<n> matched lessons left out; `yard lesson list --role <r> --subject <kind>:<id>`" |

A lesson cut every time is never applied, so it stays at the bottom of the order. The self-improvement run sees each lesson left out and how often (section 4), and narrows its scope or retires it.

#### Commands

| Command | Effect |
|---|---|
| `yard lesson add --role <r> --kind command\|quirk\|fact --scope <s> [--scope <s>...] --evidence <id> --text <s> [--replaces <id>]` | Adds a lesson |
| `yard lesson rescope <id> --scope <s> [--scope <s>...] --evidence <id>` | Replaces it with the same text under the new scope |
| `yard lesson retire <id> --why <s> [--evidence <id>]` | Retires one with no replacement |
| `yard lesson list [--role <r>] [--subject <kind>:<id>] [--history]` | Live lessons by id, with scope, evidence and last applied. `--subject` shows the lessons the role's brief for that subject carries in part 5, matched against the subject as the brief renders it, and where the same cut falls; `--history` adds retired ones |

### 2d. Entries

An entry is long-lived text a role keeps current in place: a convention, a piece of running state. Posts, decisions, the journal and lessons are append-only, so before entries such a thing was posted again or lost in history (t-1204, gap 1 of the wiki move). Each write is a new version and every version is kept.

An entry is named by its scope and a name. The scope is `all`, a repo (`owner/name`) or a role; the config must name the repo or role. The name is 1 to 64 bytes of lowercase letters, digits and `-`. A version's text is at most 16 KB, not blank, and redacted as a post is.

Who may write (set or end): a repo's role in its repo's scope, a role in its own scope, any role in `all`. The owner and admin may write any. A lane, a worker and the review worker write none; anyone with a token reads any.

An entry is never put in a brief by itself: briefs keep lessons and decisions. A role reads an entry when a brief, a charter or a lesson names it, with `yard entry show`.

Ending retires an entry; its history stays. `yard entry set` on an ended entry revives it (D-1204-1): it writes the next version and the entry is live again, and the history keeps the end (who, when, `--why`) as its own row between the versions.

| Command | Effect |
|---|---|
| `yard entry set <scope> <name> --by <role> (--text <s> \| --file <path>) [--why <s>]` | Writes the next version, reviving an ended entry. `--file -` reads stdin |
| `yard entry show <scope> <name> [--version <n>]` | The newest version, or version `n`: number, author, time and text, marked `ended <date> by <role>` when ended |
| `yard entry list [<scope>] [--all]` | Live entries, by scope then name, at their newest version; `--all` adds ended ones, each marked `ended <date> by <role>` |
| `yard entry history <scope> <name>` | Every row, oldest first: each version's number, author, time and `--why`, and each end's author, time and `--why` |
| `yard entry end <scope> <name> --by <role> --why <s>` | Retires it. Refused for an entry never set or already ended |

`yard --backup <path>` runs `entry show`, `entry list` and `entry history` over a backup copy of the store, opened read-only (t-1232; `docs/contracts.md`, "Reading a copy").

Entries are not in `yard search` or `yard query` yet.

### What the owner sees

`GET /api/roles/{name}` gains four lists. The console's role sheet shows them; the owner changes them only by a note to the role.

| Field | Source |
|---|---|
| `lessons[]`: `id`, `kind`, `scope[]`, `text`, `evidence`, `created_at`, `last_applied_at`, `replaces` | Live lessons |
| `lessons_changed_7d` | Lessons added, rescoped or retired in 7 days |
| `commitments[]`: `id`, `trigger`, `text`, `state`, `fired_at`, `repeat`, `fires`, `tokens` | Open and fired commitments. `tokens` is the sum, over the activations its fires started, of `tokens_in`, `cache_read`, `cache_write` and `tokens_out`. The sheet shows a repeating one with its fire count and tokens |
| `repo_decisions[]`: `id`, `repo`, `doc`, `doc_ticket`, `state` (`pending` or `lapsed`), `text`, `at` | The role's live `repo` decisions (section 2b), whose document change has not merged, oldest first. The sheet marks a `lapsed` one |
| `activations[]` | Section 6 |

`due` posts show in the activity tab as kind `due`.

## 3. Activations

A role can run `yard guide` to list the on-demand guides, or `yard guide <topic>` for `question`, `commands`, `decision`, `query`, `lesson`, `channel`, `merge`, `flake` or `release`. Each includes guidance and command forms; `question` includes the keep-list procedure and worked cards, and `query` names the tables and the command for their current schema. The guides are built into the CLI and need no service. The activation preamble keeps only what every session needs at its start; the rest of its guidance is in these guides. It gives one line per command, made from the command definitions (`cli/command_forms.rs`) with every required flag, at most 150 characters each; the note and commitment forms also state their conditional text requirements: `unpark`, `ticket edit`, `ticket place`, `answer`, `ticket new`, `commitment add`, `ticket hold`, `note`, `post` and `ticket mark` always, then `activation end`, `read`, `resolve`, `settle`, `approve` and `journal add` while the preamble stays within its limit. `yard guide commands` lists all of them. A refused question or decision post points to its guide without changing the refusal's meaning.

An activation is one session `yardd` starts for one subject. Which model it
runs on depends on what woke it, when the role sets `wake_models` (section 10,
"The model of a session").

| Subject kind | Starts when | Subject id | Ticket |
|---|---|---|---|
| `topic` | Another name posts in a thread the role is subscribed to (a thread opened to the role, a post in one it is in, or a tag: console-api.md, Who gets a post), unless the post's `--fyi` names the role. A post by a configured role starts the role only when it concerns it: it names it (the root's addressee, an `--ask` or `--to`, or a root to `all`), it is a `--reply-to` of the role's question or decision, or of a post of the role's that names the writer, or the role's newest ended run that had the thread as its subject or posted in it ended with a declared wait on the writer (console-api.md, Who gets a post; t-1465). The owner's reply starts only the roles it is for (console-api.md, Who gets a post; t-3019) | Root post id | The topic's ticket |
| `post` | A `post` from `owner`, or an `alert` (except batched yardd alerts, below) or `decision` post (a decision to ratify), is addressed to the role outside a thread (`yardd`'s alerts include a merge waiting on the role's second review of a head, move.md, "A second review for named paths"; t-1158); or an `answer` or `decision` from `owner` is addressed to the role, in a thread or not | Post id | The post's ticket |
| `park` | A ticket parks with a reason in the role's `parks`, and the stop does not wait for the shared sweep (below), whose run is a `due` one; a role's own stop starts no run of it (parks.md section 2, A role's own stop). A stop's `--until` trigger unparks with no run, and one that can no longer fire starts the taker (parks.md section 2, A stop can say when to unpark) | The `parked` event's seq | The ticket |
| `due` | A commitment fires, or a `wake_on` trigger matches | Commitment id (an event reminder, or `--on-time`), a reminder batch written `due:R-<batch id>` (the other timed ones), a part of the shared sweep written `due:S-<part id>` (The shared sweep, below), or the matched record; for a match of a repeating commitment's trigger, its `due` post, written `due:F-<post id>`, so two matches before the role starts are two activations, each with its own ticket (an `every:` fire has no match and goes to a sweep) | The trigger's ticket; none for a batch |
| `alerts` | With the shared sweep off, the fixed 10-minute sweep finds pending yardd alerts for the role (below) | Batch id | None; each member names its ticket |
| `improve` | The self-improvement run is due (section 4) | None | None |
| `status` | The repo's status note is due, or `yard status --note <repo>` asks for one (The status note, below) | The note's id, written `status:<id>` | None |
| `status_prep` | A status note is due or asked for, and its role has a park or a repeated failure to handle first (The status note, The preparation run) | The preparation run's id, written `status_prep:<id>` | None; its list names each ticket |

### Alert sweeps (t-1281, D-1281-1 and D-1281-3)

This is how alerts are swept with `sweep_minutes = 0`. With it above 0, The
shared sweep (below) replaces the clock and the batches; what counts as
delivery is the same.

Delivery is active in t-1283, on the storage prepared by t-1282.
`alert_delivery` keeps each alert post, recipient role and answering reply;
`alert_batches` keeps the role, fixed sweep time and end time;
`alert_batch_members` keeps the original post membership. Registration is
explicit, so migration neither enrolls existing alerts nor changes their wakes.
Replies update only delivery state, not the alert's condition or resolution.

Every yardd alert to a role is batched except an alert for a merge waiting on
that role's second review (move.md, "A second review for named paths"), including
its reminder card, and the alerts of a red release run (`release:<repo>`) and a
failed listed workflow (`workflow:`; order.md, "A failed listed workflow starts
the repo's role"; t-1721). Each such exception starts its own activation immediately
and pulls no pending alert forward. Owner, role and lane posts keep their
existing immediate wake rules.

Sweeps run at fixed 10-minute clock boundaries (:00, :10, :20, :30, :40, :50),
not ten minutes after an alert. At a sweep, recheck pending alerts, resolve those
whose causes cleared (including an undelivered alert whose ticket closed), and
queue one `alerts` activation per role with any left. Its frozen membership
lists each alert's ticket, kind and post id. A shared CI failure-group alert also lists every grouped test in its entry, including names moved to the post's detail by the board's display budget (pipeline.md, "One failure on many tickets"). Alerts arriving while a batch is
queued or running never join it; they wait for the next sweep.

Immediately before launch recheck only those members: omit cleared or answered
alerts, resolve cleared ones, and launch nothing if none remain. Never rebuild
the batch or add new members at launch. Each batch gets a fresh `alerts` session,
one per sweep, never resumed.

An alert is delivered only when its role replies naming that alert post with
`--reply-to <post id>`. A general post answers none. A reply marks it answered
for wake purposes, not resolved: a condition alert remains open until its cause
ends. Answered alerts never enter a later sweep. When the batch ends for any
reason, including failure, timeout, stop or yardd restart, each listed alert
that has no reply and still holds returns to the next sweep. There is no retry
inside the batch and no resume of its session.

Evidence: on 12-19/20, 71 of the coordinator's 288 activations were yardd alerts,
costing $26.42 of $95.39. Replaying fixed 10-minute windows saved an estimated
$10.82; this is an estimate, not a measured post-deploy saving. Batching unrelated
conversation subjects was rejected because a session is memory of one subject.

### Reminder sweeps (t-1476, D-1468-1)

This is how timed reminders are swept with `sweep_minutes = 0`. With it above 0,
The shared sweep (below) replaces the clock, the batches and the rule for what
does not fit; the rest holds in both.

Timed reminders that are not `--on-time` share the alert sweep's clock, timing
and membership rules, in batches of their own (`reminder_batches`,
`reminder_batch_members`), never mixed with alerts. At each boundary `yardd`
queues one `due` activation per role for the reminders that began waiting at or
before it. The batch is frozen: one that falls due later waits for the next
sweep. One that fires again while it waits keeps its first wait, so a later
`every:` fire does not move it past a boundary it was due at. Immediately before launch, members marked done or dropped are left out,
and nothing launches when none remain. Each batch has its own session, never resumed, and no run of
a timed reminder is resumed or restarted, an `--on-time` one included. A batch
with any marked reminder runs on the role's `model`, the unmarked ones with it
(section 10, "The model of a session").

The run closes each reminder with `done` or `drop`; a repeating one stays open.
What a run leaves returns by these rules, each reminder on its own:

- A run that ends `failed`, `timeout`, `interrupted`, `compacted` or `stopped`
  returns every reminder it left open to the next sweep.
- A clean run (`settled`, `waiting`, `unsettled`) that leaves an `at:` or `in:`
  one open returns it once. After the second clean run it stays `fired` and
  starts nothing more; the 24-hour missed rule reports it.
- An `every:` fire a clean run carried is delivered; the next period fires it
  again.
- An `--on-time` one left open or failed joins the next sweep.

The whole brief, not only its subject, gives no live reminder but the batch's.
Its Commitments part has only the met ones not yet listed, and its headlines
leave out the open and fired ones the role added.

A run counts as a delivery only of what it was shown. Before the brief is built,
reminders that do not fit `subject_max_bytes` whole leave the batch and wait for
the next sweep. Each keeps the time it first began waiting, not the batch's
boundary, however long the batch was queued. A sweep lists the longest waiting
first, so one passed over goes ahead of every newer one in its next batch, and
at least one is always listed. Batches already queued still run before it. The alternative,
listing past the budget, was rejected because the budget bounds the brief. After
a compaction the list is put back whole (section 10), since no other part has it.

A timed reminder (`at:`, `in:`, `every:`) keeps the ticket it is about, so
neither run has to look it up (D-1468-1, D-1477-1). `add` stores the ticket the
adding run was about, open or closed, and `--ticket <id>` names another. A run
of one reminder's own passes its reminder's ticket on; a sweep's run is about no
one ticket, so what it adds has none unless named. `--ticket` takes a closed
ticket, refuses an id that does not exist, and on an event trigger refuses the
add, storing nothing: accepting and ignoring it would let a role think the ticket
is attached. An event reminder keeps no such ticket either way.

The shared run's brief, and an `--on-time` run's, give under each such reminder
the ticket's state (`open`, `parked` or `closed`), its step (for a closed
ticket, where it stood when it closed) and its last event. A reminder with no ticket, as every row from before,
is listed without these. The ticket only supplies facts: its closing neither
fires nor closes the reminder, which is why they are stored apart from the
trigger's ticket.

Commitments open before this followed the new rules without being added again.

### The shared sweep (t-2202, t-2203 and t-2204; t-2194; P-14338)

One session handles the stopped tickets, role asks, reminders and alerts that wait for a
role, so ten small matters do not cost ten starts. Three keys of `[roles]` set it:

| Key | Default | Meaning |
|---|---|---|
| `sweep_minutes` | `0`; the shipped config sets `15` | Minutes between boundaries, on the clock (:00, :15, :30, :45). `0` turns the shared sweep off: alerts and timed reminders keep their own 10-minute sweeps (above), an event reminder starts when it fires, and a stopped ticket when it stops |
| `sweep_max_members` | `10` | Members of one session at most |
| `sweep_patient_minutes` | `60` | Minutes patient members wait before they start a session by themselves (What waits, below). `0` makes no member patient; a value below `sweep_minutes` acts at the next boundary. No effect with `sweep_minutes = 0` |

The app's ticket page and `yard status` show an eligible stop as waiting for the
sweep, when it began waiting, and the boundary due. A frozen member waiting to
launch keeps its boundary, even when overdue. A lifted or closed stop, a stop
whose run started, and one that exhausted its two clean runs show no sweep wait.
With the shared sweep off, no stop shows a sweep wait.

**What waits.** Timed reminders, event reminders (each match of a repeating one
is a member of its own), the alerts that Alert sweeps batches, and stopped
tickets (parks) whose taker is the role, from the stop or from the move that gave
it to the role. A ticket waits once: a newer stop takes the older one's place and
keeps the time it began waiting. A role's `post` or `alert` that
asks another role for an answer waits too: the existing concern, subscription,
`--fyi`, budget and attached-session rules still decide who owes it an answer.
Each recipient has its own membership. A matching `wake_on` does not bypass the
sweep for that recipient's ask; unrelated matches keep their own starts.

Members are prompt or patient (t-3016). A **prompt** one makes the next boundary
start a session. A **patient** one does not by itself; it is one of:

- a timed reminder (`at:`, `in:`, `every:`) whose ticket, if it has one, is
  neither parked nor urgent;
- the alert `yardd:cpu` or `yardd:memory`. The list is in the code, so an alert
  with any other key, a new one too, is prompt.

Every other member is prompt, as is one that an earlier session left or handed
up. A repeating reminder delivered by a clean run is not left by its next fire.
A patient member whose ticket becomes parked or urgent is prompt from then on.

**What starts at once.** The owner's posts, answers and decisions, and a reminder
one of them fires; a decision to ratify; a reminder added with `--on-time`; the
alert of a red main (`main:`), of a red release run (`release:<repo>`) and of a
failed listed workflow (`workflow:`); and an alert for a merge waiting on the
role's second review, with its reminder. Of stops: one of an urgent ticket, one
with the reason `denied`, one that an owner's post brings, and one whose `--until`
can no longer fire. A ticket made urgent while its stop waits, for a boundary or
in a part not yet started, starts that stop's own run then, and the stop leaves
the sweep. Answers and decisions, including a decision to ratify, stay immediate.
Other `wake_on` matches, status notes and `improve` start as they did.

**A boundary.** `yardd` freezes what began waiting at or before it, the longest
waiting first, in parts of at most `sweep_max_members`, and queues one `due`
activation, `due:S-<part id>`, for each. A role's boundary is swept once: what
comes later, or while a part is queued or running, waits for the next.

With a prompt member, the patient members waiting join it under the same order
and limits. With only patient ones, the boundary queues nothing until the oldest
has waited `sweep_patient_minutes`; then all of them go. The wait counts from
when the member first began waiting: a restart of `yardd` does not reset it, nor
does a repeating reminder firing again.

**Just before a part starts:**

1. Members closed, answered or cleared since leave it: for a stop, one whose
   ticket was unparked or closed, moved to another taker, or stopped again for
   another reason. With none left, no session starts.
2. Members that do not fit `subject_max_bytes` whole leave for a further part of
   the same boundary, queued at once. At least one member always stays.
3. The model is chosen from the members that stay (section 10, "The model of a
   session"). When the part runs on a cheaper one, members marked
   `--normal-model` leave together for a further part on `model`. When all of
   those are patient reminders that have not waited `sweep_patient_minutes`,
   they go on waiting instead, as they do when a part holds nothing else: they
   join only a part that runs on `model` anyway, or share one at their time.

Reminder sweeps leaves what does not fit to the next boundary; here that would
be 15 minutes more for each full brief.

**The run** treats each member on its own: a reminder is closed with `done` or
`drop`, an alert or role ask is answered in its own thread with `--reply-to`, a stopped ticket is unparked,
answered, moved or closed, or left with the reason written on it, and what it decides about a
ticket is written on that ticket. A stopped ticket is handled for this sweep once its
current taker writes a `yard note` on it after the current stop began or, if it
was moved since, after its latest move. A note by another role or from before
that stop or move does not count; a new stop needs a new note.
The ticket stays parked and visible in status and parked lists, and a note is no
wait for the status note's preparation run (The status note, below). A session is
never resumed or restarted. After a compaction the part is put back whole.

A role may instead handle an open role-post member with `yard topic pass <post> --why <line>` when it has nothing to add. The pass records the reason for that role and post, not an end declaration; other members and other recipients remain open. A passed post is not handed up or returned to a later sweep. The command refuses non-members, alerts, reminders, stopped tickets and owner posts; they retain their own handling. Reactions and replies to another post do not handle the member.

**What a run leaves.** A run that ends other than clean returns every open member
to the next boundary. A stopped ticket handled by its taker's note is no longer
open for the sweep, so a clean run need not return it or hand it to the normal
model. `--settled` accepts it when nothing else is open; its refusal names a
note as a way to handle a stop. `--waiting-on <ticket>` remains for park
activations only. After a clean run, a member still open returns once; a
second clean run that leaves it starts nothing more. An alert then stays open and
follows its own time to the owner; a reminder stays `fired`, for the 24-hour
missed rule; a stopped ticket stays parked and follows the stale and 24-hour rules
(parks.md section 4). The two runs are counted for each stop event and role, so a
new stop, or a move to another role, waits for a sweep again. A role ask is
no longer open for a recipient after its reply to that post, after the thread
is settled, or after its ticket closes; otherwise two clean runs leave it on
the board without another start. A repeating reminder's fire is delivered by the first clean run.

**One member that needs `model`.** `yard activation hand-up --only <item> --why
<line>` (`C-<n>`, `P-<n>` or `t-<n>`, repeatable) moves the named members of a cheaper run
to a further part on `model`, at once, with the line; the run keeps the others.
`C-<n>` of a repeating reminder names all its matches in the run; one match is
named by the `P-<n>` of its "What matched".
It is refused for an item that is not open in the run. Naming every open item of the
run is a plain hand-up instead, as without `--only`: the run is handed up whole, and
the one line says so.

**The record.** `role_batches` keeps each part's role, boundary, number, whether
it is for `model`, its member count at launch and how it ended;
`role_batch_members` its members, their pass reasons for role posts, and which of them a run was launched with; `fire_waits` the matches
waiting, `post_waits` the asks waiting per recipient, and `stop_waits` the stopped tickets waiting. The cost of a
part is the sum of its runs' `activations.cost_usd`, and `yard activation show`
prints it with the member count. A run's tokens count in equal shares to the
budgets of the members it was launched with; one that left before the launch
takes none. The run's `wake_reason` is `reminder`, `alert`, `post` or `park.<reason>` when
all its members have that one key and `sweep` when they are mixed; `sweep` has no `wake_cache`
key and uses `prompt_cache`.

Turning the sweep off starts each waiting ask, match and stop at once and gives the waiting
reminders and alerts to their own sweeps. Parts already queued still run.

A post from `owner` wakes the role (spec 4.8), and it is how the owner asks for a change to the role's lessons or commitments (section 2, "What the owner sees").

Each kind the owner's app or console writes to a role wakes it or is skipped on purpose (t-1153):

| What the owner does | What is written | Wakes the role |
|---|---|---|
| Writes to the role in a new thread | `post` from `owner`, no thread | Yes: a `post` subject |
| Replies in a thread | `post` from `owner` in the thread | Yes: a `topic` subject for each role the reply is for, while the thread is open: those it tags, else the writer of the post it quotes, else the thread's lead, plus any role waiting on the owner (console-api.md, Who gets a post; a stand-up's topic, open or closed: section 4, The stand-up). A typed yes or no recorded as an answer (identities.md section 4) is still sent to each session running on the thread, but starts nothing itself: the answer does, as the next row says |
| Answers a question, by a card's choice or in words | `answer` from `owner` to the asker, in the question's thread | Yes: a `post` subject. The answer settles the question's thread, so the `topic` trigger would start nothing for it; the asker is started on the answer instead, and the thread starts nothing more for it |
| Closes a question with a note (console-api.md, Kinds, `question`) | `yardd`'s card-resolved `event`, then `post` from `owner` to the asker in the question's thread | Yes, the asker alone, once: a `topic` subject, by the rule below that a settled thread still starts a role for a later post. No other subscriber starts. An open `post:post` commitment of the asker that the note matches fires, with its `due` post, but starts no second activation: the one on the thread lists it. For a question `yardd` asked, the role "A reply to `yardd`" names. The note is no answer and no approval, and the brief says so on the line before it |
| Records a decision for the role | `decision` from `owner` | Yes: a `post` subject |
| Asks the role a question | `question` from `owner`, a thread's root | Yes: a `topic` subject, the role being subscribed |
| Dismisses an alert (console-api.md, Needs you, Dismiss) | `event` from `owner` in the alert's thread | No, on purpose: only an alert to the owner can be dismissed, and an `event` starts nothing |
| Presses a button, or reacts | `yardd`'s record of it, a `post` from `yardd` in no thread | No, on purpose: the record is not the owner's post and opens no thread |

A post from `owner` addressed to `all` follows t-1147. A settled thread still starts its subscribers for a later post, busy or idle, as an open one does (a busy role's running activation goes again), including when the post arrived after its settled declaration and the run times out, whether or not the post was delivered to it; a settled park starts nothing. While a live session is attached to the thread, none of this starts anything (section 8).

An `alert` from `yardd` to a role is both a post and a topic root, with `yardd` and the role subscribed, as console-api.md (Alerts a role acts on) sets out. It waits for the alert sweep, or the shared sweep when it is on (both above), except second-review alerts and their reminders, and the `release:<repo>` and `workflow:` alerts, which start a `post` activation immediately. The `topic` and `wake_on` triggers do not bypass batching for a root yardd alert addressed to an activating role.

### The brief

`yardd` assembles the brief from the store. It is the session's first prompt. Budgets, order within each part and cuts are in section 6.

1. `briefs/activation.md`: how an activation works, which commands it uses, what it posts and does not post, and when to stop. Same for every role.
2. The charter, standing rules included.
3. The live `always` lessons (section 2c).
4. The open and fired commitments, and the `met` ones not yet listed (section 2a). A fired one, and one on the subject's ticket or topic, is given whole. Every other open one is one line: its id, trigger, ticket and the first 80 characters of its text. When a line cut a text short, the part ends with `yard commitment list --role <role>` for the full text (t-1472). A focused brief (below) gives only the fired ones, those on its ticket or thread and the `met` lines, then "<n> commitments not about this subject left out; `yard commitment list --role <role>`".
5. The live lessons whose scope matches the subject (section 2c), each cut to 300 characters; when one was cut, the part ends "Full text: `yard lesson list --role <role> --subject <kind>:<id>`". The same cut applies to a lesson in a resumed prompt's changes, which then name `yard lesson list --role <role> --history`, since a retired lesson is only listed there.
6. The subject: a topic's posts in order, where an owner post sent as its own message has only its id and "Given below, in the owner's own message" (section 10, "The owner's words"); a post; a ticket's title, done-when list, last 40 events and park report; a fired commitment and what matched it. For a returning subject, also the block in "A returning subject". The full brief of a Direct thread also holds the conversation's recent posts (section 10, "Direct threads with the owner").
7. Decisions (newest first by time; two entries of one time order a `decisions` row ahead of a post, then the later record first): first the 10 newest `ticket` decision posts and `decisions` rows that name the same ticket, a replaced one left out; then the 5 newest on tickets joined to it by a blocker edge in either direction, since a ruling on a shared cause binds the tickets around it; then the live `repo` decisions (section 2b) of the subject's repo, by any role, newest first. A `repo` decision appears only in the second group, whatever ticket it names, so one that is `recorded` or `replaced` is in neither. The subject's repo is its ticket's repo, or, for a `post` subject with no ticket, the post's `repo`. A subject with neither gets no decisions.
8. The factory now, one line each. For a subject with no ticket, for a triage note or an alert post whatever its ticket, and for a status note's pack, the whole list: tickets running, with step and host; parked tickets, with reason, taker and age; open wait conditions (parks.md); each repo's main, with any failed check named; each host's caps and what is in use; and the role's last 10 activations, with subject and how each ended. A long session carried this in its head, and wrongly at times: it launched a ticket that was already running. A fresh activation has none of it unless the brief says it. For any other subject with a ticket, only what bears on it (t-1472, D-1472-1):
   - the ticket's own running or parked line, and its open blockers;
   - each open wait condition about the ticket, its repo, or a host it is on or marked for;
   - its repo's main line, only while main is red or merges are held;
   - its host's line, only while the host is disconnected, paused or low on disk; a ticket with no host yet has none. A host whose worker has never registered is disconnected; one that runs inside `yardd` has no worker and is connected;
   - of the role's last 10 activations, those on this ticket;
   - one line of counts for the rest (running, parked and waiting tickets, hosts connected of all, open conditions elsewhere), ending "yard status for the rest". With nothing else, the part is this line.
9. The ask: what settles this subject.

The skills the subject's thread carries, or for an alert batch each alert's thread, go whole right after the shared fixed part (skills.md, Skills on posts).

**What a brief is focused on** (t-2199). A `park`, `post` or `topic` subject is focused: it gets the commitments of part 4 and the journal lines (section 10) that touch it, and a count of the rest with the command that lists them. A journal line touches the subject when it was written on its ticket, thread or session, or names its ticket. A triage note, and a post or thread that is an `alert`, keeps every commitment, journal line and factory line, within the budgets. Other subjects are as before. Help-page use before and after is measured with `eval/help_use.py` (eval/README.md).

**For your information** (t-1464, D-1464-1) comes just before part 7a, when there is something to list. It holds reaction inbox items (console-api.md, Reactions), as well as the posts in threads that reached the role without starting it, because the post's `--fyi` names it (console-api.md, Informing a role) or another role wrote it and it does not concern this one (the `topic` row above), and the owner's replies that were for other roles (t-3019), shown as the owner's posts; and that no run of the role has been shown; section 10 says when one has been. The status note's brief and the self-improvement run's have no such list and mark nothing in it shown, so the posts wait for the role's next other run. In a park's thread, which starts its taker only and nobody once settled, another role's post is listed for every other subscriber too, named or not. Another role's post that does not concern this one is listed even when the role has no daily budget or a live session is attached to the thread. A post that does concern it, and that only one of those two kept from starting it, is not listed, nor is any post in a stand-up's topic, `--fyi` or not.

### A returning subject

About half of all subjects come back after other work, hours later (Evidence). A return resumes the subject's session (section 10) with what is new. When that session cannot be resumed, the return gets a fresh session with a full brief, which carries what the earlier activations on the subject left:

| Item | Cap |
|---|---|
| Each earlier activation on the same subject or ticket: id, end reason, ended at | 5 newest |
| The newest one's final text | First 1,500 bytes; left out when the session-age rule starts the activation fresh with a handoff that carries that text whole (section 10) |
| Posts on the subject since the newest one ended, marked as new; the owner's own are given as in section 10, "The owner's words" | Within `subject_max_bytes` |
| Open and fired commitments on the same ticket or topic | In part 4, ahead of the others |

A subject is the same when its kind and id match, or, for a `park` or `due` subject, when the ticket matches. The block is part of the subject, so it does not touch the stable part.

Resuming is the rule since section 10. What the evidence measured, 116k to 167k tokens re-read per late return, came from sessions that held every subject of days of work. A session holds one subject, and the harness compacts it at `compact_window_tokens` with its state put back.

### What an activation posts

| Posts | When |
|---|---|
| `decision` | It decides something within its charter. A rule other tickets in the repo must follow has reach `repo` and names its document (section 2b) |
| `alert` | Something needs the owner or another role and no question form fits: a spend limit, a broken host, a guard it cannot pass |
| `question` | It needs an answer it cannot get from the store |
| `answer` | It answers a question addressed to it |
| `post` | Anything else it adds: a report a commitment's text asks for, a self-improvement run's report, a thread it opens to talk |

It does not post status that restates what the console shows: ticket states, parks, merges, CI results, which lanes run. `yard guide channel` says: "Post only when you add something. Do not acknowledge, and do not restate agreement or which side you are on: a post that says only that you agree is not posted." Next to it, it names `yard activation end --settled` (section 3, How an activation ends) as the way to end settled on a post the role has nothing to add to. Every subscriber but the writer gets each post, and a post that names a role to act starts it (console-api.md, Who gets a post): it asks one question whose answer changes what the writer does next, or makes one request the reader can act on. "Agreed?", "anything else?", "let me know" and "OK to proceed?" on something the role may already do are not questions: it acts. A reply that gives what the other asked for adds something, since the asker waits on it: a ruling, a ratification, a fix someone waits on, or "done" or "blocked" on work it was handed. A reply to the owner answers its first line and stops once answered: 3 sentences or 400 characters for a question or remark. It runs longer only when the owner asks for detail, options or discussion, or a decision needs its choices argued. It leaves out how a thing was found, what was ruled out and other open work; one closing line may name that work, and the owner asks (`briefs/guides.md`, Posting). Roots stamped with an activation and with no `reply_to` are counted per day (section 9).

When the owner is waiting and an answer needs a job, a build or anything over about two minutes, the role first posts one short reply with what is already known and what is being measured, then does the work. This reply is an exception to the ban on acknowledgements: it tells the waiting owner what to expect, not merely that the role agrees.

A role that names a role on a plain post says which it means (t-1466): `--ask <role>` when it must act or answer, `--fyi <role>` when it only needs to know, since a status update sent as a request starts a paid run that has nothing to do. `--to <role>` is refused there, and so is a reply that names nobody and would reach nobody, except in a thread whose root `yardd` wrote, where the reply is the record of what the role did (D-1466-1; console-api.md, Who gets a post).

### How an activation ends

The session ends when its process exits. The preamble tells it to stop once the subject is settled, or once it has posted and now waits on someone. An activation's prompt carries no status instruction, and nothing reads its text for a status, as with a job that ends through `yard job end` (harness.md section 1): its end reason comes only from the store, the exit and the clock, or from what the activation declared with `yard activation end` (t-1156, D-1156-1). On exit, `yardd` records it:

| End reason | When |
|---|---|
| `settled`, declared | On a clean exit, the activation's last `yard activation end --settled --why <line>`, whatever it wrote after it. Refused, saying what is open, while the store holds the subject open: a park still parked; an alert yardd closes whose recipient has not replied to the alert post, or another alert not ended; a commitment, repeating or not (a fire of one included), not done or dropped; and on a self-improvement run, which ends by its report. For an alert yardd closes, the refusal names `yard post --reply-to <alert>`; after that reply the declaration is accepted while yardd keeps the alert open until its cause ends. Other alert refusals name `yard resolve` when the role may resolve it and `yard alert hand` only when that command accepts it (D-1343-1). On a post or thread subject, which the store cannot judge, the declaration wins. `yard topic pass <post> --why <line>` (below) is the same declaration, with the post it was made on |
| `waiting`, declared | On a clean exit, the activation's last `yard activation end --waiting-on <name> --why <line>`: `<name>` is a configured role (its own too) or the owner, and no post to it is needed. A later post from that name in a thread of the run, or one the run posted in, starts an activation, though it names nobody (the `topic` row). A run on an owner's answer belongs to the question's thread, even when it posted nothing there |
| `settled` | The post answered or ratified, the owner's post answered by a post that replies to it, the alert resolved (a second review's alert is resolved when its head is approved or replaced, t-1158) or answered (below), the ticket unparked or closed, the commitment done or dropped, the self-improvement run's report written; for a fire of a repeating commitment, the session exited without `timeout` or `failed`, since the commitment itself stays open |
| `waiting` | The subject is a thread the role has posted in, nothing after its last post there is addressed to it or tags it, and another name is subscribed to it; or the activation opened a thread to another role about its subject's ticket and the same holds there; or, about its subject (its ticket, or no ticket), the activation posted to another name or added a commitment, and nothing addressed to the role has arrived since its last such write (D-1071-1), or the subject is a park still parked and the activation recorded a wait on another ticket with `yard activation end --waiting-on <ticket>` (below; D-1174-1), or a kept helper of the activation or of its subject still has its commitment open (An activation delegates; D-1446-1). A post to `all` counts as one to another name only when it carries the subject's ticket and a name other than the role is subscribed to its thread, such as a role it tagged (t-1156) |
| `unsettled` | None of these. With no declaration, the undeclared rows decide as before |
| `timeout` | Stopped at `activation_max_minutes` |
| `failed` | The job failed: a non-zero exit, or an error the harness reported. Its final text is never read for a status: one that exits 0 with a last line `STATUS: BLOCKED` ends by the rows above, `settled` when it unparked its ticket, `unsettled` when it wrote nothing (t-1074) |
| `compacted` | The harness compacted the session and `yard activation restore` did not record it (section 10); the session is reset |
| `interrupted` | `yardd` found it still running when it started (the new run never saw it alive), and its job had ended `lost` (its supervisor went with no exit recorded) because `yardd` stopped or restarted. A job that ends `lost` while `yardd` stays up is a real fault and ends `failed` (D-1114-1) |

An alert `yardd` sent a role is delivered only by that role's reply naming the alert post with `--reply-to`; a ticket post or action does not answer it. A reply marks delivery, not resolution: a condition alert stays open until `yardd` sees its cause end, and a role-resolved alert stays open until the role resolves it explicitly with `yard resolve`. The owner's time limit runs until resolution. Alert sweeps above govern batches and unanswered alerts.

A successful pass on a thread that the role did not start and the owner has never addressed to it also prints `yard topic unsubscribe <root>` as a way to leave it when it is not the role's to follow. It never suggests leaving a thread the owner addressed to the role, including its Direct thread.

For a role-post member of a shared sweep, the same command handles only that member rather than declaring the run settled (The shared sweep, above).

A role woken on a post it has nothing to add to, such as a thread another role owns, ends settled without posting by recording a pass: `yard topic pass <post> --why <one line>`, from its activation's token (D-1142-1). The post is the activation's `post` subject, or for a `topic` subject a post by another writer since the role last posted in that topic (the posts that woke it); a pass on any other post is refused. A pass is refused, with that reason, whichever of those posts it names, when one of them is a post the owner addressed to the role by name (`--to <role>`) or wrote in a Direct thread with the role (section 10): those need a reply. A pass is an alias of `yard activation end --settled --why` that checks those rules: it writes the same declaration (one store path, so `declared`, `declared_why` and `declared_at` hold it, and `pass_post` the post), the last declaration of either command stands, and `yard activation show` and `list` print it as a declared end with the post; it is drawn as no row on the topic, so the owner's threads carry no "nothing to add" lines. A clean exit with a pass ends `settled` as any declared end does, before the rows above are read; an exit that fails still ends `failed`.

A role that keeps a park parked until another ticket lands, such as a fix ticket that must merge and deploy first, records that wait: `yard activation end --waiting-on <ticket> --why <one line>`, from its park activation's token (D-1174-1). The park stays parked, and a clean exit ends the activation `waiting`, so it is not resumed and raises no "failed twice" alert. That ticket's `merge.done`, or its close when it closes unmerged, wakes the role on the same park, as a `ticket:<id>:merged` commitment wakes it; the role's newest recorded wait on the park is the one that fires, so a later activation that recorded no wait (an unrelated post in the thread) leaves it standing and only a newer wait replaces it; a close after a merge wakes nothing more, and a park unparked or closed meanwhile wakes nothing. Any other post in the park's thread still starts an activation as usual: a role's when it concerns the taker (the `topic` row). The wait is refused on a ticket already merged or closed, with an error that says so and tells the role to act on the park now; on the parked ticket itself; on a park already unparked or closed; and from an activation whose subject is no park. Waiting is never inferred from blocker edges. The wait is stored on the activation (`wait_ticket`, `wait_why`; a second replaces the first), and `yard activation list` prints it with its reason. It writes no post. `--waiting-on` takes a ticket (`t-<n>`) for this wait, or a role or the owner for a declared end (above; t-1156); the last of the two commands stands, and a declared end clears the wait.

Runs of alert batches, of timed reminders and of the shared sweep are outside this paragraph: what they leave returns to a later sweep (above). So is a status note's preparation run: a clean exit ends `settled`, whatever it left; it is never resumed or restarted, and no end of it raises the "second in a row" alert, since its note follows its first end (The status note, The preparation run). Any other `unsettled` activation is resumed once into the same session, not started fresh, since its session already holds what it read. The resume prompt is one line naming the subject and what would settle it: "t-1064's park is still open: unpark it, answer it, or post why you can't.", "P-812 is not answered yet: reply to it, or post why you can't.", or for a self-improvement run "Your improve report is not written yet: write it with the command your brief names, or post why you can't." (D-1074-1). A resume that fails (the session cannot be resumed, or was reset) starts fresh, with the earlier final text added to the subject, as any failed resume does, and that fresh start's end counts as the second in a row. A `timeout` or `failed` one's one restart resumes its session under the session-age rule (section 10, Sessions) and the usual rules for a resume, since the session already holds what it read and its helpers' output, with one line: "Your last session stopped (<reason>) before <what settles the subject>; carry on.", where the reason is `timeout after <activation_max_minutes> minutes` or `the job failed`, and what settles it is, for example, `t-1064's park was unparked or answered` or `P-812 was answered` (t-1084, under D-tokens-1). The line is the whole prompt when nothing came since the session's last prompt: no event on the subject while it ran or waited, no unseen ticket action by another session, no write to the store after its cursor (a decision another session recorded included); else the usual boundary prompt follows the line. A self-improvement run and a ticketless event commitment or wake firing are each their own session, so their restart is found by the retry link and resumes the earlier job the same way, with the line and no boundary prompt. Either restart, and that of an `unsettled` run, is the role's next run for section 3's "For your information" posts: when one is unshown, the usual boundary prompt follows the line, read from the earlier run's session, and `shown_seq` moves as at any boundary; a self-improvement run's and a status note's restart carry none (D-1464-1). The `met` commitments not yet listed follow either kind of line (section 2a). An owner's message the earlier run did not take follows either kind of line (section 10, "The owner's words"). Only a first `failed` end resumes: the failure of a restart, a resumed one included, restarts fresh, as any failed resume does (Resume, below), and a restart the rules do not let resume starts fresh with the final text. A `compacted` one lost its state and is started once more, fresh, with the earlier activation's final text added to the subject; an `interrupted` one is queued again when `yardd` starts and resumes its session, as after `waiting` or `settled`, when the usual rules for a resume allow (same model, a job the runner can resume, not past half the window without hooks), else it starts fresh. A `stopped` one is not started again unless a role restart requested it (Rules for starts and stops), and the next event on its subject starts fresh too, with the earlier final text when there is one. A second one in a row on the same subject posts an `alert` to the role `[alerts] activation_failed` names and starts nothing more; when that role is the failing role itself, the alert goes to the failing role's ratifier (section 2b) when it has one other than itself, else to the next role of the list that is not it, and the owner gets it only when there is neither or that role cannot be reached either (D-1156-1); console-api.md (Alerts a role acts on) says when the owner gets it. No alert is posted, and nothing more starts, when the activation's ticket is closed (except for a commitment subject, whose own state decides whether its work is over), its subject is closed or answered (a park unparked or closed, a thread resolved (except that a stand-up's close does not answer a later owner's request to an ordinary run; stand-up turns keep their own rules), a post replied to after the post that started the run, a commitment done or dropped), or its subject is itself an alert: no alert is raised about an alert (D-1075-1). The alert is keyed by role and subject, or by role and ticket for a subject that is no park, post or thread. While one about a role is open, the role's further failures are added to it rather than alerted again, and it ends when an activation of the role ends well or it is closed (console-api.md, A role that keeps failing, t-1369); after that, two new failures in a row alert once more. Every `compacted` stop also posts an alert to the role listing that activation's writes; when it is the second in a row, the one alert carries both the failure and the writes. An `interrupted` activation is skipped in the "second in a row" count: it never alerts, it is no failure, and it does not reset the count either, so one real failure after the restart still alerts when the activation before the interrupted one ended without settling (D-1114-1, 3). The unsettled measure (section 9) does not count it.

The exception is a `timeout` on a post or topic: a reply alone does not end its work, so it gets its one restart even after replying. A `yard activation end --settled` declaration or `yard topic pass` before the stop does end its work; a resolved thread or closed ticket still ends it too. A later post that wakes the role after that declaration starts a fresh run, whether its send was delivered or still pending; with no such post the declaration still suppresses the timeout restart. A later declaration replaces the earlier one, but cannot settle a post that was still pending and never reached the session. A second timeout in a row alerts as above. Other ends and subjects keep the rules above (t-2677, t-2920).

### Rules for starts and stops

- The daily cap. `max_tokens_per_day` counts a calendar day in the zone of `[console] time_zone` (absent: the host's zone), midnight to midnight, so a day the clocks change is 23 or 25 hours; the same day names a cost, a role's usage, a miss and the cap's alert. It sums the tokens each ended activation's job reported, the last figure each running one reported, and the tokens of the jobs they delegated (below). A job that reports no usage counts 0 in the cap, and the activation's end record, the `activations` row that `yard activation show` prints, carries `usage: "unknown"` with `tokens` null, never 0; the end writes no ticket event, since an activation may have no ticket. A job the chief runs with `yard job run` outside any activation counts against the chief's cap too; with no cap set it is uncapped and still counted. The owner token's jobs are uncapped and counted under `owner` (harness.md, t-1211).
- A start the cap blocks stays `queued` and starts when the day turns, in the order queued. One alert per role per day is posted at the first blocked start, with the tokens used and the cap, to the role `[alerts] token_cap` names; console-api.md (Alerts a role acts on) says when the owner gets it. A start from a post the owner wrote is never blocked by the cap. This includes a reply in an ordinary thread, a note closing a question, and a hand-over or follow-up caused by an owner post that arrived while the preceding run was active. A later post by a role does not inherit the exemption from an earlier owner post.
- `yard activation stop` ends an activation with reason `stopped`, and stops its kept helpers too. It starts no restart and posts no alert; the next event on the subject starts an activation as usual. `timeout` means only that `activation_max_minutes` passed.
- Restarting a role from the CLI or console requests the same stop for each running activation, then queues its subject once after its job stops. A reply to the owner in that subject's thread means the activation is not queued again; a reply on another thread does not settle this subject. As for other starts, a live session attached to the subject's thread prevents the restart. A repeated restart while a stop is pending does not queue another copy; a queued activation is not stopped. The request survives a yardd restart, and an unreachable runner is retried as for an activation stop.
- A park starts one activation, kind `park`, from its notice to the taker, or waits for the taker's shared sweep (above). A park opens no thread (console-api.md, A stop's notice).
- A `wake_on` match with no commitment behind it ends `settled` on a clean exit, as a repeating commitment's fire does.

### The status note

A repo's role writes the repo's status note: one post that tells the owner what changed since the last note, what is going right, what is going wrong and why, with what is being changed about it, and what the role is doing next; what needs the owner is named in the opening sentence and under **From you** (t-1181, D-1181-1; t-1771, D-1771-1; t-3309). The note replaces the 8-hour snapshot a role posted by habit; that was no code, so nothing was removed. The chief of staff's note is not this: the chief has activations off.

When it starts:

- On schedule: every `[status] every_hours` (contracts.md; default `4`, `0` turns it off), at the activations tick, for each repo in `[repos]` whose role has activations on, when the repo's last note started at least that long ago and the repo has had pipeline activity since. A repo with no settled note yet is due once it has any activity at all.
- On demand: `yard status --note <repo>` (contracts.md), from a role, the owner or admin. It starts the activation and prints its id (`A-<id>`); when that is the preparation run (below), it says so and that the note follows it. It does not wait for the post or print it: the post shows in the channel, or, after a settled end with nothing to say, nothing does.
- Activity counts only the events that change the pack: a ticket of the repo parked, wrote a `*.failed` event (`ci.tests_failed` included) or was stopped on spend; a merge hold set or lifted on one; a milestone gate ticket made; a question or alert to the owner about one of its tickets, or from its role about none; or the merge of a ticket, `visible` or not. A note is not started while the repo's last one, or a preparation run, is queued or running. A note, scheduled or on demand, resets the clock: its row in `status_notes` (`id`, `repo`, `role`, `by`, `at`) is written when it is queued, and the next one is due `every_hours` after it. What counts as activity is what came after the last note that ended `settled`, told by ids, not times: a note row also holds the newest event, post and ticket id it saw when queued (`through_event`, `through_post`, `through_ticket`; migration `202612210402_status_note_marks`), so activity of the same millisecond is counted once, before the note or after it; a note whose activation failed, was interrupted or is still live consumes nothing, so the next period counts its activity again. A repo with no settled note counts all it has, so a repo yardd could not note for longer than a period is noted once it can.
- With no role for the repo, or the role's activations off, the schedule skips the repo silently, and `yard status --note` refuses, naming which. It also refuses while the repo's last note, or its preparation run, is queued or running, naming that activation.

The preparation run (t-1772, D-1772-1). The note's own run may only read and post, so when a note is due or asked for, `yardd` first starts one ordinary activation of the repo's role, subject `status_prep`, if there is something for it to handle; the note then reports what was done. With nothing to handle the note is queued at once. Whether a note is due is decided before this and does not change.

- What it is given, one line each, worked out when its brief is built:
  - Each parked ticket of the repo that the role takes, unless it is left alone (below).
  - Each item of "Stopped or failed the same way twice or more" (below) whose newest stop or failure came after the last settled note, told by that note's `through_event`; with no settled note, all of them. A repeat that carries a mark of a parked ticket's line is left out.
- A park is left alone, and starts nothing, when:
  - its own `park` activation is queued or running: that one has the ticket, its repeats too;
  - the role made it by its own stop, which starts no run of it (parks.md section 2, A role's own stop);
  - its line in the pack is marked, "stopped by the owner" or with an owner's decision that holds and was recorded after it began;
  - a wait on it is pending: a stop's `--until` trigger, an open question to the owner on the ticket, or an open commitment of the role (`open`, or `fired` and not yet done) about the ticket or triggered by it. The park counts again when the wait ends, or when the ticket parks anew: a question or commitment made before the last release does not hold a later park. A journal line is no wait, and neither is a run's declared `--waiting-on`.
  - For the last three, a repeated stop is left out with its park; a repeated failure is still listed, since its cause can be found while the park waits.
- Its brief is the role's ordinary one with that list as its subject, and its rights are the role's ordinary ones. The ask: act on each park or leave it, find and fix the cause of each repeat, and leave one journal line on each ticket (section 10, the journal's Write rule). It posts nothing to the owner except a question only they can answer. It counts against `max_tokens_per_day` like any other run.
- When it ends, for any reason, being stopped while queued included, `yardd` queues the note in the same transaction, so a failed run delays a note and never loses it. The `status_notes` row, its marks and so the schedule's clock are written then, and the pack is built after that. A run that ended with no note queued gets it at the next activations tick; until then it still blocks a second note.
- Table `status_preps` (migration `202612251121_status_prep`): `id`, `repo`, `role`, `by` (who the note is for), `at`, and `note`, the `status_notes` row its end queued, NULL until then.

The facts pack. `yardd` assembles it from the store when the brief is built, so the activation needs no tool call to find its facts. Each section is a `###` heading, then one line per item, or "None.". A failed round or a repeat has its reasons on lines under its item. Every item is listed unless the byte limit below leaves it out:

| Section | What it lists |
|---|---|
| Header | The repo, the time, and when the last note started (or that this is the first) |
| Owed to the owner (cards and parks) | Parks the owner takes, with their park line, and each question or alert waiting on the owner (console-api.md, Needs you), with its body in one line: a question's title, context, options and recommendation, up to 800 bytes about one of the repo's tickets or from its role about none |
| Merge holds | Each held ticket, who held it, since when and why |
| Parked (taken by a role) | Each other parked ticket with its park line: reason, taker, since when, cause; marked "stopped by the owner" when it is a `stopped` park whose stop the owner or admin made, not a role or `yardd`; and, when an owner's decision on its ticket that still holds was recorded after the park began, with that decision's first line, or, for a record for another recorder only, its id and recorder and none of its words (D-1452-1). An answer that is pending, used, expired, ended, replaced or retracted does not mark it (identities.md section 4a) |
| Open milestone gates | Each open gate ticket an import made, with the count of open tickets behind it |
| Stopped or failed the same way twice or more (7 days) | An open ticket that parked with one reason, wrote one `*.failed` or `ci.tests_failed` event, or stopped on spend, two or more times in 7 days, with the count and the reason of each of its newest 3 stops or failures, or "no reason recorded"; a repeated park or spend stop carries the marks of a parked ticket's line, read at its newest park of that reason. A `wip.failed` whose error is GitHub's refusal of a workflow change (`refused_for_workflows`) is left out of the count and the reasons, since the ticket goes on with it (parks.md section 3); any other `wip.failed` gives git's cause, the text after its first ` failed: `, not the push command |
| Cost | "As expected: leave cost out of the note.", with no figures, unless cost is news (below). Then, for the last 24 hours and as a daily average of the 7 days before: spend, tickets merged, spend per merged ticket and fix rounds per merged ticket, then spend by kind of job and by model for both periods, the largest increase first; a period with no merges says nothing merged |
| Progress | Tickets merged in the last 24 hours, and their daily average over the 7 days before, counted as Cost counts them (the same two periods). Always given, even as 0 and 0.0: the before and after figure of What's going right (t-3309) |
| Merged since the last note | Each ticket of the repo merged since the last settled note (or the last 7 days, for the first), with its summary, or its title when it has none; the `visible` ones are marked and come first. Yard keeps no deploy record, so merged-not-deployed is read as merged since the owner last saw a note |
| Running now | Each running ticket with its title, step derived from its repo's configured pipeline, time in that step and count of failed rounds, and each round's step and reason: the failed tests or checks (for a local check that names no test, the compiler errors, format diffs, lints and scans its log names), or the first line of each of that round's findings, or "no reason recorded" |
| What the role did since the last note | The role's unparks, answers, settled findings, merge holds set and lifted, closes and tickets filed, with their ruling or summary, then its journal lines about the repo's tickets |
| Milestones | One line per milestone with an open ticket, in rank order: open and done; then the open tickets with no milestone |

A failed round is one `check.failed`, `ci.tests_failed`, `wait_ci.failed` or `merge_check.failed` event, or one `review.done` or `verify.done` with outcome `findings`; `wip.failed`, a job yard retried and a stop are not rounds. The count runs from the ticket's start, or from its own last `merge.done` when it was reopened after one. Merging main into its branch resets nothing.

The limit is 24,000 bytes. When the pack would pass it, merged tickets without `visible` are left out first, then, each only as far as needed: the role's journal lines, then its other actions, oldest first; the reasons of failed rounds, oldest first, the ticket's line and count staying; the reasons of repeats, oldest first; `visible` merges, oldest first; then lines of the other sections, longest section first. Each section says how many it left out. What the owner is owed is never cut: when that section and the headings alone pass the limit, the pack goes over it.

When cost is news (t-1589, D-1589-1). `yardd` decides, not the role, and the note writes about cost only then, giving the reason from the pack or saying the cause is not known:

- Both against the daily average of the 7 days before: the last 24 hours' spend is at least 25% higher, and its spend per merged ticket is at least 25% higher. Spend alone would report a busy day; spend per merged ticket alone would report a quiet one. Spend counts the repo's jobs, including helpers attributed to it by `slot_repo`; a merge is a ticket's `merge.done` event, each ticket once; a fix round is a `fix.done` event of a ticket merged in the period.
- With no merges in the last 24 hours, spend at least 25% higher is enough. With no merges in the 7 days before, or a first job less than 7 days old, there is nothing to compare with and it is not news.
- A note runs every few hours over the same 24, so when the last settled note was started under 24 hours ago and the same rule, worked out as of its start, was already true, it is not news again.
- Every note is judged as of its start, even when its pack is built later. A job's cost is recorded when it ends, so a job still running at a note's start counts as $0 for that note, also when a later note works the rule out again. A rise that shows only once such a job ends is therefore news to the next note.

The brief is `briefs/status.md` (the rules and the template), the authority file, the charter and the pack, in that order (section 6 budgets do not apply; the pack keeps its own limit, above). It carries no lessons, commitments, headlines or factory lines, and of the journal only the lines above, to keep a note under $0.50 (UNVERIFIED: not yet measured on the live store).

The template (t-3309, the chief's update of 2026-12-30, adopted for every status update). One post, its four headings always present in this order, each saying "None." when it has nothing; only **From you** is left out when nothing is owed. Each heading is a bold line, not a `##` title:

1. The opening sentence, bold: when there is an item under From you, state the most urgent one, what it is and the action ("Choose whether 1.0 supports Grok Build in place of Cursor"). Otherwise state what changed most ("17 tickets merged; long threads now open at once"). Never open by saying that something, or nothing, needs the owner.
2. **What changed**: the merged tickets grouped in plain words, `visible` ones first, and one line of milestone counts.
3. **What's going right**: what works or got better, with the figure before and after: the Progress section's tickets merged, last 24 hours against the daily average, or the cost figures when cost is news.
4. **What's going wrong**: at most 3 items, each with its problem, its cause (or "cause not known"), what it cost, and who is fixing it and whether that fix is live.
5. **What I'm doing next**: the role's actions, each with when its result will show, or "timing not known" when the pack gives no date for it (the pack gives a running ticket's step and elapsed time, not a date, so no date is guessed); running tickets only where they matter.
6. **From you**: the owner's items, at most 3, each saying what, why it matters, what happens if the owner waits, and the one action. The status note has it; the stand-up summary does not, since it asks nothing.

The facts pack gives the inputs: the merges and milestones for What changed; the Progress section for a before and after figure, always, and the cost section too when cost is news; the failed rounds and repeats for What's going wrong; the running tickets for What I'm doing next; and Owed to the owner for From you. Where neither figure shows the change, What's going right says what works without one.

The stand-up's summary (`briefs/standup.md`, step 4) uses the same shape, minus **From you**, at most 1,500 bytes, with no ids (section 4, "The stand-up").

A park the role holds is not listed as news: the note says what the role did about it. A park the owner chose is left out: always when the pack marks it "stopped by the owner", and when it carries an owner's decision that says to leave the ticket parked. Neither rule hides anything under Owed to the owner.

A note is posted when anything merged, needs the owner or is worth knowing. Otherwise the role posts nothing and exits: a note with only running tickets and counts is never posted. The post is a topic root in the repo's status channel (work slug `<repo-name>-status`, `yard-status` for this repo; `yardd` opens the channel in the role's name when the note is queued and the channel is missing), addressed to `owner`, kind `post`, with no card and no ticket. "Needs you" items are text in the post; cards stay for keep-list asks.

For the channel slug, the repo basename is lowercased, runs of non-alphanumeric characters become hyphens, and leading and trailing hyphens are dropped. A name beginning with a digit gains `repo-`; an empty name becomes `repo-status`. The channel name and scope are limited to 140 bytes.

How it ends. A clean exit ends `settled`, posted or not, since a note with nothing to say is a settled end; any other exit ends `failed`, and the usual restart and "second in a row" alert follow. A status activation's token may only read and post that one root (`yard post --to owner --kind post --work <repo-name>-status`); every other write is refused, naming this section.

### An activation delegates

An activation starts with no file read, and a ruling can need the PR's diff, two copies of a document and a test run at the base. It hands that work to jobs of its own: helper jobs, started with `yard job run` and read with `yard job wait` (harness.md (A role's helper jobs)), or subagents of its own harness.

- A job an activation starts does not delegate further. Its brief says so, as a sub-orchestrator's lane brief does today. How deep delegation may go is the roles' to decide as a team: it is a line of `briefs/guides.md`, changed by a pull request, and `yardd` enforces no depth. Whatever the depth, every job in the tree carries the activation's id, counts against the role's day and is stopped when the activation ends, unless it was started with `--keep`.
- It reads and computes, and the activation makes every write to the store itself. The job runs with the activation's `YARD_ACTIVATION` and with `YARD_DELEGATED=1`, and without `YARD_TOKEN`, except a helper started with `yard job run --slot`, whose token runs `yard slot run` for its own job and reads, and nothing more (harness.md (A role's helper jobs), With a build slot), and a helper of a role on another machine, whose token has the same rights over its relay (role-machines.md section 2). With `YARD_DELEGATED` set, the `yard` CLI refuses every write before it looks for a token, so it does not fall back to the role user's token file (identities.md section 2); reads still work.
- This stops a mistaken write, not a hostile job. A delegated job runs as the role's user and could unset the variable; it is trusted as far as the activation that wrote its brief, and a write it made would be recorded under the role's name.
- A delegated job runs plain commands (a build, a test run, `gh`, a read). It never runs a command that starts jobs of its own or drives a ticket's fix round: that is the lane's work.
- A delegated job runs on the control host, unless it is started with `yard job run --slot`: then it runs on a host that builds its repo, in a fresh checkout of the base branch, and its builds go through that host's build slots (harness.md (A role's helper jobs), With a build slot; the daily app QA walk is one). A ticket's test that needs another host, such as a suite that only builds on a Mac, is not delegated: the activation asks for it in its `unpark` note or `answer`, and the ticket's own job runs it on a host that can.
- When the activation ends, `yardd` stops any of its jobs still running. Their time is inside `activation_max_minutes`. A kept helper is the one exception.
- A kept helper (`yard job run --keep`; t-1446, D-1446-1) is for a job expected to run longer than about 10 minutes when the activation has nothing else to do: it ends, which frees its `max_parallel` place, and the job's end starts the role again.
  - The call that creates the job records a `job:<id>:ended` commitment holding the activation's subject. With only that left, the activation ends `waiting`.
  - When the job ends, for any reason, the commitment starts an activation on that subject, resumed by the usual rules (Resume). Its ask names the job and `yard job wait <id>`. One activation is started for at most 4 ended jobs, all named in its ask, which has a fixed budget; the commitments of the others stay open and start the next one when it ends. It can settle the park, post or thread it was started for.
  - When the subject can take no activation by then (the park is unparked, the ticket or thread closed, or the subject was a sweep that ended with its activation), an ordinary `due` activation starts instead, and its post names the job and the old subject.
  - Nothing starts while the activation that started the job runs, or while another of the role runs on that subject: the end waits for that activation to end.
  - Once an activation of the role has read the ended job with `yard job wait`, or run `yard job kill` on it, the commitment is `done` and starts nothing, also when the job had ended by itself before the kill. An activation its end had already queued, on the subject or a `due` one, is withdrawn, unless another event on the subject or another unread helper needs it, or it is a restart. A wait is a read only once its answer has been written to its client: when the job's text cannot be read, or the client left first, the commitment stays as it was, so the result is not lost. While one waits or kills, it holds the commitment for some seconds at a time (`held_until`), so a tick cannot start a second activation between the job's end and the read. A kill by admin is an end like any other.
  - Its limit is `[jobs] job_timeout_secs`, longer by its waits for build slots as any job's is (worker.md section 2), whether or not its activation has ended. `yard activation stop` stops it too and drops the commitment; no other end does.
  - A role has at most `max_parallel` kept helpers running. One more is refused, naming them.
  - Rejected: a higher `activation_max_minutes` for one role, which loosens the limit on all its activations and still holds the place.
- Their tokens count against the role's `max_tokens_per_day`. An activation's `delegated_jobs` (a count) and `delegated_tokens` are sums over its helper rows: jobs of kind `helper` whose `parent` is the activation. A helper with no reported usage adds 0 to the day cap and leaves `delegated_tokens` marked unknown: the known rows add up, and the total says how many were not, never a silent 0. With no helpers both are 0. A harness subagent's tokens are already in the activation's own usage.

A helper is a yard job with the activation as its parent, listed and summed by that parent (harness.md (A role's helper jobs)). `yard job run` refuses a model whose harness has `carries_env = false`, since `YARD_DELEGATED` would not reach it.

### Resume

Every activation after a session's first resumes it when the session's last activation ended `waiting` or `settled`, however long ago that was; the one retry of an `unsettled` end resumes it too, with the one-line prompt of section 3 (How an activation ends), and so does the one restart of a `timeout` or `failed` end, with its own line; it starts fresh after any other end; a resume that fails starts fresh too, as the one restart a failed end queues, and that fresh start keeps its own restart before the owner is alerted, since the resume was not a try of the work; section 10 gives the sessions, the prompt a resumed session gets and the cases that start fresh. A new activation row is written each time, with `resumes` set.

A new park on a ticket therefore resumes the session that handled the last one, when that one ended `waiting` or `settled`, whenever it comes. A ticket that parks three times in a quarter of an hour on three refusals is one session's work, not three cold starts. While an activation on the ticket is still running, the new park waits its turn (section 5) and is resumed into the session when that one ends.

Passing a question on. A role that cannot settle a park's question, because it is about cause, scope, design or acceptance, opens a topic to the role that can, with the ticket set and the question quoted, and ends. The ticket stays parked. Its activation ends `waiting`; the other role's reply is on the same ticket, so it resumes the same session, which then answers the park with the ruling, naming the decision it relays. It does not hold its thirty minutes open for the reply.

Reason: the role keeps its train of thought across a wait, whether the reply takes ten minutes or five hours.

An activation whose start failed before it had a job, such as one whose role's runner could not be reached (section 7), says nothing about the session: the next start on the subject looks past it to the run before and resumes that one by the same rules (t-2000).

### Only writes outlive an activation

What an activation learns survives only as: posts, decisions, commitments, lessons, and ticket actions (`unpark`, `answer`, `settle`, `ticket new`, `ticket close`). It has no file of its own. It also leaves journal lines, which wake nobody (section 10). Its final text is kept as the job's `log`. The self-improvement run reads the first 600 bytes of a retried one, an immediate restart includes it, and a returning subject's brief includes the newest one's first 1,500 bytes.

Table `activations`:

| Column | Meaning |
|---|---|
| `id` | Row id; shown as `A-<id>` |
| `role` | The role |
| `subject_kind`, `subject_id`, `ticket` | Section 3 |
| `resumes` | The session's earlier activation that this one follows, or NULL. Set whether the harness session was resumed or, with a job that cannot be resumed, a fresh one was started; `resumed` (0 or 1) says which |
| `state` | `queued`, `running`, `ended` |
| `end_reason` | As above |
| `key`, `handle` | The job runner's key (`t-0-activation-<queued_at ms>-<id>`: a worker takes a launch only under a `t-<ticket>-<kind>-<ms>-<id>` key, and an activation belongs to no ticket) and handle |
| `model`, `family` | As recorded on jobs |
| `brief_bytes`, `stable_bytes`, `stable_hash` | Brief size, size of the stable part, SHA-256 of the stable part |
| `lessons_applied`, `lessons_left_out` | Ids of the lessons rendered into its brief, and of the matched lessons cut by the budget (section 2c) |
| `seen_at` | Ms: the latest point the activation has read decisions to (section 5) |
| `queued_at`, `started_at`, `ended_at` | Ms |
| `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms` | Section 6; NULL when the job record lacks them |
| `log` | Path of the final text, or the startup error when no job launched. Startup errors are kept under `[jobs] state` in `activation-start-errors/A-<id>.log`; a recovered job's result takes precedence |
| `declared`, `declared_on`, `declared_why`, `declared_at`, `pass_post` | The last `yard activation end` or `yard topic pass`: `settled` or `waiting`, the name it waits on, its `--why` line (one line, 300 bytes at most), ms, and for a pass the post it named; NULL when it declared nothing (migrations `202612201001_activation_declared`, and `202612201002_pass_is_a_declaration`, which folded t-1142's `pass_why` into `declared_why`) |
| `wait_ticket`, `wait_why` | The ticket `yard activation end --waiting-on` named and its `--why`, or NULL (section 3, How an activation ends; D-1174-1) |

Activations are not rows in `jobs`: `jobs.run_id` needs a run, and a run needs a ticket.

Commands:

| Command | Effect |
|---|---|
| `yard activation list [--role <r>] [--days <n>]` | Rows, newest first |
| `yard activation show <id>` | One row, its declared end and `--why` line when it has one, and its log path |
| `yard activation end --settled --why <line>`, `--waiting-on <name> --why <line>` | From an activation's token: declares how it ends (section 3). The last declaration stands; refused as section 3's table says |
| `yard activation brief --role <r> --subject <kind>:<id>` | Prints the brief it would send, starting nothing and recording nothing |
| `yard activation start --role <r> --subject <kind>:<id>` | Starts one by hand (the owner, admin or any role) |
| `yard activation stop <id>` | Cancels its job and its helpers, kept ones too; end reason `stopped`, which starts no restart and no alert (section 3) |
| `yard activation resume [--host <host>]` | Clears the startup-failure hold of every machine, or of one (section 7; the owner or admin) |
| `yard role host <role> <host> [--subject <kind>:<id>]`, `yard role move <role> --subject <kind>:<id> --host <host>` | Choose or change where a role runs (the owner or admin; [role machines](role-machines.md)) |
| `yard activation end --waiting-on <ticket> --why <line>` | From a park activation: the park stays parked until that ticket merges or closes; a clean exit ends `waiting`, and the merge or close wakes the role on the park (section 3) |
| `yard activation cost [--role <r>] [--days <n>]` | The per-day table of section 6 |
| `yard activation cost --role <r> --threads [--days <n>] [--day <d>]` | Section 6's view by owner thread |
| `yard read --decisions --ticket <id>` | Every live decision on the ticket, with every owner answer on it (a console answer, or one recorded in session, shown as "owner, in session, recorded by <role>" at the time the owner said it) marked `holds` or `replaced`, newest first, then every live decision on the tickets joined to it by a blocker edge, newest first, one line each: the list a brief's "decisions left out" line names, so the count that line gives can be read back whole |
| `yard read --decisions --repo <owner/name>` | Every live `repo` decision of the repo, newest first, one line each: the list a brief's "repo decisions left out" line names |
| `yard read --decisions --owner [--all]` | The owner's rulings as one list (t-1205): every owner answer recorded in session (`owner_session`) and every console answer that holds, newest said first, one line each: its id (`D-...` or `P-<post>`), when the owner said it, its subject (`ticket <id>`, `topic <post>` or `-`), where it came from (on the console, or in session and the role that recorded it) and the owner's words whole, never cut. Pending, used, expired, ended, replaced and retracted ones drop out; `--all` adds them, each marked with its state, a replaced one with the later answer that holds over it and an ended one with the role that ended it and why. `--json` gives the same as records. To any role but its recorder, a record for its recorder only is one line without its words, in this and every form of the read (identities.md section 4a, "For the recorder only"). Takes no `--for`, `--ticket`, `--repo`, `--topic` or `--by` |

## 4. The self-improvement run

Every `improve_every_hours`, `yardd` starts one `improve` activation per moved role, all at the same tick, and then a stand-up of the roles (below).

Timing is by the clock, with nothing stored. A role's run is due at each hour since the epoch that its `improve_every_hours` divides; `0` turns it off. At start `yardd` runs a missed one: a role whose last `improve` activation started before its latest due time gets one, once: a run queued before a due time that started after it is not missed. The run ends `failed` on any exit but a clean one, even after it posted its report. A role with no activation yet gets none. The run ends `settled` only when it posted its report; a clean exit with none is `unsettled`, and is resumed once in its own session with the line of section 3 (D-1074-1). Its job is to make the role's next day cost less and go wrong less. It also keeps the cross-subject awareness a long session had: it is the one activation that sees all of the role's subjects at once.

A role handles 40 to 80 subjects a day (Evidence). The run cannot re-read them, and it does not try. `yardd` aggregates first, and the run reads what went wrong, what the owner said, and what it cost.

### Inputs

For the period since the last run: from the start of the role's last `improve` activation that ended with a report, to now, at most 7 days. A failed or timed-out run does not count. With no such run the period starts at the role's first activation, at most 7 days back, and the last-report input is "No earlier report."

Each input has a byte budget. Items are rendered whole in the stated order until the budget is reached; the rest are replaced by the line "<n> left out; `yard improve inputs --role <r> --input <name>`". That read command prints the named input whole for the current period, with no budget. `<n>` counts items as rendered: groups for refusals, pairs for the pair inputs, rows for the rest.

| Input | Order | Budget (bytes) |
|---|---|---|
| `briefs/improve.md`: what the run does and may write | Fixed | 6,000 |
| The charter, so a proposed edit can quote it exactly | Fixed | `charter_max_bytes` |
| The owner's words: every `post` and `answer` from `owner` to the role in the last 7 days, each cut at 1,000 bytes, those in the period marked new. A post names a role when the role is its addressee, is in its tags, or wrote the post it quotes (`posts.quote`, not `reply_to`); `all`, `owner`, `yardd` and a job are not roles, and names in the body are not read. One that names roles is to those roles only, whoever started the thread. One that names none is to the role that started the thread and each role the thread was opened to (the root's addressee and tags) (D-1793-1). In a Direct conversation the thread is the one its `reply_to` chain gives (console-api.md, Direct), its root that thread's first message, not the conversation's; a thread the owner started there is opened to the Direct's role. A thing said twice shows as two entries | Newest first | 16,000 |
| `misses` rows against the role's posts (section 9), with the post's first 300 bytes, and its `spec_gap` misses; then the role's `--not-a-gap` rulings of the period, one line each | Misses newest first, then the rulings | 8,000 |
| Parks routed to the role: ticket, reason, how each ended, and the activation that took it | Newest first | 8,000 |
| Retries: each activation that ended `unsettled`, `timeout`, `failed` or `compacted`, its resume (`unsettled`) or fresh restart (the others) and whether that settled, with the first 600 bytes of each final text | Newest first | 12,000 |
| Refused `yard` commands on the role's subjects, grouped by error text, with a count, one refusal's id to cite and every activation id of the group; a group is kept or left out whole | Largest count first | 8,000 |
| Cost (tokens are input, output, cache read and cache write): activations and tokens by subject kind and end reason; median and 90th percentile tokens per activation by subject kind, against the previous period; the 10 costliest activations with subject, tokens and `brief_bytes` | Fixed | 6,000 |
| Every other activation: one line of subject, ticket, end reason and tokens | Newest first | 8,000 |
| Repeating commitments (section 2a): each with its id, trigger, when added, fires in the period (its `due` posts, not the activations), tokens of the activations that took them, and how many fires ended with no write: none of the activations that took the fire, restarts included, wrote a post, a lesson or its retirement, a commitment or its closing, a ticket or a miss | Most no-write fires first | 2,000 |
| Commitments added, fired, done, dropped, repeating ones included, and every one fired but not done, however long ago | Fired but not done first, then newest first | 6,000 |
| Cross-subject: questions and alerts sent by or to the role; pairs of no-ticket decisions made by activations of the role whose run times overlapped (section 5); pairs of `repo` decisions by the role in the period that name the same `--doc` in the same repo | Overlapping pairs, then same-document pairs, then newest first | 14,000 |
| Reach: the role's live `repo` decisions (section 2b), each with its document ticket's state; then pairs of the role's `ticket` decisions in the period, of both kinds (decision posts, and `decisions` rows written by `answer`, `settle` or an unpark's ruling; a pair may be one of each), on different tickets, whose texts, without a note's standard headline (`A note for the next job on t-<n>`) and its `Read at` line, share a run of 8 or more words after lowercasing and dropping punctuation (section 5, "What the guard does not prevent") | `lapsed` first, then oldest first; then pairs, newest first | 4,000 |
| Live lessons: scope, evidence, created, last applied, and how many activations in the period left each out | Most left out first, then oldest last applied first | 16,000 |
| The role's journal lines of the period, open and closed (section 10), so a line that recurs can become a lesson or a commitment | Newest first | 8,000 |
| The last run's report, as one item: kept whole, or left out with the line above | Fixed | 4,000 |

With the default `charter_max_bytes`, the budgets sum to 144,000 bytes with the authority file's 6,000 (section 1), within `improve_brief_max_bytes` 147,456. Config load checks the sum (section 1). As built, with the journal and without the authority file, they sum to 138,000; the error names each budget and the sum.

`yardd` records each `yard` command it refuses from an activation in table `refusals` (`id`, `activation`, `command`, `error`, `at`), so the counts need no log reading.

### Outputs

It may write:

| Write | Command | Rule |
|---|---|---|
| Lesson changes: add, rescope, retire | `yard lesson add`, `yard lesson rescope`, `yard lesson retire` | Each with `--evidence`: the post, event, miss, activation, journal line or refusal that shows the need (section 2c). From this run they are proposed, and take effect at the stand-up's close (below) |
| A ticket against yard or a tool, when the root cause is a defect | `yard ticket new` | `yardd` records the activation on the ticket and labels it `improve`, so the console and `yard ticket list` show it came from this run. A defect is not a lesson (section 2c) |
| Commitments: add, drop, and close out ones fired and not done | `yard commitment add`, `yard commitment drop`, `yard commitment done` | |
| A miss on one of the role's own posts | `yard miss` | Recorded with the role as `by` (section 9) |
| A journal line, and reads of its own journal | `yard journal add`, `yard journal list`, `yard journal show` | The run's own notes for its next brief and the stand-up; the journal's rules (section 10) hold |
| A proposed charter edit | A decision post in a topic (issue #66): to the other roles, or to `owner` when the diff gives more power in `## May decide` | The body holds the reason, the evidence ids and the exact change as a unified diff against the charter file. A different role ratifies it and applies it with `yard role charter apply` (section 1); an edit that gives more power in `## May decide` the owner applies, and a ratified reword of it the chief installs by hand. Any other `## May decide` edit goes to a role that is neither the proposer nor the charter's own |
| A decision that should have had reach `repo`, or a `lapsed` one | A topic opened to `owner` | The body names the decisions and the document. The run may not decide, so a role or the owner posts the `repo` decision |
| One report, at most 4,000 bytes, addressed to the role itself | `yard post --kind post --ask <role>` | Lists every write of the run, with its id and why. It is the next run's input |

A role never edits its own charter: the file is not writable by the role's user (section 1), the run only proposes, and `yard role charter apply` refuses the charter's own role.

It may not answer topics, decide, unpark, settle or close tickets. The one decision post it may make is a proposed charter edit (a diff, its `---` and `+++` lines naming that charter file, that parses and applies to that charter as it stands; any other body is a general decision and refused), which changes nothing until another role ratifies it. Once identities enforcement is on, an `improve` activation's token carries scope `improve`, which permits only the commands above, a topic opened only to `owner` (a `question` or `post`, not a standalone report or alert), a lesson retire only with evidence, and a decision post to the other roles whose body is a charter diff. Before that, the preamble says so and the report lists every write.

### The stand-up

The reviews are separate and the discussion is shared. Each role reviews its own work alone, as above. The roles then read each other's reports in one topic, where a pattern that spans roles can be seen and a wrong lesson can be stopped before any brief carries it. Most items are never discussed.

The root also lists sessions that added nothing in the last 24 hours, their count and recorded cost per role, and the five most costly starters (thread, commitment or posting role). A session added nothing when its last declaration is a pass or it wrote no post, decision, ticket change, journal line or commitment. Costs not recorded are named as missing, not counted as zero. A reminder batch's cost is shared equally among its commitments. An open or fired commitment whose last three recorded runs after fires added nothing is named by id and role for the role to drop or change its trigger.

| Step | What happens |
|---|---|
| 1 | The `improve` runs end. A change the run makes to the role's own lessons is a row in `lesson_changes` (`id`, `standup`, `role`, `op`, `lesson`, `args`, `evidence`, `state`: `proposed`, `applied` or `dropped`). A proposed add is in no brief, and a proposed retire or rescope leaves the lesson as it was. Every other write of the run takes effect at once |
| 2 | When every run has ended, or 60 minutes after they started, `yardd` opens one topic of kind `standup` to the moved roles. Its root holds each role's report whole (4,000 bytes at most, section 4), each proposed change with its id and evidence, the day's figures from `yard activation cost` within 2,000 bytes, the names of the figures a measure may use, and the ledger entries due (below). A role whose run has not ended is named as missing, and its changes wait for the next stand-up |
| 3 | Each role but the chair gets one activation of kind `standup`, all at once. It replies only when it has something: `OBJECTION <id>` to a change, a pattern it also saw, or a proposal for another role's area. Ending with no write is the usual end and is not `unsettled`; `briefs/standup.md` says so in those words |
| 4 | An objection gives the proposing role one activation to answer, and the objector one to withdraw with `WITHDRAWN <id>` or hold. There is no third exchange |
| 5 | The chair's activation runs when the others have ended, or after `standup_wait_minutes` (default 30). The chair is `[roles] standup_chair`. It names what spans roles, sets a measure on ledger entries, records the outcome of those due, replies in the topic with the summary and resolves the topic. A chair with `activations = false` is a session and gets no activation: `yardd` posts to it in the topic instead (below) |
| 6 | When the chair resolves the topic, in one transaction, each proposed change with no standing objection is applied and each objected one is dropped. The proposer may bring a dropped change back, changed, at the next stand-up |

- A role's first turn on the stand-up topic, the chair's included, resumes the conversation of its `improve` run of that stand-up when the run ended `settled` and its harness last ran it within its cache TTL, read from the job's own end and not from when `yardd` recorded it (a run whose end time is unknown is not warm): 1 hour for the claude harness (`claude -p`), 30 minutes for fiber (codex's), muse and a model with no harness set. The run already read the role's inputs, so they are not sent again. The prompt is one message: the topic's posts, `briefs/standup.md`'s rules and the ask line, which that conversation has not seen. A run that ended otherwise, one past the TTL, one on another model or harness, one the harness cannot resume, or a session past half its window without compaction hooks starts fresh with the full brief, as before. The topic's session then holds that conversation as its job, so the role's later turns on the topic (an objection's answer, the chair's close) resume it too (section 10). Each role pays about 37k tokens for `improve` and about 25k for a cold stand-up, and the resume saves most of the second.
- A `lesson_changes` row is always a change to the proposer's own lessons, since only a role changes its lessons. It needs no ratifying, only to pass without objection. A proposal for another role's area is a decision post under section 2b, not a row: the stand-up is where it is read, `RATIFIED <id>` from its ratifier there is the ratification, and the close applies nothing for it.
- An action may be a ticket in the repo whose text lanes read, such as a tool's own documents, where a lesson would not reach them. Any role files it from the stand-up, and it is in the ledger.
- The summary is a reply in the stand-up's topic, so there is one thread and the owner's replies go there (D-1503-1). It is the chair's first reply there that names `owner` (`--to owner`) or replies to one of the owner's posts, from its `standup` activation or its session, at most 1,500 bytes; a longer one is refused, naming the limit. Later replies of the chair to `owner` are ordinary replies with no such limit. It takes the status note's shape (### The status note, The template; t-3309): a bold opening sentence, then **What changed**, **What's going right**, **What's going wrong** and **What I'm doing next**, each always present, saying "None." when empty. It says what changed and why it matters to the owner, what was dropped and why, what each problem cost and who is on it, and what to expect by the next stand-up; it uses no ids and explains any term the owner hasn't used. It asks nothing, so it has no **From you**; a keep-list matter is a question of its own. Summaries posted before this in a thread of their own stay there. What the owner is shown of the thread, and told of, is console-api.md (Stand-ups).
- The owner's post in the topic starts a role, before and after the close, by the rules any thread has (D-1511-1): each role it tags, else the role whose post the owner chose with Reply, else the chair (t-3019, changing D-1511-1: a tag no longer also starts the role replied to); the post's `--fyi` keeps a role it names from starting, and no brief lists the post (section 3, For your information). That run is an ordinary reply, not a stand-up turn: it gets no stand-up brief, does not count as the role's turn or delay the chair's turn or the close, and records no summary, `OBJECTION` or `WITHDRAWN`. It has a session of its own on the topic (section 10), so a stand-up turn starts beside one already going, past `max_parallel` for it; of a turn and an ordinary run both queued, the turn starts first. Its token permits what a reply to the owner in any thread permits. A role's post there starts only the stand-up's own turns. A session chair sees the owner's post in its inbox.
- A `standup` activation's token, once identities enforcement is on, permits a reply in the stand-up's topic and nothing else; the chair's also permits `yard ledger` and `yard resolve`. The summary is one of those replies.
- With fewer than two moved roles there is no stand-up, and a run's lesson changes apply when it ends. With two or more, the chair is one of them or a role with a table and `activations = false`: config load fails when `standup_chair` is neither.
- A chair with `activations = false` chairs from its session (t-1201), as the chief does, whose charter has it lead the stand-up. It is subscribed to the topic when it opens, and no role skips its turn for it: each moved role gets its step 3 activation. At step 5 no activation starts; `yardd` posts to the chair in the topic, which reaches its session through the role inbox like any post. The session does step 5 with its own token through the CLI it already has: `yard ledger measure` and `outcome`, the summary as a reply in the topic, and `yard resolve` as chair. A stand-up the chair has not resolved `standup_wait_minutes` after that post raises one alert to the chair, not the owner, and the stand-up's close closes it. A chair that is no moved role and has no table still never runs: `yardd` closes the stand-up where its turn would start.
- `standup_chair` follows one rule at every config load, `yardd`'s start and `yard role add` alike (t-1066, D-1066-1). Named, it must be a role with a `[roles.<name>]` table, or the load fails naming the key. Unset, the one role with a table chairs, so a fresh one-role install just works; with two or more the load fails naming the key and the roles; with none there is no chair and no error. There is no default name: a role a fresh install lacks is never the chair.

The ledger is how the roles learn whether a change helped. `yardd` adds a row to `ledger` when a stand-up opens, for each proposed change, each charter edit applied since the last one (an apply by `yard role charter apply`, its `charter.changed` record, and not a ratification: a ratified diff nobody applied is not listed, and one applied after a stand-up opened is listed by the next) and each ticket an `improve` run or a stand-up filed: `id`, `standup`, `change` (what, with its id), `by`, `evidence`, `state` (`proposed`, `applied`, `dropped`), `measure`, `value_then`, `check_after` (default 7 days), `outcome` (`helped`, `no_change`, `worse`, `too_few` or NULL), `outcome_at`, `note`. The row exists before the close, so the chair can set its measure in the same stand-up; the close sets `state`, and a dropped row is never due.

- `yard ledger measure <id> --figure <name> [--check-after <n>d]` names the figure the change should move; `yardd` stores its value then. Only the chair runs it. A figure is any that `yard activation cost` or its `--quality` form prints, or one of three per repo: the median review rounds of a merged ticket, the median time from claim to merge, and parks per day by reason.
- An entry past `check_after` is in the next stand-up's root with the figure then and now. The chair records `yard ledger outcome <id> --helped|--no-change|--worse|--too-few --text <s>`. One that did not help is put to the role that made the change, to reverse or keep with a reason. When the figure counted fewer than 5 events in the period the chair records `--too-few`, and the entry comes due again after another `check_after`: a week is enough for what happens daily and not for a rare failure.
- `yard ledger list [--due] [--role <r>]` and the role sheet show it.

## 5. Two activations of one role at once

| Rule | How |
|---|---|
| One activation per session | Activations of one session (section 10) run one at a time, since they share a conversation in the harness |
| One activation per subject | A subject with a `queued` or `running` activation gets no second one; a new post in it waits for the running one to end, then starts a resume. On a stand-up's topic a role's stand-up turns and its ordinary runs, which the owner's posts start, count apart: one of each may run (section 4) |
| One activation per ticket | Activations of one role with the same `ticket` run one at a time, in `queued_at` order |
| At most `max_parallel` per role | Others wait as `queued`. An ordinary run on a stand-up's topic is not counted against a stand-up turn |
| Decisions read before deciding | Below: per ticket, and per repo for `repo` decisions |
| Lessons and commitments | Conditional writes: `--replaces` and `rescope` need a live lesson; `done` and `drop` need state `open` or `fired` |

The decision guard. An activation's `seen_at` is set when its brief is built, and moved to now each time it runs `yard read --decisions [--ticket <id>] [--repo <owner/name>]`. Every form of that read also prints each `repo` decision recorded after `seen_at` in any repo, marked new and naming its repo, so no read moves `seen_at` past a `repo` decision it did not show. The guard counts only decisions the read shows: a team decision no second role has ratified is not shown, so it does not refuse.

| What the activation records | Refused when, after `seen_at` |
|---|---|
| A `ticket` decision: `yard post --kind decision`, `yard answer`, `yard settle` | The same role recorded a decision on the same ticket by another activation |
| A `repo` decision: `yard post --kind decision --reach repo` | Any role recorded a `repo` decision in that repo by another activation. When it names a ticket, the row above also applies |

The error lists those decisions. The activation reads them, which moves `seen_at`, and decides again. Reading is the acknowledgment; there is no flag to skip it.

`ticket` decisions with no ticket are not serialised. The self-improvement run lists every pair made by activations of the role whose run times overlapped, so a conflict is found within one period. Two `repo` decisions on the same document by the role in one period are listed too, since the later one may contradict the earlier after a read.

What the guard does not prevent: a decision posted with reach `ticket` that should have been `repo`. Nothing in the store can tell a rule from a ruling, so an activation on another ticket never sees it. It is found two ways:
- `yard miss <post> --kind context --why <s>` (section 9) on the later post that contradicts it or asks it again, with the earlier decision's id in `why`.
- The self-improvement run's list of the role's `ticket` decisions whose text recurs on other tickets (section 4, input "Reach"). The run opens a topic to `owner` naming them; a `repo` decision then replaces the habit.

## 6. Cost

A covered owner thread with `owner_threads.prompt_cache` set resumes within the harness's own lifetime regardless of transcript size, even after a `5m` run; a reply after the cache expires rewrites its context. After the harness lifetime the usual size limit applies. Other sessions retain the recorded-cache rule (pipeline.md section 4).

A long session that idles past the cache lifetime writes its whole context to the cache on the next wake. A fresh activation re-reads a brief. The brief is built so its first part is the same bytes every time, and so is read from the cache when another activation of the role ran within the cache lifetime.

Each run chooses its cache key from its own wake, even on the normal model: a single post is `post`, a thread `topic` (an answer in it, or a decision replying to one of its posts, included), a park `park.<reason>`, a fired commitment or reminder batch `reminder`, a match without a commitment `wake_on`, and an alert or status its own key. A second review, improve run, stand-up or a status note's preparation run (`status_prep`) uses `prompt_cache`; `status` is the note's own run only (D-1797-2). Restarted and resumed runs follow the same rule; the earlier run's recorded lifetime still judges whether it can resume. Non-Claude harnesses record NULL.

Measured on 25 December UTC, with Claude Code 2.1.354, Sonnet 5.6 and subscription login, one run in each direction and a roughly 13,000-token system prompt: a 5-minute run read 13,662 tokens and wrote 585 after an hour-long run saved the prefix; an hour-long run read 658 and wrote 13,589 after only a 5-minute run saved it. Opus was not measured, nor whether a 5-minute read keeps the hour-long entry alive.

The cache lifetime for a Claude Code activation is 1 hour by default, and a role may choose 5 minutes with `prompt_cache = "5m"` (section 1). Claude Code caches a prefix across separate sessions of one account only up to a cache breakpoint: the end of the system prompt or the last message (measured, t-1164). Other tools' lifetimes are unmeasured; the defaults and override are in harness.md, "What a role needs from its tool". A tool that does not report compaction starts each activation fresh except for held messages and retries, as described there.

Cheaper models by wake. A role may name a cheaper model for wakes that need less, such as a reminder that only checks whether something merged (`wake_models`, section 1; which model a run takes, section 10, "The model of a session"). A session that moves up to the role's `model` starts fresh, so it pays one full brief's cache write.

The cost of the choice. A 5-minute cache write costs 1.25 times the input price and a 1-hour write 2 times, so `"5m"` is cheaper for every write it covers. It costs more only when a session is resumed 5 to 60 minutes after it last ran, or when no run of the role has touched the fixed part for 5 minutes: then the 5-minute write is paid again where the 1-hour entry would have been read. Measured on the coordinator over 48 hours to 12-23: cache writes were about 60% of its cost on Opus 5.6, runs averaged 1.2 minutes, and replaying the period with those misses counted gave an estimated net saving of $7. Checked by hand on Claude Code 2.1.356 with a subscription login: with `FORCE_PROMPT_CACHING_5M=1` set, all cache writes are reported as `ephemeral_5m_input_tokens`, and the harness's own cost figure uses the lower rate.

Keeping the fixed part cached (t-2267). A role with `keep_cache_warm_minutes` has its 5-minute entry read again before it lapses, which costs a cache read in place of the next session's write. At each tick, for each role and model with a session in the window, `yardd` sends one request when nothing has used the entry for four and a half minutes. A use is a session's model request, read from its session log, or an earlier request of this kind; a running session that asks its model nothing, as during a long command, uses nothing. A session whose log holds no request yet counts from its end, or from its start while it runs. The request runs as a session of the role does (model, tools, settings, fixed part as the system prompt), with the one message `Reply with OK.`, one turn, no saved session, no token or activation id, and a `PreToolUse` hook that refuses every tool. The tools stay defined, since removing them would change the cached prefix.

- For a shared-charter group, each enabled member's warming window covers sessions of every member. Uses and earlier warm-ups are counted across the group, and at most one request is sent per group and model in a quiet spell. The request uses the shared system frame; its cost is recorded under the member that sends it. A model must still be named by the sending member. Different warming windows apply independently, so an enabled member can keep the group warm even if another has warming off.
- Only a model the role's `model`, `wake_models` or `owner_threads` entries still name, whose sessions in the window include one that ran with `prompt_cache = "5m"`, is warmed: a 1-hour entry needs no help.
- Nothing is sent while activations are held, or while the model's quota is one an activation may not launch on (models.md, sections 2 and 3).
- It is no activation: it has no row among them, and counts in no activation limit, session count or board. `yard activation cost` prints a `<role> <day> cache warm-ups <n> failed <n> cost $<x>` line of its own.
- A request that fails, or runs past a minute, is recorded as failed and logged. It raises no alert and does not count towards the startup-failure hold.

The cached block. A `[shared_charters.<group>]` table may name `members` (role names) and `charter` (a file relative to the config). The file must exist and be nonempty; each member must exist, belong to at most one group, and have the same effective `prompt_cache` as every other member. Its own charter file is then its role-specific part; the shared charter and role part together fit `charter_max_bytes`. For an ordinary member activation the system prompt contains the activation preamble, authority and shared charter; the first prompt begins with the member's role and owned repo names, its own part and its own always lessons. Status, improve and stand-up runs retain their existing layout. With no group the layout and per-role warming are unchanged. The shared charter must not name a member.

The cached block, without a group. On Claude Code the fixed part (parts 1 to 3 and the authority file) is not in the first prompt: it is the session's appended system prompt, so a breakpoint falls at its end and the next activation of the role, on any subject, reads it from the cache. The first prompt is the rest of the brief. Measured on a lane: with the fixed part in the prompt, every activation wrote about 9,100 tokens of it to the cache again; in the system prompt, a second subject wrote 2,732 tokens in all. A resume keeps the system prompt its session started with. Another harness gets the fixed part first in its prompt, as before. The launch, the material it leaves out, and why the default cache lifetime is 1 hour are in harness.md, "An activation's launch".

The store tables. Part 1 lists the tables and columns roles query most, and that a topic is its first post's id, so an activation writes its `yard query` without first reading the schema: in one measured coordinator activation, 4 of 11 calls went to learning it (t-1164). The list is in the cached block, so it costs a cache read, not a write. A column it names that a migration renames or drops is changed there in the same PR.

Methods. Four short files say how a role does work it does often: `brainstorming.md` (exploring ideas with the owner), `grilling.md` (questioning a plan with the owner), `codebase-design.md` (deciding the shape of code) and `splitting-work.md` (turning a plan into tickets). Brainstorming widens options and sharpens questions without producing work items; the owner decides when it ends. Part 1 names them and when each applies, and a role reads one by path only when it starts that work, so every other session pays for those lines alone. The path, filled at `{{methods}}`, is the briefs directory, and like the path in `{{cards}}` it is not counted in part 1's budget. Their sources are in `briefs/methods/`, each linked into `briefs/`: an install and its update helper take `briefs/*.md` only. With `[skills]` set, part 1 has one more line, `briefs/skills.md`: when to search the owner's skills pack and how to load a skill (skills.md). A pack that has a skill named `grilling` or `codebase-design` replaces that built-in file: its line then names `yard skill show <name>`. `splitting-work.md` is always the built-in one. The skills are never listed in the brief. The pack is looked at when the brief is built, and every role gets the same bytes. Where a method disagrees with the authority file or part 1, those win.

Brief layout and budgets. Each part is cut to its budget when rendered, whatever the store holds. Config load fails when the budgets sum to more than `brief_max_bytes` (section 1).

| Order | Part | Budget (bytes) | About (tokens) | Stable | Order within the part, and the cut |
|---|---|---|---|---|---|
| 1 | `briefs/activation.md` | 3,500, fixed | 875 | Yes | Fixed text with the role names part and the command forms filled in; a test fails when it is larger. With the authority file and a charter, which have 6,470 bytes between them, the fixed part stays within 10,000; config load warns about a pair that would pass it, and `charter apply` refuses a diff that would take it there. For a group member both the shared charter and role part count |
| 1a | The role names part, `briefs/role_names.md`: one sentence, then each configured role that has a display name as `- <id>: <name>`, in config order, the reader's own included | 1,000 (`briefs::ROLE_NAMES_MAX_BYTES`), within part 1's 3,500 | 250 | Yes, until a name changes | Read from the store when the brief is built, for session, improve and status briefs alike (improve and status add it after their own preamble, so their text is unchanged with no names). With no name set on any role, neither the sentence nor the list is left in. Removed roles are not listed; their names stay in the store. Whole lines to the allowance, then "<n> more names left out." Names that cannot be read fail the brief |
| 2 | Charter, or shared charter and role part | 12,000 (`charter_max_bytes`), shared by both pieces | 3,000 | Yes | Without a group, config load fails when the charter and its 14 bytes of heading are larger. For a member, the shared charter and its heading precede the role/repo line and that member's role part; config load and charter apply refuse when their combined rendered bytes exceed this budget. The common piece is cached with the authority; the member piece precedes its own `always` lessons in the first prompt. Status, improve and stand-up retain a single-frame layout containing both pieces |
| 3 | `always` lessons | 8,000 (`lessons_always_max_bytes`) | 2,000 | Yes | Section 2c |
| 4 | Open and fired commitments, met ones not yet listed | 8,000 (`commitments_max_bytes`) | 2,000 | No | Fired first, then met, then those on the subject's ticket or topic, then by id. Fired and on-subject ones whole, other open ones one line (section 3, part 4). Whole entries to the budget, then "<n> commitments left out; `yard commitment list --role <r>`". A reminder batch's brief has only the met ones (section 2a, Reminder sweeps) |
| 5 | Matched lessons | 8,000 (`lessons_matched_max_bytes`) | 2,000 | No | Section 2c |
| 6 | Subject, returning-subject block included | 26,000 (`subject_max_bytes`) | 6,500 | No | The returning-subject block first; then, when the posts or events do not all fit, the first (at most half of what is left) and the newest ones, with the middle replaced by "<n> posts left out; `yard read --topic <id>`". In a Direct thread, the block of recent Direct posts takes at most 8,000 bytes or a third of this budget, whichever is less, cut as section 10 ("Direct threads with the owner") says; the thread's own posts get the rest and what the block does not use |
| 7 | Decisions | 6,000 (`decisions_max_bytes`) | 1,500 | No | The 10 newest same-ticket `ticket` decisions, then the 5 newest on tickets joined to it by a blocker edge, then live `repo` decisions of the subject's repo newest first (section 3, part 7), each `repo` entry with its document and document ticket. A replaced decision is left out, and so is a major decision its ratifier has not ratified (section 2b): it is a proposal, not yet a ruling, and cannot displace one that is. Each entry cut at 400 bytes. Whole entries to the budget, then "<n> decisions left out; `yard read --decisions --ticket <id>`" once for each ticket with any left out, the subject first, with that ticket's count, and, when those lines do not all fit, as many as fit then "<n> decisions left out on <k> more tickets; `yard read --decisions --ticket <subject>`", never cut; then "<n> repo decisions left out; `yard read --decisions --repo <r>`" when its count is not zero. The ticket counts sum to every live decision that qualified for the same-ticket and joined groups and is not shown, and the repo count to every live `repo` decision not shown, whether a cap or the budget cut it |
| 8 | The factory now | 4,000 (`factory_max_bytes`) | 1,000 | No | In the order of section 3, part 8, narrowed to the subject's ticket when it has one. Whole lines to the budget, then "<n> lines left out; `yard status`" |
| 9 | The ask | 1,000, fixed | 250 | No | Fixed template per subject kind |
| 7a | Headlines: what the role's other sessions wrote | 3,000 (`headlines_max_bytes`) | 750 | No | Section 10, Headlines. Shared with section 3's "For your information" list, which comes first and takes up to 2,000 bytes, at most two thirds of a lower `headlines_max_bytes`; the headlines get what is left, all of it when there is no list. The budget and the total are unchanged. The `improve` brief has neither: its inputs (section 4) already list the period's writes |
| 7b | The role's journal | 4,000 (`journal_max_bytes`) and 2,000 (`journal_session_max_bytes`) | 1,500 | No | Section 10, The journal. The `improve` brief has none: the period's lines are one of its inputs |
| | The authority file (section 1), between parts 1 and 2 | 6,000 (`authority_max_bytes`) | 1,500 | Yes | Config load fails when it is larger |
| | Total | 91,500, within `brief_max_bytes` 98,304 | 22,875 | | |

Against the evidence. The measured long sessions re-read 116k to 167k tokens on every turn, of every subject at once. A full brief is at most about 24k tokens. A subject takes a median of 1 wake or 3 turns, so most sessions stay near their brief; one that runs long grows to `compact_window_tokens` and is compacted with its state put back (section 10). The budgets are defaults sized to what a first prompt needs, not limits on what a session may read: every part ends with the command that prints the rest.

Rules for the stable part:
- Parts 1 to 3 hold no time, id of the activation, subject or count that changes between activations. `always` lessons render as `- L-<id>: <text>` under a heading per kind, in the order `command`, `quirk`, `fact`, sorted by id within each.
- It changes only when the preamble, the charter, an `always` lesson or a role's display name changes (part 1a's names are read at build, so a rename changes it once). A change to a matched lesson does not touch it. `stable_hash` records each activation's, so the console shows how often it changed.

Recorded per activation, from the job record: `tokens_in` (input not from the cache), `cache_read`, `cache_write`, `tokens_out`, `wall_ms`, and `prompt_cache`, the lifetime the activation ran with (`5m` or `1h`) on a Claude Code activation and NULL on another harness, so `yard query` can compare two days' settings. A resume, and a stand-up turn's choice to go on from its role's improve run, is judged by what the earlier activation recorded: `5m` is 5 minutes, and `1h` is the harness's own TTL (pipeline.md section 4).

For fresh activations, the first model response's stream usage is recorded once in nullable `call1_input`, `call1_cache_read`, and `call1_cache_write` (D-1297-1). A missing field, a harness without per-response usage, an activation without a response, and rows from before the migration stay NULL. Resumed activations (`resumed` is 1) stay NULL, since their first call is not startup; `resumes` alone can also link a fresh activation. `yard activation cost` prints, by role, the average call-1 cache writes and number counted for fresh activations started in the last 24 hours; `--call1-hours` changes that window. NULLs are excluded from both. This leaves `usage_unknown` unchanged. After the migration deploy, the coordinator measures a new 24-hour sample against the 15k call-1 target; 35.7k was the old per-activation total, not a call-1 figure (D-1297-2).

UNVERIFIED: that `delegate`'s job record carries cache read and write counts. If it does not, recording them needs a `delegate` change first; until then those columns are NULL.

A long session's usage, for the comparison of section 9, is kept in table `session_days` (`role`, `day`, `tokens_in`, `cache_read`, `cache_write`, `tokens_out`, `wall_ms`, `turns`, `cost_usd`, `recorded_by`, `recorded_at`), one row per role and day. `cost_usd` is NULL unless `yard session record` is given `--cost <usd>`, the figure the harness reported for that day's session; a row without one shows no cost and is left out of the cost comparison. It is measured from the session's transcript as in Evidence and recorded by admin or any role with `yard session record --role <r> --day <YYYY-MM-DD> --in <n> --cache-read <n> --cache-write <n> --out <n> --wall-ms <n> --turns <n>`. Recording a day again replaces its row. It needs no activation, so the baseline week can be recorded before activations exist.

`GET /api/roles/{name}/activations?days=<n>` (default 7):

| Field | Meaning |
|---|---|
| `days[].day` | `YYYY-MM-DD` |
| `days[].activations` | Count |
| `days[].tokens_in`, `cache_read`, `cache_write`, `tokens_out` | Sums |
| `days[].wall_ms` | Sum |
| `days[].misses_by_role`, `days[].misses_by_others` | Misses (section 9) marked that day against the role's posts, by the role itself and by anyone else. Only misses that carry a `post_id` count; the question-pass misses are shown on the System tab already and are not counted here |
| `days[].session` | The `session_days` row for that day, same fields plus `turns`, or `null` |
| `rows[]` | Each activation: `id`, `subject`, `ticket`, `end_reason`, `resumed` (bool), `started_at`, the five usage fields, `stable_hash` (first 8 hex) |

The report also splits the same cost by each run's recorded wake reason and model. A cumulative resumed cost adds only its growth since the last earlier recorded cost; a missing cost adds nothing. Helpers count under their activation's reason and their own model, or `helper` outside an activation. Old runs and missing models show `unknown`; no-key runs are `second_review`, `improve`, `standup` or `status_prep`. These pairs sum to the split by kind (D-1797-1).

`yard activation cost --role <r> --threads` reads the same cost by owner thread ("Owner threads", section 10), from stored rows, so weeks from before `owner_threads` count the same way (t-1900). The span is `--days` days ending on `--day`, today by default, in the owner's time zone.

- A run belongs to the thread whose posts woke it or were sent to it: its subject's post or topic, the posts of its sweep, those sent while it ran, and the owner's messages its prompt gave. A run given posts of several threads is shared equally between them. A run in no owner thread is in the row "not tied to a thread", as is a job run outside any activation.
- A thread is counted in the span its first post falls in, with the cost of all its runs up to the read; a line says how many of those runs ended after the span. "Not tied" holds the runs that ended in the span.
- A resumed session's cost counts once, and helpers count under their run, as above. Runs with no cost recorded are counted on their own line.
- It prints the number of threads; cost per thread, mean and median; the threads' cost by model; how many started on a cheaper model; how many moved up, as a count and a share of the threads, by reason (`asked`, `corrected`, `required`, `repeated_error`, `run_failed`); and how many have a pick, by model and effort. `--json` gives the same and a row per thread.
- Each run keeps its own record of the owner's messages its prompt gave, so a session that starts fresh later changes no old run. That record is kept from the migration that added it: of older runs, what a fresh start had already dropped is gone, and such a run is tied by its subject, its sends and what remained. A message held for a further turn counts only when the run ended settled, waiting or unsettled, and not when a cheaper run left it for the normal model. A thread counts from its first post, with no ended run and no cost yet if its run is queued, running or never started. The text view prints a line for each thread with its cost.

Price-weighted usage is a cost column in `yard activation cost`, not a sum of weighted tokens: the `cost_usd` the jobs table records for the activation's own run and the jobs it started, and the same sum on the `session_days` row. No price table is added. The column sums one figure per session, not per run, since a resumed session's earlier runs would otherwise count again (section 10): the `cost_usd` of the session's latest run when a resumed run's figure is cumulative, and the sum of its runs' figures when it is per run. Beside the sum it shows how many of those runs recorded no cost, so a missing figure is not read as zero.

A post is tied to its activation by the column `posts.activation`, stamped from the token's `activation_id`; contracts.md owns it. The count of unprompted notes (section 9) counts stamped notes only. A note from a live session has no activation and is not in the count.

## 7. How an activation runs

- A new job kind `activation`, through the local job runner. `prepare` builds the `Order`: `prompt` is the brief, and it takes the model and effort of the entry picked from the role's `[models]` step. `launch`, `find`, `result` and `cancel` are unchanged.
- **Decided, not built (t-2809):** a role may run on any configured machine with a worker and an approved role-account runner. `[roles.<name>] host` defaults to `[service] host`; an owner/admin may choose a placement per role and thread. Existing placements stay local until explicitly changed. [Role machines](role-machines.md) owns the placement, remote lifecycle, relay identity, accounts, failure, move, preflight, capacity and display rules, and ends with the ordered build tickets. It supersedes the local-only rules below for newly enabled remote placements, not for today's local path. A worker routes role calls to the role's own runner, never to the confined lane account.
- It runs with `TMPDIR` set to a new directory of its own, `a<id>` under `[jobs] check_tmp`, mode 0700, with a name short enough for a Unix socket inside it. Every activation runs as one user, so in a shared `/tmp` one role's file could stand where another's write failed, or be overwritten with no error, and the wrong text was posted (t-1691). The supervisor makes it before the harness starts, and an activation whose directory cannot be made fails rather than run in `/tmp`. It is removed when the activation ends; for one that died or was stopped, the runner removes it as it records the end. While it cannot be removed the activation is not taken as ended, however it ended: it reads as still running, a stop of it fails, and the removal is tried again, after a restart of yardd too. Once an exit has been recorded, time spent retrying removal cannot turn that outcome into a timeout (t-2241). A Fiber session keeps the `TMPDIR` it was started with, on every resume (harness.md section 1). So the job dir's `session-tmpdir` names that path, and an activation that resumes the session makes the path a symlink to its own directory and removes both at its end; a Fiber session with no such record is not resumed, and the activation starts fresh. The briefs say to write a post's text under `$TMPDIR` and to join the write and the post with `&&`.
- It runs under the role's identity. At start, `yardd` issues a token with identity `<role>` and `activation_id` set; it is valid only while that activation is `running`, as a lane token is valid only while its claim lives. The job gets it as `YARD_TOKEN`, with `YARD_ACTIVATION=<id>`. `tokens` gains the column `activation_id`. A role with an account gets a token bound to that account's uid, which only the local socket takes, and only from that uid.
- Role activations never run as the confined lane user. While any role has no account of its own, yardd must run as the owner-side user that can access the harness login and role folders.
- Jobs outlive a `yardd` restart (worker.md section 5), so an activation that rebuilds and restarts `yardd` is found again by key and its end is recorded.
- Which harness runs it is set by `model`, through `[harness.<name>]` (harness.md section 1).
- An activation holds no build slot. It counts against `max_parallel` and `max_tokens_per_day` only. A job it delegates (section 3) holds no lane slot; one that builds or runs tests takes a build slot on the control host like any other job.

### In the role's own account

The table describes the built local route. Decided, not built: remote placements
extend it with the worker relay, immutable host/account route and protected
policy provisioning in [role-machines.md](role-machines.md), sections 2–4.
The local-only `YARD_URL=socket` and uid-bound token stay local-only; a remote
activation gets a route-bound relay grant, not a network-usable uid token.
Plain helpers follow the activation's machine; builds take that machine's
slots. A move starts fresh and copies no harness conversation (section 6 there).

Built by t-2000 (D-1729-1). `account` on `[roles.<name>]` names the account; its runner is set up by INSTALL.md, "A role's own runner".

| Rule | Detail |
|---|---|
| What goes through the runner | Start, stop, wait, result and re-find of the role's sessions and of its plain helpers (`yard job run`, with or without `--keep`). A message is written straight to the session's socket in the runner's send directory (worker.md section 7). A `--slot` helper goes to its lane host as before. A helper of the chief or the owner runs as before while that role has no account. A `--edit` job runs as before, account or none (harness.md, Edit mode) |
| Which runner has a job | Before it asks for the start, `yardd` writes the runner's account and socket to the file `runner` in the job's folder of its own state. Every later call about the job goes where that file says, so a job is found after a restart of either side whatever the config says by then. A job with an order and no such file ran in `yardd`'s own runner and stays there |
| A runner's reply | A reply already sent is read even if the runner closes its connection before the read timeout is set. A connected runner that does not answer remains time-bounded; a connection closed without an answer is still an error (t-3051) |
| A runner that cannot be reached | The start fails, naming the account and the socket. `yardd` never runs the job itself. For a session it asks before it records the start, so no token is issued and nothing is marked as running. The connection is refused, too, when the process behind the socket is not the account's. A stop, result or re-find that cannot reach the runner is an error and is tried again: the job is never taken as ended |
| What the role may read and not change | The charter, the authority file, and the session's settings and system prompt. `yardd` writes those two for each session as `policy/<job key>/settings.json` and `system.md` in the role's folder beside its charter (`.activations/<role>/`), directory 0755 and files 0644, and removes them when the session has ended |
| Session log | Yardd reads the marked runner's events over its socket, while running and after ending, off the dispatcher's tick; it never opens the role's home. The same path recovers old missed runs from existing marks. A durable whole-log receipt stops later reads, even without an `end` event. An unreachable runner is retried without loss or duplication. `session-log:<role>` alerts once for sessions ended over 15 minutes ago within 24 hours whose logs are incomplete (harness.md section 3; parks.md section 1) |
| What is in the role's home | Job folders, temp, saved conversations and clones. Its sessions start in `session`, beside the runner's `state` folder; a plain helper that names no folder starts there too |
| How its `yard` reaches `yardd` | `YARD_URL=socket`, which is the config's socket even where `[client] url` is set, because a bound token is refused over the network. The runner's unit names the config in `YARD_CONFIG`, and `yardd` names its own config in each job it sends there, so that a command built from the job's environment finds the socket |
| Changing `account` or `runner` | A reload that changes either is refused while a session or a plain helper of the role runs, naming each. A kept helper outlives its activation and counts until `yardd` has recorded its end. A `--slot` helper does not count, and neither does a `--edit` job. A start and a reload wait for each other, and a start read before an account change is not made |
| The first session after the switch | The usual resume rules (section 3, Resume). `yardd` gives the runner the saved session's id, since the earlier run's job folder is not in the role's home, and the copied conversation resumes. When that resume fails the subject starts fresh with a full brief, once. A session saved on Fiber is not copied and starts fresh |

### Startup-failure hold (t-1292, D-1292-1)

Three consecutive activations that end `failed` with zero tokens hold the activation host, shared across every role. A known launch that never happened counts as zero; unknown usage alone is not evidence of zero. Any other activation end resets the streak. The end transaction records the streak before it raises a failure alert. A held host launches nothing, including manually queued activations; queued work waits and already running work can end. There is no timed retry.

When the hold begins, one alert goes directly to the owner, never to a role. It names the host, the last nonempty stderr line (or says none was recorded), and `yard activation resume`. `activation_failed` alerts raised while held are dropped. The owner or admin can run `yard activation resume`; a yardd restart or successful config reload also clears the hold and streak. The shared singleton row `activation_host` stores the host, streak and hold across store connections.

## 8. What stays a long session

| Case | Why |
|---|---|
| The owner opens a live chat with a role | The session attaches to a topic (below). The talk stays in the chat; its decisions reach the store as they are made |
| A role with no `[roles.<name>]` table or `activations = false` | Not moved yet |
| The chief of staff (section 1, Areas) | By design, not because it has not moved yet: it holds the machines and the tools from outside yard, so it can repair a broken yard, with commands the person runs where admin rights are needed (setup.md section 6) |
| Lane agents | Already started per park by the conductor; unchanged |
| Work that needs a watcher across hours with no event to wake on | Not covered. Express it as a commitment with a trigger or a time. The run's own stalls, churn and idle lanes are the exception: `yardd`'s watch reads them and raises an alert (section 9, "The coordinator's watch duties") |

Amended: owner 2026-12-19, one role per repo (the chief of staff's row).

### A live session attached to a topic

A topic is one thing whether it takes two replies or a design session of hours. The difference is whether a live session is attached.

| Rule | Detail |
|---|---|
| Attach | `yard topic attach <id> --by <role>` from the live session; `yard topic attach --new --to owner --text ...` opens one first. Stores `topics_attached` (`topic_id`, `role`, `since`, `heartbeat_at`) |
| While attached | `yardd` starts no activation for that topic, including a post `wake_on` match, and `yard activation start` on it is refused. The console shows it as in progress, with the role |
| Posts | The session posts each decision into the topic as it is made (`yard post --reply-to <id>`), and open items as new topics |
| Detach | `yard topic detach <id> --by <role>`, or no heartbeat for `attach_stale_secs` (default 900; `yard topic attach` repeats as the heartbeat). The topic is then an ordinary topic and a later post starts an activation |
| Limit | One attached session per topic; a second attach is refused and names the holder |

## 9. Experiment

The first role moved is the build coordinator: the session that today files yard's tickets, answers parked questions, reads diffs and rebuilds `yardd`. Its role name is `coordinator`, a role of its own in config with its own token, so its record is not mixed with another role's in the comparison.

### The coordinator's watch duties

The long session also watched, every 30 minutes, for what no event reports. With no long session, `yardd` reads those conditions itself, with no model session, and raises each as an alert only while it holds (D-1148-1). The stall and churn alerts go to the role of the ticket's repo unless their `[alerts]` key is set; the idle alert, its key unset, goes to the chief of staff (D-1708-1). The duties below are those of whichever role takes the alert. Alerts wait for the fixed-clock batch described in Alert sweeps (section 3); a quiet half hour starts none and costs nothing. pipeline.md section 8 names each condition and its threshold.

| Duty | The alert | What the role that takes it does |
|---|---|---|
| A dead job | `stall:<ticket>`: a running job with no activity of its own for 45 minutes, or an open PR with no running job, no event for 45 minutes and no head check seen running in them; an open overlap is quiet whatever the stored wait, as are a merge hold or open blocker with the merge next (pipeline.md section 8) | Finds where the job died: the host, the worker, the pass. Restarts or unparks the ticket, or files the yard bug |
| Churn | `churn:<ticket>`: the same park reason twice in a row, except `workflow_edit` or a park held by the alert's sole role (whose park notice names the repeat); a route with two or more roles alerts all of them even if one holds the park; or 3 main merges or repairs with no green head, or the same test failing on three successive heads | Reads why the loop repeats and breaks it: a ruling, a split, a blocker, or a yard bug filed |
| Idle capacity | `idle:<host>`: a host with free lanes while tickets it may take have waited on a lane 10 minutes | Finds why placement passes the host over: its caps, its marks, a lane count gone wrong |

With no chief configured, an unset `idle` goes to the role `[tickets] unknown_filer` names. A key that is set may name only configured roles. Quota pacing is not a watch duty: the spend brake already holds a ticket at a cap.

Steps:
1. Commitments with ticket triggers, lessons, misses and recorded session usage (sections 2a, 2c and 6) are built. The long session uses commitments and lessons for 1 day. Each day's usage is measured from its transcript and recorded with `yard session record` (section 6). Misses are marked with `yard miss`.
2. Post, topic and time triggers, brief assembly, activations, usage per activation, the self-improvement run, repeating commitments and the measures of ruling quality (sections 2a, 3, 4 and 6) are built. The coordinator moves to activations for 3 days. The long session is stopped. When a cost measure misses its pass mark after day 1, the experiment stops there and the long session returns.
3. Resume and the decision guard, the journal, sessions with boundary prompts and headlines, compaction with state put back, the standing topic with the owner (since replaced by Direct threads, section 10), and search over the store (sections 3 and 10) are built before the 3 days start. The trial is of sessions that keep their context as section 10 gives it.
4. Compare the 3 days with the baseline, per day.

Why 1 and 3: the roles run all day, every day, and one day of 39 to 59 subjects settles cost. A missed commitment takes 24 hours to count, and the self-improvement run's first changes act on day 2, so the activation side needs days 2 and 3 to show either. The baseline needs only one day because Evidence already holds four measured windows of long sessions.

The baseline. For usage and status, the baseline is the build coordinator's column in Evidence: 23 hours, scaled to a day where a measure is per day. For misses, reply time and price-weighted usage, which the evidence did not measure, the baseline is step 1's day.

`yard miss <post-id> --kind context|commitment --why <s>` adds a row to table `misses` (`id`, `post_id`, `kind`, `by`, `why`, `at`). Anyone who notices a miss marks it: the owner, admin, another role, or the role itself, which looks for its own in the self-improvement run (section 4). `by` records who, and every count of misses is reported in two parts, marked by the role itself and marked by others, so a role's own marking can be checked against what others saw. It works on any post, so both sides of the experiment are marked the same way.

Measures:

| Measure | Baseline | Source in the activation days | Keeps the model when |
|---|---|---|---|
| Cache-read tokens per day | 124M in 23 hours, about 129M a day | `yard activation cost` | Reported; not a pass mark, since a resumed session reads its context from the cache by design (section 10) |
| Price-weighted tokens per day, and quota share | Step 1's day, from `session_days` | The cost column of `yard activation cost` (section 6); quota reading | At most the baseline |
| Model turns per day | 829 in 23 hours | Turns summed over the activation logs | At most half the baseline |
| Context read per turn | ~150k tokens | Input plus cache-read tokens over turns, per activation | Reported; not a pass mark |
| Compactions | 5 in 23 hours | Activation logs | Reported per session; not a pass mark. Each is checked by hand for a ruling made soon after it that the restored state should have prevented |
| Tool calls a service could make with no model | 57% of 715 | The same classifier over the activation logs | Under 15% |
| Unprompted status messages | 171 in 23 hours; ~40% only restated console state | `post` roots stamped with an activation (`posts.activation`, section 6) and with no `reply_to`, per day | Under 10 a day |
| Questions answered wrongly for lack of context | Step 1's day | `misses` with kind `context` | At most the baseline |
| Commitments missed | Step 1's day | `misses` with kind `commitment`, plus commitments `fired` more than 24 hours without `done` or `drop` | At most the baseline |
| Review rounds after a ruling | Step 1's day | For each `answer` or `unpark` by the role on a parked ticket, the review rounds the ticket ran afterwards, up to its next park, its merge or its close, whichever is first, leaving out the first round, which the answer itself starts; the median. A span still running when the count is taken is left out of the median and listed as open, and the count is taken again 7 days later | At most the baseline |
| Rulings replaced | Step 1's day | The role's decision posts of each day that another role or the owner replaced, by a later decision post's `replaces` link, within 7 days. No record ties a finding to a ruling, and a `decisions` row (`D-<ticket>-<n>`) has no replace path, so neither is counted, and the report says so. A decision the role itself replaced is a correction: it is reported beside this count and is not a pass mark; counted at the end of day 3 and again 7 days later | At most the baseline at each count |
| Rulings the owner overrode | Step 1's day | Owner answers that replace a decision the role recorded | At most the baseline |
| Time from a post to the role's reply | Step 1's day | Posts | Median not more than double the baseline |
| Lesson churn | None | Lessons added, rescoped plus retired per day | Day 3 at most day 2 |
| Matched lessons left out | None | Activations with a non-empty `lessons_left_out` | Under 5% of activations |
| Unsettled activations | None | `end_reason` | Under 10% of activations |
| Stable-prefix changes | None | Distinct `stable_hash` per day | Few per day |
| Wakes after the cache lifetime | None | Activations resumed more than the cache lifetime after the session's last one, with their cache-write tokens | Reported |
| Journal use | None | Lines per activation; activations that wrote none | Reported |
| Lookups that found nothing | None | `yard search` and `yard query` runs by the role that returned no rows; beside it, runs of `yard session show`, which is how a session finds a log to read | Reported; read beside `misses` of kind `context` |
| Time from a park to the role's answer | Step 1's day | From the `parked` event to the role's `answer` or `unpark`, the wait behind a running activation of the same session included; the median | At most the baseline |
| Quota share by session kind | None | Price-weighted tokens, cache writes at their own price, summed per kind of session (`ticket`, `topic`, `dm`, `due`) | Reported |
| Journal lines left open | None | Lines never closed whose session's ticket has closed | Reported |
| Objections | None | Per role: objections to its decisions, ratifications that carried conditions, and major decisions replaced after an objection | Reported |
| The stand-up | None | Its tokens per day apart from the `improve` runs'; changes proposed, objected to and applied; ledger outcomes recorded | Reported |

The three ruling measures are the trial's check on the quality of decisions; the rest measure cost and missed context. Their counts are small, so a difference of one or two is read by hand, ruling by ruling, before it fails the model.

Subjects per day (39 to 59) and the share resumed after other work (45%) are not pass marks. They are checked in the activation days to confirm the load was comparable.

## 10. How a session keeps its context

What this section protects is context, not a small prompt. A session may grow until the harness compacts it, and a compaction does no harm when what it drops is put back or can be looked up. Cost is judged as price-weighted tokens per role per day, with the measures of ruling quality beside it (section 9), and not by the size of one turn.

Why size is not the measure. A cached token is read at about a tenth of the price of an uncached one, so a turn on a warm session of 150,000 tokens costs about what 15,000 uncached tokens do. A session that wakes after the cache has expired writes its whole context again at about twice the input price: at most about 300,000 tokens' worth at the window below, against a role's day of about 12 million (section 9).

UNVERIFIED: how a subscription's quota weighs cache reads and writes. Section 9 reads the quota beside the token counts.

### Sessions

A session is a role's memory of one subject: one conversation in the harness that every activation on that subject resumes. Every activation belongs to one session. "Thread" in yard's documents means only what the console shows, a root post and its replies, which the store calls a topic; a session is private to one role, and two roles in one topic each have their own.

| Subject | Its session |
|---|---|
| `alerts`, `due:R-`, `due:S-` | Each sweep batch has a new session, even with ticketed members; never resumed or reused across sweeps |
| Any subject with a ticket | The ticket (except an `alerts` batch) |
| A topic with no ticket | The topic |
| A post with neither | The post |
| A Direct thread with the owner (below) | The topic, as any topic. The `dm` session of a role's old standing topic gets no new activation and stays readable |
| A fired commitment or `wake_on` match with no ticket, and each reminder batch | Each firing or batch is its own session. One session per repeating commitment would carry every pass's subjects; its continuity is the journal and the headlines |
| `improve` | Each run is its own session |
| `status` | Each note is its own session: its pack is fresh each time, and the note before is not read |
| A stand-up topic | The topic, as any topic. Its first turn, when the session has not been reset (`yard session reset` and an unrestored compaction each ask for a fresh start), adopts the role's `improve` run conversation as its job when that run ended `settled` within the cache TTL (section 4), and records the run's fixed-part hash, so a later turn sends the activation's fixed part as changed. The role's ordinary runs there, which the owner's posts start, share a second session, so a turn never waits for one (D-1511-1) |

Table `sessions`: `id`, `role`, `kind` (`ticket`, `topic`, `post`, `dm`, `due`, `improve`, `alerts`; and `lane`, a lane's author session with no role, pipeline.md section 4), `key`, `job` (the harness conversation, or NULL before the first activation), `fixed_hash`, `shown_seq` (the store sequence number the session's last prompt was built at), `shown_event` (the newest ticket event seq the session's last prompt listed, kept as it was by a prompt that lists none; events keep their own sequence, apart from the store's writes), `shown_action` (the newest ticket action seq when the session's last prompt was built; actions too keep their own sequence), `last_ended_at`, `transcript_tokens` and `transcript_estimated` (the session-age rule's size), `compactions`, `reset_at`, `reset_why`. `activations` gains `session_id`. Activations of one session run one at a time (section 5).

- A session's first activation starts a conversation in the harness with the full brief (section 6). A fresh brief on a post includes that post and the later posts in its thread, including the owner's words as their own messages, so a restart does not lose a follow-up.
- Every later activation resumes that conversation when the session-age rule allows it (pipeline.md section 4, "The session-age rule": a different model or harness goes fresh; inside the harness's cache TTL it resumes, whatever its size; past it, only under `[jobs] role_resume_max_tokens` (default 40,000), and over it the activation starts fresh with the earlier activation's final text whole and its ticket's unsettled findings, the brief leaving out the 1,500-byte copy of that text (section 3, "A returning subject")). The limit is a role's own and lower than a lane's `resume_max_tokens`: past the cache's lifetime a resumed session is written again in full, at about twice the input price, and the first paragraph of this section says what that costs. Its prompt is the boundary prompt below.
- A session starts a new conversation from a full brief only when the harness cannot resume the old one, when its model changed (the role's `model` or a `wake_models` entry was edited, or the session moved up, below), or after `yard session reset <id> --by <role|owner> --why <s>`. Work built in parts, each with its own pull request, is not one session: the ticket is split into one ticket per part, and the original stays open as their tracker, blocked by each of them. Each part then has a session of its own, and the blocker edges put the decisions of the parts that block it first in its headlines. Every slice's first brief also carries every decision recorded on its split parent, marked with the parent's ticket id, just as its own decisions are carried. A decision recorded on the parent after the split reaches every open slice at its next boundary, including a running model job's delivery boundary; the parent need not be a blocker. The full brief carries the returning-subject block (section 3) and, as every brief does, the session's posts in part 6; for a `dm` session part 6 is the newest posts to its budget, since the oldest are the least likely to matter. A failed resume should not show in the reply.

### The model of a session

The owner's own threads have their own setting ("Owner threads", below). Elsewhere, a role with no `wake_models` runs every activation on `model`. With one, the first run of a session fixes its model by the wake that started it, and the session keeps it. A wake that needs `model` moves the session there for good, never back; that run starts fresh, as above for a changed model. The session stores the key its model came from (`sessions.wake_key`, `normal` once on `model`). Editing an entry changes the model of the sessions on its key; a session whose key is gone from the settings runs on `model`.

| Wake | Key |
|---|---|
| A fired commitment, timed or on an event, not marked `--normal-model`; a reminder batch with none marked | `reminder` |
| A `wake_on` match with no commitment | `wake_on` |
| An alert batch | `alert` |
| A part of the shared sweep | each member's own, `reminder`, `alert` or `park.<reason>`: see below |
| A status note | `status` |
| A status note's preparation run, unless it includes a refused command | `status_prep` |
| A park | `park.<reason>` |
| A thread wake not caused by the owner | `topic`, or `post` when `topic` is absent |
| Any other `post` wake | `post` |

Always on `model`: a preparation run that includes a refused command, a wake the owner's words bring (below), a decision to ratify, a second-review alert or its late reminder, `improve`, a stand-up, a marked reminder, and a reminder batch (not a part of the shared sweep) holding one.

A part of the shared sweep runs on a `wake_models` entry only when every member's key names the same model, and on `model` otherwise, a missing key included (P-14338). A role's thread post uses `topic`, or `post` when `topic` is absent, just as it does with the sweep off. A marked reminder does not count: it leaves a cheaper part for a further one on `model` (section 3, The shared sweep), so one that needs judgement does not raise the cost of the rest.

Three rules say when a session moves up and which owner posts count (D-1795-1):

1. A reason with no entry needs `model`, so it moves a cheaper session up for good: leaving a key out is how a role says "normal". A key set to the role's `model` does the same. A key set to another cheaper model does not move the session, which keeps the model its first wake gave it.
2. A run takes `model` when the owner's post, answer or decision caused it, even if an earlier session was given that post, or when its prompt gives an owner's post that no session of the role was given before, as a message or in yard's text, including a decision line on a linked ticket. One given again because the earlier run did not take it, a `held` one included, counts as new. An older owner post marked "already given to an earlier session of yours" does not count by itself. This is judged when the run starts and its prompt is built, not when the wake is queued.
3. A commitment or `wake_on` match fired by the owner's own answer or decision takes `model`, and one such member puts its whole batch there. The same trigger fired by a role's answer or decision keeps its `reminder` or `wake_on` key.

A run already going keeps its model. A cheaper one hands its subject to `model`, by itself or because of what arrives while it runs (Boundaries, below).

#### Owner threads

With `owner_threads` set, a role starts the owner's new threads on a cheaper model (t-1897). An owner thread is a topic whose root the owner posted, in a channel, General or Direct, with its replies. A ticket's recorded comment thread is covered too (t-2995); other ticket-linked threads and stand-up threads are not covered, and neither is a thread a role started that the owner replies in. Since each Direct message is its own thread, Direct needs no rule of its own.

The owner can give an owner thread a model pick and an effort pick through the console (console-api.md, "Model picks"). The rules below are those of a thread on `auto`; "The owner's pick", after them, says what a pick changes.

- A thread new to the role takes the entry `start` names, and its session holds the key `owner.<entry>`. `start = "opus"` is `model`.
- A thread that already had a session of the role before the setting was turned on keeps that session and `model`. A Direct message from before threads had sessions of their own has none, so it is new when the owner next replies.
- The owner's posts do not move a thread up by themselves, whether they wake it or arrive mid-run: rules 2 and 3 above do not apply. A mid-run one is sent as any other post, without the hand-over line, and starts no further run.
- Other wakes of the thread keep its model. `wake_models` does not apply to it.
- The owner's answer or decision, a decision to ratify and a second review still take `model`, idle or mid-run.
- The thread moves up once and never back. The new run starts fresh, as any hand-up's does.
- A run on a cheaper model is told to run `yard activation hand-up --corrected --why <line>` before answering when the owner's new post says an earlier answer was wrong (`briefs/owner-thread-run.md`). `yardd` does not judge the owner's words. Any other hand-up is for what `briefs/activation.md` names.
- The first run on `model` after cheaper ones is given what they posted in the thread and told to say plainly what it corrects (`briefs/thread-moved.md`).
- A session whose entry is gone from the settings, or whose role has the setting turned off, runs on `model`.

Each move is one record, `thread_moved` (contracts.md): the role, the thread's root post, the activation, the reason, the two models and the time. The reason is `asked` for a hand-up, `corrected` for one with `--corrected`, `required` for an answer, decision, ratification or second review that needs `model`, `repeated_error` or `run_failed`. Two signs make one move, and the first stored stands: a `repeated_error` happens when the command first fails the second time, so a hand-up or a need for `model` recorded after that in the same run gives way to it; a `run_failed` happens at the run's end, after all of these. A move made while its run is running is put on the audit record when the run ends, once the reason is settled.

A cheaper run that shows trouble moves the thread without asking (t-2231). The signs are:

- `repeated_error`: the same shell command (`Bash` on Claude Code, `shell` on Fiber, where a non-zero exit is a failure) failed twice in the run with the same error text. Dates, clock times with seconds and durations are left out of the comparison; every other difference, as in an exit code or a line number, makes another error. The job's supervisor reads this from the harness's own events, since the session log cuts and redacts them; the command alone is compared, not the description beside it. The run goes on to its end.
- `run_failed`: the run ended `failed`, `timeout` or `unsettled`, whether or not it had posted.

Either way the run is followed by one run on `model`, as a hand-up's is, in place of any restart or resume, and the new brief holds what the cheaper run posted. These are not the model's trouble and move nothing as a `run_failed`: a usage limit, a harness process cut off, a lost host, a `yardd` restart, a compaction, and a failed launch that used no tokens. Any other error the harness reports fails the run and is a sign. A stopped run moves nothing and starts nothing.

##### The owner's pick

A pick is for one owner thread and governs each role in it that has `owner_threads`; a role without the setting ignores it.

- A model pick of `haiku`, `sonnet` or `opus` decides the model of every run of the thread's session, the owner's answer or decision included. `opus` is `model`, and so is a pick the role has no entry for.
- A picked thread does not move. No sign of trouble moves it, a post that needs `model` is sent as any other, and `yard activation hand-up` is refused with a line saying the owner picked this model. A run on a picked cheaper model is told, in place of the cheaper run's notes, to answer what it can and say in its reply that the rest needs Opus, and to make no major decision and ask no keep-list question (`briefs/picked-model-run.md`).
- Back on `auto`, a thread that has run on `model`, or has moved, stays on it. Any other goes on from the entry `start` names.
- An effort pick of `low`, `medium` or `high` replaces the effort of whichever entry the run takes, and stays through a move up; an entry with no `effort` takes none. `auto` uses the entry's own effort. It is not a model pick: with the model on `auto` the signs above still move the thread. The activation records the effort it ran at in its model.
- A change applies from the next run. A running run goes by what it started on: its trouble moves, its hand-up and whether a message sent into it moves the thread. A message that both moves the thread and changes the pick goes with the changed pick's line. A change of model starts fresh. A change of effort alone keeps the conversation: the session is resumed where the session-age rule would resume it.
- A change with no message starts and stops nothing. The owner's message whose pick differs from the model or effort of the run it is sent into goes with a line telling that run to leave it (`briefs/repick-message.md`), and one run on the pick follows, in place of any restart or resume. That run is told which messages to treat as unanswered (`briefs/repicked.md`). Several messages make one run, and one message changing both picks makes one run. A run that also handed up, or was sent what needs `model` under `auto`, is followed as those are.

### Two kinds of state

| Kind | What | Rule |
|---|---|---|
| Fixed | The stable part of the brief: `briefs/activation.md`, the authority file, the charter and the `always` lessons; a shared-charter member also has its role part (section 6) | At a fresh start the fixed text is framed between `<yard-fixed>` and `</yard-fixed>` lines, and restored after compaction. On Claude Code it is the appended system prompt, except that a shared member's role part and lessons are separately framed in the first prompt. The summary is told to leave out every fixed frame |
| Changing | Everything else: commitments, matched lessons, decisions, the factory's state, what the role's other sessions wrote | A short index is pushed at a boundary. The session pulls the detail with the command each line names |

For a shared-charter member the fixed record also covers the role part and lessons after the common system prompt. Each has its own piece hash, so changing one member's part does not change another member's record; a shared-charter change reaches each member on its next resume. Restore frames and replaces all of these pieces, and the summary excludes both common and member-specific fixed frames.

When the fixed part changed since the session last saw it (`sessions.fixed_hash`), the next boundary prompt carries only the pieces that changed, as one appended block between the fixed-state lines, marked as replacing the earlier ones (t-1078). Nothing earlier in the session is edited or sent again: what a session holds mid-session only grows.

- `sessions.fixed_hash` is the record of the fixed part the session holds: the fixed part's SHA-256, then the first 16 hex of the SHA-256 of each of its parts (`part1=` to `part4=`, or `part5=` for a shared member) and of each `always` lesson as rendered (`L-<id>=`), and of part 3's left-out line (`LO=`).
- A changed preamble, authority file, shared charter, role part or ordinary charter is sent whole. A change to the `always` lessons is sent under "Lessons, always: what changed": the lessons added and those edited (listed as changed), each with its id and text, then those the budget now cuts (still `always`, named as left out by the budget) and those retired or no longer `always`, by id. When part 3's left-out line changed (`LO=` in the record), the new line goes with them, so the count and the list command are never missed. A change to part 3 no lesson accounts for sends part 3 whole.
- Each changed piece is identified in the fixed part's order, in the one prompt; a role part begins with its role and repo line.
- A session whose record is a bare hash, from before pieces were recorded, gets the whole fixed part once, as before, and its pieces are recorded from then on (D-1078-1).

Why: the `always` lessons change after stand-ups, and resending the whole fixed part, about 34 KB, to each resumed session of each role cost about 8,000 tokens a session a day.

### Boundaries

State reaches a live session at a boundary, with one exception: the posts of an activation's own subject are sent to it while it runs (harness.md section 2).

| Boundary | What the session gets |
|---|---|
| The session's first activation | The full brief (section 6) |
| The restart of a `timeout` or `failed` end | One line saying why it stopped and what settles the subject (section 3, How an activation ends), then the `met` commitments not yet listed (section 2a), then the boundary prompt only when an event came on the subject while it ran |
| A later activation | The boundary prompt: the pieces of the fixed part that changed; what is new on its subject (the posts since, the park, the fired commitment); what changed since `shown_seq` (below); the factory now (section 3, part 8); the ask |
| After a compaction | The brief again with a short subject header in place of part 6 (After a compaction, below) |

**A cheaper run hands up** (D-1777-1 point 3, D-1777-2). `yard activation hand-up --why <line>`, run with the activation's token, leaves the run's subject to `model`; `<line>` says what is left open. It is refused on a run on `model`, so on every run of a role with neither `wake_models` nor `owner_threads`, and in a thread whose model the owner picked ("The owner's pick", above). `--corrected` says it is for an earlier answer the owner said was wrong ("Owner threads", above). On a clean exit the activation ends `settled` and one run of the same subject is queued on `model`: the full brief, the earlier final text and the line. It is not an `unsettled` end, a resume or a failure. From a reminder or alert batch, the new run is a new batch of only the members still open, and starts at once. The queued run starts even when its batch, or its one timed reminder, has nothing left open: the line is still owed an answer. When it ends `timeout` or `failed`, its restart resumes it as any run's does. Its batch remains held through that restart; when the run finally ends, unanswered members return to a later sweep as usual. A resumed cheaper run, and one restored after a compaction, is told again that it is on a cheaper model.

**What needs `model` and arrives mid-run.** A post sent to a cheaper run that is the owner's, or is one of the wakes always on `model` (The model of a session, above; in an owner thread, of the owner's posts only an answer or a decision):

1. It is sent as any other post (harness.md section 2).
2. With it goes one line from yard, outside the sender's text (`briefs/hand-over-message.md`): `model` takes this from here; do not answer or act on it and start nothing new; finish or leave the step in hand, and end with `yard activation hand-up`, saying what is done and what is half done.
3. The session moves to `model` as the message arrives, and one run of the subject on `model` is queued when the current run ends, however it ends (handed up, `settled`, `waiting`, `unsettled`, `failed`, `timeout`, stopped) and whether the send came back `sent`, `held` or `ended`. It takes the place of the restart or resume, never beside it. Several messages make one run.
4. The new run starts fresh, with the full brief, the earlier final text, any hand-up line, and each of those messages whole, as unanswered; the owner's posts among them are messages of their own, as always ("The owner's words"), and yard's text only names them. A `held` one gives the old session no further turn.
5. A run already on `model` is sent messages as before.

A decision to ratify and a second-review alert are each a topic of their own, so one that arrives while a cheaper run is on another subject is not sent into it: it starts its own run on `model`.

What changed since `shown_seq`, in a boundary prompt:
- Corrections first: each delivered post whose revision rose since its delivery, whole and marked `edited`, alongside each decision recorded after `shown_seq` that replaces a decision this session recorded, or replies to one of its posts, as "corrects your <id>" with its first 400 bytes. These are never cut for the budget. A resumed session holds its own earlier conclusion word for word, so this is where it most needs the correction.
- Headlines (below) of what the role's other sessions wrote.
- Each decision, by any role, that part 7 of a brief built now would carry and that was recorded after `shown_seq`, whole, within `decisions_max_bytes`, with the part's left-out line.
- Each lesson matching the subject that was added, rescoped or retired after `shown_seq`, within `lessons_matched_max_bytes`.

A thread's skills (skills.md, Skills on posts) are in a session's first brief and in a restore after a compaction.
A boundary prompt, and a post sent to a running session, carry only those the session has not had at that version.

An edit starts no session and wakes nobody. An edited owner post the session was already given is a correction as any other is, in yard's text, and not an owner's message again. For corrections, "delivered" means a post included by `yardd` in that session's full or boundary/resume prompt, at the revision that prompt rendered. Posts pulled only by `yard read`, search or a query are not tracked: a pull returns current text. At the next boundary, repeated edits coalesce into the newest text once; successful delivery records that revision, so it is not repeated until edited again. A fresh conversation discards the earlier conversation's delivery ledger. Edits are checked independently of `shown_seq`, since they do not create new posts or wakes.

What is new on its subject, in a boundary prompt, is append-only: nothing the session was already sent is sent again. For a park, that is the ticket's events after the session's `shown_event`, the posts in the park's topic after its `shown_seq`, and the new park's report when no earlier activation of the session was on that park, whatever the event cursor says; not the ticket's title and done-when list, the earlier park's report or the events before (t-1077). Nothing new leaves the subject out. A session whose last prompt predates `shown_event` gets the whole subject part once. A post or topic with nothing new is given without the earlier activations' final text, which the session holds; a post the session was already on is left out. A fired commitment's subject part holds no events: its text and what matched are new on each firing, so they are sent, without that final text.

The owner's posts among what is new are messages of their own ("The owner's words", below). For a topic's other posts: a post addressed to the role, tagging it, replying to one of its posts, or written in a thread whose only subscribers are the role and the writer is given whole (a reply that names nobody has no addressee, so in a thread of two it is to the role). Every other post since `shown_seq` is one line, as a headline is, with `yard read --topic <id>` for the text. A role brought into a topic for one question is subscribed to it from then on, and the topic's later traffic is mostly not its business; it may unsubscribe (`yard topic unsubscribe`), and it should not pay to read it all on its next wake either.

A boundary prompt opens with how long ago the session last ran and the line "read a file or document again before you rely on what you read earlier". The store's changes are in the prompt; a checkout's are not.

`shown_seq` is the cursor. Every prompt `yardd` builds for a session, whether a brief, a boundary prompt or a restore, reads the store at one sequence number and stores it. The next prompt starts from it, so a write made while an activation was running is in the next prompt and none is skipped.

The decision guard (section 5) covers the race a boundary cannot: `seen_at` is set when a boundary prompt is built, as it is when a brief is, and that prompt has shown every decision the guard would have named.

A reply in a thread shared with another role or person has the same race: two writers answer one post, each without the other's reply. `yard post --seen <id>` refuses a reply, answer or inner question when the thread has moved on since `<id>` (contracts.md, Board; t-364). An activation's post into a topic that gives no `--seen` has it filled by `yardd`: the newer of the topic's newest post written at or before the session's `shown_seq` and the topic's newest post delivered to this session (harness.md section 2: a `message.delivered`, or for an activation with no ticket, a `sent` or `held` send), whose text the session holds, or 0 when it has neither: a topic written after the session's prompt, with no post covered, counts its root and every reply in it as unread, so the check is never off for an activation, and the refusal that follows shows the root. A root post, an activation's final report included, is never refused.

### The owner's words

A post by the owner reaches a role as a user message of its own, apart from yard's text, so that an approval or a refusal is never one line among yard's (t-1415, D-1415-1).

A prompt that starts or resumes an activation is yard's text, then one message per owner post, oldest first. Yard's text ends by saying that yard wrote everything above it and that the owner's words follow, and lists their post ids. A prompt with no owner post to give is yard's text alone, without that line. Each owner's message holds, in order:

1. The first line, in the frame mid-run messages use (harness.md section 2) without "while you work": `[yard] <kind> P-<id> by owner to <addressee>, replying to P-<n>:`. It names whom the post was addressed to (`all` for a reply that names nobody), so a role it was not sent to reads it and need not act on it.
2. For a reply, the post it replies to, quoted: its headline, or for a question the title it asked, in 400 bytes with the id and sender. A longer one is cut and names the post that holds the rest. Never its body: a resumed session holds it, and a new session has the thread in yard's text.
3. The owner's words, whole and unchanged.

Which posts are given: a commitment fire includes the owner post that matched it, for repeating commitments as well as one-shot ones.

| Session | Owner posts given as messages |
|---|---|
| Resumed | Each one in its subject that it was not given before, whoever it was addressed to. One it already holds is not sent again |
| Starting fresh, a first activation or one whose old session is not resumed | The newest, up to 8 KB in total: always the newest one and each that replies to this role's posts, whatever their size. Older ones stay in yard's text, in their place |
| After a compaction | None. `restore` puts the newest posts back in one text (After a compaction, below) |

- An owner post sent as its own message is nowhere else in the prompt. In its place yard's text has its id and "Given below, in the owner's own message."; where a resumed session holds it already, "Given to you earlier in this session." So an owner's decision that corrects the session's own post keeps its line under "Corrections to your decisions", with the post it corrects and none of its words.
- When an earlier session of the role was already given the post, the first line adds ", already given to an earlier session of yours: check whether it was acted on before you act on it". A yes covers the action it was asked for once.
- What a session was given is its delivery ledger's (Boundaries, above), so a post delivered mid-run is not given again at the next boundary. Older owner posts left in yard's text count only when the budget actually includes their entry; a post omitted from both yard's text and the separate messages stays undelivered and is given at the next resume. The ledger holds the revision that was sent, so an edit made after it is a correction at the next boundary.
- An owner's message the session did not take is given again when the session next resumes, whatever the subject, and without the mark: the run ended first, and the job's result says how many it did not take (harness.md section 1). A run that does not say took them all if it ended well or used tokens, else none. An activation with no shared session, whose restart is sent one line, restarts fresh instead when its first run used no tokens and had an owner's message. Otherwise the messages that run did not take follow the line, each a message of its own. An owner's post `held` for a further turn counts as not taken when its run did not end cleanly; it keeps the mark, since the turn may have run.
- A harness that takes one message gets the same parts in one, the owner's last (harness.md section 1).

Only `yardd` builds such a message, and only from a post whose stored sender is `owner`. Text of the same shape in another post, a file or a tool's result is not the owner's; another role's post that copies the frame stays in yard's text under that role's name.

What the owner's words do:

- A plain yes or no binds, typed or by a button, for what the quoted post asked, and for nothing else.
- "Yes, but ..." approves it with the change named, except on a keep-list item, where the role changes the plan and asks again.
- A no holds until the owner changes it.
- Another role saying the owner agreed approves nothing. A record in the store made with `--owner-said` is not such a claim and keeps the weight identities.md gives it.
- A keep-list item is still asked as a question with `keep_list` set. A yes under an ordinary post does not approve one.
- A role acts on a keep-list item only after the owner's plain yes to a question that names the exact action and its target, and does not ask twice after that yes. When the owner raised it unasked, or in loose words, the role asks once and waits for the yes. It asks where the owner is talking: in that thread on the board, where nothing is recorded, or in the session when the owner is there (identities.md section 4a, "One exact question first"). `briefs/activation.md` says so to every activation.
- A typed yes or no to an open question with `keep_list` set and no card is recorded as its answer, with `[console] signed_writes` off (identities.md section 4). Any other question the owner replies to in words stays open: the role reads the reply and acts on it, and no answer is recorded.
- A reply in words to a keep-list question with a card, or to a recorded answer's confirm card, approves nothing. Nor does a typed yes or no to any other question with a card. Its message says so on a line before the quote: the question is still open, or the record not confirmed, and only a button on the card settles it.

### Headlines

A headline is one line for one write by another session of the same role: its kind, id, ticket or topic, age, and the first 150 bytes of its text. A ticket action has no id and no text.

For a subject with a ticket or a topic, a headline is given only for a write on that ticket or topic, so the role's other business is not paid for in every brief (t-1472, D-1472-1):

- Kept: decisions, topics opened, replies (also matched through their thread's ticket when the reply names no ticket), and the ticket actions that change what happens next: answer, settle, unpark, a moved park, place, a hold or its release, block and unblock, edit, split, approve and close. A merge hold and its release read `merge hold set` and `merge hold cleared`, so a session can tell which it was.
- Not kept: journal lines, commitment and lesson writes (the brief has parts for them), and labels, milestones and notes.
- An entry the prompt already gives elsewhere, such as a decision or a ticket event in the subject's part, is not repeated. A ticket action is matched to its event by the event's seq (`ticket_actions.event`), so an event the subject's part left out still has its headline.
- Order: newest first. A ticket of split work, one with a `ticket.split` record, also has the decisions on the tickets that block it, open or closed, ahead of the rest; those on a ticket it blocks are not its headlines.

A subject with neither a ticket nor a topic has nothing to match a write to, so it keeps headlines for the role's other business: every decision, journal line, commitment added, done or dropped, lesson added, rescoped or retired, and topic opened; no reply and no ticket action. Writes in the subject's repo come first, newest first within each.

- In a boundary prompt: the writes above that came after the session's `shown_seq`. A ticket action is listed when it came after the session's `shown_action`, or, for a session whose last prompt predates that cursor, from when the activation it last ran was queued.
- Budget: `headlines_max_bytes` (default 3,000), less what "For your information" takes (section 6, the 7a row). Whole lines to the budget, then "<n> writes left out; `yard read --by <role> --since <time>`", which also lists replies and ticket actions.
- In a full brief, the headlines are the newest writes to the budget, journal lines left out because the journal part carries them.
- The detail is pulled: `yard read --post <id>`, `yard journal show <id>`, `yard commitment show <id>`, `yard lesson show <id>`.

A decision is one kind of headline.

### The posts that did not start the role

The list of section 3, "For your information", has one line a post, newest first: `- P-<id> in thread P-<root> from <sender>: <headline>`, the headline cut at 150 bytes. A threadless reaction item omits ` in thread P-<root>`. Whole lines fill its room (section 6, the 7a row), then `<n> more; `yard read --for <role> --after <id>``, with the id just below the oldest post left out.

A post is listed while it was written after every `shown_seq` of the role's sessions and no session of the role was given it, in a prompt or mid-run; the sessions of status notes and self-improvement runs are not counted. A post written after the prompt being built took its `shown_seq` is left to the next prompt, so one that lands while a brief is built is not listed twice. So a post is listed once, in the next run on any subject, the restart of a stopped or `unsettled` one included (section 3, How an activation ends): the posts counted as left out are shown too, and only once the prompt was delivered, when `shown_seq` is stored. A run that never started shows nothing. A post the same prompt already gives whole or as one line of its subject (Boundaries, above) is not listed again. When the role's own `wake_on` match or `post:` commitment starts it on such a post, the post is in that run's subject (a commitment's names it by id) and counts as shown.

### The journal

The journal is what a session writes down, as it goes, for the role's other sessions and its own later self: what it did, why, and what it is holding open. It wakes nobody, is not a post and does not appear on the board.

| Rule | Detail |
|---|---|
| Write | `yard journal add --text <s> [--closes J-<id>]`, at most 400 bytes. It needs nothing but the activation's own token. `yardd` stamps the role, the activation, the session, its ticket or topic and the time. A status note's preparation run has no ticket of its own (section 3): its line is on the ticket whose id the text opens with (`t-12: ...`), so the note's pack shows it, and on none when it opens with no known ticket. The chief of staff has no activation (section 8), so the role with `chief = true` also writes with its role token outside one: that line is stamped with the role and the time, and its activation, session, ticket and topic are empty (t-1436, P-10978). Every other role is refused outside an activation |
| What a line holds | The why, or the thing held open. Never restate what the store already shows; a line with no reason and nothing held is not worth writing |
| When | During the work, at the moments `briefs/activation.md` and `yard guide commands` name: the session rejects an option it was handed; it goes against another role's recommendation; it leaves something open and waits on someone; it finds a trap in a procedure. There is no automatic entry at the end of an activation or at a compaction |
| Closing | A line that held something open is closed by a later line with `--closes`. The close is the column `closed_by`, the closing line's id, set in the transaction that inserts the closing line; it is NULL while the line is open. `--closes` is refused, and no line is written, when it names a line that does not exist, a line of another role, or a line already closed. A closing line is an ordinary line and stays open until another line closes it. A closed line leaves every brief and stays searchable. Something held that has a trigger or a time is a commitment (section 2a), not a journal line |
| Read | `yard journal list [--role <r>] [--ticket <id>] [--session <id>] [--since <n>h|d] [--all]` prints open lines; `--all` adds closed lines, each marked `closed by J-<id>`. `yard journal show <id>` prints any line, open or closed, and names the line that closed it. `yard search` (below) finds both. A role reads only its own journal; the owner reads any |
| In a full brief | The newest lines of the role, whole, to `journal_max_bytes` (default 4,000), each with its age; then the newest lines written on this session that are not already shown, to `journal_session_max_bytes` (default 2,000). Then "<n> lines left out; `yard journal list --role <r>`". A focused brief (section 3) lists only the lines that touch its subject, and counts the others as left out |
| Lifetime | Nothing is deleted and no session tidies it. A line leaves the brief when newer lines fill the budget. It stays searchable |
| Promotion | The self-improvement run reads the period's lines (section 4) and turns what recurs into a lesson or a commitment |

Table `journal`: `id` (shown as `J-<id>`), `role`, `activation`, `session_id`, `ticket`, `topic`, `text`, `at`, `closed_by`.

`session_id` is a key for the subject's session: `ticket:<id>`, `topic:<id>`, `topic:<id>:owner` for a role's ordinary runs on a stand-up's topic, `post:<id>`, or `activation:<id>` for a subject that is its own session.

The journal is a layer of pointers, not a summary. A line's stamps lead to the verbatim source: the session in the store, or that session's log.

### After a compaction

The harness compacts a session when its context nears `compact_window_tokens` (default 150,000; Claude Code accepts no less than 100,000, so config load refuses a smaller value, and it compacts some way short of the window: at about 70,000 with a window of 100,000). What a compaction keeps word for word cannot be relied on.

Evidence: twelve compactions of one long session on Claude Code. Each of the eleven automatic ones kept the newest 23 to 106 messages, 63 to 83 KB of text, and left 24,000 to 35,000 tokens of context. In a test of four automatic compactions in one headless session (Claude Code 2.1.336), two kept the newest 4 or 5 messages and two kept none. So `restore` supplies the newest part of the session itself.

- Before a compaction, `yard activation compact-note` gives the harness its instruction for the summary: leave out what is between the fixed-state lines, keep the id of every record named, and keep every item the session said it is holding.
- After it, `yard activation restore` prints the brief as it would be built now, with a subject header in place of part 6, and the harness adds that to the session. The header is what the summary loses first, being the oldest: the ticket's id, title, state and done-when list, or a topic's root post, within 4,000 bytes, with the command for the rest; a reminder batch's list is whole, within `subject_max_bytes`. After it come the subject's newest posts, whole, within `restore_posts_max_bytes` (default 12,000), so that the words a session was answering are never only a summary's paraphrase. What the session read or ran in the activation itself is not put back: the journal is where a session keeps what it must not lose, and the rest is in its log.
- `restore` adds a row to `compactions` (`session_id`, `activation`, `at`) and adds one to `sessions.compactions`. The row is added once the text has been printed, by the command itself, so a restore that never reached the harness is not counted as one that did. It also stores the record of the fixed part its text carried as the session's `fixed_hash`, so a charter or lesson that changes back before the next activation is sent again. A compaction is told apart by the harness's id for it, or by the transcript's size when no boundary line is there yet, so a hook that runs twice for one compaction counts once. A compaction no turn followed before the job ended counts as unrestored unless `restore` recorded it. A self-improvement run has no subject: its brief as built now is what `restore` puts back. A post too large for the budget is left out whole, with `yard read --id <post>`, never cut.

### Direct threads with the owner

A message in Direct is an ordinary thread, as a message in a channel is (t-1928, P-13101). It has its own topic, its own session and its own replies. What makes it Direct is its place: the owner and one role, no channel. This holds for every role, with no setting. P-13101 replaces D-998-1 and the standing topic itself, and the part of P-13001's first choice that tied separate Direct sessions to the cheaper-model setting; the rest of P-13001 stands.

- A post from `owner` to the role with no ticket, no `reply_to` and no work opens its own topic, Direct with that role. So does the role's own new post to the owner. One with a ticket goes to the ticket's session. No standing topic is opened for a role.
- The topic has a `topic` session, as any other, and no new `dm` session is made. Two Direct threads with one role run without waiting for each other.
- The first post records the role in `direct_splits`, so the thread stays Direct with it whoever is tagged in later, until it is placed in a channel. It is never shown as General. So does any other root the two alone make Direct, a decision or a post with a ticket among them, when it is written and in the move below. Placing it is a plain placement and keeps its session.
- An answer is `yard post --reply-to <post>` on any post of the thread. A role's reply in a Direct thread is to the owner, so no other role's `post:<kind>` wake matches it (t-1147). A role tagged into it is still subscribed and sent the post.

**The conversation's recent posts.** A follow-up sometimes comes as a new message (P-13002), so every full brief of a Direct thread also holds a block of the role's other Direct posts, in the subject (section 3, part 6; `src/brief/direct.rs`). A boundary prompt does not repeat it.

- It always has the owner's 5 newest earlier top-level messages in Direct with that role (all of them when fewer), each with the role's newest reply in its thread, or a line saying there is none. A message is cut at 600 bytes and a reply at 800, each cut naming `yard read --id <id>`.
- What room is left goes to the other recent Direct posts, newest first, whole entries only. The block is shown oldest first and ends with a count of what was left out and the command that reads it.
- It takes at most 8,000 bytes, or a third of `subject_max_bytes` when that is less. The topic's own posts get the rest, and any room the block does not use. The 5 pairs fit at the default. At a lower setting the oldest pairs go first, and the last line counts them; a setting too low for that line gets no block. There is no key for these sizes (D-1928-2).
- It is context only: it marks no post shown, read or answered. Threads placed in a channel are not in it.

**The move of the old conversations** (`src/store/posts/direct_migration.rs`). Before t-1974 each role had one standing topic of kind `dm`, with one session. A one-time migration, since squashed into the baseline (t-2454), gave every top-level message in it its own topic, holding the message and the posts that answer it, the chief's Direct included.

- Post ids do not change, so links and quotes hold. The standing topic's other subscribers are subscribed to each thread. Questions stay as they were.
- Read state is kept: nothing read becomes unread, and nothing unread or marked unread becomes read. A thread whose unread post no single read mark can keep unread is marked unread instead.
- It writes no visible event and sends no notification. An idle conversation starts no run. Where a run was queued or running for several waiting messages, each thread still waiting is owed one run of its own in its place.
- The role's row moves from `standing_topics` to `moved_conversations`. The old topic keeps only its root, its events and its unanswered turn messages, and no list shows it.
- An activation running on the old `dm` session during the update can still post: its reply lands in the thread of the post it answers. The `dm` session stays readable.
- An old message replied to after the move starts a new session from a full brief.

Nothing reads the old layout now: t-1975 removed the code for the standing topic.

### Looking things up

Whatever is not in a session's context can be looked up, and the brief says where.

| Layer | What it holds | How a session reads it |
|---|---|---|
| The store | Posts, decisions, events, tickets, commitments, lessons | The `yard read` commands, `yard search` and `yard query` |
| The journal | Why, and what is held | `yard journal list`, `yard search --kind journal` |
| Session logs | What a session was told, what it wrote, and each command with the first lines of its result | The session log of harness.md section 3: `yard session list`, `show` and `search`, read by the readers that section sets. A journal line's `session_id` leads to the session, whose activations `yard query` lists |

- `yard search <words> [--kind post|decision|journal|lesson|commitment] [--role <r>] [--ticket <id>] [--since <n>h|d]`: full-text search (SQLite FTS5) over the text of those records, newest first, 50 rows unless `--limit`.
- `yard ticket show <ticket> --short` prints the ticket line and revision, blockers, holds and current wait, the last stop, last ticket edit and up to three recent event names and times, without its body. It points to the full ticket. The JSON value remains the full ticket, with or without `--short`.
- `yard query "<select>"`: one read-only `SELECT` over the tables `yard query --schema` lists: `posts`, `topics`, `decisions`, `events`, `tickets`, `commitments`, `lessons`, `journal`, `activations`, `sessions`, `misses`, `session_runs`, `session_events`, `reviews`, `findings`, and `jobs`, whose `reason` says why a job failed (pipeline.md, Why a job failed) and whose `review_nonce` reads as NULL. It runs on a read-only connection whose authorizer refuses every other statement and table; `tokens` and the identity tables are never listed. At most 500 rows and 5 seconds. Only a role's or the owner's token may run it; a lane's is refused. An authorizer allows or refuses a table and cannot filter rows, so a role's query reads the journal only through the view `journal_own`, which `yardd` defines on that connection as the caller's rows; a read of `journal` that does not come through the view is refused. `yard search` filters journal lines the same way. A role's `decisions` is also a view, of the same name, which holds none of the words of a record for another recorder only (identities.md section 4a); a role's query reads `main.decisions` only where it names no column of it, so `main.decisions` with any column named is refused, while a count or a join on no column is allowed (the view holds every row, so the count tells nothing new). `journal`, `session_runs` and `session_events` are refused outside their views whether or not a column is named. A query that fails to prepare on an unknown column is retried with query-only aliases: posts `text` (body), `ticket_id` (ticket), `created_at` (at), `author` and `from_role` (sender), `recipient` (addressee), `topic_id` (topic); events `id` (seq), `ticket` (ticket_id), `kind` and `type` (name), `data` (payload), `ts` and `created_at` (at); jobs `ticket` and `ticket_id` (the integer ticket number in its key, or NULL), `status` (state), `finished_at` (ended_at); tickets `status` (state), `issue` (github_issue); decisions `ticket` (ticket_id), `body` (text), `created_at` (at); findings `text` (body), `status` (state); reviews `ticket` (ticket_id); journal_own `ticket_id` (ticket). The first attempt preserves existing queries, including `SELECT *` and joins; both attempts share the deadline and the same access rules. The schema and unknown-column errors show aliases beside their stored names. A retry that needs an alias refuses a quoted whole ticket ID such as `'t-1815'`, asking for the integer instead; a pattern such as `'t-1815-%'` is not an ID. Stored columns do not change. A query that fails on an unknown column prints, after the error, the columns of each listed table its text names, in the form `--schema` prints; one that names no listed table, that fails on an unknown table, or that reads a table that is not listed (`sqlite_master`) prints one line with the names of the tables. The names are the ones `--schema` shows that caller, so a wrong guess costs one retry and no identity table is ever named there; the refusal of an identity table, and every other refusal and error, adds none (t-1798).
- `yard find "<question>" [--ticket <id>] [--repo <r>]` (t-2099): one question, answered by a cheap model, `claude-haiku-5-5`, so the asking session pays only for the answer. It runs in the caller's `yard` command: the model works in a fresh clone at `origin/<base_branch>` of the repository the command is run in (else yardd's clone of `--repo`, or of its only repo, both of which yardd names to a caller with no config; with none, the records alone). Run in a clone of a repository no config names, the find is refused. With neither `origin/<base_branch>` nor a local `<base_branch>` there, the find is refused: nothing else is read for it. The model has no user or project settings, tools that read files of that clone, and of the shell only `yard ticket show`, `read`, `search` and `query`, under `YARD_DELEGATED=1` and with the caller's config, if it has one. It has 180 seconds. The answer is at most 1,500 characters: what was found, each line it rests on as `<path>:<line>`, `t-<n>`, `post:<id>` or `decision:<id>` with the line quoted, and the commit read. `yard` checks each file quote against the clone, puts its line number right and drops one the file does not hold; quotes of records are not checked. With no line left it says "not found". An answer is a pointer, not a source: before a ruling the session reads the quoted lines itself. Who may ask is who may `yard query`; a lane is refused. Its cost is on its own record and does not count against the role's day.
- Each find is recorded with its question, answer, sources, cost, time and size. `yard find --uses` lists the last 50, newest first, a role its own (an answer may quote its journal) and the owner all, each with whether the session then read a source anyway: a tool call after the find, in the log of the asking harness session or activation, that opens the file (a read tool, a grep of it, or `cat`, `sed`, `head`, `tail`, `nl`, `awk`, `less`, `more`, `bat`, `grep`, `rg` or `git show` naming it), or the ticket, post or decision (`yard ticket show` or `yard read`, a ticket as `7` or `t-7`). A path that is only printed or searched for does not count. A session with no log yet says so. The trial is one day of use and 30 answers compared with their sources; more than 2 wrong and the command is removed.

Reason: text stored word for word and searched by the session at the time of the question keeps what a summary written beforehand loses. The store already is such a log. What a role lacked was a free way to query it.

The `github_call_log` query view exposes only request metadata (including route templates, caller, ticket and response allowance fields), not tokens or bodies. It excludes `gh-token` handout rows; direct reads of `github_calls` are refused, including through a query-defined view. See order.md, "Steady GitHub request budget".

Query text output cuts each escaped cell to 200 bytes on a character boundary and its header and rows to 4,000 bytes; a last line counts bytes cut from displayed cells or the header and returned rows left out, and names `--full`. `--full` prints complete cells and every returned row, but does not change the 500-row or five-second store limits; when more rows matched, the output still says to narrow the SELECT. JSON is unchanged by either flag or text limit. `--schema` is unchanged.

### What the harness must do

This is how Claude Code, the only tool a role runs on today, meets the needs of this section. The other tools and their fallbacks are in harness.md, "What a role needs from its tool".

| Need | On Claude Code |
|---|---|
| Compact at the role's window | `yardd` sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW` to `compact_window_tokens` on the job |
| Five-minute cache | `yardd` sets `FORCE_PROMPT_CACHING_5M=1` on the job when the role sets `prompt_cache = "5m"` (section 1), fresh and resumed; unset or `"1h"` sets nothing |
| Take an instruction for the summary | A `PreCompact` hook runs `yard activation compact-note` |
| Add text after a compaction | A `SessionStart` hook with matcher `compact` runs `yard activation restore` |
| Resume a session by id | The harness layer's resume (harness.md section 1) |

`yardd` writes the hook settings into the directory an activation runs in, a directory it owns for the role. It changes no setting of the role's account.

No session of a role runs on after a compaction that yard can see without its state put back. A tool that reports no compaction gets a fresh session for each activation (harness.md, "What a role needs from its tool"). On a harness that cannot do the middle two, a session is therefore never compacted on purpose: the session-age rule (pipeline.md section 4) alone decides whether it is resumed, so a session is not refused for how much of `compact_window_tokens` its last turn read: one inside the cache TTL, or under `[jobs] role_resume_max_tokens`, is resumed, and a compaction it then runs into is stopped as below. The harness layer's parser reports a compaction, as the session log's `compacted` event (harness.md section 3). An activation whose run shows a compaction that `restore` did not record is stopped with end reason `compacted`, its session is reset, and the subject is started again fresh. If the test below fails on Claude Code, this is the rule there until it passes. What it leaves open: a session that grows from under half the window to past it within one activation can act between the compaction and the stop. The stop is the remedy, and such an activation's writes are listed in the alert that the stop posts to the role. The list holds its posts, decisions, journal lines, commitments, lessons, tickets filed, misses and every action it took on a ticket (a priority, an edit, an unpark, a close request, a label, a hold); a list too long for the alert's line is whole under its detail, one write to a line, or grouped by kind with runs of consecutive numbers as ranges when it is more than the post holds. A grouped list still too long continues in replies in the alert's topic, whole lines only, the detail stating how many follow (D-527-1). An alert handed to the owner, or sent to them when the role does not answer, carries the whole list in the owner's card's topic, laid out again for that card's room (its hand-off reason is longer), so the count it states stays true there. A `restore` that cannot name its compaction (no mark, and no transcript to take a size from) records nothing, so that compaction stays one more than were recorded and the activation is stopped as `compacted`.

Tested on Claude Code 2.1.336, in sessions `delegate` started and resumed: an automatic compaction fires mid-session and, before the first reply, on the resume of a session already past the window; the window is read from the environment of each run; both hooks run from the working directory's settings alone, with no prompt; the `SessionStart` output reaches the session; and the `PreCompact` output is added to the summary's instruction.

What the test also showed:
- A resume after the cache lifetime of one hour writes the session's whole context to the cache again: about 25,000 tokens for a session just compacted, and up to the window for one that is not.
- The job record's usage leaves out the compaction's own call. `restore` records the context size before and after from the hook's input, and the cost table reports compactions beside usage.
- A resumed job's reported cost looks cumulative over the session. Every sum in this design is of token usage, except the cost column of `yard activation cost`, which takes one reported cost per session, never one per run (section 6).
- The harness deletes a session's log after a number of days set in the role's account, 30 unless raised at install. A session idle for longer cannot be resumed and starts fresh, as any failed resume does.

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-09: adding and removing a role | Section 1: "Where a role's table lives", "Moving a role's table out of `yard.toml`", "`yard role add`", "`yard role remove`" and "Where adding and removing a role shows elsewhere"; section 1, Config |
