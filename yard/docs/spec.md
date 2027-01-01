# Yard: spec

Status: draft 2, 2026-12-02; Status and Build order brought up to date 2026-12-19 (t-1100).
Draft 1 was reviewed by the three roles of that time (surveyor, flywheel, switchyard); this draft folds their reviews in.
Built: the store, the conductor, the live git, GitHub and job runner adapters, the CLI, the service, the board, the console with its read and write API, its action buttons and the owner's passkey sign-in, `yard worker` on each host, the native app, and role activations with commitments, lessons and the stand-up.
Roles run as sessions outside yard; activations are on trial (design/roles.md, "Where roles run today").
Items marked OPEN are not decided.
Items marked UNVERIFIED are claims nobody has checked.

This spec states purpose, constraints, vocabulary and build order.
Every other part is now owned by a design doc, which wins where the two disagree; `AGENTS.md` (the repo's, "Owning docs") names the doc for each rule.
Superseded here: 4.4 and 4.5 by design/pipeline.md, design/parks.md and design/review-rounds.md; 4.6 by design/identities.md; 4.7's role model by design/roles.md; 4.8 by design/console-api.md and design/app.md; 4.9 by design/worker.md; section 7's repo and cutover by design/move.md.

## 1. Purpose

Yard replaces switchyard's lane tooling (about 31,200 lines of bash and 56,580 lines of tests) and the process around it.
The roles and the lanes use it to turn tickets into merged changes.

Objective, in the owner's order:
1. Lowest cost per merge, counted in role turns and tokens.
2. Constraint: catch no fewer bugs than the process it replaces.

Evidence behind the redesign (role interviews, 2026-12-01):
- No role could name a defect in two weeks that a tool refusal stopped and CI plus review would have missed.
- About 62% of sampled rulings existed because a tool or the round process needed a comment.
- About 40% of lane stops were a tool asking for permission, and about 25% were waits on a tooling deploy.
- Most of the 174 keys in local ticket state copied PR or ticket facts; drift checks existed only because of the copies.
- The Standards and Spec reviews found none of 11 known escaped bugs (switchyard#1993); the behaviour review found 5 and partly found 2.

## 2. Constraints (owner)

1. Runs on macOS (the Mac) and Linux (the box).
2. Can run work, and roles, on Claude Code, Fiber, Grok Build, Codex, Pi and Antigravity.
   The person picks; yard assumes no Claude login.
   Codex has no configured driver yet; Pi and Antigravity have configurable lane drivers.
   Pi's driver is UNVERIFIED live, tested on recorded output.
   Roles run only on Claude Code today.
   Its own harness layer (`docs/design/harness.md`) starts and holds each harness.
3. One role per repo manages all of that repo, and a chief of staff outside yard holds the machines and the tools across the repos (owner 2026-12-19, one role per repo; design/roles.md section 1, Areas).
   Until 2026-12-19 three roles split the areas: design, the lanes and the tooling.
4. The owner interacts through something better than chat, ideally without opening Claude Code.
5. GitHub stays for code, PRs and free CI.
6. Nothing in flight has to survive the cutover.

## 3. Vocabulary

| Name | Meaning |
|---|---|
| yard | The whole system, its repo directory and its CLI |
| `yardd` | The service: one process that owns the store |
| store | The SQLite database `yardd` owns |
| conductor | The program that runs one ticket from claim to merge |
| dispatcher | The part of `yardd` that starts conductors from the ready list |
| board | Message threads between agents, roles and the owner |
| console | The owner's web app |
| lane | One ticket's run: a conductor, its worktree and its jobs |
| park | The conductor stopping a ticket with a written reason |

Do not use "hub", "session", "keeper" or "delegate" for yard's own parts: they are Fiber or `delegate` terms.

## 4. Parts

### 4.1 `yardd` and the store

- `yardd` is one Rust service and the only writer to one SQLite database in WAL mode.
  Agents on both hosts talk to `yardd`, never to the database.
- It runs on the box, started at boot by systemd with no login.
- It takes its repos from configuration and assumes nothing about Fiber.
- Store rule: tables hold only what GitHub does not have: tickets, plans, decisions, reviews, runs, jobs, events, slots, dependency edges, claims, messages, role state.
  A PR's head, checks and merge state are read from GitHub; any cache of them sits in a separate table that can be dropped at any time.
- Backups: an hourly zstd-compressed copy made with `VACUUM INTO` (a plain file copy of a WAL database can be torn), and a nightly copy pushed one way off the host: to another host over SSH, or to a cloud drive through `rclone` (contracts.md, the store).
- Every conductor pass runs in `yardd`; a lane host runs only a worker (`yard worker`, see `docs/design/worker.md`), which writes no events.
  A network break does not stop a Mac lane's running jobs: they keep running in the worker's supervisors and their passes resume when the worker reconnects.
- `yardd` and the conductor report their versions; a version skew between the box and a Mac lane host is an alert.
- Why SQLite and not Postgres, Dolt or beads: one writer, small data, no extra server, in-memory tests.
  Dolt and beads need `dolt sql-server` for concurrent writers, have no Rust embedding and change their on-disk format often.
  Taken from beads: dependency edges, a ready list, and a claim with a lease.
  Revisit Postgres only if several processes or hosts must write directly.

### 4.2 Tickets

- Yard is the process system.
  Tickets, plans, decisions, reviews and conversation live in the store.
- A ticket has its own id (`t-123`).
  Its GitHub issue number is an optional field.
  Neither is ever derived from the other: GitHub shares one number space between issues and PRs.
- GitHub Issues is the lightweight public record and the public front door:
  - A published ticket has a GitHub issue carrying its description and, at close, its resolution: what was done and the PR.
  - Each field has one writer.
    Yard owns title, description and state and publishes them.
    GitHub owns what outsiders write: a new issue or outside comment is pulled into yard one way.
  - A ticket can be marked internal and is then not published.
  - Nothing else is published: no comment per decision and no plan.
    A decision that settles design is written into an ADR or a doc line in the same PR, so the repo holds the reason.
  - The resolution note states each decision in one sentence, not only its yard id, because yard is not reachable from outside.
    Example: "Abandoned extensions get a notice that fades after 10 s (owner, yard D-4672-3; docs/tui.md)."
  - Every close gets a resolution note with its reason, including closes with no PR: won't-do, duplicate, split, and a fix whose diagnosed cause changed.
- One-time import: open issues become live tickets.
  Closed issues come in as a read-only archive with their comments, searchable with SQLite's full-text index.
  The import is resumable.
- Tickets have dependency edges.
  The ready list is every ticket with nothing blocking it.
  A claim has a lease, so a dead lane's ticket frees itself.
- The ticket's repo's role owns triage of every new ticket (outside issues, flake reports, sightings filed by lanes): labelling, deduplication and state.
  A "new ticket" event wakes it.
- The repo's role sets scope (milestones, areas) and the order within it; the chief of staff sets the order between repos.

### 4.3 Decisions

- A decision has a stable id and a kind: team decision or owner answer.
  An owner answer is recorded as the owner's; a team decision never is.
- A major team decision needs ratification by a second role; the conductor does not act on it until it is ratified.
  A minor one, cheap to undo, stands once posted (roles.md section 2b).
- Keep-list matters go to the owner as a question on the board; the conductor never acts on a team decision about them.

### 4.4 Conductor

The conductor runs the common path of one ticket with no orchestrator session above it:

1. Claim the ticket; create or reuse its worktree and branch.
2. Diagnose, when the ticket is a bug whose cause is not confirmed: one diagnosis job whose report the build reads.
   It ends with `CAUSE CONFIRMED`, a cause found and not reproduced, or `CAUSE NOT FOUND`; only not found parks.
   (fiber#4351 took 53 rulings chasing a cause already fixed.)
3. Build.
4. Bare local check.
5. Push and open the PR.
6. Wait for CI.
7. Review (4.5).
8. Fix and scoped verify, repeated while findings stay open.
9. Merge.
10. After merge: close the ticket and publish its resolution, list the tickets it unblocks, delete the worktree and build output, delete the remote lane branch.
    A close request first closes its open PR with a comment naming the reason.

Rules:
- Each step is a model job started by yard's own harness layer (`docs/design/harness.md`).
  A lane has one author session: the diagnosis, the build, every check repair and every fix resume it, and a new one starts only when it cannot be resumed, from the earlier jobs' handoffs.
  Reviews and the question pass are always fresh; a verify after a small fix resumes the reviewer whose findings it checks (`docs/design/pipeline.md`, section 4).
  The harness layer carries a contract test for each harness output yard parses.
- The conductor picks each job's model from the model ladder and quota headroom at launch, and does not go up a rung on failure (#2).
  A role may run a bug's diagnosis once more one rung up (`yard diagnose again`), on the `deep` list of `[models.diagnose]`.
- No state file.
  The conductor appends events to the store and works out a ticket's position from the PR and the event log on every run.
  It reads GitHub only at step boundaries.
- Every PR read compares the PR's head to the commit the conductor pushed.
  A different head or an empty check list means "wait", not a state.
  (GitHub can return the old head just after a push.)
- Checks and builds run as children of the host's worker (`yard worker`), or of `yardd` on a host with no worker, outside any agent's process tree, in a clean environment with a per-lane temp directory on the lanes disk.
  (Fiber refuses some operations by process ancestry: fiber#4954.)
- Builds and checks take a slot from a per-host cap that is separate from the lane cap; a job queues when the cap is full.
  (The 2026-11-26 box overload was cargo, not sessions.)
- Branch updates merge main into the branch and never rebase.
  A merge conflict gets up to two mechanical tries (merge, rebuild, recheck) between parks.
- A failed check is rerun once.
  If it then passes, the test is recorded; a second sighting files a flake ticket.
- A test that fails on the base commit too while CI is green files a host ticket and does not park the lane.
  CI is the merge gate.
- Lanes start automatically from the ready list up to the lane cap per host.
  Any role sets the caps, never above the host's ceiling (identities.md section 1); the chief of staff is asked first.
- Sweep tickets keep exclusivity: a sweep's claim on its paths blocks other lanes from those paths.
  Ordinary tickets claim no paths.

Leaving the common path:
- The conductor stops and writes a short park report: the step, what it saw, where the logs are.
- A park that waits on an edge (another PR, a deploy, a decision) holds no slot and no agent.
  `yardd` relaunches it when the edge clears.
- Every other park has one taker, a role, named in the park's `for` and asked on the board by a `park` notice (`docs/design/parks.md`).
  A condition that clears by itself is a wait, not a park.
- A park reason moves into the conductor only when it recurs and its repair is mechanical.
  Each such behaviour is listed in this spec with its incident.

Alerts and brakes:
- Round 4 raises an alert to the roles and the lane keeps working.
  The alert repeats on each later round.
- At round 6 the conductor stops the ticket unless a role has acknowledged.
  (fiber#4675 ran 17 rounds.)
  Measure rounds per merged ticket, then tune.
- The conductor also stops a ticket whose cost passes eight times the upper median cost of merged tickets in its repo.
- On a red CI run for a merge commit on main, the conductor holds merges (#20) and work goes on: launches do not stop (`docs/design/order.md`, section 4).
  The revert PR is not built.
  (Main sat red at 33edf05c until fiber#5269.)
- The conductor logs every GitHub call, so calls per ticket can be measured.

### 4.5 Reviews

- One review job covers the Standards and Spec axes, following the `code-review` skill.
  The test-reliability rules appear once.
  With fences gone, this review judges whether the diff stays within the ticket's scope.
- A behaviour review runs on every PR.
  Every blocking finding blocks (a reviewer's `note` is posted on the PR and never a fix; review-rounds.md, section 1j): the lane fixes it or refutes it with evidence, and a scoped verify judges.
  No ruling is needed to close a refutation.
- A behaviour finding blocks only when the PR introduced or changed that behaviour; the scoped verify decides that too.
  Older defects are filed as tickets.
- A `spec_gap` finding parks for the role that filed the ticket, which rules with `yard unpark --ruling`.
- Reviews come from a different model family than the author.
  A setting, on by default, can make that a preference; every review is still a fresh session that did not write the code (models.md section 1).
- Question pass: on every ticket at claim, a job lists every question no doc answers; the ticket's repo's role settles them, sending user-visible ones to the owner.
  It passes straight through when it finds nothing.
  (fiber#4584 and fiber#688 churned on questions nobody asked up front.)
  The conductor logs how often it finds something.
  `plan-check` stays inside planning, and the `needs-plan` label means only that a plan is needed.
- A standing architecture review runs on a cadence, reads whole modules, starts with the most-edited ones, files tickets through the repo's role and blocks nothing.
  There is no line-count gate.

### 4.6 Permissions

- Principle: the boundary is drawn by consequence and enforced by GitHub where possible.
- Allowed without asking: anything reversible inside the configured repos and the lane's worktree (comment, open issues, label, edit its own PR, push its own branch).
- Denied: force-pushing or deleting another's branch; changing repo settings, rulesets or workflow permissions; touching credentials; spending money; installing anything that keeps running.
- Merging is gated by GitHub.
  The ruleset on `main` requires CI and a review status on the exact commit.
- Two GitHub Apps, `switchyard-agents` and `switchyard-reviewer-agent`.
  Agents act through the agents App.
  The review status is posted by a reviewer App whose key only `yardd` holds, and the ruleset pins the required check to that App, so a lane cannot approve itself.
  `yardd` issues 1-hour tokens; no agent holds a long-lived credential or admin rights.
  The owner's account stays the only admin.
- In yard: the owner signs in with a passkey; each role and each lane gets its own token; lanes run as their own Unix user, so file permissions protect role tokens and the store.
- Owner's steps (credentials and settings): create the two Apps and store their keys (one App is designed and not built: identities.md section 5); log the lane user in to each harness; add the review status to the rulesets; update the keep list.

### 4.7 Board

- Posts with a sender, an addressee and a kind: question, answer, decision, alert, post, and `yardd`'s event.
  A post is written on purpose; the board holds no transcript of a role's session.
- A question or a post that replies to nothing opens a thread: it and every post in it, so one subject stays together.
  Anyone may post in any thread, each post goes to every name subscribed to the thread but its writer, and threads never close.
  An answer replies to a question and answers it.
- A question carries a full body: its context, the options argued at full strength and a recommendation.
  One question per message.
- One CLI for every agent on any harness: `yard post`, `yard read`, `yard wait`.
  Waiting is how a role or lane sleeps until an event.
  It replaces inbox files and harness-specific session messages.
- A role wakes on a post, an event, or a commitment's trigger, a time included (design/roles.md section 2a).
  Whether a role runs as a session outside yard or as activations inside it is design/roles.md, "Where roles run today".
- The role model (one role per repo, the chief of staff, who ratifies whom, and how a role names itself) is design/roles.md section 1 (owner 2026-12-19, one role per repo).

### 4.8 Console

- Served by `yardd` on the tailnet, built for the phone first.
- Shows the questions, alerts and parks waiting on the owner, a status sheet for each role, tickets, lanes, merges and quota.
- The console is not a chat.
  A role's sheet shows what the role is doing (its running jobs, or with none the one line the role sets), what it waits on, its threads with the owner, and its posts of the day.
  A ticket's page shows its threads.
  Events such as merges, parks and CI results come from `yardd`'s record, not from a role.
- The owner writes in threads: a post to a role opens one; in a thread the owner posts or answers a question with one of its options.
  A thread view is its posts in order and one reply box.
  A question waiting on the owner stays listed until the owner answers it; every thread stays readable.
- A fixed set of action buttons and nothing free-form: restart a role, restart `yardd`'s workers, pause and resume launching, stop a lane.
  Each press needs the owner's passkey and is recorded on the board.
  SSH stays as the fallback when `yardd` is down.
- No role writes the owner a narrative summary; the console's lists replace it for now.
- This shape was settled on a mock-up, 2026-12-02.
- On a laptop, from 900px wide, the tabs move to a left sidebar and the list and the open item show side by side; under 900px the phone layout stays as it is.
  The URL names the tab and the open item, so a link restores the view.
  Keys move through the list, switch tabs and send a reply; `?`
  lists them.
  Rules: design/console-api.md, Layout and keys.

### 4.9 Hosts

- `yardd` runs on the box; the Mac is a lane host.
  A lane host may also be rented, once a person says yes to it (design/machines.md).
  Where the roles run is design/roles.md, "Where roles run today".
  The chief of staff also reaches the hosts by SSH, outside yard (design/identities.md section 1).
- Each lane host runs a yard worker that connects out to `yardd` and takes launch orders.
  `yardd` never connects in to a lane host, so no host holds an SSH key for another.
  (Today the box cannot start a job on the Mac.)
- Lanes on the box run inside a systemd slice with a memory ceiling and a lower CPU weight, so `yardd` and whatever role activations run beside it keep a reserved share.
- Requirements:
  1. A role outage does not stop tickets that need no decision, and the conductor brakes by itself.
     This is a buffer of hours.
  2. Whatever restarts the factory runs at boot with no login.
  3. The owner can restart any part of it from a phone.
- UNVERIFIED, to test in the first slices: that `yardd` and the roles come back after a reboot with nobody logged in; whether Fiber refuses prompts from a process started by systemd (fiber#4483); whether a GitHub App's rate limit is separate from the owner's.

## 5. Kept from the old tooling, with reasons

| Kept | Reason |
|---|---|
| Lane cap and build cap per host | The 2026-11-26 box overload |
| Clean environment and process tree for checks | fiber#4954 |
| One-line lane report; handoff for a parked lane | Otherwise each lane needs a transcript read |
| Append-only event record | It answered the interview questions |
| Stable decision ids; owner answers kept apart from team decisions | fiber#4584, fiber#688 |
| STOP-LIST for contract paths | Fired 4 times in 14 days, on paths CI cannot judge |
| Cross-family review | Named by flywheel and switchyard |
| Blocking waits, no polling | `gh-ci wait`, `delegate watch` |
| Liveness read from the live roster; stdin closed on probes | switchyard#1069, switchyard#2194 |
| Sweep exclusivity | Scripted sweeps touch many files at once |
| `model-deprecations`, leak-scan, no-home-paths | fiber#5098; public repos |

## 6. Cut

Round grants; rulings whose only purpose is to let a tool continue; STOP-AT-TWO; per-ticket fences and `file-claim` for ordinary tickets; the in-lane full gate; the launch self-test and duplicate script copies; copied ticket state and its drift checks; the recovery routes; the `lane-allow` command classifier with `lane-do` and `lane-push`.
`file-claim` for ordinary tickets comes back only if a collision causes an incident.

## 7. Build

- Order.
  By 2026-12-19 the parts of all three stages are built; stage 1's switch-over is design/move.md's switch, and the first large repo is still on the old tools:
  1. Store, tickets, CLI, conductor and reviews.
     A repo switches over after a trial beside the old tools, or outright after a proof run, with its first 5 tickets as the canary (design/move.md, section 6).
  2. Board, yard identities, event-driven roles.
  3. Console, buttons, roles on the box.
- What comes next is owned elsewhere: moving a repo's tickets onto yard, and the roles trial before it, are design/move.md; roles becoming activations is design/roles.md, "Where roles run today".
- Repo (superseded: yard stays in its own repo beside the app, `AGENTS.md`; the cutover is design/move.md): built in this repo as one self-contained `yard/` directory with its own CI workflow.
  At the stage 1 cutover it is imported into switchyard as `yard/`, in the same series of PRs that deletes the `tkt-*` scripts, and this repo is archived.
  Skills and briefs are referenced by their installed location, never by a repo-relative path.
- Method: this spec is cut into tickets, each a thin slice that works end to end.
  The first slice is one ticket claimed from the store and run by the conductor through build, push, CI and merge on a scratch repo with a stub review.
  Each ticket is built by a fresh session that reads this spec and its ticket, opens a PR, and gets CI and one cross-family review.
- Tests run in-process against fakes for GitHub and the job runner, so a case takes milliseconds.
- Work on the old tools stops, except what unblocks lanes today.

## 8. Open items

Open items live in the doc that owns each rule, marked OPEN or UNVERIFIED there; `grep -rn 'OPEN\|UNVERIFIED' yard/docs` lists them.
The two below are this spec's own.

- An audit of `delegate` by the same standard, after the first slice.
- GitHub calls per ticket, once the conductor logs them.
