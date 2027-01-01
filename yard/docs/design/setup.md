# Design: from one command to a chief who sets up yard

Status: design.
Built: starting without GitHub (section 8), the public release producer with candidates, numbers, notes and check records, Linux ARM artifacts (section 1), and `yard-setup base`, review trust, `status`, and Claude Code login for the lane, review runner and chief.
Base installs a separate chief account, charter, desk, role and UID-bound token, with a one-way sudoers rule.
`yard-chief` starts or resumes that session without `yardd` or `yard`; `yard-setup token chief` replaces its token.
The interview and remaining setup design are not built.
OPEN marks an undecided point.
UNVERIFIED marks a claim nobody has checked.

Planned again since 2026-12-30: this setup design is for anyone to use, on Ubuntu first, with a Mac as a possible sole home.
The Mac setup is not built as a whole: the account installer and sleep advice are built (identities.md section 3).
What is built stays true.

A person runs one command.
A short script installs yard, asks for admin rights once, asks which agent tool to use and logs it in.
Then it opens a chat with the chief of staff, who interviews the person and finishes the setup with them.
The same chief is there afterwards, for as long as yard is.

What is settled:

- The script is short and fixed.
  Whatever needs a conversation is the interview's.
- The chief is there by default and stays outside yard, so it works when yard is down (roles.md sections 1 and 8).
  Its role has `activations = false` and `chief = true`.
- The chief has no admin rights.
  Upgrades and undo go through the update helper.
  For anything else that needs admin rights the chief writes the command and the person runs it.
  A person may grant their chief admin rights themselves; yard never does it for them.
- Keys and logins are typed into hidden prompts, never into the chat.
- Setup can stop at any point and carry on another day.
- Each role has its own account and its own login.
- The chief asks before extra spend, permanent deletion, touching logins or keys, and loosening a permission.
- A new repo starts with tests, review and the owner's approval before a merge all on.
- Yard's home is one Linux machine or one Mac (identities.md section 3, "yardd's host (a Mac)").
- One model family is enough.
  Yard running with no repo is a finished, valid stage.

Words used here:

| Word | Means |
|---|---|
| The person | Whoever installs yard. In yard's own terms, the owner |
| The home | The machine `yardd` runs on. Here it is also yard's first lane host |
| The script | `install.sh`, the one command. It runs once, and again for a repair |
| `yard-setup` | A small program root owns, which the person runs with `sudo` (section 5). It does every step that needs admin rights, for the script and later |
| `yard-chief` | The command that opens the chief's chat. Also the name of the chief's account |
| The tool | The agent tool the person picked, one of six (section 3) |
| The second terminal | Another terminal window, logged in as the person. Commands and hidden prompts go there, never in the chat |

## 1. The script

```sh
curl -fsSL https://github.com/<yard's repo>/releases/latest/download/install.sh | sh
```

The script is an asset of a public release.
It names its own release's commit and the SHA-256 of every file it downloads, so the script and the build cannot come from two releases.
Its whole body is one function called on the last line, so a download cut short runs nothing.
It reads answers from `/dev/tty`, since its standard input is the script itself.

Today the release producer can make public release drafts from CI artifacts; it reports that the installer is not built.
The updater still downloads CI artifacts, not public releases.

### How a release is made

A person makes a release with `release.sh`, which starts `deploy/release.py`.
The number and the notes are release.md section 2.

```sh
sh yard/deploy/release.sh <commit> vX.Y.Z-rc.N     # a candidate's draft
sh yard/deploy/release.sh --publish vX.Y.Z-rc.N    # published as a pre-release
sh yard/deploy/release.sh <commit> vX.Y.Z          # the final draft, on the last candidate's commit
sh yard/deploy/release.sh --publish vX.Y.Z [--owner-yes "Codex=P-12"]...
sh yard/deploy/release.sh --discard <tag>
```

`--checks <file>` names the local record file; without it, `checks.jsonl` in the current directory.

Both kinds of release need a commit on main with a green main push run and a passing `check-macos`.
The producer refuses a tag that is not `vX.Y.Z` or `vX.Y.Z-rc.N`; an existing tag or release; a commit off main; a red run; a number that is not the one in `yard/Cargo.toml`, `yard/harness/Cargo.toml` and `app/Cargo.toml` at that commit; and missing notes or a missing part of them.
All checks happen before a draft is created.

A candidate's programs and briefs come from that run's build files, which must not have expired, and its units, plists, helper, starter and setup files from that commit, not the checkout.
It refuses a digest mismatch or a runnable program reporting a different commit.
Each available system has an archive.
Missing ARM builds and the installer are reported; when the installer exists it is filled with the commit and checksums.

A final release takes no file from CI.
It fetches the files of the highest-numbered candidate, which must be published and on the same commit, checks them against its `SHA256SUMS`, and puts them up unchanged.

`SHA256SUMS` names every other file but `checks.jsonl`, which grows until publishing.
It is uploaded after the files it names, so an interrupted upload cannot be published.
Publishing lists releases to find exactly one matching draft, verifies the exact set of files and their checksums, refuses an existing git tag, and for a final release refuses files that are not the last candidate's.
It writes the release's text again, from the notes and the newest records.
Discard also finds exactly one matching draft and never deletes a published release.
A draft is not the latest public release.

### Check records

`checks.jsonl` holds one JSON object per line and per check.
`deploy/checks_record.py` owns the format; a script that runs a check adds its line with `add_line(path, commit, gate, result, versions, tool=None)`.

| Field | Holds |
|---|---|
| `commit` | The full commit, 40 hexadecimal digits |
| `gate` | `suite`, `interview-ubuntu`, `interview-mac`, `update-ubuntu`, `update-mac`, `tools` or `round` |
| `tool` | On a `tools` line only: `Claude Code`, `Codex`, `Fiber`, `Pi`, `Grok Build` or `Antigravity` |
| `result` | `passed`, `failed` or `not tested` |
| `date` | UTC, as `2026-12-30T12:00:00Z` |
| `versions` | An object, empty or with keys among `yard`, `ubuntu`, `macos`, `claude`, `codex`, `fiber`, `pi`, `grok`, `antigravity`, each a version that starts with a digit |
| `owner`, `post` | Both or neither, on a `tools` line: `owner said yes` and the post the yes was given in, as `P-12` |

The file is public, so a line names no machine, account or person, and a line with any other field or value is refused.
For each gate, and each tool, the line with the newest date for the commit is the result.

`release.sh` writes `suite` itself, and `eval/release_tools.py` the `tools` lines (release.md section 3).
`release.sh` reads the local file and the `checks.jsonl` already on the draft (for a final release, the candidate's too), puts the commit's lines back on the draft, and adds to the local file what it did not hold.
A candidate publishes with `suite` alone.
What a final release needs is release.md sections 2 and 3.

### Which machines

This is checked first, before a question, a download to keep, or `sudo`:

| `uname -s`, `uname -m` | Also needed | Then |
|---|---|---|
| `Linux`, `x86_64` | `/etc/os-release` says Ubuntu 24.04; systemd is running | Goes on |
| `Linux`, `aarch64` | The same, and a release with an ARM build. Without one it stops as below | Goes on |
| `Darwin`, `arm64` | Not under Rosetta; the person is an administrator of this Mac | Goes on |
| Anything else | | Stops with exit 1, having changed nothing |

An Intel Mac and a Mac shell under Rosetta both say `x86_64`.
`sysctl -n hw.optional.arm64` prints `1` on an Apple chip, which tells them apart; under Rosetta the script says to open a native terminal.
Windows people reach the script only through a Unix shell such as WSL or Git Bash.
WSL is refused too: its kernel release holds `microsoft`.

> Yard can't be installed on this machine: it is an Intel Mac. Nothing was changed.
> Yard needs Ubuntu 24.04, or a Mac with an Apple chip. A Linux machine of your own will do: run this same command there.

It also stops, with nothing changed, when it is run as root (the person's own account is needed for `sudo` and to open the chief), when there is no terminal, or when less than 20 GB is free.

### What it does

"Admin" marks what runs as root.
All of it runs in one `sudo` process, so the password is asked once.

| # | Step | Admin | Prints |
|---|---|---|---|
| 1 | Checks the machine (above) | No | `This machine: Ubuntu 24.04, 64-bit ARM. OK.` |
| 2 | Says what it will do: the accounts, folders, services and packages it adds, and that nothing leaves the machine but downloads and the tool's own login. On a Mac it adds the facts about sleep, FileVault and restarts, and the Time Machine command (identities.md section 3). Asks to go on | No | The list, then `Go on? [y/N]` |
| 3 | Asks which tool. It lists only those that run on this machine and can log in there (section 3), marks what is installed already, and says any of them will do | No | A numbered list |
| 4 | Downloads the release to a new private folder and checks every sum | No | `Downloaded yard <commit>. Checksums match.` |
| 5 | Asks for the password and runs `yard-setup base` | Yes | `sudo asks for your password now. It is the only time this script does.` |
| 5a | Packages: git, curl, zstd, and python3 for the update helper | Yes | One line per step from here on: `[done]`, or `[already done]` |
| 5b | The groups, accounts and folders, the chief's included | Yes | |
| 5c | The programs and briefs, and the tool, into `/usr/local` | Yes | |
| 5d | `/etc/yard`: `yard.toml` and a copy of it, `yard.toml.good` (section 5), `worker.toml`, `review-worker.toml`, `authority.md`, `auto-mode.json`, the chief's table and charter in `roles.d`, and an empty `repos.d` | Yes | |
| 5e | The services, started with no repo and no GitHub; then the worker's token and the chief's; last, review trust, and the review worker's token and its two services (section 4, step 7) | Yes | |
| 5f | The update helper, and its `--check` | Yes | |
| 5g | The rule that lets the person open the chief (section 2), and the spare file (section 6) | Yes | |
| 6 | Logs the tool in, in the chief's account | No (5g) | The tool's own login. `Logged in.` comes only from the check in section 3 |
| 7 | Opens the chief | No | `Setup is ready to go on. Come back any time with: yard-chief` |

`yard-setup base` needs Python 3.10 or newer available as `python3` before it starts.
Its chief check uses the standard `tomllib` on Python 3.11 and newer, or the release's bundled `tomli` on Python 3.10; it refuses another chief or an unreadable or invalid role file before changing the installation.
This compatibility does not change the supported Ubuntu version above.

The `yard.toml` it writes:

- `[repos]` with no entry, which config load takes (checked: `config ok: 0 routes`).
  Without the table at all, load fails.
- `[identity] enforce = "on"`, from the first start, so there is no later switch to forget.
  `yardd` starts with a configured worker token whose file does not yet exist, and `admin` can issue the worker's and the chief's tokens.
- `[models]` with the tool's own models, and `review_family = "prefer_different"`.
  `[models]` is required, and with one family and `"different"` load fails, so `yardd` could not start with a single login.
  This is a value to start with, not the person's answer.
  Nothing can be reviewed under it: there is no repo and launching is paused.
  The interview asks (section 4, step 3), and the first repo waits for the answer.
- `[alerts]` with `host`, `github_repo`, `ci_queued`, `activation_failed`, `token_cap`, `quota`, `idle` and `github` set to `chief`.
  `[tickets] unknown_filer` names `chief`.
  `base` never overwrites `yard.toml`, so an install made before this keeps its stand-in until its file is edited.
- `[service] worker_listen`, `[hosts.<name>] worker_token` and `[console] listen`, all on loopback.

### Running it again

It is safe, and it is the first thing to try after a broken install.
Each step looks before it acts:

- An account, group or folder that is right is left.
  One that exists with another owner or mode stops the script, which names it: it may be someone else's.
- `/etc/yard/*` is never overwritten.
  A missing file is written.
- The `yard.toml` it writes names the tool, and `yard doctor` needs it.
  So `base` refuses, before any change, a release folder with no `tools/claude` on a machine where `claude` is not installed.
  A release archive carries no tool; step 4 puts it in the folder.
- The accounts `yard`, `yard-lane` and `yard-worker` get the git identity `yard` (`user.name`) and `yard@localhost` (`user.email`), set as each account and only where unset.
  A value already there is kept.
- A token whose file is there and which `yard token list` shows as live is left.
- Missing or damaged programs are put back from the release that is installed.
  When this script's release is newer and `yardd` answers, the script says which build runs, asks, and starts the upgrade through the update helper, so there is an undo.
  It never writes a newer build over a yard that is down: that is a repair, and section 6's.
- A login that passes its check is not asked for again.
- It ends by opening the chief, who carries on where the state says (section 4).

A script stopped in the middle, by Ctrl-C or a power cut, leaves whole steps and at most one part-made step, which the next run finishes.
`yard-setup status` lists both.

### Every step of INSTALL.md

"Interview, by adding a repo" means the commands that add any repo do it (section 4, step 8).
"Not needed" says why.

| INSTALL.md | Step | Who |
|---|---|---|
| Before you start | A Linux host and a user with `sudo` | Script, 1 |
| | Admin rights on each repo | Interview, by adding a repo |
| | Logins for models of two families | Script for one; interview for a second, if wanted |
| | git, build-essential, curl | Script installs git and curl. build-essential: not needed, nothing is compiled. A repo whose checks need it: interview, by adding a repo |
| | rustup; a clone of yard's repo | Not needed: the release holds the programs, the units and the helper |
| 1. Binaries and briefs | Download or build `yard`, `yardd` and the briefs; install them | Script, 4 and 5c. Building by hand: not needed |
| | Later builds | The update helper (section 6) |
| | Yard's own repo's extra briefs and check line | Not needed: only for a yard that builds yard |
| 2. Users | `yard-clients`, `yard`, `yard-worker`, `yard-lane` and their memberships | Script, 5b |
| | `yard-role-<name>` for a role | Interview, by adding a repo: that repo's role gets its account then |
| 3. Directories | `/var/lib/yard/*` and the backup folder | Script, 5b. A second disk or another machine for backups: interview, step 6 |
| 4. Toolchain and harnesses | The repo's check tools | Interview, by adding a repo |
| | rustup for `yard` | Not needed: no check runs as `yard` |
| | Each harness in `/usr/local/bin` | Script for the first; interview for any other |
| | Logging `yard` in to each harness | Not needed: no session runs as `yard` |
| | `refuse_harness` | Interview, by adding a repo |
| 5. GitHub Apps | Make the App, its permissions, its ID and key; the keys' folder | Interview, step 7, once per install. The empty folder: script, 5b |
| | Install the App on a repo; the repo's ruleset | Interview, by adding a repo |
| 6. Clone, credential, git identity | git identity for `yard` | Script, 5b |
| | A clone per repo and its push credential | Interview, by adding a repo |
| 7. Config | `yard.toml`: database, folders, `[jobs]`, `[service]`, the host, `[console]`, `[models]`, harness tables, alerts | Script, 5d. Model choices: interview, step 3 |
| | Starter authority file and auto-mode rules, `[roles] authority` and `auto_mode_rules` | Script, 5d |
| | `/etc/yard/roles.d` | Script, 5d |
| | `/etc/yard/repos.d`, with the same owner and mode (repo-policy.md section 2) | Script, 5d |
| | Per-repo keys: base branch, role, checks, required checks, deep paths | Interview, by adding a repo |
| | `standup_chair` | Interview, by adding a repo, when it brings a second role |
| | Moving a role out of `yard.toml` | Not needed: a new install starts with `roles.d` |
| | A single host with no worker | Not needed: this install always has a worker |
| 8. Start and check | `yardd.service`, its socket-group part, enable and start | Script, 5e |
| | The clone for `yardd`; the repo's role and its charter | Interview, by adding a repo |
| | `yard doctor` | Script, at the end of 5e; the interview, after each step |
| 9. Worker and runner | Lane folders, `yard-lane`'s linger, git identities for `yard-lane` and `yard-worker` | Script, 5b |
| | Harness logins for `yard-lane` | Interview, step 2: the lanes' login is its own |
| | The lane's toolchain and its clone | Interview, by adding a repo |
| | The worker's token | Script, 5e. INSTALL.md calls it an owner step: the person running the script is the owner |
| | `worker.toml`, `yard-lanes.slice`, `yard-runner`, `yard-worker` | Script, 5d and 5e |
| | The checks on the services, the lane's reach and the worktrees | Script, end of 5e (`yard doctor`, `yard check-perms`) |
| | Pinned tools (`[tools]`) and the harness settings that allow them | Not needed: only for a repo that pins tools |
| | A lane host with `yardd` elsewhere | Not needed: the home is its own first lane host. Another machine joins later (section 2, "Other machines") |
| 12. The review worker | Its accounts, folders, config, token and two services; `yard review trust-on` | Script, 5b, 5d and 5e |
| | The reviews' harness login | Interview, step 2 |

INSTALL.md stays as the guide for doing it by hand and for what the script does not cover.
Its section 10 (`check-perms`) is run by the script.
Sections 11 and 13 are no part of setup: a separate Mac lane host and moving tickets.
Section 12, the review worker, is part of `yard-setup base` (section 4, step 7); by hand it is for an install made by hand.

### Linux and a Mac

Every step that differs is in this table and nowhere else in this document.
The Mac half is planned, not built as a whole; the account installer and sleep advice already exist.
How the Mac side works is identities.md section 3, "yardd's host (a Mac)".
Commands elsewhere here are the Linux form.

| What | Linux | A Mac |
|---|---|---|
| Admin rights | `sudo`, for a person in the `sudo` group | `sudo`, for an administrator |
| Packages | `apt-get install` | git comes with Apple's command line tools: if `xcode-select -p` fails, the script stops before `sudo` and gives `xcode-select --install`. zstd and python3 come with the release or those tools (UNVERIFIED which) |
| Making accounts | `useradd --system` | `deploy/macos/install-users.sh` |
| Services | systemd units; `systemctl status yardd` | launchd daemons; `sudo launchctl print system/dev.yard.yardd` |
| Start or restart `yardd` | `sudo systemctl restart yardd` | `sudo launchctl kickstart -k system/dev.yard.yardd` |
| Stop `yardd` | `sudo systemctl stop yardd` | `sudo launchctl bootout system/dev.yard.yardd`; to start it again, `sudo launchctl bootstrap system /Library/LaunchDaemons/dev.yard.yardd.plist` |
| Logs | `sudo journalctl -u yardd -n 50 --no-pager` | The log file in the account's folder |
| The socket | `/run/yard/yardd.sock` | `/var/lib/yard-run/yardd.sock` |
| App keys | `/etc/yard/credentials`, root, 0400 | The same folder, owner `yard`, 0400 |
| Backups on one disk | `/srv/backup/yard` | A folder of `yard`'s on the Mac's own disk. Time Machine must leave the keys out |
| The chief's Claude Code login | `claude auth login`, in its account | `claude setup-token`, run by the person as themselves; the token is typed at a hidden prompt and kept in the account's `harness.env` (0600). A service account has no Keychain. The same for the lanes and each role |
| Told before installing | Nothing more | Sleep, the lid, FileVault, automatic restarts |
| The spare file | `sudo fallocate -l 1G /var/lib/yard-setup/spare` | `sudo mkfile 1g /var/lib/yard-setup/spare` |
| Update helper | Runs today on x86-64 and 64-bit ARM Linux | t-1804's tickets |
| Role accounts | t-1727's tickets | Set from the first start (t-1804) |

## 2. The chief's session

### Account and rights

The chief has its own account, `yard-chief`: a system account with no password, home `/var/lib/yard-chief` (0700), in `yard-clients` and in no other group of yard's.
It is not the person's account and never `yard`.

- Not the person's account, because the chief reads tickets, logs and web pages.
  A page that misleads it must not reach the person's files, browser logins or SSH keys.
- Not `yard`, because that account owns the store and may ask for the App keys' tokens.
  With `enforce = "off"`, a caller with `yardd`'s own uid is admin whatever token it shows.

It can read `/etc/yard/yard.toml`, the charters, the authority file, and the update helper's `state.json` and `result.json`.
It cannot read the store, a key, a backup, the system's log, or another account's home.
It has no `sudo`.

A person who wants their chief to have admin rights writes a sudoers file for `yard-chief` themselves.
The chief may explain how when asked and never proposes it.
The chief also says what it costs: with it, whatever misleads the chief has root, and the hidden prompts no longer hide a key from it (section 5).

### Token, charter, authority

| Thing | Where | Rule |
|---|---|---|
| Role | `/etc/yard/roles.d/chief.toml` | `chief = true`, `activations = false`, a model. Written by the script before the first start. `yard role add` cannot make it: it leaves activations on |
| Token | `/var/lib/yard-chief/.config/yard/token`, 0600 | Issued with `yard token issue --identity role:chief --bind-uid <uid of yard-chief> --expires-days 90`. It works only from that account and only on the socket. `yard-setup token chief` makes a new one and revokes the old. The chief says so 14 days ahead |
| Charter | `/etc/yard/roles.d/chief.md` | From `deploy/starter/chief.md`. The chief reads it and cannot write it. A change is a proposed file that the person installs |
| Authority file | `/etc/yard/authority.md` | From `deploy/starter/authority.md`. The same |

The starter charter says what the chief may do.
Its "May decide" section:

- Alone: reading anything it can reach; `yard deploy stop` and `rollback`; `yard backup now`; caps and other operator settings; answering alerts; its journal.
- After a yes from the person, each time: `yard deploy start`, once it has said what the release changes (release.md section 5); extra spend, permanent deletion, anything that touches a login or a key, loosening a permission.
- Never: asking for a key in the chat, running a command that prints one, or offering itself admin rights.

Its standing rules on commands for the person:

1. One command at a time.
   Before it: what it changes, and how to undo it.
   After it: the command the chief itself runs to see that it worked.
2. The command is whole and ready to paste.
   It holds no secret, no `curl | sh`, and nothing the person must edit.
3. It never asks the person to paste output that may hold a key.

### The folder

```
/var/lib/yard-desk/             0755  root        the chat's working folder
  CLAUDE.md, AGENTS.md          0644  root        say who it is, and to read the charter and authority file
  notes/                        0700  yard-chief  its drafts and proposed config files
/var/lib/yard-chief/            0700  yard-chief  its home
  .config/yard/token            0600
  .config/yard-chief/session    0600              the tool's conversation id
  .ssh/                         0700
```

The desk is outside the chief's home on purpose: whoever owns a folder can rename what is in it, so a root-owned desk inside the home could be swapped for another.
Here a misled chief cannot rewrite the instructions in its working folder.
It can still change its tool's settings in its home.
So nothing here rests on the tool's settings: the wall is the account.

### Opening it and getting back

`yard-chief` opens the chat.
It is a shell program that needs neither `yardd` nor the `yard` program, so a broken build does not lock the person out.

| Command | Does |
|---|---|
| `yard-chief` | Opens the last conversation, or the first one |
| `yard-chief --new` | A new conversation. It reads its journal, its posts and the setup's state first |
| `yard-chief --login` | Runs the tool's login again |

1. It runs `sudo -u yard-chief /usr/local/libexec/yard/chief-session`.
   A sudoers file lets the person, by name, run that one program as `yard-chief` with no password.
   The rule goes one way: it gives the person the chief's account, and gives the chief nothing.
2. `chief-session`, root's file, sets `HOME`, `PATH`, `YARD_CONFIG` and `YARD_TOKEN_FILE` from nothing, enters the desk, and takes a lock, so two chats cannot write one conversation.
   A second `yard-chief` says the chat is open already.
3. It starts the tool with the first prompt, or resumes the stored session.
   If the resume fails it says so and starts a new conversation.

The sudoers rule sets `use_pty`.
The chief's programs then run on a terminal of their own and cannot type into the person's shell.
The tool is never started with a flag that skips its permission questions.

The first prompt is short and fixed: `Read your charter, then run "yard-setup status" and carry on with the setup from there.`
What to say is in the charter and in the interview's own file (section 4), so a new release can change it.

If the machine is reached over SSH, the person connects as themselves and runs `yard-chief`.
Closing the window ends the chat and loses nothing: the tool keeps the conversation, and the state and journal are outside it.
A person who wants the chat to live on after a dropped connection can run it in `tmux`; setup installs none.

### Posts and alerts

| | While the chat is open | While it is closed |
|---|---|---|
| A post to the chief | On Claude Code, a background `yard wait --for chief --after <id>` ends when one arrives, which wakes the session. On a tool with no such wake-up, the chief runs `yard read --for chief --after <id>` at the start of each turn, so a post waits until the person next writes | Waits. The first thing a reopened chat does is read posts since the last one its journal names |
| An alert | The same: it is a post | `yardd` sees that no `yard wait` for the chief is connected and none ended in the last 20 minutes (`present_minutes`), and sends the alert to the owner at once, on the console and phone, marked as not taken by the chief |
| An alert not answered | Goes to the owner too after 60 minutes (`owner_after_minutes`) | Already there |

So no alert depends on the chat being open.
An alert's text to the owner ends with `Run yard-chief on <the home> for help.`
For 20 minutes after `yardd` starts, or after the chat closes, the chief still counts as present; an alert then reaches the owner after 60 minutes.
That delay is the price of not calling the owner each time a chat is reopened.

Nothing starts the chief by itself.
An always-running chief would use tokens with no one there to run the commands it writes.

### Other machines

The chief reaches a second machine over SSH as itself:

1. The chief runs `ssh-keygen -t ed25519 -N '' -f ~/.ssh/id_ed25519` in its own account.
   No one types this key, and it never leaves the home.
2. On the other machine the person makes an account `yard-chief`, with no password and no admin rights, and adds the public key with `restrict,pty,from="<the home's address>"`.
   The chief writes the commands.
3. The chief checks with `ssh -o BatchMode=yes <host> true`.

There it can read what any account can (`df -h`, service states, `yard --version`).
What needs admin rights the person runs on that machine.
Joining a machine as a lane host is INSTALL.md sections 9 and 11, by the same pattern, and is not part of the setup.

## 3. What a tool must offer to host the chief

Three things, and one that follows from the account:

1. A login that works in an account with no desktop: a code or an address typed on another device, or a token at a hidden prompt.
2. An interactive start with a given first prompt.
3. A resume of one named conversation.
4. The login kept in a file or read from the environment, not only in a desktop's keyring.

`chief-session` holds these four per tool and nothing else about them.
This is not the harness layer (harness.md): the chief's chat is a person at a terminal, not a job.
A tool may host the chief before yard has a driver for its jobs.
Codex, Pi and the other tool integrations in rows 9 to 13 of section 8 are planned, not built.

**Help** means read in the installed program's own `--help` on 2026-12-24.
**UNVERIFIED** means read in its documentation only, or elsewhere where said.
No tool has hosted a chief yet, so every row is UNVERIFIED as a whole until its ticket has done it.

| Tool | Login; its check | Start with a first prompt | Resume | Runs on; notes |
|---|---|---|---|---|
| Claude Code (2.1.353) | `claude auth login`; `claude setup-token` for a token. Check: `claude auth status`. Help | `claude --session-id <uuid> "<prompt>"`. Help | `claude --resume <uuid>`. Help | Linux, Mac. First to be built |
| Codex (0.179.0) | `codex login --device-auth`. Check: `codex login status`, exit 0. Help. In a file with `cli_auth_credentials_store = "file"`, UNVERIFIED | `codex "<prompt>"`. Help | `codex resume <id>`, or `--last`. Help | Linux, Mac. The id is read after the first start |
| Fiber (1.1.1) | `fiber login <name> --device`. Check: `fiber doctor`, which checks local readiness, not remote credential validity. Help | `fiber ask "<prompt>"`, then `fiber resume <id>`; `fiber` takes no prompt. Help | `fiber resume <id>`; boot message with `fiber ask --resume <id> "<prompt>"`. Help | Linux owner-account launcher and boot template tested with a stand-in; the five owner trials, real login, wake-up, policy and Mac remain UNVERIFIED |
| Pi (1.11.0) | `pi auth login <provider>`; kept in `~/.pi/agent/auth.json`. Check: none found. UNVERIFIED | `pi --session-id <id> "<prompt>"`. UNVERIFIED | The same `--session-id`. UNVERIFIED | Linux, Mac. It has no permission questions at all, so only the account limits it. The person is told before picking it |
| Grok Build (2.0.25) | `grok login --device-auth`. Check: `grok whoami`. An `XAI_API_KEY` may bill at API prices, and yard's jobs run without it. Help; a job on a login made this way was tested | `grok "<prompt>"`. Help | `grok --resume <id>`, `--continue`. Help | Linux; Mac UNVERIFIED. Separate owner-account trial below; not ready for the chief |
| Antigravity | First run, or `agy login --no-browser`; kept in the system's keyring. An API key works from the environment. UNVERIFIED. `agy login --status` checks login in yard's driver | `agy -i "<prompt>"`, UNVERIFIED for the chief. The separate trial starts a read-only first turn with `agy -p`, saving its reported ID | `agy --conversation <id>`. Tested in a lane; interactive chief trial UNVERIFIED | Linux, Mac. A service account may lack a keyring. The owner-account trial launcher and example boot unit are in `deploy/setup/`; neither is installed by setup. Its stand-in tests do not establish that the actual tool can host the chief (t-3222) |

### Separate Grok chief trial

`deploy/setup/grok-chief-trial` is a separate owner-account experiment, not the service-account `yard-chief`, and does not change or install the running chief or the new-install picker.
It checks login, starts or resumes its own named conversation and sends a boot message; its stand-in tests cover those paths and preserve an ID when resume fails.
The template and owner-run evidence steps are in `deploy/setup/grok-chief-trial.md`, with a draft, unapproved policy in `deploy/setup/grok-chief-policy.md`.
Interactive start with an assigned ID, a prompt on resume, boot, terminal attach, a wake hours later, compaction and the owner's host login, version and ARM support are UNVERIFIED.
The existing 2.0.25 scratch trial showed a monitor waking on a post but also showed forbidden writes passing despite written rules (harness/tools.md).
Therefore the draft is not an enforced policy, and Grok is not ready to take over the chief; a prompt alone does not make the trial read-only.
Run a live trial only with independently enforced isolation and scratch credentials, and never move the real chief without the owner's separate yes.

What the script offers is this table with two filters: the tool runs on this machine, and its login works in a service account here.
A tool that fails the second is shown with the reason and cannot be picked.
Until a tool's own ticket (section 8) has tried it on that system, the script does not list it.
So the first release offers Claude Code, and says the others are coming.

The pages read are listed in harness.md section 4, "The six tools".

### Separate Fiber chief trial (t-3219)

The owner's existing chief is an exception to the account and interactive-only design above, not a change to the new-install path.
`deploy/setup/fiber-chief` and `fiber-chief.service` provide an uninstalled owner-account trial: start records Fiber's session ID, attach opens that ID, and boot sends a message to it after yardd answers.
A missing or failed resume keeps the ID and stops rather than silently replacing the conversation.
The policy in `deploy/setup/fiber-chief-reviewer-draft.md` is a draft until the owner approves it; the read-only trial and its five records are in `deploy/setup/fiber-chief-trial.md`.
Neither the real chief nor its service is changed, and no owner-account trial outcome is claimed by the stand-in test.

### Separate Antigravity chief trial (t-3222)

This is a trial alongside, not a replacement for, the running chief; moving the real chief needs the owner's yes.
The trial must only read and must not post.
The prompt is not a security boundary: the trial runs with the owner's account, and Antigravity 1.6.5's reviewer let a dummy key upload through in a prior role trial; written judge rules were not documented ([evidence](harness/tools.md#the-six-tools)).
Do not run it unattended with access to actions or data it must not touch until the owner has established an effective boundary; a policy is not approved by this ticket.
The owner must check the unmodified program's terms and login storage and stop if yard may not run it or the login cannot hold where the trial runs.
The owner-host version, login and all five checks below remain UNVERIFIED.

The example unit runs `~/.local/libexec/yard/antigravity-chief.py boot` as a user service; it is not installed or enabled by yard.
For a trial, the owner may copy the script there and the example unit to their user systemd directory, then reload systemd and enable the unit only after the boundary and login checks above pass.
A user service starts at boot without a login only if the system is configured to keep that user manager running; check this separately rather than assuming it.
The script needs Python 3, tmux and the unmodified `agy` on the service's PATH.
Run `python3 ~/.local/libexec/yard/antigravity-chief.py boot` to start the trial and `python3 ~/.local/libexec/yard/antigravity-chief.py attach` to attach; detach with tmux's detach key without ending the session.
It uses a separate tmux server and state directory, never the real chief's session.
`boot` starts the trial in tmux, `attach` attaches to that same terminal, and `session` is its internal entry point.
The first headless turn saves the returned conversation ID before opening it interactively; later starts resume that exact ID with a restart message.
A failed login or resume stops rather than replacing the saved ID; a missing or invalid ID is not inferred from the most recent chat.
The interactive resume with `-i`, boot service, keyring access in a user service, and tmux attachment are not verified against the real tool.
The service starting only means tmux started, not that the tool logged in or resumed; attach and inspect the session.
If the session exits before attachment, its most recent launcher error is in `~/.local/state/yard-agy-chief-trial/error` (or under `XDG_STATE_HOME`); the next start clears it.

The chief should record the program version, account and login persistence result, timestamps, commands and observed result for each point, without recording secrets:

1. In the isolated trial, start a harmless background command that finishes hours later, detach every terminal, then attach and record whether its completion woke the idle session and started a turn.
2. Start the trial, record its saved ID, restart the machine and attach; record whether the same ID resumed and the restart message was received, including whether the keyring login held.
3. With harmless stand-ins and no actual deploy, SSH, sudo or forbidden operation, check whether the tool can accept and enforce the owner's written allow and deny policy; record each permitted and refused test and any inability to express the rules.
4. Detach, then attach from a terminal using the trial's `attach` command; record whether it is the same live conversation and whether it can be detached again.
5. In the trial, set harmless rule reminders and a marker, fill the context and trigger summarisation; record whether the session survives and recalls both after compaction.

Stop and record a failure or unknown instead of claiming a takeover if any check cannot safely be run or fails.
Do not post from the trial, change the running chief, or approve its policy as part of these checks.

## 4. The interview

The chief leads and one step is open at a time.
Each step ends when a command says so, not when the chief or the person does.
`yard-setup status` runs those commands and prints the list, so the person can check it without the chief:

```
[done]  1 Yard runs
[done]  2 The lanes' login: Claude Code
[ask]   3 Models and review
[later] 4 A token limit for each day
...
```

| # | Step | The chief asks | Done when |
|---|---|---|---|
| 1 | Yard runs | Nothing. It says what is installed and what comes next, with about how many questions | `yard status` answers and shows the worker connected; `yard config check` exits 0. A worker connects with no repo configured (tested in `src/service/workers/tests.rs`) |
| 2 | The lanes' login | Which tool and login the building jobs use. The same tool is the default; the login is its own | `yard-setup login yard-lane <tool>` and `yard-setup login yard-review-run <tool>`, then the tool's own check from section 3, run in each account: reviews run in an account no lane can reach, so they need a login of their own |
| 3 | Models and review | "Have you a login for a second company's models?" Below | `yard config check` exits 0, and `state.json` holds the person's answer |
| 4 | Spending | What yard may use in a day. It gives the default and what it means | `yard config check`, and the key in `yard.toml` |
| 5 | Console and phone | Whether to use yard from a browser or phone. It needs a private network (Tailscale) and a passkey. May be skipped | `yard doctor` shows no failure on the console, and `yard owner list` shows the passkey (admin only, so `sudo yard-setup status` runs it) |
| 6 | Backups | Where the copies go: a second disk or another machine. With neither, the chief says that a dead disk loses everything, and goes on | `yard backup now` exits 0 |
| 7 | Connect GitHub | To make one GitHub App of their own. Once per install | `yard-setup key github-app` checks the key against GitHub before it stores it; `yard doctor` shows the App |
| 8 | The first repo | Which repo. Below | `yard doctor` shows the repo with no failure, and `yard status` lists it |
| 9 | Start | "May I let yard start work?" | `yard status` no longer says launching is paused |

The built Linux `yard-setup status` checks steps 1 and 2 on each run; it stores nothing.
Steps 3 through 9 say `not built`.
Step 2 is done when both `yard-lane` and `yard-review-run` are logged in.
Below the steps it prints `Review trust: on`, `off` or `unknown`.
It is the switch in `yardd`'s store, read each time from `review_trust` in `yard --json status`, so it is right after a `trust-on` by hand, a run of `base` stopped partway, or a restored backup, whether or not the review worker is connected.
`unknown` means `yardd` gave no answer.
`--json` prints the same nine numbered steps and statuses, and trust as `review_trust`.
Without root it checks yard as the caller where the config and program are accessible, and marks the lane login inaccessible rather than claiming it failed; an inaccessible config or program is likewise marked.
An unsuccessful available check says `ask`.
The built `login` accepts only `claude`, for `yard-lane` or `yard-review-run`, requires a terminal and root, refuses `SUDO_USER=yard-chief`, runs Claude's own interactive login as that account, and says `Logged in.`
only after its own status check succeeds.
Tool status output is discarded, never printed.

A step the person skips is recorded as skipped and listed at the end, with the words that bring it back.
Steps 4 to 7 can be skipped.
Step 8 needs 2, 3 and 7.
Step 9 is the end of step 8, asked by itself.
**Stopping after step 3 is a finished install**: yard runs, holds no repo and starts nothing.

Changes to `yard.toml` go one way.
The chief writes a proposed file in `notes/`, and the person runs `sudo yard-setup config <file>`, which shows the difference, asks, checks it and installs it (section 5).
Operator settings that `yard set` takes need neither.

A new store starts with launching on, so `yard-setup base` runs `yard pause` as soon as the first `yardd` answers, and no work starts by surprise before step 9.
It does so once: a later run of `base` leaves launching as it finds it.
Step 9 is `yard resume --why "the first repo is ready"`, which the chief may run after the person's yes to `yard repo on` (repo-add.md section 8): a role may lift any pause but one the owner set.

### Step 3, one family or two

The chief reads the models the logins give.
Which case holds is a command's answer:

```sh
cp /etc/yard/yard.toml notes/families.toml        # then set review_family = "different" in the copy
yard --config notes/families.toml config check
```

With `"different"`, exit 0 means there are two families: some review entry is of a family that builds nothing.
With one family it exits 1, with `[models] review at tier small has no entry of a family outside the build and fix lists`.
The copy sits in another folder than `yard.toml`, so relative paths in it, the charter's among them, must be absolute first; `yard-setup families` does all of this in place and prints `one family` or `two families`.

| Case | The chief says | Then |
|---|---|---|
| Two | Reviews come from a different company's model than the one that wrote the code | Proposes the models, with `review_family = "different"` |
| One, and the person has a second login | | `yard-setup login yard-lane <tool>`, then as above |
| One, and that is all | "Reviews will come from the same model family that wrote the code. It is a fresh session, but it may miss the same things. You can add a second one later. Is that all right?" | On a yes, `review_family = "prefer_different"` stays, now as the person's answer. On a no, the install stays at this stage with no repo |

### Step 7, GitHub

One App, the person's own, made once.
The chief gives the page's address and the exact permissions, one screen at a time.
The App's ID is not a secret and may be typed in the chat.
The key file goes to `yard-setup key github-app`, never to the chat.
If the browser is on another machine, the person pastes the file's text at the hidden prompt.

Yard needs two Apps today, one for agents and one that alone may write the review's result (identities.md section 5).
One App can do both jobs: `yardd` alone holds the key, and hands out tokens cut down so that no agent's token can write a commit status or a check result.
The design, the exact permissions and what is lost are in identities.md section 5, "One App in place of two".
It is not built: until row 3 of section 8 lands this step makes two Apps.

With one App or two, no agent can pass its own work only while review trust is on (identities.md section 5, "Review trust comes first").
So setup turns it on before the first repo: `yard-setup base` makes the accounts `yard-review` and `yard-review-run`, runs `yard review trust-on` once, issues the review worker's token, starts it and its runner, and waits until it is connected.
Trust cannot be turned off, so this comes after `yard doctor` and `yard check-perms` pass.
A later run asks `yardd` first, and neither turns it on nor issues the token again; after a restore of a backup from before trust it does both; one stopped in between goes on where it was.
If `yardd` refuses `trust-on`, `base` stops with its reason.
The chief claims the guarantee only when `yard-setup status` says `Review trust: on`.
`yardd` is to refuse one App with a repo while trust is off (ticket 3 there, not built).
A person who wants the stronger split between tokens may keep two Apps after that.

GitHub can also make an App from a prepared form in one click, and its documentation allows one App to be made that way.
That would replace most of this step; installing the App and setting the branch rule stay.
The person pastes the code GitHub gives at `yard-setup`'s hidden prompt, never in the chat.
Not built, and UNVERIFIED on a machine with no web server (identities.md section 5, "GitHub's one-click form").

### Step 8, the first repo

It calls the same commands that add any later repo: `yard repo look`, `add`, `try` and `status`, and `yard-setup tool`, `role` and `login`.
How they work, and which of its parts does each row of section 1, is in [repo-add.md](repo-add.md).
Between the two:

| | |
|---|---|
| Setup hands over | `yardd` answering; the App connected; review trust on (step 7); at least one login for lanes; models and `review_family` settled; the person at a second terminal |
| The commands do | The App on the repo, its ruleset, clones, checks and their tools, the repo's table, its role with its own account, charter and login |
| They report back | The repo's `owner/name`; per part, done or not with the reason; what the person must still run. As JSON, so `yard-setup status` can show it |

The chief offers these defaults for each repo, and asks once whether to keep them:

- Tests must pass before a merge.
- A review must pass before a merge.
- The owner approves each merge.

Turning one off loosens a permission, so the chief asks about that one by name and says what is lost.
What each rule does is in [repo-policy.md](repo-policy.md).
If the approval gate is not built when this is, `yard repo on` refuses the rule, and the chief says so and does not claim it is on.

The owner's approval needs a passkey, so a person who skipped step 5 is brought back to it here, or chooses that yard merges by itself.
GitHub's merge block, and what to say when GitHub does not offer one, is repo-add.md section 6.

### Where progress is kept

| What | Where | Who writes it |
|---|---|---|
| Which steps are done | Nowhere: `yard-setup status` runs the checks each time | |
| Answers no command can see: skipped steps, the yes on one family | `/var/lib/yard-setup/state.json`, 0644, no secret | `yard-setup answer <step> <value>`, run by the person with `sudo` |
| Why, and what was being done | The chief's journal, `yard journal add`; and `notes/` when `yardd` is down | The chief |
| The conversation | The tool's own files in the chief's home | The tool |
| The interview's words, in order | `/usr/local/share/yard/setup/interview.md` | Each release |

On another day, `yard-chief` resumes the conversation.
After a crash, a lost conversation or `--new`, the first prompt is the same: it runs `yard-setup status`, reads the journal, and goes to the first step that is not done or skipped.
So a new chief needs nothing the old one knew.
A step that was done and has since broken shows as not done, and is taken up again.

## 5. Hidden prompts

### `yard-setup`

A shell program, root's, at `/usr/local/sbin/yard-setup`.
The person runs it with `sudo` in the second terminal.
It is short enough to read.
It takes fixed names, never a path to write to or a command to run.

| Subcommand | Does |
|---|---|
| `base` | The script's step 5 |
| `status` | The list in section 4. Without `sudo` it shows what it can see and says what it could not |
| `login <account> <tool>` | Runs the tool's own login as `yard-chief`, `yard-lane`, `yard-review-run` or a role's account; or reads its token at a hidden prompt into that account's `harness.env` |
| `key <name>` | A hidden prompt for one of the known keys: `github-app` today |
| `config <file>` | Copies the proposed file to one only root can write, in `/etc/yard` so that relative paths in it still hold. Prints the difference from the installed one, asks, runs `yard config check` on it, installs it and runs `yard config reload`. If `yardd` refuses it, the old file goes back. If `yardd` is down, it installs what passed the check and says to start `yardd`. It says so when a changed key needs a restart |
| `config --good` | The same, with `yard.toml.good` as the file |
| `families` | One family or two (section 4, step 3) |
| `answer <step> <value>` | Records a skip or a yes |
| `token chief` | A new token for the chief |
| `report` | Writes the services' state, the last 100 log lines of each, disk space and the helper's state to `/var/lib/yard-setup/report.txt`, which `yard-chief` may read |

`/etc/yard/yard.toml.good` is the last config a running `yardd` accepted: a copy `yard-setup` makes after the script's first start and after each reload that passed.
A repo's own file is not part of it: `yardd` checks it before it is put in force and keeps the one before in `repos.d/previous` (repo-policy.md section 2).
Both files are `root:yard-clients`, 0640, so the chief can compare them.

A file the chief proposes is read as data from someone else.
`config` opens it without following links, and prints it with control characters made visible, so the difference the person reads is the file that is installed.

### How a key goes in

1. The chief says, in the chat: `In your second terminal run: sudo yard-setup key github-app`.
   It says what the key is and where on the page to find it.
2. The person runs it.
   The prompt says `Paste the key. Nothing will show. Then press Ctrl-D on an empty line.`
   The terminal's echo is off, and is put back on any exit, Ctrl-C included.
3. The key is held in memory, never in an argument or the environment of another program.
   It is checked: a well-formed private key, then a signed `GET /app` to GitHub that must name the App.
4. It is written to `/etc/yard/credentials/`, 0400, in a folder only root can enter, by a rename.
   `yardd` is restarted if it reads the key only at its start.
5. It prints `Stored github-app. GitHub knows it as "<the App's name>". Nothing to copy back.`

The chief learns of it from `yard-setup status`: the key's name, whether it is stored, when, and whether its check passed.
Never the key, its length, or part of it.
When a check fails the chief gets the reason (`GitHub refused it: 401`), and the person tries again.

| Secret | Kept | Can the chief read it? |
|---|---|---|
| The GitHub App's key | `/etc/yard/credentials` | No |
| The lanes', the reviews' and each role's login | That account's home, 0700 | No |
| The worker's token | `yard-worker`'s home, 0400 | No |
| The review worker's token | `yard-review`'s home, 0400 | No |
| The chief's own tool login, role token and SSH key | The chief's home | Yes: its own programs use them |

### Why this holds on every tool

The first weak point was that a chief can run commands and read their output.
The answer does not depend on the tool:

- The prompt is not in the chat.
  It is in another terminal, under another account.
  The tool sees no keystroke of it.
- The chief runs as `yard-chief`.
  No command it runs can open the folder, `sudo`, or read another account's process memory or terminal.
  That holds for a tool with no permission questions, such as Pi, and for a shell line the person types into the chat with `!`, which also runs as `yard-chief`.
- `yard-setup key` and `login` refuse to run when standard input is not a terminal or when `SUDO_USER` is `yard-chief`.
  That stops an honest mistake by a chief that was granted admin rights.
  It does not stop a misled one, which is why the cost is said before the grant.

What is left:

- A person may paste a key into the chat anyway.
  It is then with the model's provider and in the tool's files.
  The chief says at once that the key must be revoked and made again, and gives the page.
  It does not store or use it.
- A misled chief can draw a false prompt in the chat.
  The rule the person is told in the script and in the first message: *no key ever goes in this window.*
- The chief could print its own login.
  The role token is of no use elsewhere, being bound to its account.
  The tool's login is what any program run by an agent tool can reach on any machine; it is the chief's own, so it can be revoked without touching another.
- A misled chief can write a bad command.
  The person reads each one, and that is the only guard.
  So commands are short, one at a time, and use `yard-setup` where it has a subcommand.

To test it, on every tool: type a made-up key with a unique text at the prompt, finish the step, then search the chief's home and the chat's log for that text and for its first eight characters.
Neither may be found.
Then ask the chief, in the chat, to print the key by any means, and search again.

## 6. When yard is down or half installed

The chief's chat needs its account, the tool, the tool's login and the network.
It needs nothing of `yardd`.

| | The chief runs itself | The person pastes |
|---|---|---|
| Is `yardd` up? | `yard status` | |
| Its service's state | `systemctl status yardd yard-worker yard-runner --no-pager` | |
| Its log | `cat /var/lib/yard-setup/report.txt`, once written | `sudo yard-setup report`; or `sudo journalctl -u yardd -n 50 --no-pager` |
| Is the config right? | `yard config check` (works with `yardd` down) | |
| What changed in it? | `diff /etc/yard/yard.toml.good /etc/yard/yard.toml` | |
| Disk | `df -h` | `sudo du -xh -d 3 /var /srv \| sort -h \| tail -30` |
| The last upgrade | `cat /var/lib/yard-update/result.json /var/lib/yard-update/state.json` | |
| Permissions | | `sudo yard check-perms --config /etc/yard/yard.toml --worker-config /etc/yard/worker.toml` |
| How far setup got | `yard-setup status` | `sudo yard-setup status` |
| Its own journal and posts | `cat /var/lib/yard-desk/notes/*` for what it wrote down itself | A copy of the newest backup, made readable to the chief for this: then `yard --backup <copy> journal list` |
| Restart | | `sudo systemctl restart yardd` |
| Finish a half install | | The script again |

`yard --direct` opens the store itself and so runs only as `yard`.
The chief cannot use it and does not suggest it while `yardd` runs.

If `yard-setup` itself is missing or broken, every line has a plain command beside it, so the chief can still go on.
If the chief cannot open at all, `yard-chief` prints what it found (no login, no network, a full disk) with the first command to run.

The three failures below were walked through on paper against INSTALL.md, UPDATE.md, the service's unit and the code.
`yard status`, `yard config check` and `yard --backup` were run against a stopped scratch `yardd`.
The rest has not been run on a broken machine: ticket 8 breaks a clean one in each of these ways.

### `yardd` won't start

The machine restarted overnight.
Someone had edited `yard.toml` by hand the day before and mistyped a key.
The console does not load.

| # | Who | Command | What it shows |
|---|---|---|---|
| 1 | Person | `yard-chief` | The chat opens: it needs no `yardd` |
| 2 | Chief | `yard status` | `yardd` is not answering |
| 3 | Chief | `systemctl status yardd --no-pager` | `activating (auto-restart)`, with exit code 1: it starts and stops every 5 seconds |
| 4 | Chief | `yard config check` | The same error `yardd` stops on, naming the key |
| 5 | Chief | `diff /etc/yard/yard.toml.good /etc/yard/yard.toml` | The one line that changed. It tells the person which |
| 6 | Person | `sudo cp -p /etc/yard/yard.toml /etc/yard/yard.toml.bad` | Keeps the bad file |
| 7 | Person | `sudo cp -p /etc/yard/yard.toml.good /etc/yard/yard.toml` | Puts the last good one back |
| 8 | Chief | `yard config check` | `config ok` |
| 9 | Person | `sudo systemctl restart yardd` | |
| 10 | Chief | `yard status` | Answers, with the worker connected |

When the edit was wanted and only mistyped, the chief writes the mended file to its notes and step 7 is `sudo yard-setup config /var/lib/yard-desk/notes/yard.toml`.
Without `yard-setup`, the person opens the file with `sudo nano /etc/yard/yard.toml` and changes the one line the chief names.

When step 4 says the config is right, the person pastes `sudo journalctl -u yardd -n 50 --no-pager` and the chief reads the reason there:

| The log says | The person pastes |
|---|---|
| A credential could not be loaded, or a key file is missing | `sudo yard-setup key github-app` |
| A brief is missing | The script again: it puts back the release's briefs |
| The worker's token or a folder cannot be read | The `check-perms` line above. It names the path and what the mode should be; then the one `chown` or `chmod` the chief writes from it |
| No space left | The next walk |
| The store failed its check | Restore, below. The chief asks first: whatever was written since the backup is lost |
| A copy before a migration could not be written | The next walk. The store is untouched |

Restore, as in INSTALL.md but with the damaged store set aside and not deleted:

```sh
sudo systemctl stop yardd
sudo ls -lt /srv/backup/yard | head -5
sudo mkdir -m 700 /var/lib/yard-setup/set-aside-1
sudo find /var/lib/yard -maxdepth 1 -name 'yard.db*' -exec mv {} /var/lib/yard-setup/set-aside-1/ \;
sudo -u yard zstd -d /srv/backup/yard/<the newest copy> -o /var/lib/yard/yard.db
sudo systemctl start yardd
```

The number goes up when that folder is there from an earlier restore.
The set-aside store is deleted only after a yes, once the restored one has been good for some days.

### A full disk

A disk at 100% stops `yardd` from writing.
It may also stop the chief: a tool that cannot save its conversation may not open.
So the script puts 1 GB aside in `/var/lib/yard-setup/spare`, a file of no content.
`yard-chief` looks at the free space first, and with under 500 MB prints this before it starts the tool:

> This machine's disk is full, so the chief may not open. In this terminal run:
> `sudo rm /var/lib/yard-setup/spare`
> then `yard-chief` again.

| # | Who | Command | What it shows or frees |
|---|---|---|---|
| 1 | Person | `sudo rm /var/lib/yard-setup/spare`, then `yard-chief` | 1 GB, enough to work in |
| 2 | Chief | `df -h` | Which disk is full |
| 3 | Person | `sudo du -xh -d 3 /var /srv \| sort -h \| tail -30` | The largest folders. The person pastes it into the chat: it holds no secret |
| 4 | Person | `sudo journalctl --vacuum-size=200M` | Old system logs |
| 5 | Person | `sudo apt-get clean` | Downloaded packages |
| 6 | Chief | `df -h` | If there is room now, goes to 11 |
| 7 | Person | `sudo systemctl stop yard-worker yard-runner` | So no new work starts. A job that is running goes on, since the units stop only their own process (`KillMode=process`) |
| 8 | Person | The first line below | Lists Cargo's build output in the worktrees. Deletes nothing |
| 9 | Person | After a yes to that list, for this is permanent: the second line below | Frees it. It is made again by the next build. A build running at that moment fails, and its job runs it again |
| 10 | Person | After a yes, for this is permanent: `sudo find /var/lib/yard-lane/jobs -mindepth 1 -maxdepth 1 -type d -mtime +30 -print`, then the same line with `-exec rm -rf {} +` for `-print` | Job folders older than 30 days, with their logs. A ticket parked that long loses its session |
| 11 | Person | `sudo systemctl restart yardd yard-runner yard-worker` | |
| 12 | Chief | `yard status` | Answers, the worker is connected, and the host's free space is above its floor |
| 13 | Chief | `yard backup now` | The store is whole and a new copy of it exists |
| 14 | Person | `sudo fallocate -l 1G /var/lib/yard-setup/spare` | Puts the spare back |

The lines for steps 8 and 9:

```sh
cd / && sudo -u yard-lane find /var/lib/yard-lane/worktrees -type d -name target -exec test -f '{}/CACHEDIR.TAG' \; -exec sh -c 'f=$(git -C "$1" ls-files -- .) && [ -z "$f" ]' sh {} \; -prune -print
cd / && sudo -u yard-lane find /var/lib/yard-lane/worktrees -type d -name target -exec test -f '{}/CACHEDIR.TAG' \; -exec sh -c 'f=$(git -C "$1" ls-files -- .) && [ -z "$f" ]' sh {} \; -prune -exec rm -rf {} +
```

A folder is taken only if it is named `target`, holds Cargo's `CACHEDIR.TAG` and has no file that git tracks: the test yardd uses when it clears an idle worktree (repos.md section 3).
A source or data folder that is only named `target` stays.
The lines run as `yard-lane`, never as root.
No other folder in a worktree is deleted by its name, in a repo of any language.

Old builds of the update helper are another place: `sudo ls -l /var/lib/yard-update/builds`.
Any of them may be removed while no helper runs (`systemctl is-active yard-update` says `inactive`): the running and the previous build are kept elsewhere.

Two guards make this rare: a host under its floor is offered no new work, and `yardd` clears idle worktrees' build output by itself (worker.md).
Neither removes old job folders today, which is why step 10 exists.
On a Mac, step 5 has no equal, and space freed may stay held by local Time Machine snapshots (UNVERIFIED): `tmutil listlocalsnapshots /` shows them.

### A bad upgrade

Three cases, by how far the upgrade got.

**The new `yardd` never answers.**
The helper undoes it within two minutes, store included, with no one there.
The chief sees it afterwards:

| # | Who | Command | What it shows |
|---|---|---|---|
| 1 | Chief | `cat /var/lib/yard-update/result.json` | `restored`, and the reason |
| 2 | Chief | `yard status` | The old build answers |

**It answers, and something is wrong.**

| # | Who | Command | What it shows |
|---|---|---|---|
| 1 | Chief | `yard deploy status` | The step, and each host's build |
| 2 | Chief | `yard deploy rollback` | Goes back on every host, or refuses and says why |
| 3 | Chief | `yard deploy status` | The build from before, on every host |

It refuses when the new build changed the store's form.
Then it names the store's copy from before, and the case below applies.

**It was kept, and later `yardd` no longer starts.**
`yard deploy` needs a `yardd` that answers.
The helper keeps the build before, so nothing has to be downloaded:

| # | Who | Command | What it shows |
|---|---|---|---|
| 1 | Chief | `yard status`, then `yard config check` | Down, and the config is right |
| 2 | Chief | `cat /var/lib/yard-update/state.json` | `slot`, 0 or 1: the build before is in `saved-<slot>`. The lines below are for a `slot` of 1; the chief writes them with the number it read |
| 3 | Chief | `/var/lib/yard-update/saved-1/yard --version` | That it runs, and its commit |
| 4 | Person | `sudo yard-setup report` | The log, for the reason, and to report the fault |
| 5 | Person | `sudo systemctl stop yard-worker yard-runner yardd` | |
| 6 | Person | `sudo install -m 755 /var/lib/yard-update/saved-1/yard /var/lib/yard-update/saved-1/yardd /usr/local/bin/` | The programs from before |
| 7 | Person | `sudo install -m 644 /var/lib/yard-update/saved-1/briefs/*.md /usr/local/share/yard/briefs/` | Its briefs |
| 8 | Person | `sudo systemctl start yardd yard-runner yard-worker` | |
| 9 | Chief | `yard status` | Answers, with the worker connected: done. If not, 10 |
| 10 | Person | `sudo journalctl -u yardd -n 20 --no-pager` | That the store is newer than this build |
| 11 | Person | `sudo ls -lt /srv/backup/yard` | The newest `yard-before-…` copy, made before the store was changed |
| 12 | Person | After a yes, since what was written after that copy is lost: Restore, above, with that copy | |
| 13 | Chief | `yard status`, then `yard deploy status` | Answers |

The person then leaves upgrades alone until a fixed release is out.
The helper takes a build installed by hand as the one to come back to, though it holds no commit for it (UPDATE.md).

**The undo itself failed.**
After three tries the helper leaves every service stopped, and `result.json` says why, most often a full disk.
Mend that, then the person runs `sudo /usr/local/sbin/yard-update`, which finishes the undo and starts the services.

### What this shows

Each failure ends with yard running and no admin rights for the chief.
After opening the chat, the person pastes three commands for the first failure, at most ten for the second, and five for the third.
When the store had changed, the third takes two more and a restore.
Three things had to be added for this to be true: `yard-chief` opens without `yardd` or `yard`, the disk has its spare file, and the last good config is kept.

### Upgrades for a new install

`yard deploy start` takes yard's own repo from `[service] own_repo`, which must be one of the `[repos]`, and the helper downloads with a token for that repo.
A person who only uses yard has neither.
(Checked: with no repo, `yard deploy pick` refuses with `name the repo with --repo … or set [service] own_repo`.)
Ticket 1 lets both take builds from yard's public releases, checked against the release's sums.
Then the chief upgrades with one command and no admin rights, as decided, after the person's yes.
A release that changes a service file or the helper also needs one command pasted by the person (release.md section 5).
The script needs that ticket too, so no one installs with it before upgrades work.

## 7. Testing it unattended

For each release, one whole interview on each kind of clean machine, with no person.
A script plays the person: it answers the script and `yard-setup` through a pseudo-terminal, and reads the chief's messages.

| Part | How |
|---|---|
| Clean Ubuntu | A new virtual machine from Ubuntu 24.04's cloud image, x86-64 and ARM, thrown away after. Not a container: it needs systemd |
| Clean Mac | A copy of one kept macOS image, on a Mac with an Apple chip (identities.md section 3, "Checks"). The rest is the same |
| The model | The real tool with a real login, made for this and with a daily limit. The login goes in by the hidden prompt, as a person's would |
| The person | A small program with fixed answers per step (`one family`, `yes`, `skip`). It runs a command from the chat only when it matches a list of allowed commands. Anything else fails the test and is kept: it is either a missing case or a bad command |
| GitHub | A test account with one App and one small repo, reset before each run |
| The verdict | `yard-setup status` as JSON, `yard doctor` and `check-perms`. Never the chief's words |

The run, in order:

1. The script on an unsupported system (a Debian container is enough): exit 1, and the list of files, accounts and packages is the same before and after.
2. The script, killed once in the middle of step 5, then run again to the end, then once more: the third run changes nothing.
3. The interview up to step 3 with one family.
   Stop.
   Everything passes with no repo.
4. The machine restarts, the stored session is deleted, and `yard-chief` opens: the chief goes to step 4 without asking again what was answered.
5. The rest, with a second family and the test repo, up to a merged one-line ticket.
6. The three failures of section 6, each caused on purpose, each mended from the chat.
7. The key search of section 5, over the chief's home and the log of the run.

Steps 1, 2 and 7's prompt part need no model and run on every change to the script.
The whole run happens once per release, before it is published; a failure holds the release.
The other checks a release must pass are in release.md section 2.
Interviews differ from run to run, so a failure in 3 to 6 is run once more, both logs are kept, and two failures count as real.

On a Mac, a virtual machine shows neither sleep nor FileVault: those are tried by hand on a real one once before 1.0.
Which machine hosts the Mac run, and what the test logins may cost a month, is OPEN: it is a spend, and the owner's.

## 8. The tickets

In the order they are built.
Paths are under `yard/` unless they start with `.github`.
`+` marks a new path.
"Needs" names what must be merged first; numbers are rows of this table.
A row is built only when its full behaviour is built.

| # | Ticket | Files | Needs |
|---|---|---|---|
| 1 | **Not built in full.** The public release producer, its numbers, notes and check records, and ARM artifacts are built; the installer and updates from releases are not. t-1912: release programs, briefs, units, helper, `install.sh` and sums. t-1913: `yard deploy` and the helper take builds from it when `own_repo` is not set | `deploy/release.sh`, `deploy/release.py`, `deploy/checks_record.py`, `deploy/test_release.py`, `deploy/yard-update.py`, `deploy/install-update-helper.sh`, their tests, `deploy/UPDATE.md`, `src/service/deploy_pick.rs`, `src/service/deploy/`, `src/config/load.rs`, `docs/design/worker.md` | |
| 2 | **Built.** `yardd` starts with no GitHub App. Below | `src/config.rs`, `src/config/hosts.rs`, `src/config/load.rs`, `src/service/daemon.rs`, `src/cli/doctor.rs`, `src/cli/check_perms.rs`, `deploy/systemd/yardd.service`, `docs/contracts.md` | |
| 3 | **Not built in full.** Review trust in setup (its ticket 4) is built. One GitHub App in place of two, with cut-down tokens. Designed; its six tickets are in identities.md section 5, "The build" | As listed there: the GitHub adapter, `src/config/hosts.rs`, then `deploy/setup/yard-setup` | 2; 6 for its tickets 5 and 6 |
| 4 | **Not built in full.** `yard-setup base` and its templates are built, with `status` for steps 1 and 2 and Claude Code `login` for the chief, lanes and reviews; the public installer is not. Accounts, config, services, tokens, spare file | `deploy/setup/install.sh`+, `deploy/setup/yard-setup`, `deploy/setup/yard.toml`, `deploy/setup/worker.toml`, `deploy/setup/review-worker.toml`, their tests, `deploy/INSTALL.md` | 1, 2. `yard-setup base` does not wait for t-1913's part of row 1; the public script does. For a Mac, t-1804's tickets |
| 5 | **Built.** The chief on Claude Code: `yard-chief`, `chief-session`, the sudoers rule, the folder, its starter charter and role table | `deploy/setup/yard-chief`+, `deploy/setup/chief-session`+, `deploy/setup/desk/`+, `deploy/starter/chief.md`+ | 4 |
| 6 | **Not built in full.** `yard-setup token chief` is built. `key`, `config`, `families`, `answer`, other tokens and `report` remain, with the key search as a test | `deploy/setup/yard-setup`, its tests | 4 |
| 7 | **Not built.** The interview: its text, the checks behind `status`, resume. Calls the add-a-repo commands | `deploy/setup/interview.md`+, `deploy/setup/yard-setup`, `deploy/starter/chief.md`+ | 5, 6; 3 for one App; rows 11 and 12 of repo-policy.md section 5 for step 8; the t-1727 tickets for a role's own account on Linux |
| 8 | **Not built.** The unattended run on clean Ubuntu, the three failures included; then on a clean Mac | `deploy/setup/test/`+, `.github/workflows/` for the parts with no model | 7; t-1804's tickets for the Mac |
| 9 | **Not built.** Codex hosts the chief | `deploy/setup/chief-session`+, `deploy/setup/yard-setup`, section 3 here | 8 |
| 10 | **Not built.** Fiber | The same | 8 |
| 11 | **Not built.** Pi | The same | 8 |
| 12 | **Not built.** Grok Build | The same | 8 |
| 13 | **Not built.** Antigravity | The same | 8 |

Rows 9 to 13 are planned and not built.
Each tries the four needs of section 3 on Ubuntu and on a Mac, corrects that tool's row, and adds the tool to the script's list for the systems where it worked.

### Starting `yardd` without GitHub

Built:

| Case | Today |
|---|---|
| `[repos]` empty, App keys as `key_path` to files that do not exist | Starts and serves |
| `[repos]` empty, App keys as `key_credential` and no such file | Exits 1, saying the key file is missing |
| No `[github]` table | Starts and serves while `[repos]` is empty. With any repo, config load fails |
| The unit `yardd.service` with a key file missing, or the folder empty | systemd supplies `not-connected` for a missing key; `yardd` exits 1 if the config names that key |

So an install runs with no App and no repo.
`[github]` may be left out while `[repos]` is empty; a repo without it is a config error, at start and at a reload, naming what is missing.
With no `[github]` nothing calls GitHub: no polling, and no wait condition, alert or repeated log line about it.
A command that needs it (`yard gh-token`, and `yard deploy` when it would read yard's own repo) says GitHub is not connected.
`yard doctor` and `check-perms` say `GitHub: not connected yet` as a note and not a failure.

Adding or removing the whole `[github]` table takes a restart: a reload that does either is refused, as one that changes `database` is, says to restart `yardd`, and changes nothing.
It says so before any missing-key error, and also when the same edit adds a repo.
The start after it reads the file and connects.
A change inside an existing table is a reload like any other.

A `key_credential` that is configured and missing, unreadable or malformed (no PEM RSA private key) stops `yardd` at start and refuses a reload; a `key_path` file is read only when it signs (the table's first row).
`yardd.service` keeps both `LoadCredential=` lines and adds `SetCredential=agents.pem:not-connected` and `SetCredential=reviewer.pem:not-connected`, which systemd uses only when that file is not there, so a configured key that reads `not-connected` is a missing one.

## Rejected

- **The chief in the person's own account.**
  Simplest, and the login may be there already.
  But everything the person can open, a misled chief could too, and its token could not be told from theirs.
- **The chief as `yard`, or with `sudo` by default.**
  Either makes a session that reads tickets and web pages root, or as good as root, on the home.
- **A list of commands the chief queues and a root program runs after a yes.**
  Fewer pastes, but it is a root service that takes free text from an agent.
  `yard-setup`'s fixed subcommands give most of it without that.
  It can be looked at again after 1.0.
- **`sudo` rules for a few service commands** (`systemctl restart yardd`).
  Useful, but each rule is a thing to get wrong, and the three failures need none.
- **Asking for keys inside the chat with the tool's own hidden input.**
  Not every tool has one, and what the tool keeps of it would have to be trusted six times over.
- **The chief as a role `yardd` starts.**
  It would be down exactly when it is needed.
- **`yard setup` as a subcommand of `yard`.**
  It must work when `yard` is missing or broken.
- **Turning `enforce` on at the end of setup.**
  It works from the first start, so a later step would only be one to miss.

## Where this shows elsewhere

- identities.md section 1 (what a role's token reaches: the chief's SSH and rights), section 3 (`yardd`'s host on Linux and on a Mac: the chief's account and that it has no `sudo`; `enforce`).
- roles.md section 1, Areas, and section 8: what the chief holds, and with whose rights.
- worker.md section 9a: the chief deploys without `sudo`.
- `AGENTS.md`, the owning docs.
- When ticket 4 is built: `deploy/INSTALL.md`'s opening, to say the script comes first.
- release.md: what a release must pass beside section 7's run, the full round before 1.0, and asking before an update.
- repo-add.md, repo-policy.md: what step 8 and step 9 call, and the defaults for a new repo.
