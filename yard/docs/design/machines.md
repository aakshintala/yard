# Design: how yard uses a rented machine

Status: renting a lane host is built and on, and tested with the fakes only: no real account has been used and no setup script has run on a real rented machine yet (section 7, ticket 13).
The four host commands, their owner questions and the record of each yes are for the chief of staff and admin only and never over the network (`src/service/machines/asks.rs`).
The pass over rented machines (`src/service/machines/pass.rs`) makes the machine a yes paid for, sets it up, keeps its state and deadline, counts its cost, stops it at its limit, puts it to sleep, wakes it and takes it through leaving.
A deploy leaves an asleep host out, and the host is updated once it wakes (section 3, "When it wakes").
The dispatcher places tickets on a rented host as on any other once it is set up, and none on one that is leaving.
`yard doctor` checks a rented setup (section 5), and INSTALL.md section 9, "A rented lane host", is the guide for a person.
The System API and app show rented-host state, spending and disk retention, using the stored count without contacting the rental service.
The `Rental` port and fake cover check-machine operations and lane-host deletion; `PrivateNetwork`, its fake and the Tailscale adapter provide join keys, lookup and tag-checked removal, with shared redaction in `src/ports/redact.rs`.
The boat.dev adapter implements confirmed deletion and the lane-host port operations.
Check machines are built and off by default (Check machines, below).

Someone with only a laptop can rent a machine from a service such as boat.dev and have yard use it as a lane host.
This document says what yard asks of such a service, how a rented machine joins, sleeps, wakes and leaves, and what it may cost.

What is settled:

- A rented machine stays.
  It keeps its disk between tickets and is stopped when idle.
  There is no fresh machine per ticket.
- boat.dev is the first service.
  Fly.io Sprites is checked on paper only.
  Modal, E2B and Daytona are out of 1.0.
- A service is compiled into yard's own code.
  Nothing is loaded at run time.
- The person has their own account with the service and pays it.
- One yes covers one machine, up to a monthly limit (section 4).
- A rented machine joins the person's private network, a tailnet today.
  Yard adds no TLS, tunnel or public address for it (D-1781-1).
- A machine the person owns works as it does today, with no service involved.

Words used here:

| Word | Means |
|---|---|
| Service | A company that rents machines by an API: boat.dev, Fly.io Sprites |
| Rented host | A lane host whose machine a service runs. Its `[hosts.<name>]` has a `rented` table (section 5) |
| Machine | The service's object behind a rented host, with the service's own id |
| Asleep | Stopped because yard wanted it stopped. The disk is kept |
| Deadline | A time after which the service stops the machine by itself, whatever is running on it or connected to it, unless yard moves it later |
| The yes | The person's answer to the `spend` question for one machine |
| Adapter | The code that implements the operations for one service |

One rule decides most of what follows, as in code-hosts.md: **the service reports facts, and yard judges them.**
Whether a machine is idle, dead, over its limit or worth waking are yard's rules, written once.
No adapter answers any of them.

## Check machines

A check machine is a smaller rental: it has no yard worker, private network, Yard, GitHub or AI key.
It runs a listed repo's check when that check would wait for a build slot here (Sending a check, below).
Create uses a unique label, reads every page before sending, adopts the one match and refuses multiple matches.
The caller serializes creates for a label.
It sends an idempotency key and requires disk retention, no account environment and no monitoring.
There is no `machine_ops` table for check machines.

The port reads machine state and costs, starts, stops and sets an absolute deadline, runs commands synchronously or detached, polls and stops detached commands and reads files.
A missing answer to a command start does not mean the command failed to start.
Unknown service states stay unknown.
Deadlines are converted to the service's remaining seconds at the call; a repeated absolute deadline must not extend the machine's life.
The key is read from its file for each request and is not logged or returned in an error.
Check-machine pricing uses the service's current default rate and size multipliers; a missing rate stays missing.
Real-service behaviour and the trial's timings remain unverified by these local-server tests.

### Check-machine settings

```toml
[rentals.boat]
kind = "boat"
key_credential = "boat-key" # or key_path, relative to yard.toml

[check_machines]
enabled = false # true sends waiting checks
rental = "boat"
repos = ["example/widgets"]
machines = 1
size = "default"
monthly_limit_usd = 40.0
timeout_mins = 40
setup_script = "setup-check-machine.sh"
env = ["FIBER_CHECK_DISK_FLOORS=ci"]
need_free_gb = 32
```

Both tables are optional.
Rented lane hosts and check machines use the same `[rentals]` account settings and `Rental` port and adapter and may select the same account; a host's `monthly_limit_usd` and `[check_machines] monthly_limit_usd` are separate spending limits, not a shared budget.
The lane-host use is built (Status, above).
With no settings, checks stay local.
`enabled` defaults to false, `machines` to 1, `size` to `default`, and `timeout_mins` to 40.
`env` defaults to an empty list of `NAME=value` entries; it is added to the repo's `check_env` only on a check machine, never to a local check.
Names must be shell environment identifiers.
`need_free_gb` defaults to 32 decimal GB and must be nonzero; it is the prepare script's free-space argument.
For Fiber the intended machine-only value is `FIBER_CHECK_DISK_FLOORS=ci`; Fiber refuses other values with exit 2.
The script is optional and names a file beside `yard.toml`, not `prepare-check.sh`.
A rental uses exactly one nonempty `key_path` or file-name `key_credential`, and the key is not read at load.
Load refuses unknown keys or rental kinds, an unknown rental, an unlisted repo, a nonpositive or nonfinite limit, zero machines or timeout, an empty size, and an enabled configuration without a rental or limit.
Nothing is sent without a `setup_script`.

### Check-machine spending

`Store::reserve_check_machine` and `settle_check_machine` keep accounting in ticket events, with no new table.
A reservation is an immediate transaction: it checks a fresh rental limits result, the job key, the machine and the total before appending `check_machine.reserved`.
The payload is `{key, machine, head, base, max_seconds, hourly_dollars, dollars}`.
`check_machine.started` is `{key, machine_id, process}`, written once before the command is started, with no process, and once after.
The key is globally unique, normally the job key.
Repeating it never authorizes another command, including after settlement.
An unsettled machine cannot be reserved twice.
Missing, unreadable, nonfinite or fewer than two `vmHoursRemaining` refuses a reservation without writing one.

The caller supplies a bounded total lifetime and a known positive hourly price.
Their product reserves the most the run could cost, including setup, check, idle time and the last machine deadline after a service crash.
That is 30 minutes for boot and setup, `timeout_mins`, 5 idle minutes and a 15-minute deadline.
The budget counts all usage recorded this UTC calendar month and every unsettled reservation, including those from earlier months and other tickets.
Charges round up and the limit down to millionths of a dollar.
Invalid prices or amounts refuse rather than become zero.
Reservations do not expire on restart or at a month boundary.

Settlement appends `check_machine.usage` on the reservation's ticket: `{key, machine, seconds, paid_until_ms, dollars, result}`, with result `pass`, `failed`, `no_result` or `stopped`.
Setup and idle time count to the run that caused them: a run is billed from its reservation to its end plus the five idle minutes its machine is kept, nothing more when its machine was stopped at once, or fifteen when it could not be stopped.
`paid_until_ms` is when that addition ends.
A run that takes the machine before then does not pay for the time again, so a machine's time is billed once.
When the machine is then stopped before a time an earlier bill paid up to, settlement also appends a smaller usage event for that run, marked `correction`, which replaces its bill in the month's spend and in `yard ticket show`.
Only a settlement releases a reservation.
Repeating the identical settlement is harmless; another ticket, machine or changed bill is refused.
An actual overrun is recorded truthfully, not capped at the reservation.
Late bills count in the month recorded.
These events are never merge receipts.

### Sending a check

`Remote` in `src/service/check_machines.rs` sends checks; `Gated` asks it when a job finds every build slot taken.

**Which checks go.**
Only a listed repo's main check (`JobKind::Check`, no `spec.command`) goes, and only when the local launch returns `HeldBack::Full`: with a free local slot it runs there as always.
It stays local when the worktree has changes, when `git ls-remote` does not show that exact head at `refs/yard/wip/<branch>` (a workflow edit that cannot be saved, for example), when that head was sent before, when `check_env` has a bare entry that passes on the host's own value (other than the built-ins `PATH`, `HOME`, `USER`, `LANG`, `CARGO_HOME` and `RUSTUP_HOME`, which the machine sets itself), when no setup script, price or hours can be read, or when the month's limit is short.
Each machine runs one check, `machines` may be more than one, and all runs share the budget.
While every machine is taken the check waits in the local queue and asks again.

**What runs there.**
Yard writes the setup script, `prepare-check.sh` and `run-check.sh` to `/opt/yard-check` through standard input, records `check_machine.started`, and starts `run-check.sh` detached as root.
It sets the machine up when its setup script or repo differs from the last one, prepares lane's home from outside it, and runs the repo's `check` as `lane` with `check_env`, a machine-local `{slot_dir}`, `CARGO_TARGET_DIR` in the kept build directory, the machine-only `env` and the lane's `origin/main` as last fetched, not the merge base, as `origin/main`.
Lane's environment is made from nothing, and no lane token or key is in the command, the environment or the input.
The setup script's `<fiber-commit-sha>` is the `origin/main` commit of the run that sets the machine up, since no setting names one.

**What counts.**
The answer is the last line `run-check.sh` prints, as root, after every `lane` process has ended.
Only exit 0 with `# yard-check passed <sha>` for the head sent is a pass.
A pass is the check's receipt like a local one, for that head only.

**Every other end** (a failed check, no machine, failed setup, a short disk, a timeout, exit 75, an unreadable answer) ends the remote job as lost, not failed: no `check.failed`, no fix job and no host mark from the remote result.
The ticket goes back in the local queue with its first wait start kept, including across a restart, and that head is not sent again.
If the failed check's configured JUnit report names failed tests, the local check starts at the existing `start_rerun` path for those tests, then uses the ordinary base comparison and repair path.
Its result log contains both the remote output and the local rerun output; the raw logs remain available too.
A failure confined to the check machine, including a named build error that passes here, cannot fail the ticket.
Without named tests (including a missing or unreadable report), and for every no-result fallback, the whole check runs here.
After three no-results in a row nothing is sent for an hour, not even by a check already waiting for a machine, and the repo's role is told once.

**Fallback evidence.**
Before sending, `check_machine.wait` records `{key, head, began_ms}`, the first local slot wait, without keeping an active wait or a queue place while the machine runs.
Before a failed run is settled and its machine released, `check_machine.failure` records `{key, head, log, report}`; `report` is the configured JUnit XML or null.
These are evidence, never receipts.
Only a settled failure of the exact head supplies a local rerun.
The remote report is removed before its check, so a previous run cannot supply its names.
The local runner keeps the evidence in its immutable order and starts the usual rerun after obtaining its ordinary build slot and lane token.
Worker-launched checks carry the same inputs and return both logs through the ordinary check-log interface.

**Machines** are labelled `yard-check-1` and up, made on first use and made again when missing.
The deadline is never set more than fifteen minutes ahead, and is moved while a check runs, so with `yardd` gone a machine costs at most that tail.
After a check the deadline is set five minutes ahead: the next check moves it, or the service stops the machine.
A machine on which something may still be running is stopped at once.

**Restart and stop.**
The run lives in its events.
After a restart yard finds it by job key and goes on polling.
When `check_machine.started` has no process, the start's answer was lost: the run ends with no result, the machine is stopped, and nothing is started twice.
A stopped ticket or a new head ends the command.
`enabled = false` sends nothing new and lets a run under way finish.

**What is shown.**
On a machine the lane is running, not waiting: it has no queue place and no "waiting for" line.
`yard ticket show` lists each run with its head, machine, result, seconds and dollars.

Yard's own checks, builds and model jobs never go.

## Weak points

| Question | boat.dev | Fly.io Sprites |
|---|---|---|
| Can the machine join a tailnet? | Not documented. In its favour: a full virtual machine with its own kernel, root and systemd, and open outbound traffic | Not documented. Its own private network feature reaches Fly's network only |
| Does it rejoin after a stop? | Not documented. Changes under `/var` and enabled services are kept, and the network client keeps its identity there, so it should | Not documented. The disk is kept, so it should |
| Does the disk survive? | Yes, for at least 14 days after each stop | Yes. No time limit is documented |
| Does the address survive? | No, nor does the hostname | No |
| Do running processes survive? | No, after about 10 minutes. Enabled services start again | Not a cold stop. A suspend keeps them |

The links are in section 6.
The first row is the one that can end this: **if the boat.dev trial shows that a machine cannot join a tailnet, or does not rejoin after a stop, the work stops there and goes back to yard's role.**
No tunnel is designed in its place.

The other rows shape the design.
Yard never relies on a machine's address or on a process outliving a stop: a machine that starts is treated as one that rebooted.

## 1. The operations

A service is a port, `Rental`, in `src/ports/rental/`, with one adapter per service and a fake.
No method has a default body, so an adapter that lacks an operation does not compile.
Every call has a time limit, and every failure is one of these:

| Failure | Means | What yard does |
|---|---|---|
| `Refused` | The service answered no: bad size, no plan, no money, key not allowed | Does not repeat it. Tells the person the service's words |
| `Busy` | Not now: a stop is still running, a rate limit, no machine free. Carries a wait when the service gives one | Repeats after the wait |
| `Gone` | No machine with this id | Section 3, "Asleep, waking or dead" |
| `NoAnswer` | Timed out or cut off. The service may have done it | Reads first, then repeats, as below |

The pass waits at most 90 seconds for any call, also one its adapter never ends, and then reads it as `NoAnswer`.
Until that call ends, the machine's other calls read as `NoAnswer` at once, so its alert and its deadline are still kept.

**A lost answer.**
Before each call that changes something, yard writes a row to `machine_ops`: the operation, the machine, a random key and the time.
It writes the answer to the same row.
After a lost answer or a restart of `yardd`, an open row says what may have happened, and yard reads the machine's state before it sends anything again.
The answer to a `start` is written in one transaction with the fact that the machine ran, so a later stop is never read as a machine that never started.
One machine has one open row at a time.
The store enforces this with a partial unique index; the pass over lane hosts writes it for `start`, `stop`, `set_deadline` and `delete`, and setup writes it for `make`.

| Operation | Takes | Returns | Fails | Safe to repeat because |
|---|---|---|---|---|
| `make` | Host name, size, disk, the operation's random key, the first deadline | The machine's id and state | `Refused`, `Busy`, `NoAnswer` | The machine carries a label unique to this yard and host. Yard looks for the label before every send: one found is adopted. The random key also goes to a service that takes one. See "Two machines" below |
| `find` | The label | Every machine that carries it, with id and state | `NoAnswer` | It only reads |
| `start` | Id, deadline | The state | `Refused`, `Busy`, `Gone`, `NoAnswer` | It means "be up". Yard reads first and sends it only to a stopped machine. An answer of "already running" is success |
| `stop` | Id | The state, `stopping` or `stopped` | `Busy`, `Gone`, `NoAnswer`, and `Refused` when the service cannot save the disk | It means "be stopped". Stopping a stopped machine is success. Yard reads until it says `stopped` |
| `set_deadline` | Id, a time | The deadline now in force | `Refused`, `Gone`, `NoAnswer` | The same time sent twice gives the same deadline |
| `delete` | Id, the id again as confirmation | `deleting` or `gone` | `Refused`, `Gone`, `NoAnswer` | `Gone` is success. Yard reads until the machine is gone. An id is never used twice |
| `read` | Id | State, deadline, size, when it last started, and why it stopped where the service says | `Gone`, `NoAnswer` | It only reads |
| `cost` | Id, a month | Dollars so far, with the storage charged until then, absent when the service has no such figure | `NoAnswer` | It only reads |
| `price` | Size | Dollars for an hour of running at that size as the service states it now, absent when it states none; dollars a month stopped; the plan it needs | `NoAnswer` | It only reads |
| `run` | Id, a command, a user, bytes for its standard input, a time limit | Exit status and output | `Refused`, `Gone`, `NoAnswer` | Yard runs only setup steps this way, and each step checks whether it is already done (below) |

States are `starting`, `up`, `stopping`, `stopped`, `deleting`, `failed` and `unknown`.
A state the adapter does not know is `unknown`, never a guess.

An adapter also states fixed facts: how many days a stopped disk is kept, how far ahead a deadline may be at most, its size names, and how many times the base rate each size costs where the service prices that way.
`longest_deadline` asks the service how far ahead this account may set a deadline, which a free trial makes shorter.
How long a machine ran is yard's own clock: no running time is taken from a service, whose seconds may be weighted by size.

**Two machines.**
The random key guards against a second machine only as long as the service remembers it, 24 hours on boat.dev.
After that the label is the guard.
If `find` ever returns two, yard keeps the one whose id it recorded, or else the older, stops the other and asks the person whether to delete it.
The other gets a row of its own, named `<host>-extra-<its id>`, so its stop is recorded before it is sent and the question names it.
It never deletes one by itself.
While a second machine is still running, its hours are not in yard's own count; the service's figure for the month has them where there is one.

**The first deadline.**
It is the worker lease plus 10 minutes, or earlier where the month's money ends first.
The storage price and 10 minutes of running, for the wake that keeps the disk, are set aside from that money.
When less than 10 minutes of running are left, no machine is made.

### First-time setup

Setup is a list of steps run through `run`, each recorded when it passes.
Each step is a check and an action: yard runs the check, runs the action only if the check fails, and runs the check again.
So a lost answer or a restart costs one more check.
An action that can outlast the service's limit on one command (10 minutes on both services) runs as a systemd unit on the machine, and yard reads its end.

| Step | What it does | From INSTALL.md section 9 |
|---|---|---|
| 1 `users` | Makes `yard-worker`, `yard-lane` and `yard-clients`, their directories and the git identity; makes each folder under `/usr/local` that the installer checks root's and not writable by group or others, changing only those folders | Steps 3, 4 |
| 2 `binary` | Installs the update helper from yard's repo at `yardd`'s commit, then has the helper fetch `yardd`'s own build | Step 2 |
| 3 `network` | Joins the private network and checks the access rules (section 2) | New |
| 4 `token` | Puts the worker token in place (section 2) | Step 5 |
| 5 `services` | Writes `worker.toml`, installs and enables the `yard-runner` and `yard-worker` units, makes the runner follow the lane user's active systemd user service, and orders both after disk settlement | Steps 6, 9 |
| 6 `clones` | Clones the repos the host serves | Step 8 |
| 7 `toolchain` | Runs the person's own script for compilers and the like, as root, when the config names one, and again only when its text changes | Step 7 |
| 8 `logins` | Waits for the person to sign in to each model tool as `yard-lane` | Step 7 |
| 9 `check` | The manual checks of step 10, run by yard: the worker is connected, each login works, a build slot runs | Step 10 |

- A service may start a fresh image on wake and restore its files only after the first services have started.
  Nothing may rely on what boot read from `/etc` or `/var` before that restoration.
  The services step writes the runner's dependency on the lane user's user service, starts that service and checks it is active.
  In the boat.dev trial (t-3201), a full stop restored files through a temporary `ascii-lazyfs` disk while the real disk downloaded, then swapped in the real disk.
  A start from a full stop took 80 to 150 seconds; a stop under about ten minutes resumed from memory in about 30 seconds.
  A socket, or anything else tied to a file opened before the swap, must be opened after it: Fiber's hub otherwise leaves its socket on the retired mount and jobs cannot reach it.
  The services step writes a oneshot disk-settlement unit and makes both the lane user's service and the runner want and follow it.
  It checks once a second for `ascii-lazyfs` mounts at `/etc`, `/usr` or `/var/lib/yard*`, and lets services start after 480 seconds even if a mount remains, so the machine is not held indefinitely.
  The setup check verifies the unit and drop-ins, but does not require the oneshot to have run.
- Yard makes the units and files the same way for a rented host as INSTALL.md says for any other.
  The step scripts live in the repo and hold no secret.
- `yardd` carries the step scripts and the update helper's files in its own binary, so they are always those of its own commit, and sends them through `run`.
  Step 2 runs the helper's installer as the kind `rented`, which does not ask for the services that step 5 makes, and copies the first verified build into place itself, because the helper's own install restarts services that are not there yet.
- Step 8 is the person's.
  Yard never copies a model login from another machine.
  It gives the command that opens a terminal on the machine through the service, and stops the machine if nobody has signed in after an hour.
  The sign-in post names the machine's terminal command and each configured tool; when Fiber is configured it also says its provider extensions and running hub are needed.
  `yard host rent <name>` starts it again at that step, with a new hour.
  A model tool with no command that says whether it is signed in is named to the person and not checked.
  For those the person runs `touch ~/.yard-signed-in` as `yard-lane` once signed in, and the step waits for that file as it waits for a sign-in, within the same hour.
- Steps 6 and 7 are the ones that run as a unit, so a restart of `yardd` finds the unit still there and reads its end.
  When their check passes, yard still waits for a running unit to end and clears its result before moving on, so a later attempt can start a fresh unit.
  While waiting for sign-in, yard rechecks the toolchain script and reruns it if its text has changed.
  At the next start for work of a finished machine, yard rechecks its network, token and services, and its configured toolchain, before accepting jobs; the host stays reserved until those checks pass.
  It does not repeat the final worker, login or build-slot check, and a wake only to keep the disk skips the toolchain check.
  A script whose text has not changed is not run again.
- Setup rereads the machine before each step and stops if deletion or leaving has begun; recording a passed step also preserves a concurrent deletion.
  The pass drives both, one step at a time for each machine, so they never run at once: a yes to delete that lands during a step takes effect when that step returns.
- A step that fails three times stops the machine and tells the person which step and its last 20 error lines, with secrets redacted and each line limited in length.
  Clone and toolchain units have a one-hour runtime limit, so a hung command becomes a failed try.
  A half-made machine is never left running.
  Failures are counted from yard's own record, so a restart does not start the count again, but a stop does.
  A lost answer or a busy service is not a failure; a refusal by the service is not repeated, so it stops the machine at once.
- The host takes no ticket until step 9 passes.

## 2. Joining and leaving

A rented machine runs the same worker and runner as any lane host.
The worker connects out to `[service] worker_listen`, `yardd`'s address on the private network, over the plain connection worker.md section 1 describes.
Jobs reach `yardd`'s network API at `[client] url`; a rented host requires this setting even when `[console] listen` is set, and `yard doctor` names it when missing.
Nothing connects in to the machine, so neither it nor a laptop at home needs a public address.

### Secrets on their way in

The secrets that go to the machine are the join key, the worker token, and short-lived read-only GitHub tokens for steps 2 and 6.
A GitHub token reaches one repo: step 2 takes one for yard's own repo that reads its contents, actions and checks, and step 6 one for each repo that reads its contents alone.
All of them go the same way:

- `run` carries the secret as **standard input**, to a program that writes it to a file only its reader can open, prints nothing and takes only the file's path as an argument.
- A secret is never in a command's text, an environment variable, a label, the machine's name, a setup script or any setting given to `make`.
  Services show and keep all of those.
- Each secret is first written to a file under `/run`, which is memory, so it is never in the service's copy of the disk.
  The step that uses it removes that file, whether it passes or fails; only the worker token is then kept, in the worker's own file.
- The machine is made with the service's recording of commands and output turned off, where it has one, and with none of the account's own secrets put on it.
  An adapter whose service cannot keep standard input out of its records is not shipped.
- Yard's own log of a `run` holds the step's name and exit status, never the input.
  The output is passed through the redaction the GitHub port uses (`src/ports/github/redact.rs`, which moves to a shared place).

This keeps secrets out of the service's logs.
It does not hide them from the service: whoever runs the machine can read its disk, and the disk holds the worker token and the network identity.
Renting a machine means trusting the service that far, and the `spend` question says so.

### The join key

- Yard makes one key per join through the private network's API: used once, expires after 10 minutes, already approved, not ephemeral, and tagged `tag:yard-rented`.
  An ephemeral machine is dropped from the network within an hour of going offline, which would break every sleep ([ephemeral nodes](https://tailscale.com/docs/features/ephemeral-nodes)).
- The machine joins with `tailscale up --auth-key=file:<path> --shields-up`.
  `--shields-up` refuses every connection in.
- After a sleep the machine rejoins with the identity on its disk and needs no key.
  A tagged machine's identity does not expire by default ([auth keys](https://tailscale.com/docs/features/access-control/auth-keys)).
- If the identity is lost, yard runs step 3 again with a new key.
  That is inside the yes: it is the same machine.
  The old entry in the network is removed first.

The private network is a second small port, `PrivateNetwork`, in `src/ports/network/`: `join_key`, `find` and `remove`.
Tailscale is its one adapter.

### What the machine may reach

The network's rules let `tag:yard-rented` reach `yardd`'s worker port and its network API, and nothing else on the network.
The person adds them once:

```json
{
  "tagOwners": { "tag:yard-rented": ["autogroup:admin"] },
  "grants": [
    { "src": ["tag:yard-rented"], "dst": ["<yardd's address>"], "ip": ["tcp:7879", "tcp:443"] }
  ],
  "tests": [
    { "src": "tag:yard-rented",
      "accept": ["<yardd's address>:7879", "<yardd's address>:443"],
      "deny": ["<yardd's address>:22", "<another device>:22"] }
  ]
}
```

- Rules only add access, so a rule whose source is `*` must change to `autogroup:member`, the person's own devices.
  A network's first policy usually has one.
  Tailscale refuses to save a policy whose `tests` fail.
- Yard prints this text with the real addresses filled in.
  It does not edit the policy: a key that can do that can open the whole network.
- `yardd`'s host is named by address and not by a tag, because tagging a laptop changes whose device it is.
- Setup step 3 checks from the machine that both ports answer and that a port `yardd` does not use is blocked rather than refused.
  A refusal means the packet arrived, so the rules are open, and setup stops there with the text to add.
  Any other answer proves nothing, so it counts as a failure of the step and never as a pass.
- The rules cover the private network only.
  The machine still reaches the internet, which jobs need for models and packages.

### The worker token

- `yardd` issues the token itself for a rented host, in step 4, for `worker:<host>`, with the usual life of `worker_token_days`.
  The person's yes is what allows it, and the question names it.
  No role or person gains `yard token issue`; the row and its `audit` line name the yes, by the question it answered.
  A new token revokes every one the host held before, so a lost answer leaves one live token.
- While the machine is up the worker rotates its token as any worker does.
- A machine can sleep past its token's end, and an expired token cannot rotate.
  So at each start `yardd` looks at the token's row, and if it has under a day left it revokes it and runs step 4 again before it waits for the worker.
  The same check at a start runs step 3 again if the network identity is lost.
  The worker reads its token file at each connection, so a new token needs no restart.
  No admin is needed.
- No token is issued for a machine that is wanted deleted, is leaving or is gone, so none outlives step 2 of leaving.

### Leaving

`yard host delete <name>` needs its own yes, because the disk is lost (section 4).
Then, in this order:

1. No new job starts there.
   Tickets placed on it park `host_lost`, as after `yard host forget`.
   The question lists them first, with any commit not pushed.
2. The worker token is revoked, which closes the connection at once.
3. The machine is removed from the private network, where its entry is found by the machine's label.
   A second machine found under a host's label never joined, so its leaving does not touch the host's entry.
4. The service deletes the machine, and yard reads until it is gone.

Each step is recorded, and a restart goes on from the one it was in.
What a step had finished is not done twice: a ticket it parked is not parked again.
Steps 2 and 3 come first so that a service that fails to delete keeps a machine that can reach nothing of the person's.
Steps 1 to 3 ask the rental service nothing, so they run while it is silent.
A step that fails is tried again at the next look, and step 4 waits for step 3.
The person is told when step 3 has not finished in ten minutes.
If step 4 cannot finish, the person is told what to delete on the service's own page: at once when the service refuses or is no longer set up, and after ten minutes otherwise.
A refused delete is sent again after an hour; yard goes on reading in between, and ends the alert once a read finds the machine gone.
A machine whose id was never recorded, because the answer to `make` was lost, is found by its label.
Nothing yard writes later undoes a yes to delete.

A machine that vanished by itself goes through steps 1 to 3 with no question: no disk is left to lose.

## 3. Idle and wake

`yardd` records what it wants of each machine, `up` or `asleep`, and why, before it asks the service for it.
Everything below is judged from that, the service's answer and whether the worker is connected.

### When it sleeps

A rented host is idle while all of these hold:

- No job, check or build runs there, and none waits for a slot there.
- No ticket placed there has a step that could start now.
  A ticket waiting for CI, a review elsewhere, an answer or a park does not keep the machine up.
  Nor does one waiting for GitHub, a red main, a pause or a merge hold: `yardd` sees each of these end.
  A wait that ends only when the ticket's step runs again, such as `no_model` or `own_limit`, does keep it up.
- No ready ticket would be placed there.
- No setup step, tools install or deploy is under way there.

After `idle_minutes` of that (default 20), `yardd` puts it to sleep:

1. It writes `asleep`.
   From here no job is sent there.
2. It has the runner stop its build daemons and flush the disk, and gives that two minutes.
   This comes after its jobs have ended, and before every stop yard sends to put a machine to sleep, whether it was idle or a person, the price or the deadline asked.
   The build daemon is the shared sccache server, which outlives the jobs that use it.
   A runner that is away or refuses is asked again until the two minutes are over; then the machine is stopped anyway.
3. It sends `stop` and reads until the service says `stopped`.
   A ticket that needs the machine meanwhile waits for the stop to end, then wakes it.

A stop the service refuses, or one not done after 10 minutes, is repeated.
After three tries the person is told, since the machine may still cost money, and the deadline is no longer moved, so it ends the machine in any case.

### When it wakes

- **A ticket already placed there** has a step to run: its CI ended, its answer came.
  The machine is woken for it, because its worktree is on that disk.
- **A new ticket** goes to a connected host that serves its repo and has a free lane, as today.
  Only when there is none does placement count an asleep host, by the lanes, repos and system it last reported, which `yardd` keeps in the store.
  The ticket gets a lane there, no other ticket counts on that lane, and the machine is woken.
  Until a job starts nothing of the ticket is on that disk, so its `placed` event is not written yet: a lane that frees on a connected host first still takes it.
  Its host mark, the repo's kind rule and lane limits, and every limit on starting work are asked before the machine is woken; whether the host has the harness and model of its first job is read only once it is up.
  A machine whose worker never reported its lanes and repos gets no new ticket while it sleeps, nor does one that is down.
- **The disk would run out.**
  A service that keeps a stopped disk for a limited time gets a wake at five days before the end, day 9 of boat.dev's 14, and the machine sleeps again as soon as it is up.

A waking ticket has the wait reason `host_waking`, with `cause` `starting`, `setup` or `updating` (its update helper is bringing it to yardd's build).
The worker connecting ends it.
That open row is what wakes the machine.
A ticket that waits elsewhere keeps its own row while the machine sleeps; when its checks or its read of GitHub end, `yardd` sees that and opens `host_waking` itself.
No ticket wakes a machine that yard holds after a second unasked stop, that is leaving, that has an open `deletion` question, or whose start the service refused.
A person clears a refused start with `yard host sleep`, and the next ticket that needs the machine asks again.
A machine that slept through a deploy is refused for its old version and updated by the update helper, as worker.md section 9a has it for any host left out of a deploy; an asleep host is left out of a deploy without anyone naming it.
A machine on its way to sleep counts as asleep, also when it is put to sleep while the deploy runs; one that is waking is waited for as any host is.
When the update fails, the host is as any that was left out: its tickets wait on the reason `host`, they neither keep the machine up nor wake it, and it sleeps after its idle minutes.
That ends when its worker registers on yardd's build, or when `yardd` restarts, as the next deploy has it do.

### Asleep, waking or dead

| Yard wants | The service says | Worker | Yard's reading |
|---|---|---|---|
| `asleep` | `stopped` | Away | Asleep. Not down: no `host_alert_secs` clock, no alert, `yard status` says `asleep` with the reason |
| `asleep` | `up`, over 10 minutes | Any | It costs money unasked. Stop it again; tell the person after three tries |
| `up` | `starting`, or `up` for under 10 minutes | Away | Waking. No alert |
| `up` | `up` | Away for longer | Down, as any host today: worker.md section 5, with its alert after `host_alert_secs` |
| `up` | `stopped` | Away | Stopped by the deadline, the person or the service. Yard writes `asleep` with that reason, ends its jobs as lost, and wakes it when a ticket needs it. A second time within an hour is an alert, and yard stops waking it |
| Any | `failed` | Away | Down, with the alert at once. Yard tries one stop and one start first |
| Any | `Gone` | Any | Lost, also while the worker's connection is still open. "Leaving", steps 1 to 3, and an alert |
| Any | No answer | Connected | Up. The reading is late, not the host |
| Any | No answer | Away | Unknown. Not started. An alert after `host_alert_secs` |

- After a restart, `yardd` reads what it wanted before it calls a host with no worker down.
- `yard host forget` refuses an asleep host and names `yard host delete`.
  It reads that in the same transaction that parks the host's tickets, so a sleep asked for meanwhile is seen.
- Jobs on a machine that stopped under them end as lost and uncounted, as after a host's reboot.

## 4. Money

### The question

`yard host rent <name>` files one `spend` question (identities.md, "Keep-list names") from the host's config.
It spends nothing itself.
For example:

> Rent a machine for yard? Service boat.dev, size `default` (4 vCPU, 8 GB, 51 GB disk). $0.036 an hour while it runs, nothing while it sleeps. Needs boat.dev's $20 a month plan, which you buy yourself and which includes $20 of running time. Yard will use at most $40 a month. Yard will start and stop it without asking, put it on your private network where it can reach only yard, and give it yard's own access to your repos. boat.dev can read what is on its disk.

The question holds the service, size, hourly price, storage price, plan and limit as fields, and the yes copies them to the machine's row.
Later edits of the config change nothing until a new yes.
The store keeps the snapshot separately from operational updates, retains gone machines and permits the host name to be reused.
It keeps priced run spans, service figures and notification state per month, and last reported lanes, repos and system.
Its interval read clips spans to requested UTC boundaries without computing cost; the caller records the send, stop and price-change times.

| Without asking, inside the yes | A new yes |
|---|---|
| Making it the first time | Another machine |
| Starting and stopping it | A bigger size |
| A wake that keeps its disk | A higher price, or a higher limit |
| Joining the network again | A new or larger plan |
| | Making it again after a delete, or after it vanished |

A smaller limit or size needs no yes.
Stopping never needs one.
Deleting always does, as `deletion`.
Yard never buys or changes a plan, tops up a balance or gives the service a card: the person does those on the service's own page.

### The count

- Yard counts each machine's cost itself, for the calendar month in UTC: seconds it was up at the price in the yes, or at the price read where that is higher, plus each charge per start, plus storage for the whole month where the service charges for a stopped disk.
  It counts from the send of `make` or `start`, the time in its `machine_ops` row, to the read of `stopped`.
  Each start counts at the charge the service stated when it was sent, the highest one while its answer is missing, so a later price list changes no past start.
  A lost answer counts the same, and only a `Refused` call counts nothing, so an error is on the high side.
- Storage for the rest of the month and one keep-the-disk wake are set aside from the limit first.
- At each start, each stop and every hour between, yard reads `cost`.
  The higher of the two figures counts, each with its storage in it once.
  The service's holds only the storage charged so far, so what the rest of the month adds is set aside beside it.
  When they differ by more than a tenth and more than $1, the person is told once a month per machine.
  What ran since the service was last asked is added to its figure, so an old answer never hides it.
- Where the config now names a lower limit than the yes, the lower one holds.
- The limit is on use at the listed price.
  A plan paid by the month is stated beside it and not added, since its price buys the same use.
  `yard host rent` refuses a limit below the plan's price, because the plan alone would cost more than the limit says.

### At the limit

1. **No new ticket** is placed when the hours left, the rest of the limit divided by the price, are fewer than a ticket needs, with the charge for a start still to be sent taken off first: the 90th percentile of host hours over the repo's last 50 closed tickets, or 4 hours with fewer than 10.
   A ticket's host hours are the time from its first placement to its close, less its waits for CI, its parks (a question is one) and its jobs on other hosts, such as a review.
2. **The machine is stopped before the limit**, also in the middle of a job.
   Yard moves the deadline only as far as the money left allows, so the service holds the limit even if `yardd` is gone.
   When less money is left than the deadline counted on, by however little, yard brings the deadline forward at its next look, also while it can read no price.
   Ten minutes before that time yard stops the jobs as it stops any job, so their work is on the disk, then the machine.
   A stopped machine starts again for a ticket only when the money left runs it for at least 20 minutes, so what such a stop leaves never starts it once more.
   A month's end brings new money, so a machine may run across it.
3. **The tickets wait** with the reason `host_spend`.
   One that has not started may go to another host.
   One that has started waits, because its worktree is there; a role can move it by the existing rules.
4. **The person is told once** a month per machine: what was spent, which tickets wait, and that a new yes with a higher limit goes on at once.
   Otherwise yard goes on by itself on the first of the next month.

**A price or state that cannot be read starts nothing.**
Yard reads `price` before every `make` and `start`, and before every move of the deadline.
It takes only what the service states now: nothing worked out from past cost, which would average an old rate with a new one, and no number of its own in place of a missing one.

- With no price read, yard sends no `make` and no `start`, and the tickets wait with `host_spend`.
  If that holds back a wake that keeps a disk, the person is told the day the disk goes.
- A price that cannot be read while the machine is up leaves the deadline where it is.
  Unless a read succeeds first, yard stops the jobs and then the machine before that time, as at the limit.
- A price higher than the yes stops the jobs and then the machine at once, the same way, and yard asks for a new yes.
- If only `cost` fails while the machine runs, yard's own count holds the limit until the next stop.

On boat.dev the price is `overagePrices.vmHourDollars` of [`GET /limits`](https://docs.boat.dev/api/reference/account/get-boat-limits), the dollars for an hour of a `default` machine, times the size's multiplier: 0.5 `small`, 1 `default`, 2 `large`, 50/9 `xlarge`.
A machine also reports its multiplier as `billingMultiplier`, and a higher one than the adapter's counts as a higher price.
The question for a new yes then states the price the machine is billed at.
The `seconds` of a usage answer already carry the multiplier (a `large` machine that ran ten minutes reads 1200), so dollars over seconds is never a price.
An account whose answer has no `vmHourDollars` cannot rent.

### A machine nobody remembers

Five things end it, each without the ones above it:

1. Idle: it sleeps after `idle_minutes`.
2. **The deadline.**
   While yard wants a machine up it moves the deadline every 10 minutes to `worker_lease_secs` plus 10 minutes from now.
   Until yard first moves it, the deadline the machine was made with is the one yard stops its jobs before.
   If `yardd` dies, or the laptop it runs on closes, the service stops the machine.
   By then the lease has already ended its jobs, so nothing running is cut.
   Where the service allows less (2 hours in a boat.dev trial), yard does not start the machine until `worker_lease_secs` is set at least 10 minutes shorter than that.
3. The monthly limit, held by the same deadline.
4. A rented host that leaves the config, or a labelled machine yard has no row for, is stopped and the person is asked whether to delete it.
   Yard lists the label at its start and once a day.
5. A machine that ran no ticket for 30 days: the person is asked once whether to delete it, with what keeping it costs each month.
   Until they answer, only the wakes that keep its disk go on.

A service with no deadline that yard can move is not shipped.
A lease that only holds a machine awake, after which the service's idle rule decides, is not a deadline.

## 5. Config

```toml
[rentals.boat]                      # one per account with a service
kind = "boat"                       # an adapter compiled into yard
key_credential = "boat-key"         # or key_path = "/etc/yard/boat.key"

[network]                           # the private network rented hosts join
kind = "tailscale"
tag = "tag:yard-rented"
key_credential = "tailnet-client"   # or key_path

[hosts.rented-1]
lanes = 2
builds = 1

[hosts.rented-1.rented]
rental = "boat"
size = "default"                    # the service's own name for it
monthly_limit_usd = 40
idle_minutes = 20                   # default
toolchain = "rented-toolchain.sh"   # optional: beside yard.toml, holds no secret
```

- The table is `[rentals]`, since `[service]` already names `yardd`'s own settings.
- `rented` says that the host runs through a worker.
  `worker_token` beside it is refused: `yardd` issues that token.
  A host with no `rented` table loads and behaves as today.
- Refused at load: a `rental` that names no `[rentals]` entry, an unknown `kind`, a `rented` host with no `[network]` or no `[service] worker_listen`, no `monthly_limit_usd`, and `yardd`'s own host as a rented one.
  Like the rest of the file these tables refuse unknown keys.
- `idle_minutes` defaults to 20 and must be at least 1; `monthly_limit_usd` must be positive and finite.
  Load requires exactly one nonempty `key_path` or file-name `key_credential` for each account and network, resolves paths beside the config, and never opens a key.
  Doctor reports a missing or widely readable key by path, never content.
  Doctor also checks that each service answers, that the price of each host's size can be read, running and stopped, and that `worker_lease_secs` and 10 minutes more fit the account's longest deadline, which is 2 hours in a boat.dev trial.
  A line that hangs on a key doctor can't read, or on a service that did not answer, says "cannot check".
- When the config and the yes differ, the lower limit holds and the size stays the agreed one, until a new yes.
- **Keys** follow a GitHub App's: `key_path`, or `key_credential`, a name under `$CREDENTIALS_DIRECTORY`.
  They are files on `yardd`'s host that only its user can read, read at each use and never copied to the store, a log or any lane host.
  The person makes them.
- The service key gets the narrowest scope that works.
  On boat.dev that is create, read, update, stop, resume, run a command, read the account's limits (`account.read`, where the price is), and delete only what this key made.
  A replaced key therefore may not delete an older machine; yard says so and the person deletes it by hand.
- The network key is an OAuth client limited to `tag:yard-rented`, with the scopes `auth_keys` and `devices:core` ([OAuth clients](https://tailscale.com/docs/features/oauth-clients)).
  Its file has exactly two lines: client ID then client secret, each trimmed and nonempty.
  Yard reads it and obtains a fresh in-memory access token on each port call.
  The adapter refuses removal unless the device carries the configured tag; a lost answer may mean a change took effect.

Commands, for the chief of staff and admin only, and refused over the network as every role's are:

| Command | Does |
|---|---|
| `yard host rent <name>` | Files the `spend` question, or goes on with a setup that stopped |
| `yard host sleep <name>` | Puts it to sleep now, once its jobs end; `--now` ends them. Refused while the host is being set up or is leaving |
| `yard host delete <name>` | Files the `deletion` question |
| `yard host list` | Every rented host: id at its service (`-` until made), wanted, state, reason, spent, limit, disk kept until |

There is no `wake`: a ticket wakes a machine, and nothing else needs one.

## 5a. Check machines set up by script

Two scripts in `yard/deploy/` prepare a machine for Fiber's check (`setup-check-machine.sh`, `prepare-check.sh`).
They are not rental adapters: they run on any Linux machine the repo's role can reach as root, rented or not, and they do not rent, sleep, wake or delete anything.
Their steps are in INSTALL.md, section 14.

Setup, run once as root with the repo's public address and the commit of the older Fiber binary:

- It runs steps in order and prints one line per step with its exit code.
  A step whose result is already in place prints `already done` and is skipped; the first failing step stops the script with its exit code.
- Pins: shellcheck 0.11.0 and cargo-nextest 0.9.152, each with the sha256 of the archive it downloads; the rustup installer is pinned to 1.29.4, with the publisher's sha256 for that version.
  Each sha256 is checked before the file runs or is unpacked.
- All of the repo's code runs as `lane`, a user with no admin rights.
  The older Fiber binary is built as `lane` in a temporary worktree of its commit, with its own target directory, then copied to `/opt/yard-check/fiber`, owned by root.
  The worktree and that target directory are removed, and the commit is written beside the binary last, so a run whose removal fails builds again.
- The last line of a successful run is a version marker, so yard can tell a machine set up by an older script.
  A failed run prints none.

Preparing one check, run as `lane` before each check, from a script kept outside lane's home (for example `/opt/yard-check/prepare-check.sh`).
The script exports `$HOME/.cargo/bin` at the front of PATH itself; the check's separate command must do the same, since a child's export cannot change its caller:

- It checks the saved commit against the sha asked for, from the `refs/yard/wip/` ref on origin, before it deletes anything.
- It ends every `lane` process, makes the checkout afresh, and empties `lane`'s temp directory and the rest of its home.
  It keeps only the build directory, cargo's and rustup's downloads and tools.
- The checkout is detached and clean, and `refs/remotes/origin/main` is set to the base sha given.
  The workspace's own crates are cleaned from the build directory with `cargo clean -p`; dependencies stay.
- The kept trees (the build directory, cargo's and rustup's downloads and tools) are writable by `lane`.
  Code from an earlier ticket can change them, and a later check trusts them.
  Only the older Fiber binary is root-owned.
- Free space is checked against the amount the check needs.
  When short after that cleaning, it removes the build directory, then cargo's downloads if still short.
  It prints what it removed and the space left.
  If still short, it exits 75.

The check-machine table's `setup_script` names a copy of `setup-check-machine.sh` beside `yard.toml`.
No setting names `prepare-check.sh`: yard carries it and `run-check.sh` in its own binary and writes all three to the machine before each check.

## 6. Paper check

Read and not run, 2026-12-24.
"Not documented" means the public pages do not say.

| Operation | boat.dev | Fly.io Sprites (Sprites 2) |
|---|---|---|
| `make` | [Yes](https://docs.boat.dev/api/reference/sandboxes/create-sandbox). An `Idempotency-Key` returns the same machine for [24 hours](https://docs.boat.dev/api/v1#idempotent-sandbox-creation). Takes labels. `noEnv` leaves the account's secrets off, `monitoring: false` turns recording off, `requireDiskRetention` refuses an account that keeps no disks | [Yes](https://docs.fly.io/sprites/api/2026-12-01/sprites/create-a-sprite). The name is unique: a second create answers 409 `already_exists`. Takes labels |
| `find` | [Yes](https://docs.boat.dev/api/reference/sandboxes/list-sandboxes), by label | [Yes](https://docs.fly.io/sprites/api/2026-12-01/sprites/get-a-sprite), by name |
| `start` | [Yes](https://docs.boat.dev/api/reference/sandboxes/resume-sandbox), the same id. 409 while a stop runs. The trial's repeat while running answered 200 with the same id | [Yes](https://docs.fly.io/sprites/api/2026-12-01/sprites/start-a-sprite). `already_running` only for a cold start |
| `stop` | [Yes](https://docs.boat.dev/snapshots/stop). Repeating it returns the running or last stop. An exact stop is safe for databases. Fails when the disk cannot be saved | [Yes](https://docs.fly.io/sprites/api/2026-12-01/sprites/stop-a-sprite), warm or cold. Repeating a cold stop: not documented |
| `set_deadline` | [Yes](https://docs.boat.dev/long-running-tasks/auto-stop): `ttlSeconds`, counted from the change, up to 30 days. A free trial allows at most 2 hours | A hard stop: not documented. [Keep-awake](https://docs.fly.io/sprites/api/2026-12-01/sprites/keep-a-sprite-awake) is a lease of at most one hour; after it the [idle rule](https://docs.fly.io/sprites/concepts/lifecycle) applies, and a running exec or shell session, or an open connection to the machine's URL or services, keeps it running |
| `delete` | [Yes](https://docs.boat.dev/data-retention/delete), confirmed by a header and polled to its end. In the trial, a repeat while deleting answered 202 with the same operation, then GET answered 404; repeating after completion is open | [Yes](https://docs.fly.io/sprites/api/2026-12-01/sprites/delete-a-sprite). A name being deleted answers `name_being_deleted` |
| `read` | [Yes](https://docs.boat.dev/api/reference/sandboxes/get-sandbox), with the deadline and a health mark | [Yes](https://docs.fly.io/sprites/api/2026-12-01/sprites/get-a-sprite); the [states](https://docs.fly.io/sprites/concepts/lifecycle) |
| `cost` | [Yes](https://docs.boat.dev/api/reference/sandboxes/get-sandbox-usage): dollars for a period, and billable seconds weighted by size | [Partly](https://docs.fly.io/sprites/api/2026-12-01/usage/read-sprite-usage): CPU and memory used, no dollars |
| `price` | [Yes](https://docs.boat.dev/api/reference/account/get-boat-limits): dollars an hour of a `default` machine, other sizes by [multiplier](https://docs.boat.dev/api/reference/sandboxes/get-sandbox-usage). [On the pricing page](https://docs.boat.dev/pricing): $0.036 an hour for `default`; a stopped one is free; plans from $20 a month; extra charges past a number of starts | [On a page](https://docs.fly.io/sprites/sprites-2/overview#pricing), or a command over SSH. By CPU and memory used, so no fixed hourly price. Stored data is charged while stopped |
| `run` and setup | [Yes](https://docs.boat.dev/api/reference/agent/execute-sandbox-command), as root, 10 minutes at most. Standard input is [not kept in the history](https://docs.boat.dev/long-running-tasks/command-history) | [Yes](https://docs.fly.io/sprites/api/2026-12-01/exec/run-a-command), 10 minutes at most. Standard input: not documented. A [file write](https://docs.fly.io/sprites/api/2026-12-01/filesystem/write-a-file) could carry a secret; whether it is recorded: not documented |

And the weak points:

| Question | boat.dev | Fly.io Sprites (Sprites 2) |
|---|---|---|
| Join a tailnet | Not documented. [Own kernel, root, systemd](https://docs.boat.dev/machines); [outbound open except port 25](https://docs.boat.dev/network-policy/outbound) | Not documented. [Private networking](https://docs.fly.io/sprites/sprites-2/fly-private-network) reaches Fly's network only, TCP only |
| Rejoin after a stop | Not documented. [Kept](https://docs.boat.dev/snapshots/whats-saved): `/etc`, `/usr`, `/var`, every home, enabled services | Not documented |
| Disk after a stop | [At least 14 days](https://docs.boat.dev/data-retention), counted again from each stop | [Kept](https://docs.fly.io/sprites/sprites-2/disks) across stops. A time limit: not documented |
| Address after a stop | [Not kept](https://docs.boat.dev/snapshots/whats-saved), nor hostname or firewall rules | [New address](https://docs.fly.io/sprites/concepts/lifecycle) |
| Processes after a stop | [Kept for about 10 minutes](https://docs.boat.dev/snapshots/resume-and-fork), then a new machine | [Kept by a suspend](https://docs.fly.io/sprites/concepts/lifecycle), not by a cold stop |
| A worker that only connects out | Runs until the deadline | [Put to sleep](https://docs.fly.io/sprites/concepts/lifecycle) after 30 seconds, unless [always on](https://docs.fly.io/sprites/keeping-sprites-running) or on a lease |
| The service's own monthly limit | A personal account has [no dollar cap](https://docs.boat.dev/billing) | [Per machine](https://docs.fly.io/sprites/sprites-2/spend-limits), not counting stored data |

What the check changed:

- The deadline became an operation of its own.
  boat.dev documents one and Sprites does not, and it is the only thing that stops a machine when yard is gone.
- `price` is what the service states now, which may be nothing.
  yard works none out.
- Setup writes no firewall rules, because boat.dev does not keep them.

A Sprites adapter cannot be shipped under this contract until a hard stop is found and verified.
Its [per-machine spend limit](https://docs.fly.io/sprites/sprites-2/spend-limits) stops at a dollar figure and not at a time, so it is not one as it stands.
Its price is also not by the hour, so the yes would have to name the highest one.

### What the boat.dev trial must answer

The first trial is recorded below.
The unanswered portions still need checking before the affected lane-host work is relied on; questions 1, 2 and 9 come first for a new service, since a no to 1 or 2, or no price to read in 9, stops that work.
The owner permits building without waiting for the ten-day test and assumes a machine rejoins after a long stop.

1. Can a machine join a tailnet as an ordinary network interface, so that a plain TCP connection to `yardd`'s address works?
   The client's proxy mode, for machines without one, is not enough: the worker does not speak it.
2. After a stop of over an hour, does it rejoin with no key, as the same device with the same tailnet address?
   And after 10 days?
3. Do the rules of section 2 hold: both ports answer, everything else on the network is blocked, and a blocked port can be told from a refused one?
   Does the tailnet clash with boat.dev's own network on the machine?
4. Do `yard-worker`, `yard-lane`, their homes, file modes and enabled units come back after a stop, and does an exact stop keep git worktrees and build caches whole?
5. Does a secret sent as standard input show anywhere in the account: command history, output, process list, the web page?
   Is that so with recording on as well as off?
6. How long do a stop and a start take with a 30 GB disk in use, and does a large build cache slow them?
7. What does a second `start` on a running machine answer, and a second `delete`?
8. Is `ttlSeconds` obeyed when nobody calls again, also with a command running and a connection open, and does a stop at that time save the disk as an ordinary stop does?
9. Does `GET /limits` give the scoped key `overagePrices.vmHourDollars`, on the plan the person bought and before any overage, and is it the pricing page's figure?
   Does a `small` machine run for an hour report a multiplier of 0.5, 1800 seconds and half the `default` dollars?
   How late is the cost figure, and are start charges in it?
10. Which plan is needed for a deadline over 2 hours, and which key scopes do the calls of section 1 need, `cost` included?
11. Is the disk still there on day 13, and does a short wake restart the 14 days?

Yard has also run an end-to-end lane-host trial on boat.dev (t-3201).
From the owner's yes to a ready host took 28 minutes, with three commands and four sign-ins by the owner and two keys needed once.
The first ticket took 28 minutes without anyone stepping in, and three tickets were built and merged.
After a short sleep work started in about 30 seconds; after a full stop it started in 1.5 to 2.5 minutes, with two full stops passing after the disk-settlement fix.
A deploy missed while asleep was applied on wake.
Yard counted $0.25; that figure was not compared with boat.dev's figure.
The owner is keeping this lane host, so deleting it was not tried; the owner will be asked again on 2027-01-24.
Reaching the monthly limit was not tried.
The other untried questions are named below and in section 9; the earlier service experiments are distinct from this lane-host trial.

Trial findings (2026-12-24 to 2026-12-25):

1. Yes: a real network interface, and plain TCP worked.
2. Yes after 71 minutes stopped, with no key, the same device and address.
   Ready in about 14 seconds and on the network five seconds later.
   Rejoin after 10 days is assumed, not yet tested.
3. Only the one allowed test port answered; blocked ports tried on three devices stayed blocked.
   A blocked port may say “no route” or time out where a closed one says “refused”.
   Both allowed ports together and a clash with boat.dev's own network were not tried.
4. Yes for users, homes, file modes, a worktree, a small build cache and an enabled unit.
   Whether an exact stop keeps a large build cache whole was not tried.
5. A secret sent as standard input showed nowhere, with recording on or off; the text of a command is kept when recording is on.
6. A stop took 23 seconds with little data and 14 minutes 15 seconds with 30 GB; starts took 10 to 18 seconds.
   The first full read of 250,000 small files (3.9 GB) took 191 seconds.
   Whether a large build cache slows a stop or start was not tried.
7. A repeated start answers 200 with the same id.
   A repeated stop answers 202 with the same operation while stopping and 200 once stopped.
   A repeated delete answers 202 with the same operation while deleting, then GET answers 404.
   Delete after completion was not tried.
8. Yes: work ends at the deadline with a command running and a connection open.
   “Stopped” showed 3 minutes 6 seconds later, once the 30 GB disk was saved; that time was not billed.
9. The price reads as 0.036 on the trial plan.
   A `small` machine up for 3609 seconds was billed 1801 seconds, $0.01801.
   Usage is live, readable after stop and deletion, and saving the disk is not billed.
   Paid-plan pricing, whether a scoped key gives the price on every plan and whether start charges are included were not tried.
10. The trial allows at most two hours; a longer-deadline plan and each call's key scopes were not established or tried.
11. Not tried: disk retention on day 13 and whether a short wake restarts the 14 days.

## 7. The tickets

Paths are relative to `yard/`; `new` marks a path that does not exist yet.
Status is compared with the current tree: check-machine work is built, but does not itself implement rented lane hosts.
Each remaining ticket carries its own tests; 2 to 9 use the fakes and need no account.

| # | Ticket and status | Needs | Files |
|---|---|---|---|
| 1 | **Partly built:** the trial and findings are recorded in section 6; the portions marked not tried still need checking before the affected work is relied on | The owner's account | `docs/design/machines.md` |
| 2 | **Built:** the rental and private-network ports, their fakes and shared redaction exist; boat.dev's lane-host adapter is built in ticket 11 | 1 | `src/ports/mod.rs`, `src/ports/rental/`, `src/ports/network/`, `src/ports/redact.rs`, `docs/contracts.md` |
| 3 | **Built:** `[rentals]`, `[network]`, `rented` host settings and validation | 1 | `src/config.rs`, `src/config/hosts.rs`, `src/config/load.rs`, `src/config/rentals.rs`, `yard.example.toml`, `docs/contracts.md` |
| 4 | **Built:** rented-host machine records, operations, runs and cost storage | 2 | New `src/store/machines.rs` and a new migration in `src/store/migrations/`; `src/store/mod.rs`, `src/store/host_workers.rs` |
| 5 | **Built:** the four commands, the `spend` and `deletion` questions, what a yes records and the new-yes check | 3, 4 | `src/cli/args.rs`, `src/cli/roles.rs`, `src/service/authz.rs`, `src/service/machines.rs`, `src/service/machines/asks.rs`, `store/src/store/machine_asks.rs`; `docs/design/identities.md` |
| 6 | **Built:** the pass that reads each machine, handles every row of section 3's table, has the runner stop its build daemons and flush the disk before a stop, keeps its deadline and finds forgotten or unused machines is built, and so are sleep when idle and waking for a ticket already placed there or for a new one no connected host has a lane for | 5 | `src/service/machines/pass.rs`, `src/service/machines/pass/`, `src/service/machines/watcher.rs`, `src/service/machines/bounded.rs`; `src/service/mod.rs`, `src/service/hosts.rs`, `src/service/server/status.rs`, `src/dispatcher/hosts.rs`, `src/dispatcher/waits.rs`, `src/dispatcher/wake.rs`, `src/dispatcher/rented_need.rs`, `src/dispatcher/sleeping.rs`, `docs/design/worker.md` |
| 7 | **Built:** the lane-host cost count, separate from checks, the stop before the monthly limit, the price rules, the wait `host_spend` and the two notices | 6 | `src/service/machines/cost.rs`, `src/service/machines/pass/spend.rs`, `src/service/machines/pass.rs`; `src/dispatcher/hosts.rs`, `src/dispatcher/sleeping.rs`, `src/dispatcher/rented_need.rs`, `src/dispatcher/waits.rs`, `store/src/store/host_hours.rs`, `docs/design/worker/capacity.md` |
| 8 | **Built:** making a machine, recovering a lost answer, stopping a second machine, the nine setup steps, the stop after three failures, joining, the worker token under the yes and its renewal at a start, and leaving, all driven by the pass | 5 | `src/service/machines/setup.rs`, `src/service/machines/setup/`, `src/service/machines/live_setup.rs`, `src/service/machines/pass/setting_up.rs`, `src/service/machines/pass/leave.rs`, and scripts in `deploy/rented/`; `src/service/tokens.rs`, `src/service/hosts.rs`, `deploy/install-update-helper.sh`, `deploy/INSTALL.md` |
| 9 | **Built:** asleep hosts are left out of deploys and rollbacks, the deploy's record lists them, and one that wakes on another build is updated before it takes work | 6 | `src/service/deploy/checks.rs`, `src/service/deploy/run.rs`, `src/service/deploy/helpers.rs`, `src/service/workers/register.rs`, `docs/design/worker.md` |
| 10 | **Built:** Tailscale adapter for keys, lookup and tag-checked removal | 2, 3 | `src/ports/network/tailscale.rs`; `src/service/mod.rs` |
| 11 | **Built:** the boat.dev adapter supports the rental port, including confirmed deletion, and its local-server tests cover pricing and lost answers | 2, 3 | `src/ports/rental/boat.rs`, `src/service/mod.rs` |
| 12 | **Built:** show rented-host state, cost, limit and disk retention in the System API and app; explain rental waits | 7 | `docs/design/console-api.md`, `src/service/console/system.rs`, `app/src/ui/system_machines.rs` |
| 13 | **Partly tried:** three real tickets were built and merged, sleep and wake worked, and a missed deploy was applied on wake; reaching the limit and deleting the lane host were not tried. The guide, doctor's checks and one test of all of it with the fakes are built (`src/cli/doctor/rented.rs`, `src/service/machines/setting_up_tests.rs`) | 6 to 11 | `deploy/INSTALL.md`, `docs/design/machines.md` |

Adding another service later is ticket 11 again, plus its row in section 6.
Its guide and the tests every adapter must pass are release.md section 6.

## 8. Rejected

- **TLS on the worker's connection, with no private network.**
  `yardd` would need an address the machine can reach from the internet.
  A laptop at home has none, and giving it one opens a listener that hands out GitHub tokens to the whole internet.
  It would also need certificates issued and renewed.
  worker.md section 1 adds TLS only if the listener leaves the private network, and here it does not.
- **A tunnel through the service, or a public address for the machine.**
  Either is a second way in to build and guard, different for each service.
- **A fresh machine per ticket.**
  Every ticket would wait for setup, clones and a cold build, and the person would have to sign in to the model tools each time.
- **Plugins.**
  A service's code holds a paid key and starts paid machines.
  It is reviewed and released with yard.
- **Asking at each wake.**
  The machine sleeps many times a day, so the person would be asked as often.
  The limit protects them instead.
- **The service's own idle rule.**
  Neither service can see that a ticket is about to need the machine, and one counts from the start and not from the last work.
- **The join key or token in the setup script or environment.**
  Services store and show both.
- **Rotating the token before each sleep** so that it outlasts the sleep.
  It still fails after a long one, so the fresh token at start would be needed anyway.

## 9. Open

- UNVERIFIED, not tried: that boat.dev gives a scoped key the price on every plan, and whether its cost figure includes start charges (section 6, question 9).
- UNVERIFIED, not tried: whether the tailnet clashes with boat.dev's own network, and whether an exact stop keeps a large build cache whole (section 6, questions 3 and 4).
- UNVERIFIED, not tried: the plan needed for a deadline over two hours and the scopes needed by each call (section 6, question 10).
- UNVERIFIED, not tried: disk retention on day 13 and whether a short wake restarts the 14 days (section 6, question 11).
- OPEN, not tried: whether a second person on the same yard could rent.
  This design has one person, who owns the account, the network and the yes.
- UNVERIFIED, not tried: tailnet join and rejoin on Sprites, and boat.dev rejoin after 10 days (section 6).
  The boat.dev trial did join and rejoin after 71 minutes.
- UNVERIFIED, not tried: that an OAuth client limited to one tag can remove only devices with that tag.
  If it can remove others, the question must say so.
- UNVERIFIED, not tried: that a lane of each configured repo builds on the Linux machines these services rent.
  A ticket that needs a Mac still needs one.

## Where this shows elsewhere

| Where | Change |
|---|---|
| `AGENTS.md`, "Owning docs" | A line for this document |
| spec.md section 4.9 | A lane host may be rented |
| worker.md section 5 | An asleep host is not a host that is gone, and `yard host forget` refuses it |
| worker.md section 6b | The reasons `host_waking` and `host_spend`, in tickets 6 and 7 |
| worker.md section 9a | Asleep hosts are left out of a deploy, built in ticket 9 |
| identities.md, "Commands by identity" and worker tokens | The new commands, and the token `yardd` issues itself, in tickets 5 and 8 |
| contracts.md | The two ports and the config tables, in tickets 2 and 3 |
| INSTALL.md section 9 | A rented host is set up by yard, in ticket 8, and the guide to renting one |
| INSTALL.md section 14 | The check-machine scripts and how to run them (section 5a here) |
| console-api.md, hosts | The asleep state, cost and limit, in ticket 12 |
