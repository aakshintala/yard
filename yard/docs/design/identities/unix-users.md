## 3. Unix users and what protects what

### Roles on another worker machine — decided, not built

[Role machines](../role-machines.md), sections 3–4, extends this section for remote role placements.
Each new machine uses the role's own OS account on Linux and macOS, with private files and separately provisioned harness logins; never the lane account or the person's user.
The existing local shared-account path is unchanged until explicitly migrated.
Running as the person's user is a separate, disabled option requiring the owner's explicit access grant, not an implication of choosing a machine.

A uid-bound token remains refused over the network.
A remote activation uses a live activation/job grant bound to the authenticated worker host, role runner, account mapping and placement generation, through a uid-checked local CLI relay.
yardd checks that route as well as the ordinary role permissions.
A stolen grant off-route cannot act; compromise of the role account can exercise its live permissions and compromise of the trusted worker/root can impersonate that host's live roles.
Neither grants owner authority.
Revocation blocks yard writes, not offline file access or proof of process death.
Full lifecycle, lost-machine fencing and the ordered implementation tickets are in that design.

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

`deploy/INSTALL.md` section 10 owns the table of paths, owners and modes, since the install creates them; `yard check-perms` checks it.
This table says who runs what, and where the two differ INSTALL.md holds.

- `yard-clients` holds the role users, `yard`, `yard-worker`, `yard-lane` and `yard-review`, so they can reach the socket and read the config (`yard`'s and `yard-lane`'s shells run `yard doctor` and the clone's credential helper; a unit's `SupplementaryGroups=` does not reach a `sudo` shell); the token still decides what each may do.
  `yard-review-run` is not in it.
- Before migration step 5, `yardd` runs checks and jobs as its own children, so they are admin.
  From step 5 on yardd's host they run in spec 4.9's worker, split in two units.
  The worker runs as `yard-worker`, holds the worker token, talks to `yardd` and drives the conductors.
  The runner runs as `yard-lane`, holds no token of its own, and on the worker's request starts jobs, checks and every git command in a worktree, with that lane's token in the environment.
  The worker never opens a worktree file; it reads results from the runner's replies.
  A lane on `yard-lane` can reach the runner, which only runs things as `yard-lane`, but not the worker's process or token file.
  `yardd` starts no lane process that runs repo code; trusted role sessions remain owner-side.
- The units are `deploy/systemd/yard-worker.service` (the worker as `yard-worker`, with the socket and its worker token file) and `deploy/systemd/yard-runner.service` (the runner as `yard-lane`, with no token).
  Only `yard-lane` touches a worktree, so worktrees need no shared group write and git needs no `safe.directory`.
- With a `worker_token` on yardd's host, its in-process path is for role activations only, never lane jobs.
  Role sessions share yardd's uid, the owner's, and have admin access to the store.
  They use the owner's harness login and role folders, whether or not a worker token is configured.
  They are trusted owner-side work and deliberately exempt from the in-process lane guard and review-trust guard; neither guard is loosened for lane jobs.
  The in-process lane path stays for a single-host install and rollback (worker.md section 8), and `enforce = "on"` refuses it.
- `[service] socket_group` is optional.
  Unset, the socket keeps the group and the runtime directory the mode they had.
  Set, the socket is created mode 0660 with that group, and `yardd.service`'s socket-group drop-in (installed only when `socket_group` is set, since a unit cannot name a group that may not exist) sets `SupplementaryGroups` and `RuntimeDirectoryMode=0711`, not 0755: a member of the group needs to pass through `/run/yard` to a path it knows, and nobody needs to list it.
  Nothing but the socket is created in `/run/yard`.
- `yard check-perms` prints every path `yardd` relies on (store and its directory, backups, socket, credentials source directory, token files named in config, and the worktrees root as two labelled lines: `yardd`'s `worktrees` key and the runner's root) with owner and mode against the value in INSTALL.md's table.
  It uses the user names INSTALL.md uses (`yard`, `yard-lane`, `yard-worker`, root) and does not read unit files.
  Each path has one of three outcomes: a mismatch; "cannot check: <reason>" (no socket, no access, no `yard` user); or "skipped" for an optional path that is not configured.
  A mismatch exits 1, with or without a cannot-check beside it; a cannot-check alone exits 2; a skip does not change the exit code.
  A role token file is checked only when the caller can read its owner and mode, and printed as skipped otherwise.
  It is meant to run as root on yardd's host; on a Mac or a single-host install yardd's host-only lines print as skipped, except on a Mac home once it is built (below).
- The review worker has the same split, so that repository code a verify job runs cannot read the worker token, and lanes cannot edit review checkouts.
  The worker runs as `yard-review` (`deploy/systemd/yard-review-worker.service`, with its token file at 0600), holds the `worker:review` token, and is the only process that appends `review.done` and `verify.done`.
  The runner runs as `yard-review-run` (`deploy/systemd/yard-review-runner.service`), holds no yard token of its own (each job it runs gets only the reviewer job's token `yardd` minted for it, good for that job's `yard job end`), fetches the pushed commit into a checkout it owns, and runs the review and verify jobs.
  For the fetch the worker hands it a 1-hour `contents` read token for that one repo, in the git command's environment only.
  The worker binds each record to the ticket and head `yardd` sent; the runner's reply supplies only the verdict and findings for that job.
  It uses worker.md's `launch` and `finished` messages, registered with `scope.review`: `yardd` gives each review job it orders a nonce and the head, and writes the job's receipt only from the review worker's own answer that carries them (section 5, Review trust comes from the worker's receipt); a `gh-token` request by `worker:review` names its job and is granted only for the repo of a job with a receipt that has not ended: a job reserved but not sent, one sent with no answer, or one run on a lane host before `trust-on`, has none.
  The worker asks for that token on `yardd`'s socket (`socket` in its config) and runs on `yardd`'s host; `yardd` refuses its token over the network, so `url` stays unset.
  A review or verify job already running on a lane host when `trust-on` runs is stopped where it runs and sent again; the conductor routes each launch by the switch as it stands then, so a pass in progress needs no restart.
  The records are `review.done` and `verify.done` only.
  A review worker that is down or never connected is a down host: the conductor waits and the down alert fires; a failed job takes the normal retry, then a `job_failed` park.
- Every role session whose role has no account set shares yardd's uid and admin access, so one can read another role's token and ratify its own decision under another name.
  A Unix user per role ends that for each role whose account is set (below).
- No role user has passwordless sudo, or it can become `yard` and every line above falls.
  That holds for the chief of staff's user too, `yard-chief` (setup.md section 2), on Linux and on a Mac home.
  It deploys and rolls back with `yard deploy`, which needs no sudo, since the update helper changes the files; for a service change or a machine's repair it writes the command and the person runs it.
  A person may grant their own chief admin rights; yard never does, and setup.md section 2 says what that costs.
  Its role token is bound to that uid (`--bind-uid`) in a 0600 file, and no lane, check or review job runs as that user.

### yardd's host (a Mac)

A Mac with an Apple chip can be yard's home in 1.0, with no other machine; this is planned and partly built: the accounts and sleep advice are built, but a Mac home as a whole is not.
This part says "a Mac home" for one Mac that is yardd's host and its own lane host.
Until the remaining tickets at its end land, the update helper, its config and its install script refuse one, and nothing here changes a Linux install.

Yard's production ran on a Mac until 2026-12-22.
The store, the console, the apps, the backups, and the worker and runner under launchd are kept from it.
Four things are new: `yardd` has its own account, it starts by itself, no role can read its keys, and updates go through the helper.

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

- The accounts are made as the lane host's are (`deploy/macos/install-users.sh`): with `dscl`, hidden, with no password, each with a group of its own, never in `staff` or `admin`.
  `yard-clients` has the members it has on Linux, and `yard` is also in `yard-worker` and in each role's group.
- With `--home`, the installer validates all role names, checks every existing account it will set up is hidden and outside `staff` and `admin`, and counts free IDs for every missing user and group before making or changing anything.
  It names an unsafe account and the command to fix it.
  Without arguments, a lane-only install keeps its existing order and checks.
- None of them can open the person's home, which macOS makes 0750 with group `staff`, or the person's Keychain, whose file is in that home.
  macOS puts every account in some groups by itself, among them one for each folder shared with File Sharing (seen on the Mac's lane account), so a shared folder may be open to yard's accounts.
  The checks below therefore try real reads and do not trust a list of groups.
- The chief of staff's session is outside yard, in none of the accounts above.
  It has no `sudo`, as on Linux.
  It deploys with `yard deploy start`, which needs none, and what needs `sudo` the person runs.
  Its session runs in an account of its own, `yard-chief` (setup.md section 2); it is never `yard`, and its token is bound to that account.
- The socket is `/var/lib/yard-run/yardd.sock`, in a folder of its own (0711, owner `yard`, group `yard-clients`).
  macOS empties `/var/run` at every start and launchd makes no runtime folder, so the folder is made once, at install.
  A socket left there by a power cut is harmless: `yardd` replaces one that nobody answers on.
  A role runner's socket is `/var/lib/yard-role-run/<name>/runner.sock`, folder 0750 with the role's group.
- Everything sits on the Mac's own disk.
  An external disk may not be mounted when the services start with nobody logged in (UNVERIFIED), and one mounted with ownership ignored protects nothing.
- The `PATH` in every plist names only folders that root owns, or for a role's or lane's service its own home.
  A Homebrew folder belongs to the person's account, so a program there could be swapped by anything running as that person, and `yardd` must not run it.

#### Services

Each is a launchd daemon in `/Library/LaunchDaemons`, owner root, mode 0644, so it runs in the system's own domain with nobody logged in.
The worker and runner already do.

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

Set as well, because launchd's defaults differ: `ExitTimeOut` 90, the time systemd gives a stop; `ProcessType` `Interactive` for `yardd`, the worker and the runners, since launchd slows the CPU and disk of a daemon that names none; `Umask` 077 for `yardd`; and `StandardOutPath` in the account's own folder, since there is no journal.
macOS cuts these logs only when told, so the install adds a `newsyslog` rule.

`deploy/macos/install-services.sh`, run as root after the accounts exist, installs the new plists and log rule without starting them.
Repeat `--role <name>` for each role and add `--fiber <name>` for each such role using Fiber.
It creates the keys' folder and service log directories, refuses missing accounts and preserves a differing installed file unless `--replace` is given; it shows the difference either way.
It neither reads nor installs keys.
The existing lane worker, runner, hub and update plists remain unchanged.

The memory and CPU limits that systemd's `yard-lanes.slice` puts on all lanes together have no launchd form.
What is left is yard's own: the job cap, the build slots, and no new job while free memory is under `min_avail_mem_pct`.
So one runaway build can slow the whole Mac, which it cannot do to a Linux host.

Start order.
launchd starts everything at once, so no service may need another to be up:
1. Each is turned away at the gate, and tried again, until no install is unfinished.
2. `yardd` starts without its worker or its role runners, and connects to each when it appears.
3. The worker tries `yardd` and the runner again until both answer, as it does on a lane host.
4. A role whose runner does not answer is a failed start of that activation, with the usual hold and alert (`roles.md` section 7).
   It never falls back to running as `yard`.

#### Keys

- Both App keys, and the app's push key, sit in `/etc/yard/credentials`: owner `yard`, folder 0700, files 0400.
  `dev.yard.yardd` sets `CREDENTIALS_DIRECTORY` to it.
  `yard.toml` keeps `key_credential`, and `yardd` needs no change to read them: it already takes a key file in that folder that its own account owns, with no access for group or others (section 5).
- So the wall is the account.
  Whatever runs as `yard` can read the keys for as long as it runs, and root can, as on Linux.
  No role, lane, worker or review account can, and neither can the person's account without `sudo`.
- The app's push key has no `key_credential` form, so `yard.toml` gives its full path: `[console] apns_key_file = "/etc/yard/credentials/apns.p8"`.
  On a Mac that already ran `yardd`, the person moves the key there, makes it `yard`'s and 0400, and changes the setting, all before `yardd` first starts as `yard`.
  A setting left on the old place turns push to the app off where `yard` cannot read it, and `yard doctor` then fails (section 5).
- That holds only while nothing but `yardd` runs as `yard`.
  So a macOS `yardd` that runs as the account `yard` is a Mac home, whatever form its keys take.
  It refuses a config, at start and at a reload, unless every role with activations on has an account of its own, never `yard`, and every host that could run jobs has a `worker_token`, which keeps lane jobs out of `yardd`'s process.
  It refuses a `key_path` too: both App keys are `key_credential`.
  It names all faults and their settings together; a refused reload leaves the running config in force.
  A role with activations off needs no account, and no GitHub App is required when no repo is configured.
  Other accounts on macOS and Linux are unchanged.
  A Mac home therefore has no "unset" stage: every activating role has its own account from the first start, and the undo in point 9 below does not apply.
  `key_path` stays for tests and a scratch setup, which run as another account and are not a Mac home.
- With no session running as `yardd`'s user, `enforce = "on"` can be set from the first day.
  The setup writes it into the first config, so it is on from the first start (setup.md section 1).
- A Time Machine backup copies the keys.
  The setup tells the person so and gives the command that leaves the folder out (`sudo tmutil addexclusion -p /etc/yard/credentials`, UNVERIFIED for a folder of another owner).

What was tried on the Mac (macOS 26.6, 2026-12-24), with accounts it already had and no admin rights: the worker's token is a 0400 file owned by `yard-worker`.
The worker, a launchd daemon running as that account, reads and uses it with no login session.
The lane account, which is in the group `yard-worker` and can list the folder, was refused with "Permission denied".
That is the shape the keys take.
UNVERIFIED: the same with `yard`'s own folder and with role accounts, since making accounts needs an admin.
To run it, save this as `keytest.sh` on a Mac that holds nothing of value, with two ids that `dscl . -list /Users UniqueID` does not show, and run `sudo sh keytest.sh`:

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

It should end with `PASS`: `yt-a` read the key (exit code 0) and `yt-b` was refused (1).
A job that does not load or finish, or ends another way, prints `FAIL`, and the script removes what it made either way.

Rejected:
- A program running as root that hands `yardd` the keys at start, or copies them to memory: `yardd` reads a key again for each signature, so the copy must stay readable to `yard` anyway, and the Mac gains a root process of ours that never ends.
- The system Keychain: it decides by program and signature, and yard's builds are not signed for it, so each update would ask again with nobody there to answer.
- The key in the plist: any account can read a plist.
- Files owned by root with group `yard`: works, but rests on that group never gaining a member.

#### Logins

A daemon has no login Keychain, so a role's tool must keep its login in a file in the role's home, as a lane's does (worker.md section 7, D-1254-1), or take a key from the role's own `harness.env` (0600).
From each tool's own pages, read 2026-12-24 (among them code.claude.com/docs/en/authentication, learn.chatgpt.com/docs/config-file/config-reference.md and antigravity.google/docs/cli/install; Pi's `providers.md` was read for releases up to 0.83, not the newest), and from INSTALL.md section 11 for Fiber:

| Tool | Login without a Keychain | For a role on a Mac home |
|---|---|---|
| Claude Code | `CLAUDE_CODE_OAUTH_TOKEN`, made with `claude setup-token`, good for a year | Supported. Mac lanes run on it |
| Codex | `~/.codex/auth.json`, with `cli_auth_credentials_store = "file"` | Supported once yard has a driver for it (harness.md) |
| Fiber | A file under `~/.fiber/credentials/`, from `fiber login codex --device` | Supported, with a hub daemon for that account |
| Pi | `~/.pi/agent/auth.json` (0600), written by `/login`; or a provider's key in the environment | Supported by its pages; UNVERIFIED in a service account |
| Antigravity | An account login goes to the Keychain, with no file form given. An API key (`GEMINI_API_KEY`) works without one | Unsupported with a subscription. With an API key, UNVERIFIED |
| Grok Build | `grok login --device-auth`, seen to work for a lane's account on Linux. Where it keeps the login on a Mac is UNVERIFIED | Unsupported until shown |

- An unsupported tool is refused for a role on a Mac home, by name, in the config check and by `yard doctor`.
  Antigravity remains unsupported until its API-key login has been verified there; a supported tool marked UNVERIFIED is accepted.
  Yard does not unlock a Keychain, log an account in, or run the tool as the person.
- On yardd's own machine the person makes each login once per account, so a home with four roles on Claude Code has five tokens, the lanes' included.
  On any other machine its roles share one Claude sign-in, which `deploy/role-machine.py sign-in <host>` gives to each role account (t-3458; [role-machines.md section 4](../role-machines.md#4-accounts-and-access)).
  Every other tool's login there is still one per account.
  `yard doctor` says when a login is missing.
- Seen on the Mac: a Claude Code lane session belongs to launchd's `System` domain and has only the system Keychain.
  A person was logged in on the screen then, so the case with nobody logged in is likely and UNVERIFIED, and so is a role's long session resumed over days.
  To test it on the clean Mac below, load a daemon as a role's account, with `StartInterval` 3600, `HOME`, a `PATH` that finds `claude`, and its log in the role's home, that runs these two lines.
  Restart, log nobody in, and read the log a day later:

```sh
stat -f 'screen: %Su' /dev/console        # root means nobody is logged in
. ~/.config/yard/harness.env; export CLAUDE_CODE_OAUTH_TOKEN; claude -p --resume "$(cat ~/session-id)" 'Say how many times I have asked you this.'
```

`~/session-id` holds the `session_id` that `claude -p --output-format json 'Remember this conversation.'`
printed, run in the same folder.
Each run should print `screen: root` and a count one higher.

#### Updates and undo

`yard deploy start`, the fifteen minutes to keep or undo, and `yard deploy rollback` work as on Linux (worker.md section 9a).
The helper is the same program, run by `dev.yard.update`.
It changes as follows:

- Its config may name `store` and `socket` on macOS, and having both makes the Mac yardd's host.
  The request file is then `yard`'s, as on Linux.
  Paths are written `/private/var/...`, because `/var` is a link on macOS and the helper follows none.
- `services` lists, in the order they are started: `dev.yard.yardd`, each role runner, `dev.yard.runner`, `dev.yard.worker`, then the review pair.
  They are stopped in the reverse order.
- Copying and undoing the store need no macOS form: the helper stops `yardd`, takes the store's lock, copies the database with its `-wal` file, and lets the new `yardd` migrate.
  An undo puts both back before the old `yardd` starts.
- Asking `yardd` which build it runs does need one.
  On Linux the helper opens the socket's folder and connects through `/proc`.
  On macOS it checks that no folder in the path is a link or writable by any account but root and `yard`, enters the socket's folder, connects by the bare name, and checks that the other end runs as `yard`.
- Power cut.
  launchd starts the helper and every service together.
  The gate reads `state.json`, finds the unfinished install, and ends each service before it opens anything; launchd tries again every 5 seconds.
  Meanwhile the helper undoes the install, store included, and starts the services itself.
  So no build ever opens a store that another build left half migrated, and one whole build is left.
  Linux gets this from its order at boot, a Mac from the gate alone, so ticket 8 cuts the power at each step.
- While the disk is locked after a restart (below), none of this runs.
  It starts when the disk is unlocked.
- A changed plist, helper or helper config is a step by hand for the person, as on a lane host.

#### Sleep and restarts

A sleeping Mac runs nothing of yard: no job, no alert, no phone app, no console.
Everything stops where it is and goes on at wake.

- Asleep for less than the lease (2 hours unless set): jobs go on.
  A connection to a model or to GitHub has likely dropped, and is tried again by the tool or yard.
- Asleep for longer: the lease is a time on the clock and passes during sleep.
  The supervisor sees it within 10 seconds of the wake and stops the job as `lost`; the conductor starts it again and does not count it as a try.
  The branch and worktree are kept.
  If the worker renews the lease first, the job goes on instead: both are safe, since nothing else could have taken the ticket meanwhile.
- Reminders and timed activations that fell due during sleep run once at wake.
  The helper's fifteen minutes count time awake (UNVERIFIED), so a sleep in the middle of an update does not undo it.
- A laptop with its lid closed sleeps, on battery always.
  Yard does not hold the Mac awake.

After a restart, a Mac with FileVault on keeps its disk locked until someone types a password.
Until then no service has started, so yard is down and cannot say so.
"Nobody has to be logged in" holds from the unlock on: the person may unlock and log out again.
On macOS 26 with Remote Login on, the unlock can be done over SSH, with a password.

The person is told all this, by the setup before it installs and by `yard doctor` afterwards.
Each line gives a fact about this Mac and a command to run, and yard runs none of them:

| `yard doctor` finds | It says |
|---|---|
| The Mac sleeps on power (`pmset -g custom`) | Work stops when this Mac sleeps. To keep it awake while plugged in: `sudo pmset -c sleep 0` |
| It is a laptop | On battery, or with the lid closed, it sleeps and yard waits. To see its sleep settings: `pmset -g custom` |
| FileVault is on (`fdesetup status`) | After a restart yard starts only once someone has unlocked the disk. For a planned restart, `sudo fdesetup authrestart` unlocks it once |
| macOS installs updates by itself | It may restart in the night, and yard then waits for the unlock. To see the setting: `defaults read /Library/Preferences/com.apple.SoftwareUpdate AutomaticallyInstallMacOSUpdates`. To change it: System Settings, General, Software Update |
| It does not start after a power cut (`pmset`, `autorestart`) | To start it by itself: `sudo pmset -a autorestart 1` |

These are notes, not failures: `yard doctor` still passes.
Turning FileVault off is never suggested.

**The outage line.**
The rule holds for a wake and for a start, on a Mac and on Linux.

- A gap is more than 60 minutes on the wall clock between two times `yardd` recorded.
  Exactly 60 minutes is not a gap.
- Only the last such gap is kept.
  It shows until 24 hours after yard came back.
  A later, shorter gap does not replace it.
- A clock set back makes no gap.
- The record is `yardd_runs` (worker.md, section 6b): no timer of its own.
  For a wake, a run compares the old `last_seen_at` with now, read before it is overwritten; both writers (`yardd_ticked` and `seen_now`, in `src/store/waits.rs`) do this, so a write before the tick after a wake still keeps the gap.
  For a start, at a run's first tick, the largest `last_seen_at` of earlier runs that ticked is compared with now; a run that never ticked does not count, so a crash loop cannot hide a gap, and with no earlier run that ticked there is no gap.
- The gap is kept in a one-row table, `yardd_outage` (`from_ms`, `to_ms`), written in the same transaction as `last_seen_at`, so a restart keeps a gap found after a sleep.
- It shows as "Nothing ran from <time> to <time>."
  in the console's time zone, on `/pause` under its state line and in `yard status` (contracts.md, Service).
  Where it comes from is console-api.md (`GET /api/status`, and the `/pause` row).

#### Checks

- `yard check-perms`, run with `sudo`, checks a Mac home in full: the lines for yardd's host are no longer skipped there.
  It expects the keys' folder to be `yard`'s and not root's, fails on an access list (`ls -le`) on the keys, the store or a token, and lists each role's home, socket folder and group.
- `yard doctor` adds: every plist is loaded and runs as its account, the build each service runs, a login for each role's tool, a tool a Mac home does not support, and the notes on sleep and restarts.
- `deploy/macos/check-home.sh`, new, is to a Mac home what `check-lane.sh` is to a lane host.
  As root it becomes each account in turn, with that account's real groups.
  It first shows that the right account can reach a thing, so a refusal means something, then that these fail:

| From | Must fail |
|---|---|
| Each role, `yard-lane`, `yard-worker` and both review accounts | Reading the store, a backup or an App key; `sudo -n true`; listing the person's home; opening the person's Keychain file; listing each folder shared with File Sharing |
| Each role | Reading another role's home or token, the worker's token or a lane worktree; connecting to another role's runner; writing its own charter |
| `yard-lane` | Reading the worker's token or a role's home; writing the lease; connecting to a role's runner |
| `yard` | Listing the person's home; opening its Keychain file; `sudo -n true` |
| The person, without `sudo` | Reading the store, a key or any token but its own |

- A clean Mac is a macOS virtual machine on a Mac with an Apple chip, made with a tool on Apple's Virtualization framework such as `tart` or UTM.
  One image is kept with macOS set up and nothing of yard, and each run starts from a copy.
  Apple's licence allows two at once on one Mac (UNVERIFIED).
  A virtual machine shows accounts, keys, services, updates and a power cut.
  Sleep, the lid and FileVault need a real Mac, once by hand before 1.0.

#### Moving between a Mac and a Linux home

1.0 does not support it.
A backup restores onto the same home, or onto a new one of the same kind set up with the same accounts, paths and host names (INSTALL.md, "Restore").

The store itself is one SQLite file that either system reads.
What does not come with it: tokens are bound to account numbers, the config and the store hold host names and full paths, saved conversations and logins sit in the roles' homes, the keys are not in the backup, and passkeys belong to the console's address.
A command for it waits until somebody needs one.

#### The tickets

Paths are under `yard/`.
"Needs" names what must be merged first; numbers are rows of this table.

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

t-1733 (whether a role can loosen its own Claude Code rules) is not needed first.
Its answer would hold on a Mac too, where Claude Code's system-wide settings are at another path.
