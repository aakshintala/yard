# Design: role sessions on worker machines

Status: placement-record foundation built and tested by t-2832; opt-in target account/runner provisioning and protected-policy boundary built by t-2833; the normal start path reaches another machine since t-3254; t-2838 lifted the gate and added the opt-in two-machine journey, whose run on real machines is outstanding.
Ticket 1 adds configured role defaults, durable thread-root placements and queued snapshots, owner/admin-only storage gates and immutable local job route records.
A reload does not move queued or returning work; a changed account/runner is refused by the activation engine.
A nonlocal placement needs an account mapping for that host, identity enforcement on and a tool that passes on its job's environment; the first such tool is Claude.
Extends roles.md section 7.
Nothing here moves an existing role, creates an exploring role, installs a login or grants access.
Existing local placements, including the legacy shared account, remain unchanged until explicitly migrated.
Ticket t-3484 adds `deploy/role-machine.py add`, one administrator command for both machines (section 4); it is tested against fake machines, and its first run on a real Linux host and a real Mac is outstanding.
Ticket t-3485 adds `deploy/role-machine.py check`, which reports what a role's setup on a machine lacks and changes nothing (section 4); it too is tested against fake machines only.
Ticket t-3486 adds `deploy/role-machine.py remove`, which takes that setup away again (section 4); it too is tested against fake machines only, and its first run on a real Linux host and a real Mac is outstanding.
Ticket 2 adds administrator-only fresh account provisioning on Linux/macOS, private directories and actual protected read probes, root-owned account mappings and immutable policy bundles.
The target runner checks its own account and the service peer uid, refuses another role or policy digest and lane/git calls, and drops inherited login environment.
Legacy local runner configuration remains unchanged.
Native administrator probes remain a required pre-rollout check.
Ticket 3 adds the route-bound CLI grant and relay transport foundation: direct socket/TCP use of relay tokens is refused, account-runner sockets check the peer uid, the worker uses protected role mappings and its live host link, and service authorization checks the live job and immutable route with enforcement on.
Persisted placement moves fence both role and helper grants.
Local and legacy shared-account roles remain unchanged.
Ticket t-3254 opens the relay in the remote lifecycle, below.
Ticket t-3024 builds slice 1 of ticket 4: a separate route-bound worker lifecycle namespace and an internal remote account-runner client.
Saved launch marks retain the original route and policy digest; worker mapping/peer checks and durable runner route bindings refuse redirection, including stale generations.
The existing supervisor keeps launches idempotent by key.
Local direct sockets and shared-account roles remain unchanged.
Worker route fences bind only after runner acceptance.
Remote sends validate at the runner but post as the trusted worker uid; supervisor acknowledgement waits have no turn-length deadline and close on link loss.
Ticket t-3025 adds slice 2: route-scoped reconnect inventory recovers each saved job independently of lane inventory; missing links remain unknown rather than authorizing a second launch.
Results, usage and bounded logs use the original saved route.
Activation recovery retains running reservations and unacknowledged stops.
Completion fences older placement generations: their log and usage remain history without settling messages, updating the conversation or starting a retry.
Startup-failure streaks and holds are per execution host; existing resume/reload/restart still clear all holds, and `yard activation resume --host` (t-3058) one.
Ticket t-3026 adds slice 3's durable message identifiers and acknowledgement reconciliation: the trusted worker journals each store delivery ID with its immutable route and exact message before posting, retains the supervisor acknowledgement across link loss and worker restart, and answers retries from that receipt without reposting.
A claim without an acknowledgement stays pending/uncertain, including after job completion; it cannot silently rearm a message or authorize a second post.
Tickets 5–7 and the selected tool's role support remain prerequisites; no target placement is enabled.
The chief's outside-yard repair session remains outside this mechanism.

Ticket t-2836 (ticket 5) builds the target readiness check and role-wide limits.
For a role placed on another host, activation start asks that placement's account runner over its route for the tool, before launch.
The answer comes from the role's own account; yardd's `PATH`, login and passes are not consulted.
The run is held with the reason when the runner cannot be asked, the tool is missing or not logged in, its login check cannot start or does not finish, its version cannot be read, or no pass is kept for that host, account, policy digest, tool and version.
`[jobs] activation_check = []` drops the version and pass requirement only, including for a remote role; tool and login readiness still apply.
An empty or absent `[role.target] activation_check` instead leaves a remote role held when the version check is enabled.
Provisioning refuses a missing `--activation-check` before creating the target account.
For an activated role with a target machine mapping and a charter, yardd's startup and config-reload checks create `.activations/<role>` beside the charter and check it is writable; failure names the path before the role can start.
`yard doctor` checks whether the directory can be made or written without creating it, since the doctor may run as a different user than yardd.
`max_parallel` and `max_tokens_per_day` count the role on every host, and a plain helper on a placed host takes that host's build slot.
A placed role's own session takes, waits for and frees its host's build slots over its relay route, naming itself to `yard slot run` by `YARD_SLOT_JOB`; a tool whose commands do not inherit the job's environment (Fiber) cannot yet.
Such a session's guard is known to be running by its account runner listing it over that route, from the guards recorded in the runner's state folder (`contracts.md`); the worker's heartbeat listing does not decide it.

Ticket t-3255 finishes ticket 5: the target's account runner runs the activation check.
The command is `activation_check` in its protected `[role.target]` config, written by `deploy/provision-role.py --activation-check`; yardd asks by tool name and sends no command.
The check runs in the role's own account, one at a time per tool, and is killed after an hour.
yardd records the result for that host, account, policy digest, tool and version, and holds the role with the reason until a pass.
An attempt has a name that changes only when a result is recorded, so a lost link or a restart finds the same run and starts no second one.
Fake-runner tests cover the holds, retries and alerts, and runner tests cover the single run across a restart and the time limit.

Ticket t-3482 lets the administrator give a role a list of machines, and yardd places the role's new work on one of them (section 1, "A list of machines").
Its tests use fake machines and a fake link; a run over real machines is outstanding.

Ticket t-3460 lets yardd move a waiting thread of such a role off a machine that is down (section 5, "A machine that stays down").
Its tests use fake machines and a fake link.

Ticket t-3254 finishes ticket 4: it joins the parts above into the ordinary start path.
`[roles.<name>.machines.<host>]` holds the role's account on each other host.
The service supplies the router's remote routes from saved routes, or before one is saved from that mapping, for new starts and for jobs found after a restart.
The relay is opened before launch and again on later ticks after a lost link or a restart.
Section 2, "As built", has the rules.
Config load, placement and route binding refuse a remote host that lacks any of the status's conditions, with the reason, and never choose another host.

Ticket t-3058 (ticket 6, slice 1) builds the owner/admin controls: `yard role host`, `yard role move` and `yard activation resume --host`, and the signed console routes for the first two.
A move is a durable request: it stays `stop pending` until the engine has confirmed the old session's and plain helpers' stops, and holds the thread's queued work meanwhile.
Abandoning a lost machine fences its generation, revokes its credentials, warns on the thread and keeps late results as history.
contracts.md, "Placement commands and moves", has the rules as built.

Ticket t-3059 (ticket 6, slice 2) adds the role/thread, activation and session read projections and human/JSON command reads, including `yard role list/show` and `yard job list`.
Selected placements remain separate from started immutable routes, pending/uncertain delivery and stop-pending states are explicit, helpers retain their own routes, and System/status show per-host members and holds.
Activity post rows and Needs you/thread activity summaries carry per-role machine/delivery/blocking state; failed-twice alerts name the execution host.
A recorded login/tool hold takes precedence over a generic remote-machine wait.
Session machine metadata stays redacted for author-side job readers.
Doctor accepts role/host selectors and reports unknown readiness rather than assuming a connected machine passed its account checks.
Historical heartbeat information remains null when unavailable.
Contracts, "Role machine reads", and console-api.md own the fields.
The app's views (t-3060) and its controls for a default, an override and a move (t-3256) are built; [app.md](app.md), Role machines.

## 1. Placement

Both a role default and a thread override are supported.
Config key `[roles.<name>] host` names a configured host; absent means `[service] host`.
`[roles.<name>] hosts` gives a list instead, below.
A thread placement is keyed by `(role, subject kind, subject id)`, so two roles in one topic can run on different machines.
A Direct thread uses its root, not the entire Direct conversation.
Non-thread activations use the role default, or a machine of its list.
A placement is resolved and persisted before launch; queued work keeps that placement across a reload.
Changing the default affects only subjects with no saved placement, never a running or returning thread.

Only the owner or admin sets a default, sets an override or moves a subject.
yardd moves one itself in a single case: a waiting thread of a role with a list, off a machine that is down (section 5, "A machine that stays down").
A role may request a move on the board but cannot move itself.
Choosing a host does not grant filesystem or login access: it must already have an approved role-account mapping and pass preflight.
A role without a list gets no fallback host, even when its default is unavailable.
A configured remote placement without a role's own account or with identity enforcement off is refused.
The old local shared-user path remains for existing roles only, not as a remote fallback.

### A list of machines

`[roles.<name>] hosts = ["a", "b"]` names the machines a role's new work may run on, first choice first.
`[roles.<name>] needs = ["macos"]` names the system a machine of the list must report: `linux` or `macos`.
Workers report no architecture, so `needs` cannot ask for one.
Only the administrator sets either, in the config.

- **Load.** Each listed host must have what a placement there needs, as `host` must.
  Load also refuses `host` beside `hosts`, an empty list, a host named twice or not configured, `needs` without `hosts`, two different systems, and a list holding the service's own host when that does not meet `needs`.
  What another machine runs is known only once its worker reports it, so that is checked when work is placed.
- **New work** is a thread's first run, or a run that belongs to no thread.
  It is queued with no machine and gets one when it starts: the first listed host that meets `needs` and can take a role session (section 8).
  The choice is saved with the work before the launch, and for a thread it becomes the thread's placement.
- **Waiting.** When no listed host fits, the work waits and its reason names each host and why, such as `waits for a machine: mac: it is not connected; box: low memory`.
  Every tick asks again, and it never runs on a host outside the list.
  Waiting work takes none of the role's limits, so it does not keep other threads from starting.
- **Affinity.** A thread stays on its machine, also when that is full or no longer in the list: only `yard role move` moves it, or yardd when the machine is down (section 5).
  A full machine steers only new work elsewhere.
  Work already placed that cannot start, for example because its relay does not open, waits for its own machine.
- **By hand.** `yard role host --subject` and `yard role move` choose only among the listed hosts.
  `yard role host <role> <host>` is refused, and says to edit the list.
  yardd never moves a thread whose machine a person chose this way.
- **Taking the list away.** Work still waiting then goes to the role's default host.

Choosing when the work starts, not when it is queued, means a machine that fills or drops out meanwhile costs nothing.

## 2. Start, stop, find and resume

Extend both existing parts, not the lane runner.
`yardd` retains scheduling, brief construction, identity issuance and all store writes.
Extend the worker's outbound authenticated link with a distinct role-call namespace.
It relays `launch`, `find`, `result`, `cancel`, `session`, `tokens`, `send`, log streaming and bounded `fetch` to the role's existing account runner.
The runner retains supervision, session sockets, durable job folders and harness resume.
Local placements continue to use the direct account-runner socket.
This reuses the worker's reconnect path without giving a lane runner role privileges or adding SSH keys to a worker.

Before launch, store the job key, role, host, account mapping revision, runner identity and placement generation.
All later calls use that immutable route, not current defaults.
Worker and runner reject a key with another route.
A launch is idempotent by key; reconnect inventories include role jobs separately from ticket jobs, so the lane-ticket stop rules never cancel a role job.
Account/socket changes wait until all affected sessions and plain helpers have ended; a pending start and a placement change serialize in yardd.

The worker may connect only to administrator-configured role runner sockets; it verifies peer uid and the runner verifies the worker's service uid.
Calls have a role and key authorized by yardd, not a client-selected socket or arbitrary filesystem path.
A role runner accepts no lane job or git call.
Policy is supplied by yardd, installed read-only to the role by a trusted machine-side provisioner before launch, and identified by digest in the order.
A mismatch or unwritable protected policy location refuses launch; the role cannot supply its own policy.
The worker does not execute code in a role's account itself.

As built (t-3254):

- The mapping is administrator config in `yard.toml`: `account`, `uid`, `runner` and `policy_digest` under `[roles.<name>.machines.<host>]`, written by `deploy/role-machine.py add` from what it set up on that host (section 4).
  A role never sets it.
  `deploy/role-machine.py check` compares it with the protected mapping on that host, and its `policy_digest` with the approved policy and the bundle installed there.
  `deploy/role-machine.py remove` takes it out again.
- A start is held, with the reason, when the host has no mapping, identity enforcement is off, the mapping changed after the run's route was saved, the host has no live link, or the relay cannot be opened, which includes a runner socket owned by another uid.
  It is tried again at later ticks.
  It never runs on yardd's own machine instead.
- A started job keeps its saved route whatever the mapping says later.
  After a change it can still be found, read and stopped there, but its relay's commands are refused, as section 3 requires.
- `yard config reload` is refused, naming the work, when it changes the `account`, `uid` or `runner` of a role's mapping for a host, or drops that mapping, while a session or plain helper of the role runs on that host.
  A change of `policy_digest` alone, or of a host where the role runs nothing, is applied.
  So a mapping changes under a started job only when the file changes across a restart.
- The policy digest is not part of the saved route: the target's runner checks it at launch.
  So a new bundle alone does not cut off a running session.
- A plain helper (`yard job run` without `--slot`) runs on the machine of its activation, in the account's `session` folder unless it names one.
  It has a relay of its own, opened before launch and again after a lost link or a restart, and a token of its own bound to that relay, which reads and does no more.
  A kept helper's relay is also opened again after its activation ended.
- A relay whose job is never launched, because the start failed after opening it, closes ten minutes after it was opened.
  The next try opens it again.
- Prompt-cache warm-ups run on yardd's machine, so a role whose default host is another one gets none.

## 3. Remote yard commands and credentials

A uid-bound token continues to be local-socket-only.
Do not make it a network bearer token or treat a remote uid as proof.
Extend the role runner with a local CLI relay socket.
A command presents its activation token there; the runner checks the peer uid against its role account.
The trusted worker forwards the request on its authenticated host link, with role, activation, job key and placement generation.
yardd requires all of: that worker's live host identity, a live activation token explicitly bound to this relay route, and a matching running activation.
Direct TCP use of that token is refused.
The relay carries the existing CLI request and response framing, including waits and bounded file uploads; it is not a shell or a general network proxy.

Remote tokens are scoped and expire with the activation, are renewed only on the same live route, and are revoked at stop, move or account remapping.
Helpers have their own job-bound tokens and route, including kept helpers whose lifetime already outlasts the activation.
The runner sets `YARD_URL` to its relay socket; no session receives a worker token, SSH key to yardd's host or database access.
The socket's path depends only on the job key, so a session keeps the same `YARD_URL` when its relay is opened again.
Original caller identity and activation remain in the audit record.
The existing slot-guard cleanup exception survives retirement: only through the same attested relay with enforcement on and an unchanged placement/account mapping, a helper's retired token may free its own job's slots.
It permits no other command and is never accepted directly on the Unix socket or TCP bearer API.

A stolen activation token alone is useless off this route or from another uid.
Code already running as that role account can use it for every command allowed to that activation until revocation: board reads, posts and role decisions are not made safe by host binding.
Compromise of the trusted worker or machine root can impersonate relay assertions for that host's live roles and expose their files and logins.
It does not grant owner/admin authority or another host's identity.
Lost-machine response revokes its worker and relay grants, refuses reconnect, and requires fresh enrolment; it cannot erase an offline disk.

## 4. Accounts and access

Default for every newly enabled machine is a dedicated `yard-role-<name>` account on Linux and macOS, never the person's account and never `yard-lane`.
The machine's administrator provisions a mapping from stable role identity to local uid, home and runner socket; uids need not match between machines.
No passwordless sudo, admin membership, worker token or yardd store access is provided.
Homes and writable job/temp/session/clone directories are private (0700); policy and charter/authority snapshots are readable but not writable by the role.
The runner's service account is the role account; protected policy installation is separate from it.

The role can reach its own files, tool logins, explicitly provisioned repo credentials and whatever that OS account can otherwise read.
This is an OS boundary, not a promise that world-readable or shared folders are secret.
Provisioning and doctor try actual reads of protected owner, store, key and other-role locations.
On Linux use the existing systemd account-runner setup; on a Mac use a launchd daemon in the system domain with a private home and no `staff` or `admin` membership.
No person's home, Keychain, browser session, connectors, SSH agent or login environment is inherited.
A harness needing an unavailable unlocked Keychain or interactive desktop login is unavailable on that account, not permission to use the person's login.
Needed signing or app credentials require a separate explicit owner grant; placement grants none.

As built (t-3484), `deploy/role-machine.py add <host> --role <name>` adds a role to a worker machine from yardd's machine; `deploy/INSTALL.md`, "A new target machine's role account", is its guide.

- It wraps `deploy/provision-role.py` and reaches the other machine with the administrator's own SSH and sudo.
  yardd, workers and roles get no SSH key and no new power, and nothing of the command stays installed there to call.
- Without `--confirm` it makes every check, prints its plan and changes nothing.
- It checks every role it was given before it changes anything for one.
  It refuses a host without a worker, a rented host, yardd's own host, a role with no account of its own on yardd's machine, enforcement that is not on, and a tool not supported away from yardd's machine.
  The last is asked of `yard doctor` on a private copy of the configuration with the mapping in it, so the rule stays in one place.
- The policy is the administrator's: two root-owned files on yardd's machine, approved before the command runs.
  The digest in the mapping is of those files.
- The configuration comes last, once the runner listens and the worker has the role's group, so yardd never learns of an account that is not ready.
  Only the mapping's table is added to the file the role is written in.
  A failed `yard config check` or `yard config reload`, or an interruption, puts the old file back unless someone else changed it meanwhile; after a failed reload yardd is told to read the old one.
- A protected note is written on the target before its account is made.
  A second run reads it and goes on from the first step not done; an account without a note is never adopted.
  An attempt that stopped before its mapping was written is cleared only while its home is empty.
- It installs the activation check with all it reads, under a folder named by the digest of its files, and the role's command names that folder.
  A role added later with another version gets its own folder, so the roles already there keep the check they have.
- Its `yard` commands go to yardd's own socket (`YARD_URL=socket`), even when `[client] url` names the network API.
- It gives the role the Claude sign-in the machine's roles share, when there is one (below).
  It reports which tools are not signed in as the role's account, and which cannot be asked, and signs in to nothing else.
- It does not place the role: `yard role host` and `yard role move` do that, as before.

As built (t-3485), `deploy/role-machine.py check <host> [--role <name>]` tells the administrator whether that setup still agrees.

- It reaches the other machine as `add` does and changes nothing on either.
  For that reason it asks `yard doctor` only for the role's line, since the full doctor writes a probe file.
- It prints one line for each needed thing, `ok` or `FAIL` with the repair, goes on after a failure, and exits 1 when any failed.
  When the other machine cannot be reached it says so and still checks yardd's side.
- It covers the mapping on both sides, the account, the policy digest, the runner, the worker and its link, `.activations`, the activation check, and each tool and its sign-in.
- Whether yard accepts the mapping, and whether the worker is connected, are yard's own answers, so those rules stay in one place.
- It names the one settings file the runner reads, taken from the running process and not from where the guide says it should be.
  The service manager's word is used only for a runner that is not running: a unit can be edited or loaded again while the process keeps its old file.
  Such a change waiting for a restart is its own failure, and no copy is called disposable until it is settled.
  Any other copy of that role's settings in a place the guide names is a failure: an administrator once edited a copy the service does not read, and nothing said so.
- Repairs are printed, never made, and it signs in to nothing.
- Without `--role` it also says when the machine's shared Claude sign-in was made and how old it is, and fails once its year is over.

As built (t-3458), the roles on one machine away from yardd's share one Claude sign-in, which `deploy/role-machine.py sign-in <host>` gives them.
Each role's own sign-in on each machine was the owner's work, role by role: five roles on four machines made 20.

- The sign-in is a token the owner makes with `claude setup-token`, good for a year.
  The command asks for it at a hidden prompt and sends it over SSH on the program's input, so it is in no argument, output or log, and no file on yardd's machine.
- It is written to `~/.config/yard/harness.env` (0600) in each role account there, by a program running as that account, which keeps the file's other lines.
  A root-only copy (0600) in the folder of `add`'s notes, `role-machine/claude-sign-in`, is what `add` gives a role added later.
- The role's runner reads that file each time it starts a session or asks Claude Code whether it is signed in, and takes the token from it and no other name.
  So a new token needs no restart: the next session has it, and a running one keeps the token it started with.
- `remove` deletes the role's copy; the root-only copy stays for the roles still there.
- The day `sign-in` was run is kept beside the token as the day it was made.
  The runner reports that day, never the token, with its answer about the tool; yardd keeps the newest day for each machine.
  `yard doctor` shows the age, and the chief gets one alert for each sign-in when 30 days of its year are left.
- One token for each machine, not one for all, so that a lost or retired machine can be cut off without the others.
- Only Claude Code: another tool's sign-in is a file the tool renews itself, and copies of it would break each other, so those stay one per account.
- An account signed in its own way keeps working until `sign-in` is run for its machine.
  The lanes' sign-in and the roles on yardd's own machine are not part of this.

As built (t-3486), `deploy/role-machine.py remove <host> --role <name> [--delete-files]` takes the setup away again.

- Without `--confirm` it makes every check, prints what it would do and changes nothing.
- It refuses, naming each, while yard's store has on that machine a queued or running session of the role, a helper, a placed thread, an unfinished move or a lost job not accounted for, or when the machine is the role's default or in its `hosts` list.
  It asks `yard role show <role> --host <host>` on yardd's machine; no clear answer is a refusal too.
- An account `add` did not make is refused, as `add` refuses to adopt one.
- The mapping leaves yard's configuration first, so yardd stops using the account before its runner stops.
  A failed `yard config check` or `yard config reload` puts the file back, and so does work that came in before the reload.
- Then, on the other machine: the runner is stopped and not started at boot, the tools' sign-in files are removed as the role's own account, and the mapping, settings, policy and socket folder are removed.
  It stops if the account still runs a process, or if a tool still says it is signed in.
  Sessions outlive their runner on Linux, so the process check is what shows none is left.
- The account and the rest of its home are kept, and it says so, unless `--delete-files` is given.
  `add` refuses a role whose account was kept this way, because its files were not made by that setup; `--delete-files` may be given later to clear them.
- The worker leaves the role's group and is then restarted, since a running process keeps the groups it started with.
  The account and group are deleted only after that, because the system may give the group's number to another group.
  The note records the restart as due before the membership changes, so an interrupted removal still makes it.
- Each step can be repeated, and its own note on that machine goes last, so the same command finishes an interrupted removal.
- The tool check, canaries and Claude sign-in every role there shares stay, and so does the Linux unit template.

**Separate option, not allowed without the owner's yes:** running in the person's own user would expose every file that user can read, their Keychain when unlocked, browser/tool logins, SSH agents and keys, connectors and any admin powers.
A prompt or sandbox claim is not equivalent to a separate account.
This design provides no setting that enables that option.
An owner request must name the machine, role, folders, credentials and desktop access being granted before a separate design/implementation may enable it.

## 5. Sleep, disconnect and recovery

A queued message remains durably on the board with delivery state `waiting for machine`, the chosen machine, last seen time and reason (asleep/offline only when known, otherwise unreachable).
It has not been delivered to a model.
There is no automatic wake, and no launch on yardd's host in place of the chosen machine.
The one timed move is that of a waiting thread whose role has a list ("A machine that stays down" below).
A missing runner or failed preflight shows `blocked` with its exact remedy, not running.
A remote start held over five minutes raises one `[alerts] host` alert per role, machine and cause, naming the role, machine, reason, waiting-run count and one repair command or guide section.
The startup-failure alert also quotes the last startup error.
An existing activation-check alert is not duplicated; when a host-down alert is open its thread lists the roles waiting there instead.
The alert stays open without repetition while the fault persists and resolves when the role starts there or no runs wait.
Starts on yardd's machine retain their existing behaviour.

Mid-session link loss shows `machine unreachable; session state unknown`, not success, failure or a new activation.
The existing supervisor may keep running and keep files/logs locally.
yard commands fail closed while disconnected; mutating commands are not buffered for later replay.
Owner messages remain pending and are reconciled against acknowledged delivery IDs after reconnect, so a message is not silently consumed or sent twice.
An uncertain delivery is shown as such until reconciled.
Each delivery uses its durable store send ID, scoped to the immutable job route; retries must carry the identical message.
The trusted worker durably claims that ID before posting and records the supervisor's `sent`, `held` or `ended` acknowledgement before replying to yardd.
The service link is checked before claiming; a claimed send proceeds to its post even if that link drops.
It continues collecting the acknowledgement after service-link loss, but a requested worker restart interrupts the wait so an unbounded model turn cannot block the restart.
A retry returns a recorded acknowledgement without posting again, including after worker restart.
A claim without a receipt (for example a worker restart or crash while waiting for an acknowledgement) remains uncertain rather than being automatically replayed or reported delivered; reconnect alone cannot resolve an absent acknowledgement.
Job completion does not settle an in-flight or uncertain send as undelivered.
No second session for the subject starts while the first might live.
Stop shows `stop pending` until that machine acknowledges termination.
Revocation prevents yard writes but is not proof of process death.

On reconnect yardd finds by immutable route and key, reconciles results and usage, then resumes queued messages under normal harness rules.
A lost machine with a session that may still run can be abandoned only by an owner/admin action warning that code might still run there; it revokes credentials and fences the old placement generation before a fresh start elsewhere.
Late results are retained as history, never accepted as the new placement's result.
Startup-failure holds become per-host; one broken tool installation no longer holds every machine.
Daily usage and unknown running reservations remain counted while disconnected.

### A machine that stays down

This is only for a role with a `hosts` list; every other role's threads wait as above.

- **When.** A machine is down for this once its worker has been gone for `[service] role_move_after_minutes`, 15 by default.
  The count starts again when yardd starts and when a deploy ends, and stands still during a deploy.
  A worker asked to restart has ten minutes to return before its machine counts as down.
  A rented machine that sleeps is not down.
- **What moves.** A thread with queued work, when no session or plain helper of it, and no slot or edit helper of it on that machine, could still be running there.
  An activation is marked running before its launch, so a queued one has launched nothing.
  The thread goes to the first other machine of the list that fits, by the rules for new work (section 1).
  It is the move of section 6, without a stop to wait for, and the thread's event says that its files and unpushed work stay on the old machine.
- **What does not.** A thread with no queued work stays until work arrives.
  A thread with a running activation, an attached session, a pending move or an abandoned job not yet known to have ended may still run there, so yardd never moves it.
  Nor does it move a thread whose machine a person chose, by `yard role host --subject` or `yard role move`.
  A thread placed before yard recorded who chose counts as one of these for good, since a wrong guess would lose its conversation.
  A full machine moves nothing: a move loses the conversation, and waiting does not.
  For the same reason a move counts the placed work that waits to start on the other machine against its `role_sessions` cap, so two threads never leave for one free session.
- **No machine fits.** The thread waits, and its reason names the machine that is down and why each other one cannot take it.
  Each tick asks again.
- **The alert.** The role `[alerts] host` names, by default the chief, gets one alert for each machine.
  It says that an old session may still be running there, and its detail lists each thread that may still run or was placed by hand, with the exact `yard role move ... --abandon-lost --confirm` command.
  A change of that list is added to the alert's topic.
  It ends when the machine returns or no such thread is left.
- **When the machine returns.** Nothing moves back, and new work uses the list's order again.

## 6. Moving a thread

`yard role move <role> --subject <kind>:<id> --host <host>` is an owner/admin operation.
yardd makes the same move itself only for a waiting thread on a machine that is down (section 5, "A machine that stays down"), where there is nothing to stop.
The command checks the target first, then stops the old session and its plain helpers, including kept ones, and waits for confirmed end and cleanup before changing placement.
Explicitly placed slot/edit helpers follow their existing lifecycle and are listed as remaining on their original host; they are never silently moved.
A disconnected source blocks a normal move.
The explicit lost-machine abandonment above is the only override for a thread that may still run there, with a warning recorded on the thread.
Moving back is another move, not recovery of the old generation.

A move always starts a fresh harness conversation with the full brief and a move note.
Never copy harness caches, homes, credentials or private temp paths, and never resume an old machine's conversation on the destination.
Board, commitments, decisions, lessons and journal stay in yard's store.
Already uploaded logs remain readable; files and unpushed work stay on the old disk.
The move confirmation lists that fact and any unavailable logs.
To transfer work the person explicitly commits/pushes approved repo work or attaches chosen files through the existing file path; there is no automatic home sync.
A move therefore cannot promise to recover work from a lost machine.

## 7. Harness preflight

Build on t-1818's config and doctor checks, not a second harness selection key.
Every reachable model must have a driver supporting roles.
Static config checks reject unknown hosts, absent role mappings, insufficient identity enforcement and unsupported capabilities.
Machine availability is a runtime hold, not a reason to prevent yardd starting.
The target runner checks program/version, login availability, private environment, policy digest and required tool capabilities in the actual role account, not in yardd or the worker's account.
The version activation check in harness.md is cached by host, role account, harness version and policy revision, never shared across machines.
Doctor reports missing/unavailable distinctly and never logs a credential.
A probe that needs provider access follows that design's unavailable handling.

Refuse launch when the harness is missing, not logged in, unsupported, refused on that host or its required safety check has not passed.
Never install a tool, copy a login, open an authentication flow or substitute another host/account silently.
Claude Code's login is one for each machine, shared by its roles because the owner ran `sign-in` for it (section 4); the check still asks in each role's own account, with the token that account's next session would get.
Every other tool is logged in once per account.
Resume is allowed only on the original route and when normal harness resume conditions hold; otherwise a fresh brief is used on that same machine.

## 8. Limits

`max_parallel` and `max_tokens_per_day` aggregate the role across every machine, including outstanding reservations and usage not yet reconciled.
A remote role session and its plain helpers take no lane slot and no build slot.
Building or testing requires `yard slot run` on the execution machine and consumes that machine's build slots, shared with lanes; it cannot borrow yardd's slots.
A role session's slot stays held until its command ends, its session ends or its deadline passes.
Its guard is recorded in its account runner's state folder and is running while that runner lists it: a guard killed outright is not listed and the slot comes back, and a runner that cannot be asked keeps the hold until the deadline.
A slot/edit helper retains its explicit host/lane rules and shows that distinct host.
Unknown active jobs keep reservations until reconciled or explicitly abandoned.
A host with zero lanes may still run roles; zero build capacity means build requests wait.
Role launches obey that host's memory admission checks and per-host startup hold, not its lane count.
`[hosts.<name>] role_sessions` is an optional cap on the role sessions running on a host at once, all roles together; unset means no cap.
A host can take a new role session when it is connected, has no startup hold, is not past its memory limit or its cap, and is ready for the role's tool.
Ticket t-3481 builds that assessment, which gives every reason a host is refused; `docs/contracts/roles.md`, "Whether a machine can take a role session", has the rules.
New work of a role with a list is placed by it (section 1).
The cap does not hold back a thread that already has its machine, nor a role without a list.

## 9. What the person sees and changes

These are required surfaces, not a second set of placement rules.
Read APIs return role default, saved override, effective host/account label, generation, actual job host, last seen, delivery state and blocking reason separately; an intended destination is never presented as where a process is running.

Role-wide `placements` includes only threads with a queued/running activation or a pending move.
Look these up from current work using its indexes, not by scanning historical placements.
An idle thread retains its saved override in `thread_machines`.
`yard role show <role> --host <host>` lists the idle placements on that one machine too.
Host members use the running and per-role queued indexes; status reads members once per host.
Human role, session and status commands print words, not machine JSON: sessions name selected host, actual host and state (no machine words for a job reader); status names each role, activation and state, and each helper job and state, omitting empty member lists.

| Surface | Required information/control |
|---|---|
| Role list/detail, role settings | Default machine, or the list with no default named for a role that has one, effective placements and active machines; owner/admin may change default |
| Topic, Direct thread, channel thread detail | This role's selected machine, actual session machine/status; choose override or move with the section 6 confirmation |
| Activation list/detail, session list/detail and logs | Immutable machine/account label, generation and unreachable/stop-pending state; historical rows keep their original machine |
| System machines and running members | Roles and helpers alongside lanes, last seen, readiness, build usage and per-host holds; the System read also gives each role's default machine or its list |
| Activity, needs-you and delivery errors | Machine and role on launch failure, unavailable login, pending message, stop and move; one actionable hold alert, not a polling post |
| `yard role list/show`, `yard activation list/show`, `yard session list/show`, `yard job list/show` | Human and JSON forms show selected versus actual machine; helpers show their own host |
| `yard status`, `yard doctor` | Per-host connectivity, account mapping, harness readiness and holds; the list, first choice first, of each role that has one; doctor may target `--role` and `--host` |
| Placement commands | `yard role host <role> <host>` changes default, and is refused for a role with a list; `yard role move` changes an existing subject; `yard role host <role> --subject <kind>:<id> <host>` sets placement only before that subject first launches |
| Start/stop/resume | `yard activation start` uses saved placement or default and prints it; stop prints the immutable route; `yard activation resume --host <host>` clears that host's startup hold only |

The app's Mac and iPhone views and CLI must agree on these states.
For a held remote start, the thread's activity shows the same role, machine and reason as the alert's first line instead of a bare waiting or blocked state.
No new console screen or mock is needed in this design; the build ticket must update console-api.md and the existing app surfaces before exposing remote placement.
No account uid, socket path, key or token is exposed in these public labels.

## Ordered build tickets (for the repo's role to file)

Paths below are relative to `yard/` unless prefixed `app/`.
The status above says what is built; a row is not a claim that its interfaces exist.
Each ticket updates its owning contracts and this design's implementation status in the same PR.

| Order / ticket | Files and scope | Blockers | Smallest proof and harm prevented |
|---|---|---|---|
| 1. Placement records and gates | `src/config/`, `src/store/`, `src/activations/`, `src/accounts.rs`, `docs/contracts.md`: defaults, per-subject generations, immutable routes and owner/admin-only changes | None; retain local compatibility | In-memory activation/store tests: reload preserves an existing subject and a role cannot change its host; prevents unauthorized access and work moving unasked |
| 2. Provision target role runners | `deploy/systemd/`, `deploy/macos/`, `deploy/INSTALL.md`, `src/worker/runner/`, `src/accounts.rs`: mappings, protected policy installer, account/peer checks | 1; existing role-account runner | Runner protocol tests reject wrong uid/role/policy; installer account checks on Linux and Mac prove owner files/login are not inherited; prevents credential exposure |
| 3. Route-bound CLI relay | `src/worker/protocol/`, `src/worker/calls/`, `src/service/`, `src/cli/`, `src/store/`, `docs/design/identities.md`: relay grants, revocation and audit | 1, 2; identity enforcement on | In-memory authorization matrix rejects direct network token use, wrong host/uid/generation and revoked grants, accepts intended role command; prevents impersonation |
| 4. Remote lifecycle and recovery | `src/worker/`, `src/ports/job_runner/`, `src/activations/`, `src/session_log.rs`, `src/sends.rs`: role namespace, inventory, lifecycle, logs, message acknowledgements and per-host holds | 2, 3 | Fake-link runner/activation tests disconnect after launch and delivery, reconnect and find exactly one job/message; stale generation cannot complete replacement; prevents duplicate work and false delivery |
| 4, last part (t-3254). Start a placed role on its machine | `src/config/`, `src/store/`, `src/activations/`, `src/service/`, `src/worker/`, `yard.example.toml`: per-host account mapping, routes and relay in the ordinary start path, one gate value | 3 and the rest of 4 | Fake-link service tests start one job on the target, accept its `yard` command, and find the same job with a working relay after a link loss and a restart; a start without an agreed route is held; prevents a role running on the wrong machine or cut off from yardd |
| 5. Target preflight and limits | `src/cli/doctor.rs`, `src/config/`, `src/activations/`, `src/worker/tools.rs`, `src/service/`, `src/ports/job_runner/`: target checks and host-local slots | 4; t-1818 config/doctor work and the chosen tool's role support (t-1820, t-1822, t-1825 or t-1831 as applicable), plus harness activation-check work | Fake-account readiness tests refuse missing login/version pass on another host; aggregate-limit and host-slot tests prevent excess spend and builds on the wrong machine |
| 5, last part (t-3255, built). Target activation check | `src/activations/`, `src/ports/job_runner/`, `src/worker/runner/`, `docs/design/harness.md`: run the activation check in the role's account on the target and record its pass for that host, account, policy digest, tool and version | t-3254 | Fake-link tests: a pass recorded on one host does not start a role on another, and a failed check holds the start; prevents a session running where its tool was never checked |
| 6. Placement controls and visible states | `src/cli/`, `src/pages/`, `src/service/`, `app/` existing role/thread/System views, `docs/design/console-api.md`, `docs/design/app.md`, `docs/contracts.md`: commands, API and Mac/iPhone displays | 4, 5; read app instructions before implementation | In-memory API/command tests enforce owner/admin move, pending stop and lost-host fencing; app fixture tests show intended versus actual host and pending message; prevents false running/delivery claims |
| 6, last part (t-3256, built). App controls | `app/` role and thread views, `docs/design/app.md`: set a default or an override and move a role from the Mac and iPhone app | the rest of 6; read app instructions before implementation | App fixture tests show a move as pending until its stop is confirmed; prevents a false claim that a role moved |
| 7. Opt-in integration and operator guide (t-2838); lifts the gate | `deploy/INSTALL.md`, `docs/journeys.md`, `docs/journey-tests.md`, targeted `tests/` coverage and harness fixtures; removed the gate value t-3254 added | 6, t-3254, the target activation check and the app controls; owner-approved test-machine accounts and logins | One opt-in two-machine journey: start, post, disconnect/reconnect, stop, move fresh, retain board memory and old files; verify existing local role unchanged. Proves the joined path without migrating production roles |

Ticket 7 lifted the gate, when the tickets before it and Claude's role support had landed.
The owner's machine/account provisioning and login remain manual; this design authorizes no production rollout by itself.
