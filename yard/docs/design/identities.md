# Design: identities and tokens

Status: draft 3, 2026-12-02. Makes spec 4.6 ("the owner signs in with a passkey; each role and each lane gets its own token; lanes run as their own Unix user") buildable. Items marked UNVERIFIED are claims nobody has checked.

Planned again since 2026-12-30: one GitHub App per install, for anyone to use on Ubuntu first. Its design is in section 5, "One App in place of two": the tokens it needs and setup turning review trust on are built, and running with one App is not. A Mac as yard's only home, browser approval and QR sign-in are planned too (sections 3 and 4). Browser approval is for the planned Linux app; the unbuilt parts of the Mac-only home and of QR sign-in come later and are not being built yet. Role accounts are still being built.

## 0. The one rule

`yardd` decides who is asking, from a credential, never from an argument. Every request resolves to one actor before it runs. The actor is written into every record the request makes. A socket anyone in its group can open, with `--by`, `--holder` and `--from` as text the caller types, would let any process act as anyone.

## 1. Identities

| Identity | Name in records | Who holds it | Proves itself with | Transport |
|---|---|---|---|---|
| Owner | `owner` | The owner, on the phone or Mac | A passkey (section 4) | Console (network) only |
| Admin | `admin` | Whoever runs as `yardd`'s Unix user: the owner over SSH with `sudo -u yard` | Socket peer uid equal to `yardd`'s own uid | Socket only |
| Role | The bare role name, such as `coordinator` or `<role>` | The role's session on yardd's host | Role token with identity `role:<name>`, bound to the role's Unix uid | Socket only |
| Lane | `lane:t-123` | Every job and the lane agent of one ticket's lane | Lane token, valid only while the lane's claim lives | Socket on yardd's host; network from the Mac |
| Lane-host worker | `worker:<host>` | The yard worker process on one lane host (spec 4.9) | Worker token | Socket on yardd's host; network from the Mac |
| Owner token | `owner` | The owner's own sessions (a harness the owner runs by hand), for `yard job run` (harness.md, Helper jobs) | Token with identity `owner`, never bound to a uid | Socket or network |
| Review worker | `worker:review` | The process on yardd's host that asks its runner for review and verify jobs and records the results (section 3) | Worker token with the `review` scope | Socket |

Admin is the owner reached through SSH. It is not a new trust: the `yard` uid can read the store file anyway, so it is already owner-equivalent. It also means every process `yardd` starts is admin, so `enforce = "on"` is refused while `yardd` still runs jobs or checks as its own children, or while any role session would still run as `yardd`'s user (section 3, A Unix user per role; section 6). Admin can do everything the CLI does except record an owner answer; an owner answer needs the passkey, so the record says which channel made it.

Each lane has a token of its own, so that no lane can post as another lane on its host and a close revokes one lane only. Peer uid alone cannot name an identity, since roles and lanes may share a uid.

The chief of staff (roles.md section 1, Areas) is a role in this table: it holds a role token, identity `role:<name>`, bound to its own Unix user on the host it runs on. Like any role token it is refused over the network, so its yard commands reach `yardd`'s socket from that user on `yardd`'s host. It also has SSH to the hosts as itself, which is how it looks at a yard that does not answer. It has no admin rights on any of them: for a repair that needs them it writes the command and the person runs it (setup.md section 6). Yard does not grant that access and does not check it: it is set up on each host by the owner, outside yard, and nothing in the store records it.

Amended: owner 2026-12-19, one role per repo (the chief of staff's identity).

The owner token is the owner's sessions' way to run ad hoc jobs through yard, so their spend shows in yard's figures (D-1211-1, t-1211). It is not a role token: it holds no role authority and no role's caps. It may run `yard job run`, `yard job wait`, `yard job kill` and `yard job output` on its own jobs, `yard job log`, `yard token rotate` on itself, and the reads listed under "Reads by identity" below, which are a subset of a role token's reads (`owner_token_may`, `yard/src/service/authz.rs`; it writes nothing, not even a role's status line); every other command is refused under every `enforce` value. Within those reads it sees what the owner sees (every journal and session log), since it is the owner's. Records, cost figures and the console name it `owner`, the name the console's passkey sign-in records. It is not the passkey: an owner answer, a pause or anything else the table gives the console's Owner column still needs the passkey.

Who may run `yard job run` (harness.md, Helper jobs): a role's activation (inside it, with the activation's token); the chief of staff, the one role whose table says `chief = true` (which needs `activations = false`), from its role token outside any activation; and the owner token. Outside an activation only the chief may add `--slot` (t-2938): the owner token is refused it. A lane, a worker, the review worker, a reviewer job, a role that activates and runs no activation, any other role with `activations = false`, and admin are refused. Only the chief and the owner token may add `--edit` (harness.md, Edit mode). An edit job works in a fresh worktree of a repo and may edit and build there, but holds no credential: it keeps the helper rules (`YARD_DELEGATED=1`, no `YARD_TOKEN`), its worktree has no credential helper, and `yard credential` refuses it. `yardd` pushes its work afterwards, from the service host's protected clone (the worker's bare repo on a worker-backed host) with its git identity, to a new branch `job/<id>` only: never main and never forced. It opens no pull request; the caller decides what becomes of the branch. Lane and helper permissions are otherwise unchanged (t-1211, P-9442).

The skills pack (skills.md): a role, the owner and admin may run `yard skill`; a lane, a worker and the review worker are refused. `yardd` alone reads the pack's repo, with an agents App token made for that repo with `contents: read` and nothing else. The token stays in `yardd`'s memory and the environment of the one `git fetch`, and `yard gh-token` gives nobody one for that repo unless it is also in `[repos]`.

### Keep-list names

The keep list has these names and no others. `--keep-list` refuses any other name. Whether an owner answer approves an item is decided in one place, `approves(subject, item)`.

- `credentials`: credentials, tokens, Keychain, sudo on the Mac, logins and hardware; also the exact outside GitHub draft's posting approval below.
- `spend`: spend beyond the subscriptions already paid for.
- `deletion`: deleting data that cannot be recovered.
- `permissions`: widening a permission: allow rules, guard or classifier changes, workflow `permissions:`.
- `merge_override`: merging past red CI, an admin or break-glass merge, bypassing a fence or guard switch.
- `user_visible`: a change to what a user sees that no doc, ADR or ruling settles.
- `persistent`: installing anything that keeps running after the session ends.
- `owner_rules`: the owner's own rules: the delegation section, questions and settings.

### Outside GitHub drafts (t-3036, t-3037)

`yard outside ask --from <role> --repo <owner/name> --login <login> (--title <s> | --issue <n>) --text-file <f> [--why <s>]` is role-only under every identity-enforcement setting. The login is the intended personal account, supplied explicitly and checked against GitHub's authenticated login before any write. Configured repositories (case-insensitively), lanes, workers, the review worker, owner tokens and admin are refused.

The command writes an immutable `keep_list` question to the owner. It shows the repository, login, title or issue link, and entire exact text, with choices **Post it** and **Don't post**. `--why` is private context, never included in the posting link or comment. Text must say `AI-written` (or `AI written`) and name the asking role. Public text and title are refused, rather than rewritten, for the ticket publisher's known secrets, token shapes, home/worktree paths and host names (descriptions.md section 4), and email addresses. The error names the kind, not the value. Unknown or encoded secrets are not detected. A changed draft needs a new ask; neither the author nor another write path can edit the stored draft.

Only the owner's explicit **Post it** option, without extra answer text, approves this exact question's `credentials` item through `approves(subject, item)`. A plain reply, “yes, but”, **Don't post**, a closed question, `--owner-said`, or `yard decision record` gives no approval. Posts in the draft's thread, including the owner's other answers and a note when closing, reach the asking role under the usual question-thread routing. In particular, typed yes/no replies do not select an outside question's option.

Approval writes a pending event in the answer transaction when `[github.outside]` is configured. A service-only sender commits a send-intent event before reaching GitHub, then makes at most one create-issue or create-issue-comment request, using the stored title and text unchanged. It checks the authenticated login first; a mismatch posts nothing. The resulting URL is posted in the thread and starts the asking role. GitHub's canonical owner/repository casing is accepted case-insensitively; the issue path and, for comments, issue number and comment fragment must still match. No command, role, lane or worker can obtain the personal token; `gh-token` continues to return only App installation tokens.

A missing or rejected key uses the manual handoff: a filled-in GitHub new-issue link, or the issue link and exact comment text to paste, saying **Nothing has been posted** and asking the owner to check the login. An unconfigured outside key gives this handoff immediately in the answer transaction. Clear GitHub refusals report the status and a bounded, redacted reason. A timeout, incomplete success response, server error or redirect after the write attempt says **May have been posted, look before asking again**. Startup reports that same warning for any intent without a result, even if the crash preceded the request. A store error does not end the sender: it logs a value-free notice and checks again on the next pass. Before processing new approvals, each pass settles unfinished intents with the uncertainty warning, so a failed result write cannot cause another send. No attempt is automatically retried, including rejected and uncertain attempts; a new attempt needs a new ask. Result and role wake-up commit together. Questions created by the earlier manual-only slice remain manual-only. The pending, intent and completion records are service-only thread events, requiring no migration.

The manual handoff uses a title-only new-issue link and the exact draft text to paste if the filled-in link exceeds 6,000 bytes. When the outside key is unconfigured, the owner's approval and immediate manual handoff start or message the asking role once; the generated handoff adds no second activation. With `[github.outside]` configured, **Post it** only queues the draft: the result, including a manual fallback, starts or messages the asking role, not the approval itself. Other replies follow the ordinary question-thread routing described above. A second answer is refused, and a restart cannot duplicate the handoff.

### Questions about a rented machine (t-3190)

`yard host rent` and `yard host delete` file an immutable `keep_list` question to the owner, as the chief of staff's role.
Yard's service writes both; a post of the same shape by a role or a job is refused, and so is a card or an edit on one.
Only the owner's own **Yes, rent it** approves `spend`, and only the owner's own **Yes, delete it** approves `deletion`, each for that exact question and without extra answer text.
The yes and what it records on the machine's row are saved in one transaction, so an answer that can't be recorded is refused.
A no, a yes with other words, `--owner-said` and `yard decision record` approve nothing (machines.md section 4).

### Commands by identity

`own` means the ticket the lane token was issued for. `held` means a ticket whose live claim is held by `run@<host>` for the worker's own host. Blank means refused. Every command below is refused over the network for role and admin identities, because their tokens are socket-only.

| Command | Owner (console) | Admin | Role | Lane | Worker | Review worker |
|---|---|---|---|---|---|---|
| `ticket show`, `list`, `ready`, `events`, `status` | yes | yes | yes | yes | yes | yes |
| `ticket new` | | yes | yes | yes | yes (flake and host tickets) | |
| `ticket close` | yes, console action | yes | yes | | held (after merge only) | |
| `ticket tier` | | yes | yes | | | |
| `ticket reopen` (move.md 4a) | | yes | yes | | | |
| `ticket edit` (descriptions.md, section 7) | yes, console title and body | yes | yes, any ticket | | | |
| `ticket priority`, `ticket new --priority` (order.md) | yes, priority only | yes | yes | | | |
| `ticket hold`, `ticket milestone`, `ticket label` | yes, console | yes | yes | | | |
| `ticket fixes-main`, `ticket new --fixes-main` (order.md) | yes | yes | yes | | | |
| `ticket block`, `unblock` | | yes | yes | | | |
| `ticket mark` | | yes | yes | | | |
| `note` (parks.md) | | yes | yes | | | |
| `park move` | yes, with passkey | yes | yes | | | |
| `park bundle` (parks.md 3b) | | any `workflow_edit` park whose taker's role shares `yardd`'s uid (section 5); otherwise the owner's park | the park's taker | | | |
| `unpark --ruling`, `--body`, `--ci-job`, `--waive-proof` | | yes | yes | | | |
| `unpark --model` (models.md) | | yes | yes | | | |
| `job cancel` | | yes | yes | | | |
| `job run` (harness.md, Helper jobs; the owner token too, above) | | | inside its activation; outside one, the role with `chief = true` only; `--edit` the latter only | | | |
| `journal add` (roles.md section 10) | | | inside its activation; outside one, the role with `chief = true` only | | | |
| `job wait`, `job kill` and `job output` on a helper job | | yes | the job's activation's role, or the job's caller | | | |
| `job retool` (worker.md, section 9; `--why` required, a `report` to the chief of staff when another name runs it) | yes | yes | yes | | | |
| `job show` | yes | yes | yes | | | |
| `job log` (contracts.md, A check or build job's log; read-only) | yes | yes | the role that owns the ticket's repo, and the chief | | | |
| `tools deploy` (worker.md, section 9; no grant) | | yes | yes | | | |
| `deploy pick`, `deploy status` (worker.md, section 9a; read-only) | | yes | yes | | | |
| `deploy start`, `deploy stop`, `deploy rollback` (worker.md, section 9a) | | yes | the role with `chief = true` only | | | |
| `backup now` (contracts.md, Off-host push; `yardd` only) | | yes | the role with `chief = true` only | | | |
| `state check` (contracts.md, Migrations) | | yes | yes | | | |
| `state rebuild` (contracts.md, Migrations; `yardd` only) | | yes | the role with `chief = true` only | | | |
| `host forget` (worker.md) | | yes | yes | | | |
| `host rent`, `host sleep`, `host delete`, `host list` (machines.md section 5; refused over the network; until renting is turned on all but `host list` answer "Renting machines isn't ready yet") | | yes | the role with `chief = true` only | | | |
| `caps` (repos.md) | | yes | yes | | | |
| `settings` (settings.md) | | yes | yes | | | |
| `cache clear` (repos.md) | | yes | yes | | | |
| `set`, `settings` (settings.md; chief-set values are held from other roles; admin- and owner-set values are held from all roles; a role sets a `repos.<name>.*` key only for a repo it owns; the two draft keys and removals of previously added deep paths need a ratified major post for the exact preview line) | | yes | yes | | | |
| `config reload` (settings.md) | | yes | | | | |
| `activation resume` (roles.md, startup-failure hold) | yes | yes | | | | |
| `role host`, `role move` (role-machines.md) | yes | yes | | | | |
| `slot run` (repos.md; a reviewer job's token too, for its own job on its host, copying nothing back: pipeline.md) | | | | own, on its host | held, not built: refused today | |
| `commitment add`, `done`, `drop` (roles.md) | | yes | own role | | | |
| `lesson add`, `rescope`, `retire` (roles.md) | | yes | own role | | | |
| `commitment list`, `lesson list` (roles.md) | yes | yes | yes | yes | yes | yes |
| `miss` (roles.md) | yes | yes | yes | | | |
| `claim` | | yes | | | holder `run@<host>` only | |
| `run` | | yes | yes | own | held | |
| `ack` | | yes | yes | | | |
| `ticket place` (pipeline.md, P7; `--decision` on the ticket required) | | yes | yes | | | |
| `pipeline check` (pipeline.md, P7; `pipeline show` is every identity's) | | yes | yes | | | |
| `stats pipeline` (pipeline.md section 6, D-233-1; it only reads, and its figures are token counts) | yes | yes | yes | yes | yes | yes |
| `unpark` | yes | yes | yes | own, park reason in {`job_failed`, `merge_conflict`, `ci_failed`, `head_moved`, `pass_failed`} | | |
| `unpark --note` (role decision) | | yes | yes | | | |
| `answer` (role decision) | | yes | yes | | | |
| `settle` | | yes | yes | | | |
| Owner answer (decision kind `owner`) | yes, with passkey | | | | | |
| `pause`, `resume` | yes, with passkey | yes | yes | | | |
| `outside ask` (immutable draft approval, above) | | | yes | | | |
| `post`, `read`, `wait` (board, stage 2) | note or answer, with passkey | yes | yes | `read` and `wait` only | | |
| `export --topic` (a `read`: allowed to exactly the callers `read --topic` allows; contracts.md, Board) | yes | yes | yes | yes | | |
| `resolve` (a thread on the board) | yes | yes | yes | | | |
| Ratify a team decision (stage 2) | | | yes, not its own | | | |
| Append conductor events | | yes | | | held, not `review.done` or `verify.done` | `review.done`, `verify.done` for tickets yardd sent it |
| `gh-token` (agents App installation token) | | yes | configured repos naming the role as `role`, import `triage` or `second_review.role`; the chief gets every configured repo. Conductor permission set; `workflows` only with the grant and when requested (section 5) | own repo, `contents` read | any configured repo, conductor permission set | repo of a ticket yardd sent it, `contents` read |
| `repo look` (repo-add.md section 4; it only reads) | | yes | any repo for the chief; the repo's `role` for that repo | | | |
| `gh` (the report of what `yard gh` sent, for the call log; order.md) | | yes | yes | no | no | no |
| Restart a role, restart workers, stop a lane | yes, with passkey (console buttons) | yes (CLI) | yes (CLI) | | | |
| `token issue`, `list`, `revoke`; `owner enroll`; `review trust-on` | | yes | | | | |
| Issue an enrolment code from a signed-in device (section 4; not built) | yes, always with passkey | | | | | |
| Post the `yard/review` status | Nobody asks for it: `yardd` posts it from records whose actor is `worker:review` (section 5) |||||
| `repo look`, `repo status` (repo-add.md; not built) | | yes | the chief and the repo's role | | | |
| `repo add`, `try`, `on`, `remove` (repo-add.md; not built) | | yes | the chief. `on` only asks the owner | | | |
| `repo rules` to read; `--set`, `--withdraw` (repo-policy.md; not built) | puts a proposal in force, by a signed press | yes | the chief and the repo's role. `--set` only asks the owner | | | |
| `repo checks --add`, `--remove` (repo-policy.md; not built) | | | the repo's role, with a ratified decision | | | |
| `ticket ask-merge` (repo-policy.md; not built) | | yes | the chief and the repo's role. It approves nothing | | | |
| Approve a merge in a repo with `merge_approval = "owner"` (repo-policy.md section 4; not built) | yes, by a signed press on the card | | | | | |

Commands this design adds (`token`, `gh-token`, `gh`, `credential`, `owner`, `review trust-on`) enforce their rows under every `enforce` value. Only commands that existed before this design get the `warn` period.

The unpark list leaves out `round_limit`, `spend.stopped`, `questions` and `surveyor`: those are brakes or role decisions, and a lane lifting them would defeat them.

Roles are team mates who run the factory. A role may do everything except what is kept for the owner, so the Role column is one permission set, `role`, and every configured role holds all of it, a repo's role and the chief of staff alike:
- Every configured role gets a token with identity `role:<name>`, and a role named only in the config (such as `coordinator`) holds what any other role holds.
- A host's ceiling is not a role's: a role raises or lowers a host's lane and build caps, and the effective cap is never above the `capacity` in the worker's own file (worker.md section 6). On a host short of memory or disk that file is the bound that keeps a raised cap from taking the host down, so a ceiling the owner has stated for a host is written there when the host is set up. A host with no worker (worker.md: `yardd`'s own host, in process) has no such file: its ceiling is `[hosts.<name>] lanes` and `builds` in the config, which no role edits, and a role's cap takes effect only at or below them.
- No role command destroys work that cannot be got back. Closing a ticket that has not merged keeps the worktree's state, uncommitted work included, for 30 days (Closing a ticket saves its work, below).
- Undoing another role's act says so. `yard resume` of a pause another role set, and stopping a job (`yard job stop`, which the table's `job cancel` row and parks.md name `job cancel`), take a required `--why`; the role that paused, or the role that takes the `stopped` park (the ticket's repo's role unless a `parks` list holds `stopped`, parks.md), gets a `report` with it. The act is not refused: the reason and the report are what keep two roles from working against each other unseen. A pause stays its setter's: a second `yard pause` from another name is refused and changes neither the pauser nor the reason, so a bare `resume` cannot lift what the owner or another role set by pausing over it first.
- No command is split between roles. Which role is asked first is a separate thing: a park names its taker (parks.md section 2), a new thread goes to the triage role. Those say who is expected to act, and any role may act.
- What a role does not hold is what is kept for the owner: issuing and revoking tokens, enrolling a passkey, `review trust-on`, the App keys, a token that can push workflow files (below), a role's `max_tokens_per_day`, the config file, the authority file and any edit of a role's charter that gives more power in its `## May decide` section (every other edit, a reword of that section included, changes by a ratified team decision, roles.md section 1), and making a guard allow more (a guard is whatever refuses an agent's command: a harness's permission rules, its classifier, a hook or fence script). Making a guard refuse more is a role's.
- A guard that refuses wrongly does not stop the work. When a job is refused a command that is not kept for the owner, a role may rule the refusal false, and once a second role has ratified that decision the job runs the same command once more, or a role does it for the job from outside the lane's worktree, and the record says so (A false refusal is overridden by a ratified decision, below). When the role is refused as well, it goes to the owner. The guard itself is not edited, and a command kept for the owner is never overridden. A setting the owner made by hand (a priority set in the console, a thread the owner started) is changed only by the owner; a role that wants it changed asks.
- A lane sets no ticket's priority, under every `enforce` value: yardd refuses a lane token's `ticket priority` and `ticket new --priority` whatever `--by` it types, and the store refuses a `--by` naming a lane. A level `owner` set is changed only by `owner`; a role's change is refused, naming `owner` (order.md, section 2). Nor does a lane set or clear the `fixes_main` mark: `ticket fixes-main` and `ticket new --fixes-main` from a lane token are refused the same way (order.md, section 4).
- `own role` in a cell means the role acts on its own rows only: a role's commitments and lessons are its own memory, and another role asks it by a post. It is not a permission kept from anyone.
- Lanes, workers and the review worker are not roles. Their columns are unchanged.
- No row releases a claim by hand. A ticket's claim is a lease: when its holder dies the lease runs out and the next claim replaces it (contracts.md, Store). Per-ticket file claims are cut (spec section 6), so there is none to leak.
- A post sent with `--direct` carries the sender's own identity from its token, as every post does; the flag changes delivery, not the sender, so it needs no row.
- A lane posts nothing to the board. It asks through its job's result, which parks (parks.md section 3), so the board's refusal of a sender `lane:t-<n>` is the intended rule and the `post` row's Lane cell is read as `read` and `wait` only.
- `workflows` is the one grant: a `gh-token` that carries the `workflows` permission (section 5). It is a wider credential, so who holds it is the owner's to set, in `[roles.<name>] may`. No role holds it by default (D-1708-1). Any other name in `may` or `may_not` fails the config load.

Every use of a role command is recorded with its actor, which is what bounds it; a command is not split between roles, so a role with the problem in front of it never waits for another role to run one command.

- Records, `--by` and the board carry the bare role name; `role:<name>` is the token's identity only. An old token row that carries the bare name `surveyor`, `flywheel` or `switchyard` is read as `role:<name>`, and either spelling revokes it; nothing is reissued. Those names are no roles unless the config names them, so such a token is refused as a retired role's.
- A role holds the grants its `may` lists, less those its `may_not` lists, and none by default. `workflows` is the only grant.
- `token issue` for `role:<name>` is refused when the config has no `[roles.<name>]`. A live token whose role has left the config is refused as `unauthorized`. The config file is admin's, so adding a grant is the owner's step.
- A role token is accepted for every row of the table whose role columns say yes, whatever the role's name.
- `park move` and `unpark --ruling`, `--body`, `--ci-job`, `--waive-proof` are accepted from a role that is not the park's taker; the record carries the actor. The taker is still who the park is for.
- `yard caps` raises and lowers for any role. It prints the effective cap beside the one asked for when they differ.
- A role may run the CLI forms of restart a role, restart workers and stop a lane (console-api.md), `yard activation start` (roles.md), `yard session record` (roles.md), `yard import github` (move.md), `yard ticket edit` on any ticket (descriptions.md), `yard work open --stream` and `yard topic place` (console-api.md). Each is open to a role by its own command's authorization, which is by command and not by flag.
- A role acts on its own rows of `commitment` and `lesson`: it is refused `commitment add --role <other>`, `done` and `drop` on another role's commitment, `lesson add --role <other>`, and `rescope` and `retire` on another role's lesson. `commitment list` and `lesson list` stay open to all. Admin keeps `lesson add`, `rescope` and `retire`.
- A lane token is refused `post`, and a lane's thread `resolve` is refused with it. Its `read` is not refused.
- A lane token and a worker token are refused everything the Lane and Worker columns refuse. A job's retry under a ratified decision (below) is a job following its brief, not a wider token.

### Reads by identity: helpers, the owner token and session logs

What each identity may read, as the code admits it. The lists are the code's: `authorize` in `yard/src/service/authz.rs` applies `cli::reads_only` (`yard/src/cli.rs`) and then the table above.

- **A `--slot` helper's token** (`helper:<key>`). `authorize` refuses it every command `reads_only` does not name, except `build slot` (`HELPER_ONLY`). It reads: `guide`; `ticket show`, `template`, `list` and `ready`; `events`; `waits`; `status`, without `--role` or `--note`; `stats`; `flake`; `card check`; `pipeline`, except `check`; `milestone list`; `work list`; `shelf ls`; `commitment list`; `lesson list`; `role mark`, without `--glyph` or `--colour`; and the entry reads. It is refused the board (`read`, `wait`), `search`, `query`, `page` (every command), `find`, `export --topic`, `journal`, `ledger`, `session`, `activation`, `file get` and `file read`, `job show`, `job wait` and `job output`, `topic list`, `owner list`, `token list`, `pipeline check`, and `deploy pick` and `deploy status`. The test `a_slot_helper_token_runs_builds_and_reads_and_writes_nothing` (`yard/src/service/authz/tests.rs`) checks that boundary.
- **The owner token** (`owner_token_may`, `yard/src/service/authz.rs`). It reads: `ticket show`, `template`, `list` and `ready`; `pipeline`, except `check`; `events`; `status`, without `--note` or `--role`; `card check` alone (`card withdraw` is a write, so it is refused); `waits`; `stats`; `flake`; `read` and `wait`; `archive`; `search`, `query`, `page check`, `fill` and `list`, and `find`; `settings`; `export --topic`; `milestone list`; `work list`; `shelf ls`; `role mark`, without `--glyph` or `--colour`; `commitment list`; `lesson list`; `ledger list`; `journal`, except `add`; `file get` and `file read`; `session list`, `show` and `search`; and `activation brief`, `list`, `show` and `cost`. A role token has four reads it does not: entry reads, `topic list`, `deploy pick` and `deploy status`, and `job show`. The owner token is refused all four. `status --role <role>` is a write of that role's status, so `owner_token_may` refuses it under every `enforce` value, as it refuses `card withdraw`.
- **Session logs and activation views.** The console's activation list, `GET /api/roles/{name}/activations` (`activations` in `yard/src/service/console/roles.rs`), is readable by any console reader: the owner's session, or any role's token. It gives each activation's id, subject, ticket, end reason, whether it resumed, its start time, token counts and a short hash, and each day's usage. It carries no transcript. The session runs and transcripts are read by the store's reader rule, `READABLE` in `yard/src/store/session_read.rs`, behind `GET /api/tickets/{id}/sessions`, `GET /api/sessions/{run}/events`, `GET /api/sessions/search` (`session_reader` in `yard/src/service/console/sessions.rs`), and behind `yard session list`, `show` and `search`. The owner and admin read every run. A role reads every run except another role's direct-message session (`kind = 'dm'`), so a role's log is not limited to its own runs. A lane reads the author side of its own ticket's runs, unless the run or its ticket is outside text.

### Stopping a job

`yard job stop` requires `--why`. It reads the worktree's head and the paths of its uncommitted files before it stops the job, and records them and the reason on `job.stopped`. It sends the role the ticket parks `stopped` for (the ticket's repo's role unless a `parks` list holds `stopped`, parks.md) a `report` with the reason; none when that role is the stopper. A worktree that cannot be read stops nothing and the command fails with the error: a worktree that is absent has nothing to record. `job cancel` is accepted as another name for it, so the designs' wording works. No other command stops a job without these. A job still queued for a build slot does not wait for one to end (t-1533): the stop takes it out of the queue, no later ask gives it a slot, and a check that never started ends at once, so the ticket parks `stopped` while the slots are still full. The stop a `ticket close` makes records `job.stopped` with reason `ticket closed`, the head and the paths, and sends no report. `yard resume` of a pause set by another name requires `--why` and sends that name a `report`; a resume of one's own pause needs none.

### Closing a ticket saves its work

`ticket close` on a ticket that has not merged first saves any work of its own.
The close stops any job of the ticket that has not ended, snapshots the worktree as it stands, uncommitted and untracked files included (ignored files left out), as the conductor does for `refs/yard/wip/<branch>`, and when there is work to save pushes a commit to `refs/yard/closed/<ticket>` on the remote before the PR is closed and before after-merge removes the worktree, the branch and the wip ref.
A try saves again while the worktree is there, so a retry after a later step failed puts what changed since in the ref.
A PR GitHub shows merged outside yardd has its work on main and saves nothing.
The commit is made as the wip commit is, without moving the branch, the index or any file.

If the snapshot has the same tree as its newest main ancestor, the ticket has no work of its own to save: nothing is pushed and ticket show names no saved work.
Otherwise the saved commit takes current main's version of each workflow the ticket did not change since that ancestor, including additions and deletions, while preserving its own work and leaving the branch and worktree untouched.
A workflow the ticket changed still follows the workflow-edit park rule.

When the branch or either saved-work ref is deleted, yard names the commit it inspected in a lease. If the ref moved, yard keeps it and reports the ref and its new commit; a retry does not silently adopt the new commit as its deletion target. A ref already gone is success, including after a lost answer. The worker uses the same rule. A successful deletion clears the guard; an interrupted or failed deletion keeps it until yard observes the ref gone, so a later retry cannot silently adopt a moved ref. A ticket reopened after a completed deletion can therefore close again.

When the commit or the push fails the ticket is not closed and nothing is removed: the worktree, the branch and the wip ref are as they were, the stopped job stays stopped, and the ticket parks `job_failed` for the closer with the push's error (a save that changes a workflow parks `workflow_edit` instead, parks.md section 3b). When `yardd` requested the close, the park uses normal `job_failed` routing instead: `yardd` is not a role that can take it. A second `ticket close` tries the close again, and `yard unpark` ends the close request: the stopped job's step runs again, and a later `ticket close` asks for the close anew. A ticket with no worktree has nothing to save. `yardd` deletes a `refs/yard/closed/` ref 30 days after the close completes (`after_merge.done`), not after the save. `yard ticket show` on the closed ticket prints the ref when work was saved. On startup the cleanup reads all due saves; later ticks read completions newly past the retention cutoff and retry failed deletions after checking they are still due. A ticket reopened and closed without a new completion event may keep its ref until the next yardd start (D-2434-3).

When the close is done (D-830-1, t-830). A ticket with nothing on a host or on GitHub to save or close (never placed or claimed, no branch, no PR, no merge, no job unfinished) closes in the command's transaction, which prints `t-N closed`. Its issue, if yard publishes one, is noted and closed by the next sync (`after_merge.done` carries `note_owed` until `after_merge.noted` is recorded), since the command does not call GitHub. Any other ticket not running a job keeps the request: `yardd`'s next pass carries it out, on the worktree's host, and needs no free lane, no fit and no free host; it prints `t-N close requested; yardd's next pass closes it`. A ticket never placed closes on the service host, or on any connected host listing its repo while that one is down. A ticket with a job running closes when the job ends. Rejected: saving in the command, since the save runs on a remote host and the command would block on it; and closing at once without the save, since that drops unsaved work.

A ticket whose repo the config no longer names (t-1776, D-1776-1) closes with no git and no GitHub call: nothing is saved to `refs/yard/closed/`, and its worktree, branch, PR and issue are left as they are, which the command's answer says. Its unfinished jobs are stopped on their execution hosts, including the review worker for an ordered trusted review, recorded stopped once with `why` `ticket closed` and `by` the closer, and ended. A job whose host has left `[hosts]` is ended `lost`, naming the host. A stop that fails, or a host that does not answer, leaves the ticket open with its close requested, and the next tick tries again. The ticket closes once no job of it is unfinished, and its open waits close with it. A pass of the ticket still running in yardd ends first, so the close does not run beside it.

Closing into another ticket (t-890). `ticket close <t> --into <ticket> --note <why>` closes `<t>` as covered by another ticket, and `--note` is still required. The target must be another open ticket of the same repo: the command refuses the ticket itself, a closed target and a target in another repo, and writes nothing then. The close's `close.requested` records the target as `into`. When `<t>` is a flake ticket (move.md section 4a), every test it tracks moves to the target in the same transaction: a `flake.filed` on `<t>`'s record names the test, the target as `ticket` and `<t>` as `from`. The target need not be a flake ticket. A later sighting of the test files no new ticket while the target is open and is noted on the target (`flake.sighted`), and once the target closes, the test follows that close as for any flake ticket. Without `--into`, a close is as above.

### A false refusal is overridden by a ratified decision

This is the one change to what a lane's job does: it runs a refused command once more when told to by a ratified decision, or goes on after a role has run it. A lane's own permissions do not change.

A refusal of a command that is not kept for the owner may be overridden (parks.md section 2, the `denied` row):

- `yard unpark <ticket> --override --decision <D-name>` is accepted only when that decision is recorded on the ticket, has been ratified by a role other than the one that recorded it (never a lane), and its text contains the park's recorded `command` byte for byte. It is refused otherwise, naming what is missing.
- A linked ticket decision post qualifies when it was posted major and its addressed role ratified it, including an existing ratification; an objection, retraction or replacement disqualifies it, as does a minor post even if later promoted by a ratification.
- The job's next brief carries the decision, its ratification and the command, and tells the job to run that command once, word for word. A second refusal in a row of one job's command parks `denied` again with `refused_twice: true`.
- Under the same ratified decision a role may then do what the command would have done, itself, within these limits. The decision says why the refusal is false. The command touches only the ticket's branch or its wip ref, and is one of these kinds: a push of the ticket's own branch that is not forced, after the role has read the diff and it changes no workflow file; `gh pr create`, `gh pr ready` or `gh pr comment` on the ticket's own PR, with any body file read by the role first; a `yard` command. It is never a merge.
- The role never runs anything with the lane's worktree or clone as its directory or its git directory: a job can plant a hook, a credential helper or an ssh command in that repository's config, and it would run with the role's credentials (section 3's isolation rule). So a push is made from the role's own clone: it fetches the commit by its hash from `refs/yard/wip/<branch>` on the remote and pushes that hash to the ticket's branch; the `gh` and `yard` commands are run word for word from outside the worktree. A `git fetch` a job was refused is not a role's to run; it goes to the job's retry or the owner.
- It is never a build, a test, a script or anything else that runs code the job wrote (that code would run with the role's keys and home directory), never a kill, and never a read or write outside the worktree; a command of any other kind goes to the owner. Paths are absolute, since `~` and a relative path mean a different place for a role than for a lane. The role that runs it is the one that made the decision or the one that ratified it. The role's own standing instructions must allow it to run a command another session was refused; where they do not, the park is moved to the owner instead.
- `yard unpark <ticket> --override --decision <D-name> --ran` records `override.ran` {`command`, `ran` (what the role ran, when a push from its own clone differs from the job's words), `by`, `decision`} and lets the job go on without running it. `--ran-as <text>` supplies the `ran` field, recorded as given. `yardd` accepts `--ran` only for the commands parks.md section 2 lists, which is narrower than the kinds above; a role files a card for the rest. A role may also take this path at the first refusal, when the job has no way to run the command.
- When the role is refused too, that is final: the park is moved to the owner with the command and both refusals.
- A decision covers one refusal. The same command refused again on the same ticket, word for word, may reuse it. No decision stands for a kind of command, because that would be a guard that allows more.
- The second false refusal of the same command by the same guard, on any ticket, files a ticket on the guard: the acting role files it, and `yardd` only records the refusal line verbatim.

An override is never: the command reworded, split or wrapped to get past the guard; a command kept for the owner; a command run for the job with no ratified decision naming it; an edit that makes the guard allow more, which is the owner's. Making a guard refuse more is a role's.

## 2. Tokens

### Format and storage

- A token is `yard_<kind>_<base32 of 32 random bytes>`, `kind` one of `role`, `lane`, `worker`, `owner`. The prefix lets leak-scan find one.
- `yardd` prints a token once, at issue. The store keeps only SHA-256 of it. A slow hash adds nothing for 256 random bits.
- Table `tokens` (migration `0012_tokens.sql`):

| Column | Meaning |
|---|---|
| `id` | Row id |
| `identity` | `role:<role>`, `lane:t-123`, `worker:mac`, `worker:review`, `owner` |
| `hash` | SHA-256 of the token, unique |
| `scope` | JSON: `{"review": true}` for the review worker; empty otherwise. Permissions come from the identity and the table above, not from per-token lists |
| `bind_uid` | Unix uid the token is accepted from over the socket; NULL accepts any uid. Set for role tokens; a role token is refused over the network. Never set for the owner token |
| `ticket_id`, `claim_gen` | Lane tokens only: the claim it was issued under |
| `created_at`, `expires_at` | Unix ms; `expires_at` NULL for lane tokens (the claim bounds them) |
| `revoked_at`, `revoked_by` | Set by revocation |
| `last_used_at`, `last_used_from` | `socket:<uid>` or `net:<address>` |

- `claims` gains `gen`: a number taken from a store-wide counter in the claim's own transaction and never reused, even after the claim is released. `claimed_at` cannot serve: it is the clock in milliseconds, so a claim released and taken again in the same millisecond gets the same value.
- `tokens` is mutable. Issue and revoke are also appended to a new append-only `audit` table (`seq`, `actor`, `action`, `subject`, `at`), since `events` is per ticket.

### Issue, scope, expiry, revocation

- Role tokens: `yard token issue --identity role:<role> --bind-uid <uid> --expires-days 90`, run as admin. The owner puts the printed token in the role user's token file (mode 0600).
- Worker tokens: `yard token issue --identity worker:<host> --expires-days 30`. The worker calls `yard token rotate` when less than 7 days remain; rotate stores the new token with `replaces` naming the caller's token and leaves the old one live, so a lost reply loses nothing. The new token's first use revokes the old one in the same transaction. A rotate revokes any earlier unused replacement, so at most one unused replacement is live (#98).
- The owner token: `yard token issue --identity owner [--expires-days N]`, run as admin, never with `--bind-uid` (refused), lifetime `worker_token_days` by default. Several may be live, one per place the owner's sessions run. It is revoked with `yard token revoke` and rotated with `yard token rotate` like a worker token. Minting it and holding it (the token file, mode 0600, or `YARD_TOKEN` in the session's environment) is the owner's step; yard never issues one by itself.
- Lane tokens: issued by `yardd` only, never by a command (section 2, "A lane's token").
- Every request looks up the hash. Missing, expired or revoked is `unauthorized`, with no detail about which. There is no cache, so revocation is immediate.
- `yard token revoke <id>`, `yard token revoke --identity <name>` (every live token of that identity) or `yard token revoke --all`. `yard token list` shows live tokens with `last_used_at` and `last_used_from`, never a hash, and lane tokens with their ticket. Each of `issue`, `revoke` and `rotate` writes an `audit` row in the same transaction. `token issue`, `list` and `revoke` are admin only, and `rotate` acts only on the caller's own token, under every `enforce` value.
- Default lifetimes are config keys: `[identity] role_token_days = 90`, `worker_token_days = 30`. Config load requires `worker_token_days` of at least 14, so a new worker token is never born under the rotate threshold.
- `[identity] enforce = "off" | "warn" | "on"`, default `off`. Unknown values are a config error. Under `off` and `warn`, every request that existed before this design runs as before; `warn` logs a `--by` or `--holder` that differs from the actor.

### How the CLI sends it

- `Request` (the socket's JSON line) gains `token: Option<String>`. Over the network the token is the `Authorization: Bearer` header and the body is the same `Request` without it.
- The CLI reads the token from `YARD_TOKEN`, else from `[client] token_file`. It sends no token when it has none; the admin path needs none.
- `yardd` reads the socket peer's uid (`SO_PEERCRED` on Linux, `getpeereid` on macOS). Peer uid equal to its own uid is `admin`. Otherwise the token decides, and a token with `bind_uid` must match the peer uid. No token from another uid is the actor `uid:<n>`, which no rule counts.

### The network API

- `POST /v1/command` is served on `[console] listen`, which `yardd` refuses unless it is loopback. It takes only a bearer token, so a session cookie with no bearer is refused; it sends no CORS headers and skips the console's `Host`, `Origin` and session checks.
- It takes a `Request` without `token` and `Authorization: Bearer <token>`, and answers like the socket. Role tokens and requests with no token are refused here, whatever `enforce` says, except a role token bound to a running activation, which an activation's job on `yardd`'s own host reaches it with. A role that runs in its own account (section 3, A Unix user per role) has no such exception: its token is used over the socket only. The owner token is accepted here, for the commands it may send (section 1).
- Config `[client] url`; the CLI uses it when set and the socket otherwise.
- The worker keeps its TCP protocol and its `worker_token` file; the bearer check is `/v1/command`'s alone.
- A worker on another host starts each job with `YARD_URL` set to the API's address and the lane's token in `YARD_TOKEN`, and with no yard config path. It runs each git command the conductor sends in a worktree with the same `YARD_URL` and the lane's token, never its own; it pushes from its own repository with its own token (section 5).
- Every git process yard starts, a job's and the conductor's, on any host, runs with `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL` naming a file yard owns that sets `yard credential` as the only helper for `github.com`, so git never asks a helper from the host's own config. That covers git and nothing else: until migration step 5 a job runs as the host's user and can use that user's logins directly (`gh auth token`, for one). Only the separate user of step 5 takes them out of a job's reach, so a host other than `yardd`'s needs step 5 as well as the network API before it runs lanes.
- `yard credential` and `yard gh-token` use `YARD_URL` when it is set, the config's `[client] url` next, and the socket last. `YARD_URL=socket` is the config's socket, whatever `[client] url` says: a job in a role's own account runs with it (section 3). The rest of the CLI does the same: the environment wins over a config, so a role or lane user needs no copy of `yard.toml` to reach `yardd` (t-350, D27). The network API needs a token: a caller with `YARD_URL` and neither `YARD_TOKEN`, `YARD_TOKEN_FILE` nor `[client] token_file` fails naming what is missing, and never falls back to the socket. `yardd`'s own git removes `YARD_URL` and asks with `credential --socket`, which always uses the config's socket.
- Until the network API and migration step 5 are both in place, no ticket is placed on a host other than `yardd`'s: the conductor pushes for every ticket, and on such a host that push would use whatever login the host holds, and so could any job.
- A job `yardd` starts on its own host with a lane token, or an activation's job, reaches `yardd` the same way: `YARD_URL` set to `[client] url`, or else `http://` and `[console] listen`, and no `YARD_CONFIG`, so its `yard` is the lane, never admin by the socket. With neither address set such a job does not start, and `yard doctor` fails. `yardd`'s own git gives its helper the config `yardd` was started with and no `YARD_URL`.
- The global file is rewritten before each git process yard starts whenever it differs from what yard writes, and no git process starts when it cannot be written: a job's edit lasts until the next process at most, and keeping a job from writing it is migration step 5's. Its `url."https://github.com/".insteadOf` lines turn GitHub's two ssh addresses into https, so they go through the helper, and `GIT_ALLOW_PROTOCOL=file:https` refuses every other ssh remote, so the host's own key or agent signs nothing; the install guide clones over https. Git's `GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS` and `GIT_ASKPASS` are dropped from the environment of each process, since they would add a helper or an answer after the file.
- A lane token that cannot be issued for a launch or a git call, because the store cannot be opened or written, fails that launch or call with the store's error: nothing starts with no `YARD_TOKEN`. A ticket with no live claim has no token and is sent none.
- At most `MAX_WAITS` (8) `wait` commands are served at once on `/v1/command`, which leaves 56 of the 64 commands it answers at once for every other command; the console's own requests have a cap apart (`console-api.md`, Connections). A wait past it is answered 503 with a `retry` message at once.

### A worker's token on its link

A worker has one token, in its `token_file`, and sends it two ways: on its link, where `register` carries it, and on the network API and the socket, as a bearer resolved in the tokens table as `worker:<host>`. Both checks see one issued token, so a revoke cuts both and the worker can rotate.

- At `register`, `yardd` resolves the token in the tokens table. A live token whose identity is `worker:<host>`, for the lane host that registers, is accepted. Any other is `refused`. The review worker registers with the `worker:review` token, resolved in the table, under the trust checks of section 5.
- A connection accepted on an issued token is served only while that token is live, on every line from the worker, not heartbeats alone. A line's token is read and its effect made while the connection's lock is held, and a revoke takes that lock of every connection, one still in its registration included, before it commits and keeps it until each connection that held a revoked token is closed. So a line in flight has its whole effect recorded before the revoke commits, a line that comes after is not taken, and no line's effect is made after a revoke committed. A `finished` is recorded in the connection's table under that lock; what `yardd` does with the record later is the same as for a `finished` that arrived before the revoke. The same holds for the first use of a rotated token, which revokes the token it replaces. The first line after a revoke or the expiry is not taken and `yardd` closes the connection. `yardd` does not wait for the worker to speak: a revoke closes that worker's connection as part of the revoke, and `yardd` reads the token again before each order it sends and closes instead of sending when it is no longer live. The check and the write of an order are one step under the connection's lock, so an order is written before the revoke commits, or not at all. The registration's own orders (the removal of a forgotten worktree) and the lines it reads while it waits on them are under the same lock, and a link on the file is closed at its first heartbeat after a row appears there too. A holder that goes quiet gets no order and no lane token. An expiry with no traffic either way is caught at the next order or line, and by the 45 s silence rule at the latest.
- While the store holds no token row for `worker:<host>`, live or not, `yardd` compares the token with the file `[hosts.<name>] worker_token` names, so an install that has issued nothing still connects. That host's entry in `yard status`, its line in `yard doctor` and the console's host row say "worker token not issued: its pushes are refused". A connection accepted on the file is held on the file: its heartbeats are acked. When a row for `worker:<host>` first appears, `yardd` closes that connection at its next heartbeat, and the worker registers again, with the issued token or to be refused. Once a row exists the file is not read for that host again, and a token that equals the file but is not the issued one is refused.
- `registered` and each `heartbeat_ack` carry `token_expires_at` for a connection accepted on an issued token, so the worker knows its token's end from its first registration and after any restart, without `token list`, which is admin's.
- The worker rotates as "Issue, scope, expiry, revocation" says: with less than 7 days left it calls `yard token rotate`, and never within a day of its last rotate that ended in `registered`. A rotate that did not get that far, a lost reply or a `.next` that could not be written, does not count and is tried again at once with the backoff, so a token near its end is not left waiting. It writes the new token to `<token_file>.next`, with the same owner and mode, and syncs that file and the directory. The worker gives `.next` to no process it starts. On a host where jobs run as the worker's user a job can read `.next`, as it can read `token_file` (below); if one uses it early, the old token is revoked, the link closes, and the worker's next try registers with `.next` by the rule that follows. The cost is one dropped link, and that job gained nothing it could not already reach. Such a job can also delete or overwrite either file at any moment, a power loss in the middle of a rotate included, and no order of writes guards a file against its own user: on that host a lost worker token is repaired by issuing a new one (below), and the two users of migration step 5 are what prevents it. The worker then closes its link and registers with the new token. That `register` is its first use and revokes the old one, so the link is never held on a revoked token. Only after `registered` does the worker rename `.next` over `token_file` and sync the directory, and the token is its own, for its pushes and every process it starts, only once both are done. When the rename or the sync fails the worker serves nothing on that connection and its pushes keep waiting; it hangs up, and the next register, with `.next` or with the renamed `token_file`, does it again. A `.next` an earlier try left, which may be read-only, is removed and written again, never reopened for writing. A rotate that starts while `registered.stop` is still being served hangs up on that connection as well. Jobs run on through the reconnect, as through any other (worker.md section 5). The worker's own pushes are the one thing that carries its token: it starts the rotate only when none is running, starts none until `registered`, and a push that still fails `unauthorized` just after a rotate is run once more with the new token. A push that arrives during the rotate waits for the token, and when the rotate hung its connection up meanwhile it runs over the link of the connection that registered with the new token, so it lands with that token.
- When both tokens are dead, revoked or expired, nothing the worker holds can register, and it keeps trying both, changing nothing on disk. Admin issues a new token into `token_file` (below); the worker reads the files again at each try, registers with it, and removes the dead `.next` once `registered` has come back.
- At every start, and whenever a rename or a sync failed, the worker goes by what is on disk: when `.next` exists it registers with that token first, and with `token_file`'s when that is refused. `refused` does not say why (contracts.md: a refusal before authentication says nothing more), and a refusal can pass, as when the host is still connected, so a refusal alone removes nothing: while both are refused the worker keeps both files and goes on trying each in turn, with its backoff. Whichever is accepted ends up as `token_file`. A `.next` is removed only after the other token has been accepted and `registered` has come back, so the worker never deletes a token while it holds no accepted one. Both files are whole and durable at every point, so a crash, a power loss, a lost reply or a failed rename leaves a worker that registers at its next try. A failed write of `.next` leaves `token_file` as it was and the rotate is tried again; the unused replacement is revoked by the next rotate, as "Issue, scope, expiry, revocation" says.
- The worker reads its token from these files and holds it in memory. What it starts with its own token, the pushes from its bare repositories, gets the token in that process's environment and does not read the file. So `token_file` lives in a directory of the worker's own, which a rename and `.next` need: INSTALL.md puts it at `/var/lib/yard-worker/worker.token`, and an install that has it in `/etc/yard` moves the file and changes the key; `yard check-perms` expects it there. A worker whose `token_file` sits in a directory it cannot write starts, and says so on its `yard doctor` line ("cannot rotate: <dir> is not the worker's to write"), since its token still works until it ends. The worker can rotate when its user, the owner of `token_file`, can write and search the directory by the directory's mode, as its owner, through its group or as anyone; `yard doctor` checks that and not who owns the directory.
- A worker token with less than 7 days left is named, with the days, in the same three places as the line above. The days are those of the token the worker holds: a replacement that no one has used yet does not count, so a lost reply or a `.next` that could not be written shows there, and when the held token ends the places say expired, however many days that replacement has. A worker that could not rotate shows there before it stops.
- A worker whose token expired cannot rotate: a host that was off past the token's end comes back refused. The three places then say "worker token expired: issue a new one with `yard token issue --identity worker:<host>` and write it to the worker's `token_file`". Issuing is admin's, as for the first one.
- An issued worker token is worth what section 5 gives a worker: GitHub tokens with the conductor's set. On a host where the runner is the worker's own user, every job can read `token_file`, so every job there has that reach. Section 3 removes it on yardd's host by the two users of migration step 5, and on the Mac and every other lane host by `yard-worker` and `yard-lane`. A host with a worker and a runner on one user by hand still has it. `yard doctor` on a lane host, which reads `/etc/yard/worker.toml` unless `--worker-config` or `YARD_WORKER_CONFIG` names another, says so when the worker and the runner share a user ("jobs on this host can read the worker's token"), and INSTALL.md puts the two users before the issue step on every host, the Mac included.
- `[hosts.<name>] worker_token` stays: its presence says the host runs through a worker (worker.md section 8), which is how a single-host install and the rollback of worker.md section 8 are told apart, and it is the fallback above. The file it names need not exist: `yardd` starts without it, and at start reads only the files of hosts with no `worker:<host>` row, so a stale file of a host that has one stops nothing, and with no file and no row every `register` for that host is refused and the three places say "worker token not issued". So a new install starts `yardd`, issues `worker:<host>`, and writes the token to the worker's `token_file` only, in that order.

Where this shows elsewhere: worker.md section 2 resolves `register`'s token in the tokens table as `worker:<host>`, the file only while no row exists, and gives `registered` and `heartbeat_ack` a `token_expires_at`; `refused` is unchanged. contracts.md, `yard status` and `yard doctor` say "worker token not issued", or the days left under 7. INSTALL.md issues the worker's token and writes it to the worker's `token_file`.

### A role session's token

A role activation's token travels in memory in the launch order, including over a worker connection, and is added as `YARD_TOKEN` only to that session's process environment. The saved order omits it; an empty `tokened` marker records that the launch had one, so a restarted runner treats the lost token as it does a lane job's. A warm-up has no role token. Existing job files are not rewritten: any role tokens they hold die with their sessions and are not used as launch credentials.

### A lane's token: launch to close

1. At each job's launch, once the start is past the spend brake, the build cap and the stop fence, `yardd` mints a lane token for `lane:t-123`, records `ticket_id` and the `gen` of the conductor's live claim, and sends it to the worker inside the launch order. The token's `scope` names the job's key: `yard job end` takes that job's key and no other, so a token kept from an earlier job ends no later one (pipeline.md, section 2). A lane token with no job in its scope, such as the one the conductor's git calls use, ends no job. A review, behaviour review or verify job gets a reviewer job's token in its place, identity `reviewer:t-123`, minted the same way and bound to the same claim, its scope naming the job: it permits `yard job end` on that one job and nothing else, under every `enforce` value, and dies when the job ends (pipeline.md (Reviewers)). The review worker's own token never reaches the job: the runner passes the launch's token alone. A helper job an activation or the chief starts with `yard job run --slot` gets a helper token, identity `helper:<key>` and prefix `yard_helper_`, its scope naming the job and its row naming the activation (none for a kept helper's or the chief's): it permits `yard slot run` for that one job and the helper reads listed under "Reads by identity" below, and nothing else under every `enforce` value. It carries no GitHub permission and is revoked when the job ends (harness.md (A role's helper jobs), With a build slot; t-1224).
2. The worker hands it to the runner (section 3), which puts it in the job's environment as `YARD_TOKEN` and nowhere else. Neither writes it to disk: the order file in the job dir is written without it. A failed check's rerun of its failing tests on the base branch is part of that check: the worker keeps the token in memory for it, so the rerun runs with the same `YARD_TOKEN`, and a check run launched with none has none, whatever `check_env` names. Only a check's token is kept, and only until the check ends; a model job's is never kept. A runner that restarts while a check runs has lost its token, which is never on disk. The check's own run under way, or its rerun, keeps its own, in its environment; a base run the restart interrupted starts again. The runner starts no test job, rerun or base run with none: it would fail to authenticate and could pass a base failure off as the lane's. The check waits, keeping its slot, while the gate mints it a new token under the same live claim, its scope the same job, and sends it to the runner, which keeps it in memory only (worker.md section 6a; t-2330). A check that can be given none, as on a worker that predates the call, fails marked `token_lost`, and the conductor runs it again once as a new job with a fresh token; a second token loss in a row on that head parks `job_failed` saying the token was lost. An unpark starts a new job with a new token.
3. A lane token is valid only while `claims` holds a live claim on its ticket with the same `gen`. So every way a lane ends kills it with no separate step to forget: `after_merge.done` and `yard ticket close` release the claim, and an expired lease or a new claim kills it, because a new claim always has a new `gen`.
4. `yard lane stop`, and the console's Stop, park the ticket with reason `stopped` and keep the claim, and revoke the lane's tokens in the same transaction. A request with a revoked token is refused at once, whatever the lease says: stop is the control for a lane that misbehaves, and a cancelled job's process, or one it spawned, can still hold its token.
5. A job started after a park, an unpark of a stop included, gets a fresh lane token under the same claim. The parked ticket keeps its claim (contracts: Service), so the token stays valid until the lease runs out or the lane ends.

### `--by`, `--holder` and `--from` stop being trusted text

- Every record's actor field (`by` in event payloads, `ratified_by`, a decision's author, a post's sender, a claim's holder) is filled by `yardd` from the actor.
- During migration `--by` stays accepted and must equal the actor's name; a mismatch is an error under `enforce = "on"` and a logged warning under `"warn"`. A later release removes `--by` from `ack`, `unpark`, `answer`, `settle`, `ticket close` and `ticket tier`.
- `yard post` is built without `--from`. The sender is the actor.
- Until then the socket refuses `post --from owner` and `post --from admin` from every peer, admin included, and `warn` logs a `--from` that is not the actor (#114). It refuses `close --by owner` and `close --by admin` the same way, and `owner` as the `--by` of `ack`, `unpark`, `adopt`, `answer`, `settle`, `ticket close`, `ticket reopen` and `ticket tier` and the `--role` of `status` and `commitment add`, under every `enforce` value: a write as owner comes only from the console (#139). `yardd` is reserved the same way: it refuses `ticket new --by yardd`, since yardd files its own tickets in the store. A note to the lane (`post --to lane`) holds its `--from` to the caller under every `enforce` value, except that `admin` may name a configured role: a role whose session shares `yardd`'s uid reaches the socket as `admin`, and without this no `--from` would let it send a running job a note (#t-817).
- `yard claim --holder` and `yard run --holder` are accepted only from admin. A worker's holder is always `run@<host>` for its own host.
- `ticket block --by` and `unblock --by` name a ticket, not an actor, and are unchanged.
- `--direct` opens the database file, which only the `yard` uid can read. Records it writes carry `by: "direct:<uid>"`.

## 3. Unix users and what protects what

### Roles on another worker machine — decided, not built

[Role machines](role-machines.md), sections 3–4, extends this section for
remote role placements. Each new machine uses the role's own OS account on
Linux and macOS, with private files and separately provisioned harness logins;
never the lane account or the person's user. The existing local shared-account
path is unchanged until explicitly migrated. Running as the person's user is
a separate, disabled option requiring the owner's explicit access grant, not
an implication of choosing a machine.

A uid-bound token remains refused over the network. A remote activation uses
a live activation/job grant bound to the authenticated worker host, role runner,
account mapping and placement generation, through a uid-checked local CLI
relay. yardd checks that route as well as the ordinary role permissions. A
stolen grant off-route cannot act; compromise of the role account can exercise
its live permissions and compromise of the trusted worker/root can impersonate
that host's live roles. Neither grants owner authority. Revocation blocks yard
writes, not offline file access or proof of process death. Full lifecycle,
lost-machine fencing and the ordered implementation tickets are in that design.

### yardd's host (Linux)

| User | Runs | Owns |
|---|---|---|
| `yard` | `yardd` and trusted owner-side role sessions | The store and its directory (0700), backups, the socket (0660, group `yard-clients`), its copy of each worker token (`hosts.<name>.worker_token`, 0600) |
| `yard-role-<name>`, one per role (not built; below) | That role's runner and sessions | Its home (0700): job folders, temp, saved conversations, its tool's login, its clones |
| `yard-worker` | yardd's host's worker and its conductors | The worker token file (0400) |
| `yard-lane` | The runner: every job, check and git command in a worktree | Worktrees, per-lane temp, the lanes disk paths (0700) |
| `yard-review` | The review worker | Its worker token file (0600) |
| `yard-review-run` | The review runner: every review and verify job | Review checkouts (0700) |
| root | systemd | The App key files (section 5) |

`deploy/INSTALL.md` section 10 owns the table of paths, owners and modes, since the install creates them; `yard check-perms` checks it. This table says who runs what, and where the two differ INSTALL.md holds.

- `yard-clients` holds the role users, `yard`, `yard-worker`, `yard-lane` and `yard-review`, so they can reach the socket and read the config (`yard`'s and `yard-lane`'s shells run `yard doctor` and the clone's credential helper; a unit's `SupplementaryGroups=` does not reach a `sudo` shell); the token still decides what each may do. `yard-review-run` is not in it.
- Before migration step 5, `yardd` runs checks and jobs as its own children, so they are admin. From step 5 on yardd's host they run in spec 4.9's worker, split in two units. The worker runs as `yard-worker`, holds the worker token, talks to `yardd` and drives the conductors. The runner runs as `yard-lane`, holds no token of its own, and on the worker's request starts jobs, checks and every git command in a worktree, with that lane's token in the environment. The worker never opens a worktree file; it reads results from the runner's replies. A lane on `yard-lane` can reach the runner, which only runs things as `yard-lane`, but not the worker's process or token file. `yardd` starts no lane process that runs repo code; trusted role sessions remain owner-side.
- The units are `deploy/systemd/yard-worker.service` (the worker as `yard-worker`, with the socket and its worker token file) and `deploy/systemd/yard-runner.service` (the runner as `yard-lane`, with no token). Only `yard-lane` touches a worktree, so worktrees need no shared group write and git needs no `safe.directory`.
- With a `worker_token` on yardd's host, its in-process path is for role activations only, never lane jobs. Role sessions share yardd's uid, the owner's, and have admin access to the store. They use the owner's harness login and role folders, whether or not a worker token is configured. They are trusted owner-side work and deliberately exempt from the in-process lane guard and review-trust guard; neither guard is loosened for lane jobs. The in-process lane path stays for a single-host install and rollback (worker.md section 8), and `enforce = "on"` refuses it.
- `[service] socket_group` is optional. Unset, the socket keeps the group and the runtime directory the mode they had. Set, the socket is created mode 0660 with that group, and `yardd.service`'s socket-group drop-in (installed only when `socket_group` is set, since a unit cannot name a group that may not exist) sets `SupplementaryGroups` and `RuntimeDirectoryMode=0711`, not 0755: a member of the group needs to pass through `/run/yard` to a path it knows, and nobody needs to list it. Nothing but the socket is created in `/run/yard`.
- `yard check-perms` prints every path `yardd` relies on (store and its directory, backups, socket, credentials source directory, token files named in config, and the worktrees root as two labelled lines: `yardd`'s `worktrees` key and the runner's root) with owner and mode against the value in INSTALL.md's table. It uses the user names INSTALL.md uses (`yard`, `yard-lane`, `yard-worker`, root) and does not read unit files. Each path has one of three outcomes: a mismatch; "cannot check: <reason>" (no socket, no access, no `yard` user); or "skipped" for an optional path that is not configured. A mismatch exits 1, with or without a cannot-check beside it; a cannot-check alone exits 2; a skip does not change the exit code. A role token file is checked only when the caller can read its owner and mode, and printed as skipped otherwise. It is meant to run as root on yardd's host; on a Mac or a single-host install yardd's host-only lines print as skipped, except on a Mac home once it is built (below).
- The review worker has the same split, so that repository code a verify job runs cannot read the worker token, and lanes cannot edit review checkouts. The worker runs as `yard-review` (`deploy/systemd/yard-review-worker.service`, with its token file at 0600), holds the `worker:review` token, and is the only process that appends `review.done` and `verify.done`. The runner runs as `yard-review-run` (`deploy/systemd/yard-review-runner.service`), holds no yard token of its own (each job it runs gets only the reviewer job's token `yardd` minted for it, good for that job's `yard job end`), fetches the pushed commit into a checkout it owns, and runs the review and verify jobs. For the fetch the worker hands it a 1-hour `contents` read token for that one repo, in the git command's environment only. The worker binds each record to the ticket and head `yardd` sent; the runner's reply supplies only the verdict and findings for that job. It uses worker.md's `launch` and `finished` messages, registered with `scope.review`: `yardd` gives each review job it orders a nonce and the head, and writes the job's receipt only from the review worker's own answer that carries them (section 5, Review trust comes from the worker's receipt); a `gh-token` request by `worker:review` names its job and is granted only for the repo of a job with a receipt that has not ended: a job reserved but not sent, one sent with no answer, or one run on a lane host before `trust-on`, has none. The worker asks for that token on `yardd`'s socket (`socket` in its config) and runs on `yardd`'s host; `yardd` refuses its token over the network, so `url` stays unset. A review or verify job already running on a lane host when `trust-on` runs is stopped where it runs and sent again; the conductor routes each launch by the switch as it stands then, so a pass in progress needs no restart. The records are `review.done` and `verify.done` only. A review worker that is down or never connected is a down host: the conductor waits and the down alert fires; a failed job takes the normal retry, then a `job_failed` park.
- Every role session whose role has no account set shares yardd's uid and admin access, so one can read another role's token and ratify its own decision under another name. A Unix user per role ends that for each role whose account is set (below).
- No role user has passwordless sudo, or it can become `yard` and every line above falls. That holds for the chief of staff's user too, `yard-chief` (setup.md section 2), on Linux and on a Mac home. It deploys and rolls back with `yard deploy`, which needs no sudo, since the update helper changes the files; for a service change or a machine's repair it writes the command and the person runs it. A person may grant their own chief admin rights; yard never does, and setup.md section 2 says what that costs. Its role token is bound to that uid (`--bind-uid`) in a 0600 file, and no lane, check or review job runs as that user.

### yardd's host (a Mac)

Decided (owner, P-12828: a Mac with an Apple chip can be yard's home in 1.0, with no other machine; P-12836: start from the Mac install that worked), planned and partly built: the accounts and sleep advice are built, but a Mac home as a whole is not. This part says "a Mac home" for one Mac that is yardd's host and its own lane host. Until the remaining tickets at its end land, the update helper, its config and its install script refuse one, and nothing here changes a Linux install.

Yard's production ran on a Mac until 2026-12-22. The store, the console, the apps, the backups, and the worker and runner under launchd are kept from it. Four things are new: `yardd` has its own account, it starts by itself, no role can read its keys, and updates go through the helper.

Everything below follows this part unless it names a difference: the Linux table and bullets above, "A Unix user per role" and "Lanes share one user".

#### Accounts and folders

| Account | Runs | Owns |
|---|---|---|
| `yard` | `yardd` and the programs it starts itself (git, `yard` commands), nothing else: no role session, no agent tool, no check | `/var/lib/yard` (0700: store, backups, its copies of the worker tokens), the App keys (below), the socket's folder |
| `yard-role-<name>`, one per role yard starts | That role's runner and sessions | `/var/lib/yard-role-<name>` (0700), its runner's socket folder |
| `yard-worker` | The worker and its conductors | `/var/lib/yard-worker`: the worker token (0400), the lease, the bare repositories |
| `yard-lane` | The runner: every job, check and git command in a worktree | `/var/lib/yard-lane`: worktrees, clones, temp, the tools' logins |
| `yard-review`, `yard-review-run` | The review worker; the review runner | As on Linux |
| root | launchd and the update helper | The programs, briefs, plists, `/etc/yard/yard.toml` and `/etc/yard-update.json` |
| The person's own account | None of yard. It opens the console and the app, and runs `yard` with a token, or `sudo` by hand | Its home and Keychain |

- The accounts are made as the lane host's are (`deploy/macos/install-users.sh`): with `dscl`, hidden, with no password, each with a group of its own, never in `staff` or `admin`. `yard-clients` has the members it has on Linux, and `yard` is also in `yard-worker` and in each role's group.
- With `--home`, the installer validates all role names, checks every existing account it will set up is hidden and outside `staff` and `admin`, and counts free IDs for every missing user and group before making or changing anything. It names an unsafe account and the command to fix it. Without arguments, a lane-only install keeps its existing order and checks.
- None of them can open the person's home, which macOS makes 0750 with group `staff`, or the person's Keychain, whose file is in that home. macOS puts every account in some groups by itself, among them one for each folder shared with File Sharing (seen on the Mac's lane account), so a shared folder may be open to yard's accounts. The checks below therefore try real reads and do not trust a list of groups.
- The chief of staff's session is outside yard, in none of the accounts above. It has no `sudo`, as on Linux. It deploys with `yard deploy start`, which needs none, and what needs `sudo` the person runs. Its session runs in an account of its own, `yard-chief` (setup.md section 2); it is never `yard`, and its token is bound to that account.
- The socket is `/var/lib/yard-run/yardd.sock`, in a folder of its own (0711, owner `yard`, group `yard-clients`). macOS empties `/var/run` at every start and launchd makes no runtime folder, so the folder is made once, at install. A socket left there by a power cut is harmless: `yardd` replaces one that nobody answers on. A role runner's socket is `/var/lib/yard-role-run/<name>/runner.sock`, folder 0750 with the role's group.
- Everything sits on the Mac's own disk. An external disk may not be mounted when the services start with nobody logged in (UNVERIFIED), and one mounted with ownership ignored protects nothing.
- The `PATH` in every plist names only folders that root owns, or for a role's or lane's service its own home. A Homebrew folder belongs to the person's account, so a program there could be swapped by anything running as that person, and `yardd` must not run it.

#### Services

Each is a launchd daemon in `/Library/LaunchDaemons`, owner root, mode 0644, so it runs in the system's own domain with nobody logged in. The worker and runner already do.

| Label | Account | State |
|---|---|---|
| `dev.yard.yardd` | `yard` | New |
| `dev.yard.role.<name>` | `yard-role-<name>` | New, one plist per role: launchd has no template units |
| `dev.yard.review-worker`, `dev.yard.review-runner` | `yard-review`, `yard-review-run` | New |
| `dev.yard.worker`, `dev.yard.runner` | `yard-worker`, `yard-lane` | As today |
| `dev.yard.fiber-hub`, and `dev.yard.fiber-hub.<name>` for a role on Fiber | `yard-lane`; the role's account | The first as today |
| `dev.yard.update` | root | As today |

Every setting of `deploy/systemd/yardd.service` and its drop-ins, and what stands for it:

| systemd | On a Mac home | What is lost |
|---|---|---|
| `Description=` | `Label` | Nothing |
| `Wants=`, `After=network-online.target` | None: launchd no longer implements `NetworkState`. The worker connects over loopback (`worker_listen = "127.0.0.1:7879"`), and calls to GitHub are tried again. If `worker_listen` names an address that is not up yet, `yardd` ends with an error and is started again | The order. A start may take a few tries |
| `Type=simple` | launchd's normal way: `yardd` stays in the foreground | Nothing |
| `User=`, `Group=` | `UserName`, `GroupName` | Nothing |
| `SupplementaryGroups=yard-clients` | `InitGroups`, on by default: the daemon gets the groups its account is in | Nothing at first. A process holds 16 groups on macOS, about 6 are the system's, and `yard` needs one per role, so past about 7 roles some do not fit. Whether macOS still honours those is UNVERIFIED (ticket 8 tries 20). If not, the role's socket folder takes group `yard`, which a new socket inherits from its folder |
| `Environment=YARD_CONFIG=…` | `EnvironmentVariables` | Nothing |
| `RuntimeDirectory=`, `RuntimeDirectoryMode=` (0750, or 0711 with the drop-in) | `/var/lib/yard-run`, made at install, 0711 | The folder is not cleaned at a stop, which `yardd` handles |
| `LoadCredential=` (both keys) | A folder only `yard` can open, named by `CREDENTIALS_DIRECTORY` (Keys, below) | On Linux a shell as `yard` cannot read the files; here it can |
| `ExecStart=` | `ProgramArguments`: a shell line that runs the gate, then `exec /usr/local/bin/yardd`, as the other plists do | Nothing |
| `ExecStartPre=+… yard-update --gate` | The same shell line: `yard-update --gate \|\| exit 1`. It runs as `yard`, not root; `state.json` is readable to all for this | Nothing |
| `After=yard-update-boot.service` | The gate (Updates, below) | The order; the gate gives the same safety |
| `Restart=on-failure` | `KeepAlive` with `SuccessfulExit` false, which also starts it at load | Nothing |
| `RestartSec=5` | `ThrottleInterval` 5 | It counts from the last start, not the last end |
| `KillMode=process` | `AbandonProcessGroup` true | Nothing: a child outlives a restart, as on Linux |
| `OOMPolicy=continue` | None | macOS has no such policy. Under pressure it compresses memory and swaps, and may then kill any process |
| `WantedBy=multi-user.target` | The plist's place in `/Library/LaunchDaemons`, and `RunAtLoad` | Nothing |

Set as well, because launchd's defaults differ: `ExitTimeOut` 90, the time systemd gives a stop; `ProcessType` `Interactive` for `yardd`, the worker and the runners, since launchd slows the CPU and disk of a daemon that names none; `Umask` 077 for `yardd`; and `StandardOutPath` in the account's own folder, since there is no journal. macOS cuts these logs only when told, so the install adds a `newsyslog` rule.

`deploy/macos/install-services.sh`, run as root after the accounts exist, installs the new plists and log rule without starting them. Repeat `--role <name>` for each role and add `--fiber <name>` for each such role using Fiber. It creates the keys' folder and service log directories, refuses missing accounts and preserves a differing installed file unless `--replace` is given; it shows the difference either way. It neither reads nor installs keys. The existing lane worker, runner, hub and update plists remain unchanged.

The memory and CPU limits that systemd's `yard-lanes.slice` puts on all lanes together have no launchd form. What is left is yard's own: the job cap, the build slots, and no new job while free memory is under `min_avail_mem_pct`. So one runaway build can slow the whole Mac, which it cannot do to a Linux host.

Start order. launchd starts everything at once, so no service may need another to be up:
1. Each is turned away at the gate, and tried again, until no install is unfinished.
2. `yardd` starts without its worker or its role runners, and connects to each when it appears.
3. The worker tries `yardd` and the runner again until both answer, as it does on a lane host.
4. A role whose runner does not answer is a failed start of that activation, with the usual hold and alert (`roles.md` section 7). It never falls back to running as `yard`.

#### Keys

- Both App keys, and the app's push key, sit in `/etc/yard/credentials`: owner `yard`, folder 0700, files 0400. `dev.yard.yardd` sets `CREDENTIALS_DIRECTORY` to it. `yard.toml` keeps `key_credential`, and `yardd` needs no change to read them: it already takes a key file in that folder that its own account owns, with no access for group or others (section 5).
- So the wall is the account. Whatever runs as `yard` can read the keys for as long as it runs, and root can, as on Linux. No role, lane, worker or review account can, and neither can the person's account without `sudo`.
- The app's push key has no `key_credential` form, so `yard.toml` gives its full path: `[console] apns_key_file = "/etc/yard/credentials/apns.p8"`. On a Mac that already ran `yardd`, the person moves the key there, makes it `yard`'s and 0400, and changes the setting, all before `yardd` first starts as `yard`. A setting left on the old place turns push to the app off where `yard` cannot read it, and `yard doctor` then fails (section 5).
- That holds only while nothing but `yardd` runs as `yard`. So a macOS `yardd` that runs as the account `yard` is a Mac home, whatever form its keys take. It refuses a config, at start and at a reload, unless every role with activations on has an account of its own, never `yard`, and every host that could run jobs has a `worker_token`, which keeps lane jobs out of `yardd`'s process. It refuses a `key_path` too: both App keys are `key_credential`. It names all faults and their settings together; a refused reload leaves the running config in force. A role with activations off needs no account, and no GitHub App is required when no repo is configured. Other accounts on macOS and Linux are unchanged. A Mac home therefore has no "unset" stage: every activating role has its own account from the first start, and the undo in point 9 below does not apply. `key_path` stays for tests and a scratch setup, which run as another account and are not a Mac home.
- With no session running as `yardd`'s user, `enforce = "on"` can be set from the first day. The setup writes it into the first config, so it is on from the first start (setup.md section 1).
- A Time Machine backup copies the keys. The setup tells the person so and gives the command that leaves the folder out (`sudo tmutil addexclusion -p /etc/yard/credentials`, UNVERIFIED for a folder of another owner).

What was tried on the Mac (macOS 26.6, 2026-12-24), with accounts it already had and no admin rights: the worker's token is a 0400 file owned by `yard-worker`. The worker, a launchd daemon running as that account, reads and uses it with no login session. The lane account, which is in the group `yard-worker` and can list the folder, was refused with "Permission denied". That is the shape the keys take. UNVERIFIED: the same with `yard`'s own folder and with role accounts, since making accounts needs an admin. To run it, save this as `keytest.sh` on a Mac that holds nothing of value, with two ids that `dscl . -list /Users UniqueID` does not show, and run `sudo sh keytest.sh`:

```sh
set -eu
D=/etc/yard-keytest P=/Library/LaunchDaemons/dev.yard.keytest
cleanup() {
  set +e
  for u in yt-a yt-b; do
    launchctl bootout system/dev.yard.keytest.$u 2>/dev/null
    rm -f $P.$u.plist
    dscl . -delete /Users/$u; dscl . -delete /Groups/$u
  done
  rm -rf $D
}
trap cleanup EXIT
for a in yt-a:488 yt-b:489; do u=${a%:*} i=${a#*:}
  dscl . -create /Groups/$u PrimaryGroupID $i
  dscl . -create /Users/$u UniqueID $i
  dscl . -create /Users/$u PrimaryGroupID $i
  dscl . -create /Users/$u NFSHomeDirectory /var/empty
  dscl . -create /Users/$u UserShell /usr/bin/false
done
install -d -o yt-a -g yt-a -m 0700 $D
install -o yt-a -g yt-a -m 0400 /etc/hosts $D/agents.pem
for t in yt-a:0 yt-b:1; do u=${t%:*} want=${t#*:}
  cat > $P.$u.plist <<X
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>dev.yard.keytest.$u</string>
<key>UserName</key><string>$u</string>
<key>EnvironmentVariables</key><dict><key>CREDENTIALS_DIRECTORY</key><string>$D</string></dict>
<key>ProgramArguments</key><array><string>/bin/sh</string><string>-c</string>
<string>exec /bin/cat "\$CREDENTIALS_DIRECTORY/agents.pem"</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
X
  launchctl bootstrap system $P.$u.plist || { echo "FAIL $u: bootstrap"; exit 1; }
  got= n=0
  while [ -z "$got" ]; do
    got=$(launchctl print system/dev.yard.keytest.$u |
      sed -n 's/.*last exit code = \([0-9][0-9]*\).*/\1/p')
    if [ -z "$got" ]; then
      n=$((n+1))
      [ $n -le 60 ] || { echo "FAIL $u: no exit code after 60 tries"; exit 1; }
      sleep 1
    fi
  done
  [ "$got" = "$want" ] || { echo "FAIL $u: exit code $got, not $want"; exit 1; }
  echo "$u: exit code $got"
done
echo PASS
```

It should end with `PASS`: `yt-a` read the key (exit code 0) and `yt-b` was refused (1). A job that does not load or finish, or ends another way, prints `FAIL`, and the script removes what it made either way.

Rejected:
- A program running as root that hands `yardd` the keys at start, or copies them to memory: `yardd` reads a key again for each signature, so the copy must stay readable to `yard` anyway, and the Mac gains a root process of ours that never ends.
- The system Keychain: it decides by program and signature, and yard's builds are not signed for it, so each update would ask again with nobody there to answer.
- The key in the plist: any account can read a plist.
- Files owned by root with group `yard`: works, but rests on that group never gaining a member.

#### Logins

A daemon has no login Keychain, so a role's tool must keep its login in a file in the role's home, as a lane's does (worker.md section 7, D-1254-1), or take a key from the role's own `harness.env` (0600). From each tool's own pages, read 2026-12-24 (among them code.claude.com/docs/en/authentication, learn.chatgpt.com/docs/config-file/config-reference.md and antigravity.google/docs/cli/install; Pi's `providers.md` was read for releases up to 0.83, not the newest), and from INSTALL.md section 11 for Fiber:

| Tool | Login without a Keychain | For a role on a Mac home |
|---|---|---|
| Claude Code | `CLAUDE_CODE_OAUTH_TOKEN`, made with `claude setup-token`, good for a year | Supported. Mac lanes run on it |
| Codex | `~/.codex/auth.json`, with `cli_auth_credentials_store = "file"` | Supported once yard has a driver for it (harness.md) |
| Fiber | A file under `~/.fiber/credentials/`, from `fiber login codex --device` | Supported, with a hub daemon for that account |
| Pi | `~/.pi/agent/auth.json` (0600), written by `/login`; or a provider's key in the environment | Supported by its pages; UNVERIFIED in a service account |
| Antigravity | An account login goes to the Keychain, with no file form given. An API key (`GEMINI_API_KEY`) works without one | Unsupported with a subscription. With an API key, UNVERIFIED |
| Grok Build | `grok login --device-auth`, seen to work for a lane's account on Linux. Where it keeps the login on a Mac is UNVERIFIED | Unsupported until shown |

- An unsupported tool is refused for a role on a Mac home, by name, in the config check and by `yard doctor`. Antigravity remains unsupported until its API-key login has been verified there; a supported tool marked UNVERIFIED is accepted. Yard does not unlock a Keychain, log an account in, or run the tool as the person.
- The person makes each login once per account, so a home with four roles on Claude Code has five tokens, the lanes' included. `yard doctor` says when a login is missing.
- Seen on the Mac: a Claude Code lane session belongs to launchd's `System` domain and has only the system Keychain. A person was logged in on the screen then, so the case with nobody logged in is likely and UNVERIFIED, and so is a role's long session resumed over days. To test it on the clean Mac below, load a daemon as a role's account, with `StartInterval` 3600, `HOME`, a `PATH` that finds `claude`, and its log in the role's home, that runs these two lines. Restart, log nobody in, and read the log a day later:

```sh
stat -f 'screen: %Su' /dev/console        # root means nobody is logged in
. ~/.config/yard/harness.env; export CLAUDE_CODE_OAUTH_TOKEN; claude -p --resume "$(cat ~/session-id)" 'Say how many times I have asked you this.'
```

`~/session-id` holds the `session_id` that `claude -p --output-format json 'Remember this conversation.'` printed, run in the same folder. Each run should print `screen: root` and a count one higher.

#### Updates and undo

`yard deploy start`, the fifteen minutes to keep or undo, and `yard deploy rollback` work as on Linux (worker.md section 9a). The helper is the same program, run by `dev.yard.update`. It changes as follows:

- Its config may name `store` and `socket` on macOS, and having both makes the Mac yardd's host. The request file is then `yard`'s, as on Linux. Paths are written `/private/var/...`, because `/var` is a link on macOS and the helper follows none.
- `services` lists, in the order they are started: `dev.yard.yardd`, each role runner, `dev.yard.runner`, `dev.yard.worker`, then the review pair. They are stopped in the reverse order.
- Copying and undoing the store need no macOS form: the helper stops `yardd`, takes the store's lock, copies the database with its `-wal` file, and lets the new `yardd` migrate. An undo puts both back before the old `yardd` starts.
- Asking `yardd` which build it runs does need one. On Linux the helper opens the socket's folder and connects through `/proc`. On macOS it checks that no folder in the path is a link or writable by any account but root and `yard`, enters the socket's folder, connects by the bare name, and checks that the other end runs as `yard`.
- Power cut. launchd starts the helper and every service together. The gate reads `state.json`, finds the unfinished install, and ends each service before it opens anything; launchd tries again every 5 seconds. Meanwhile the helper undoes the install, store included, and starts the services itself. So no build ever opens a store that another build left half migrated, and one whole build is left. Linux gets this from its order at boot, a Mac from the gate alone, so ticket 8 cuts the power at each step.
- While the disk is locked after a restart (below), none of this runs. It starts when the disk is unlocked.
- A changed plist, helper or helper config is a step by hand for the person, as on a lane host.

#### Sleep and restarts

A sleeping Mac runs nothing of yard: no job, no alert, no phone app, no console. Everything stops where it is and goes on at wake.

- Asleep for less than the lease (2 hours unless set): jobs go on. A connection to a model or to GitHub has likely dropped, and is tried again by the tool or yard.
- Asleep for longer: the lease is a time on the clock and passes during sleep. The supervisor sees it within 10 seconds of the wake and stops the job as `lost`; the conductor starts it again and does not count it as a try. The branch and worktree are kept. If the worker renews the lease first, the job goes on instead: both are safe, since nothing else could have taken the ticket meanwhile.
- Reminders and timed activations that fell due during sleep run once at wake. The helper's fifteen minutes count time awake (UNVERIFIED), so a sleep in the middle of an update does not undo it.
- A laptop with its lid closed sleeps, on battery always. Yard does not hold the Mac awake.

After a restart, a Mac with FileVault on keeps its disk locked until someone types a password. Until then no service has started, so yard is down and cannot say so. "Nobody has to be logged in" holds from the unlock on: the person may unlock and log out again. On macOS 26 with Remote Login on, the unlock can be done over SSH, with a password.

The person is told all this, by the setup before it installs and by `yard doctor` afterwards. Each line gives a fact about this Mac and a command to run, and yard runs none of them:

| `yard doctor` finds | It says |
|---|---|
| The Mac sleeps on power (`pmset -g custom`) | Work stops when this Mac sleeps. To keep it awake while plugged in: `sudo pmset -c sleep 0` |
| It is a laptop | On battery, or with the lid closed, it sleeps and yard waits. To see its sleep settings: `pmset -g custom` |
| FileVault is on (`fdesetup status`) | After a restart yard starts only once someone has unlocked the disk. For a planned restart, `sudo fdesetup authrestart` unlocks it once |
| macOS installs updates by itself | It may restart in the night, and yard then waits for the unlock. To see the setting: `defaults read /Library/Preferences/com.apple.SoftwareUpdate AutomaticallyInstallMacOSUpdates`. To change it: System Settings, General, Software Update |
| It does not start after a power cut (`pmset`, `autorestart`) | To start it by itself: `sudo pmset -a autorestart 1` |

These are notes, not failures: `yard doctor` still passes. Turning FileVault off is never suggested.

**The outage line.** The rule holds for a wake and for a start, on a Mac and on Linux.

- A gap is more than 60 minutes on the wall clock between two times `yardd` recorded. Exactly 60 minutes is not a gap.
- Only the last such gap is kept. It shows until 24 hours after yard came back. A later, shorter gap does not replace it.
- A clock set back makes no gap.
- The record is `yardd_runs` (worker.md, section 6b): no timer of its own. For a wake, a run compares the old `last_seen_at` with now, read before it is overwritten; both writers (`yardd_ticked` and `seen_now`, in `src/store/waits.rs`) do this, so a write before the tick after a wake still keeps the gap. For a start, at a run's first tick, the largest `last_seen_at` of earlier runs that ticked is compared with now; a run that never ticked does not count, so a crash loop cannot hide a gap, and with no earlier run that ticked there is no gap.
- The gap is kept in a one-row table, `yardd_outage` (`from_ms`, `to_ms`), written in the same transaction as `last_seen_at`, so a restart keeps a gap found after a sleep.
- It shows as "Nothing ran from <time> to <time>." in the console's time zone, on `/pause` under its state line and in `yard status` (contracts.md, Service). Where it comes from is console-api.md (`GET /api/status`, and the `/pause` row).

#### Checks

- `yard check-perms`, run with `sudo`, checks a Mac home in full: the lines for yardd's host are no longer skipped there. It expects the keys' folder to be `yard`'s and not root's, fails on an access list (`ls -le`) on the keys, the store or a token, and lists each role's home, socket folder and group.
- `yard doctor` adds: every plist is loaded and runs as its account, the build each service runs, a login for each role's tool, a tool a Mac home does not support, and the notes on sleep and restarts.
- `deploy/macos/check-home.sh`, new, is to a Mac home what `check-lane.sh` is to a lane host. As root it becomes each account in turn, with that account's real groups. It first shows that the right account can reach a thing, so a refusal means something, then that these fail:

| From | Must fail |
|---|---|
| Each role, `yard-lane`, `yard-worker` and both review accounts | Reading the store, a backup or an App key; `sudo -n true`; listing the person's home; opening the person's Keychain file; listing each folder shared with File Sharing |
| Each role | Reading another role's home or token, the worker's token or a lane worktree; connecting to another role's runner; writing its own charter |
| `yard-lane` | Reading the worker's token or a role's home; writing the lease; connecting to a role's runner |
| `yard` | Listing the person's home; opening its Keychain file; `sudo -n true` |
| The person, without `sudo` | Reading the store, a key or any token but its own |

- A clean Mac is a macOS virtual machine on a Mac with an Apple chip, made with a tool on Apple's Virtualization framework such as `tart` or UTM. One image is kept with macOS set up and nothing of yard, and each run starts from a copy. Apple's licence allows two at once on one Mac (UNVERIFIED). A virtual machine shows accounts, keys, services, updates and a power cut. Sleep, the lid and FileVault need a real Mac, once by hand before 1.0.

#### Moving between a Mac and a Linux home

1.0 does not support it. A backup restores onto the same home, or onto a new one of the same kind set up with the same accounts, paths and host names (INSTALL.md, "Restore").

The store itself is one SQLite file that either system reads, and yard's own was moved from a Mac to Linux by hand (P-10565, P-10858). What does not come with it: tokens are bound to account numbers, the config and the store hold host names and full paths, saved conversations and logins sit in the roles' homes, the keys are not in the backup, and passkeys belong to the console's address. Each was dealt with by hand. A command for it waits until somebody needs one.

#### The tickets

Paths are under `yard/`. "Needs" names what must be merged first; numbers are rows of this table.

| # | Ticket | Files | Needs |
|---|---|---|---|
| 1 | **Built.** Make a Mac home's accounts, groups and folders | `deploy/macos/install-users.sh` | t-1728 for the runner's socket and group |
| 2 | **Built.** Mac home `yardd`, role and review plists, keys folder and log rule; existing lane and update plists stay in place | `deploy/launchd/`, `deploy/macos/` | 1; t-1728, t-1729 |
| 3 | **Built.** A macOS `yardd` that runs as `yard` refuses a config with a role that has no account of its own, a missing `worker_token`, a `key_path`, or an unsupported role tool, at start and reload | `src/config/mac_home.rs`, `src/service/daemon.rs`, `src/service/reload.rs`, `docs/contracts.md` | None |
| 4 | **Partly built.** The update helper works on a Mac lane host, but refuses a store on macOS | `deploy/yard-update.py`, `deploy/install-update-helper.sh`, their tests, `deploy/UPDATE.md` | 2; t-1730 |
| 5 | **Partly built.** `yard doctor` has Mac sleep notes; Mac-home permission checks and `check-home.sh` remain | `src/cli/check_perms.rs`, `src/cli/doctor.rs`, `deploy/macos/check-home.sh` (new) | 2, 3; t-1730, t-1731, t-1732, whose script it follows |
| 6 | **Built.** Tell the person about sleep, FileVault and restarts; the status page shows the outage | `src/cli/doctor/sleep.rs`, the status page in `console/` | None |
| 7 | **Not built.** Install steps for a Mac home, with the app's push key moved to the keys' folder and `[console] apns_key_file` set to it | `deploy/INSTALL.md` | 1 to 5 |
| 8 | **Not built.** Prove it on a clean Mac: the two UNVERIFIED tests above, 20 groups, an update, an undo and a power cut at each step; then sleep and FileVault on a real one | A new script in `deploy/macos/`; the results go here | 1 to 7 |

t-1733 (whether a role can loosen its own Claude Code rules) is not needed first. Its answer would hold on a Mac too, where Claude Code's system-wide settings are at another path.

### A Unix user per role

Decided (P-12472, ratified with conditions in P-12474; D-1727-1) and built on Linux (t-2000; the setting is `account` on `[roles.<name>]`, roles.md section 7). A role's sessions run as `yard` until its account is set. Each role that yard starts and whose account is set runs in its own account, through its own runner. This part is written for Linux. A Mac home follows it with launchd in place of systemd, and with every role's account set from the first start (yardd's host (a Mac), above).

1. Account. `yard-role-<name>`, home mode 0700, in `yard-clients` and a group of its own, whose only other member is `yard`. It has no sudo and is never in the group `yard` or `yard-worker`. The chief of staff's own session is unchanged.
2. Runner. One system unit per role runs the existing `yard runner --confined` as that account, on its own socket, mode 0660 with the role's own group; `yard-clients` never opens it. It accepts connections only from `yardd`'s user. Refusing only its own uid, as `--confined` does for lanes (worker.md), is not enough: one role could drive another's runner.
3. What goes through it. Start, stop, messages to a running session, results, and finding running sessions after a `yardd` restart. The role's plain helper jobs run there too. `yardd` opens no file in a role's home. A `--slot` helper goes to its lane host. A runner that cannot be reached is a failed start that names it; `yardd` never runs the job itself (D-1729-1).
4. Token. Each session's token is bound to the role's account and used over the local socket, not the network address. It is refused from any other account. Built (t-1999): the store issues a session's token with or without an account's uid (`Store::issue_activation_token_for`), both transports hold a bound one to this rule under every `enforce` value, and `yard credential --socket` sends it to the socket. A session of a role whose account is set gets a bound token (t-2000); every other session's is unbound, as before. The job runs with `YARD_URL=socket`, so its `yard` uses the socket even where the config it reads sets `[client] url`.
5. Files the role may read but not change. Its charter, the authority file, and the hooks and permission rules `yardd` writes for each session. They sit in a folder `yardd` owns, outside the role's home: `.activations/<role>` beside the charter (roles.md section 7).
6. Files the role owns. Job folders, temp, saved conversations and saved memory, its tool's login and its own clone of each repo it uses. Conversations move with the role. At the move an admin copies the role's saved conversations and saved memory, and only that role's, to its new account, as root and while none of its sessions run, with `deploy/copy-role-conversations.py` (built, t-1998; INSTALL.md, "Copying a role's conversations"). Only Claude Code's conversations and memory are copied: a conversation held on another tool stays behind, and its subject's first session in the account starts fresh with a full brief. `yardd` does not do the copy, since it opens no file in a role's home. The next activation on a subject follows the usual resume rules (`roles.md` section 3, Resume): it resumes the copied conversation, and starts fresh with a full brief if that fails. Resuming from another account is untested until the VM proof below.
7. Building. Role accounts get no Rust tools and no access to lane worktrees. A role that must build uses `yard job run --slot`.
8. Keys and settings. Every role account, not only Fiber's, has its own SSH key for its test machine: `fiber-qa` for Fiber's role and `yard-test` for yard's. It also has the matching SSH config block, with its `IdentityFile` path changed to that key, the `known_hosts` entries, and the `.gitconfig` settings: name and email, the `yard credential` helper, and the rewrite from SSH to HTTPS. Each key leaves `yard`'s home only after login works from the new account, and for `fiber-qa` a test push too.
9. Switch, on a Linux host; a Mac home has no unset stage. Fiber's role moves first. Yard's role follows after a day without trouble, so it can still fix yard if the first move breaks something. A per-role setting names the account. Unset means the role runs as today, so roles move one at a time. A change to a role's account is refused while one of its sessions or plain helper jobs runs, naming it. A kept helper counts until `yardd` has recorded its end; a `--slot` helper does not count (D-1729-1), nor does a `--edit` job, which runs in `yardd`'s account (harness.md, Edit mode). Undo: with `enforce` `off` or `warn`, unset the role's account setting. With `enforce = "on"`, turn `enforce` down first. Before going back to a build that does not know the setting, take the setting out.
10. Enforcement. `enforce = "on"` is refused unless every role with activations on has an account distinct from yardd's user and every other activated role's account. The error names the role and asks for a distinct account or for enforcement to be turned down. This also prevents removing an account while enforcement is on. The chief's own session is not started by yardd and is not counted. `yard check-perms` checks each configured role account's home (owner and 0700), runner socket (account and its group, 0660), and membership of its own group and `yard-clients` only, never `yard` or `yard-worker`; missing account information is reported as cannot-check.
11. Tools with no permission reviewer. A role may run on one only with its account set and `enforce = "on"`; config load refuses it otherwise (D-1780-1; harness.md, "What limits a role with no reviewer").

Deploys: before the first role moves, every role runner is in the update helper's `services`, behind its gate, and checked by `yard doctor`. On Linux the helper installer discovers enabled role runner instances, adds any missing ones without removing or reordering existing services, and installs each instance's gate. Deploy and rollback restart them; running role sessions survive. The gate keeps them down during an unfinished install. Doctor names and fails a missing or down runner, a running runner on a different build from `yardd`, and an instance absent from the helper's `services`. It says when it cannot read the helper config or determine a running build rather than claiming that check passed. The helper config is root-only, so a doctor without access cannot check its services. Before returning to a build that does not know the role account setting, remove that setting first.

Proof on the VM, before rh2. From a role account, each of these fails: reading the store, the keys, another role's home or a lane worktree; connecting to another role's runner; using another role's token; ratifying its own decision; and changing its charter. A session can be stopped, messaged, and picked up after a `yardd` restart. A deploy and a rollback are each made while a role session runs: the session survives both and the runner ends on the right build.

`deploy/check-role-accounts.py` is that proof ([INSTALL.md](../../deploy/INSTALL.md#checking-the-role-accounts) has its flags). Its waits for session replies and the lost-conversation sessions allow 35 minutes, covering the default 30-minute activation limit and delivery time. It also covers the lane runner, the authority file and the session settings. A probe that could not run is a failure, never a pass. A read probe only opens, a change probe writes nothing, and the token probe uses only a throwaway session the script started, never printing its token. It stops the sessions it started and deletes the files it made; its throwaway board posts stay, since the board keeps every post. It refuses a store holding any ticket, where only its read-only checks may run. Deploy and rollback are opt-in, as is each conversation test below. Every run without `--read-only` needs a real harness login in both role accounts, and `--moved-conversation` also in `yardd`'s account; without one the script names it and stops before it posts or starts anything (INSTALL.md, "Logins, by flag"). It creates no account, login or long-lived token. It is built against fakes; yard's role runs it on the VM.

Two more tests, both passed before any role moves. Each needs a real harness login on the VM, which needs the owner's yes first:
- A conversation started under the old account resumes in the new one with its memory.
- A conversation is deleted on purpose, and the role starts again from yard alone. What it no longer knows is listed, and whatever matters becomes a ticket on what yard keeps.

Not closed by this: a role can still change its own tool's settings in its home, as it can today. How far a root-owned file would close it for Claude Code is below (Managed settings and the role rules).

Cost: one login per role to the tool it runs on, done by the owner. Creating the accounts, logins and tokens is on the keep list, so nothing is created on rh2 until the owner says yes to that exact question.

### Remote role command relay

Built as an inactive transport foundation by t-2834, following
[role-machines.md section 3](role-machines.md#3-remote-yard-commands-and-credentials).
This does not enable remote placement; the remaining role-machine tickets and
chosen tool's role support still gate it. Existing local roles, including the
legacy shared account, keep their token and socket behavior.

A remote activation's grant is a uid-bound token with an explicit `scope.relay`
route: role, activation, job key, host, placement generation, account, runner and
mapping revision. Helpers have distinct job-bound grants; a kept helper's grant
can outlive its parent but never its own job. Issuance and use require identity
enforcement `on`, a live job and the unchanged stored route and account mapping.
A stopped activation's relay tokens are revoked immediately, before process
termination is acknowledged. Expiry, explicit revocation, a fenced placement or
a changed mapping refuses use. Renewal must pass the same immutable-route check.
The slot-guard cleanup exception remains: a retired helper grant may free only
its own job's slots through the same attested relay, with enforcement on and the
unchanged host, uid, placement and account mapping. It allows no other command,
and never works through direct socket or TCP bearer presentation.

The provisioned account runner creates a private, job-specific CLI socket and
sets the job's `YARD_URL=unix://<absolute socket>`. It checks the kernel peer uid
before reading a request. Only the administrator-installed role mapping selects
the worker's runner socket; its root-owned 0640 mapping is readable by the
service peer's primary group, not writable by the service or role. The worker
checks that socket's peer uid and sends
requests on its current authenticated host link. Neither the CLI frame nor a
remote uid alone establishes host identity. Direct socket and TCP presentation
of a relay token is refused under every enforcement mode. `yardd` resolves the
original role/helper actor through normal command authorization; token-use audit
retains the host, activation and job key, and command records retain the caller.
The token and uploaded bytes are omitted from relay-frame debug output.

The relay carries the existing bounded JSON CLI framing, including waits and
stdin file uploads; it runs no shell or arbitrary network forwarding. Losing the
worker link closes the relay and drops outstanding requests without replay.
Lifecycle installation/reconnection of the relay belongs to the later remote
lifecycle ticket, not local activation startup. No worker token or yardd store
access reaches the role account. Code already running as that account retains
its permitted role authority until revocation; a trusted worker or machine root
can impersonate its host's live relay assertions, not another host or owner.

### Managed settings and the role rules (2026-12-24)

The question (t-1733): can Claude Code's managed settings, in a file only root can write, hold the permission rules of role sessions once roles have their own accounts? On Linux the file is `/etc/claude-code/managed-settings.json`, with fragments in `managed-settings.d/` ([managed settings](https://code.claude.com/docs/en/managed-settings)).

**Answer: deny, ask and hooks, yes. Allow and auto-mode rules can be written there, but a role can still add its own.** The file is one policy for every account on the host.

**Evidence.** "Docs" is the published documentation read on 2026-12-24, which describes releases newer than the one tried. "Trial" is Claude Code 2.1.337, the version the harness contract tests were recorded on (yard pins none: harness.md), run with `-p` in a throwaway `bwrap` sandbox with its own `/etc` and home, against a local fake model API. No real host's settings were read or changed.

| yard's rule | Can the file hold it? |
|---|---|
| Deny, ask | Yes. A deny at any level cannot be overridden ([permissions](https://code.claude.com/docs/en/permissions)). Trial: a managed deny beat allow rules from the user, trusted project, local, `--settings` and `--allowedTools`; a managed ask beat a user allow. |
| Allow | Yes, but lists from every level add up, so a role can add more. `allowManagedPermissionRulesOnly` drops every other level's allow, ask and deny ([settings reference](https://code.claude.com/docs/en/settings-reference)), those `yardd` passes included (docs; the trial showed the dropped allows). |
| Hooks | Yes. Trial: a managed `PreToolUse` hook that blocks still blocked with `disableAllHooks` set by the user, project or `--settings`. `allowManagedHooksOnly` stops other hooks (trial: a user hook), so it would stop the compaction hooks `yardd` writes (roles.md; docs, [hooks](https://code.claude.com/docs/en/hooks)). |
| Auto mode (`autoMode`) | Entries yes, a fixed set no. Levels are combined and a later `allow` can override a managed `soft_deny`; the docs call this not a hard boundary ([auto mode](https://code.claude.com/docs/en/auto-mode-config)). Trial: user and managed entries were both in the merged rules, also under `allowManagedPermissionRulesOnly`; project and local entries were not. A list without `"$defaults"` replaced the built-in one. |

Today `yardd` writes no allow or deny rules of its own for a session. It passes the owner's auto-mode rules and authority file to activations with `--settings`, and writes the compaction hooks (roles.md).

**Does it win, and can it be turned off?**
- Managed settings rank above the command line, local, project and user settings ([settings](https://code.claude.com/docs/en/settings)). The documented exceptions for lower levels are for stricter values, and none removes a deny, ask or hook.
- Trial: the managed deny held with `bypassPermissions`, `--dangerously-skip-permissions`, `--permission-mode auto` (yard's mode), `--bare`, `--safe-mode`, empty `--setting-sources`, and another `HOME`, `CLAUDE_CONFIG_DIR` or `CLAUDE_CODE_MANAGED_SETTINGS_PATH`.
- A pattern rule is not a boundary. Trial: with `Bash(touch:*)` denied, `/usr/bin/touch` was blocked, but `sh -c 'touch …'` and a `python3 -c` that made the file ran.
- A hook's script gets the role's environment. Trial: a hook that called `id` by name was fooled by a `PATH` in the role's user settings; `/usr/bin/id` was not.
- It binds Claude Code only. A program the role runs that is not Claude Code, or an altered copy of Claude Code, does not have to read the file. The other harnesses are not covered.
- Server-managed settings from a claude.ai Team or Enterprise organization rank above the file, which is then ignored apart from a few keys ([server-managed settings](https://code.claude.com/docs/en/server-managed-settings)). UNVERIFIED: whether any account a role uses, or could log in to, delivers them.

**Who it binds, and can roles differ?** Every account: lanes, review runner, roles, the chief, the owner's own sessions on that host, and activations. Allow rules or the owner's auto-mode rules there would widen all of them, lanes included. The two "only" locks would drop the owner's own rules and hooks. The chief has sudo, so root ownership does not stop the chief's session changing the file. A static file has no per-account part, but two things can tell accounts apart:
- A hook that tests `/usr/bin/id -u`. Trial: it blocked one uid and not another.
- [`policyHelper`](https://code.claude.com/docs/en/settings-reference#policyhelper), a root-owned program the file names, which prints the managed settings at startup. Trial: it gave one uid a deny, or the rules lock, and another nothing. A `PATH` in user settings did not fool a helper that called `id` by name; one in the process's environment did, so it needs full paths too.

**A version update, or a broken file.** The file is outside the install, so an update leaves it. What a release does with a key or a bad value has changed between releases ([managed settings](https://code.claude.com/docs/en/managed-settings), "Invalid entries"), so a deny needs trying again after an update. Trial on 2.1.337:

| State of the file | What happened |
|---|---|
| Not valid JSON, in the file or a fragment | Claude Code refused to start, on every account |
| Broken while a session ran | The session ended with an error |
| Empty, missing, or deleted while a session ran | No rules, no error |
| Not readable by the account | An error was printed; the session ran without the rules |
| `deny` not a list | A warning; that key was ignored and the command ran |
| One bad entry in `deny`, a bad value elsewhere, or an unknown key | The good rules held |
| A hook whose script is missing or exits 1 | The command ran |
| `policyHelper` exits 1 | Claude Code refused to start |
| Deny added or removed while a session ran | Applied to that session |

**Recommendation: use part of it, when role accounts are built, if the owner says yes.**
- A root-owned `policyHelper` that emits, for `yard-role-*` accounts only, the deny and ask rules of that role, and nothing for any other account. Those rules then also bind a session the role starts itself, without `yardd`'s flags.
- No allow rules, no `autoMode` and no `disableAutoMode` in it (the last would leave yard's auto-mode sessions waiting for approval; trial: the command then needed approval).
- No "only" lock yet. Locking role accounts would stop a role adding allow rules and hooks, but the helper would then have to emit every rule and hook `yardd` gives the session.
- The gap that stays: a role can still widen its own allow and auto-mode rules. What protects the host is the role's Unix account, not these rules.
- The cost: a helper that fails stops Claude Code for every account on the host.

UNVERIFIED: the Mac (its file is under `/Library/Application Support/ClaudeCode/`); interactive sessions; releases other than 2.1.337; how a real auto-mode classifier weighs the combined rules (only the combined list was read); a real root-owned file (the trial used a read-only mount); whether a role's own hook or mod can rewrite a tool call to get past these rules.

### Lanes share one user

Lanes on a host share one user, `yard-lane`:
- Lanes can read and write each other's worktrees and read each other's lane tokens from `/proc/<pid>/environ`, so one lane can act as any other live lane on the host: post in its name, push its branch, unpark it, get a lane-scoped GitHub token for its repo. No lane can read the worker token, a role token or the review worker's token, which sit with other users.
- This is accepted: a borrowed lane token carries only the lane permission set, every request is recorded with the token's identity and address, and a push to another lane's branch shows in that lane's diff and goes through the review worker's review of the pushed commit.

### The Mac, a lane host like the others

This part is about a Mac whose yardd runs on another machine. A Mac that is yardd's host too is above, "yardd's host (a Mac)"; its worker and lanes run as here.

The Mac is installed as a box is (t-1254, INSTALL.md section 11): its own `yard-worker` and `yard-lane` users, made with `dscl`, neither in `staff` or `admin`; the worker and the runner as launchd daemons; every job, check and git command as `yard-lane`. A Mac lane reaches what a lane on any host reaches: other lanes' worktrees and lane tokens on the Mac. It cannot read the worker token, write the lease, list the owner's home or open the owner's Keychain (`deploy/macos/check-lane.sh` shows each). The store, the App keys and the role tokens are on yardd's host only, and the Mac's git uses 1-hour tokens from `yardd` (worker.md section 3). So the Mac sets `only_marked = false` and claims any ticket, `outside` ones included.

The harness logins on the Mac are files under `yard-lane`'s home, mode 0600, which the owner makes: a daemon has no login Keychain (worker.md section 7, D-1254-1). A harness with no file login is in the Mac's `refuse_harness` and runs elsewhere.

A host whose jobs run as a user that can read more than a lane may, such as the owner's own account, sets `only_marked = true`. `yardd` enforces three rules at claim for such a host:
- A host takes a ticket only when its worker config says so. A host with `only_marked = true` is offered only tickets carrying the mark `host:<name>` (`yard ticket mark <id> host:<name>`, role or admin).
- A host with `only_marked = true` is never offered a ticket whose text came from outside the team. A ticket records `outside: true` when its GitHub issue's author is not the owner, a yard App or a configured role, or when any comment folded into its brief (a ruling or plan comment) was not written by the owner, a yard App or a configured role (move.md section 3: a login not on the repo's `team_logins`, which holds the owner's, the yard Apps' and the roles'; a comment the brief does not carry is not read). Outside text is how a lane is talked into misusing the account it runs under.
- Git on every lane host uses tokens from `yardd` (worker.md section 3), so a lane's push comes from the agents App and needs no login the host holds.

The `host:` mark:
- A ticket carries at most one `host:` mark. Marking again replaces it. `yard ticket mark <id> host --clear` removes it, as `not-harness` clears.
- A `host:<name>` label marks its ticket (t-2903). On each tick `yardd` marks an open ticket that carries one such label and no mark, with the refusals of `ticket mark` below, and moves a ticket placed elsewhere as that command does. Only a label a role or admin set, or one the import or poll carried from the ticket's GitHub issue, marks: a label a lane supplied, or whose setter yard cannot tell apart from a lane's (every label set before this rule among them), does not, until a role or admin adds it again. An existing mark is kept, whatever the labels say: the rules on unknown, refused and doubled labels only decide whether an unmarked ticket gets a mark, and never clear one. An unmarked ticket with two host labels, a host not in `[hosts]` or a refused mark stays unmarked, and `yard ticket show` says why. A mark set or cleared by hand is not undone while the ticket's host labels are unchanged.
- On a host that also takes unmarked tickets, a ticket marked for it gets the next free lane, job slot or build slot there before unmarked tickets of its priority (order.md section 3, A ticket marked for a host goes first there).
- `ticket mark` refuses, and writes nothing, what it can know when the mark is set: a `<name>` that is not a configured host, a host that does not serve the ticket's repo, and an `outside` ticket marked for an `only_marked` host.
- What can only be known later is recorded when the ticket is passed over at placement: the host is down, its caps are full, or the ticket became `outside` after it was marked. `yard ticket show` and `yard status` print that reason, for example "held for host <name>: down". A marked ticket that cannot be placed is never silent.
- The three rules bind every path that claims, an explicit `yard run` and an asked host included. A claim that breaks one is refused with the reason and writes nothing.

The Mac's worker and runner are launchd daemons, `deploy/launchd/` (worker.md section 7).

## 4. The owner's passkey

The console is served by `yardd` on the tailnet over HTTPS (`tailscale serve` in front of `[console] listen`), which gives a stable origin for WebAuthn.

Enrol:
1. Admin runs `yard owner enroll --label phone`. It prints a one-time code valid for 10 minutes and stores its hash.
2. The owner opens the console's enrol page, types the code, and the browser runs `navigator.credentials.create` with `userVerification: "required"` and a resident key.
3. `yardd` verifies the attestation (format `none` is accepted; attestation adds nothing for one owner), then in one transaction marks the code used with `UPDATE ... WHERE used_at IS NULL AND expires_at > now` and stores the credential only if that update changed a row.

Sign in: a WebAuthn assertion against a fresh challenge, consumed the same way as a write's (step 3 below). Success sets a session cookie (`HttpOnly`, `Secure`, `SameSite=Strict`, `[console] session_days`, default 7). Every read under `/api/` needs a reader too: the owner's session, or a bearer token whose scope decides what it may read, since the build boxes on the tailnet run lane code (t-1187; `console-api.md`, "Every read wants a reader").

Writes come in two tiers. The signed tier is off unless `[console] signed_writes = true` (default `false`); with it off, the writes of the signed row need no assertion and the console never asks for the passkey after sign-in. They still take a one-use challenge bound to the action, so a press replayed or sent twice runs once. Why it is off is at the end of this section.

| Tier | Writes | Needs |
|---|---|---|
| Session | Ticket edit, priority, milestone and labels; a reply, a note, closing a topic or a question (the latter approves nothing), and an answer to a question whose `keep_list` field is empty. With `signed_writes` off, a reply that is only yes or no can also answer a keep-list question ("A typed yes or no", below) | A live session, and the `Host`, `Origin` and content-type checks of console-api.md |
| Signed | Ticket hold and close; an answer to a question whose `keep_list` field names an item; `pause` and `resume`; each action button | A live session and a fresh assertion over that action, as below |

The merge card and the card that changes a repo's rules (repo-policy.md; **not built**) are in the signed tier. Only a press answers them: no typed yes, no `yard answer --owner-said` and no `yard decision record --owner-said`. In a repo with `review = "off"` `yardd` posts `yard/review` from the repo's rules, with text that says so; everywhere else it still posts it only from a review worker's record.

- A session write is recorded on the board with the session's credential label and `signed: false`; a signed one with `signed: true`.
- An owner answer counts as approval of a keep-list item when it is `signed: true`, when it is an answer in session that the owner has confirmed (section 4a), or when it is a console answer to a question with `keep_list` set, made while `signed_writes` is off. A role that asks for such an approval without setting `keep_list` gets an answer that does not count, so the flag cannot be left off to skip the prompt. `yard read --decisions` shows the field.
- `yard owner revoke <id>` ends that credential's sessions. Removing a passkey from another signed-in device likewise ends its sessions on their next read and prevents the removed passkey from signing in again. Either removal also ends its push registrations and every legacy registration whose passkey is unknown, with a `push.removed` event for each; registrations of other passkeys stay. A non-live passkey removes nothing (D-2602-3). Legacy registrations survive the migration, but a removal before another device next registers silences that device until it registers again; legacy web registrations cannot re-register. `POST /auth/logout` ends the current session only.
- The console's routes are `/auth/enrol`, `/auth/login` and `/auth/logout`. Config: `[console] rp_id`, `origin`, `session_days = 7`. `yard owner enroll` and `yard owner revoke` are admin only. The routes that approve an app and issue a code from a signed-in device are designed below and not built.
- A typed yes or no. With `signed_writes` off, the owner's reply, made in a live session, is recorded as the answer to an open question with `keep_list` set when the whole text is yes or no: trimmed, without case, and without one closing full stop or exclamation mark (D-1415-1, D-1415-2).
  - The question is the one the reply names. A reply that names no post counts only when exactly one such question is open in the thread, and only when that question is the newest post a role wrote there: a yes or no after a later post by a role is a plain reply. The question stays open, and the role is told so with the reply, on the line before the quote: a yes must quote the question or follow it directly. What the role is told goes by the thread as it stood when the owner replied, so later posts neither add nor remove it; when the question has been settled since, it says that. A yes or no that quotes the question answers it wherever it is. Posts by the owner and events by yard do not count as a role's. Two open questions answer neither.
  - Ordinary posts are not candidates for this answer: yard checks for a question to the owner with `keep_list` set before looking for an answer to it, so a history of ordinary messages does not cause a reply-by-reply answer scan for each one (t-2976).
  - A question that offers choices takes the word only when exactly one option is for it: its key is the word, or its label is the word or starts with it followed by a comma, a full stop, a colon or a dash ("Yes, delete it"). An en or em dash may have spaces before it; a hyphen must have one, so "No-op for now" is not a no (D-1487-1). With no such option or several, the question stays open, and the role is told with the reply that no single option matched the word.
  - `yardd` writes the answer in the reply's transaction, through the console answer's code and checks, so it counts and closes the question as one does. The reply stays as a post, and the role is started once, on the answer.
  - It never answers a card, a recorded answer's confirm card (section 4a) included: only a button on the card does (D-1418-1). The text the role gets with such a reply says that the question is still open, or the record not confirmed.
  - Any other text, such as "yes, but shorten it", is only a post: it approves nothing on the keep list, the question stays open, and the role asks again with the changed action.
  - With `signed_writes` on, a typed yes or no is only a post: the signed answer is needed.
  - The note the owner closes a question with is never read as a typed yes or no, whatever it says (console-api.md, Kinds, `question`).
- A write with no session gets 401 `sign_in`; a signed write with a session and no assertion gets 401 `assertion_required`. An owner answer to a question with `keep_list` set is stored with `signed: true` when signed; `yard read --decisions` prints the field.
- With `signed_writes` on, the tiers keep keep-list approvals out of reach of a script injected into the console page through text a model wrote: it can post a note or an ordinary answer, which the board shows, and nothing on the keep list.
- Why the signed tier is off by default. A fresh assertion proves the owner's device made one approval. That is worth a prompt per approval only where nothing else can write an owner answer. While `enforce` is not `on`, the roles' sessions run as the Unix user that owns the store, so a session that meant to forge an answer would write the database and never touch the console; Until then the prompt costs the owner a touch per approval and stops no session that means to forge. One case it does stop, and that turning it off leaves open: a session misled by text it read, driving a browser in which the owner is signed in to the console, can press an approval. The permission rules see a click on a page, not a write to the store. So the owner signs in to the console only from a browser or profile that no agent tool drives; yard cannot check this, and it is the owner's standing step (Owner's steps). Turning `signed_writes` on is a step of the migration (section 6), taken with `enforce = "on"` or left off, as the owner chooses then.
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

Library: `webauthn-rs`, since the CBOR, COSE and origin checks are where hand-written WebAuthn verification hides bugs.

Passkeys: one is enough, enrolled from the phone. A passkey kept in a synced store (a phone's cloud keychain, a password manager) is already on the owner's other devices and outlives the phone. A second can be enrolled at any time with another code. A lost passkey is recovered over SSH, as above.

### Signing in through the browser, and by QR code

Designed in t-1784. The approve and collect routes are built (`console-api.md`, Approve an app); the pages, the Linux app and the QR code are not. A device whose app cannot use a passkey (Linux) signs in by the owner approving it in their own browser; a new phone is added by scanning a QR code. Both are one page with one set of rules. The passkey stays the only way in: no password, no account with us. The routes, with their inputs, answers and refusals, are in `console-api.md`, Passkey.

One page file is served at two addresses, and the address decides what it shows: `/enrol` adds this browser's passkey for a one-time code, `/approve` lets an app in. Rules for both:
- The page works only at `[console] origin`, and only a browser on the tailnet can load it.
- What the page is given comes after the `#` in its address, which a browser never sends to a server. The page's first act, before any request, is to read it and take it out of the address with `history.replaceState`.
- It asks for the passkey only after a press, never on load. It shows text it was given as text, and it cannot be framed.
- A code is stored as its SHA-256 only, works once, and is never logged.

#### Approving an app from the browser

The known weakness of approving in a browser is a person approving a request someone else started: in the device flow (RFC 8628, section 5.4) whoever started the request collects the session, and the standard offers only warnings against it. So the session here needs two things that meet only on the computer that asked: a secret the app keeps, and a code sent to that computer's own loopback address by the browser that approved. A request started on another computer gets nothing, even when the owner approves it.

1. The owner presses "Sign in" in the app. The app makes a random 32-byte verifier, which it keeps in memory and shows to nobody, its `challenge` (base64url of the SHA-256 of those 32 bytes) and a random `state`. It listens on `127.0.0.1`, on a free port, for this request only. It posts the `challenge` and its name, such as "Yard on <computer>", to `yardd`, which keeps the request for 5 minutes from then, by its own clock. After that it can be neither approved nor collected, however often the link is opened. A challenge is started once: while its request waits, its time cannot be put back, and once it is approved or has run out, `yardd` keeps it and refuses it for good, so neither an old link nor an assertion made for it comes back to life.
2. The app opens the browser at `<origin>/approve#challenge=<challenge>&port=<port>&state=<state>&app=<name>`. It shows a check code of six characters, made from the SHA-256 of the challenge.
3. The page makes the same check code and shows: "<name> asks to sign in to Yard", the check code, and "Approve only if you just pressed Sign in in the Yard app on this computer and it shows this code." The name is the app's own claim, and the page says so. The buttons are "Approve" and "Refuse".
4. "Approve" asks for the passkey. The assertion is over a challenge issued for this approval alone (its action is `approve`, the app's challenge and the name), so an assertion made for a sign-in or a write cannot approve, and an approval's cannot sign in or write. Only `[console] origin` is accepted in it. `yardd` gives that challenge, and takes the approval, only while the request it was told of in step 1 is waiting, with that name; an approval ends the request, so a link approves once.
5. `yardd` answers the page with a one-time code bound to the app's challenge. The page goes to `http://127.0.0.1:<port>/answer?code=<code>&state=<state>`. It builds that address from the port alone (a whole number, 1024 to 65535), so a link cannot name another host.
6. The app ignores an answer whose `state` is not its own and goes on waiting. For its own, it posts the code and the verifier to `yardd` and gets a session token, once. It then answers the browser with a small page of its own and closes the port.

- Proof that the request is the app's own: the verifier. The code alone is worth nothing, so an answer caught on the way (another program on the port, the browser's history) gives no session. `state` is no secret; it only sorts out stray answers.
- Spotting someone else's request: the page is refused when the browser says a web page sent it there. A load of `/approve` whose `Sec-Fetch-Site` header is anything but `none` gets 403 and "Open this from the Yard app." A browser sends `none` when no page asked, as when an app opens an address; a request without the header passes. This does not catch a link pressed in a mail or chat program that is not a web page: there the check code, which no app on the screen shows, is what the owner has to go by. UNVERIFIED in Chrome and Firefox on Linux: the Linux app's ticket tries it first.
- Approving signs in the app and not the browser: the page gets no cookie.
- The session is an ordinary one: `session_days`, ended by `POST /auth/logout` or by revoking the passkey that approved it. `yardd` logs each approval with the app's name and the passkey's label; there is no alert, as with any sign-in.
- It works only when the browser and the app are on one computer. In a browser elsewhere the last step finds nothing listening, and no session is made.
- It is for an app that cannot use a passkey itself. The Mac and iPhone app keep their own sign-in (app.md, Sign-in).

| What runs out | After |
|---|---|
| The request, from step 1, in `yardd`: the app's wait, the approval and the collection | 5 minutes, the one-time code included |
| The passkey prompt's challenge | 2 minutes, as every challenge |
| The one-time code | 60 seconds or the request's end, whichever is first, or one use, right or wrong |

| What happened | The page shows | The app shows |
|---|---|---|
| Approved | The app's own page: "Yard is signed in. You can close this tab." | It is signed in, and the refused write is sent once, as after any sign-in |
| "Refuse" pressed | The app's own page: "Refused. Nothing was signed in." (the page goes to `/answer?error=refused&state=<state>`) | "Sign-in was refused in the browser." with "Sign in" |
| The passkey prompt cancelled | "Not approved. Try again, or refuse." | Still waiting |
| Five minutes passed, or the request was already approved | On the press of "Approve", with no passkey prompt: "This request has run out. Press Sign in in the Yard app again." and no buttons | "Sign-in ran out. Press Sign in to try again." |
| `yardd` did not take the request at step 1 | No page is opened | "Sign-in could not start. Press Sign in to try again." |
| The code was too old or already used | The app's own page: "Not signed in. Go back to the Yard app." | "Sign-in did not finish. Press Sign in to try again." |
| The address is missing a part, or a part is malformed | "This link is not complete. Press Sign in in the Yard app again." | Still waiting |
| No passkey is registered | "No passkey is registered for Yard yet. Run yard owner enroll on the yard host." | Still waiting |
| Nothing listens on the port (the app was closed, or the browser is on another computer) | The browser's own "cannot connect" page | Nothing, or still waiting |

While it waits, the app's sheet says "Approve this in your browser", with the check code, "Open the browser again" and "Cancel". "Cancel" closes the port.

UNVERIFIED: that Chrome and Firefox follow a move from the console's `https` page to `http://127.0.0.1` without a warning, and that `xdg-open` keeps what follows the `#`. If either fails, this part of the design comes back before the app is built.

Rejected:
- The device flow: the app asks `yardd` until the request is approved, and is given the session. The request `yardd` keeps here only times it out; it yields nothing without the loopback code. Whoever starts the request collects the session, so one careless approval gives a stranger the owner's session.
- The owner copying a code from the page into the app. It needs no loopback, but a person can be talked into reading a code out.
- Typing the check code into the page. Whoever sends a false link sends its code with it.
- A link with a scheme of the app's own (`yard://`). Any program can register the same scheme, and loopback needs nothing installed.

#### Scanning to enrol

- `yard owner enroll --label <name>` prints the code, the address `<origin>/enrol#<code>` and a QR code of that address, drawn in text blocks. With no `[console] rp_id` it prints the code alone. The code is as today: 80 random bits, one use, 10 minutes.
- Out of logs and history. The code follows the `#`, so it is in no request line, and `yardd`, `tailscale serve` and a `Referer` never see it there. It travels only in the body of the two enrol requests. The page takes it out of the address before anything else, which clears it from that tab's history. A browser may still have written the full address to its own history or synced it (UNVERIFIED); what is left there is dead once used, or after 10 minutes.
- The page shows "Add this device to Yard" and one button, "Add this device", since a browser may refuse a passkey prompt nobody pressed for. Opened with no code, it shows the field to type one, as today.
- The browser it was scanned in is signed in, and only that (D-1784-1). `POST /auth/enrol` carries `"sign_in": true` from the page. `yardd` then makes the session in the transaction that uses the code and stores the passkey, and the answer sets the session cookie. The page remains on the enrolment confirmation. The code and a user-verified passkey creation are enough to start it: whoever holds both could sign in straight after.
- `"sign_in": true` is taken only when the credential's client data names `[console] origin`. The app's origin, `https://<rp_id>`, which an enrolment without it may use, is refused. With the console on port 443 the two are the same text, so there it is the flag that tells them apart: the app does not send it, and its "Enrol with a code" adds the passkey and does not sign in, as app.md has it.
- A phone that already holds a synced passkey for Yard cannot make a second one in the same store. The page then says "This device can already sign in to Yard." The code stays good.
- A code that is wrong, used or expired: "That code is wrong, used or expired. Make a new one." A cancelled prompt leaves the page as it was, with the code still good until its 10 minutes are up.
- The phone must be on the tailnet before it scans, or the page does not load. `yard owner enroll` and the sheet that shows a QR code both say so.

The installed Mac or iPhone app keeps its own session. To use it after scanning, the person opens it and presses "Sign in". Apple's documentation says an app may use passkeys only for a domain it is associated with, and that those passkeys are iCloud Keychain credentials; the app is associated with `rp_id`, which is what a passkey made on the page belongs to. So the passkey should be offered there, but Apple does not say in so many words that one made in a browser is offered in an app, and nobody has tried it: UNVERIFIED. If it is not offered, "Enrol with a code" in the app still works.

Yard added to an iPhone's home screen may not share Safari's session. If it does not, the person signs in there once with the same passkey. UNVERIFIED until t-1791 tries it.

Rejected: passing the session from the page to an installed app. It puts a secret in a link that another app or a log could catch, and needs code in each app, to save one passkey prompt (D-1784-1).

#### Showing the QR code from a signed-in computer

- "Add a device" in Settings asks for a name for the new device, then for the passkey, then shows the QR code, the same address and code as text, and the minutes left.
- `yardd` issues a code only for a live session and a fresh passkey assertion over that very request, even with `signed_writes` off. A session alone never gets one, so a stolen session cannot become a passkey. This is the one write whose assertion no setting turns off.
- The code is in that one answer and is not shown again; "New code" asks for the passkey again. A new code ends the unused one the same passkey issued before, and revoking a passkey ends the unused codes it issued.
- Recorded: the code's row names the passkey that issued it (`issued_by`, NULL for one made on the host), and the new passkey's row carries that on (`added_by`).
- The alert: every passkey added, by either route and from the page or the app, writes one `alert` from `yardd` to the owner, in the transaction that stores it: "New device added: <label>", then "With a code made on the yard host." or "With a code from <label of the issuing passkey>.", then "Not you? Remove it in Settings, or run yard owner revoke <id> on the yard host." It is a thread root like any alert to the owner.
- The sheet watches the passkey list and changes to "Added: <label>" when the device is in.
- An app that cannot use a passkey cannot make the assertion. On Linux the app cannot make signed writes or add a device itself.

#### Stored

The approval's two tables are built; the two columns are not:
- `app_requests`: `challenge` (the app's), `name`, `expires_at`. A row is deleted by the approval, in the transaction that stores its code; one that has run out is dead, and the next start removes it.
- `app_approvals`: `code_hash`, `challenge` (the app's), `credential_id`, `name`, `expires_at`. A row is deleted by the attempt that collects it, in the transaction that makes the session.
- `owner_enrolments.issued_by` and `owner_credentials.added_by`: a passkey's id, or NULL.

These too are hashes and names, not secrets.

#### The tickets

The first lands before the other two, which run side by side.

| Ticket | What it does | Files |
|---|---|---|
| 1. The shared page | **Partly built.** `/enrol` and its passkey enrolment exist. A shared page, `/approve`, approve and collect routes, sign-in at enrolment and the new-passkey alert remain. A finished enrolment stays on the page and says "This device is added and signed in." | New `yard/console/connect.html` and `connect.js` (in place of `enrol.html` and `enrol.js`), `yard/console/home.html`, `yard/console/check.sh`; `yard/src/service/console.rs`, `yard/src/service/console/passkey.rs`, `yard/src/service/console/tests/`; `yard/src/store/owner.rs`, a new migration in `yard/src/store/migrations/`; `yard/docs/contracts.md` (Console: the pages and the `/auth/` routes) |
| 2. The Linux app | **Not built.** First tries the UNVERIFIED points of the approval above. Then the listener, opening the browser, collecting the token, and the sheet's words. Keeping the session across a restart is a ticket of its own | `app/src/platform.rs`, a new file under `app/src/platform/`, `app/src/client/auth.rs`, `app/src/ui/signin.rs`; `yard/docs/design/app.md` |
| 3. The QR code | **Partly built.** `yard owner enroll` issues a one-time text code and the app has code enrolment. The QR code and address, route issuing a code with its always-signed tier, and "Add a device" sheet remain | `yard/Cargo.toml` (a new QR crate), `yard/src/service/owner.rs`, `yard/src/service/console/passkey.rs`, `writes.rs` and `settings.rs` in `yard/src/service/console/`, `yard/src/store/owner.rs`; `app/Cargo.toml`, `app/src/client/auth.rs`, `app/src/ui/settings.rs`, a new sheet beside `app/src/ui/enrol.rs`; `yard/docs/contracts.md` (Console: the write tiers) |

Tickets 2 and 3 both touch `app/src/client/auth.rs`, each adding calls of its own.

## 4a. An answer given in a role's session

The owner often answers a role in that role's own session, not on the console. Section 4 alone gives no way to record that answer as the owner's: the role could only record its own decision and quote the words, and the record would say a role decided what the owner decided.

| Item | Rule |
|---|---|
| The record | A decision of kind `owner_session`: `yard answer --owner-said <text>` on a question, or `yard decision record --owner-said <text>` with a subject. `text` is the owner's words, quoted, with nothing added and kept as given, spaces included. A `--said-at` that is not a real calendar date is refused |
| The owner's note on a console unpark | An `owner` decision in the owner's own words, recorded by the console unpark write (console-api.md) at its tier, in a signed-in session; no role records it, so it is not one of the answers listed for the owner to check. A role's `yard unpark --note` stays a `role` decision, and `--owner-said` stays the only way a role records the owner |
| Who may write it | A role, with its own token, for what the owner said in that role's session. The decision carries the role as `recorded_by`. A lane, a worker and admin cannot |
| What may not be written | An answer another role or session relayed. The role that heard it records it; nobody else can. Yard cannot check where words were heard, so this is a standing rule in every role's charter, and `recorded_by` says who answers for the record |
| What it counts for | Everything an owner answer counts for. For a keep-list item it counts once the owner has confirmed it, or at once and for its recorder alone when nobody else is to act on it ("A record has a life", below). It is shown everywhere as "owner, in session, recorded by <role>", never as a signed answer, and `yard read --decisions` gives the kind |
| The owner sees each one | A record that counts at once writes the owner no post, thread or push: it shows in the console's list and as the event line in the thread it is about, and never as needing the owner. A `pending` record is its confirm card in Needs you ("What the owner sees", below). The console lists the last 30 days of both with "Not what I said" (console-api.md (Settings)). A retraction sends an `alert` from `yardd` to the recording role, with the id and, except for a recorder-only record, the text, which starts it. For a recorder-only record the alert tells the recorder to read the record instead; existing alerts are not rewritten |
| Retracting | "Not what I said" is a session write. It appends `decision.retracted` with the owner as actor; the decision no longer counts from then, a ticket it unparked is parked again with reason `questions` when it has not merged, and the recording role is told. What was already done under it is not undone: the note says what that was. `decision.retracted` annotates the record like `park.moved`: a park before it stays the ticket's last record, so a parked ticket's answer is still taken |
| The latest answer holds | A console answer and one recorded in session carry the same weight. Where two disagree on a subject, the one the owner gave later holds, whichever way it came: console, in session, or the owner's note on a console unpark. "Later" is by when the owner said it, not when it was recorded: each record carries that time (`--said-at`, by default the time of recording) with the exact words. Not decided: whether, with `[console] signed_writes` on, a signed answer should hold over a later one in session. It is decided when that setting is turned on; until then the later answer holds there too. The brief, the resolution and a bare unpark's ruling carry only the answer that holds: when a console answer replaced one in session, the console answer is carried in its place. `yard read --decisions` marks every answer, console or in session, `holds` or `replaced` |
| Changing an answer | The owner says so, on the console or in any role's session; that session records it and it holds from then. An answer closes its topic, so on the console the change is a note to the role that asked, or an answer to its next question |
| Subject | What two answers must share to disagree: a ticket or a topic. A console answer's subject is its topic, and the ticket the question names where it names one. A record in session names its subject with `--ticket <id>` or `--topic <post>`, or is an answer on a question and takes that question's |
| Read before acting | A role reads `yard read --decisions --ticket <id>` or `--topic <post>` just before it acts on an owner answer, not only when it first got it. That read prints every owner answer on the subject, whoever asked the question and whichever role recorded it, so a reversal the owner gave another role stops this one acting on the older answer. Until that read exists, `yard read --for <name> --decisions` also lists the answers in session on a ticket `<name>` asked about or recorded a decision on. A standing rule in every role's charter |

### A record has a life, and reaches the role that acts

A record has a life for three reasons. An answer given to one role must reach the role that has to act, which cannot treat a relay as approval. A record that counted for ever would turn "lift it" for one job into a standing permission a month later. And a record is one role's account of the owner: a role asked to act on a keep-list item cannot tell a quote from a misreading, and the owner's retraction comes after the action.

**One exact question first.** A role acts on a keep-list item only after the owner's plain yes to a question that names the exact action and its target (t-1452; the owner approved this on 2026-12-22).

- The owner said yes to such a question: the role goes ahead and does not ask twice.
- The owner brought it up unasked, or in loose words: the role asks once, then waits for the yes.
- The owner said "yes, but": the role changes the plan and asks again.
- It asks where the owner is talking: a `keep_list` question in that thread on the board, or in the session when they are there. On the board `yardd` holds both the question and the reply, so no record is written and nothing waits for a confirmation.
- Recording an answer from a session is for break-glass use, when the owner works in a session and not on the board. `--asked` then takes the exact question.

What a record holds:

| Flag on `yard decision record --owner-said` | Rule |
|---|---|
| `--asked <text>` | Required. The question the owner was answering, or what was on the table, in the words used. With `--keep-list`, the exact question the owner said yes to, naming the action and its target. "Lift it" means nothing without it |
| `--covers <text>` | Required. The action, its target (a ticket, a pull request, a host, a setting and its new value) and any bound the owner gave ("for this project's lanes only"). The role that acts does this and nothing wider |
| `--life once\|until:<time>\|standing` | Required; there is no default, so the role chooses each time. `<time>` is as `--said-at` takes it (RFC 3339 with an offset, or Unix milliseconds) and is refused when past |
| `--ends-when <text>` | With `standing` only. An event `yardd` cannot see ("the new host is in service") |
| `--keep-list <item>` | Names the keep-list item the answer approves. A record without it approves no keep-list item. Whether the owner confirms it first follows from `--for` |
| `--for <role>` | Repeatable. Each role that must act. With `--keep-list`, any name but the recorder's makes the record `pending`; none, or only the recorder's own, makes it for the recorder only. Adding another role later takes a new record |
| `--ticket <id>`, `--topic <post>` or `--title <text>` | The subject. `--title` opens a topic for a record about no ticket |

`yard answer --owner-said`, an answer on a question, takes none of these: the question is what was asked, its ticket or topic bounds it, and its `keep_list` field is the item. Its record is `once`. `yardd` fills `asked` from the question (the job's question for a `question` park, the open question posts on the ticket for a `questions` park, the named post or its topic's root with `--topic`) and `covers` with "the answer to that question, for <ticket> only", so `yard read --decisions` shows both. An answer to a question with `keep_list` set is `pending`, whether the question is a topic's root or a post inside it, when anyone but the recorder asked it: another role, a job or `yardd`, since that is who acts on it. The ticket stays parked while it is `pending`: confirming it writes the answer and the unpark on the ticket, when the ticket is still on the park that was answered, and "Not what I said" then parks the ticket again. When the recorder asked it, the record is for the recorder only, and the ticket stays parked.

| Item | Rule |
|---|---|
| `once` | Covers one decision on one subject, which several actions may carry out (a ruling, an edit, a merge). Each role that acted runs `yard decision use <id> --did <text>` when it has finished; the record is `used` when every `--for` role has, or, with no `--for`, at the first. A `once` record on a ticket is `expired` when the ticket closes. One on a topic is `expired` when not used within `[owner] once_days` (7; a kept setting, settings.md), and the role asks again |
| `until` | Holds to its time, then is `expired` |
| `standing` | Holds until it is ended, replaced or retracted. Written only when the owner's words state a rule ("always", "from now on", "the rule is"); a role in doubt writes `once`. A standing rule in every role's charter |
| Ending one | `yard decision end <id> --why <text>`, by any role: the `--ends-when` event happened, or the owner said so. Ending narrows what is approved, so any role may. It says the answer was right and is over. `use` needs a record that holds; `end` takes one that holds or is replaced. Both refuse a `pending` record and every other state, naming the state |
| A keep-list item waits for the owner when another acts on it | A record with `--keep-list` whose `--for` names a role other than the recorder (the recorder named too or not), and an answer in session to a question with `keep_list` set that anyone but the recorder asked, is `pending` until the owner confirms it on the console, which shows the question, the words, what it covers, its life and who recorded it. Confirming is a write of the tier section 4 gives an answer to a keep-list question. A `pending` record approves nothing; one not confirmed within `once_days` is `expired`, and so is one whose life ends first (an `until` time passes, its ticket closes): the life's end is read before the wait, so an expired record cannot be confirmed. So nobody runs a keep-list action on another role's account of the owner alone, and the owner is asked once, in one place, whichever roles act |
| For the recorder only | Any other keep-list record holds at once, for its recorder: that role has the owner's words first hand, so a confirmation adds nothing. It lets the recorder act with its own hands and gives nothing to anyone or anything else; in doubt, no approval (D-1452-1). Jobs and `yardd` are not the recorder: it is in no job's brief, approves no held workflow-file change, unparks no ticket and settles no keep-list park, and a write that cites it for a ticket (`yard unpark`, a placement, a finding's cause) is refused. For a ticket's own work the answer goes through the ticket's question, and counts once confirmed. `yard decision use` by another role is refused with "for <recorder> only; another role needs a confirmed record". It shows in Settings, "Answers recorded for you", with "Not what I said" and "End". Whether a record is for its recorder only is stored when it is written, so records from before this rule keep their meaning, `pending` ones included |
| One for the recorder only still replaces | The latest answer holds for everyone: once such a record is written, an earlier answer on its subject is no longer in force for any role, whichever way the later one goes. The other roles see no approval in force, and ask or wait for a confirmed record. "Not what I said" on the later record puts the earlier one back in force. When the later one is used, expired, or ended in any other way, the earlier one does not come back |
| Said back | The command prints the record. For a life other than `once` the role says the life to the owner in the same session when it records, so a wrong one is corrected there. A standing rule in every role's charter |
| The role that acts | `yardd` posts each `--for` role an `alert` with the id, the question, the words, what it covers and the life: when the record is written, or, for a `pending` one, when it is confirmed. An alert is a post: it starts the role's activation, and a role running as a session gets it at its next `yard wait` |
| No second ask | A role does not ask the owner to confirm an action that a record which holds plainly covers: it acts and names the record's id. A standing rule in every role's charter |
| Plainly covers | The record names the action, its target and any bound, and the role's action is inside all three. An action reached by likeness ("they approved X, and Y is the same kind") is not covered. For a keep-list item the record names that item and is confirmed, or is the acting role's own, for its recorder only. The role still asks, with one question on the record's topic that says what is open, when: its action differs from what the record covers, even by doing less; the target has changed since the answer (a head moved, a host was replaced); two records that hold disagree; or the action cannot be undone and the record does not say so |
| A relay | A statement another role relayed, with no record, is information only, as before |
| What holds | Of the owner's answers on a subject that hold, the latest holds, by when the owner said it. A record that is `pending`, `used`, `expired`, `ended` or `retracted` does not hold: it is in no brief and approves nothing. When a `once` record stops holding, an earlier `standing` one on the subject holds again, unless the `once` record was for its recorder only |
| Expiry | Decided at each read, by the time or the ticket's state; there is no timer. `once_days` counts from when the record was written, not from `--said-at`. A record that stops holding by use, expiry or ending parks nothing: only a retraction parks a ticket again |
| Nothing is edited | A record is never changed. `decision.used` (with the role and `--did`), `decision.ended` and `decision.confirmed` are events appended to it, so each keep-list action is traced to the owner's words |
| Reading | `yard read --decisions` prints, for each record, what was asked, the words, what it covers, the life and the state: `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`. Of a record for its recorder only, every other role gets one line in every form of the read, `--json` included, and in its brief: the id, who recorded it, its ticket or topic, and "for <recorder> only; another role needs a confirmed record", with none of the words. The recorder, the owner's console and admin get it whole. `yard search` leaves it out for another role, and the export of a ticket leaves it out. `yard query` by another role reads its row in `decisions` with that sentence as `text`, and every column but its id, number, kind, ticket, topic and recorder as NULL |
| What the owner sees | Records that are `pending` show as needing the owner: each is one confirm card in Needs you, with "Confirm" and "Not what I said", counted once, and its push says the role needs the owner to confirm an answer and gives the question asked (console-api.md, "Confirm what you said" and Notifications). The console's list of recorded answers (console-api.md (Settings)) shows every record that holds, whatever its age, and the last 30 days of the others. A record that holds has "Not what I said" and "End". "End" is a session write |

The standing rules this section puts in every role's charter, under `## Standing rules`, as one text:

- Read before acting: just before acting on an owner answer, read `yard read --decisions --ticket <id>` or `--topic <post>`.
- Record `--life standing` only when the owner's words state a rule ("always", "from now on", "the rule is"); in doubt, `once`.
- When the life is not `once`, say it back to the owner in the same session when you record it.
- Do not ask the owner again about an action that a record which holds plainly covers: act and name the record's id.
- A record plainly covers an action when it names the action, its target and any bound, and the action is inside all three; for a keep-list item it names that item and is confirmed, or is your own record, for you only. Ask instead when the action differs from what it covers, the target has changed, two records that hold disagree, or the action cannot be undone and the record does not say so.

The commands and routes:

- `yard decision record --owner-said` refuses an unknown role in `--for`, and refuses `--title` with `--ticket` or `--topic`.
- `yard decision use` is refused for a life other than `once`, for a role not named when roles are named, for any role but the recorder on a record for its recorder only, and twice by one role. `use` and `end` append events and change no row's words.
- Confirming is `POST /api/decisions/{id}/confirm`; confirming twice confirms once. "End" is `POST /api/decisions/{id}/end`, which appends `decision.ended` with the owner as actor, and is refused on a record that does not hold. A record that neither holds nor is `pending` shows no button.
- `contracts.md` lists `decision.used`, `decision.ended` and `decision.confirmed`. `[owner] once_days` is in `contracts.md`'s Config and settings.md's kept list.
- `recorded_answers[]` in `GET /api/system` carries `asked`, `covers`, `life`, `ends_when`, `keep_list`, `state` and `for`. The list holds every record that is `pending` or holds, whatever its age, and the last 30 days of the others. `recorded_answers[]` in `GET /api/needs-you` carries the same fields for every `pending` record, which Needs you draws as cards. A `pending` record counts in what needs the owner.

A life is required, with no default, because most answers are for one decision and the ones that matter most a week later are rules. `yardd` never ends a `standing` record after a number of days: a rule the owner gave must not lapse silently, and the console lists what holds, with its age. A record is not voided when its target changes, since `yardd` cannot see most targets; the role that acts checks.

A rule outside yard that tells a session never to act on an approval another session relayed stays as it is: a confirmed record is the owner's own press, not a relay. Where such a rule names its exceptions, adding yard's records to them is the owner's step.

What this gives up. A session's record can replace a console answer, a keep-list approval included, and can widen it as well as withdraw it. A signed answer proves the owner's device made it. An answer in session proves only that a role's token wrote it, so a role that misreads the owner, or a session that is taken over, can put words in the record as the owner's, for a keep-list item too. The note for each record that counts at once, the confirm card for a keep-list one another role is to act on, and the retraction are what stand against that; the note and the retraction act after the fact. A keep-list record for its recorder only has no card: a role that misreads the owner can act on it before the owner sees it in Settings, as it could on the owner's words in its own session.

## 5. The two GitHub App keys and optional outside key

The owner's optional personal access token is named by `[github.outside] key_credential = "outside.token"`. The unit loads `outside.token` from the same protected credentials directory with `LoadCredential=`, and `SetCredential=outside.token:not-connected` supplies the missing-file default. Only yardd reads it; absence, the sentinel or an unreadable file never prevents startup. `yard doctor` reports loaded or not loaded without failing for absence. Remove the file and restart to disconnect it. It is never an argument, process environment credential, log, error or `github_calls` value. The separate outside HTTP client has no redirects or retry layer, and permits only the two writes above; it never exposes the key through `gh-token`. The two App keys retain their required-key startup rules below.

On a Linux host, the activations of a role with no account set are trusted owner-side sessions sharing yardd's uid and admin access to the store, including with a service-host worker token. They need the owner's harness login; a role whose `account` is set has its own user and login instead (section 3, A Unix user per role). On a Mac home each role has its own from the first start. The review-trust and enforcement guards continue to cover in-process lane jobs, not these role sessions.

- On yardd's host (Linux) both PEM files sit in a root-owned directory, mode 0400. The `yardd` unit loads them with systemd's `LoadCredential=agents.pem:<path>` and `LoadCredential=reviewer.pem:<path>`. systemd copies them to a directory only the running service can read. A shell as `yard` cannot read the source files. The unit also has `SetCredential=agents.pem:not-connected` and `SetCredential=reviewer.pem:not-connected`, which systemd uses only when that file is not there, so it starts with the folder empty. A configured `key_credential` that reads `not-connected` is a missing key, and `yardd` exits at start naming it.
- On a Mac home, decided and not built, launchd has no `LoadCredential=`. Both files sit in `/etc/yard/credentials`, which only `yard` can open (folder 0700, files 0400, owner `yard`), and the `dev.yard.yardd` plist sets `CREDENTIALS_DIRECTORY` to it. A shell as `yard` can read them there, so nothing but `yardd` runs as `yard` (section 3, yardd's host (a Mac), Keys). The rest of this section holds for both.
- Config: `[github.agents] key_credential = "agents.pem"` (and the same for `reviewer`), read from `$CREDENTIALS_DIRECTORY`. yardd's host uses it in place of `key_path`; `key_path` stays for tests and the scratch setup. Each App has exactly one of `key_path` and `key_credential`, or the config fails to load. `deploy/systemd/yardd.service` has `User=yard`, both `LoadCredential=` lines and both `SetCredential=` lines. With no repo, `[github]` may be left out and no key is loaded (setup.md section 8).
- `yardd` keeps the key in memory only while signing a JWT.
- Agents App tokens reach the conductor and lanes through `yard gh-token --repo owner/name`, which returns an installation token limited to that repo and to the caller's permission set. GitHub's tokens last 1 hour. `yardd` gives the same token again to the same caller for the same repo and the same permissions until it is 50 minutes old, so one it hands out has at least 10 minutes left; another caller, repo or permission set gets its own. A restart of `yardd` starts afresh. The sets:
  - conductor (worker): `contents`, `pull_requests`, `issues` and `actions` write; `checks` and `statuses` read.
  - role: the conductor's set, for a configured repo naming it as `role`, import `triage` or `second_review.role`; the role with `chief = true` gets every configured repo. Other repos are refused by name. The set carries no `workflows` unless explicitly requested by a grant holder.
  - lane: `contents` read, for its ticket's repo. A job fetches; it does not push, open a PR or comment. The conductor does every GitHub write (contracts.md), so repo code running in a job holds nothing that can write to GitHub.
  - review worker: `contents` read, for the repo of a ticket `yardd` sent it.
  - no token `gh-token` gives carries `administration`, `checks` or `statuses` write, and the code behind it refuses to ask for them; only a grant holder's explicit `workflows` request adds `workflows` write.
  - admin: any configured repo, the conductor's permission set, never `workflows`.
- `yard gh-token` prints the bare token; with `--json` it prints `{token, expires_at}`. The socket and HTTP command answers that JSON. `expires_at` is the ISO 8601 UTC string GitHub gives. Each request for a new token to GitHub goes to `github_calls` with the actor.
- `worker:review` gets `gh-token` only once review trust is on, only for the repo of a review, behaviour review or verify job `yardd` launched on it, and only after the review worker's receipt for that job is recorded (Review trust comes from the worker's receipt, below). A job that is reserved but not sent, or that ran in a lane before `trust-on`, gets no token.
- The config load does not read a `key_credential`. `yardd` reads it at startup and refuses to start when `$CREDENTIALS_DIRECTORY` is unset or the file is missing. `yard doctor` asks `yardd` which keys it loaded; with `yardd` down it says it cannot check and that systemd loads the key (on a Mac home, that `yardd` reads it from its keys' folder).
- A `key_credential` file systemd gives a `User=` service is root-owned with its access in an ACL, which `stat` shows as 0440. So a key file directly inside `$CREDENTIALS_DIRECTORY` that root owns, with no access for others and no write for group, is read in any mode; every other key file needs no group or other bits (t-1422, `push::apns::mode_allows`). The Yard app's push key (`[console] apns_key_file`, app.md Notifications) follows the same rule. `yardd` gives why it refuses that key in its status (`push`, with `off` and `key_refused`). It tries the key at each ask, from the config in force, as each send does, so a chmod or a config reload shows without a restart; and it tries the key even while another `apns_*` setting is unset. `yard doctor` asks it: a refused key fails with that reason; a loaded one passes; with `yardd` down, or an older `yardd` that does not answer, it passes and says it cannot check. Unset, push is off and the check passes. The answer never carries the key or its contents (D-1422-1).
- A role activation's git uses its activation token and the network API, with its own git config and a helper without `--socket`; it never falls back to the socket's admin identity. yardd's git and lane, review and worker jobs retain their existing helpers.
- `yard credential` is a git credential helper that calls `gh-token` for the remote's repo, so a long lane never holds a stale token: what it gets has at least 10 minutes left. It reaches `yardd` by what its environment and config give it: the network API when `YARD_URL` or `[client] url` is set (section 2, The network API), the socket otherwise. It speaks git's credential helper protocol for `get` only; `store` and `erase` do nothing. The token it presents decides what it gets back: the lane's token gets `contents` read, the worker's own token gets the conductor's set. Git sends a helper no URL path by default, so the worker sets `credential.https://github.com.helper = !yard credential` and `credential.https://github.com.useHttpPath = true` in each worktree, a reused one included. Until the network API is in place, a local job reaches `yardd` only by the socket and a check's environment is clean, so the launch puts the config on the command line, and names the `yard` binary it is running by absolute path, since a check's `PATH` need not hold yard's directory: `!'<yard>' --config '<yard.toml>' credential`. An empty `helper =` comes first, on purpose: it drops any helper configured earlier, so a stale one cannot hand a lane a long-lived token. The helper answers only `protocol=https`, `host=github.com` and a `path` of `<owner>/<name>` or `<owner>/<name>.git` naming a configured repo; for anything else it prints nothing, so git falls through and gets no token. `gh` gets `GH_TOKEN="$(yard gh-token --repo owner/name)"`.
- No git process that holds a token that can write runs in a repository a job could have written. A job can plant a hook, a filter, an `fsmonitor` command, a `credential.helper` or a rewritten remote URL in its worktree's git config, and git would run it with whatever is in the environment. A worktree shares its clone's git directory, so what a job plants there is the clone's config and hooks too: the clone a lane's worktree hangs off counts as written by the job. So every git command in a lane's worktree or in that clone, the conductor's included, runs with the lane's token and no other; that token reads and cannot push. Every write to GitHub through git, the push of a commit and the deletion of a branch, is made from a bare repository per repo that the worker owns and no job's user can write: the commit to push crosses from the worktree as a bundle file (`git bundle create`, run in the worktree with no write token), the worker fetches it from the bundle into its own repository, and pushes by refspec from there with its own token. A bundle is data: fetching from one runs nothing of the lane's. A bundle that holds a ref other than the expected commit is refused. This binds from migration step 5; before it, jobs and `yardd` share a user and a job can already read the store. Turning off hooks and `fsmonitor` with `-c` on each command is not enough, since the list of settings that run a program is long and grows with git.
- The reviewer key never leaves `yardd` and has no command. `yardd` posts `yard/review` on a commit when the store shows the reviews on that ticket recorded on that exact head with no open finding, counting only `review.done` and `verify.done` records whose actor is `worker:review` and whose job has a receipt for that head (below). The actor is resolved from the review worker's token, which only `yard-review` holds; no job, lane or lane-host worker can read it (section 3). This rule and the review worker land together, and the rule turns on only through `yard review trust-on` (migration step 7); until then `yard/review` is posted from every review record, as section 7 says.
- The reviewer key also posts `yard/ci` on a PR's head, for a repo that sets `ci_verdict`: `yardd`'s verdict on that head's CI (ci-throughput.md section 1). It is a commit status like `yard/review`, so the App's `statuses` permission covers it and nothing widens. It is never posted on main.
- Every token made at GitHub goes to `github_calls` with the actor. Each `gh-token` request, a reused token's included, also writes one row of its own, with method `gh-token`, the repo as its route, the actor and an `outcome` of `granted`, `refused`, `unconfigured` or `github_error`, so a refused request leaves a record too.
- A Mac that is a lane host only holds neither key once its worker uses `gh-token`.

The `workflows` permission: roles, not lanes.
- A `gh-token` carries `workflows` only for a role whose config grants it (`may = ["workflows"]`, section 1), and only when asked for: `yard gh-token --repo <r> --workflows`. A grant holder gets the conductor's set plus `workflows`; anyone else sending the flag is refused; without the flag nobody gets `workflows`. Conductor and lane tokens never carry it.
- `yard gh-token --repo <r> --read-only` narrows the caller's set to `contents` read, which any actor that gets a token may ask for and none gets wider by asking; with `--workflows` it is refused. A lane host's worker asks it for the token its runner fetches a tools commit with (worker.md section 9), so a token with the conductor's set never reaches where jobs run.
- A ticket whose push changes a workflow parks at push with the new reason `workflow_edit`, for the roles holding the grant. One of them pushes the branch with its own token and unparks; the change then goes through the PR, CI and review like any other.
- What counts as a workflow change: a path under `.github/workflows/` whose content at the head to be pushed differs from both its content at the remote branch's head and its content at the newest commit of the base branch that is an ancestor of the head to be pushed. Blobs are compared, not commit lists. That leaves out what is already pushed and what came in with a merge of the base branch, and still catches a merge commit whose resolution changes a workflow, because that content matches neither side. A path absent on one side differs from a path present. One case passes the compare and may still fail at GitHub: a branch that puts a workflow it changed earlier back to the base branch's content. The content is the base branch's, `permissions:` included, so nothing is asked, of a role or of the owner: the branch ends with the workflow the base branch already runs, which grants nothing the repo does not grant today; if GitHub refuses the conductor's push for want of `workflows`, the ticket parks `workflow_edit` all the same. A second case: GitHub compares a branch it is asked to create with main's tip, not the merge-base, so a first push of a branch that is behind main on a workflow it never touched is refused too. The push step merges main into it first; a conflict starts the merge repair, and the park comes only when GitHub still refuses once main is in the branch (parks.md section 3b, DECISION-t-1456-1, which replaces the held push on a conflict from DECISION-t-1170-1).
- On a host where a grant holder's session runs as `yardd`'s own user, the socket reads that session as `admin`, which never gets `workflows`, so `yard gh-token --workflows` cannot serve it. There the grant holder pushes by hand:
  - It gets the held commit into its own clone: by fetching, or, when the commit is only on the lane's host, with `yard park bundle` (parks.md section 3b). It reads the workflow change there before pushing. The grant holder never fetches from the lane's worktree instead, since git there runs under the lane's config and hooks. A held push's `seen` names `yard park bundle`, as a held close's does, so the park can be carried out wherever the lane ran, a remote host included (t-822).
  - It pushes exactly the park's commit, by its sha, to the ref the park names: for a held push the ticket's branch, `git push <remote> <sha>:refs/heads/<branch>`; for a held close `refs/yard/closed/<ticket>`, as parks.md section 3b gives. It pushes from its own clone, never from the lane's worktree, whose hooks and config the lane controls. It uses its own GitHub credential, never forces, and never pushes to the base branch.
  - It then runs `yard unpark --why <text>`, saying it pushed by hand. `github_calls` has no row for a push made outside `gh-token`, so the unpark is the record: `yardd` puts the sha it read on the remote (below; for a held close, the head of `refs/yard/closed/<ticket>`, when it is the commit the close held) on the `unparked` event as `pushed`, with the text as `why`, and Activity's unpark entry shows both (console-api.md, Activity). No board post records it, since a park opens no thread (t-697). The unpark rule below does not care who pushed.
  - The rule below applies to a push to the branch: when an owner question is needed, no push before the owner's approving answer. A held close asks the owner nothing (parks.md section 3b).
  - This lasts until roles run as users of their own (the lane-user work). After that, `gh-token --workflows` is the only route.
  - Getting the bundle on such a host: the grant holder's session reaches the socket as `admin`, so `admin` may run `yard park bundle` on any `workflow_edit` park, whatever its taker. `park.bundled` records `admin` as the actor and the park's taker beside it. There is no `--as` flag: a name typed by a session that shares the uid proves nothing. Bundling is read access only; the push is unchanged. This ends per role, with the hand route: once a role has a live token bound to a uid other than `yardd`'s (`yard token issue --bind-uid`), its socket sessions resolve to its role identity, and `yardd` refuses `admin` that role's parks again; `admin` still gets a park the owner takes (the owner over SSH). A role with no such token still shares the uid. There is no config switch for this.
  - A role token does not outrank the uid rule on the socket: while every session on the host is the same user, any of them can present any role's token, so the token proves nothing. `admin` gets no `workflows` on such a host, since that would give it to every session there.
- Two cases have their own rules in parks.md section 3b: a ruling that sends the workflow change back to the lane when nothing was pushed, and closing a ticket whose saved work changes a workflow.
- On unpark, `yardd` reads the remote branch's head with its own token. If it equals the head recorded on the park, `yardd` records `Pushed` and goes on. It takes no sha from the caller and adds no flag. If they differ the park stays, and the refusal names both shas; a remote head that is neither the held head nor the one `push.held` recorded at the park (`remote`) is refused naming all three. A `yard unpark --ruling` with the remote branch where it was at the park sends the change back to a fix job instead (parks.md section 3b).
- The commit to push may be on the lane's host only. `yard park bundle <ticket> --out <file>`, for the park's taker, writes it as a bundle with one ref, written in the worktree as the push step writes one for the worker, and prints the commit and the ref to push it to. The taker fetches the bundle into its own clone and pushes from there.
- A held push always parks `workflow_edit` for the grant holder, who reads and pushes every workflow change. The owner is asked before pushing when a job gains an effective write scope, `write-all`, or `id-token`; a job uses the repository default because neither it nor the workflow sets permissions; a job or step newly uses a secret other than `GITHUB_TOKEN`, `secrets: inherit`, or an environment; or the workflow newly uses `pull_request_target` or `workflow_run`. A file Yard cannot parse or assess also asks. A new job inherits the workflow's permissions; a new job inheriting write asks, one inheriting only reads does not. Read scopes added, removed or narrowed scopes, and a new read-only file do not ask. The comparison is against the remote branch's file, or the base file when the remote has none. A deleted file asks nothing.
- When a question is needed, the grant holder does not push before the owner's approving answer, and unpark waits for it; a role decision never substitutes. When none is needed, the park says reads only and unpark waits for no owner answer. A new held head withdraws earlier unanswered questions; an approval applies only to its own question.
- Conductor and lane tokens never carry `workflows` because the conductor acts on a lane's diff without judgement, so a lane could then rewrite the required check.
- The agents App's installation must hold `workflows` write for this; granting it is the owner's step.

### One App in place of two (built in part)

**One App can hold the guarantee, with one loss, once review trust is on.** The guarantee: nobody but yard can make a review count as passed. With two Apps, GitHub's rule tells the agents App from the reviewer App. With one App the rule cannot, so the split moves to the tokens: `yardd` alone holds the App's key, and no token it hands out can write a commit status or a check result. GitHub enforces what a token may do. What is lost is a second barrier ("What is lost", below). An install with two Apps keeps working and need not move.

Built: the tokens ("How the tokens are kept apart", below, except `yard doctor`'s check of the grant), for two Apps too; and setup turning review trust on (ticket 4). Not built: the config, the setup of one App and the move that make one App a supported choice. Until ticket 3 below lands, make two Apps. Today's config accepts the same App in both tables, but nothing yet refuses it while review trust is off.

#### Review trust comes first

**The guarantee holds only while review trust is on, with one App or two.** Before `yard review trust-on`, `yardd` posts `yard/review` from every review record, and a lane can tamper with those (section 7). It then posts the false pass itself, so neither GitHub's rule nor a cut-down token stops it. Two Apps do not close this gap.

So one App needs review trust, and what trust needs: `enforce = "on"`, jobs run by a worker and not by `yardd`, and the review worker and its runner under their own accounts (section 6, steps 5 to 7).

- `yardd` refuses to start, or to load a config, with one App and any repo configured while review trust is off. The error names `yard review trust-on`. With no repo it starts, so trust can be turned on first. `yard doctor` reports the same.
- Setup turns trust on before the first repo (ticket 4). Setup makes one App only once that is built.
- An install with two Apps and trust off keeps running as today. It does not have the guarantee until it turns trust on, and it cannot move to one App before that.

#### What GitHub's rule can still tell apart

A required check in a branch rule may name the App it must come from. That is an App and not a token: the API field is one `integration_id` (GitHub docs, "REST API endpoints for rules"), and "if the status is set by any other person or integration, merging won't be allowed" ("Available rules for rulesets").

| Who sets `yard/review` | Two Apps | One App |
|---|---|---|
| A person, or another App | Does not count | Does not count |
| A workflow's `GITHUB_TOKEN`, which belongs to an App of GitHub's own ("GITHUB_TOKEN") | Does not count | Does not count |
| An agent's token | Refused, and would not count | Refused, but **would count** if GitHub took it |
| `yardd`'s token for posting | Counts | Counts |

So the rule stays, and its source is still set. It no longer guards against yard's own tokens.

#### How the tokens are kept apart

An installation token can be made with fewer permissions than the App holds, and for one repo. Made with no `permissions`, it gets everything the App has. GitHub's answer lists the permissions the token got ("Generating an installation access token for a GitHub App").

| Rule | Why |
|---|---|
| Every token is asked for with its permissions written out | Asked for with none, a token carries the installation's whole grant, and with one App that includes writing statuses |
| `yardd` keeps two tokens per repo. The working one has the conductor's set, plus `workflows` write when the installation holds it, which merging a PR that changes a workflow needs. The posting one has `statuses` write and nothing else, and is used only to post `yard/review` and `yard/ci` | A leaked working token cannot post a result |
| For its working token `yardd` reads the installation's grant first and asks for no more than that. It reads the grant again each time it makes one, so a changed grant counts from the next token, within 50 minutes. If the grant has nothing yard needs, no token is asked for | GitHub does not give a permission the App lacks, so an install that granted less would otherwise stop working |
| `yardd` compares the permissions in GitHub's answer with those it asked for. If the answer has no list, or anything more than was asked (`metadata` read aside), the token is dropped, the request fails, and the outcome is recorded: `wrong_permissions` on the token request's row in `github_calls` | A mistake is caught before the token is used |
| The code behind `yard gh-token` refuses to ask for `statuses`, `checks` or `administration` write, whoever the caller is | One place to read, and one test |
| The posting token has no command and is never handed out, printed or logged. It is masked in outbound text like the others | As the reviewer key today |
| The App is never given `checks` write or `administration`. `yard doctor` fails when the installation has either (not built: ticket 3) | No token can then have them |

These rules apply to an install with two Apps as well.

#### Every way round it

"Role" means a role, the chief included, or a lane-host worker: those whose tokens can write. A lane's or review worker's token only reads contents, so GitHub refuses it every write below. Which permission each call needs is from "Permissions required for GitHub Apps".

| An agent tries to | Two Apps, today | One App |
|---|---|---|
| Post `yard/review` or `yard/ci` as a commit status | Needs `statuses` write. No agent's token has it, nor does the agents App, and the rule names the other App | Its token lacks `statuses` write. That is the only barrier, and GitHub refused a cut-down token's post on 2026-12-30 (test 1 below) |
| Create or change a check run named `yard/review` | Needs `checks` write, which neither App has | The same. If a check and a status share a name, both must pass ("Troubleshooting required status checks"), so a false check could not replace the status |
| Change a workflow so that its `GITHUB_TOKEN` posts the status | Pushing the file needs `workflows` write, which only a grant holder gets, and the owner is asked when a job gains write scope. The status comes from GitHub's own App, so the rule rejects it | The same |
| Run or rerun a workflow (`actions` write) | It runs with `GITHUB_TOKEN`: as above | The same |
| Make CI report a false pass that `yardd` then repeats as `yard/ci` | Reading and review of workflow changes, above. `yard/review` is separate and still needed | The same |
| Change the branch rule, its named App or its bypass list, or the default rights of `GITHUB_TOKEN` | Needs `administration` write, which neither App has | The same |
| Use a bypass | Neither App is on the rule's bypass list (`deploy/INSTALL.md` section 5) | The same. The one App must never be on it, since every role's token would then pass |
| Merge through GitHub, or push to the base branch, with no passed review | A role's `contents` write is enough for the call; the branch rule refuses it. In a repo with no such rule nothing on GitHub does (repo-add.md section 6) | The same |
| Leave the merge to GitHub's auto-merge | Off on every repo `yardd` gates | The same |
| Reuse a pass on other code | A status belongs to one commit. `yardd` posts on the exact head reviewed and merges with that head's sha | The same |
| Ask `yardd` for a wider token | `gh-token` gives fixed sets. The only wider one is `workflows`, for a grant holder, and it refuses the three writes above for everyone | The same |
| Ask GitHub for a wider token | Making one needs a JWT signed with the App's key ("REST API endpoints for GitHub Apps"). A token cannot make another | The same |
| Take the App's key | Only root and the running `yardd` can read it (above). The agents key alone cannot post a result | The same protection, but the one key can post a result |
| Take a token from `yardd`'s memory or from text it sends | Tokens are masked in outbound text. The working token cannot post | The same, because of the two tokens above |
| Get a user token, by having a person authorize the App | It has what both the App and the person may do ("Generating a user access token for a GitHub App"). The reviewer App could give one that writes statuses | Treated as if its status would count. Making one needs the App's client secret or its device flow, so yard keeps no client secret and the device flow stays off |
| Write a false review record, so that `yardd` posts the pass itself | The receipt rules below, **once review trust is on**. Before that nothing stops it | The receipt rules. `yardd` does not run one App with a repo while trust is off |

#### What is lost

- **A second barrier.** Today, if yard handed an agent too wide a token, GitHub would still refuse the status: the agents App does not have that permission. With one App, such a bug would let an agent pass its own work. The checks above exist for this, but they are yard's own code.
- **A separate key.** Today the agents key alone cannot post a result. Both keys sit in one folder, so someone who reads that folder has both already. The difference is a key that leaks alone, from a download folder for example.
- **A separate rate limit.** Posting shares the working calls' allowance. It is one small call per result.

An owner who wants the second barrier keeps two Apps. Setup makes one.

#### Who may be given what

The App itself holds: `contents`, `pull_requests`, `issues`, `actions` and `statuses` write; `checks` and `metadata` read; and `workflows` write only when a role holds that grant.

| Holder | Repos | `contents` | `pull_requests`, `issues`, `actions` | `checks` | `statuses` | `workflows` |
|---|---|---|---|---|---|---|
| Lane | Its ticket's | read | none | none | none | none |
| Review worker | A review job's, once it has a receipt | read | none | none | none | none |
| Lane-host worker (the conductor's set) | Configured repos | write | write | read | read | none |
| Role | Configured repos that name it as `role`, import `triage` or `second_review.role` | write | write | read | read | none |
| The chief | Every configured repo | write | write | read | read | none |
| Role or chief with the `workflows` grant, asking with `--workflows` | As its row above | write | write | read | read | write |
| Admin | Every configured repo | write | write | read | read | none |
| Any of these, asking with `--read-only` | As its row above | read | none | none | none | none |
| `yardd`, working token | One each | write | write | read | read | write, if the installation has it |
| `yardd`, posting token | One each | none | none | none | **write** | none |

GitHub adds `metadata` read to an App. Nobody gets `checks` write or `administration`. Apart from `yardd`'s two rows, this is what `gh-token` gives today.

#### Config

- One App: `[github.agents]` names it, and `[github.reviewer]` is left out. The key file keeps the name `agents.pem`. The unit needs no change: a missing `reviewer.pem` matters only when the config names it.
- Two Apps: both tables, as today, with the same meaning.
- Both tables with the same `app_id` also mean one App. An older `yardd` needs both tables, so this is the form to use before going back to an older release.
- With one App, `yard status`, `yard doctor` and `github_calls` name it `agents`. The route shows which calls posted a result.
- `[github] earlier_logins`, empty by default, lists logins yard's App had before a move. Yard finds its own earlier issues by their author (`sync.rs`), and a move changes that author.

#### Moving from two Apps to one, and back

**Keep the reviewer App and widen it.** The branch rules already name it and its posted statuses still count, so no rule changes and no review is repeated. Widening the agents App instead would mean changing every repo's rule, and every open head's pass would stop counting.

To move:

1. Run a `yardd` that has tickets 2 and 3, with review trust on (`deploy/INSTALL.md` section 12).
2. On the reviewer App's page, add the permissions listed above. Accept them on each installation: until then it keeps its old ones ("Approving updated permissions for a GitHub App"). Check that it is installed on every repo and that its device flow is off.
3. In the config, put the reviewer App's `app_id` and `key_credential = "reviewer.pem"` under `[github.agents]`, and remove `[github.reviewer]`. Add the old agents App's login to `earlier_logins`, and the kept App's login to each repo's `team_logins`.
4. Restart `yardd`. A reload is not enough: tokens of the old App can stay cached for 50 minutes.
5. Run `yard doctor`. See one ticket open its PR, get `yard/review` and merge.
6. After an hour, when the last token of the old App has expired, uninstall the old App and delete its key.

To go back:

1. Install the agents App again if it was removed, with a new key if the old one was deleted.
2. Restore both tables, and put the kept App's login in `earlier_logins`. Restart `yardd` and run `yard doctor`.
3. After an hour, take every permission but `statuses` write off the reviewer App. A removal takes effect at once ("Modifying a GitHub App registration").

Review trust stays on when going back.

An install that began with one App goes to two by making a new agents App and following steps 2 and 3. The App it has becomes the reviewer, so its rules stay as they are.

#### GitHub's one-click form

**One App can be made this way.** GitHub calls it a manifest: a web form sends the App's settings, permissions included, and the person only names the App and presses a button ("Registering a GitHub App from a manifest"). Each run makes one App, so with two Apps it would be done twice. GitHub's form made the App from a local file on 2026-12-30 (test 5 below).

- `yard-setup` writes a small page with the form. It asks for the permissions above, `public: false`, and no webhook.
- GitHub then sends the browser to the form's `redirect_url` with a code in the address. Within an hour that code can be exchanged, once, for the App's ID and private key. The code is as secret as the key, so it goes to `yard-setup`'s hidden prompt and never to the chat.
- `yard-setup` makes the exchange (`POST /app-manifests/{code}/conversions`), stores the key and shows the ID. The answer also holds a client secret and a webhook secret; it drops both unread.
- The person still installs the App on their repos and sets the branch rule.

If the redirect does not work on a machine with no web server (test 5), setup keeps the steps by hand.

#### What GitHub answered (2026-12-30)

The owner ran the tests on 2026-12-30, in a free organization with one private repo and one public repo, and one App made from the form with the permissions above. Test 3 ran in the public repo, because a free plan has no branch rules on a private repo (the last row). The App's ruleset names the App as the source of `yard/review`.

| # | Claim | What GitHub answered |
|---|---|---|
| 1 | A cut-down token cannot post a result | In both repos, with the conductor's set: a commit status POST 403 and a check run POST 403, both "Resource not accessible by integration"; asking for `statuses` write through `access_tokens` 401, "A JSON web token could not be decoded". No status or check was left on the commit |
| 2 | The answer lists exactly what was asked | The answer equalled the set asked for, `metadata` read aside, for the lane, working, working with `workflows`, and posting sets |
| 3 | Only the App's status meets the rule (public repo) | With the working set, a merge through the API: with no status, 405 "Required status check "yard/review" is expected."; with that status set by a person, 405 "was not set by the expected GitHub app."; with it set by the posting token, 200, merged |
| 4 | A push that changes `.github/workflows/` is refused without `workflows` | The working set's ordinary push was accepted, and its push of a workflow file refused ("refusing to allow a GitHub App to create or update workflow ... without `workflows` permission"). With `workflows` write added it was accepted |
| 5 | The form works with no web server | The form, sent from a local file with `redirect_url` on `127.0.0.1` where nothing listened, made the App; the code read from the address bar was exchanged; the key signed `GET /app`; the permissions were those asked for |
| Free plan, private repo | Whether a free private repo has a block | Saving a ruleset and saving a branch protection rule through the API: both 403 "Upgrade to GitHub Pro or make this repository public to enable this feature." A merge with no status went through. The rules page said only "You haven't created any rulesets", with no word about the plan |

Not tried: whether the two installed Apps' permissions match the lists above.

#### The build

Paths are under `yard/`. Each ticket also changes this section and removes "not built" from what it builds.

| # | Ticket | Files | Needs |
|---|---|---|---|
| 1 | Done 2026-12-30: tests 1 to 5 and the free-plan check ran; the answers are under "What GitHub answered" | `docs/design/identities.md` | |
| 2 | Done 2026-12-30. Tokens kept apart: written-out permissions, the working and posting tokens, the check of GitHub's answer, the refusal in `gh-token`. For two Apps too | `src/ports/github/live/request.rs`, `src/ports/github/live/port.rs`, `src/ports/github/live/artifact.rs`, `src/ports/github/live.rs`, `src/service/authz.rs`, `src/ports/github/live/tests/tokens.rs`, `docs/contracts.md` | Test 2 |
| 3 | One App in the config: `reviewer` optional, the same `app_id` twice, `earlier_logins`, and one App in `status`, `doctor` and the key checks. `doctor` checks the installation's grant. One App with a repo is refused at start and reload while review trust is off | `src/config/hosts.rs`, `src/config/load.rs`, `src/cli/live.rs`, `src/cli/doctor.rs`, `src/cli/check_perms.rs`, `src/service/daemon.rs`, `src/service/reload.rs`, `src/service/server/status/github.rs`, `src/ports/github/redact.rs`, `src/ports/github/live/request.rs`, `src/sync.rs`, their tests, `yard.example.toml`, `docs/contracts.md`, `docs/spec.md` | 2; tests 1 and 3 |
| 4 | **Built.** Setup turns review trust on: `yard-setup base` makes `yard-review` and `yard-review-run`, runs `yard review trust-on` once, then issues the `worker:review` token and starts both units; `yard-setup login` covers `yard-review-run`; `yard-setup status` shows trust | `deploy/setup/yard-setup`, `deploy/setup/review-worker.toml`+, their tests, `deploy/INSTALL.md`, `docs/design/setup.md` | Row 4 of setup.md section 8 |
| 5 | Setup makes one App; the install guide says one, with two as a choice, and has the move and the way back | `deploy/setup/yard-setup`, its tests, `deploy/INSTALL.md`, `docs/design/setup.md` | 3, 4; row 6 of setup.md section 8 |
| 6 | The one-click form in `yard-setup key github-app` | `deploy/setup/yard-setup`, its tests, `docs/design/setup.md` | 5; test 5 |

A `+` marks a new file. Ticket 2 needs a test that fails if any token is asked for without permissions, and one where GitHub's answer lists more than was asked. Ticket 3 needs a test that a config with two Apps behaves as before, and one that one App with a repo is refused while review trust is off. Ticket 4 needs a test that a second run of `base` neither runs `trust-on` nor issues the token again.

### Review trust comes from the worker's receipt

- Only `worker:review` may append `review.done` and `verify.done`: one from a lane, worker or role token is refused. Admin's is written with its real actor and does not count, and nor does one whose job has no receipt.
- `yard review trust-on` (admin) is refused while `enforce` is not `on`, while `yardd` runs jobs as its own children, while the store holds any `worker:review` token or event, or while a configured repo allows auto-merge. It writes the switch; config load then refuses `enforce` other than `on` and in-process jobs.
- Before `trust-on`, reviews and verifies run and post as they do on a lane host. After it, the conductor's review and verify steps wait on the review worker's events instead of running the jobs. A ticket past review at `trust-on` is reviewed and verified again on the same head; no drain is needed.
- A mark `yardd` writes before or around its send cannot prove the send, so the review worker's own answer is what proves a review job was launched. A pass that began before `trust-on` is stopped by a counter that `trust-on` raises, checked under one lock by every act that posts the status or merges, since draining every pass needs a quiet moment the dispatcher never promises. A request sent before `trust-on` that GitHub finishes after it stands, as an act under the old rule.

#### The receipt

| Item | Rule |
|---|---|
| What it is | A row in `review_receipts`: the job's id and key, the ticket, the repo, the head the order names, the connection it came over, and the time |
| When it is written | Only in the handler of a message from the review worker, on a connection whose token resolved to `worker:review`: a `started` that answers a `launch` for that id and key, a `find` answer that gives a handle for them, or a `result` answer for them. Nothing on the sending side writes it |
| The nonce | Each order to the review worker, for a review, a behaviour review or a verify, carries a nonce `yardd` makes for that launch, 16 random bytes, kept on the job row with the head the order names. The worker keeps the order in the job dir and returns the nonce and the head in `started` and in every `find` and `result` answer for the job. The nonce is a question, not a grant: holding it on the job row authorizes nothing |
| What it is checked against | The job row `yardd` holds: the id and key exist, the job's kind is one the review worker runs (review, behaviour review and verify), `yardd` has not yet recorded its end, and the answer's nonce and head equal the row's. A job left on the worker from an earlier order or an earlier head answers with that order's nonce, matches nothing, and writes no receipt. A `started` for a job `yardd` never ordered writes no receipt and is recorded as `review.receipt_refused` |
| The early return | When `find` says the job exists, the start may return at once; the receipt comes from that `find` answer, when its nonce and head match. With no answer, or an answer for another order, there is no receipt |
| A restart of `yardd` | Receipts are rows, so one written before the restart stands. A launch sent with no answer before the exit has none; after the reconnect, `register.jobs` and `find` give the answer and the receipt is written then |
| The mark | No column or flag written at the send has any part in a grant |

#### What a receipt allows

| Act | Rule |
|---|---|
| `gh-token` for `worker:review` | Granted only when the request names a job with a receipt, that job has not ended, the request comes over a `worker:review` connection, and the repo asked for is the receipt's. The token reads contents and nothing else. Anything else is refused and written to `github_calls` as `refused` |
| Counting a review | A `review.done` or `verify.done` counts toward `yard/review` only when its actor is `worker:review`, its job has a receipt, and the head it names is the receipt's head. One without a receipt is kept with its real actor and does not count |
| A review left from before `trust-on` | It has no receipt and gets no token and no count, whatever its state |

#### The fence around `trust-on`

| Item | Rule |
|---|---|
| The counter | `review_trust_epoch` in the store: 0 until `yard review trust-on`, which raises it in the transaction that writes the switch |
| The lock | One lock in `yardd`, the review gate, held shared or alone. Posting `yard/review` and starting a merge each hold it shared from their check to the end of their call to GitHub, so they do not wait on each other. `trust-on` holds it alone while it writes, so it waits only for the posts and merges already under way. A call to GitHub made under the gate ends within the GitHub adapter's time limit, a constant of 30 s (`limits.github_timeout_secs` is not read yet) |
| What the fence covers | What `yardd` decides and sends after `trust-on`. A post or a merge `yardd` sent before `trust-on` is an act under the old rule whenever GitHub finishes it, as it would have been a second earlier: `trust-on` does not reach back. So `trust-on` waits, holding the gate alone, for every call under way to return or time out, and nothing sent before it is chased afterwards |
| Who acts on the status | `yardd` alone merges on `yard/review`. A late `success` from before `trust-on` can sit on GitHub as a passing check, and `yardd` will not merge on it, so nothing else may: GitHub's auto-merge is off on every repo `yardd` gates, and no other tool is told to trust the status. `yard review trust-on` reads each configured repo and is refused, naming it, while one allows auto-merge; `yard doctor` reports the same afterwards, asking `yardd` (which holds the App key) and not reading GitHub itself. A head whose status has no recorded counter (a post is recorded before it goes out, so a missing record at the merge, or a head the record held before `trust-on` that has no review by the review worker since) is not merged on that status: review and verify are asked for again on it. A person who merges by hand on a stale check is outside this rule, as any merge by hand is |
| A pass | Reads the counter with its events. Before it posts `yard/review` or merges, under the gate, it reads the counter again; if it moved, the pass does neither, records `review.pass_fenced`, and ends. The next pass reads afresh |
| A status already posted | Each `yard/review` that `yardd` posts is recorded with the counter's value. A merge is refused while the status on its head carries a lower value than the counter, or no recorded value at all, as one posted before this change or posted just before `yardd` stopped without recording it: the conductor asks for review and verify again on that head, as for a ticket past review when `trust-on` runs |
| After `trust-on` | The status is posted only from counted records, as section 5 says |

Where this shows elsewhere:

| Where | Change |
|---|---|
| Store | Table `review_receipts`; `review_trust_epoch`; the counter's value on each recorded `yard/review` post |
| Events | `review.receipt` (job, repo, head), `review.receipt_refused` (id, key, why), `review.pass_fenced` (ticket, what it was about to do) |
| worker.md section 2 | A review or verify `order` gains `nonce`. From a `review` registration, `started`, a `find` answer with a handle and a `result` answer carry `nonce` and `head`, and each is the receipt; `result` needs no handle |

UNVERIFIED: that the two Apps' installed permissions match the lists above.

## 6. Migration

Each step ships alone and leaves lanes running, except where step 5 says otherwise. Mac lanes start only at step 8; before it, the Mac runs no yard lane.

1. Tokens exist, nothing is refused. `tokens` and `audit` tables, claim `gen`, `yard token` commands, the `token` field, the CLI's token lookup, actor resolution. `[identity] enforce = "off"`. `yardd` logs each request's actor.
2. Roles carry tokens. Admin issues three role tokens; each role's config gets `[client] token_file`. `enforce = "warn"`: a `--by` that differs from the actor, and every request the table would refuse, is logged. Run a day and read the log.
3. Lanes carry tokens. Lane tokens at launch, through `YARD_TOKEN`. Still `warn`.
4. Keys move behind yardd on yardd's host. `key_credential`; `gh-token` and `yard credential` over the socket. The Mac keeps its keys; nothing of yard's uses them.
5. Lanes leave yardd's uid on yardd's host. `yard-worker` and `yard-lane`, the worker and runner units, the socket group; every check and job, review and verify included, runs in the runner. Until this step a check's build script can read the store and keys and is admin, so it may have issued itself tokens. The step ends, with no lane live, with `yard token revoke --all` and fresh role and worker tokens; it is the one step that stops lanes.
6. Enforce. `enforce = "on"`: a request with no token from a non-admin uid is refused, the table in section 1 is enforced, `--by` must match. `yardd` refuses this setting while it still runs jobs or checks as its own children, so it cannot precede step 5, and while any role session would still run as `yardd`'s user (section 3, A Unix user per role). Rollback is one config line, refused while review trust is on (step 7).
7. Reviews out of lanes' reach. `yard-review` and `yard-review-run`, the review worker and runner units. Admin runs `yard review trust-on`, then issues the `worker:review` token; from then `yardd` posts `yard/review` only from that worker's records. `trust-on` is refused while `enforce` is not `on`, while `yardd` runs jobs as its own children, or while the store holds any `worker:review` token or event: none can be genuine before this step, so one means the store was forged while jobs were admin. Before this step no review record counts.
8. Network API. `POST /v1/command` behind `tailscale serve`; the Mac worker and Mac lanes use it, and get GitHub tokens from `gh-token` over it. Once they do, delete both keys from the Mac.
9. Passkey. With the console (spec 7, stage 3). Sign-in is by passkey from the start. `[console] signed_writes` stays off through steps 1 to 5; once step 6 is done the owner chooses whether to turn it on.

Answers recorded in session before lives (section 4a, A record has a life) read as `once`, and their time counts from the write. They are shown with "(recorded before lives)". At the first start after the upgrade, `yardd` sends each recording role one alert listing its old records that still hold. A role whose old record states a rule records it again with `--life standing`.

## 7. Threats considered

- A lane reads or edits another lane's worktree, or takes its lane token: possible with one `yard-lane` user, and accepted (section 3); it can then act as that lane with the lane permission set, recorded under the victim's name; pushes show in the victim's diff and review.
- A lane posts as a role: its lane token resolves to `lane:t-123`; a stolen role token is refused from the lane uid and over the network.
- A lane approves itself: no lane can reach the reviewer key (with one App, no lane's token can write a status: section 5, "One App in place of two"), and `yardd` posts `yard/review` only from records whose actor is `worker:review`. That token sits with `yard-review`; the jobs run as `yard-review-run` on a commit fetched from GitHub. Review records count only from migration step 7, after no job is admin (step 5) and every rule is enforced (step 6). Before step 7 the status is posted from every review record, which a lane can tamper with.
- A verify job's repository code reads the review worker token: it cannot; the job runs as `yard-review-run`, which holds no yard token. It can shape its own job's verdict, which `yardd` binds to that one ticket and head; that is the prompt-injection case below.
- A role session reads another role's token and ratifies its own decision: possible for a role with no account set, whose sessions share yardd's owner uid and admin access. Setting its account closes it (section 3, A Unix user per role).
- A lane lifts a brake: lane `unpark` excludes `round_limit`, `spend.stopped`, `questions` and `surveyor`.
- A lane reads the worker token of yardd's host: it cannot; the token sits with `yard-worker`, and the lane reaches only the runner, which holds none.
- A stolen worker token: the thief can run tickets claimed for that host, push lane branches, open PRs and comment, all through the rulesets; it cannot post `yard/review`, record an owner answer, issue tokens or edit workflows. `yard token list` shows its use; `yard token revoke --identity worker:<host>` ends it; it expires in 30 days at most.
- A Mac lane reads the Mac worker token or uses the owner's account: it cannot; Mac lanes run as `yard-lane`, which cannot read `yard-worker`'s home or enter the owner's, and the owner's Keychain is not open to a daemon user (section 3, t-1254). A host whose lanes run as the owner's account is narrowed by section 3's `only_marked` rules.
- A stolen lane token: dies with the claim; a later claim on the same ticket has a new `gen`, so the old token never comes back; meanwhile it posts and pushes in that lane's name only.
- A check's build script reads the store or keys, or acts as admin: true on yardd's host before migration step 5; removed by that step, which revokes every token issued before it; enforcement and review trust are refused until then.
- A lane's git asks the credential helper for another host or repo: the helper answers only `https://github.com/<owner>/<name>` for a configured repo, and `gh-token` limits a lane to its ticket's repo.
- A role is talked into admin actions: possible today because role sessions share yardd's uid and have admin access (section 3).
- A role ratifies its own decision: ratify refuses when the actor wrote the decision.
- A role writes an owner answer: owner answers need the owner's session, which only a passkey sign-in makes, and with `signed_writes` on a keep-list approval needs a fresh assertion; no token can make either.
- Replay of an owner button press, including two submissions racing: the challenge expires in 2 minutes, is bound to the action's hash, and is consumed by a conditional delete in the action's own transaction, so only one submission runs. This holds with `signed_writes` off too: the challenge is issued and consumed the same way, and only the assertion is left out. Enrolment codes and token rotation use the same conditional update.
- A link sent to the owner by someone else, asking them to approve an app (section 4, not built): approving gives the sender nothing. The code goes only to a loopback port on the computer whose browser approved, and collecting needs the verifier as well. `/approve` refuses to open from a link on a web page, and shows a check code the owner's own app does not. What stays: a program already running on the owner's own computer, under any user, can start a request, listen for the answer and get the link opened. If the owner approves it, it has a session for up to `session_days`, which only revoking the approving passkey ends.
- A photographed QR code (section 4, not built): the code works once, for 10 minutes, and only from the tailnet, and once the owner's phone has used it the photograph is worth nothing. What stays: someone on the tailnet who scans it first adds their own device. The owner's own scan is then refused and the alert names the new device; removing it ends its sessions.
- A second app on the owner's computer (section 4, not built): one that catches the answer on loopback has a code without the verifier, and trying it uses the code up. What stays: a program running as the owner's own user can read the app's memory or its kept token, or show a false sign-in of its own; nothing here stops it.
- A replayed answer (section 4, not built): the approval's code works once, for at most 60 seconds, for one verifier, and is deleted in the transaction that makes the session, so of two submissions one runs. The passkey's assertion is over a challenge that is used once and names this approval.
- A stolen session used to add a device (section 4, not built): refused. A code is issued only with a fresh passkey assertion over that request, whatever `signed_writes` says.
- Cross-site request to the console: `SameSite=Strict` cookie, the `Origin` and `Host` checks, JSON-only writes, and, with `signed_writes` on, a fresh assertion on every signed write.
- A script injected into the console page, or a phone taken while signed in: it can make session writes (a reply, a note, an ordinary answer) under the owner's name for up to `session_days`; with `signed_writes` on it cannot make a signed write, so no keep-list approval and no button; with it off it can make any owner write, which is accepted while the store itself is not walled off from the roles (section 4). `yard owner revoke` ends the sessions.
- Token in a log or the nightly dump: the store holds hashes only; `yardd` never logs a request's `token` field; leak-scan matches `yard_`.
- A lane deletes or force-pushes another's branch: a ruleset blocks force-push on every branch and deletion outside `yard/*`; a deleted `yard/*` branch is restored from its PR.
- Prompt injection inside a reviewed diff, or repository code a verify job runs that fakes its results: not solved here; cross-family review is the mitigation.
- A dead `yardd`: workers and lanes cannot get tokens; SSH stays the fallback (spec 4.8).

## Owner's steps

Credentials and settings this design needs, all on the keep list: create `yard`, `yard-worker`, `yard-lane`, `yard-review`, `yard-review-run` and one `yard-role-<name>` per role on yardd's host, each with its own group, and the socket group; move the `fiber-qa` key and its settings to Fiber's account and, once login and a test push work there, remove the key from `yard`'s (section 3); log the lane, review-runner and role users in to each harness they use; move both App keys to the root-owned credentials directory and delete them elsewhere; grant the agents App `workflows` write; set each role's `may` grants in the config; issue the role tokens and the first worker tokens as admin, and an owner token for each place the owner's sessions run `yard job run`, and again after migration step 5; run `yard review trust-on`; `tailscale serve` for the console; enrol the passkey; while `signed_writes` is off, sign in to the console only from a browser or profile that no agent tool drives; the force-push and deletion ruleset.

## Old amendment numbers

| Old amendment | Now in |
|---|---|
| Amendment 2026-12-06: review trust comes from the worker's receipt | Section 5, "Review trust comes from the worker's receipt", and section 5's lines on `gh-token` for `worker:review` and on posting `yard/review`; section 3, the review worker's split |
| Amendment 2026-12-06: the link takes the worker's issued token | Section 2, "A worker's token on its link" and "Issue, scope, expiry, revocation" (`worker_token_days` of at least 14) |
