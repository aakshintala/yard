# Design: identities and tokens

Status: draft 3, 2026-12-02. Makes spec 4.6 ("the owner signs in with a passkey; each role and each lane gets its own token; lanes run as their own Unix user") buildable. Items marked UNVERIFIED are claims nobody has checked.

## 0. Where we are and the one rule

Today the socket is trusted: anyone who can open it (mode 0660) is believed, and `--by`, `--holder` and the future `--from` are text the caller types. Every lane job, check and conductor pass on the box runs as `yardd`'s own Unix user, so a build script in a check can read the store and both App keys.

The rule this design adds: **yardd decides who is asking, from a credential, never from an argument.** Every request resolves to one actor before it runs. The actor is written into every record the request makes.

## 1. Identities

| Identity | Name in records | Who holds it | Proves itself with | Transport |
|---|---|---|---|---|
| Owner | `owner` | The owner, on the phone or Mac | A passkey (section 4) | Console (network) only |
| Admin | `admin` | Whoever runs as `yardd`'s Unix user: the owner over SSH with `sudo -u yard` | Socket peer uid equal to `yardd`'s own uid | Socket only |
| Role | The bare role name: `surveyor`, `coordinator` | The role's session on the box | Role token with identity `role:<name>`, bound to the role's Unix uid | Socket only |
| Lane | `lane:t-123` | Every job and the lane agent of one ticket's lane | Lane token, valid only while the lane's claim lives | Socket on the box; network from the Mac |
| Lane-host worker | `worker:<host>` | The yard worker process on one lane host (spec 4.9) | Worker token | Socket on the box; network from the Mac |
| Review worker | `worker:review` | The process on the box that asks its runner for review and verify jobs and records the results (ticket 6) | Worker token with the `review` scope | Socket |

Admin is the owner reached through SSH. It is not a new trust: the `yard` uid can read the store file anyway, so it is already owner-equivalent. It also means every process `yardd` starts is admin, so `enforce = "on"` is refused while `yardd` still runs jobs or checks as its own children (section 6). Admin can do everything the CLI does except record an owner answer; an owner answer needs the passkey, so the record says which channel made it.

Rejected: one token per host shared by its lanes (a lane could then post as any other lane on its host, and close-time revocation would hit them all). Rejected: identity from peer uid alone (three roles share one uid, and every lane shares one).

### Keep-list names

The keep list has these names and no others. `--keep-list` refuses any other name. Whether an owner answer approves an item is decided in one place, `approves(subject, item)`.

- `credentials`: credentials, tokens, Keychain, sudo on the Mac, logins and hardware.
- `spend`: spend beyond the subscriptions already paid for.
- `deletion`: deleting data that cannot be recovered.
- `permissions`: widening a permission: allow rules, guard or classifier changes, workflow `permissions:`.
- `merge_override`: merging past red CI, an admin or break-glass merge, bypassing a fence or guard switch.
- `user_visible`: a change to what a user sees that no doc, ADR or ruling settles.
- `persistent`: installing anything that keeps running after the session ends.
- `owner_rules`: the owner's own rules: the delegation section, questions and settings.

### Commands by identity

`own` means the ticket the lane token was issued for. `held` means a ticket whose live claim is held by `run@<host>` for the worker's own host. Blank means refused. Every command below is refused over the network for role and admin identities, because their tokens are socket-only.

| Command | Owner (console) | Admin | Surveyor | Flywheel | Switchyard | Lane | Worker | Review worker |
|---|---|---|---|---|---|---|---|---|
| `ticket show`, `list`, `ready`, `events`, `status` | yes | yes | yes | yes | yes | yes | yes | yes |
| `ticket new` | | yes | yes | yes | yes | yes | yes (flake and host tickets) | |
| `ticket close` | | yes | yes | yes | yes | | held (after merge only) | |
| `ticket tier` | | yes | yes | yes | yes | | | |
| `ticket edit` (descriptions.md D3) | | yes | yes, any ticket | yes, any ticket | yes, any ticket | | | |
| `ticket priority`, `ticket new --priority` (order.md) | yes | yes | yes | yes | yes | | | |
| `ticket fixes-main`, `ticket new --fixes-main` (order.md) | yes | yes | yes | yes | yes | | | |
| `ticket block`, `unblock` | | yes | yes | yes | yes | | | |
| `ticket mark` | | yes | yes | yes | yes | | | |
| `note` (parks.md) | | yes | yes | yes | yes | | | |
| `park move` | yes, with passkey | yes | yes | yes | yes | | | |
| `park bundle` (parks.md 3b) | | any `workflow_edit` park whose taker's role shares `yardd`'s uid (section 5); otherwise the owner's park | the park's taker | the park's taker | the park's taker | | | |
| `unpark --ruling`, `--body`, `--ci-job`, `--waive-proof` | | yes | yes | yes | yes | | | |
| `unpark --model` (models.md) | | yes | yes | yes | yes | | | |
| `job cancel` | | yes | yes | yes | yes | | | |
| `job retool` (worker.md, section 9; `--why` required, a `report` to flywheel when another name runs it) | yes | yes | yes | yes | yes | | | |
| `job show` | yes | yes | yes | yes | yes | | | |
| `tools deploy` (worker.md, section 9; no grant) | | yes | yes | yes | yes | | | |
| `host forget` (worker.md) | | yes | yes | yes | yes | | | |
| `caps` (repos.md) | | yes | yes | yes | yes | | | |
| `settings` (settings.md) | | yes | yes | yes | yes | | | |
| `cache clear` (repos.md) | | yes | yes | yes | yes | | | |
| `set`, `settings` (settings.md) | | yes | yes | yes | yes | | | |
| `config reload` (settings.md) | | yes | | | | | | |
| `slot run` (repos.md) | | | | | | own, on its host | held | |
| `commitment add`, `done`, `drop` (roles.md) | | yes | own role | own role | own role | | | |
| `lesson add`, `rescope`, `retire` (roles.md) | | yes | own role | own role | own role | | | |
| `commitment list`, `lesson list` (roles.md) | yes | yes | yes | yes | yes | yes | yes | yes |
| `miss` (roles.md) | yes | yes | yes | yes | yes | | | |
| `claim` | | yes | | | | | holder `run@<host>` only | |
| `run` | | yes | yes | yes | yes | own | held | |
| `ack` | | yes | yes | yes | yes | | | |
| `ticket place` (pipeline.md, P7; `--decision` on the ticket required) | | yes | yes | yes | yes | | | |
| `pipeline check` (pipeline.md, P7; `pipeline show` is every identity's) | | yes | yes | yes | yes | | | |
| `unpark` | yes | yes | yes | yes | yes | own, park reason in {`job_failed`, `merge_conflict`, `ci_failed`, `head_moved`, `pass_failed`} | | |
| `unpark --note` (role decision) | | yes | yes | yes | yes | | | |
| `answer` (role decision) | | yes | yes | yes | yes | | | |
| `settle` | | yes | yes | yes | yes | | | |
| Owner answer (decision kind `owner`) | yes, with passkey | | | | | | | |
| `pause`, `resume` | yes, with passkey | yes | yes | yes | yes | | | |
| `post`, `read`, `wait` (board, stage 2) | note or answer, with passkey | yes | yes | yes | yes | `read` and `wait` only | | |
| `close` (a thread on the board) | yes | yes | yes | yes | yes | | | |
| Ratify a team decision (stage 2) | | | yes, not its own | yes, not its own | yes, not its own | | | |
| Append conductor events | | yes | | | | | held, not `review.done` or `verify.done` | `review.done`, `verify.done` for tickets yardd sent it |
| `gh-token` (agents App installation token) | | yes | with the `workflows` grant: a configured repo, with `workflows` (section 5) | the same | the same; held by default | own repo, `contents` read | any configured repo, conductor permission set | repo of a ticket yardd sent it, `contents` read |
| Restart a role, restart workers, stop a lane | yes, with passkey (console buttons) | yes (CLI) | yes (CLI) | yes (CLI) | yes (CLI) | | | |
| `token issue`, `list`, `revoke`; `owner enroll`; `review trust-on` | | yes | | | | | | |
| Post the `yard/review` status | Nobody asks for it: `yardd` posts it from records whose actor is `worker:review` (section 5) |||||||

Commands this design adds (`token`, `gh-token`, `credential`, `owner`, `review trust-on`) enforce their rows under every `enforce` value. Only commands that exist today get the `warn` period.

The unpark list leaves out `round_limit`, `spend.stopped`, `questions` and `surveyor`: those are brakes or role decisions, and a lane lifting them would defeat them.

Roles are team mates who run the factory. A role may do everything except what is kept for the owner, so the three role columns are one permission set, `role`, and every configured role holds all of it:
- Every configured role gets a token with identity `role:<name>`, and a role named only in the config (such as `coordinator`) holds what `surveyor` holds.
- A host's ceiling is not a role's: a role raises or lowers a host's lane and build caps, and the effective cap is never above the `capacity` in the worker's own file (worker.md section 6). On a host short of memory or disk that file is the bound that keeps a raised cap from taking the host down, so a ceiling the owner has stated for a host is written there when the host is set up. A host with no worker (worker.md: `yardd`'s own host, in process) has no such file: its ceiling is `[hosts.<name>] lanes` and `builds` in the config, which no role edits, and a role's cap takes effect only at or below them.
- No role command destroys work that cannot be got back. Closing a ticket with no merge used to: the close now keeps the worktree's state, uncommitted work included, for 30 days (ticket 17).
- Undoing another role's act says so. `yard resume` of a pause another role set, and stopping a job (`yard job stop`, which the table's `job cancel` row and parks.md name `job cancel`), take a required `--why`; the role that paused, or the role that takes the `stopped` park (flywheel unless a `parks` list holds `stopped`, parks.md), gets a `report` with it. The act is not refused: the reason and the report are what keep two roles from working against each other unseen. A pause stays its setter's: a second `yard pause` from another name is refused and changes neither the pauser nor the reason, so a bare `resume` cannot lift what the owner or another role set by pausing over it first.
- No command is split between roles. Which role is asked first is a separate thing: a park names its taker (parks.md section 2), a stream has its keeper, a new thread goes to the triage role. Those say who is expected to act, and any role may act.
- What a role does not hold is what is kept for the owner: issuing and revoking tokens, enrolling a passkey, `review trust-on`, the App keys, a token that can push workflow files (below), a role's `max_tokens_per_day`, the config file, the authority file and the `## May decide` section of a role's charter (the rest changes by a ratified team decision, roles.md section 1), and making a guard allow more (a guard is whatever refuses an agent's command: a harness's permission rules, its classifier, a hook or fence script). Making a guard refuse more is a role's.
- A guard that refuses wrongly does not stop the work. When a job is refused a command that is not kept for the owner, a role may rule the refusal false, and once a second role has ratified that decision the job runs the same command once more, or a role does it for the job from outside the lane's worktree, and the record says so (ticket 18). When the role is refused as well, it goes to the owner. The guard itself is not edited, and a command kept for the owner is never overridden. A setting the owner made by hand (a priority set in the console, a thread the owner started) is changed only by the owner; a role that wants it changed asks.
- A lane sets no ticket's priority, under every `enforce` value: yardd refuses a lane token's `ticket priority` and `ticket new --priority` whatever `--by` it types, and the store refuses a `--by` naming a lane. A level `owner` set is changed only by `owner`; a role's change is refused, naming `owner` (order.md, section 2). Nor does a lane set or clear the `fixes_main` mark: `ticket fixes-main` and `ticket new --fixes-main` from a lane token are refused the same way (order.md, section 4).
- `own role` in a cell means the role acts on its own rows only: a role's commitments and lessons are its own memory, and another role asks it by a post. It is not a permission kept from anyone.
- Lanes, workers and the review worker are not roles. Their columns are unchanged.
- No row releases a claim by hand. A ticket's claim is a lease: when its holder dies the lease runs out and the next claim replaces it (contracts.md, Store). Per-ticket file claims are cut (spec section 6), so there is none to leak.
- A post sent with `--direct` carries the sender's own identity from its token, as every post does; the flag changes delivery, not the sender, so it needs no row.
- A lane posts nothing to the board. It asks through its job's result, which parks (parks.md section 3), so the board's refusal of a sender `lane:t-<n>` is the intended rule and the `post` row's Lane cell is read as `read` and `wait` only.
- `workflows` is the one grant: a `gh-token` that carries the `workflows` permission (section 5). It is a wider credential, so who holds it is the owner's to set, in `[roles.<name>] may`. Switchyard holds it by default. Any other name in `may` or `may_not` fails the config load.

Rejected: keeping the grants `close`, `tier`, `block`, `run`, `pause`, `settle`, `models`, `cancel`, `caps`, `caps_lower` and `cache`, which gave each command to the one or two roles whose work it usually is. In use the split made a role with the problem in front of it wait for another role to run one command, and three designs told a role to run a command its grant refused. Every use is recorded with its actor, which is what bounds it.

Settled by D-55-1:
1. Records, `--by` and the board carry the bare role name; `role:<name>` is the token's identity only. A token row that carries a bare built-in name is read as `role:<name>`; nothing is reissued.
2. `may` adds to a built-in's defaults and `may_not = [...]` takes a default away. A `may` line never removes a grant by leaving it out. (Since section 1's change, `workflows` is the only grant.)
3. Superseded by section 1 for every grant but `workflows`: the grant names were `close`, `tier`, `block`, `run`, `pause`, `settle`, `models`, `workflows`, `cancel` (`job cancel`), `caps`, `caps_lower` and `cache` (`cache clear`). Defaults: surveyor `close`, `tier`, `block`, `settle`; flywheel `tier`, `block`, `run`, `pause`, `models`, `cancel`, `caps`, `cache`; switchyard `models`, `workflows`, `cancel`, `caps_lower`, `cache`. Any other name is a config error. A grant whose command is not built yet loads and is checked by nothing.
4. `token issue` for `role:<name>` is refused when `<name>` is not a built-in and the config has no `[roles.<name>]`. A live token whose role has left the config is refused as `unauthorized`. The config file is admin's, so adding a grant is the owner's step. Rejected: `rights = "<existing role>"`, which copies a column whose meaning is one role's name. Rejected: a full permission list per role in config; a list of every row invites a role section that silently lacks `post`.

## 2. Tokens

### Format and storage

- A token is `yard_<kind>_<base32 of 32 random bytes>`, `kind` one of `role`, `lane`, `worker`. The prefix lets leak-scan find one.
- `yardd` prints a token once, at issue. The store keeps only SHA-256 of it. A slow hash adds nothing for 256 random bits.
- Table `tokens` (migration `0012_tokens.sql`):

| Column | Meaning |
|---|---|
| `id` | Row id |
| `identity` | `role:surveyor`, `lane:t-123`, `worker:mac`, `worker:review` |
| `hash` | SHA-256 of the token, unique |
| `scope` | JSON: `{"review": true}` for the review worker; empty otherwise. Permissions come from the identity and the table above, not from per-token lists |
| `bind_uid` | Unix uid the token is accepted from over the socket; NULL accepts any uid. Set for role tokens; a role token is refused over the network |
| `ticket_id`, `claim_gen` | Lane tokens only: the claim it was issued under |
| `created_at`, `expires_at` | Unix ms; `expires_at` NULL for lane tokens (the claim bounds them) |
| `revoked_at`, `revoked_by` | Set by revocation |
| `last_used_at`, `last_used_from` | `socket:<uid>` or `net:<address>` |

- `claims` gains `gen`: a number taken from a store-wide counter in the claim's own transaction and never reused, even after the claim is released. `claimed_at` cannot serve: it is the clock in milliseconds, so a claim released and taken again in the same millisecond gets the same value.
- `tokens` is mutable. Issue and revoke are also appended to a new append-only `audit` table (`seq`, `actor`, `action`, `subject`, `at`), since `events` is per ticket.

### Issue, scope, expiry, revocation

- Role tokens: `yard token issue --identity role:surveyor --bind-uid <uid> --expires-days 90`, run as admin. The owner puts the printed token in the role user's token file (mode 0600).
- Worker tokens: `yard token issue --identity worker:<host> --expires-days 30`. The worker calls `yard token rotate` when less than 7 days remain; rotate stores the new token with `replaces` naming the caller's token and leaves the old one live, so a lost reply loses nothing. The new token's first use revokes the old one in the same transaction. A rotate revokes any earlier unused replacement, so at most one unused replacement is live (#98).
- Lane tokens: issued by `yardd` only, never by a command (section 2, "A lane's token").
- Every request looks up the hash. Missing, expired or revoked is `unauthorized`, with no detail about which. There is no cache, so revocation is immediate.
- `yard token revoke <id>`, `yard token revoke --identity <name>` (every live token of that identity) or `yard token revoke --all`. `yard token list` shows live tokens with `last_used_at` and `last_used_from`, never a hash.
- Default lifetimes are config keys: `[identity] role_token_days = 90`, `worker_token_days = 30`.

### How the CLI sends it

- `Request` (the socket's JSON line) gains `token: Option<String>`. Over the network the token is the `Authorization: Bearer` header and the body is the same `Request` without it.
- The CLI reads the token from `YARD_TOKEN`, else from `[client] token_file`. It sends no token when it has none; the admin path needs none.
- `yardd` reads the socket peer's uid (`SO_PEERCRED` on Linux, `getpeereid` on macOS). Peer uid equal to its own uid is `admin`. Otherwise the token decides, and a token with `bind_uid` must match the peer uid. No token from another uid is the actor `uid:<n>`, which no rule counts.

### A lane's token: launch to close

1. At each job's launch, once the start is past the spend brake, the build cap and the stop fence, `yardd` mints a lane token for `lane:t-123`, records `ticket_id` and the `gen` of the conductor's live claim, and sends it to the worker inside the launch order. The token's `scope` names the job's key: `yard job end` takes that job's key and no other, so a token kept from an earlier job ends no later one (pipeline.md, section 2). A lane token with no job in its scope, such as the one the conductor's git calls use, ends no job. A review, behaviour review or verify job gets a reviewer job's token in its place, identity `reviewer:t-123`, minted the same way and bound to the same claim, its scope naming the job: it permits `yard job end` on that one job and nothing else, under every `enforce` value, and dies when the job ends (pipeline.md, P4). The review worker's own token never reaches the job: the runner passes the launch's token alone.
2. The worker hands it to the runner (section 3), which puts it in the job's environment as `YARD_TOKEN` and nowhere else. Neither writes it to disk: the order file in the job dir is written without it. A failed check's rerun of its failing tests on the base branch is part of that check: the worker keeps the token in memory for it, so the rerun runs with the same `YARD_TOKEN`, and a check run launched with none has none, whatever `check_env` names. Only a check's token is kept, and only until the check ends; a model job's is never kept. A runner that restarts while a check runs has lost its token, which is never on disk: it starts no base run for that check, because a rerun with no token would fail to authenticate and could pass a base failure off as the lane's. The check fails marked `token_lost`, and the conductor runs it again once as a new job with a fresh token, whose base run starts as usual; a second token loss in a row on that head parks `job_failed` saying the token was lost (D-497-1). An unpark starts a new job with a new token.
3. A lane token is valid only while `claims` holds a live claim on its ticket with the same `gen`. So every way a lane ends kills it with no separate step to forget: `after_merge.done` and `yard ticket close` release the claim, and an expired lease or a new claim kills it, because a new claim always has a new `gen`.
4. `yard lane stop`, and the console's Stop, park the ticket with reason `stopped` and keep the claim, and revoke the lane's tokens in the same transaction (D-159-1). A request with a revoked token is refused at once, whatever the lease says: stop is the control for a lane that misbehaves, and a cancelled job's process, or one it spawned, can still hold its token. Rejected: leaving the token valid until the lease runs out.
5. A job started after a park, an unpark of a stop included, gets a fresh lane token under the same claim. The parked ticket keeps its claim (contracts: Service), so the token stays valid until the lease runs out or the lane ends.

### `--by`, `--holder` and `--from` stop being trusted text

- Every record's actor field (`by` in event payloads, `ratified_by`, a decision's author, a post's sender, a claim's holder) is filled by `yardd` from the actor.
- During migration `--by` stays accepted and must equal the actor's name; a mismatch is an error under `enforce = "on"` and a logged warning under `"warn"`. A later release removes `--by` from `ack`, `unpark`, `answer`, `settle`, `ticket close` and `ticket tier`.
- `yard post` is built without `--from`. The sender is the actor.
- Until then the socket refuses `post --from owner` and `post --from admin` from every peer, admin included, and `warn` logs a `--from` that is not the actor (#114). It refuses `close --by owner` and `close --by admin` the same way, and `owner` as the `--by` of `ack`, `unpark`, `adopt`, `answer`, `settle`, `ticket close` and `ticket tier` and the `--role` of `status` and `commitment add`, under every `enforce` value: a write as owner comes only from the console (#139). `yardd` is reserved the same way: it refuses `ticket new --by yardd`, since yardd files its own tickets in the store.
- `yard claim --holder` and `yard run --holder` are accepted only from admin. A worker's holder is always `run@<host>` for its own host.
- `ticket block --by` and `unblock --by` name a ticket, not an actor, and are unchanged.
- `--direct` opens the database file, which only the `yard` uid can read. Records it writes carry `by: "direct:<uid>"`.

## 3. Unix users and what protects what

### The box (Linux)

| User | Runs | Owns |
|---|---|---|
| `yard` | `yardd` | The store and its directory (0700), backups, the socket (0660, group `yard-clients`), its copy of each worker token (`hosts.<name>.worker_token`, 0600) |
| `yard-role-<name>`, one per role | That role | Its token file (0600) |
| `yard-worker` | The box's worker and its conductors | The worker token file (0400) |
| `yard-lane` | The runner: every job, check and git command in a worktree | Worktrees, per-lane temp, the lanes disk paths (0700) |
| `yard-review` | The review worker (ticket 6) | Its worker token file (0600) |
| `yard-review-run` | The review runner: every review and verify job | Review checkouts (0700) |
| root | systemd | The App key files (section 5) |

`deploy/INSTALL.md` section 10 owns the table of paths, owners and modes, since the install creates them; `yard check-perms` checks it. This table says who runs what, and where the two differ INSTALL.md holds (D-62-1).

- `yard-clients` holds the role users, `yard`, `yard-worker`, `yard-lane` and `yard-review`, so they can reach the socket and read the config (`yard`'s and `yard-lane`'s shells run `yard doctor` and the clone's credential helper; a unit's `SupplementaryGroups=` does not reach a `sudo` shell); the token still decides what each may do. `yard-review-run` is not in it.
- Today `yardd` runs checks and jobs as its own children, so they are admin. On the box they move to spec 4.9's worker, split in two units. The worker runs as `yard-worker`, holds the worker token, talks to `yardd` and drives the conductors. The runner runs as `yard-lane`, holds no token of its own, and on the worker's request starts jobs, checks and every git command in a worktree, with that lane's token in the environment. The worker never opens a worktree file; it reads results from the runner's replies. A lane on `yard-lane` can reach the runner, which only runs things as `yard-lane`, but not the worker's process or token file. `yardd` then starts no process that runs repo code.
- Rejected: one worker process as `yard-lane`. Every lane could then read the worker token from the worker's file or `/proc/<pid>/environ`, claim tickets for the host and get conductor-scoped GitHub tokens.
- Rejected: `yardd` or the worker starting jobs as `yard-lane` through a sudo rule. Worktrees then need shared group write and a forced umask between two uids, and git refuses a repo owned by another user without `safe.directory`. The runner avoids both: only `yard-lane` touches a worktree.
- The review worker has the same split. The worker runs as `yard-review`, holds the `worker:review` token, and is the only process that appends `review.done` and `verify.done`. The runner runs as `yard-review-run`, holds no yard token of its own (each job it runs gets only the reviewer job's token `yardd` minted for it, good for that job's `yard job end`), fetches the pushed commit into a checkout it owns, and runs the review and verify jobs. For the fetch the worker hands it a 1-hour `contents` read token for that one repo, in the git command's environment only. The worker binds each record to the ticket and head `yardd` sent; the runner's reply supplies only the verdict and findings for that job. It uses worker.md's `launch` and `finished` messages, registered with `scope.review`: `yardd` gives each review job it orders a nonce and the head, and writes the job's receipt only from the review worker's own answer that carries them (the amendment of 2026-12-06); a `gh-token` request by `worker:review` names its job and is granted only for the repo of a job with a receipt that has not ended: a job reserved but not sent, one sent with no answer, or one run on a lane host before `trust-on`, has none. The worker asks for that token on `yardd`'s socket (`socket` in its config), or by `url` where it is on another host. A review or verify job already running on a lane host when `trust-on` runs is stopped where it runs and sent again; the conductor routes each launch by the switch as it stands then, so a pass in progress needs no restart. The records are `review.done` and `verify.done` only. A review worker that is down or never connected is a down host: the conductor waits and the down alert fires; a failed job takes the normal retry, then a `job_failed` park.
- Rejected: review worker and its jobs on one uid. Repository code a verify job runs could read the worker token and append counting records for any ticket and head.
- Rejected: the review runner as `yard-lane`. Lanes could then edit review checkouts and running review jobs.
- One Unix user per role, created at the box install: `yard-role-<name>`, each owning its token file (0600) and logged in to the harnesses it uses. On one shared user, a role session that runs repository code could read the other roles' token files and ratify its own decision under another role's name. Rejected: one role user until ratification ships. The accounts are made once either way, and a later split moves each role's token, files and logins a second time.
- No role user has passwordless sudo, or it can become `yard` and every line above falls.

Lanes on a host share one user, `yard-lane`:
- Lanes can read and write each other's worktrees and read each other's lane tokens from `/proc/<pid>/environ`, so one lane can act as any other live lane on the host: post in its name, push its branch, unpark it, get a lane-scoped GitHub token for its repo. No lane can read the worker token, a role token or the review worker's token, which sit with other users.
- This is accepted: a borrowed lane token carries only the lane permission set, every request is recorded with the token's identity and address, and a push to another lane's branch shows in that lane's diff and goes through the review worker's review of the pushed commit.
- Rejected: a pool `yard-lane-1` to `yard-lane-<lane cap>`. It walls lanes off from each other, at the price of one set of harness logins per pool user, repeated each time the cap rises. Revisit after a cross-lane incident.

### The Mac, without a lane user

The Mac worker has the same worker and runner split as the box. Both run as the owner's own account. What protects the store, the App keys and the role tokens there is that none of them is on the Mac:
- The store is on the box; the Mac worker reaches it only through the API.
- The App keys are on the box only (section 5). The Mac worker gets 1-hour installation tokens from `yardd`.
- Role tokens are on the box only, bound to the role uid and refused over the network.
- What a Mac lane can reach: the worker token, other Mac lanes' worktrees and tokens, and everything the owner's account holds, including the owner's own GitHub login, which is an admin.

Mac lanes stay on the owner's account, narrowed by three rules that `yardd` enforces at claim:
- A host takes a ticket only when its worker config says so. The Mac's `worker.toml` sets `only_marked = true`, and such a host is offered only tickets carrying the mark `host:<name>` (`yard ticket mark <id> host:<name>`, role or admin). The Mac is for work that needs a Mac: a Mac-only bug, a Mac compatibility check.
- A host with `only_marked = true` is never offered a ticket whose text came from outside the team. A ticket records `outside: true` when its GitHub issue's author is not the owner, a yard App or a configured role, or when any comment folded into its brief (a ruling or plan comment) was not written by the owner, a yard App or a configured role (move.md section 3: a login not on the repo's `team_logins`, which holds the owner's, the yard Apps' and the roles'; a comment the brief does not carry is not read). Outside text is how a lane is talked into misusing the account it runs under.
- Git on the Mac uses tokens from `yardd` (worker.md section 3), so a lane's push comes from the agents App and needs nothing from the owner's GitHub login.

The `host:` mark (D-162-1):
- A ticket carries at most one `host:` mark. Marking again replaces it. `yard ticket mark <id> host --clear` removes it, as `not-harness` clears. Rejected: several hosts in one mark, which no document asks for.
- `ticket mark` refuses, and writes nothing, what it can know when the mark is set: a `<name>` that is not a configured host, a host that does not serve the ticket's repo, and an `outside` ticket marked for an `only_marked` host. Rejected: accepting an unknown name, which leaves a ticket that no host is ever offered.
- What can only be known later is recorded when the ticket is passed over at placement: the host is down, its caps are full, or the ticket became `outside` after it was marked. `yard ticket show` and `yard status` print that reason, for example "held for host <name>: down". A marked ticket that cannot be placed is never silent.
- The three rules bind every path that claims, an explicit `yard run` and an asked host included. A claim that breaks one is refused with the reason and writes nothing. Rejected: letting an explicit host through, which lets one command put a ticket with outside text on the owner's account.

The Mac worker is started by hand; no launchd unit is installed (worker.md section 7).

Rejected: a standard macOS user `yard-lane` with the runner in a LaunchDaemon. It puts the owner's files and GitHub login out of a lane's reach, but needs a second user, its harness logins, and an answer to whether a harness can read its Keychain login outside a desktop session, which nobody has tested. It becomes the design again if the Mac ever takes unmarked tickets or tickets with outside text.

## 4. The owner's passkey

The console is served by `yardd` on the tailnet over HTTPS (`tailscale serve` in front of `[console] listen`), which gives a stable origin for WebAuthn.

Enrol:
1. Admin runs `yard owner enroll --label phone`. It prints a one-time code valid for 10 minutes and stores its hash.
2. The owner opens the console's enrol page, types the code, and the browser runs `navigator.credentials.create` with `userVerification: "required"` and a resident key.
3. `yardd` verifies the attestation (format `none` is accepted; attestation adds nothing for one owner), then in one transaction marks the code used with `UPDATE ... WHERE used_at IS NULL AND expires_at > now` and stores the credential only if that update changed a row.

Sign in: a WebAuthn assertion against a fresh challenge, consumed the same way as a write's (step 3 below). Success sets a session cookie (`HttpOnly`, `Secure`, `SameSite=Strict`, `[console] session_days`, default 7). Reads need no session: the console is reachable only from the owner's tailnet, and every device on it is the owner's. Rejected: sign-in to read. It costs one prompt a week per device and protects against a device on the tailnet that is not the owner's, which this setup does not have; it becomes the design again if the tailnet is ever shared.

Writes come in two tiers. The signed tier is off unless `[console] signed_writes = true` (default `false`); with it off, the writes of the signed row need no assertion and the console never asks for the passkey after sign-in. They still take a one-use challenge bound to the action, so a press replayed or sent twice runs once. Why it is off is at the end of this section.

| Tier | Writes | Needs |
|---|---|---|
| Session | A reply, a note, closing a topic, and an answer to a question whose `keep_list` field is empty | A live session, and the `Host`, `Origin` and content-type checks of console-api.md |
| Signed | An answer to a question whose `keep_list` field names an item; `pause` and `resume`; each action button | A live session and a fresh assertion over that action, as below |

- A session write is recorded on the board with the session's credential label and `signed: false`; a signed one with `signed: true`.
- An owner answer counts as approval of a keep-list item when it is `signed: true`, when it is an answer in session that the owner has confirmed (section 4a), or when it is a console answer to a question with `keep_list` set, made while `signed_writes` is off. A role that asks for such an approval without setting `keep_list` gets an answer that does not count, so the flag cannot be left off to skip the prompt. `yard read --decisions` shows the field.
- `yard owner revoke <id>` ends that credential's sessions. `POST /auth/logout` ends the current one.
- Rejected: an assertion on every write. One device prompt per reply made the console slower to use than the SSH session it replaces. Rejected: session writes for every action. A script injected into the console page through text a model wrote could then approve a keep-list item while the owner is signed in; with tiers it can post a note or an ordinary answer, which the board shows, and nothing on the keep list.
- Why the signed tier is off by default. A fresh assertion proves the owner's device made one approval. That is worth a prompt per approval only where nothing else can write an owner answer. While `enforce` is not `on`, the roles' sessions run as the Unix user that owns the store, so a session that meant to forge an answer would write the database and never touch the console; Until then the prompt costs the owner a touch per approval and stops no session that means to forge. One case it does stop, and that turning it off leaves open: a session misled by text it read, driving a browser in which the owner is signed in to the console, can press an approval. The permission rules see a click on a page, not a write to the store. So the owner signs in to the console only from a browser or profile that no agent tool drives; yard cannot check this, and it is the owner's standing step (Owner's steps). Turning `signed_writes` on is a step of the migration (section 6), taken with `enforce = "on"` or left off, as the owner chooses then. Rejected: removing the signed tier's code; it is built and tested, and the switch is one setting. Rejected: one assertion covering several answers, or an assertion that unlocks approvals for some minutes; both keep a prompt whose protection is not there yet.
- The console renders every post body as text, never as HTML, and serves `Content-Security-Policy: default-src 'self'`, so the injected-script case needs a bug in the console's own code.

Each signed write:
1. The console sends the action. `yardd` stores a challenge: 32 random bytes, the SHA-256 of the canonical action JSON, the session, and an expiry 2 minutes out.
2. The browser asks for an assertion on that challenge with user verification.
3. `yardd` checks the signature with the stored key, the origin and RP id, UV set, the counter not going backwards (when the authenticator keeps one), and that the action sent with the assertion hashes to the stored one. Then, in one transaction, it consumes the challenge with `DELETE FROM webauthn_challenges WHERE challenge = ? AND expires_at > now RETURNING action_hash`, runs the action and records it on the board with the credential's label. Only the request whose delete returned the row runs the action; a concurrent second submission of the same assertion finds no row and is refused.

Stored, in migration `0013_owner_auth.sql`:
- `owner_credentials`: `id`, `credential_id`, `public_key` (COSE), `sign_count`, `label`, `created_at`, `last_used_at`, `revoked_at`.
- `owner_enrolments`: `code_hash`, `label`, `expires_at`, `used_at`.
- `console_sessions`: `hash` of the cookie value, `credential_id`, `created_at`, `expires_at`.
- `webauthn_challenges`: `challenge`, `action_hash` (NULL for sign-in), `session_hash`, `expires_at`.
Nothing in these tables is a secret: public keys, hashes and expired nonces. The nightly dump can carry them.

Recovery: a lost passkey is revoked with `yard owner revoke <id>` and replaced with `yard owner enroll`, both as admin over SSH.

Library: `webauthn-rs`. Rejected: hand-written WebAuthn verification; the CBOR, COSE and origin checks are where bugs hide.

Passkeys: one is enough, enrolled from the phone. A passkey kept in a synced store (a phone's cloud keychain, a password manager) is already on the owner's other devices and outlives the phone. A second can be enrolled at any time with another code. A lost passkey is recovered over SSH, as above.


## 4a. An answer given in a role's session

The owner often answers a role in that role's own session, not on the console. Under section 4 that answer could not be recorded as the owner's at all: the role could only record its own decision and quote the words. The record then says a role decided what the owner decided.

| Item | Rule |
|---|---|
| The record | A decision of kind `owner_session`: `yard answer --owner-said <text>` on a question, or `yard decision record --owner-said <text>` with a subject. `text` is the owner's words, quoted, with nothing added and kept as given, spaces included. A `--said-at` that is not a real calendar date is refused |
| The owner's note on a console unpark | An `owner` decision in the owner's own words, recorded by the console unpark write (console-api.md) at its tier, in a signed-in session; no role records it, so it is not one of the answers listed for the owner to check. A role's `yard unpark --note` stays a `role` decision, and `--owner-said` stays the only way a role records the owner |
| Who may write it | A role, with its own token, for what the owner said in that role's session. The decision carries the role as `recorded_by`. A lane, a worker and admin cannot |
| What may not be written | An answer another role or session relayed. The role that heard it records it; nobody else can. Yard cannot check where words were heard, so this is a standing rule in every role's charter, and `recorded_by` says who answers for the record |
| What it counts for | Everything an owner answer counts for. For a keep-list item it counts once the owner has confirmed it ("A record has a life", below). It is shown everywhere as "owner, in session, recorded by <role>", never as a signed answer, and `yard read --decisions` gives the kind |
| The owner sees each one | `yardd` writes a `report` post to the owner for every such record, with the decision's id and the quoted text. A report opens no topic and makes no one owe, so a record never shows as needing the owner. The console lists the last 30 days of them with "Not what I said" (console-api.md ticket 19). A retraction sends an `alert` from `yardd` to the recording role, with the id and the text, which starts it |
| Retracting | "Not what I said" is a session write. It appends `decision.retracted` with the owner as actor; the decision no longer counts from then, a ticket it unparked is parked again with reason `questions` when it has not merged, and the recording role is told. What was already done under it is not undone: the note says what that was. `decision.retracted` annotates the record like `park.moved`: a park before it stays the ticket's last record, so a parked ticket's answer is still taken |
| The latest answer holds | A console answer and one recorded in session carry the same weight. Where two disagree on a subject, the one the owner gave later holds, whichever way it came: console, in session, or the owner's note on a console unpark. "Later" is by when the owner said it, not when it was recorded: each record carries that time (`--said-at`, by default the time of recording) with the exact words. Not decided: whether, with `[console] signed_writes` on, a signed answer should hold over a later one in session. It is decided when that setting is turned on; until then the later answer holds there too. The brief, the resolution and a bare unpark's ruling carry only the answer that holds: when a console answer replaced one in session, the console answer is carried in its place. `yard read --decisions` marks every answer, console or in session, `holds` or `replaced` |
| Changing an answer | The owner says so, on the console or in any role's session; that session records it and it holds from then. An answer closes its topic, so on the console the change is a note to the role that asked, or an answer to its next question |
| Subject | What two answers must share to disagree: a ticket or a topic. A console answer's subject is its topic, and the ticket the question names where it names one. A record in session names its subject with `--ticket <id>` or `--topic <post>`, or is an answer on a question and takes that question's |
| Read before acting | A role reads `yard read --decisions --ticket <id>` or `--topic <post>` just before it acts on an owner answer, not only when it first got it. That read prints every owner answer on the subject, whoever asked the question and whichever role recorded it, so a reversal the owner gave another role stops this one acting on the older answer. Until that read exists, `yard read --for <name> --decisions` also lists the answers in session on a ticket `<name>` asked about or recorded a decision on. A standing rule in every role's charter |

### A record has a life, and reaches the role that acts

Three things went wrong with answers given in session before this section. An answer given to one role was relayed to the role that had to act, which could not treat a relay as approval and asked the owner again. A record, once written, counted for ever: "lift it" for one job reads a month later as a standing permission. And a record is one role's account of the owner: a role asked to act on a keep-list item cannot tell a quote from a misreading, and the owner's retraction comes after the action.

What a record holds:

| Flag on `yard decision record --owner-said` | Rule |
|---|---|
| `--asked <text>` | Required. The question the owner was answering, or what was on the table, in the words used. "Lift it" means nothing without it |
| `--covers <text>` | Required. The action, its target (a ticket, a pull request, a host, a setting and its new value) and any bound the owner gave ("for this project's lanes only"). The role that acts does this and nothing wider |
| `--life once\|until:<time>\|standing` | Required; there is no default, so the role chooses each time. `<time>` is as `--said-at` takes it (RFC 3339 with an offset, or Unix milliseconds) and is refused when past |
| `--ends-when <text>` | With `standing` only. An event `yardd` cannot see ("the new host is in service") |
| `--keep-list <item>` | Names the keep-list item the answer approves. A record without it approves no keep-list item |
| `--for <role>` | Repeatable. Each role that must act |
| `--ticket <id>`, `--topic <post>` or `--title <text>` | The subject. `--title` opens a topic for a record about no ticket |

`yard answer --owner-said`, an answer on a question, takes none of these: the question is what was asked, its ticket or topic bounds it, and its `keep_list` field is the item. Its record is `once`. `yardd` fills `asked` from the question (the job's question for a `question` park, the open question posts on the ticket for a `questions` park, the named post or its topic's root with `--topic`) and `covers` with "the answer to that question, for <ticket> only", so `yard read --decisions` shows both. An answer to a question with `keep_list` set is `pending`, whether the question is a topic's root or a post inside it.

| Item | Rule |
|---|---|
| `once` | Covers one decision on one subject, which several actions may carry out (a ruling, an edit, a merge). Each role that acted runs `yard decision use <id> --did <text>` when it has finished; the record is `used` when every `--for` role has, or, with no `--for`, at the first. A `once` record on a ticket is `expired` when the ticket closes. One on a topic is `expired` when not used within `[owner] once_days` (7; a kept setting, settings.md), and the role asks again |
| `until` | Holds to its time, then is `expired` |
| `standing` | Holds until it is ended, replaced or retracted. Written only when the owner's words state a rule ("always", "from now on", "the rule is"); a role in doubt writes `once`. A standing rule in every role's charter |
| Ending one | `yard decision end <id> --why <text>`, by any role: the `--ends-when` event happened, or the owner said so. Ending narrows what is approved, so any role may. It says the answer was right and is over. `use` needs a record that holds; `end` takes one that holds or is replaced. Both refuse a `pending` record and every other state, naming the state |
| A keep-list item waits for the owner | A record with `--keep-list`, and an answer in session to a question with `keep_list` set, is `pending` until the owner confirms it on the console, which shows the question, the words, what it covers, its life and who recorded it. Confirming is a write of the tier section 4 gives an answer to a keep-list question. A `pending` record approves nothing; one not confirmed within `once_days` is `expired`, and so is one whose life ends first (an `until` time passes, its ticket closes): the life's end is read before the wait, so an expired record cannot be confirmed. So no keep-list action runs on a role's account of the owner alone, and the owner is asked once, in one place, whichever roles act |
| Said back | The command prints the record. For a life other than `once` the role says the life to the owner in the same session when it records, so a wrong one is corrected there. A standing rule in every role's charter |
| The role that acts | `yardd` posts each `--for` role an `alert` with the id, the question, the words, what it covers and the life: when the record is written, or, for a `pending` one, when it is confirmed. An alert is a post: it starts the role's activation, and a role running as a session gets it at its next `yard wait` |
| No second ask | A role does not ask the owner to confirm an action that a record which holds plainly covers: it acts and names the record's id. A standing rule in every role's charter |
| Plainly covers | The record names the action, its target and any bound, and the role's action is inside all three. An action reached by likeness ("they approved X, and Y is the same kind") is not covered. For a keep-list item the record names that item and is confirmed. The role still asks, with one question on the record's topic that says what is open, when: its action differs from what the record covers, even by doing less; the target has changed since the answer (a head moved, a host was replaced); two records that hold disagree; or the action cannot be undone and the record does not say so |
| A relay | A statement another role relayed, with no record, is information only, as before |
| What holds | Of the owner's answers on a subject that hold, the latest holds, by when the owner said it. A record that is `pending`, `used`, `expired`, `ended` or `retracted` does not hold: it is in no brief and approves nothing. When a `once` record stops holding, an earlier `standing` one on the subject holds again |
| Expiry | Decided at each read, by the time or the ticket's state; there is no timer. `once_days` counts from when the record was written, not from `--said-at`. A record that stops holding by use, expiry or ending parks nothing: only a retraction parks a ticket again |
| Nothing is edited | A record is never changed. `decision.used` (with the role and `--did`), `decision.ended` and `decision.confirmed` are events appended to it, so each keep-list action is traced to the owner's words |
| Reading | `yard read --decisions` prints, for each record, what was asked, the words, what it covers, the life and the state: `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted` |
| What the owner sees | Records that are `pending` show as needing the owner, with "Confirm" and "Not what I said". The console's list of recorded answers (console-api.md ticket 19) shows every record that holds, whatever its age, and the last 30 days of the others. A record that holds has "Not what I said" and "End". "End" is a session write |

The standing rules this section puts in every role's charter, under `## Standing rules`, as one text:

- Read before acting: just before acting on an owner answer, read `yard read --decisions --ticket <id>` or `--topic <post>`.
- Record `--life standing` only when the owner's words state a rule ("always", "from now on", "the rule is"); in doubt, `once`.
- When the life is not `once`, say it back to the owner in the same session when you record it.
- Do not ask the owner again about an action that a record which holds plainly covers: act and name the record's id.
- A record plainly covers an action when it names the action, its target and any bound, and the action is inside all three; for a keep-list item it names that item and is confirmed. Ask instead when the action differs from what it covers, the target has changed, two records that hold disagree, or the action cannot be undone and the record does not say so.

Rejected: a life by default, short or long. The roles' own experience splits: most answers are for one decision, and the ones that matter most a week later were rules. A required flag makes the role choose. Rejected: `yardd` ending a `standing` record after a number of days. A rule the owner gave must not lapse silently; the console lists what holds, with its age. Rejected: a keep-list record that counts at once, with the retraction as the check. Two of three roles asked said they would not act on one, and they are right: the check comes after the action. Rejected: a pointer into the session's transcript as proof, for the acting role to read. Not every harness keeps one that another role can open, and the owner's press is stronger. Rejected: voiding a record when its target changes. `yardd` cannot see most targets; the role that acts checks.

A rule outside yard that tells a session never to act on an approval another session relayed stays as it is: a confirmed record is the owner's own press, not a relay. Where such a rule names its exceptions, adding yard's records to them is the owner's step.

What this gives up. A session's record can replace a console answer, a keep-list approval included, and can widen it as well as withdraw it. A signed answer proves the owner's device made it. An answer in session proves only that a role's token wrote it, so a role that misreads the owner, or a session that is taken over, can put words in the record as the owner's, for a keep-list item too. The note for each record, and the retraction, are what stand against that; they act after the fact.

Rejected: answers only through the console. It moves the owner to another tool in the middle of a conversation for every answer. Rejected: leaving keep-list items out. The answers given in session are often exactly those; they count when the owner has confirmed the record, with one press.

## 5. The two GitHub App keys

- On the box both PEM files sit in a root-owned directory, mode 0400. The `yardd` unit loads them with systemd's `LoadCredential=agents.pem:<path>` and `LoadCredential=reviewer.pem:<path>`. systemd copies them to a directory only the running service can read. A shell as `yard` cannot read the source files.
- Config: `[github.agents] key_credential = "agents.pem"` (and the same for `reviewer`), read from `$CREDENTIALS_DIRECTORY`. It replaces `key_path` on the box; `key_path` stays for tests and the scratch setup.
- `yardd` keeps the key in memory only while signing a JWT, as today.
- Agents App tokens reach the conductor and lanes through `yard gh-token --repo owner/name`, which returns a 1-hour installation token limited to that repo and to the caller's permission set:
  - conductor (worker): `contents`, `pull_requests`, `issues` and `actions` write; `checks` and `statuses` read.
  - lane: `contents` read, for its ticket's repo. A job fetches; it does not push, open a PR or comment. The conductor does every GitHub write (contracts.md), so repo code running in a job holds nothing that can write to GitHub.
  - review worker: `contents` read, for the repo of a ticket `yardd` sent it.
  - neither: `administration`, `workflows`, `statuses` write.
  - admin: any configured repo, the conductor's permission set, never `workflows` (D-61-1).
- `yard gh-token` prints the bare token; with `--json` it prints `{token, expires_at}`. The socket and HTTP command answers that JSON. `expires_at` is the ISO 8601 UTC string GitHub gives (D-61-1).
- `worker:review` gets `gh-token` only once review trust is on, only for the repo of a review, behaviour review or verify job `yardd` launched on it, and only after the review worker's receipt for that job is recorded (ticket 6; D-61-1, and the amendment of 2026-12-06). A job that is reserved but not sent, or that ran in a lane before `trust-on`, gets no token.
- The config load does not read a `key_credential`. `yardd` reads it at startup and refuses to start when `$CREDENTIALS_DIRECTORY` is unset or the file is missing. `yard doctor` asks `yardd` which keys it loaded; with `yardd` down it says it cannot check and that systemd loads the key (D-61-1).
- `yard credential` is a git credential helper that calls `gh-token` for the remote's repo, so a long lane never holds a stale token. It reaches `yardd` by what its environment and config give it: the network API when `YARD_URL` or `[client] url` is set (ticket 7), the socket otherwise. The token it presents decides what it gets back: the lane's token gets `contents` read, the worker's own token gets the conductor's set. Git sends a helper no URL path by default, so the worker sets `credential.https://github.com.helper = !yard credential` and `credential.https://github.com.useHttpPath = true` in each worktree, a reused one included. Until ticket 7, a local job reaches `yardd` only by the socket and a check's environment is clean, so the launch puts the config on the command line, and names the `yard` binary it is running by absolute path, since a check's `PATH` need not hold yard's directory: `!'<yard>' --config '<yard.toml>' credential`. An empty `helper =` comes first, on purpose: it drops any helper configured earlier, so a stale one cannot hand a lane a long-lived token. The helper answers only `protocol=https`, `host=github.com` and a `path` of `<owner>/<name>` or `<owner>/<name>.git` naming a configured repo; for anything else it prints nothing, so git falls through and gets no token. `gh` gets `GH_TOKEN="$(yard gh-token --repo owner/name)"`.
- No git process that holds a token that can write runs in a repository a job could have written. A job can plant a hook, a filter, an `fsmonitor` command, a `credential.helper` or a rewritten remote URL in its worktree's git config, and git would run it with whatever is in the environment. A worktree shares its clone's git directory, so what a job plants there is the clone's config and hooks too: the clone a lane's worktree hangs off counts as written by the job. So every git command in a lane's worktree or in that clone, the conductor's included, runs with the lane's token and no other; that token reads and cannot push. Every write to GitHub through git, the push of a commit and the deletion of a branch, is made from a bare repository per repo that the worker owns and no job's user can write: the commit to push crosses from the worktree as a bundle file (`git bundle create`, run in the worktree with no write token), the worker fetches it from the bundle into its own repository, and pushes by refspec from there with its own token. A bundle is data: fetching from one runs nothing of the lane's. This binds from migration step 5; before it, jobs and `yardd` share a user and a job can already read the store. Rejected: turning off hooks and `fsmonitor` with `-c` on each command; the list of settings that run a program is long and grows with git. Rejected: pushing from the worktree with a token good for one push; the planted program gets that token and pushes what it likes to the branch.
- The reviewer key never leaves `yardd` and has no command. `yardd` posts `yard/review` on a commit when the store shows the reviews on that ticket recorded on that exact head with no open finding, counting only `review.done` and `verify.done` records whose actor is `worker:review` and whose job has a receipt for that head (the amendment of 2026-12-06). The actor is resolved from the review worker's token, which only `yard-review` holds; no job, lane or lane-host worker can read it (section 3). This rule and the review worker land together (ticket 6), and the rule turns on only through `yard review trust-on` (migration step 7); until then `yard/review` is posted as today.
- Every `gh-token` call goes to `github_calls` with the actor. Each request also writes one row of its own, with method `gh-token`, the repo as its route, the actor and an `outcome` of `granted`, `refused`, `unconfigured` or `github_error`, so a refused request leaves a record too.
- The Mac holds neither key once the Mac worker uses `gh-token`.
- Rejected: `systemd-creds encrypt` with the TPM. It protects against a stolen disk, which is not in this threat list, and adds a recovery step.

The `workflows` permission: roles, not lanes.
- A `gh-token` carries `workflows` only for a role whose config grants it (`may = ["workflows"]`, section 1), and only when asked for: `yard gh-token --repo <r> --workflows`. A grant holder gets the conductor's set plus `workflows`; anyone else sending the flag is refused; without the flag nobody gets `workflows`. Conductor and lane tokens never carry it.
- `yard gh-token --repo <r> --read-only` narrows the caller's set to `contents` read, which any actor that gets a token may ask for and none gets wider by asking; with `--workflows` it is refused. A lane host's worker asks it for the token its runner fetches a tools commit with (worker.md section 9), so a token with the conductor's set never reaches where jobs run.
- A ticket whose push changes a workflow parks at push with the new reason `workflow_edit`, for the roles holding the grant. One of them pushes the branch with its own token and unparks; the change then goes through the PR, CI and review like any other.
- What counts as a workflow change: a path under `.github/workflows/` whose content at the head to be pushed differs from both its content at the remote branch's head and its content at the newest commit of the base branch that is an ancestor of the head to be pushed. Blobs are compared, not commit lists. That leaves out what is already pushed and what came in with a merge of the base branch, and still catches a merge commit whose resolution changes a workflow, because that content matches neither side. A path absent on one side differs from a path present. Rejected: every workflow path in the branch's whole diff, which re-parks each fix round. Rejected: trusting that a merge commit carries only the base branch's changes. One case passes the compare and may still fail at GitHub: a branch that puts a workflow it changed earlier back to the base branch's content. The content is the base branch's, `permissions:` included, so nothing is asked, of a role or of the owner: the branch ends with the workflow the base branch already runs, which grants nothing the repo does not grant today; if GitHub refuses the conductor's push for want of `workflows`, the ticket parks `workflow_edit` all the same.
- On a host where a grant holder's session runs as `yardd`'s own user, the socket reads that session as `admin`, which never gets `workflows` (D-61-1), so `yard gh-token --workflows` cannot serve it. There the grant holder pushes by hand (D-WFP-1):
  - It gets the held commit into its own clone: by fetching, or, when the commit is only on the lane's host, with `yard park bundle` (parks.md section 3b). It reads the workflow change there before pushing. Until `yard park bundle` is built, a commit only on the lane's host cannot take this route: the park waits for that command, and the grant holder does not fetch from the lane's worktree instead, since git there runs under the lane's config and hooks.
  - It pushes exactly the park's commit, by its sha, to the ref the park names: for a held push the ticket's branch, `git push <remote> <sha>:refs/heads/<branch>`; for a held close `refs/yard/closed/<ticket>`, as parks.md section 3b gives. It pushes from its own clone, never from the lane's worktree, whose hooks and config the lane controls. It uses its own GitHub credential, never forces, and never pushes to the base branch.
  - Before unparking, it posts on the park the sha it pushed and that it pushed by hand. `github_calls` has no row for a push made outside `gh-token`, so this post is the record. Then it runs `yard unpark`. The unpark rule below does not care who pushed.
  - The `permissions:` rule below is unchanged for a push to the branch: no push before the owner's approving answer. A held close asks the owner nothing (parks.md section 3b).
  - This lasts until roles run as users of their own (the lane-user work). After that, `gh-token --workflows` is the only route.
  - Getting the bundle on such a host (D-419-1): the grant holder's session reaches the socket as `admin`, so `admin` may run `yard park bundle` on any `workflow_edit` park, whatever its taker. `park.bundled` records `admin` as the actor and the park's taker beside it. There is no `--as` flag: a name typed by a session that shares the uid proves nothing. Bundling is read access only; the push is unchanged. This ends per role, with the hand route: once a role has a live token bound to a uid other than `yardd`'s (`yard token issue --bind-uid`), its socket sessions resolve to its role identity, and `yardd` refuses `admin` that role's parks again; `admin` still gets a park the owner takes (the owner over SSH). A role with no such token still shares the uid. There is no config switch for this. Rejected: a taker name asserted by the caller, which is the token-outranks-uid rule below in another form. Rejected: a file only the taker can read, which protects nothing while roles share one uid and needs a new protected directory.
  - Rejected: a valid role token outranking the uid rule on the socket. While every session on the host is the same user, any of them can present any role's token, so the token proves nothing. Also rejected: `workflows` for `admin` on such a host, which would give it to every session there.
- Two cases have their own rules in parks.md section 3b: a ruling that sends the workflow change back to the lane when nothing was pushed, and closing a ticket whose saved work changes a workflow.
- On unpark, `yardd` reads the remote branch's head with its own token. If it equals the head recorded on the park, `yardd` records `Pushed` and goes on. It takes no sha from the caller and adds no flag. If they differ the park stays, and the refusal names both shas; a remote head that is neither the held head nor the one `push.held` recorded at the park (`remote`) is refused naming all three. A `yard unpark --ruling` with the remote branch where it was at the park sends the change back to a fix job instead (parks.md section 3b).
- The commit to push may be on the lane's host only. `yard park bundle <ticket> --out <file>`, for the park's taker, writes it as a bundle with one ref, written in the worktree as the push step writes one for the worker, and prints the commit and the ref to push it to. The taker fetches the bundle into its own clone and pushes from there.
- A change to `permissions:` gives two things: the `workflow_edit` park to the grant holder, and a question topic to `owner`. The unpark is refused until an approving answer to that question from the owner is recorded (section 4). A decision of the roles, ratified or not, never satisfies it, and nothing records one as the owner's answer. The question stays open while the park does; `yardd` closes it as withdrawn when the ticket's next push holds no `permissions:` change, and an approving answer to it does not carry to a later park, which asks again. The grant holder does not push before that answer either, since a pushed workflow may run at once; `yardd` cannot stop a push made with a token already issued, so this half is the role's rule and the unpark is what `yardd` holds.
- A `permissions:` change is the key added, changed or removed at any level of a workflow file (read as YAML, so a key inside a flow mapping counts), measured against the file at the remote branch's head, or at the base branch's commit when the remote branch has no such file; or a new workflow file with no top-level `permissions:` key, since that file takes the repo's default token permissions. A fix round that keeps the permissions the remote branch already holds asks nothing; one that puts the base branch's permissions back over a changed remote asks. `yardd` does not try to tell a narrowing from a widening; every change asks. That asks the owner about some narrowings too, which is accepted: the check stays exact, and these pushes are rare. A workflow file deleted whole is not a `permissions:` change.
- Rejected: no yard token carries it and the owner pushes every workflow edit. The roles run the factory, CI included, and the PR, the review and the ruleset still stand between a role's push and `main`. Rejected: conductor tokens carry it. The conductor acts on a lane's diff without judgement, so a lane could then rewrite the required check. Rejected: lanes carry it.
- The agents App's installation must hold `workflows` write for this; granting it is the owner's step.

UNVERIFIED: that the two Apps' installed permissions match the lists above; that GitHub refuses a push touching `.github/workflows/` from an installation token without `workflows`.

## 6. Migration

Each step ships alone and leaves lanes running, except where step 5 says otherwise. Mac lanes start only at step 8; before it, the Mac runs no yard lane.

1. **Tokens exist, nothing is refused.** `tokens` and `audit` tables, claim `gen`, `yard token` commands, the `token` field, the CLI's token lookup, actor resolution. `[identity] enforce = "off"`. `yardd` logs each request's actor.
2. **Roles carry tokens.** Admin issues three role tokens; each role's config gets `[client] token_file`. `enforce = "warn"`: a `--by` that differs from the actor, and every request the table would refuse, is logged. Run a day and read the log.
3. **Lanes carry tokens.** Lane tokens at launch, through `YARD_TOKEN`. Still `warn`.
4. **Keys move behind yardd on the box.** `key_credential`; `gh-token` and `yard credential` over the socket. The Mac keeps its keys; nothing of yard's uses them.
5. **Lanes leave yardd's uid on the box.** `yard-worker` and `yard-lane`, the worker and runner units, the socket group; every check and job, review and verify included, runs in the runner. Until this step a check's build script can read the store and keys and is admin, so it may have issued itself tokens. The step ends, with no lane live, with `yard token revoke --all` and fresh role and worker tokens; it is the one step that stops lanes.
6. **Enforce.** `enforce = "on"`: a request with no token from a non-admin uid is refused, the table in section 1 is enforced, `--by` must match. `yardd` refuses this setting while it still runs jobs or checks as its own children, so it cannot precede step 5. Rollback is one config line, refused while review trust is on (step 7).
7. **Reviews out of lanes' reach.** `yard-review` and `yard-review-run`, the review worker and runner units. Admin runs `yard review trust-on`, then issues the `worker:review` token; from then `yardd` posts `yard/review` only from that worker's records. `trust-on` is refused while `enforce` is not `on`, while `yardd` runs jobs as its own children, or while the store holds any `worker:review` token or event: none can be genuine before this step, so one means the store was forged while jobs were admin. Before this step no review record counts.
8. **Network API.** `POST /v1/command` behind `tailscale serve`; the Mac worker and Mac lanes use it, and get GitHub tokens from `gh-token` over it. Once they do, delete both keys from the Mac.
9. **Passkey.** With the console (spec 7, stage 3). Sign-in is by passkey from the start. `[console] signed_writes` stays off through steps 1 to 5; once step 6 is done the owner chooses whether to turn it on.

Answers recorded in session before lives (ticket 19) read as `once`, and their time counts from the write. They are shown with "(recorded before lives)". At the first start after the upgrade, `yardd` sends each recording role one alert listing its old records that still hold. A role whose old record states a rule records it again with `--life standing`.

## 7. Threats considered

- A lane reads or edits another lane's worktree, or takes its lane token: possible with one `yard-lane` user, and accepted (section 3); it can then act as that lane with the lane permission set, recorded under the victim's name; pushes show in the victim's diff and review.
- A lane posts as a role: its lane token resolves to `lane:t-123`; a stolen role token is refused from the lane uid and over the network.
- A lane approves itself: no lane can reach the reviewer key, and `yardd` posts `yard/review` only from records whose actor is `worker:review`. That token sits with `yard-review`; the jobs run as `yard-review-run` on a commit fetched from GitHub. Review records count only from migration step 7, after no job is admin (step 5) and every rule is enforced (step 6). Before step 7 the status is posted as today, from reviews a lane can tamper with.
- A verify job's repository code reads the review worker token: it cannot; the job runs as `yard-review-run`, which holds no yard token. It can shape its own job's verdict, which `yardd` binds to that one ticket and head; that is the prompt-injection case below.
- A role session reads another role's token and ratifies its own decision: it cannot; each role has its own Unix user (section 3).
- A lane lifts a brake: lane `unpark` excludes `round_limit`, `spend.stopped`, `questions` and `surveyor`.
- A lane reads the box worker token: it cannot; the token sits with `yard-worker`, and the lane reaches only the runner, which holds none.
- A stolen worker token: the thief can run tickets claimed for that host, push lane branches, open PRs and comment, all through the rulesets; it cannot post `yard/review`, record an owner answer, issue tokens or edit workflows. `yard token list` shows its use; `yard token revoke --identity worker:<host>` ends it; it expires in 30 days at most.
- A Mac lane reads the Mac worker token or uses the owner's account: possible, since Mac lanes run as the owner. Narrowed by section 3's rules: only marked tickets, none with outside text, git through `yardd`'s tokens.
- A stolen lane token: dies with the claim; a later claim on the same ticket has a new `gen`, so the old token never comes back; meanwhile it posts and pushes in that lane's name only.
- A check's build script reads the store or keys, or acts as admin: true today on the box; removed by migration step 5, which revokes every token issued before it; enforcement and review trust are refused until then.
- A lane's git asks the credential helper for another host or repo: the helper answers only `https://github.com/<owner>/<name>` for a configured repo, and `gh-token` limits a lane to its ticket's repo.
- A role is talked into admin actions: admin needs `yardd`'s uid; the role user must have no passwordless sudo.
- A role ratifies its own decision: ratify refuses when the actor wrote the decision.
- A role writes an owner answer: owner answers need the owner's session, which only a passkey sign-in makes, and with `signed_writes` on a keep-list approval needs a fresh assertion; no token can make either.
- Replay of an owner button press, including two submissions racing: the challenge expires in 2 minutes, is bound to the action's hash, and is consumed by a conditional delete in the action's own transaction, so only one submission runs. This holds with `signed_writes` off too: the challenge is issued and consumed the same way, and only the assertion is left out. Enrolment codes and token rotation use the same conditional update.
- Cross-site request to the console: `SameSite=Strict` cookie, the `Origin` and `Host` checks, JSON-only writes, and, with `signed_writes` on, a fresh assertion on every signed write.
- A script injected into the console page, or a phone taken while signed in: it can make session writes (a reply, a note, an ordinary answer) under the owner's name for up to `session_days`; with `signed_writes` on it cannot make a signed write, so no keep-list approval and no button; with it off it can make any owner write, which is accepted while the store itself is not walled off from the roles (section 4). `yard owner revoke` ends the sessions.
- Token in a log or the nightly dump: the store holds hashes only; `yardd` never logs a request's `token` field; leak-scan matches `yard_`.
- A lane deletes or force-pushes another's branch: a ruleset blocks force-push on every branch and deletion outside `yard/*`; a deleted `yard/*` branch is restored from its PR.
- Prompt injection inside a reviewed diff, or repository code a verify job runs that fakes its results: not solved here; cross-family review is the mitigation.
- A dead `yardd`: workers and lanes cannot get tokens; SSH stays the fallback (spec 4.8).

## Owner's steps

Credentials and settings this design needs, all on the keep list: create `yard`, `yard-worker`, `yard-lane`, `yard-review`, `yard-review-run` and one `yard-role-<name>` per role on the box, and the socket group; log the lane, review-runner and role users in to each harness they use; move both App keys to the root-owned credentials directory and delete them elsewhere; grant the agents App `workflows` write; set each role's `may` grants in the config; issue the role tokens and the first worker tokens as admin, and again after migration step 5; run `yard review trust-on`; `tailscale serve` for the console; enrol the passkey; while `signed_writes` is off, sign in to the console only from a browser or profile that no agent tool drives; the force-push and deletion ruleset.

## Tickets

In build order. No ticket flips `enforce` to `on` or turns review trust on; the owner does at migration steps 6 and 7. `yardd` refuses `on` before ticket 5 lands, and refuses review trust before `on`.

### 1. Tokens and actors on the socket, enforcement off

Done when:
- Migration `0012_tokens.sql` adds `tokens` (columns as in section 2), `audit` (`seq`, `actor`, `action`, `subject`, `at`, append-only like `events`), and `claims.gen` from a store-wide counter bumped in the claim's transaction.
- `yard token issue --identity <name> [--bind-uid <uid>] [--expires-days <n>]` prints the token once; `yard token list`; `yard token revoke <id>`, `--identity <name>` and `--all`; `yard token rotate` (the caller's own token, revoked by a conditional update; no new token unless it changed a row). Each writes an `audit` row in the same transaction.
- `Request` has `token: Option<String>`; the CLI fills it from `YARD_TOKEN`, else `[client] token_file`.
- `yardd` resolves an `Actor` per request: peer uid equal to its own is `admin`; otherwise the token's identity; no token is `uid:<n>`; `bind_uid` checked against the peer uid; expired or revoked is `unauthorized`.
- `token issue`, `list` and `revoke` are admin only, and `rotate` acts only on the caller's own token, under every `enforce` value. Test: under `off`, `token issue` from a non-admin uid with a lane token is refused.
- Config `[identity] enforce = "off" | "warn" | "on"` (default `off`), `role_token_days = 90`, `worker_token_days = 30`. Unknown values are a config error. `on` is a config error until ticket 2 lands.
- Under `off` and `warn`, every request that exists today runs as today; `warn` logs a `--by` or `--holder` that differs from the actor.
- Tests: hash stored, never the token; revoke takes effect on the next request; a role token from another uid is refused; two concurrent rotates yield one live token; a claim released and retaken at the same clock reading gets a new `gen`; peer uid lookup on Linux and macOS.

Depends on: nothing.

### 2. The actor decides: the table

Done when:
- One function `authorize(actor, &Command) -> Result<(), Refusal>` in `src/service/authz.rs` encodes the table in section 1, with a test per row and column. Under `off` and `warn` its refusals are logged, not applied, except for the commands this design adds, which are always applied.
- Under `enforce = "on"`: no token from a non-admin uid is refused; `--by` that differs from the actor is refused; when `--by` is absent, `yardd` fills `by` from the actor for `ack`, `unpark`, `answer`, `settle`, `ticket close`, `ticket tier`.
- `enforce = "on"` is a config error while `yardd` runs jobs or checks as its own children. Test: a config with in-process jobs and `on` fails to load.
- Lane `unpark` succeeds only on its own ticket and only when the last park reason is `job_failed`, `merge_conflict`, `ci_failed`, `head_moved` or `pass_failed`.
- `settle` is refused for any role but surveyor; `claim --holder` and `run --holder` only from admin.
- `--direct` writes carry `by: "direct:<uid>"`.
- `--by` stays parseable; its help text says it is checked against the token.

Depends on: 1.

### 3. Lane tokens from launch to close

Done when:
- At launch `yardd` inserts a lane token for `lane:<ticket>` with `ticket_id` and the claim's `gen`, and the launch passes it to every job and the lane agent as `YARD_TOKEN` only.
- Token check: a lane token is valid only while `claims` has a live claim on `ticket_id` with the same `gen`.
- Tests: the token dies at `after_merge.done`, at `yard ticket close`, at lease expiry, and when a new claim replaces the old one, including one taken in the same millisecond as the release; a lane agent for a park gets a new token that works while the park keeps the claim.
- `yard token list` shows lane tokens with their ticket.
- D-159-1: `yard lane stop` parks with reason `stopped`, keeps the claim and revokes the lane's tokens in the same transaction; the lane started after the unpark gets a fresh token. Test: after `yard lane stop`, a write with the stopped lane's token is refused before the lease ends, and the lane started after unpark writes with its new token.

Depends on: 2.

### 4. App keys only in yardd; `gh-token` and `yard credential`

Done when:
- Config `[github.agents] key_credential` and `[github.reviewer] key_credential` name files in `$CREDENTIALS_DIRECTORY`; exactly one of `key_path` and `key_credential` per App, else a config error.
- `yard gh-token --repo owner/name` returns `{token, expires_at}`: a 1-hour installation token limited to that repo and to the caller's permission set in section 5; a lane gets only its ticket's repo. Each call goes to `github_calls` with the actor.
- `yard credential` speaks git's credential helper protocol (`get` only; `store` and `erase` do nothing) using `gh-token`. It answers only `protocol=https`, `host=github.com` and a path naming a configured repo; the launch sets `credential.https://github.com.helper` and `useHttpPath = true` in each worktree. Tests: a request with no path, another host, or an unconfigured repo gets no output.
- The conductor's GitHub adapter takes a token source: the key (in `yardd`) or `gh-token` (in a worker). The `yard/review` path is unchanged.
- `deploy/systemd/yardd.service` has `User=yard` and both `LoadCredential=` lines.
- D-61-1: admin's `gh-token` takes any configured repo with the conductor's permission set, never `workflows`; the CLI prints the bare token and `--json` prints `{token, expires_at}`, as the socket and HTTP command answer; `worker:review` is refused until ticket 6; `yardd`, not the config load, reads a `key_credential`, at startup, and `yard doctor` asks `yardd` which keys it loaded.

Depends on: 2.

### 5. Lanes off yardd's uid on the box

Done when:
- `deploy/systemd/yard-worker.service` runs the worker as `yard-worker` with the socket and its worker token file (0400, owned by `yard-worker`, as INSTALL.md sets it). `yardd`'s copy (`hosts.<name>.worker_token`) is 0600 owned by `yard`; a role's token file is 0600 owned by `yard-role-<name>`. `deploy/systemd/yard-runner.service` runs the runner as `yard-lane` with no token. Checks, jobs (review and verify included) and git commands in worktrees on the box run in the runner, not as children of `yardd` or the worker.
- `yardd`'s in-process job path is removed from the box configuration, which means the box's files only: INSTALL.md, `yard.example.toml` and the install steps give the box host a `worker_token`. The in-process code stays for a single-host install and for rollback (worker.md section 8); the existing refusal of `enforce = "on"` with in-process jobs is the guard. The ticket changes files in the repo; it does not run the box install (D-62-1).
- `[service] socket_group` is optional. Unset, the socket keeps today's group and the runtime directory today's mode. Set, the socket is created mode 0660 with that group, and `yardd.service`'s socket-group drop-in (installed only when `socket_group` is set, since a unit cannot name a group that may not exist) sets `SupplementaryGroups` and `RuntimeDirectoryMode=0711`, not 0755: a member of the group needs to pass through `/run/yard` to a path it knows, and nobody needs to list it. Nothing but the socket is created in `/run/yard` (D-62-1).
- `yard check-perms` prints every path `yardd` relies on (store and its directory, backups, socket, credentials source directory, token files named in config, and the worktrees root as two labelled lines: `yardd`'s `worktrees` key and the runner's root) with owner and mode against the value in INSTALL.md's table. It uses the user names INSTALL.md uses (`yard`, `yard-lane`, `yard-worker`, root) and does not read unit files. Each path has one of three outcomes: a mismatch; "cannot check: <reason>" (no socket, no access, no `yard` user); or "skipped" for an optional path that is not configured. A mismatch exits 1, with or without a cannot-check beside it; a cannot-check alone exits 2; a skip does not change the exit code. A role token file is checked only when the caller can read its owner and mode, and printed as skipped otherwise. It is meant to run as root on the box; on a Mac or a single-host install the box-only lines print as skipped (D-62-1).
- Tests on Linux CI: a process as the lane uid cannot open the store, read the credentials directory, read the worker token file or `/proc/<worker pid>/environ`. With `socket_group` set, a user only in that group connects to the socket and a user in neither group is refused; nothing but the socket is in `/run/yard`.

Depends on: 3, 4, and the worker ticket (spec 4.9).

### 6. Reviews out of lanes' reach

Done when:
- `deploy/systemd/yard-review-worker.service` runs a worker with `scope.review` as `yard-review` with its token file (0600). `deploy/systemd/yard-review-runner.service` runs the review runner as `yard-review-run` with no token. The runner fetches the pushed commit into a checkout it owns, using a 1-hour `contents` read token the worker passes in the git command's environment only, and runs `review`, `review-behaviour` and `verify` jobs there. The worker appends each result bound to the ticket and head `yardd` sent.
- Only `worker:review` may append `review.done` and `verify.done`: one from a lane, worker or role token is refused. Admin's is written with its real actor and does not count, and nor does one whose job has no receipt (the amendment of 2026-12-06).
- Before `trust-on`, everything runs and posts as today. After it, the conductor's review and verify steps wait on the review worker's events instead of running the jobs. A ticket past review at `trust-on` is reviewed and verified again on the same head; no drain is needed.
- `yard review trust-on` (admin) is refused while `enforce` is not `on`, while `yardd` runs jobs as its own children, or while the store holds any `worker:review` token or event. It writes the switch; config load then refuses `enforce` other than `on` and in-process jobs.
- `yardd` posts `yard/review` from records whose actor is `worker:review` only after `trust-on`, and as today before it.
- Tests: `trust-on` refused under `warn`, with in-process jobs, and with a pre-existing `worker:review` event; after `trust-on`, a `review.done` appended with a lane or worker token posts nothing; on Linux CI a process as `yard-review-run` cannot read the review worker's token file or `/proc/<worker pid>/environ`, and a process as `yard-lane` cannot read review checkouts.

Depends on: 2, 4, 5, and the worker ticket (spec 4.9).

### 7. The network API

Done when:
- `POST /v1/command` is served on `[console] listen`, which `yardd` already refuses unless it is loopback (D-160-1). It takes only a bearer token, so a session cookie with no bearer is refused; it sends no CORS headers and skips the console's `Host`, `Origin` and session checks.
- `POST /v1/command` takes a `Request` without `token` and `Authorization: Bearer <token>`; it answers like the socket. Role tokens and requests with no token are refused here, whatever `enforce` says, except a role token bound to a running activation, which an activation's job on `yardd`'s own host reaches it with (ticket 360).
- Config `[client] url`; the CLI uses it when set and the socket otherwise.
- The worker keeps its TCP protocol and its file-based `worker_token` (D-160-1); the bearer check is `/v1/command`'s alone. Launch orders over HTTP are not this ticket.
- A worker on another host starts each job with `YARD_URL` set to the API's address and the lane's token in `YARD_TOKEN`, and with no yard config path. It runs each git command the conductor sends in a worktree with the same `YARD_URL` and the lane's token, never its own; it pushes from its own repository with its own token (ticket 16). Every git process yard starts, a job's and the conductor's, on any host, runs with `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL` naming a file yard owns that sets `yard credential` as the only helper for `github.com`, so git never asks a helper from the host's own config. That covers git and nothing else: until migration step 5 a job runs as the host's user and can use that user's logins directly (`gh auth token`, for one). Only the separate user of step 5 takes them out of a job's reach, so a host other than `yardd`'s needs step 5 as well as this ticket before it runs lanes. `yard credential` and `yard gh-token` use `YARD_URL` when it is set, the config's `[client] url` next, and the socket last. The rest of the CLI reads `YARD_URL` only when there is no `--config`; with one, `[client] url` decides and the socket follows, so a command is never sent to a `yardd` the config does not name. Until this ticket and migration step 5 have both landed, no ticket is placed on a host other than `yardd`'s: the conductor pushes for every ticket, and on such a host that push would use whatever login the host holds, and so could any job.
- A job `yardd` starts on its own host with a lane token, or an activation's job, reaches `yardd` the same way (ticket 360): `YARD_URL` set to `[client] url`, or else `http://` and `[console] listen`, and no `YARD_CONFIG`, so its `yard` is the lane, never admin by the socket. With neither address set such a job does not start, and `yard doctor` fails. `yardd`'s own git gives its helper the config `yardd` was started with and no `YARD_URL`.
- The global file is rewritten before each git process yard starts whenever it differs from what yard writes, and no git process starts when it cannot be written: a job's edit lasts until the next process at most, and keeping a job from writing it is migration step 5's. Its `url."https://github.com/".insteadOf` lines turn GitHub's two ssh addresses into https, so they go through the helper, and `GIT_ALLOW_PROTOCOL=file:https` refuses every other ssh remote, so the host's own key or agent signs nothing; the install guide clones over https. Git's `GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS` and `GIT_ASKPASS` are dropped from the environment of each process, since they would add a helper or an answer after the file.
- A lane token that cannot be issued for a launch or a git call, because the store cannot be opened or written, fails that launch or call with the store's error: nothing starts with no `YARD_TOKEN`. A ticket with no live claim has no token and is sent none.
- At most `MAX_WAITS` (8) `wait` commands are served at once on `/v1/command`, which leaves half the console's connection cap for the console and every other command. A wait past it is answered 503 with a `retry` message at once.
- Tests: socket and HTTP give the same answer for each command in the table; `gh-token` and `yard credential` work over HTTP; a job started by a remote worker with no yard config on its host clones through the helper and its push is refused by GitHub (approximated: a lane's token is minted with `contents: read`); a push the conductor sends to that worker is made from the worker's own repository, succeeds, and its `github_calls` row names the worker (deferred to ticket 16, D-160-1); a helper in the host's global git config that answers with a marker token is never asked, by a job's git or the conductor's.

Depends on: 2, 4.

### 8. The owner's passkey

Done when:
- Migration `0013_owner_auth.sql` adds `owner_credentials`, `owner_enrolments`, `console_sessions`, `webauthn_challenges` as in section 4.
- `yard owner enroll --label <text>` and `yard owner revoke <id>`, admin only.
- Console routes `/auth/enrol`, `/auth/login`, `/auth/logout`, using `webauthn-rs` (reason in the PR body).
- Config `[console] rp_id`, `origin`, `session_days = 7`.
- The two tiers of section 4: a session write runs with a live session alone; a signed write (an answer to a question with `keep_list` set, `pause`, `resume`, each button) runs only with a valid assertion whose challenge hashes the action and is bound to the session, consumed by a conditional delete in the action's own transaction. Each write is recorded on the board with the credential's label and `signed`. A write with no session gets 401 `sign_in`; a signed write with a session and no assertion gets 401 `assertion_required`.
- An owner answer to a question with `keep_list` set is stored with `signed: true`; `yard read --decisions` prints the field. Post bodies are rendered as text and the console sends the `Content-Security-Policy` header of section 4.
- Tests: replayed, expired and mismatched-action assertions are refused; two concurrent submissions of one assertion run the action once; an enrolment code used twice at once enrols one credential; a session alone can reply and cannot answer a `keep_list` question or press a button; a revoked credential's session is refused; a session past `session_days` is refused.

Depends on: 7 and the console (spec 7, stage 3).

### 10. Roles from config: one permission set and grants

Depends on: 2. Closes the design half of #195.

Done when:
- Every `[roles.<name>]` gets a role token, identity `role:<name>`; `Kind::of` and the permission table no longer name roles.
- `[roles.<name>] may` takes the grants of section 1; an unknown grant fails the config load; a granted command is refused for a role without the grant. The three built-in names keep their columns' grants by default.
- Tests: a role named only in the config posts with its token and is refused `settle` and `ticket close`; with `may = ["settle"]` it settles; every cell of the table's three role columns still holds for `surveyor`, `flywheel` and `switchyard` with no `may` line.

### 11. Workflow edits park for a role

Depends on: 4, 10.

Done when:
- `gh-token --workflows` returns a token with `workflows` only to a role holding the grant; without the flag no token carries it.
- A push that changes a workflow, by section 5's blob compare, parks with `workflow_edit` before pushing; one that changes a `permissions:` key, as section 5 defines it, also posts a question to `owner` with `keep_list` set, and the unpark is refused until the owner's approving answer is recorded. `contracts.md` lists the park reason.
- Tests on the fake `Git` and `GitHub`: both parks; an unpark after the role's push continues at the PR step.

### 12. Hosts that take only marked tickets

Depends on: worker.md W1. worker.md W7 depends on this ticket: no ticket runs on the Mac before these rules hold.

Done when:
- `worker.toml` `only_marked`; `yard ticket mark <id> host:<name>`; a ticket's `outside` flag, set as in section 3.
- The dispatcher offers an `only_marked` host only tickets marked for it with `outside` false, and offers a marked ticket to no other host.
- A ticket holds at most one `host:` mark; marking again replaces it and `host --clear` removes it. `ticket mark` refuses, writing nothing, an unknown host, a host that does not serve the ticket's repo, and an `outside` ticket for an `only_marked` host. A marked ticket passed over at placement records why, and `yard ticket show` and `yard status` print it. A claim that breaks one of section 3's rules is refused with the reason and writes nothing, an explicit `yard run` and an asked host included (D-162-1).
- Tests: an unmarked ticket and a marked `outside` ticket are not offered to the host; a marked one is. Each `ticket mark` refusal writes nothing; a ticket passed over because its host is down shows "held for host <name>: down"; an explicit `yard run` of an `outside` ticket on an `only_marked` host is refused (D-162-1).

### 13. Rows for the commands the later designs added

Depends on: 10; each row is enforced when its command is built.

Settled by D-163-1: this ticket adds rows only for commands the code has. `ticket mark`, `slot run`, `cache clear`, and the `unpark` flags other than `--note`, get their rows and tests from the tickets that build them. Admin keeps `lesson add`, `rescope` and `retire`. A role is refused `commitment add --role <other>`, `done` and `drop` on another role's commitment, `lesson add --role <other>`, and `rescope` and `retire` on another role's lesson; both lists stay open to all. A lane's thread `close` is refused with its `post`.

Done when:
- [ ] The permission table's rows for `ticket mark`, `note`, `park move`, the `unpark` flags, `job cancel`, `caps`, `cache clear`, `slot run`, `commitment`, `lesson` and `miss` are enforced as written; `own role` is checked against the caller's token. (`park move` and the `unpark` flags are any role's since ticket 17; no check against the park's `for`.)
- [ ] A lane token is refused `post`.
- [ ] Tests: one refusal and one success per new row; a role is refused another role's `lesson add` and `commitment drop`; a role that is not a park's taker moves it and unparks it with `--ruling`, and the record carries that role; a lane token's `post` is refused and its `read` is not.

### 14. An owner answer recorded from a role's session

Depends on: 8, 10; parks.md P1.

Done when:
- [ ] Decision kind `owner_session` with `recorded_by`; `yard answer --owner-said` and `yard decision record --owner-said` write it for a role token and are refused for a lane, a worker and admin.
- [ ] It counts as an owner answer, keep-list items included, with the same weight as a console answer; the later holds, by `--said-at`.
- [ ] `GET /api/system` gains `recorded_answers` (console-api.md, the system read); this ticket moves it into that read's field table and adds a live and a retracted row to `console/fixtures/system.json`, with a test of the 30-day edge and of a retracted row.
- [ ] `yardd` writes the owner a `report` per record; `POST /api/decisions/{id}/retract` is a session write that appends `decision.retracted`, stops the decision counting, parks again an unmerged ticket it unparked, and sends the recording role an `alert`. The button and the list are console-api.md ticket 19.
- [ ] Tests: each refusal; a retracted decision is absent from the next brief and from `yard read --decisions`'s live set; an answer in session given later than a console answer holds over it, and the console answer holds over an earlier one.

### 15. The signed tier behind a setting

Done when:
- [ ] `[console] signed_writes` (bool, default `false`) is read at start and shown by `yard doctor`.
- [ ] With it off, an answer to a question with `keep_list` set, `pause`, `resume` and each action button run with a live session and a one-use challenge for that action, sent as `X-Yard-Challenge` and consumed in the write's transaction; no assertion is asked for. `POST /auth/challenge` answers `{"id", "assertion": false}` with the setting off and the WebAuthn options with `"assertion": true` with it on, and the app prompts for the passkey only on `true`, so the page holds no copy of the setting. Such an answer is stored `signed: false` with the session's credential label and counts as approval of the keep-list item it answers; `yard read --decisions` prints `session` for it, and `signed` or `unsigned` as before for the rest.
- [ ] With it on, behaviour is as ticket 8 built it.
- [ ] Between a console answer and one recorded in a role's session on the same subject, the later holds, by the time the owner said it: `--said-at <time>` on `yard answer --owner-said` and `yard decision record --owner-said`, refused when it is in the future `<time>` is RFC 3339 with an offset, or Unix milliseconds; a time with no offset, or a relative one, is refused, and "the future" allows 60 seconds for clocks that differ. `yard read --decisions --ticket <id>` and `--topic <post>` print every owner answer on that subject, whoever asked and whoever recorded, with each record's time and a mark on the one that holds; a test has a role read a reversal that another role recorded. The console lists every answer recorded in the owner's name, newest first.
- [ ] `resume` answers 409 `confirm` with the reason when the pause has a recorded reason or a base branch is red, and unpark when a ticket the parked one is blocked on is still open, unless the body carries `"confirm": true`. The check is made against the record at the press, not against what the page last loaded. `pause` and park-move are single presses.
- [ ] Tests: with the setting off, a session alone answers a `keep_list` question and presses a button, and the answer counts; with it on, both are refused without an assertion; a request with no session is refused under both; with it off, one challenge sent twice runs the action once, an answer to a question without `keep_list` approves nothing, a later answer in session replaces a console one and an earlier-said one recorded later does not, and `resume` on a red base runs only with `confirm`.

### 16. The push never runs where a lane can write

Done when:
- [ ] Every git command the conductor runs in a lane's worktree, or in the clone the worktree hangs off, has the lane's token in its environment and no worker, role or admin token.
- [ ] The worker keeps one bare repository per configured repo under a root only its user can write. To push, it has the runner write a bundle of the commit from the worktree, fetches the bundle into its own repository, and pushes by refspec from there with its own token. It deletes a branch from there too.
- [ ] Tests: a `pre-push` hook, a `core.fsmonitor` command, a `credential.helper` and a `url.<base>.insteadOf` planted in the worktree's git config do not run with, or receive, a token that can write, and the push still lands on the ticket's branch on the configured remote; a hook planted through a worktree into the clone's git directory does not run when a branch is deleted; a bundle that holds a ref other than the expected commit is refused.

Depends on: 4, 5.

### 17. Every role holds every role command

Depends on: 10.

The other designs name commands that were one role's or admin's. This ticket opens each to every role and rewrites the lines that say otherwise.

Done when:
- [ ] A role token is accepted for every row of section 1's table whose role columns say yes, whatever the role's name; `Grant` keeps `workflows` only, and any other name in `may` or `may_not` fails the config load with a message naming this change.
- [ ] `park move` and `unpark --ruling`, `--body`, `--ci-job`, `--waive-proof` are accepted from a role that is not the park's taker; the record carries the actor. The taker is still who the park is for.
- [ ] `yard caps` raises and lowers for any role; `caps_lower` is gone. A cap a role sets never takes effect above the worker's own `capacity` (worker.md section 6), which is set in the worker's file on its host and is not a role's to change: a test sets a cap over it and the host runs no more than `capacity`. On a host that runs in process the bound is the config's `[hosts.<name>] lanes` and `builds`, with the same test. `yard caps` prints the effective cap beside the one asked for when they differ.
- [ ] A role may run the CLI forms of restart a role, restart workers and stop a lane (console-api.md), `yard activation start` (roles.md), `yard session record` (roles.md), `yard import github` (move.md), `yard ticket edit` on any ticket (descriptions.md), `yard work open --stream` and `yard topic place` (console-api.md). Each is open to a role by its own command's authorization, which is by command and not by flag. The forms built by other tickets (`activation start`, roles.md R5; `import github`, move.md V2; `ticket edit`, descriptions.md D3; `unpark --ruling`, `--body`, `--ci-job` and `--waive-proof`, review-rounds.md RR4, RR8 and RR10) are open to any role when those tickets land, and are not built here; this ticket tests the forms that exist (`restart`, `lane stop`, `session record`, `work open --stream`, `topic place`, and a non-taker role's `unpark --note`).
- [ ] `ticket close` on a ticket that has not merged first saves the work. The close stops any job of the ticket that has not ended, commits the worktree as it stands, uncommitted and untracked files included (ignored files left out), as the conductor does for `refs/yard/wip/<branch>`, and pushes that commit to `refs/yard/closed/<ticket>` on the remote, before the PR is closed and before after-merge removes the worktree, the branch and the wip ref. A try saves again while the worktree is there, so a retry after a later step failed puts what changed since in the ref. A PR GitHub shows merged outside yardd has its work on main and saves nothing. The commit is made as the wip commit is, without moving the branch, the index or any file. When the commit or the push fails the ticket is not closed and nothing is removed: the worktree, the branch and the wip ref are as they were, the stopped job stays stopped, and the ticket parks `job_failed` for the closer with the push's error (a save that changes a workflow parks `workflow_edit` instead, parks.md section 3b), so a second `ticket close` tries the close again, and `yard unpark` ends the close request (D-139-6): the stopped job's step runs again, and a later `ticket close` asks for the close anew. A ticket with no worktree has nothing to save. `yardd` deletes a `refs/yard/closed/` ref 30 days after the close completes (`after_merge.done`), not after the save. `yard ticket show` on the closed ticket prints the ref. Tests: a ticket closed before its push step, with one committed and one untracked file, gives both back from the ref; a close whose push fails leaves the ticket open and parked, its job stopped, its worktree's files, branch and index unchanged, and a later `yard unpark` ends the request and the ticket's step runs again, and a second `ticket close` runs the close again.
- [ ] `yard job stop` requires `--why`, reads the worktree's head and the paths of its uncommitted files before it stops the job and records them and the reason on `job.stopped`, which is appended when it is today (this ticket does not move the event relative to the stop), and sends the role the ticket parks `stopped` for (flywheel unless a `parks` list holds `stopped`, parks.md) a `report` with the reason; none when that role is the stopper. A worktree that cannot be read stops nothing and the command fails with the error: a worktree that is absent has nothing to record. `job cancel` is accepted as another name for it, so the designs' wording works. No other command stops a job without these. The stop a `ticket close` makes records `job.stopped` with reason `ticket closed`, the head and the paths, and sends no report. `yard resume` of a pause set by another name requires `--why` and sends that name a `report`; a resume of one's own pause needs none. Tests cover both.
- [ ] Still refused for a role, each with a test: `token issue`, `list` and `revoke`; `owner enroll`; `review trust-on`; a `gh-token` with `workflows` without the grant; another role's `lesson` and `commitment` rows; closing a thread the owner started; changing a priority the owner set (order.md); appending `review.done` or `verify.done`.
- [ ] A lane token and a worker token are refused everything they were refused before (ticket 18's retry is a job following its brief, not a wider token); a test runs the table's Lane and Worker columns unchanged.
- [ ] Tests: a role named only in the config settles, closes a ticket, pauses, raises a cap, cancels a job and moves another role's park.
- [ ] The lines that give one of these commands to one role, or refuse it to a role, are rewritten to match section 1 in contracts.md, spec.md, parks.md, models.md, repos.md, worker.md, roles.md, move.md, descriptions.md, review-rounds.md and console-api.md. Lines that say who is asked first (a park's taker, the triage role, a stream's keeper) stay.
- [ ] parks.md's `denied` row says that making a guard allow more is the owner's and making it refuse more is a role's, and points to ticket 18 for a refusal that is wrong.

### 18. A false refusal is overridden by a ratified decision

Depends on: 17, and parks.md ticket P5 (the `denied` park).

This is the one change to what a lane's job does: it runs a refused command once more when told to by a ratified decision, or goes on after a role has run it. A lane's own permissions do not change.

Done when:
- [ ] parks.md's `denied` row is rewritten to section 1's rule. A refusal of a command that is not kept for the owner may be overridden: `yard unpark <ticket> --override --decision <D-name>` is accepted only when that decision is recorded on the ticket, has been ratified by a role other than the one that recorded it (never a lane), and its text contains the park's recorded `command` byte for byte, and is refused otherwise, naming what is missing (parks.md section 2). The job's next brief carries the decision, its ratification and the command, and tells the job to run that command once, word for word. A second refusal in a row of one job's command parks `denied` again with `refused_twice: true`. Under the same ratified decision a role may then do what the command would have done, itself, within these limits: the decision says why the refusal is false; the command touches only the ticket's branch or its wip ref, and is one of these kinds: a push of the ticket's own branch that is not forced, after the role has read the diff and it changes no workflow file; `gh pr create`, `gh pr ready` or `gh pr comment` on the ticket's own PR, with any body file read by the role first; a `yard` command. It is never a merge. The role never runs anything with the lane's worktree or clone as its directory or its git directory: a job can plant a hook, a credential helper or an ssh command in that repository's config, and it would run with the role's credentials (section 3's isolation rule). So a push is made from the role's own clone: it fetches the commit by its hash from `refs/yard/wip/<branch>` on the remote and pushes that hash to the ticket's branch; the `gh` and `yard` commands are run word for word from outside the worktree. A `git fetch` a job was refused is not a role's to run; it goes to the job's retry or the owner. It is never a build, a test, a script or anything else that runs code the job wrote (that code would run with the role's keys and home directory), never a kill, and never a read or write outside the worktree; a command of any other kind goes to the owner. Paths are absolute, since `~` and a relative path mean a different place for a role than for a lane; the role that runs it is the one that made the decision or the one that ratified it; and the role's own standing instructions allow it to run a command another session was refused (where they do not, the park is moved to the owner instead). `yard unpark <ticket> --override --decision <D-name> --ran` records `override.ran` {`command`, `ran` (what the role ran, when a push from its own clone differs from the job's words), `by`, `decision`} and lets the job go on without running it. `--ran-as <text>` supplies the `ran` field, recorded as given. `yardd` accepts `--ran` only for the commands parks.md section 2 lists, which is narrower than the kinds above; a role files a card for the rest. A role may also take this path at the first refusal, when the job has no way to run the command. When the role is refused too, that is final: the park is moved to the owner with the command and both refusals. A decision covers one refusal; the same command refused again on the same ticket, word for word, may reuse it, and no decision stands for a kind of command, because that would be a guard that allows more. The second false refusal of the same command by the same guard, on any ticket, files a ticket on the guard: the acting role files it, and `yardd` only records the refusal line verbatim. Tests cover the missing decision, the unratified one, the self-ratified one, the accepted override, the second refusal, `--ran` by the decider, `--ran` refused for a third role and for a command outside the listed kinds, and a decision reused on the same ticket and refused on another.
- [ ] The same row says what an override never is: the command reworded, split or wrapped to get past the guard; a command kept for the owner; a command run for the job with no ratified decision naming it; an edit that makes the guard allow more, which is the owner's. Making a guard refuse more is a role's.

### 19. A recorded answer has a life and reaches the role that acts

Depends on: 14.

Done when:
- [ ] `yard decision record --owner-said` requires `--asked`, `--covers` and `--life once|until:<time>|standing`, and takes `--ends-when` (with `standing` only), `--keep-list <item>`, `--for <role>` (repeatable; an unknown role is refused) and `--title <text>` (opens a topic; refused with `--ticket` or `--topic`). `yard answer --owner-said` takes none and its record is `once`.
- [ ] `yard decision use <id> --did <text>` records the role and the text; a `once` record is `used` when every `--for` role has run it, or at the first with no `--for`; it is refused for another life, for a role not named when roles are named, and twice by one role. `yard decision end <id> --why <text>` works for any role. Both append events and change no row's words.
- [ ] Read-time states: a `once` record on a ticket is `expired` when the ticket is closed; one on a topic after `[owner] once_days` (default 7, a kept setting; `contracts.md` Config and settings.md's kept list gain it); an `until` record past its time. No state change parks a ticket.
- [ ] A record with `--keep-list`, and an `--owner-said` answer to a question with `keep_list` set, is `pending` and approves nothing until `POST /api/decisions/{id}/confirm`, a write of the tier section 4 gives an answer to a keep-list question; unconfirmed after `once_days` it is `expired`. A record without `--keep-list` approves no keep-list item.
- [ ] Of the answers on a subject that hold, the latest holds; when a `once` record stops holding, an earlier `standing` one holds again. A record that does not hold is absent from briefs.
- [ ] `yardd` posts each `--for` role an `alert` when the record is written or, when `pending`, when it is confirmed. `yard read --decisions` prints what was asked, what it covers, the life and the state. `contracts.md` lists `decision.used`, `decision.ended` and `decision.confirmed`.
- [ ] The charter text that carries "Read before acting" gains this section's standing rules: `standing` only on the owner's stated rule, the life said back, no second ask, and the test for "plainly covers".
- [ ] Tests: a record without `--life`, `--asked` or `--covers` is refused; a `pending` record does not approve its keep-list item and a confirmed one does; a used record no longer approves; two `--for` roles, used after the second; a topic record at 6 and 8 days; a ticket record after its ticket closes; an `until` record on each side of its time; an ended record parks nothing; a `standing` record holds again after a later `once` is used; one alert per `--for` role, sent at confirmation for a `pending` record.

### 20. The console confirms a record and lists what holds

Depends on: 19, and console-api.md ticket 19.

Done when:
- [ ] `recorded_answers[]` in `GET /api/system` gains `asked`, `covers`, `life`, `ends_when`, `keep_list`, `state` and `for`; the list holds every record that is `pending` or holds, whatever its age, and the last 30 days of the others. console-api.md's field table and `console/fixtures/system.json` gain them.
- [ ] A `pending` record counts in what needs the owner, and shows what was asked, the words, what it covers, the life and the recording role, with "Confirm" and "Not what I said".
- [ ] `POST /api/decisions/{id}/end` is a session write that appends `decision.ended` with the owner as actor. A record that holds shows "Not what I said" and "End"; one that neither holds nor is `pending` shows no button.
- [ ] Tests: a `standing` record 90 days old is listed and a `used` one 31 days old is not; "End" on a record that does not hold is refused; "Confirm" twice confirms once.

## Amendment 2026-12-06: review trust comes from the worker's receipt

Section 5 lets `worker:review` have a GitHub token for a job only when `yardd` sent it that job, and ticket 6 recorded "sent" with a mark `yardd` wrote around the send. A mark written by the sender cannot prove the send. It was written before the connection was checked, so a job never launched was authorized; a start that returned early because the job was found left it set; a `yardd` that exited between the write and the send kept it after the restart. Apart from that, a conductor pass that had read its events before `yard review trust-on` could still post `yard/review` and merge after it, on reviews a lane had run.

| Decision | Chosen | Rejected |
|---|---|---|
| What proves a review job was launched | The review worker's own answer, recorded when it arrives | A mark `yardd` writes before or around its send, however carefully it is cleared |
| How a pass that began before `trust-on` is stopped | A counter that `trust-on` raises, checked under one lock by every act that posts the status or merges | Draining every pass before `trust-on`, which needs a quiet moment the dispatcher never promises |
| A request sent before `trust-on` that GitHub finishes after it | It stands, as an act under the old rule | Chasing it: marking heads pending, or holding `trust-on` until every timed-out call is known to have failed. A late request cannot be recalled, each chase left a later window of its own, and the merge it would stop is one that was allowed when it was sent |

### The receipt

| Item | Rule |
|---|---|
| What it is | A row in `review_receipts`: the job's id and key, the ticket, the repo, the head the order names, the connection it came over, and the time |
| When it is written | Only in the handler of a message from the review worker, on a connection whose token resolved to `worker:review`: a `started` that answers a `launch` for that id and key, a `find` answer that gives a handle for them, or a `result` answer for them. Nothing on the sending side writes it |
| The nonce | Each order to the review worker, for a review, a behaviour review or a verify, carries a nonce `yardd` makes for that launch, 16 random bytes, kept on the job row with the head the order names. The worker keeps the order in the job dir and returns the nonce and the head in `started` and in every `find` and `result` answer for the job. The nonce is a question, not a grant: holding it on the job row authorizes nothing |
| What it is checked against | The job row `yardd` holds: the id and key exist, the job's kind is one the review worker runs (review, behaviour review and verify), `yardd` has not yet recorded its end, and the answer's nonce and head equal the row's. A job left on the worker from an earlier order or an earlier head answers with that order's nonce, matches nothing, and writes no receipt. A `started` for a job `yardd` never ordered writes no receipt and is recorded as `review.receipt_refused` |
| The early return | When `find` says the job exists, the start may return at once as it does today; the receipt comes from that `find` answer, when its nonce and head match. With no answer, or an answer for another order, there is no receipt |
| A restart of `yardd` | Receipts are rows, so one written before the restart stands. A launch sent with no answer before the exit has none; after the reconnect, `register.jobs` and `find` give the answer and the receipt is written then |
| The mark | `jobs.review_sent` is removed. No column or flag written at the send has any part in a grant |

### What a receipt allows

| Act | Rule |
|---|---|
| `gh-token` for `worker:review` | Granted only when the request names a job with a receipt, that job has not ended, the request comes over a `worker:review` connection, and the repo asked for is the receipt's. The token reads contents and nothing else. Anything else is refused and written to `github_calls` as `refused` |
| Counting a review | A `review.done` or `verify.done` counts toward `yard/review` only when its actor is `worker:review`, its job has a receipt, and the head it names is the receipt's head. One without a receipt is kept with its real actor and does not count |
| A review left from before `trust-on` | It has no receipt and gets no token and no count, whatever its state |

### The fence around `trust-on`

| Item | Rule |
|---|---|
| The counter | `review_trust_epoch` in the store: 0 until `yard review trust-on`, which raises it in the transaction that writes the switch |
| The lock | One lock in `yardd`, the review gate, held shared or alone. Posting `yard/review` and starting a merge each hold it shared from their check to the end of their call to GitHub, so they do not wait on each other. `trust-on` holds it alone while it writes, so it waits only for the posts and merges already under way. A call to GitHub made under the gate ends within `limits.github_timeout_secs` |
| What the fence covers | What `yardd` decides and sends after `trust-on`. A post or a merge `yardd` sent before `trust-on` is an act under the old rule whenever GitHub finishes it, as it would have been a second earlier: `trust-on` does not reach back. So `trust-on` waits, holding the gate alone, for every call under way to return or time out, and nothing sent before it is chased afterwards |
| Who acts on the status | `yardd` alone merges on `yard/review`. A late `success` from before `trust-on` can sit on GitHub as a passing check, and `yardd` will not merge on it, so nothing else may: GitHub's auto-merge is off on every repo `yardd` gates, and no other tool is told to trust the status. `yard review trust-on` reads each configured repo and is refused, naming it, while one allows auto-merge; `yard doctor` reports the same afterwards, asking `yardd` (which holds the App key) and not reading GitHub itself. A head whose status has no recorded counter (a post is recorded before it goes out, so a missing record at the merge, or a head the record held before `trust-on` that has no review by the review worker since) is not merged on that status: review and verify are asked for again on it. A person who merges by hand on a stale check is outside this rule, as any merge by hand is |
| A pass | Reads the counter with its events. Before it posts `yard/review` or merges, under the gate, it reads the counter again; if it moved, the pass does neither, records `review.pass_fenced`, and ends. The next pass reads afresh |
| A status already posted | Each `yard/review` that `yardd` posts is recorded with the counter's value. A merge is refused while the status on its head carries a lower value than the counter, or no recorded value at all, as one posted before this change or posted just before `yardd` stopped without recording it: the conductor asks for review and verify again on that head, as D-63-1 says for a ticket past review when `trust-on` runs |
| After `trust-on` | The status is posted only from counted records, as section 5 says |

### Contract changes

| Where | Change |
|---|---|
| Store | Table `review_receipts`; `review_trust_epoch`; the counter's value on each recorded `yard/review` post; `jobs.review_sent` dropped |
| Events | `review.receipt` (job, repo, head), `review.receipt_refused` (id, key, why), `review.pass_fenced` (ticket, what it was about to do) |
| Section 5 | "until ticket 6 records what was sent to it" reads "until the review worker's receipt for the job is recorded" |
| worker.md section 2 | A review or verify `order` gains `nonce`. From a `review` registration, `started`, a `find` answer with a handle and a `result` answer carry `nonce` and `head`, and each is the receipt; `result` needs no handle |

### 21. Review trust from the receipt

Depends on 6.

Done when:
- [ ] A receipt is written only by the handler of the review worker's `started`, `find` or `result` answer on a `worker:review` connection, and only for a review or verify job `yardd` ordered that has not ended; a `started` for an unknown job writes `review.receipt_refused` (tests).
- [ ] A job that ended while `yardd` was down gets its receipt from the `result` answer, and its `review.done` then counts (test).
- [ ] An answer whose nonce or head is not the job row's writes no receipt: a `find` that reports a job left from an earlier order, one for an earlier head, and a `started` replayed from an earlier launch each grant no token and count no review (tests).
- [ ] No token and no count without a receipt, each tested through the router and not by writing the row: a reserved job never sent; a launch attempted with no review worker connected; a start that returns early on `find`, before the answer and after it; `yardd` stopped between its send and the answer, then restarted; a lane-run review left from before `trust-on`.
- [ ] `gh-token` for `worker:review` is granted for the receipt's repo only, with contents read only, and refused once the job has ended; each refusal is in `github_calls` (tests).
- [ ] `review.done` and `verify.done` count only with a receipt whose head is theirs (tests, with a record on another head).
- [ ] `jobs.review_sent` is gone, and a test fails if any grant reads a column written at the send.
- [ ] Two passes post and merge under the gate at once; `trust-on` waits for a call under way and for no longer than the GitHub timeout (tests).
- [ ] A behaviour review gets a nonce, a receipt, a token and a count as a review does (test).
- [ ] `trust-on` raises the counter under the gate. A pass that read its events before `trust-on` and reaches the status post or the merge after it does neither and writes `review.pass_fenced`; a test holds the pass between its read and its act, runs `trust-on`, and lets it go (test for each act).
- [ ] A head whose `yard/review` was posted under a lower counter, or has no recorded counter, is not merged, and review and verify are asked for again on it (test).
- [ ] No post and no merge is sent after `trust-on` on a decision made before it: a test holds a pass after its second read of the counter is forced stale, and one shows `trust-on` returning only after a call under way has returned or timed out.
- [ ] `trust-on` is refused while a configured repo allows auto-merge, and `yard doctor` reports a repo that allows it (tests against the fake GitHub).
- [ ] Section 5, ticket 6's lines and worker.md's message table are edited in this ticket's PR to read as this amendment says.

## Amendment 2026-12-06: the link takes the worker's issued token

### The problem

A worker has one token, in its `token_file`, and sends it two ways. On its link, `register` carries it and `yardd` compares it with the file `[hosts.<name>] worker_token` names. On the network API and the socket it is a bearer, resolved in the tokens table as `worker:<host>`. Section 3 calls the file `yardd`'s copy of the worker's token, so both checks are meant to see one issued token.

Nothing holds the two together, and three things follow.

| What happens | Why |
|---|---|
| An install fills both files with a secret that was never issued. The host shows connected, takes jobs and builds, and every push fails `unauthorized` | The link passes on the file; the API finds no row |
| `yard token revoke --identity worker:<host>` does not cut the link, though section 7 says revoking ends a stolen worker token | The file still matches |
| The worker cannot rotate. A rotated token no longer equals `yardd`'s copy, and an unrotated one expires on the API while the link stays up | The copy is a second place the secret is kept |

The worker does not rotate today: section 3's rule for it was never built.

### The rule

- At `register`, `yardd` resolves the token in the tokens table. A live token whose identity is `worker:<host>`, for the lane host that registers, is accepted. Any other is `refused`. The review worker registers as before, with the `worker:review` token and under the trust checks of ticket 6 and the amendment above; its token was always resolved in the table, and nothing here changes for it.
- A connection accepted on an issued token is served only while that token is live, on every line from the worker, not heartbeats alone. A line's token is read and its effect made while the connection's lock is held, and a revoke takes that lock of every connection, one still in its registration included, before it commits and keeps it until each connection that held a revoked token is closed. So a line in flight has its whole effect recorded before the revoke commits, a line that comes after is not taken, and no line's effect is made after a revoke committed. A `finished` is recorded in the connection's table under that lock; what `yardd` does with the record later is the same as for a `finished` that arrived before the revoke. The same holds for the first use of a rotated token, which revokes the token it replaces. The first line after a revoke or the expiry is not taken and `yardd` closes the connection. `yardd` does not wait for the worker to speak: a revoke closes that worker's connection as part of the revoke, and `yardd` reads the token again before each order it sends and closes instead of sending when it is no longer live. The check and the write of an order are one step under the connection's lock, so an order is written before the revoke commits, or not at all. The registration's own orders (the removal of a forgotten worktree) and the lines it reads while it waits on them are under the same lock, and a link on the file is closed at its first heartbeat after a row appears there too. A holder that goes quiet gets no order and no lane token. An expiry with no traffic either way is caught at the next order or line, and by the 45 s silence rule at the latest.
- While the store holds no token row for `worker:<host>`, live or not, `yardd` compares with the file as before, so an install that has issued nothing still connects. That host's entry in `yard status`, its line in `yard doctor` and the console's host row say "worker token not issued: its pushes are refused". A connection accepted on the file is held on the file: its heartbeats are acked as today. When a row for `worker:<host>` first appears, `yardd` closes that connection at its next heartbeat, and the worker registers again, with the issued token or to be refused. Once a row exists the file is not read for that host again.
- `registered` and each `heartbeat_ack` carry `token_expires_at` for a connection accepted on an issued token, so the worker knows its token's end from its first registration and after any restart, without `token list`, which is admin's.
- The worker rotates as section 3 says: with less than 7 days left it calls `yard token rotate`, and never within a day of its last rotate that ended in `registered`. A rotate that did not get that far, a lost reply or a `.next` that could not be written, does not count and is tried again at once with the backoff, so a token near its end is not left waiting. Config load requires `worker_token_days` of at least 14, so a new token is never born under the threshold. It writes the new token to `<token_file>.next`, with the same owner and mode, and syncs that file and the directory. The worker gives `.next` to no process it starts. On a host where jobs run as the worker's user a job can read `.next`, as it can read `token_file` (below); if one uses it early, the old token is revoked, the link closes, and the worker's next try registers with `.next` by the rule that follows. The cost is one dropped link, and that job gained nothing it could not already reach. Such a job can also delete or overwrite either file at any moment, a power loss in the middle of a rotate included, and no order of writes guards a file against its own user: on that host a lost worker token is repaired by issuing a new one (below), and the two users of ticket 5 are what prevents it. The worker then closes its link and registers with the new token. That `register` is its first use and revokes the old one, so the link is never held on a revoked token. Only after `registered` does the worker rename `.next` over `token_file` and sync the directory, and the token is its own, for its pushes and every process it starts, only once both are done. When the rename or the sync fails the worker serves nothing on that connection and its pushes keep waiting; it hangs up, and the next register, with `.next` or with the renamed `token_file`, does it again. A `.next` an earlier try left, which may be read-only, is removed and written again, never reopened for writing. A rotate that starts while `registered.stop` is still being served hangs up on that connection as well. Jobs run on through the reconnect, as through any other (worker.md section 5). The worker's own pushes are the one thing that carries its token: it starts the rotate only when none is running, starts none until `registered`, and a push that still fails `unauthorized` just after a rotate is run once more with the new token. A push that arrives during the rotate waits for the token, and when the rotate hung its connection up meanwhile it runs over the link of the connection that registered with the new token, so it lands with that token.
- When both tokens are dead, revoked or expired, nothing the worker holds can register, and it keeps trying both, changing nothing on disk. Admin issues a new token into `token_file` (below); the worker reads the files again at each try, registers with it, and removes the dead `.next` once `registered` has come back.
- At every start, and whenever a rename or a sync failed, the worker goes by what is on disk: when `.next` exists it registers with that token first, and with `token_file`'s when that is refused. `refused` does not say why (contracts.md: a refusal before authentication says nothing more), and a refusal can pass, as when the host is still connected, so a refusal alone removes nothing: while both are refused the worker keeps both files and goes on trying each in turn, with its backoff. Whichever is accepted ends up as `token_file`. A `.next` is removed only after the other token has been accepted and `registered` has come back, so the worker never deletes a token while it holds no accepted one. Both files are whole and durable at every point, so a crash, a power loss, a lost reply or a failed rename leaves a worker that registers at its next try. A failed write of `.next` leaves `token_file` as it was and the rotate is tried again; the unused replacement is revoked by the next rotate, as section 3 says.
- The worker reads its token from these files and holds it in memory. What it starts with its own token, the pushes from its bare repositories, gets the token in that process's environment and does not read the file. So `token_file` lives in a directory of the worker's own, which a rename and `.next` need: INSTALL.md moves it from `/etc/yard/worker.token` to `/var/lib/yard-worker/worker.token`, and an install made before this moves the file and changes the key. A worker whose `token_file` sits in a directory it cannot write starts, and says so on its `yard doctor` line ("cannot rotate: <dir> is not the worker's to write"), since its token still works until it ends. The worker can rotate when its user, the owner of `token_file`, can write and search the directory by the directory's mode, as its owner, through its group or as anyone; `yard doctor` checks that and not who owns the directory.
- A worker token with less than 7 days left is named, with the days, in the same three places as the line above. The days are those of the token the worker holds: a replacement that no one has used yet does not count, so a lost reply or a `.next` that could not be written shows there, and when the held token ends the places say expired, however many days that replacement has. A worker that could not rotate shows there before it stops.
- A worker whose token expired cannot rotate: a host that was off past the token's end comes back refused. The three places then say "worker token expired: issue a new one with `yard token issue --identity worker:<host>` and write it to the worker's `token_file`". Issuing is admin's, as for the first one.
- An issued worker token is worth what section 5 gives a worker: GitHub tokens with the conductor's set. On a host where the runner is the worker's own user, every job can read `token_file`, so every job there has that reach. Section 3 accepts this for the Mac and removes it on the box by the two users of ticket 5. A host that is neither, with a worker and a runner on one user by hand, has it too, and before the amendment did not: its unissued secret opened nothing on the API. `yard doctor` on a lane host, which reads `/etc/yard/worker.toml` unless `--worker-config` or `YARD_WORKER_CONFIG` names another, says so when the worker and the runner share a user ("jobs on this host can read the worker's token"), and INSTALL.md puts the two users before the issue step for any host but the Mac.
- `[hosts.<name>] worker_token` stays. Its presence still says the host runs through a worker (worker.md section 8), and it is the fallback above. The file it names need not exist: `yardd` starts without it, and at start reads only the files of hosts with no `worker:<host>` row, so a stale file of a host that has one stops nothing, and with no file and no row every `register` for that host is refused and the three places say "worker token not issued". So a new install starts `yardd`, issues `worker:<host>`, and writes the token to the worker's `token_file` only, in that order.

Rejected: `yardd` rewriting its file copy on each rotate. The secret stays in two places, and a revoke still leaves the link up. Rejected: removing the `worker_token` key. Its absence is how a single-host install and the rollback of worker.md section 8 are told apart, and every install would have to change its config. Rejected: a second secret for the link alone, checked against the file for good. It cannot be revoked or listed, and the install that failed here is the one that would pass.

### Contract changes

| Where | Was | Becomes |
|---|---|---|
| worker.md section 2 | `register`'s token is compared with the file named by `worker_token` | Resolved in the tokens table as `worker:<host>`; the file only while no row exists. `registered` and `heartbeat_ack` gain `token_expires_at`. `refused` is unchanged |
| contracts.md, `yard status` and `yard doctor` | No word on the worker's token | "worker token not issued", or its days left under 7 |
| INSTALL.md | The worker's token is written to two files | Issued, and written to the worker's `token_file` |

### 22. The link takes the worker's issued token; the worker rotates

- [ ] `register` accepts a live `worker:<host>` token for its lane host from the tokens table, and refuses a live token of any other identity or host. Tests for each, and one that the review worker registers as it did.
- [ ] `yardd` starts when the file `worker_token` names does not exist; with no file and no row a `register` is refused (test, with no file ever written: start; a `register` with any token is refused; issue; a second `register` carrying the issued token is accepted). With no token row for `worker:<host>` and a file, the file compare is used and the three places say "worker token not issued: its pushes are refused". With a row, a token that equals the file but is not the issued one is refused. Tests for each.
- [ ] A connection accepted on the file keeps its acks until a `worker:<host>` row appears, and is closed at the next heartbeat after one does (test).
- [ ] After a revoke or the expiry, the next line of any type is not taken and the connection closes. Tests: a heartbeat gets no ack; a `finished` sent before the next heartbeat is not recorded; a revoke that commits while a `finished` is being handled leaves either the whole effect, recorded before the revoke, or none of it. Tests: `yard token revoke --identity worker:<host>` closes the link at once, with no line from the worker; an order due for a host whose token expired is not sent and the link closes; a revoke racing an order leaves either the order written before the revoke returned or no order.
- [ ] `registered` and `heartbeat_ack` carry `token_expires_at`. The worker rotates with less than 7 days left, after its first registration and after a restart alike: `.next` written and synced, `register` with it, then the rename. Tests: the `register` after a rotate carries the new token, is accepted and revokes the old one; a job running across it ends as it would have; a push asked for during the rotate waits and lands with the new token; no process the worker starts is given `.next`; a call made with `.next`'s token before the worker registers closes the link, and the worker's next `register` is accepted.
- [ ] Config load refuses `worker_token_days` under 14; a worker handed a token with under 7 days left rotates once and not again within a day; a rotate that failed is tried again within the day (tests).
- [ ] Recovery, one test each: a crash after `.next` is written and before `register`; a crash after `registered` and before the rename; a rename that fails; a directory sync that fails; a rotate whose reply is lost; a `.next` that cannot be written; a `register` with `.next` refused because the host is still connected, after which both files remain and a later try is accepted; Each of these leaves a worker that registers at a later try, with one token file at the end. One more: both tokens dead, after which both files remain and no try succeeds, until a new token is written to `token_file`, when the worker registers with it and removes `.next`.
- [ ] Days left under 7, and an expired token with the command that replaces it, show in the three places.
- [ ] `yard doctor` on a lane host names a worker and runner that share a user. INSTALL.md puts the two users before the issue step for any host but the Mac.
- [ ] worker.md's message table (`register`, `registered`, `heartbeat_ack`) and section 1's sentence on the token, and contracts.md's rows for `yard status`, `yard doctor`, `worker_token` and `worker_token_days`, say what this ticket built.
- [ ] INSTALL.md and `worker.example.toml`'s comments put `token_file` in `/var/lib/yard-worker`, with the move for an install that has it in `/etc/yard`; `yard check-perms` expects it there. Test: a worker whose `token_file` directory it cannot write starts and prints the `doctor` line; one in the installed layout rotates.

