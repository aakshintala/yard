## 0. The one rule

`yardd` decides who is asking, from a credential, never from an argument.
Every request resolves to one actor before it runs.
The actor is written into every record the request makes.
A socket anyone in its group can open, with `--by`, `--holder` and `--from` as text the caller types, would let any process act as anyone.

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

Admin is the owner reached through SSH.
It is not a new trust: the `yard` uid can read the store file anyway, so it is already owner-equivalent.
It also means every process `yardd` starts is admin, so `enforce = "on"` is refused while `yardd` still runs jobs or checks as its own children, or while any role session would still run as `yardd`'s user (section 3, A Unix user per role; section 6).
Admin can do everything the CLI does except record an owner answer; an owner answer needs the passkey, so the record says which channel made it.

Each lane has a token of its own, so that no lane can post as another lane on its host and a close revokes one lane only.
Peer uid alone cannot name an identity, since roles and lanes may share a uid.

The chief of staff (roles.md section 1, Areas) is a role in this table: it holds a role token, identity `role:<name>`, bound to its own Unix user on the host it runs on.
Like any role token it is refused over the network, so its yard commands reach `yardd`'s socket from that user on `yardd`'s host.
It also has SSH to the hosts as itself, which is how it looks at a yard that does not answer.
It has no admin rights on any of them: for a repair that needs them it writes the command and the person runs it (setup.md section 6).
Yard does not grant that access and does not check it: it is set up on each host by the owner, outside yard, and nothing in the store records it.

The owner token is the owner's sessions' way to run ad hoc jobs through yard, so their spend shows in yard's figures (D-1211-1, t-1211).
It is not a role token: it holds no role authority and no role's caps.
It may run `yard job run`, `yard job wait`, `yard job kill` and `yard job output` on its own jobs, `yard job log`, `yard token rotate` on itself, and the reads listed under "Reads by identity" below, which are a subset of a role token's reads (`owner_token_may`, `yard/src/service/authz.rs`; it writes nothing, not even a role's status line); every other command is refused under every `enforce` value.
Within those reads it sees what the owner sees (every journal and session log), since it is the owner's.
Records, cost figures and the console name it `owner`, the name the console's passkey sign-in records.
It is not the passkey: an owner answer, a pause or anything else the table gives the console's Owner column still needs the passkey.

Who may run `yard job run` (harness.md, Helper jobs): a role's activation (inside it, with the activation's token); the chief of staff, the one role whose table says `chief = true` (which needs `activations = false`), from its role token outside any activation; and the owner token.
Outside an activation only the chief may add `--slot` (t-2938): the owner token is refused it.
A lane, a worker, the review worker, a reviewer job, a role that activates and runs no activation, any other role with `activations = false`, and admin are refused.
Only the chief and the owner token may add `--edit` (harness.md, Edit mode).
An edit job works in a fresh worktree of a repo and may edit and build there, but holds no credential: it keeps the helper rules (`YARD_DELEGATED=1`, no `YARD_TOKEN`), its worktree has no credential helper, and `yard credential` refuses it.
`yardd` pushes its work afterwards, from the service host's protected clone (the worker's bare repo on a worker-backed host) with its git identity, to a new branch `job/<id>` only: never main and never forced.
It opens no pull request; the caller decides what becomes of the branch.
Lane and helper permissions are otherwise unchanged (t-1211, P-9442).

The skills pack (skills.md): a role, the owner and admin may run `yard skill`; a lane or review job's token reads only the skills its job's node names, at the job's pinned version; a worker is refused.
`yardd` alone reads the pack's repo, with an agents App token made for that repo with `contents: read` and nothing else.
The token stays in `yardd`'s memory and the environment of the one `git fetch`, and `yard gh-token` gives nobody one for that repo unless it is also in `[repos]`.

### Keep-list names

The keep list has these names and no others.
`--keep-list` refuses any other name.
Whether an owner answer approves an item is decided in one place, `approves(subject, item)`.

- `credentials`: credentials, tokens, Keychain, sudo on the Mac, logins and hardware; also the exact outside GitHub draft's posting approval below.
- `spend`: spend beyond the subscriptions already paid for.
- `deletion`: deleting data that cannot be recovered.
- `permissions`: widening a permission: allow rules, guard or classifier changes, workflow `permissions:`.
- `merge_override`: merging past red CI, an admin or break-glass merge, bypassing a fence or guard switch.
- `user_visible`: a change to what a user sees that no doc, ADR or ruling settles.
- `persistent`: installing anything that keeps running after the session ends.
- `owner_rules`: the owner's own rules: the delegation section, questions and settings.

### Outside GitHub drafts (t-3036, t-3037)

`yard outside ask --from <role> --repo <owner/name> --login <login> (--title <s> | --issue <n>) --text-file <f> [--why <s>]` is role-only under every identity-enforcement setting.
The login is the intended personal account, supplied explicitly and checked against GitHub's authenticated login before any write.
Configured repositories (case-insensitively), lanes, workers, the review worker, owner tokens and admin are refused.

The command writes an immutable `keep_list` question to the owner.
It shows the repository, login, title or issue link, and entire exact text, with choices **Post it** and **Don't post**.
`--why` is private context, never included in the posting link or comment.
Text must say `AI-written` (or `AI written`) and name the asking role.
Public text and title are refused, rather than rewritten, for the ticket publisher's known secrets, token shapes, home/worktree paths and host names (descriptions.md section 4), and email addresses.
The error names the kind, not the value.
Unknown or encoded secrets are not detected.
A changed draft needs a new ask; neither the author nor another write path can edit the stored draft.

Only the owner's explicit **Post it** option, without extra answer text, approves this exact question's `credentials` item through `approves(subject, item)`.
A plain reply, “yes, but”, **Don't post**, a closed question, `--owner-said`, or `yard decision record` gives no approval.
Posts in the draft's thread, including the owner's other answers and a note when closing, reach the asking role under the usual question-thread routing.
In particular, typed yes/no replies do not select an outside question's option.

Approval writes a pending event in the answer transaction when `[github.outside]` is configured.
A service-only sender commits a send-intent event before reaching GitHub, then makes at most one create-issue or create-issue-comment request, using the stored title and text unchanged.
It checks the authenticated login first; a mismatch posts nothing.
The resulting URL is posted in the thread and starts the asking role.
GitHub's canonical owner/repository casing is accepted case-insensitively; the issue path and, for comments, issue number and comment fragment must still match.
No command, role, lane or worker can obtain the personal token; `gh-token` continues to return only App installation tokens.

A missing or rejected key uses the manual handoff: a filled-in GitHub new-issue link, or the issue link and exact comment text to paste, saying **Nothing has been posted** and asking the owner to check the login.
An unconfigured outside key gives this handoff immediately in the answer transaction.
Clear GitHub refusals report the status and a bounded, redacted reason.
A timeout, incomplete success response, server error or redirect after the write attempt says **May have been posted, look before asking again**.
Startup reports that same warning for any intent without a result, even if the crash preceded the request.
A store error does not end the sender: it logs a value-free notice and checks again on the next pass.
Before processing new approvals, each pass settles unfinished intents with the uncertainty warning, so a failed result write cannot cause another send.
No attempt is automatically retried, including rejected and uncertain attempts; a new attempt needs a new ask.
Result and role wake-up commit together.
Questions created by the earlier manual-only slice remain manual-only.
The pending, intent and completion records are service-only thread events, requiring no migration.

The manual handoff uses a title-only new-issue link and the exact draft text to paste if the filled-in link exceeds 6,000 bytes.
When the outside key is unconfigured, the owner's approval and immediate manual handoff start or message the asking role once; the generated handoff adds no second activation.
With `[github.outside]` configured, **Post it** only queues the draft: the result, including a manual fallback, starts or messages the asking role, not the approval itself.
Other replies follow the ordinary question-thread routing described above.
A second answer is refused, and a restart cannot duplicate the handoff.

### Questions about a rented machine (t-3190)

`yard host rent` and `yard host delete` file an immutable `keep_list` question to the owner, as the chief of staff's role.
Yard's service writes both; a post of the same shape by a role or a job is refused, and so is a card or an edit on one.
The question keeps the host it names through post redaction, and is refused if redaction changes its identity or terms.
The command refuses a question for another host, and deletion also checks that the machine row belongs to that host.
A yes to an older masked question is refused when its host cannot be matched to the machine, and a new question is needed.
A migration marks a live `[host]` row gone only when it has no service id and no make intent, leaving any possible real machine alone.
Only the owner's own **Yes, rent it** approves `spend`, and only the owner's own **Yes, delete it** approves `deletion`, each for that exact question and without extra answer text.
The yes and what it records on the machine's row are saved in one transaction, so an answer that can't be recorded is refused.
A no, a yes with other words, `--owner-said` and `yard decision record` approve nothing (machines.md section 4).
The `spend` yes also lets `yardd` issue and renew that one host's worker token itself (tokens.md, "Issue, scope, expiry, revocation").
It gives no role or person `token issue`.

### Commands by identity

`own` means the ticket the lane token was issued for.
`held` means a ticket whose live claim is held by `run@<host>` for the worker's own host.
Blank means refused.
Every command below is refused over the network for role and admin identities, because their tokens are socket-only.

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
| `host rent`, `host sleep`, `host delete`, `host list` (machines.md section 5; refused over the network) | | yes | the role with `chief = true` only | | | |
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
| `gh-token` (agents App installation token) | | yes | configured repos naming the role as `role`, import `triage` or `second_review.role`; the chief gets every configured repo. Conductor permission set; `workflows` only with the grant and when requested. With `--read-only`, any configured repo, `contents` read only (section 5) | own repo, `contents` read | any configured repo, conductor permission set | repo of a ticket yardd sent it, `contents` read |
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

Commands this design adds (`token`, `gh-token`, `gh`, `credential`, `owner`, `review trust-on`) enforce their rows under every `enforce` value.
Only commands that existed before this design get the `warn` period.

The unpark list leaves out `round_limit`, `spend.stopped`, `questions` and `surveyor`: those are brakes or role decisions, and a lane lifting them would defeat them.

Roles are team mates who run the factory.
A role may do everything except what is kept for the owner, so the Role column is one permission set, `role`, and every configured role holds all of it, a repo's role and the chief of staff alike:
- Every configured role gets a token with identity `role:<name>`, and a role named only in the config (such as `coordinator`) holds what any other role holds.
- A host's ceiling is not a role's: a role raises or lowers a host's lane and build caps, and the effective cap is never above the `capacity` in the worker's own file (worker.md section 6).
  On a host short of memory or disk that file is the bound that keeps a raised cap from taking the host down, so a ceiling the owner has stated for a host is written there when the host is set up.
  A host with no worker (worker.md: `yardd`'s own host, in process) has no such file: its ceiling is `[hosts.<name>] lanes` and `builds` in the config, which no role edits, and a role's cap takes effect only at or below them.
- No role command destroys work that cannot be got back.
  Closing a ticket that has not merged keeps the worktree's state, uncommitted work included, for 30 days (Closing a ticket saves its work, below).
- Undoing another role's act says so.
  `yard resume` of a pause another role set, and stopping a job (`yard job stop`, which the table's `job cancel` row and parks.md name `job cancel`), take a required `--why`; the role that paused, or the role that takes the `stopped` park (the ticket's repo's role unless a `parks` list holds `stopped`, parks.md), gets a `report` with it.
  The act is not refused: the reason and the report are what keep two roles from working against each other unseen.
  A pause stays its setter's: a second `yard pause` from another name is refused and changes neither the pauser nor the reason, so a bare `resume` cannot lift what the owner or another role set by pausing over it first.
- No command is split between roles.
  Which role is asked first is a separate thing: a park names its taker (parks.md section 2), a new thread goes to the triage role.
  Those say who is expected to act, and any role may act.
- What a role does not hold is what is kept for the owner: issuing and revoking tokens, enrolling a passkey, `review trust-on`, the App keys, a token that can push workflow files (below), a role's `max_tokens_per_day`, the config file, the authority file and any edit of a role's charter that gives more power in its `## May decide` section (every other edit, a reword of that section included, changes by a ratified team decision, roles.md section 1), and making a guard allow more (a guard is whatever refuses an agent's command: a harness's permission rules, its classifier, a hook or fence script).
  Making a guard refuse more is a role's.
- A guard that refuses wrongly does not stop the work.
  When a job is refused a command that is not kept for the owner, a role may rule the refusal false, and once a second role has ratified that decision the job runs the same command once more, or a role does it for the job from outside the lane's worktree, and the record says so (A false refusal is overridden by a ratified decision, below).
  When the role is refused as well, it goes to the owner.
  The guard itself is not edited, and a command kept for the owner is never overridden.
  A setting the owner made by hand (a priority set in the console, a thread the owner started) is changed only by the owner; a role that wants it changed asks.
- A lane sets no ticket's priority, under every `enforce` value: yardd refuses a lane token's `ticket priority` and `ticket new --priority` whatever `--by` it types, and the store refuses a `--by` naming a lane.
  A level `owner` set is changed only by `owner`; a role's change is refused, naming `owner` (order.md, section 2).
  Nor does a lane set or clear the `fixes_main` mark: `ticket fixes-main` and `ticket new --fixes-main` from a lane token are refused the same way (order.md, section 4).
- `own role` in a cell means the role acts on its own rows only: a role's commitments and lessons are its own memory, and another role asks it by a post.
  It is not a permission kept from anyone.
- Lanes, workers and the review worker are not roles.
  Their columns are unchanged.
- No row releases a claim by hand.
  A ticket's claim is a lease: when its holder dies the lease runs out and the next claim replaces it (contracts.md, Store).
  Per-ticket file claims are cut (spec section 6), so there is none to leak.
- A post sent with `--direct` carries the sender's own identity from its token, as every post does; the flag changes delivery, not the sender, so it needs no row.
- A lane posts nothing to the board.
  It asks through its job's result, which parks (parks.md section 3), so the board's refusal of a sender `lane:t-<n>` is the intended rule and the `post` row's Lane cell is read as `read` and `wait` only.
- `workflows` is the one grant: a `gh-token` that carries the `workflows` permission (section 5).
  It is a wider credential, so who holds it is the owner's to set, in `[roles.<name>] may`.
  No role holds it by default (D-1708-1).
  Any other name in `may` or `may_not` fails the config load.

Every use of a role command is recorded with its actor, which is what bounds it; a command is not split between roles, so a role with the problem in front of it never waits for another role to run one command.

- Records, `--by` and the board carry the bare role name; `role:<name>` is the token's identity only.
  An old token row that carries the bare name `surveyor`, `flywheel` or `switchyard` is read as `role:<name>`, and either spelling revokes it; nothing is reissued.
  Those names are no roles unless the config names them, so such a token is refused as a retired role's.
- A role holds the grants its `may` lists, less those its `may_not` lists, and none by default.
  `workflows` is the only grant.
- `token issue` for `role:<name>` is refused when the config has no `[roles.<name>]`.
  A live token whose role has left the config is refused as `unauthorized`.
  The config file is admin's, so adding a grant is the owner's step.
- A role token is accepted for every row of the table whose role columns say yes, whatever the role's name.
- `park move` and `unpark --ruling`, `--body`, `--ci-job`, `--waive-proof` are accepted from a role that is not the park's taker; the record carries the actor.
  The taker is still who the park is for.
- `yard caps` raises and lowers for any role.
  It prints the effective cap beside the one asked for when they differ.
- A role may run the CLI forms of restart a role, restart workers and stop a lane (console-api.md), `yard activation start` (roles.md), `yard session record` (roles.md), `yard import github` (move.md), `yard ticket edit` on any ticket (descriptions.md), `yard work open --stream` and `yard topic place` (console-api.md).
  Each is open to a role by its own command's authorization, which is by command and not by flag.
- A role acts on its own rows of `commitment` and `lesson`: it is refused `commitment add --role <other>`, `done` and `drop` on another role's commitment, `lesson add --role <other>`, and `rescope` and `retire` on another role's lesson.
  `commitment list` and `lesson list` stay open to all.
  Admin keeps `lesson add`, `rescope` and `retire`.
- A lane token is refused `post`, and a lane's thread `resolve` is refused with it.
  Its `read` is not refused.
- A lane token and a worker token are refused everything the Lane and Worker columns refuse.
  A job's retry under a ratified decision (below) is a job following its brief, not a wider token.

### Reads by identity: helpers, the owner token and session logs

What each identity may read, as the code admits it.
The lists are the code's: `authorize` in `yard/src/service/authz.rs` applies `cli::reads_only` (`yard/src/cli.rs`) and then the table above.

- **A `--slot` helper's token** (`helper:<key>`).
  `authorize` refuses it every command `reads_only` does not name, except `build slot` (`HELPER_ONLY`).
  It reads: `guide`; `ticket show`, `template`, `list` and `ready`; `events`; `waits`; `status`, without `--role` or `--note`; `stats`; `flake`; `card check`; `pipeline`, except `check`; `milestone list`; `work list`; `shelf ls`; `commitment list`; `lesson list`; `role mark`, without `--glyph` or `--colour`; and the entry reads.
  It is refused the board (`read`, `wait`), `search`, `query`, `page` (every command), `find`, `export --topic`, `journal`, `ledger`, `session`, `activation`, `file get` and `file read`, `job show`, `job wait` and `job output`, `topic list`, `owner list`, `token list`, `pipeline check`, and `deploy pick` and `deploy status`.
  The test `a_slot_helper_token_runs_builds_and_reads_and_writes_nothing` (`yard/src/service/authz/tests.rs`) checks that boundary.
- **The owner token** (`owner_token_may`, `yard/src/service/authz.rs`).
  It reads: `ticket show`, `template`, `list` and `ready`; `pipeline`, except `check`; `events`; `status`, without `--note` or `--role`; `card check` alone (`card withdraw` is a write, so it is refused); `waits`; `stats`; `flake`; `read` and `wait`; `archive`; `search`, `query`, `page check`, `fill` and `list`, and `find`; `settings`; `export --topic`; `milestone list`; `work list`; `shelf ls`; `role mark`, without `--glyph` or `--colour`; `commitment list`; `lesson list`; `ledger list`; `journal`, except `add`; `file get` and `file read`; `session list`, `show` and `search`; and `activation brief`, `list`, `show` and `cost`.
  A role token has four reads it does not: entry reads, `topic list`, `deploy pick` and `deploy status`, and `job show`.
  The owner token is refused all four.
  `status --role <role>` is a write of that role's status, so `owner_token_may` refuses it under every `enforce` value, as it refuses `card withdraw`.
- **Session logs and activation views.**
  The console's activation list, `GET /api/roles/{name}/activations` (`activations` in `yard/src/service/console/roles.rs`), is readable by any console reader: the owner's session, or any role's token.
  It gives each activation's id, subject, ticket, end reason, whether it resumed, its start time, token counts and a short hash, and each day's usage.
  It carries no transcript.
  The session runs and transcripts are read by the store's reader rule, `READABLE` in `yard/src/store/session_read.rs`, behind `GET /api/tickets/{id}/sessions`, `GET /api/sessions/{run}/events`, `GET /api/sessions/search` (`session_reader` in `yard/src/service/console/sessions.rs`), and behind `yard session list`, `show` and `search`.
  The owner and admin read every run.
  A role reads every run except another role's direct-message session (`kind = 'dm'`), so a role's log is not limited to its own runs.
  A lane reads the author side of its own ticket's runs, unless the run or its ticket is outside text.

### Stopping a job

`yard job stop` requires `--why`.
It reads the worktree's head and the paths of its uncommitted files before it stops the job, and records them and the reason on `job.stopped`.
It sends the role the ticket parks `stopped` for (the ticket's repo's role unless a `parks` list holds `stopped`, parks.md) a `report` with the reason; none when that role is the stopper.
A worktree that cannot be read stops nothing and the command fails with the error: a worktree that is absent has nothing to record.
`job cancel` is accepted as another name for it, so the designs' wording works.
No other command stops a job without these.
A job still queued for a build slot does not wait for one to end (t-1533): the stop takes it out of the queue, no later ask gives it a slot, and a check that never started ends at once, so the ticket parks `stopped` while the slots are still full.
The stop a `ticket close` makes records `job.stopped` with reason `ticket closed`, the head and the paths, and sends no report.
`yard resume` of a pause set by another name requires `--why` and sends that name a `report`; a resume of one's own pause needs none.

### Closing a ticket saves its work

`ticket close` on a ticket that has not merged first saves any work of its own.
The close stops any job of the ticket that has not ended, snapshots the worktree as it stands, uncommitted and untracked files included (ignored files left out), as the conductor does for `refs/yard/wip/<branch>`, and when there is work to save pushes a commit to `refs/yard/closed/<ticket>` on the remote before the PR is closed and before after-merge removes the worktree, the branch and the wip ref.
A try saves again while the worktree is there, so a retry after a later step failed puts what changed since in the ref.
A PR GitHub shows merged outside yardd has its work on main and saves nothing.
The commit is made as the wip commit is, without moving the branch, the index or any file.

If the snapshot has the same tree as its newest main ancestor, the ticket has no work of its own to save: nothing is pushed and ticket show names no saved work.
Otherwise the saved commit takes current main's version of each workflow the ticket did not change since that ancestor, including additions and deletions, while preserving its own work and leaving the branch and worktree untouched.
A workflow the ticket changed still follows the workflow-edit park rule.

When the branch or either saved-work ref is deleted, yard names the commit it inspected in a lease.
If the ref moved, yard keeps it and reports the ref and its new commit; a retry does not silently adopt the new commit as its deletion target.
A ref already gone is success, including after a lost answer.
The worker uses the same rule.
A successful deletion clears the guard; an interrupted or failed deletion keeps it until yard observes the ref gone, so a later retry cannot silently adopt a moved ref.
A ticket reopened after a completed deletion can therefore close again.

When the commit or the push fails the ticket is not closed and nothing is removed: the worktree, the branch and the wip ref are as they were, the stopped job stays stopped, and the ticket parks `job_failed` for the closer with the push's error (a save that changes a workflow parks `workflow_edit` instead, parks.md section 3b).
When `yardd` requested the close, the park uses normal `job_failed` routing instead: `yardd` is not a role that can take it.
A second `ticket close` tries the close again, and `yard unpark` ends the close request: the stopped job's step runs again, and a later `ticket close` asks for the close anew.
A ticket with no worktree has nothing to save.
`yardd` deletes a `refs/yard/closed/` ref 30 days after the close completes (`after_merge.done`), not after the save.
`yard ticket show` on the closed ticket prints the ref when work was saved.
On startup the cleanup reads all due saves; later ticks read completions newly past the retention cutoff and retry failed deletions after checking they are still due.
A ticket reopened and closed without a new completion event may keep its ref until the next yardd start (D-2434-3).

When the close is done (D-830-1, t-830).
A ticket with nothing on a host or on GitHub to save or close (never placed or claimed, no branch, no PR, no merge, no job unfinished) closes in the command's transaction, which prints `t-N closed`.
Its issue, if yard publishes one, is noted and closed by the next sync (`after_merge.done` carries `note_owed` until `after_merge.noted` is recorded), since the command does not call GitHub.
Any other ticket not running a job keeps the request: `yardd`'s next pass carries it out, on the worktree's host, and needs no free lane, no fit and no free host; it prints `t-N close requested; yardd's next pass closes it`.
A ticket never placed closes on the service host, or on any connected host listing its repo while that one is down.
A ticket with a job running closes when the job ends.
Rejected: saving in the command, since the save runs on a remote host and the command would block on it; and closing at once without the save, since that drops unsaved work.

A ticket whose repo the config no longer names (t-1776, D-1776-1) closes with no git and no GitHub call: nothing is saved to `refs/yard/closed/`, and its worktree, branch, PR and issue are left as they are, which the command's answer says.
Its unfinished jobs are stopped on their execution hosts, including the review worker for an ordered trusted review, recorded stopped once with `why` `ticket closed` and `by` the closer, and ended.
A job whose host has left `[hosts]` is ended `lost`, naming the host.
A stop that fails, or a host that does not answer, leaves the ticket open with its close requested, and the next tick tries again.
The ticket closes once no job of it is unfinished, and its open waits close with it.
A pass of the ticket still running in yardd ends first, so the close does not run beside it.

Closing into another ticket (t-890).
`ticket close <t> --into <ticket> --note <why>` closes `<t>` as covered by another ticket, and `--note` is still required.
The target must be another open ticket of the same repo: the command refuses the ticket itself, a closed target and a target in another repo, and writes nothing then.
The close's `close.requested` records the target as `into`.
When `<t>` is a flake ticket (move.md section 4a), every test it tracks moves to the target in the same transaction: a `flake.filed` on `<t>`'s record names the test, the target as `ticket` and `<t>` as `from`.
The target need not be a flake ticket.
A later sighting of the test files no new ticket while the target is open and is noted on the target (`flake.sighted`), and once the target closes, the test follows that close as for any flake ticket.
Without `--into`, a close is as above.

### A false refusal is overridden by a ratified decision

This is the one change to what a lane's job does: it runs a refused command once more when told to by a ratified decision, or goes on after a role has run it.
A lane's own permissions do not change.

A refusal of a command that is not kept for the owner may be overridden (parks.md section 2, the `denied` row):

- `yard unpark <ticket> --override --decision <D-name>` is accepted only when that decision is recorded on the ticket, has been ratified by a role other than the one that recorded it (never a lane), and its text contains the park's recorded `command`, masked as a role's post would mask it, byte for byte.
  The comparison masks the recorded command, but the retry always carries the original recorded command, never the decision's text.
  It is refused otherwise, naming what is missing.
- A linked ticket decision post qualifies when it was posted major and its addressed role ratified it, including an existing ratification; an objection, retraction or replacement disqualifies it, as does a minor post even if later promoted by a ratification.
- The job's next brief carries the decision, its ratification and the command, and tells the job to run that command once, word for word.
  A second refusal in a row of one job's command parks `denied` again with `refused_twice: true`.
- Under the same ratified decision a role may then do what the command would have done, itself, within these limits.
  The decision says why the refusal is false.
  The command touches only the ticket's branch or its wip ref, and is one of these kinds: a push of the ticket's own branch that is not forced, after the role has read the diff and it changes no workflow file; `gh pr create`, `gh pr ready` or `gh pr comment` on the ticket's own PR, with any body file read by the role first; a `yard` command.
  It is never a merge.
- The role never runs anything with the lane's worktree or clone as its directory or its git directory: a job can plant a hook, a credential helper or an ssh command in that repository's config, and it would run with the role's credentials (section 3's isolation rule).
  So a push is made from the role's own clone: it fetches the commit by its hash from `refs/yard/wip/<branch>` on the remote and pushes that hash to the ticket's branch; the `gh` and `yard` commands are run word for word from outside the worktree.
  A `git fetch` a job was refused is not a role's to run; it goes to the job's retry or the owner.
- It is never a build, a test, a script or anything else that runs code the job wrote (that code would run with the role's keys and home directory), never a kill, and never a read or write outside the worktree; a command of any other kind goes to the owner.
  Paths are absolute, since `~` and a relative path mean a different place for a role than for a lane.
  The role that runs it is the one that made the decision or the one that ratified it.
  The role's own standing instructions must allow it to run a command another session was refused; where they do not, the park is moved to the owner instead.
- `yard unpark <ticket> --override --decision <D-name> --ran` records `override.ran` {`command`, `ran` (what the role ran, when a push from its own clone differs from the job's words), `by`, `decision`} and lets the job go on without running it.
  `--ran-as <text>` supplies the `ran` field, recorded as given.
  `yardd` accepts `--ran` only for the commands parks.md section 2 lists, which is narrower than the kinds above; a role files a card for the rest.
  A role may also take this path at the first refusal, when the job has no way to run the command.
- When the role is refused too, that is final: the park is moved to the owner with the command and both refusals.
- A decision covers one refusal.
  The same command refused again on the same ticket, word for word, may reuse it.
  No decision stands for a kind of command, because that would be a guard that allows more.
- The second false refusal of the same command by the same guard, on any ticket, files a ticket on the guard: the acting role files it, and `yardd` only records the refusal line verbatim.

An override is never: the command reworded, split or wrapped to get past the guard; a command kept for the owner; a command run for the job with no ratified decision naming it; an edit that makes the guard allow more, which is the owner's.
Making a guard refuse more is a role's.
