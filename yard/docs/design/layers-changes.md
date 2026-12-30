# Twenty wide changes, read

The evidence for the table in [layers.md](layers.md), section 2: why each of
the 20 most recent wide changes touched three or more parts. Each entry names
the functions in that change's diff that decided its class. Paths are under
`yard/src/`; tests are left out.

To see one again, find its commit and read the diff without context:

```sh
git log a911f22ff9c6 --format=%h --grep='(#4913)' -1
git show -U0 <commit> -- yard/src yard/values
```

How a class was chosen:

- **One rule in several places:** the diff writes the same condition, or the
  same way of working out an answer, in more than one file.
- **A type passed through:** most files gain a method that only calls the same
  method on something else.
- **Wiring:** each file gains its own different line for one new thing: an
  argument, a match arm, a row, a handler.
- **Really wide:** the files gain different behaviour that no single owner
  could have held, or code only moves.

## One rule in several places

**#4916 keep the ticket's state, move its readers.** Before it, about 30
callers each read a ticket's whole history and folded it
(`Facts::fold(&self.events(ticket)?)`) or walked it for one event. They sit in
13 files of `conductor/drive/`, 15 of `dispatcher/`, and in the console's
ticket, topic and phase reads; the console had two copies of the same fallback
for an unreadable event (`console/tickets.rs`, `console/topics/show.rs`). The
diff replaces them with a few store reads: `recorded_facts`, `facts_at_head`,
`lenient`, `lane_records` and `events_named`. It also adds `yard state
check|rebuild` and a check at deploy, which are wiring and a new step.

**#4914 a placed role's build keeps its slot.** "A slot hold with no repo
belongs to a role's session" is `hold.repo.is_empty()`, tested apart in
`service/daemon.rs`, `service/dead_holds.rs` and `service/slot/expire.rs`
(`guards_of`); the CLI picks the guard's folder by role once more
(`cli/slot_run/guard.rs`, `guard_root`). The other files carry
the guard folder to the machine (`ports/job_runner/role.rs`,
`worker/runner/role/target.rs`, `worker/protocol/lifecycle.rs`), a real need of
its own.

**#4907 `access_only` on a repo.** The diff writes
`config.repos.get(..).is_some_and(|repo| repo.access_only)`, or a loop filter
on the field, at the callers in the dispatcher, conductor, CLI and service. The
store asks through `repo_access_only` (`settings/opening.rs`) in seven files.
`service/pass.rs` makes the text `": access_only"` and `service/gate/gated.rs`
finds the case again with `ends_with`. No caller does anything the others could
not have been told.

**#4888 ticket comments go to the ticket's thread.** "A comment thread belongs
to its ticket" is added twice: `thread_of` in `activations/wake_model.rs` and
`comment_thread` in `store/thread_moves.rs`. The third file,
`service/console/comments.rs` (`write`), gains fields that the normal post path
already filled.

## A type passed through

**#4913 rerun named failures on another machine.** `rerun_check` and its
`CheckRerun` are added to `JobRunner` and passed on by `PlacedRouter`,
`ReviewRouter`, `RoleRouter` and `FreshJobs`. What decides is in two places:
`service/check_machines/evidence.rs` (`remember`, `rerun`, `restore_wait`) and
`service/gate/gated.rs` (`start_here`). The live and remote forms do the work.

**#4899 role machines check their tools.** `target_tool` and `TargetTool` are
passed on by the placed and role routers so that one caller,
`activations/tool_check.rs` (`target_holds`), can ask. The far end is
`worker/runner/tool.rs`. The change also adds `Holder::Role` to the slot code
and the worker's protocol.

**#4886 confirm messages to a remote role.** `send_durable` is added to
`JobRunner` with a default, then passed on in `ports/job_runner/{placed,remote,role}.rs`,
`service/mod.rs`, `service/live_lanes.rs` and `service/pass.rs`. One caller uses
it (`deliver_durable_job` in `sends.rs`) and one place does it
(`worker/calls/lifecycle/delivery.rs`, `deliver`).

## Wiring

**#4925 show where a role runs and what holds it.** The new commands are listed
in `cli/args.rs`, `cli.rs`, `cli/execute.rs`, `service/authz.rs`,
`service/server/checks.rs` and `service/server/deploy_gate.rs`. The answer comes
from one new file, `store/role_reads.rs` (`role_machines`, `activation_read`,
`session_machines`), which each screen then calls. One sentence is repeated: that
remote placement is off, in the console, the status and the doctor.

**#4911 move a role between machines.** `role host`, `role move` and
`activation resume --host` go through the CLI's lists, `service/authz.rs`,
`service/server/{checks,deploy_gate}.rs` and the console's own list of writes
(`Target::RoleHost`, `Target::RoleMove`). The feature is in
`store/role_moves.rs` and `activations/moves.rs`.

**#4873 ask the owner before an outside post.** `Command::Outside` gets an arm
in `cli.rs`, `cli/{command,execute}.rs`, `service/authz.rs` and
`service/server/{checks,deploy_gate}.rs`; its work is in `store/outside.rs`.
Inside the store there is a repeated test too: seven other files ask
`outside_question` or `outside_silent`.

**#4870 take tickets out of channels.** Removing `--work` takes one line or
function out of each layer: `cli/command_forms.rs`, the argument structs in
`cli/ticket_args.rs`, `ticket_command` in `cli/tickets.rs`, `group` in the
console, and `set_ticket_work` and `work_for_ticket` in `store/works.rs`. No
condition is repeated.

**#4856 hold a tool's roles until it is checked.** One check
(`activations/tool_check.rs`) needs a config key (`config/hosts.rs`), rows
(`store/tool_checks.rs`), a call in `tick` and in `start`, a kept reason on the
activation (`hold_activation`) and a line in `yard activation`
(`cli/activation.rs`). Each piece is different. Where a role may be held is
itself spread (layers.md, 4.4), and this change adds one more place.

## Really wide

**#4919 post approved GitHub drafts.** New behaviour in each part:
`service/outside.rs` sends the post and reads GitHub's answer (`deliver`,
`sweep`, `recover`); `store/outside.rs` makes sure it is tried once
(`outside_claim`, `outside_finish`); config gains an optional key, and the
doctor checks it.

**#4828 checks run on check machines.** A new kind of machine:
`service/check_machines.rs` starts, stops, reads and settles a run;
`store/check_machines.rs` keeps its start, result and bill;
`conductor/drive/run_job.rs` retries a lost one. A smaller part is
passing-through: two new git questions go through three files of `ports/git/`
and two of `worker/`.

**#4840 role sessions reach the session log.** A new reader,
`dispatcher/role_logs.rs` (`keep_role_logs`, `pull`), a new state for a log
that is whole (`store/session_log_complete.rs`), an alert for one that is
missing, and a way to read a role's events on its machine
(`ports/job_runner/role.rs`, `marked_events`).

**#4874 settle role sessions after a lost link.** The hold on a role becomes a
hold for one machine (`store/activation_host.rs`, `activations_held_on`), and
the worker can be asked which roles it still runs (`RoleInventory` in
`worker/protocol.rs`), so a lost session can be told from a running one.

### Moves

For these the test was mechanical: which removed lines of code come back as
added lines elsewhere, ignoring `pub` and indentation, over all of `yard/`
except test files.

| Change | Removed lines | Of them imports | Come back unchanged |
|---|---:|---:|---:|
| #4901 | 401 | 208 | 101 |
| #4893 | 518 | 12 | 489 |
| #4887 | 315 | 8 | 230 |
| #4877 | 295 | 15 | 82 |

**#4901 cut the store's effect edges.** Mostly import paths, from
`crate::types`, `conductor` and `ports` to `crate::values`. The functions that
move keep their names: `hash`, `own_uid`, `free_bytes`, `transcript_bytes`,
`model_id`, `environment_hints`. The other changed lines are mostly signatures
that name a type by its new path.

**#4893 lower shared text helpers.** `plain`, `cut`, `when`, the check report
helpers, `park_reason` and the scans go to `yard/values`; old names are
re-exported.

**#4887 lower admission rules.** `standing`, `takes_lane` and `parked` go to
`store/admission.rs`, their types and history helpers to `yard/values`.

**#4877 move the configured opening.** Not a plain move. `open_configured`,
`split_lines`, `split_pending` and `end_job_with_form` go from the store to
`settings/opening.rs`, and the store takes small inputs (`RoleMapping`,
`SplitLimit`) instead of `Config`. It counts as a move because it cuts one edge
for the crates and changes no behaviour.
