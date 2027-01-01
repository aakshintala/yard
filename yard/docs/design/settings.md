# Settings: what an operator changes is config, and changes without a release

Status: operating settings, reload and repo settings are built.
Later proposals and unchecked claims are marked below.

Unresolved observations about settings are tracked in `docs/design/open-findings.md`.

## The problem

Running yard means changing things in answer to the day: a provider is out of quota, a host is short of memory, a check has become slower, a model is too weak for a step.
Those changes must need no release, no restart and, for a role's decisions, no owner edit.

## The rule

A value somebody changes in answer to load, cost, a provider or a host is a setting: a key with a default, changed with no release and no restart.
A value is a constant in code only when it is one of:

| Class | Examples |
|---|---|
| Both ends must agree | The worker's heartbeat and silence times; message size limits on the worker link |
| A name something outside pins | The `yard/review` status a ruleset requires; the `refs/yard/` namespaces; the lane branch's form |
| A bound that protects the service | Request and body sizes, connection counts, the life of a sign-in code or a passkey challenge |
| A format | The grammar of an imported issue's body; how a brief's sections are cut |

A new number in code that fits none of these is a review finding.

## Two kinds of setting

| Kind | Where it lives | Who changes it | Takes effect |
|---|---|---|---|
| Operating | The file gives the default; `yard set` gives the value in force | Any role, and admin | The next use: the next job, the next tick |
| Kept | The file only | Admin, with `yard config reload` | At the reload |

Kept, and never set by command: a role's `may`, `may_not`, `parks`, `activations` and `max_tokens_per_day`; `[identity]`; `[github]`; `[hosts.<name>]` ceilings and tokens; every address and path in `[service]`, `[console]` and `[client]`; `[console] start_command`, the command System shows to start `yardd` while it is not answering (console-api.md (System); none by default); `[console] pages`, whether pages are shown (pages.md, Filling an open page; on by default); `[console] time_zone`, an IANA name such as `Europe/Berlin`: the owner's time zone, in which card text and printed times are written and a typed `at:` without `Z` is read (contracts.md, Printed times) (by default the host's zone; `yardd` sets its process's zone from it at start and refuses to start on a name the system's zone database lacks); `database`, `clones`, `worktrees`; a repo's `check`, `check_tests` and `format` commands, its `park_clean` and `park_clean_after` (repos.md section 3, Idle worktrees), which decide what `yardd` deletes and when, `[jobs] path` and `check_env`, a harness's `program`, which decide what `yardd` executes; a repo's other labels, logins and import rules; the pipelines except their skill selections (pipeline.md; the exception is in Skill selections below).
These are permissions, identities, places, or commands.
The file is still the owner's.
`roles.d` is kept too (roles.md (Where a role's table lives)): each role's table, `roles.d/<name>.toml`, and its charter, `roles.d/<name>.md`, beside `yard.toml`, are files only, written by admin (by hand, or with `yard role add` and moved aside with `yard role remove`) and in force at a reload; config load reads them after `yard.toml`.
A role's `prompt_cache` (roles.md section 1, t-1467) is a key of that table, so it is kept too: never set by `yard set`, file only, and in force at a reload, which applies it to the role's next activation.
It decides what `yardd` sends to Claude Code, so it is part of the role's table and not an operating setting.
`[owner] once_days` (default 7) is kept too: it decides how long a `once` owner answer on a topic, and a `pending` one, approve, so it is part of what the owner's answers mean (identities.md section 4a).

A repo's `access_only` is kept too: file only, never role-set, and in force at the normal reload (repos.md section 2).

A repo's rules (`review`, `merge_approval`, `no_ci`, `required_checks`, `added_checks`, its check commands) are kept too, and `yard set` refuses them.
They will have commands of their own, which put them in force after the owner's yes on a card (repo-policy.md section 3; **not built**).

`[roles] standup_chair` is kept and has no default name (roles.md section 4, t-1066): a load with one role table and no `standup_chair` makes that role the chair; with two or more and none, the load fails with a message naming the key and the roles, saying to set it; a chair that names no configured role fails the load, at `yardd`'s start and at `yard role add` alike.
With two or more moved roles the chair is one of them or a role with a table and `activations = false`, such as the chief: that chair is a session, which `yardd` asks in the stand-up's topic and which does the chair's step through the CLI with its own token, and any other chair fails the load (t-1201).

`[roles] auto_mode_rules` is kept too (roles.md section 1, t-1207): it names the owner's auto-mode rules file, read against the config file's directory, beside the authority file.
The file is the owner's, read-only to every role, and yard never writes it.
It is not a setting because it decides what an activation's permission reviewer approves.
While any role can activate, config load fails naming `authority` when that is unset.
While such a role can reach Claude Code, it also fails naming the key when it is unset, and naming the file when it is missing, not valid JSON, or has no `autoMode` object.
With no activating role neither key is needed.
The file is read again at each activation's launch, so an owner's edit to it, or to the authority file, is in the next activation without a reload.

Pipelines are kept although a change to a pipeline rule is the team's to decide: a pipeline says which checks and reviews stand between a change and `main`, and removing a node is loosening a guard.
The team decides and ratifies the change; admin applies it with the file and a reload.
So is a repo's round limit: when a ticket parks before a round, how many rounds one unpark admits and the last round it may start are its pipeline's `fix` limit (`park`, `per_unpark`, `max_round`; pipeline.md section 1), not keys `yard set` takes.
Unset, one unpark admits every later round and no round is the last, yard's own rule; Fiber sets `park = 3`, `per_unpark = 1` and `max_round = 4` (t-1199).

Operating settings, the whole list:

| Key | Default | Bound on a set value |
|---|---|---|
| `models.<step>`, and each tier of it | The file's | A list of model names from the pool (below); under `review_family = "different"`, the review, behaviour and verify lists keep an entry of a family outside the author lists (models.md) |
| `roles.<name>.model` | The file's | As above |
| `roles.<name>.skills`, `pipeline.<name>.<node>.skills` | The file's | Skill names from the last-read pack, each `"always"` or `"useful"`; ownership applies below |
| `jobs.job_timeout_secs`, `jobs.check_timeout_secs` | The file's | 60 to 86400 |
| `waits.alert_after_minutes`, `waits.ci_minutes`, `parks.absent_minutes`, `service.host_alert_secs`, `repos.<name>.ci_start_minutes` | The file's | At least 1 |
| `service.lane_wait_move_secs` | 1800 | 0, which turns the move off, or 300 to 86400. How long a placed ticket waits for a lane, or for a job slot under a full job cap, on its host before `yardd` moves it to a host with a free lane and job slot (parks.md section 3, Moved after a lane wait) |
| `service.pages` | true | true or false. Whether the app is offered the page on a post; off, every reader gets its plain form alone (pages.md, "A page on a post"). The app has no control for it |
| `limits.pass_errors` | 3 | 1 to 20. Errors in a row before `pass_failed`. A role may only lower it |
| `limits.no_progress` | 3 | 2 to 20. Equal events in a row before `no_progress`. A `fix.done` with the same head and claims as the one before is equal, whatever its job and round, and the verify and review events between two fixes do not break the run (t-803). That many check results in a row on one head with only wip saves and job bookkeeping between them park too (t-762). A role may only lower it |
| `limits.merge_refusals` | 5 | 1 to 50. A role may only lower it |
| `limits.spend_factor` | 8 | 1 to 20. The spend brake's multiple. A role may only lower it: a higher value lets spend run longer before the stop |
| `limits.saved_work_days` | 30 | Not read yet: a constant of 30 days is in force. At least 1. A role may only raise it: a lower value deletes saved work sooner |
| `limits.git_timeout_secs` | 600 | 30 to 7200. Not read yet: a constant of 600 is in force |
| `limits.github_timeout_secs` | 30 | 5 to 300. Not read yet: a constant of 30 is in force |
| `console.stuck_minutes` | 60 | At least 5. When a running job is called stuck |
| `console.silent_minutes` | 120 | 10 to 1440. Minutes a post a role was sent may wait, with no later post or command from it, before System calls the role silent (console-api.md (System)) |
| `alerts.host`, `alerts.github_repo`, `alerts.ci_queued`, `alerts.activation_failed` | `"<chief of staff>"` | A configured role's name, or a list of them: the first takes the alert and the rest get a copy. Who gets that alert from `yardd` (console-api.md (Alerts a role acts on)). The default is the role with `chief = true`; with no chief, the role `[tickets] unknown_filer` names (D-1708-1) |
| `alerts.token_cap` | `"<chief of staff>"` | The same |
| `alerts.yardd` | The role `alerts.host` names | The same, for `yardd`'s own memory and CPU over their limits (parks.md section 1) |
| `alerts.owner_after_minutes` | 60 | At least 1. Minutes an alert may go unanswered by its role before the owner gets it |
| `alerts.present_minutes` | 20 | At least 1. Minutes a role counts as present after its last `yard wait` or write, and after `yardd` starts (console-api.md, Alerts a role acts on) |
| `console.yardd_replies_to` | The role `unknown_filer` names | A configured role's name. Who reads the owner's reply to a post from `yardd` (console-api.md (A reply to `yardd`)) |
| `console.workflow_diff_max_lines` | 200 | At least 20. Lines of a workflow file's diff a permissions question shows (console-api.md (The `permissions:` question)) |
| `merge_lock_lease_secs` | 60 | From 60 to 600: the merge call sends a 30 second request only with more than 30 seconds of the lease left. How long a repo's merge lock lasts without renewal; its holder's keeper thread renews it at a third of this, from the take until the release (contracts.md, the merge step; t-473) |
| `store.wait_days` | 90 | From 1 to 90. Days a closed row of `ticket_waits` (worker.md section 6b) or `ticket_blocks` (parks.md section 5a) is kept |
| `store.github_call_days` | 30 | At least 1. Days a row of `github_calls` is kept |
| `dispatch_stop_after` | 5 | From 2 to 50. Jobs of one step in a row that fail on a host before any model turn, with the same error, before yardd stops dispatching that step there and alerts (models.md, amendment 2026-12-11) |
| `console.file_max_bytes` | 10 MB | 1 KiB to 100 MiB. The largest file a post carries (console-api.md (Files on a post)) |
| `console.files_max_total_bytes` | 5 GB | From `console.file_max_bytes` in force up to 10 GiB; a value below the largest file is refused. The most `files/` holds |
| `console.file_kinds` | Every kind | A non-empty list of the kinds of file the console knows, each once. The kinds a post takes |
| `repos.<name>.fix_cancel_after_secs` | 60 | At least 1. Seconds a red main's fix's required check waits for a runner before yard cancels other tickets' runs (ci-throughput.md section 6; repos.md section 4). `fix_cancel_max_fraction` is the file's alone |
| `repos.<name>.pr_title`, `repos.<name>.commit_message` | The file's | A one-line template over `{id}`, `{title}` and `{issue}`, with no CI skip marker (Repo settings, below) |
| `repos.<name>.overlap_wait_minutes` | The file's | At least 0 |
| `repos.<name>.failure_group_hours` | The file's | At least 0 |
| `repos.<name>.share_milestones` | `[]` | A list of milestone names, each once, or `[]`. The milestones a share of the repo's lanes goes to (order.md section 3, A share of lanes for some milestones) |
| `repos.<name>.pull_requests.labels`, `repos.<name>.pull_requests.draft_checks`, `repos.<name>.deep_paths` | The file's | Lists of exact strings; repo approval rules below apply |
| `repos.<name>.pull_requests.draft`, `repos.<name>.file_flake_tickets`, `repos.<name>.merge_skip_repeat` | The file's | Booleans; repo approval rules below apply |
| `repos.<name>.close_issue` | The file's | `"always"`, `"merged"` or `"never"` |
| `repos.<name>.split_lines`, `repos.<name>.merge_method` | The file's | As config load checks them |
| `repos.<name>.alert_workflows` | The file's | A whole TOML array of inline tables, checked as config load checks it |
| `started_limit` | Unset | Optional global work-in-progress limit, at least 1; a live change takes effect at the next tick. No unstarted ticket starts at or over it, and each repo keeps its minimum places (order.md section 3, Work in progress limits new starts). Work in progress is an open, unmerged ticket whose first job has started, across all repos and hosts, with or without a lane or PR. A parked ticket is excluded and counts again on return. `yard status` shows the total, counts per repo and the limit |
| `repos.<name>.open_pr_limit` | The file's, or unset | At least 1. Caps open ticket PRs before new starts; the lower of this and the lane count is in force at the next tick (order.md section 3) |
| `repos.<name>.share_percent` | 0 | 0 to 90. The share, as a percentage of the lanes the repo's tickets hold; 0, or an empty list above, is no share |

The questions brief, split-form validation and pending-split check read the repo's `split_lines` in force at each use, including on an already open store.
Clearing it restores the file's limit.
A read error follows the settings last-good-value rule; with no last good value the operation fails rather than silently using a different limit.

`[limits]` and `console.stuck_minutes` are new keys; today their values are constants.
A key joins this list by a change to this page.

Where a row says a role may only lower or only raise a value, the bound is the file's value: a role moves it freely on the safe side of the file's value and never past it.
The other side loosens a guard (a stuck job burns longer, saved work is deleted sooner), and that is admin's: `yard set` as admin, or the file.

The pool.
A set value names models by name only, and `yardd` takes each name's whole entry (its `family`, `effort`, `provider` and `quota_key`) from the file: from `[[models.pool]]`, a new kept list of model entries, and otherwise from the file's own `[models]` and `[roles.<name>] model` lists.
A name the file does not hold is refused, and so is a name whose entries in the file differ when the pool does not list it.
So a role reorders and swaps among the models the file already names, and a model's family, which the review rule depends on, is never the caller's to state.
A set list is in strict order: it carries no `equal` mark (models.md section 1), which belongs to a list in the file.
Adding a model to the pool is an edit to the file: a new model can be a new cost, and spend beyond the subscriptions is the owner's.

One ticket's model is not a setting: `yard unpark --model` moves a parked ticket to another model (models.md (Picking)).

Lane and build caps keep their own command, `yard caps` (repos.md), which already works this way: a cap is stored, outlives a restart, and is held under the file's `[hosts.<name>]` values and the worker's own ceiling, which are where an owner's limit for a host is written.
A role's `max_tokens_per_day` is not here: a role may move work to a dearer model, inside the subscriptions already paid for, and may not raise what it is allowed to spend.

Rejected: every key settable by command.
A role could then grant itself a right, or change the command `yardd` runs as a check.
Rejected: the file only, with a reload.
No release and no restart, but each change waits for the owner, for a decision the owner has no reason to make.

## Skill selections

`pipeline.<name>.<node>.skills` and `roles.<name>.skills` are operating settings, shown with their file and in-force values by `yard settings`.
They select existing instructions rather than changing the pipeline's graph, commands, checks or review rules, so they are the sole exception to the pipeline's kept keys.
A role may change a pipeline node's selection only when at least one repo uses that pipeline and it owns every repo using it, or it is the chief; a role may change its own selection, and the chief may change any role's.
Admin and the owner may also change these selections.
Each value is a whole table of skill names to `"always"` or `"useful"`; every name must be in the last-read pack, and a missing pack or unknown name is refused.
A clear returns to the file's value.
The new selection takes effect at the next job or role run; a running or resumed job or conversation keeps its pin (skills.md).
No other pipeline key becomes settable.

## Repo settings: approved rollout (t-1746)

This section is built (t-2044, t-2045, t-2046).
`yard set` stores values and never writes `yard.toml`.
Every new value is checked as config load checks it.

For `repos.<name>.*`, the role must own the repo (`role` names it), irrespective of `enforce`; the chief's role token follows the same rule.
Admin needs no decision but cannot set refused keys.
Other-repo keys and refused keys say they are the chief's to change in the file.
Repo rules instead say `yard set` never changes them and name repo-policy.md section 3.

| Group | Keys and bounds |
|---|---|
| Alone | `open_pr_limit`, `pr_title`, `commit_message`, `overlap_wait_minutes`, `failure_group_hours`, `ci_start_minutes`, `fix_cancel_after_secs`, `share_milestones`, `share_percent`, `pull_requests.labels`, `split_lines`, `merge_method`, `close_issue`, `file_flake_tickets`, `merge_skip_repeat`, `alert_workflows` |
| Alone, unless it drops an entry | `deep_paths`; exact strings, preserving every entry of the file's list, with or without a decision. Dropping a file entry is the chief's to change in the file |
| Ratified decision | `pull_requests.draft`, `pull_requests.draft_checks` |
| Refused | Every other repo key, including `milestones`, `on`, `required_checks`, `added_checks`, `review`, `merge_approval`, `no_ci` and check commands |

`alert_workflows` is set whole as a TOML array of inline tables.
`pr_title` and `commit_message` refuse, case-insensitively, `[skip ci]`, `[ci skip]`, `[no ci]`, `[skip actions]`, `[actions skip]`, and a `skip-checks: true` line.
A test classifies every repo config key and nested key so additions cannot go unclassified.

For these keys, `yard set <key> <value> --dry-run` (also with `--clear`) runs every check except the decision check, writes nothing, and prints old and new state on separate lines.
The new line is a TOML assignment, such as `repos."example/project".pull_requests.draft = false`; a clear is `clear repos."example/project".deep_paths`.
Applying a ratified change uses `--why <text> --decision <id>`.
Dropping an entry now in force in `deep_paths`, including by a clear, needs a decision; retaining every entry needs none.
Clearing either draft key needs a decision when it changes the value in force.
Clearing an Alone key needs none.
Supplying a decision for a change needing none is refused.

The decision must be the caller's own major post, ratified by an authorized role other than the caller, without standing objection or replacement, and ratified after the key's last change including a clear.
It must contain the dry-run new line as a whole line, ignoring surrounding spaces and backticks.
Read ratification and objection as the store's existing major-post reader does, not from the `decisions` table; implement the check as a function accepting the required line, for reuse by repo-policy.md section 3.
Yardd cannot read conditions under a ratification: the role must keep them.
These checks apply under every `enforce` value.

`yard settings` and JSON show the decision with value, who and why; `setting.changed` carries it (null when none was needed).
On reload, a changed file value still overridden by a stored value is reported with the setter.
Until roles have separate accounts, their sessions run as yardd's user and can act as admin: these checks prevent mistakes, not deliberate circumvention.

## `yard set`

```
yard set <key> <value> --why <text>     # value is TOML: 3, "x", ["a", "b"]
yard set <key> --clear --why <text>     # back to the file's value
yard set <key> <value> --dry-run        # repos.<name>.* only: old and new state, nothing written (also with --clear)
yard set <key> <value> --why <text> --decision <id>  # when approval is required
yard settings [--json]                  # every operating key: in force, the file's, who set it, when, why, decision
```

| Rule | Detail |
|---|---|
| Who | Every role and admin; no lane and no worker. identities.md section 1 gains the row `set`, `settings`. `--why` is required, at most 200 bytes, except with `--dry-run`. A `repos.<name>.*` key also needs the role to own the repo (Repo settings, above) |
| Stored | One row per key in the store: value, by, why, at. `setting.changed` {`key`, `from`, `to`, `by`, `why`, `decision`} is appended; `to` is null on `--clear` |
| Checked | The value is checked against its bound, then the file with every set value applied is checked as config load checks it. A failure is refused with that message and writes nothing |
| Read | `yardd` reads the value in force at each use. A running job keeps what it started with; the next job takes the new value. Each use reads the stored rows. The merged config (the file with the set values applied) is built once for a given file and set of rows and shared by every store in the process; it is built again when a set, a clear or a reload changes either. A merge that fails is logged, the file's config is used, and the failure is not kept. `tests/restarts/journeys.rs` checks that an upload limit set by command takes effect immediately and after a restart |
| Chief's, admin's and the owner's value | A value set by the configured chief (`chief = true`) is changed or cleared only by that chief, admin or the owner. A value set by admin or the owner from the console is changed or cleared only by admin or the owner. A refusal names the setter and time. The lock covers overlapping model keys in either direction. The one-way bounds bind neither admin nor owner |
| A set value the file no longer allows | At start and at a reload, in this order: the file alone is checked, and a failure is the file's (start fails, a reload is refused). Then each stored value is checked alone against the file (its bound, its pool); one that fails is not used. Then the file with the remaining values is checked whole; if that fails, none of the remaining values of the failing table is used. For each value not used the file's is in force, `yard settings` marks the row `ignored` with the reason, and `setting.ignored` is appended once. `yardd` still starts and the reload still applies |
| Decisions | Existing non-repo operating settings keep their current rules. For repo keys, yardd checks the caller's ratified major post and exact preview line as specified above, atomically with the write; the last change includes clears, preventing replay |

Example: Claude's weekly quota is nearly spent.

```
yard set models.fix '["fiber/codex/gpt-6.1-terra", "claude-sonnet-5-5"]' --why "claude weekly at 9%, resets Thursday"
```

Both names are in the file's pool, so each takes its entry from there.
The next fix job starts on the first model of the new list.
On Thursday `yard set models.fix --clear --why "quota reset"` puts the file's list back.

## `yard config reload`

`yard config reload` (admin) makes `yardd` read `yard.toml` again.

- The file is loaded and checked, then the set values are applied in the order "A set value the file no longer allows" gives.
  A file that fails alone changes nothing and prints the load error.
- A key the file changed that a set value still overrides is named, with who set it: `<key>: the file changed, but the value set by <by> is still in force`.
- Each set value newly ignored by this reload is printed with its key and reason after the existing output; JSON includes `ignored`, a list of `{key, reason}` (empty when none).
  The reload still applies and exits 0.
  Values already ignored are not listed again, even if their reason changes; one used again and later ignored is new again.
- At a start or reload that newly ignores values, `yardd` posts one alert naming all the keys and reasons to the configured chief, or the owner when there is no chief.
  The role resolves it; it does not clear itself.
- The new config replaces the old in one step: every component reads the config in force at each use, not a copy taken at start.
- Keys that cannot change while running: `database`, `[service] socket`, `worker_listen`, `[console] listen`, `[console] time_zone` (the process's zone is set once, at start), and `github`: adding or removing the whole `[github]` table (setup.md section 8; a change inside an existing table is reloaded).
  A reload whose file changes one is refused, naming the key and saying a restart is needed.
- Stored values are the `settings` table's rows (key, TOML value, who, why, when, and the reason the value is ignored).
  A reload reads them after the file passes: a model list that names a model the new file's `[models]` and roles' lists no longer hold is marked ignored, and `setting.ignored` (an `audit` row of `key` and `reason`) is appended once.
- `config.reloaded` {`by`, `changed`: the key names that differ, never their values, `roles`: the names of the roles the file now holds} is appended.
  A park or commitment written for a role is refused unless the latest `config.reloaded` or `role.removed` leaves it a role, so a role removed by editing `roles.d` and reloading is refused as one `yard role remove` took, and one put back by hand and reloaded is a role again.
- A running job keeps what it started with.

Rejected: rereading on a signal.
The caller gets no error back when the file is wrong.
Rejected: watching the file.
A half-written edit would be loaded.

## `yard config check --against`

`yard --config <new file> config check --against <live file>` shows what the new file changes, as yard reads it, before it is installed.
A file can load and still be wrong: a block added one line early moves a line into the next entry of a list.
A reload names the changed keys, but only once they are in force, and for a list only the list.

It needs no `yardd`, token or store.
The new file is loaded and checked as without `--against`: it prints `config ok` and the repo alert lines, and exits 1 only when it does not load.
After them come the differences, or `no change`; they never change the exit code.
`--json` carries the same facts under `against`.

The live file is only read as TOML, so it need not pass this build's load checks; one that cannot be read or parsed exits 1 and is named.
Each side reads the `roles.d` folder beside its own file, so two files in one folder show no difference in role files.
A charter is not compared.

There is one block per changed key, the keys being those a reload names (so a table with no keys is not named): the dotted key, then the old and the new value written from the parsed value, never copied from the file's text, with `(not set)` for a file that lacks the key.
Unlike a reload, this prints values.

A list is compared entry by entry when every item on each side that has the key is a table.
Any other list, such as a model list that mixes names and tables, shows its whole old and new value.
By entry:

- Equal entries are matched first, first to first.
  They are not printed, only counted.
- Of those left, an old and a new entry are one changed entry when they hold the same naming key with the same value and no other entry left on either side does.
  The naming key is the first of `name`, `workflow`, `job`, `path`, `paths`, `pattern`, `model` that the entry holds as a string.
  Its line shows the old and the new inline table.
- Any other entry left is removed or added.
  Entries are never paired by position or likeness.
- One line says the order changed when the entries on both sides, equal or changed, do not follow each other in the same order.
  An entry added or removed ahead of them is not a change of order.

## What a check runs with

A check's `PATH` and environment are settings too, and today part of them is nobody's: a check inherits the `PATH` of whatever shell started `yardd`.
A restart from a shell without the toolchain's directory has made every check fail with "command not found".

- A job and a check run with `[jobs] path` as their `PATH`, behind the directory of the `yard` build the runner runs (t-1105), and with `check_env`, and inherit neither from `yardd`'s own environment.
  On a worker host the worker's file gives both.
- `yard doctor` runs each repo's `check` program lookup against that `PATH` and names a program it cannot find.
- These stay kept settings: they decide what is executed.

## Worker files

A worker's file (`worker.toml`) holds what is true of one host: where `yardd` is, its paths, its ceilings, its guards, its `check_env`.
They are kept settings of that host.
The worker rereads its two ceilings on a signal (worker.md); every other key takes a restart of the worker, which running jobs outlive.
`yard settings` prints, per connected host, the worker's version and ceilings as it registered them, so what a host runs with is read in one place.

| Key | Where it is described |
|---|---|
| `test_slots`, `test_slot_threads` | `[hosts.<name>]` only, for any host, a worker's too: ci-throughput.md section 5 and worker.md section 6. A host with `test_slots = 0` (default) does not split its checks |
| `ci_released` | `[hosts.<name>]` only, for any host, a worker's too: worker.md section 6a. The most tickets waiting on GitHub's checks without a lane; default half the lane cap in effect, 0 for none |
| `role_sessions` | `[hosts.<name>]` only, for any host, a worker's too: role-machines.md section 8. The most role sessions running on the host at once; default no cap. Only new work of a role with a `hosts` list obeys it |
| `test_threads` | worker.md section 6c: the `RUST_TEST_THREADS` each model job on the host gets, default 4, 0 for none. A host in `yardd` sets it in `[hosts.<name>]`. `yard settings` shows it per host beside the ceilings; until that command exists, `yard status` does |

## Pause outlives a restart

`yard pause` is stored: the pause, its reason, who and since are kept in the store, and a start reads them.
A restarted `yardd` therefore stays paused until `yard resume`; it does not launch again with no one having said so.

## A pause for one repo

`yard pause --repo <owner/name> --reason <text>` pauses launching for one repo, and `yard resume --repo <owner/name>` lifts it, so one repo can back out (move.md) while yard's other repos go on.

- A repo's pause holds what the global pause holds, for that repo only: new job launches for its tickets (build, fix, review, verify, check) and its issue import.
  A job already running finishes, and the next job of a pass already admitted (a check after its build) is held at its launch until the resume.
  The launch checks the pause again after a build-slot wait, before starting; a paused repo's job-slot waiter does not reserve a slot from another repo during its retry delay.
  Role activations are not per repo and are not held.
- The two pauses are independent.
  `yard resume` with no `--repo` lifts only the global pause; `yard resume --repo X` lifts X's pause whether or not the global one holds, and the global one still holds after it.
- Pausing a repo already paused replaces its reason and actor and keeps its since.
- `--repo` must name a configured repo; anything else is refused with an error naming the configured repos.
- It is stored like the global pause (`repo_pauses`: repo, who, reason, since), so it outlives a restart.
- `yard status` lists each paused repo with actor, age and reason, and its JSON has `paused_repos[]`.
  The `action` post names the repo: "Paused launching for <repo>: <reason>" and "Resumed launching for <repo>".
- `GET /api/system` gains a read-only `paused_repos[]` (`repo`, `by`, `since`, `reason`).
  The console and app have no control for it; their pause, health dot and Resume button stay global.
- A held ticket's wait row reads `paused`, and its refusal names the repo and the `yard resume --repo` that lifts it.

Rejected: a repo's resume that also lifts the global pause, or a global resume that lifts every repo's.
Backing one repo out and pausing all of yard are separate decisions by possibly different people; neither should undo the other.

## The other program's list

Yard starts every harness itself (harness.md (The harness layer)), and which harness serves which model is `[harness.<name>]` in the file.

Rejected: a key that carries a ruling per model, passed by `yardd`.
It is code for another program's guard, which yard no longer runs.

## Later

- A timeout per step, and idle windows for a job that has stopped producing output; today one `job_timeout_secs` covers every model job.
- A typed setting for a host's build parallelism.
  Today it is a `check_env` entry in the worker's file, which is kept because it is an environment.

## Not verified

| Claim | How it is checked |
|---|---|
| Every component can read the config in force at each use with no lock held across a job or a network call | The build of `yard config reload` (#266) first lists every copy taken at start (the read found eight); it stops and says so if one cannot be changed |
| A check inherits `PATH` from `yardd`'s environment today, and `[jobs] path` does not fully replace it | Reported by the operator from a failed restart on 2026-12-04; the build of the check's environment (#268) reads the code first |
| The numbers left in code all fit one of the four classes | The ticket that moves the limits out of the code (#265) lists each remaining constant with its class in its pull request; one that fits none becomes a key or a finding |

## Contract changes

| Where | Change |
|---|---|
| contracts.md Rules | The rule's paragraph and the four classes |
| contracts.md Config | `[[models.pool]]`; `[limits]` (`pass_errors`, `no_progress`, `merge_refusals`, `spend_factor`, `saved_work_days`, `git_timeout_secs`, `github_timeout_secs`); `[console] stuck_minutes`; a key in force is the set value, else the file's |
| `src/conductor/event.rs` | `setting.changed`, `setting.ignored`, `config.reloaded` |
| contracts.md CLI | `yard set`, `yard settings`, `yard config reload` |
| identities.md section 1 | Rows: `set`, `settings` for roles and admin; `config reload` for admin |
