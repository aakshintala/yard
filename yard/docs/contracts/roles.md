## Role placement records

The storage foundation in `design/role-machines.md` section 1 does not itself enable remote execution.
`[roles.<name>] host` defaults to `[service] host`.
An explicit host must be configured; a different machine is refused until the remaining role-machine tickets and the selected tool's role support land.
No additional account access is granted, and a role with no `hosts` list gets no fallback host.

- `role_defaults` keeps the administrator-configured default per role.
  Config reload updates defaults only; `role_placements` keeps each role/thread root's selected host and positive generation, initially 1.
  Post/topic aliases and Direct replies use their root, never a whole Direct conversation.
- Queueing snapshots the selected host/generation in `activation_placements` in the same transaction as the activation.
  Returning threads reuse their saved placement; non-thread work snapshots the current default.
  New work of a role with a `hosts` list is queued with no such row and gets it at its start ("Placing the new work of a role with a list" below).
  Migration keeps existing subjects and activations on the recorded local activation host.
- Store placement mutation gates require the resolved owner/admin actor, independently of identity-enforcement mode.
  A role cannot change its own default or override.
  The initial override gate refuses an already placed subject, which only a move changes (below).
  A default chosen by command outlives reloads and restarts until `[roles.<name>] host` itself changes: `role_defaults.configured` holds the config's last value.
- Before calling the runner, the engine records `role_routes`: job key, host, generation, account, runner identity (the local socket) and a content revision of that account mapping.
  A route, and the placement snapshot of a row that has one, cannot be updated; a finished move re-places queued rows.
  New launches refuse a changed account/runner or a saved nonlocal host rather than redirecting the job.
  Queued work whose saved host is not the current service host stays queued until that host is local again; it does not fail or retry, or reserve local parallel, ticket or session slots.
  Already-running jobs remain observable through their saved runner mark even when the service host, account or runner configuration changes.
  Route account/socket fields are internal, never public labels.
  Existing local shared-account roles remain supported.
  "Starting a placed role" below has another host's routes.

### Role machine reads

`machines` is additive; existing JSON envelopes and fields remain.
Role list/detail and `yard role list/show` separate `default_host`, saved `placements` and queued/running `active` activations.
A role with a `hosts` list has no one default: these reads and the thread reads give it a null `default_host` and the list as `hosts`, and the commands and `yard doctor` name the list.
`placements` includes only threads with queued/running work or a pending move, looked up from that current work through indexed reads, never by scanning historical placements.
An idle thread's saved override remains available in its thread read.
`yard role show <role> --host <host>` adds `on_host`, all that ties the role to that machine: `default`, `listed` (it is in the role's `hosts` list, and then no machine is the `default`), `sessions`, `helpers`, `threads` (idle ones included), `moves` still pending and `lost` jobs not reconciled; `deploy/role-machine.py remove` refuses on any of them.
Host members use the running and per-role queued indexes, and status reads members once per host.
Human commands print placement, route and member words rather than JSON; session machine words are omitted entirely for job readers.
Thread reads separately report the default, saved override, selected host/generation and active sessions.

An activation's `machines` contains `selected_host`, `generation`, `actual_host`, `actual_generation`, `account_label`, `state`, `blocking_reason`, `delivery_state`, `deliveries` and `last_seen`.
Missing legacy snapshots stay null.
A bound route alone is not running: actual fields require a recorded start.
Ended rows retain their immutable route, never today's default.
Labels say `role account` or `legacy shared account`, never the account name or socket.
Session and log reads use the same immutable projection, but an author-side job reader receives null machine metadata (including both host fields), with empty deliveries, in JSON and human command output.
Thread activity and Needs you summaries carry per-role machine state; Activity post rows carry their thread's selections and sessions.
Failed-twice alerts name the execution machine, including work appended to an existing alert.
Helpers use their own explicit host before an inherited parent route, and have no actual host until a handle is recorded.

Queued remote work whose machine is not connected says `waiting for machine`, with no fallback, and with its machine connected says `queued`, unless a recorded preflight/tool/login hold already supplies a more specific blocking reason: that row says `blocked` and retains the recorded reason.
A pending move blocks queued work; a requested stop remains `stop pending` until confirmed.
A disconnected remote running session says `unknown`.
Pending sends remain pending; an unresolved in-flight send says `uncertain`, not delivered.
Host startup holds are independent, with the host-specific resume command as remedy.
System and status expose `role_members`, `role_hold`, `role_readiness` and the runtime host `last_seen` acknowledgement.
Both also have `role_machines`, one entry per role, with its default machine or, for a role with a list, a null default and the list; `yard status` prints a line for each role with a list and none for the others.
Status also gives each host `claude_sign_in`: `{made, days}` of the sign-in its roles share, or null.
Historical projection `last_seen` is null when no heartbeat is available; connectivity never proves harness readiness.
`yard doctor --role <role> --host <host>` reports runtime connectivity/holds and configured account labels, explicitly marking unverified readiness unknown.

### Whether a machine can take a role session

`activations::host_fit::refusals` gives every reason a host cannot take a new role session now, and none when it can.
`dispatcher::role_host_now` reads the live part, and the store the rest:

- It is not connected. `[service] host` always counts as connected, since `yardd` runs its roles without a worker.
- Its worker has sent no reading since it registered, or its latest reading is past its memory limit. Its disk and CPU limits do not count.
- It has a startup hold.
- It runs as many role sessions as its `[hosts.<name>] role_sessions`, or more. `Store::role_sessions_on` counts running activations by their saved route, those on an unreachable machine or with an unconfirmed stop included; queued work and helpers are not counted.
- The role's tool is held there, in the words of the start's own tool check. This is asked only when nothing above refuses the host, since asking may start a check on it. The caller passes the question, and it must be about that host.

Only the placing of new work from a list calls it: a role without a list, and a thread that has its machine, start as they did.

### Placing the new work of a role with a list

`[roles.<name>] hosts` is the list and `needs` the system each machine must report (`design/role-machines.md`, section 1, "A list of machines").

- A queued activation with no `activation_placements` row has no machine yet.
  Reads give it a null `selected_host` and the state `queued`, or `blocked` with its reason.
- At its start, `activations::pick_host` goes through the list in order and takes the first host that meets `needs` and has no refusal above.
  The tool is asked about under a key made of the job's and the host's (`<job key>-on-<host in hex>`), so a question about a host binds no route for the job itself; the other machine is asked under a key no job has.
- `Store::place_waiting` saves the choice, and for a thread its `role_placements` row, in one transaction before the launch.
  Another run placed on the same thread first decides the machine.
- With no host, `activations.held` says `waits for a machine: <host>: <reason>, <reason>; <host>: ...`, and each tick asks again.
- Waiting work reserves none of `max_parallel`, its ticket's place or a session slot; the work of its own subject keeps its order.
  `max_parallel` and `max_tokens_per_day` count the role on all machines together.
- A retry that belongs to no thread is new work: on another machine than the run before it, it starts a fresh conversation.
- The failed-starts alert of a role with a list speaks of the role as held only when every listed host is.
- `Store::set_role_host` refuses a role with a list; the gates for a thread's placement and a move refuse a host outside it.

### Moving a waiting thread off a machine that is down

`design/role-machines.md`, section 5, "A machine that stays down", has the rules; only a role with a `hosts` list is concerned.

- `dispatcher::hosts::role_host_now` gives `down_since`, from when a host counts as down: the latest of its worker's drop, the start of `yardd`, the end of the last deploy, and ten minutes after a restart asked of the worker.
  During a deploy it is now.
- Before it starts anything, each tick of the engine runs `activations::lost_host` over the hosts down for `[service] role_move_after_minutes`.
- `Store::host_threads` says of each thread whether it is free to leave, may still run there, or was placed by hand.
  `Store::move_off_down_host` reads that again in the transaction that moves it, and changes nothing when it differs.
- The move is a `role_moves` row of `yardd`, written as `done`, with the same new generation, fresh conversation and re-placed queued rows as a person's move.
- `role_hand_placements` holds the threads whose machine a person chose: by `yard role host --subject`, or by a move that finished or was abandoned.
  Its migration adds every thread placed before it, since nothing tells an older `yard role host --subject` from a machine `yardd` chose.
- The other host is picked by the rules for new work, except that `Store::role_sessions_due_on`, the subjects placed there that wait to start, counts against its `role_sessions` too.
- With no other host that fits, `activations.held` says `waits for a machine: <host> is down; no other can take it: <host>: <reason>; ...`.
- The alert `role-lost:<host>` is described in [board.md](board.md), Role alerts.

### Placement commands and moves

Each needs the owner or admin under every `enforce` value; the store checks the actor again.
A host other than `[service] host` is accepted only when the role has an account mapping for it, `[identity] enforce = "on"`, and the role's model runs on a tool that passes its job's environment to its commands.
Otherwise config load, placement and route binding refuse it with the first of these reasons, and no other host is chosen:

- `role <name> has no account mapping for host <host>`
- `role <name> cannot run on host <host> while identity enforcement is off`
- `role <name> cannot run on host <host>: model "<model>" runs on <tool>, which does not pass its job's environment to its commands`


- `yard role host <role> <host>` sets the default for threads with no saved placement.
  With `--subject topic:<root>` it places that one thread, and is refused once the thread has a placement.
- `yard role move <role> --subject topic:<root> --host <host>` changes nothing without `--confirm`: it fails with what the move would do.
  Before that it refuses a remote target, a target held after startup failures, a thread with no placement and one already there.
  `--abandon-lost` writes the old machine off; it is refused for the service's own machine.
- `role_moves` keeps each request: `pending`, `done` or `abandoned`, at most one pending per role and thread.
  `requested_by` is `yardd` for the moves it makes itself (above).
  Asking again answers where it is, and may name another target.
  A pending move holds the thread's queued rows.
  The tick stops the running activation with its helpers, then the thread's kept plain helpers, and changes the placement only when every stop is confirmed (an accepted stop of a job that still runs is not); an unconfirmed stop is tried again each tick.
  `role_move_stops` marks the activations only a move asked to stop: ending one leaves its slot and edit helpers, their tokens and their commitments, and the tick records their end.
  A person's later stop or restart removes the mark.
  The runner's reason goes to yardd's log and `last_error`, never to a command or the console.
- A finished move raises the generation, resets the conversation, re-places queued rows and writes an event on the thread.
  Slot and edit helpers stay with their machine and are listed in the confirmation.
- An abandoned machine's activations and plain helpers end in the store at once, their tokens and the relay grants of the old generation are refused, and the thread's event warns that the old code might still run.
  `role_lost_jobs` keeps their job keys: each tick tries to stop them until each is confirmed ended, and a late result adds log and usage to the ended row and nothing else.
- `yard activation resume --host <host>` clears one host's startup hold.
  `activation start` prints the saved host, `activation stop` the route's.
- The console's `POST /api/roles/{name}/host` and `/move` call the same code (`design/console-api.md`, Write endpoints).

## Provisioned target role runners

The `[role.target]` boundary is opt-in; when absent, the local runner and shared-account paths remain in use.
"Placement commands and moves" below says when a remote placement is accepted.

- `deploy/provision-role.py` runs only as machine administrator, by hand or through `deploy/role-machine.py`.
  It creates a fresh `yard-role-<name>` account and private 0700 home/job/temp/session/clone/ worktree directories, never adopts an existing account, copies a login or installs a tool.
  Linux uses a distinct systemd unit; macOS installs a system LaunchDaemon with a hidden account and private group, not staff/admin.
- The root-owned mapping records role, uid/gid, home, socket and service peer uid.
  The runner checks its own uid/home/groups and protected config, and accepts only the configured service uid.
  Account checks try actual reads of protected owner homes, store, keys, worker tokens and other-role homes with the role's uid and a clean environment.
  Missing evidence, readable locations, sudo or shared directories fail the administrator's check.
  This is an OS boundary; unrelated world-readable files are not made secret.
- Target startup discards the inherited environment and sets only its mapped HOME/PATH before normal runtime setup.
  No owner home, Keychain, browser, connector or SSH-agent environment is copied.
  An unavailable desktop or Keychain login is not permission to run in the owner's account.
- `role_launch` carries `id`, `key`, stable `role`, `policy_digest`, `order` and optional activation `token`.
  Only activation/plain-helper keys under `t-0` are accepted.
  Ordinary `launch`, lane/git/cache and unscoped calls are refused by a target runner.
  The lifecycle routing and the CLI relay are described below.
- A target runner answers `tool_check` (`harness`, `program`, `version`, `run`) for its route's key with a `TargetCheck` (t-3255): `unset`, `running`, or `ended` with a `failure` or the `report` the check printed.
  It runs `activation_check` from its own `[role.target]` with `<tool> --program <file>` added; yardd never sends a command line.
  `run` is yardd's name for one attempt: the policy digest, the version and the time of the last recorded result.
  The runner starts an attempt at most once, and none while another check of the tool runs, so asking again after a lost link or a restart of either side finds the same one.
  Its record is `tool-check/<tool>.run` in the runner's state folder, beside the report, the log and a file the check holds locked while it lives.
  It kills a check after an hour.
  yardd asks only when a check is due, and records nothing when the runner cannot be asked.
- A target runner answers `tool` for its route's key.
  `JobRunner::target_tool(key, harness, program)` returns none for a local job; for a placed one it returns the route's host, account and policy digest with the runner's `ToolReport` (installed, login, and `version`: the first line of `--version`, absent when it cannot be read).
  For Claude Code the report also has `sign_in_made`, the day the sign-in the machine's roles share was made, when there is one; the token is never in it (role-machines.md section 4).
  A failure to ask is an error, never a fallback to yardd's own tools.
  Activation start holds on it, and on `login_unread`: the tool has a login status command that could not start or did not finish.
  A tool with no such command reports neither.
- A placed role session's `yard slot take`, `waited` and `free` are accepted only under its route-bound token, for its own route key, on its route's host (role-machines.md section 8).
  Its job environment holds `YARD_SLOT_JOB`, which `yard slot run` reads when `YARD_JOB` is unset.
  Its `free` is a live command, not the retired helper's cleanup grant.
- A separate root provisioner installs immutable bundles under the protected policy root, in `<digest>/settings.json` and `<digest>/system.md`.
  Digest is lowercase SHA-256 of each file's u64 big-endian byte length then bytes, settings first.
  The runner requires root-owned, non-group/world-writable, non-symlink files and ancestors and checks the bytes against the ordered digest at launch.
  It replaces caller-supplied inline policy/paths with those protected files.
  Policy updates add a bundle; they never overwrite one a job may still read.

## Route-bound role CLI relay

The transport and grant follow `design/role-machines.md` section 3; relays open before a remote launch and again after a lost link.
Legacy local and shared-account launches do not use them.

- A relay token uses the existing token table with `scope.relay` containing the immutable role, activation, job key, host, placement generation, account uid, account, runner and mapping revision.
  `bind_uid` remains set.
  Neither direct Unix-socket nor TCP bearer authentication accepts this scope, even with enforcement off.
  Relay issuance/use requires enforcement on, a matching live job, persisted placement/route and unchanged administrator account mapping.
  Stop revokes activation relay tokens immediately; helpers have separate job-bound tokens, with kept helpers independent of their parent's lifetime.
  A changed placement generation or mapping invalidates the old grant; a new token cannot renew a different route.
  The existing slot-guard cleanup exception also applies on the attested relay: a retired helper token may only free that helper's own slots, with enforcement on and the same live registered host link, uid and unchanged route/mapping.
  It grants no reads, takes or other commands.
  Direct transports never accept this exception for relay scope.
- `open_role_relay {id, route}` is a trusted service call, answered with the existing `reply` envelope containing `{url: "unix://<absolute socket>"}`.
  On the worker, the role selects only its protected administrator mapping installed by the provisioner; its socket, uid and service uid must match.
  The root-owned 0640 mapping is readable by the service peer's primary group, never writable by it or the role.
  Setup ignores unrelated runner `ended` notifications until the matching reply/error; these are not lane completions.
  The runner accepts only its provisioned role/account and creates a 0600 job-specific socket inside its private state directory.
  The kernel peer uid must match before any CLI bytes are read.
  Every launch by a target runner receives its relay's URL instead of yardd's local socket URL.
  The socket's path depends only on the job key: opening a relay again on a newer link replaces the old one at the same URL.
  A relay closes ten minutes after its job ended or was stopped, or after it was opened when no job was ever launched under its key.
- A placed role session's slot hold names no repo.
  Its runner sets `YARD_SLOT_GUARDS` on the session to the runner's own state folder, and `yard slot run` records its guard in `.guards` there, whatever folder it is run from; without that variable it runs nothing.
  The worker's guard listing never names it.
  While the hold is claimed, the gate asks the role's account runner, with a `cache` guards listing sent as a lifecycle call on the job's saved route: a listed guard keeps the hold, one not listed gives it back, and no answer keeps it.
  The worker heartbeat drops no such hold.
  At its deadline the expiry is recorded and the slot freed without a call to the worker, which cannot reach the role's processes; the guard ends its own command.
  Neither account writes in the other's folders.
- `role_command {id, command: {route, peer_uid, request}}` goes from account runner through the worker's current authenticated link.
  `request` is one existing CLI JSON frame, at most `server::MAX_REQUEST` bytes (1 MiB), including stdin for bounded uploads.
  Debug output redacts the frame.
  Only the live, registered connection for the route's host can authenticate it; a remote uid is never passed to local admin/uid resolution.
  Normal command authorization and caller/activation attribution still apply.
  `role_command_reply {id, response}` returns the existing CLI response frame, including waits.
  A full worker pending-call table answers the CLI with a busy error, never consumes a command without completing it.
- Outstanding calls are bound to the exact connection, not an unsent queue.
  Link loss or worker restart closes the runner connection and CLI socket; no mutating request is replayed after reconnect.
  Revocation prevents future commands, not proof of process death.
  Neither socket is a shell or a general proxy, and no session receives the worker credential.

## Starting a placed role

The relay and lifecycle transport join the ordinary start path (`design/role-machines.md`, section 2, "As built").

- `[roles.<name>.machines.<host>]` in `yard.toml` holds `account`, `uid`, `runner` and `policy_digest`, all required, for each other host.
  Only the administrator writes it.
  Config is refused for a uid of 0, a runner path that is not absolute or a digest that is not 64 lowercase hex digits.
  A role without a mapping for its placement's host is held there.
  The service's own host still takes `account` and `runner` of `[roles.<name>]`.
  A reload that changes `account`, `uid` or `runner` there, or drops the table, is refused while a session or plain helper of the role runs on that host; `policy_digest` alone may change.
- `RoleRouter.remote` answers for one key when asked: the saved route, else the mapping for the placement's host, else an error.
  `None` means a job of yardd's own machine.
  A launch mark on disk is read first, so a started job's route never changes.
- `JobRunner::open_relay(key)` opens the relay of a job on another machine and does nothing for a local one.
  Activation start calls it after the tool check and before the route is saved, the token is issued and the job is launched; a failure holds the run with the reason.
  While the session runs, each tick calls it again, so a lost link or a restart is repaired at the next tick.
- The session's token is issued by `issue_relay_token` against the saved route, in place of the local uid-bound token.
- A helper without `--slot` of a placed activation goes by the same mapping, on a route and relay of its own.
  Its relay is opened before launch, and a failure fails the helper with the reason.
  Its token, of kind helper, is issued by `issue_relay_token` for its own job, so it runs with `YARD_TOKEN` and `YARD_JOB`.
  With no `--cwd` the order's worktree is empty and the target's runner uses the account's `session` folder.
  Each poll of a running helper opens its relay again, for a kept one also after its activation ended.
- `RemoteRoles` in the store is the one gate that config load, placement and route binding ask.
  Real config always loads it off; only a test build can make the value that is on.
  t-2838 removes it.

## Route-bound role lifecycle transport

The lifecycle transport follows `design/role-machines.md` sections 2 and 5.
The role router accepts saved remote routes, which the service supplies as "Starting a placed role" above says.
Local marks without a remote route retain their existing direct socket/shared-account behaviour.

- `role_call {id, route, call}` is a separate worker namespace.
  `route` uses the immutable relay route shape; the nested call must name that same role job key.
  Only `role_launch`, `role_inventory`, `find`, `result`, `tokens`, `session`, `hub_answers`, `stop_session`, `send`, bounded `fetch`, `events` and `cancel` are accepted.
  Nested wrappers, lane keys, git and unscoped inventory are refused.
  Cancellation kind must match the job key.
- The worker requires its own host and the protected administrator mapping, checks the role runner's peer uid, and forwards only to that socket, never its lane runner.
  A worker-process route fence survives host-link reconnects and refuses another route for an accepted key.
  It binds only after a successful account-runner response, so a refused stale route cannot poison the worker after restart; the runner below keeps its fence across process restarts.
  Interleaved `ended` notifications are not lane completions.
  Replies retain the outer call id.
  Calls close their account-runner connection when that worker link is lost or replaced; no automatic host fallback is permitted.
- Before dispatching a routed call, the provisioned account runner checks its role/account/uid/socket and durably binds the entire route under the job key.
  Identical retries survive runner restart; another host, generation or mapping for that key is refused.
  Unwrapped lifecycle calls cannot access a bound job.
  Launch uses the existing key-idempotent supervisor and protected policy digest checks, not ordinary lane `launch`.
- The service-side launch mark stores the remote route and policy digest before launch.
  Later lifecycle calls use that mark rather than changed defaults.
  A missing host link returns `HostDown`, never a local job or a delivery ack.
  Resume requires the original host, role, account, runner, uid, mapping revision and generation; both local-to-remote and remote-to-local transfers are refused.
- Remote sends first validate the saved route with a routed `find`.
  The trusted worker, not the role account runner, posts to the supervisor socket derived from the protected mapping and checked key.
  The supervisor still accepts only the service uid, never the role's own uid.
  Sends return only its explicit `sent`, `held` or `ended` acknowledgement.
  Under `role_call`, `send.text` is a JSON-encoded `[delivery_id, text]` envelope; the positive delivery ID is the store send row ID, scoped to the immutable job key.
  Unidentified remote sends are refused.
  Lane and local socket send framing is unchanged.
  Worker receipts under `role-deliveries/<job-key>/` durably bind the full route and exact text in `<delivery-id>.json` before any supervisor post; the service link is checked before creating that claim, not between the claim and its post.
  A claimed send completes the post even if the service link drops or is replaced.
  `<delivery-id>.ack` is atomically published and synced before the service reply.
  Another message or route for an existing ID is refused.
  Retries return the saved acknowledgement without a second post.
  An unfinished claim returns uncertainty, never `ended` or permission to repost.
  A missing supervisor before any post gives a durable `ended` receipt.
  The control RPC deadline does not limit this acknowledgement wait: turns and tool calls may run longer.
  Losing/replacing the service link does not cancel an already posted send's acknowledgement collection; its receipt remains recoverable after reconnect or worker restart.
  A requested worker restart interrupts the acknowledgement wait so an unbounded model turn cannot hold the restart drain; without a receipt the delivery remains uncertain.
  A worker crash without a receipt likewise leaves the send pending/uncertain, not automatically replayed.
  yardd retains the existing `sending` marker across a lost reply only for remote role deliveries with a saved route and reconciles even after job completion; stale-send cleanup and activation end cannot turn that unknown outcome into `ended` and rearm it.
  Lane and local activation sends still clear `sending` on `HostDown`; completion answers them `ended`, leaving undelivered notes for the next author-side brief.
  Public delivery stays pending until a receipt is available; richer machine/uncertainty labels remain ticket 6 work.
- Reconnect inventory is route-scoped.
  `role_inventory {id, key}` is nested in `role_call` and returns one `JobEntry` or null; it cannot enumerate another route or the lane runner.
  The service recovers each known job from its durable launch mark, including after a lost launch reply.
  A missing host/runner is an error, never a null inventory or permission to start a replacement.
  Repeated start finds the existing key before launch.
  Results, usage and bounded log files are fetched over that same route; disconnected running rows keep their reservations and stop requests remain pending until termination is acknowledged and the result can be read.
- Completion checks the immutable activation snapshot against the current role/thread placement.
  An old generation's log and usage stay on its own historical activation, ended as stopped; it cannot settle owner messages, update the conversation, retry the subject or complete a replacement.
- Startup failure streaks and holds are keyed by execution host in `activation_hosts`, migrated from the former singleton.
  Only known-zero failed starts advance that host's streak.
  Queued work on another host is not held, and running work is still reconciled.
  Existing explicit resume, successful reload and service restart clear the holds; `yard activation resume --host` clears one.
- CLI relay installation/reinstallation remains outstanding.
