### A Unix user per role

Decided (P-12472, ratified with conditions in P-12474; D-1727-1) and built on Linux (t-2000; the setting is `account` on `[roles.<name>]`, roles.md section 7).
A role's sessions run as `yard` until its account is set.
Each role that yard starts and whose account is set runs in its own account, through its own runner.
This part is written for Linux.
A Mac home follows it with launchd in place of systemd, and with every role's account set from the first start (yardd's host (a Mac), above).

1. Account.
   `yard-role-<name>`, home mode 0700, in `yard-clients` and a group of its own, whose only other member is `yard`.
   It has no sudo and is never in the group `yard` or `yard-worker`.
   The chief of staff's own session is unchanged.
2. Runner.
   One system unit per role runs the existing `yard runner --confined` as that account, on its own socket, mode 0660 with the role's own group; `yard-clients` never opens it.
   It accepts connections only from `yardd`'s user.
   Refusing only its own uid, as `--confined` does for lanes (worker.md), is not enough: one role could drive another's runner.
3. What goes through it.
   Start, stop, messages to a running session, results, and finding running sessions after a `yardd` restart.
   The role's plain helper jobs run there too.
   `yardd` opens no file in a role's home.
   A `--slot` helper goes to its lane host.
   A runner that cannot be reached is a failed start that names it; `yardd` never runs the job itself (D-1729-1).
4. Token.
   Each session's token is bound to the role's account and used over the local socket, not the network address.
   It is refused from any other account.
   Built (t-1999): the store issues a session's token with or without an account's uid (`Store::issue_activation_token_for`), both transports hold a bound one to this rule under every `enforce` value, and `yard credential --socket` sends it to the socket.
   A session of a role whose account is set gets a bound token (t-2000); every other session's is unbound, as before.
   The job runs with `YARD_URL=socket`, so its `yard` uses the socket even where the config it reads sets `[client] url`.
5. Files the role may read but not change.
   Its charter, the authority file, and the hooks and permission rules `yardd` writes for each session.
   They sit in a folder `yardd` owns, outside the role's home: `.activations/<role>` beside the charter (roles.md section 7).
6. Files the role owns.
   Job folders, temp, saved conversations and saved memory, its tool's login and its own clone of each repo it uses.
   Conversations move with the role.
   At the move an admin copies the role's saved conversations and saved memory, and only that role's, to its new account, as root and while none of its sessions run, with `deploy/copy-role-conversations.py` (built, t-1998; INSTALL.md, "Copying a role's conversations").
   Only Claude Code's conversations and memory are copied: a conversation held on another tool stays behind, and its subject's first session in the account starts fresh with a full brief.
   `yardd` does not do the copy, since it opens no file in a role's home.
   The next activation on a subject follows the usual resume rules (`roles.md` section 3, Resume): it resumes the copied conversation, and starts fresh with a full brief if that fails.
   Resuming from another account is untested until the VM proof below.
7. Building.
   Role accounts get no Rust tools and no access to lane worktrees.
   A role that must build uses `yard job run --slot`.
8. Keys and settings.
   Every role account, not only Fiber's, has its own SSH key for its test machine: `fiber-qa` for Fiber's role and `yard-test` for yard's.
   It also has the matching SSH config block, with its `IdentityFile` path changed to that key, the `known_hosts` entries, and the `.gitconfig` settings: name and email, the `yard credential` helper, and the rewrite from SSH to HTTPS.
   Each key leaves `yard`'s home only after login works from the new account, and for `fiber-qa` a test push too.
9. Switch, on a Linux host; a Mac home has no unset stage.
   Fiber's role moves first.
   Yard's role follows after a day without trouble, so it can still fix yard if the first move breaks something.
   A per-role setting names the account.
   Unset means the role runs as today, so roles move one at a time.
   A change to a role's account is refused while one of its sessions or plain helper jobs runs, naming it.
   A kept helper counts until `yardd` has recorded its end; a `--slot` helper does not count (D-1729-1), nor does a `--edit` job, which runs in `yardd`'s account (harness.md, Edit mode).
   Undo: with `enforce` `off` or `warn`, unset the role's account setting.
   With `enforce = "on"`, turn `enforce` down first.
   Before going back to a build that does not know the setting, take the setting out.
10. Enforcement.
    `enforce = "on"` is refused unless every role with activations on has an account distinct from yardd's user and every other activated role's account.
    The error names the role and asks for a distinct account or for enforcement to be turned down.
    This also prevents removing an account while enforcement is on.
    The chief's own session is not started by yardd and is not counted.
    `yard check-perms` checks each configured role account's home (owner and 0700), runner socket (account and its group, 0660), and membership of its own group and `yard-clients` only, never `yard` or `yard-worker`; missing account information is reported as cannot-check.
11. Tools with no permission reviewer.
    A role may run on one only with its account set and `enforce = "on"`; config load refuses it otherwise (D-1780-1; harness.md, "What limits a role with no reviewer").

Deploys: before the first role moves, every role runner is in the update helper's `services`, behind its gate, and checked by `yard doctor`.
On Linux the helper installer discovers enabled role runner instances, adds any missing ones without removing or reordering existing services, and installs each instance's gate.
Deploy and rollback restart them; running role sessions survive.
The gate keeps them down during an unfinished install.
Doctor names and fails a missing or down runner, a running runner on a different build from `yardd`, and an instance absent from the helper's `services`.
It says when it cannot read the helper config or determine a running build rather than claiming that check passed.
The helper config is root-only, so a doctor without access cannot check its services.
Before returning to a build that does not know the role account setting, remove that setting first.

Proof on the VM, before rh2.
From a role account, each of these fails: reading the store, the keys, another role's home or a lane worktree; connecting to another role's runner; using another role's token; ratifying its own decision; and changing its charter.
A session can be stopped, messaged, and picked up after a `yardd` restart.
A deploy and a rollback are each made while a role session runs: the session survives both and the runner ends on the right build.

`deploy/check-role-accounts.py` is that proof ([INSTALL.md](../../../deploy/INSTALL.md#checking-the-role-accounts) has its flags).
Its waits for session replies and the lost-conversation sessions allow 35 minutes, covering the default 30-minute activation limit and delivery time.
It also covers the lane runner, the authority file and the session settings.
A probe that could not run is a failure, never a pass.
A read probe only opens, a change probe writes nothing, and the token probe uses only a throwaway session the script started, never printing its token.
It stops the sessions it started and deletes the files it made; its throwaway board posts stay, since the board keeps every post.
It refuses a store holding any ticket, where only its read-only checks may run.
Deploy and rollback are opt-in, as is each conversation test below.
Every run without `--read-only` needs a real harness login in both role accounts, and `--moved-conversation` also in `yardd`'s account; without one the script names it and stops before it posts or starts anything (INSTALL.md, "Logins, by flag").
It creates no account, login or long-lived token.
It is built against fakes; yard's role runs it on the VM.

Two more tests, both passed before any role moves.
Each needs a real harness login on the VM, which needs the owner's yes first:
- A conversation started under the old account resumes in the new one with its memory.
- A conversation is deleted on purpose, and the role starts again from yard alone.
  What it no longer knows is listed, and whatever matters becomes a ticket on what yard keeps.

Not closed by this: a role can still change its own tool's settings in its home, as it can today.
How far a root-owned file would close it for Claude Code is below (Managed settings and the role rules).

Cost: one login per role to the tool it runs on, done by the owner.
Creating the accounts, logins and tokens is on the keep list, so nothing is created on rh2 until the owner says yes to that exact question.

### Remote role command relay

Built as an inactive transport foundation by t-2834, following [role-machines.md section 3](../role-machines.md#3-remote-yard-commands-and-credentials).
This does not enable remote placement; the remaining role-machine tickets and chosen tool's role support still gate it.
Existing local roles, including the legacy shared account, keep their token and socket behavior.

A remote activation's grant is a uid-bound token with an explicit `scope.relay` route: role, activation, job key, host, placement generation, account, runner and mapping revision.
Helpers have distinct job-bound grants; a kept helper's grant can outlive its parent but never its own job.
Issuance and use require identity enforcement `on`, a live job and the unchanged stored route and account mapping.
A stopped activation's relay tokens are revoked immediately, before process termination is acknowledged.
Expiry, explicit revocation, a fenced placement or a changed mapping refuses use.
Renewal must pass the same immutable-route check.
The slot-guard cleanup exception remains: a retired helper grant may free only its own job's slots through the same attested relay, with enforcement on and the unchanged host, uid, placement and account mapping.
It allows no other command, and never works through direct socket or TCP bearer presentation.

The provisioned account runner creates a private, job-specific CLI socket and sets the job's `YARD_URL=unix://<absolute socket>`.
It checks the kernel peer uid before reading a request.
Only the administrator-installed role mapping selects the worker's runner socket; its root-owned 0640 mapping is readable by the service peer's primary group, not writable by the service or role.
The worker checks that socket's peer uid and sends requests on its current authenticated host link.
Neither the CLI frame nor a remote uid alone establishes host identity.
Direct socket and TCP presentation of a relay token is refused under every enforcement mode.
`yardd` resolves the original role/helper actor through normal command authorization; token-use audit retains the host, activation and job key, and command records retain the caller.
The token and uploaded bytes are omitted from relay-frame debug output.

The relay carries the existing bounded JSON CLI framing, including waits and stdin file uploads; it runs no shell or arbitrary network forwarding.
Losing the worker link closes the relay and drops outstanding requests without replay.
Lifecycle installation/reconnection of the relay belongs to the later remote lifecycle ticket, not local activation startup.
No worker token or yardd store access reaches the role account.
Code already running as that account retains its permitted role authority until revocation; a trusted worker or machine root can impersonate its host's live relay assertions, not another host or owner.

### Managed settings and the role rules (2026-12-24)

The question (t-1733): can Claude Code's managed settings, in a file only root can write, hold the permission rules of role sessions once roles have their own accounts?
On Linux the file is `/etc/claude-code/managed-settings.json`, with fragments in `managed-settings.d/` ([managed settings](https://code.claude.com/docs/en/managed-settings)).

**Answer: deny, ask and hooks, yes.
Allow and auto-mode rules can be written there, but a role can still add its own.**
The file is one policy for every account on the host.

**Evidence.**
"Docs" is the published documentation read on 2026-12-24, which describes releases newer than the one tried.
"Trial" is Claude Code 2.1.337, the version the harness contract tests were recorded on (yard pins none: harness.md), run with `-p` in a throwaway `bwrap` sandbox with its own `/etc` and home, against a local fake model API.
No real host's settings were read or changed.

| yard's rule | Can the file hold it? |
|---|---|
| Deny, ask | Yes. A deny at any level cannot be overridden ([permissions](https://code.claude.com/docs/en/permissions)). Trial: a managed deny beat allow rules from the user, trusted project, local, `--settings` and `--allowedTools`; a managed ask beat a user allow. |
| Allow | Yes, but lists from every level add up, so a role can add more. `allowManagedPermissionRulesOnly` drops every other level's allow, ask and deny ([settings reference](https://code.claude.com/docs/en/settings-reference)), those `yardd` passes included (docs; the trial showed the dropped allows). |
| Hooks | Yes. Trial: a managed `PreToolUse` hook that blocks still blocked with `disableAllHooks` set by the user, project or `--settings`. `allowManagedHooksOnly` stops other hooks (trial: a user hook), so it would stop the compaction hooks `yardd` writes (roles.md; docs, [hooks](https://code.claude.com/docs/en/hooks)). |
| Auto mode (`autoMode`) | Entries yes, a fixed set no. Levels are combined and a later `allow` can override a managed `soft_deny`; the docs call this not a hard boundary ([auto mode](https://code.claude.com/docs/en/auto-mode-config)). Trial: user and managed entries were both in the merged rules, also under `allowManagedPermissionRulesOnly`; project and local entries were not. A list without `"$defaults"` replaced the built-in one. |

Today `yardd` writes no allow or deny rules of its own for a session.
It passes the owner's auto-mode rules and authority file to activations with `--settings`, and writes the compaction hooks (roles.md).

**Does it win, and can it be turned off?**
- Managed settings rank above the command line, local, project and user settings ([settings](https://code.claude.com/docs/en/settings)).
  The documented exceptions for lower levels are for stricter values, and none removes a deny, ask or hook.
- Trial: the managed deny held with `bypassPermissions`, `--dangerously-skip-permissions`, `--permission-mode auto` (yard's mode), `--bare`, `--safe-mode`, empty `--setting-sources`, and another `HOME`, `CLAUDE_CONFIG_DIR` or `CLAUDE_CODE_MANAGED_SETTINGS_PATH`.
- A pattern rule is not a boundary.
  Trial: with `Bash(touch:*)` denied, `/usr/bin/touch` was blocked, but `sh -c 'touch …'` and a `python3 -c` that made the file ran.
- A hook's script gets the role's environment.
  Trial: a hook that called `id` by name was fooled by a `PATH` in the role's user settings; `/usr/bin/id` was not.
- It binds Claude Code only.
  A program the role runs that is not Claude Code, or an altered copy of Claude Code, does not have to read the file.
  The other harnesses are not covered.
- Server-managed settings from a claude.ai Team or Enterprise organization rank above the file, which is then ignored apart from a few keys ([server-managed settings](https://code.claude.com/docs/en/server-managed-settings)).
  UNVERIFIED: whether any account a role uses, or could log in to, delivers them.

**Who it binds, and can roles differ?**
Every account: lanes, review runner, roles, the chief, the owner's own sessions on that host, and activations.
Allow rules or the owner's auto-mode rules there would widen all of them, lanes included.
The two "only" locks would drop the owner's own rules and hooks.
The chief has sudo, so root ownership does not stop the chief's session changing the file.
A static file has no per-account part, but two things can tell accounts apart:
- A hook that tests `/usr/bin/id -u`.
  Trial: it blocked one uid and not another.
- [`policyHelper`](https://code.claude.com/docs/en/settings-reference#policyhelper), a root-owned program the file names, which prints the managed settings at startup.
  Trial: it gave one uid a deny, or the rules lock, and another nothing.
  A `PATH` in user settings did not fool a helper that called `id` by name; one in the process's environment did, so it needs full paths too.

**A version update, or a broken file.**
The file is outside the install, so an update leaves it.
What a release does with a key or a bad value has changed between releases ([managed settings](https://code.claude.com/docs/en/managed-settings), "Invalid entries"), so a deny needs trying again after an update.
Trial on 2.1.337:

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
- A root-owned `policyHelper` that emits, for `yard-role-*` accounts only, the deny and ask rules of that role, and nothing for any other account.
  Those rules then also bind a session the role starts itself, without `yardd`'s flags.
- No allow rules, no `autoMode` and no `disableAutoMode` in it (the last would leave yard's auto-mode sessions waiting for approval; trial: the command then needed approval).
- No "only" lock yet.
  Locking role accounts would stop a role adding allow rules and hooks, but the helper would then have to emit every rule and hook `yardd` gives the session.
- The gap that stays: a role can still widen its own allow and auto-mode rules.
  What protects the host is the role's Unix account, not these rules.
- The cost: a helper that fails stops Claude Code for every account on the host.

UNVERIFIED: the Mac (its file is under `/Library/Application Support/ClaudeCode/`); interactive sessions; releases other than 2.1.337; how a real auto-mode classifier weighs the combined rules (only the combined list was read); a real root-owned file (the trial used a read-only mount); whether a role's own hook or mod can rewrite a tool call to get past these rules.

### Lanes share one user

Lanes on a host share one user, `yard-lane`:
- Lanes can read and write each other's worktrees and read each other's lane tokens from `/proc/<pid>/environ`, so one lane can act as any other live lane on the host: post in its name, push its branch, unpark it, get a lane-scoped GitHub token for its repo.
  No lane can read the worker token, a role token or the review worker's token, which sit with other users.
- This is accepted: a borrowed lane token carries only the lane permission set, every request is recorded with the token's identity and address, and a push to another lane's branch shows in that lane's diff and goes through the review worker's review of the pushed commit.

### The Mac, a lane host like the others

This part is about a Mac whose yardd runs on another machine.
A Mac that is yardd's host too is above, "yardd's host (a Mac)"; its worker and lanes run as here.

The Mac is installed as a box is (t-1254, INSTALL.md section 11): its own `yard-worker` and `yard-lane` users, made with `dscl`, neither in `staff` or `admin`; the worker and the runner as launchd daemons; every job, check and git command as `yard-lane`.
A Mac lane reaches what a lane on any host reaches: other lanes' worktrees and lane tokens on the Mac.
It cannot read the worker token, write the lease, list the owner's home or open the owner's Keychain (`deploy/macos/check-lane.sh` shows each).
The store, the App keys and the role tokens are on yardd's host only, and the Mac's git uses 1-hour tokens from `yardd` (worker.md section 3).
So the Mac sets `only_marked = false` and claims any ticket, `outside` ones included.

The harness logins on the Mac are files under `yard-lane`'s home, mode 0600, which the owner makes: a daemon has no login Keychain (worker.md section 7, D-1254-1).
A harness with no file login is in the Mac's `refuse_harness` and runs elsewhere.

A host whose jobs run as a user that can read more than a lane may, such as the owner's own account, sets `only_marked = true`.
`yardd` enforces three rules at claim for such a host:
- A host takes a ticket only when its worker config says so.
  A host with `only_marked = true` is offered only tickets carrying the mark `host:<name>` (`yard ticket mark <id> host:<name>`, role or admin).
- A host with `only_marked = true` is never offered a ticket whose text came from outside the team.
  A ticket records `outside: true` when its GitHub issue's author is not the owner, a yard App or a configured role, or when any comment folded into its brief (a ruling or plan comment) was not written by the owner, a yard App or a configured role (move.md section 3: a login not on the repo's `team_logins`, which holds the owner's, the yard Apps' and the roles'; a comment the brief does not carry is not read).
  Outside text is how a lane is talked into misusing the account it runs under.
- Git on every lane host uses tokens from `yardd` (worker.md section 3), so a lane's push comes from the agents App and needs no login the host holds.

The `host:` mark:
- A ticket carries at most one `host:` mark.
  Marking again replaces it.
  `yard ticket mark <id> host --clear` removes it, as `not-harness` clears.
- A `host:<name>` label marks its ticket (t-2903).
  On each tick `yardd` marks an open ticket that carries one such label and no mark, with the refusals of `ticket mark` below, and moves a ticket placed elsewhere as that command does.
  Only a label a role or admin set, or one the import or poll carried from the ticket's GitHub issue, marks: a label a lane supplied, or whose setter yard cannot tell apart from a lane's (every label set before this rule among them), does not, until a role or admin adds it again.
  An existing mark is kept, whatever the labels say: the rules on unknown, refused and doubled labels only decide whether an unmarked ticket gets a mark, and never clear one.
  An unmarked ticket with two host labels, a host not in `[hosts]` or a refused mark stays unmarked, and `yard ticket show` says why.
  A mark set or cleared by hand is not undone while the ticket's host labels are unchanged.
- On a host that also takes unmarked tickets, a ticket marked for it gets the next free lane, job slot or build slot there before unmarked tickets of its priority (order.md section 3, A ticket marked for a host goes first there).
- `ticket mark` refuses, and writes nothing, what it can know when the mark is set: a `<name>` that is not a configured host, a host that does not serve the ticket's repo, and an `outside` ticket marked for an `only_marked` host.
- What can only be known later is recorded when the ticket is passed over at placement: the host is down, its caps are full, or the ticket became `outside` after it was marked.
  `yard ticket show` and `yard status` print that reason, for example "held for host <name>: down".
  A marked ticket that cannot be placed is never silent.
- The three rules bind every path that claims, an explicit `yard run` and an asked host included.
  A claim that breaks one is refused with the reason and writes nothing.

The Mac's worker and runner are launchd daemons, `deploy/launchd/` (worker.md section 7).
