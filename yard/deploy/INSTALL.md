# Installing yardd

## Opening the chief

After `yard-setup base` has installed the chief, run `yard-chief` from the
person's account. It resumes the previous chat; `yard-chief --new` starts a new
one and `yard-chief --login` repeats Claude Code's login. The chat remains
available when `yardd` or `yard` is broken. To replace the chief's role token,
run `sudo yard-setup token chief` in a separate terminal.

yardd runs as a systemd system unit, so it starts at boot with nobody logged in. These steps are for yardd's host (Linux). Run them from the `yard/` directory of a checkout. `owner/name` stands for each repo yard serves; repeat its steps per repo.

On Ubuntu 24.04, the release's `deploy/setup/yard-setup` can set up the base from an unpacked release with `sudo sh deploy/setup/yard-setup base <release-folder>`. `base` needs Python 3.10 or newer available as `python3` before it starts. It is not yet a complete installer: this manual guide remains available for the other steps. After the base, `sudo sh deploy/setup/yard-setup status` checks progress (`--json` gives the same list); without sudo it reports checks it cannot access. In a separate terminal, `sudo sh deploy/setup/yard-setup login yard-lane claude` starts Claude Code's own interactive lane login, and `login yard-review-run claude` the one for reviews; both are needed. `base` also turns review trust on (section 12), and `status` shows it. Never put credentials in a chat. See [setup design](../docs/design/setup.md) for scope and prerequisites.

The optional helper `yard-update` ([UPDATE.md](UPDATE.md)) fetches a verified CI
build and installs, confirms or undoes it when a request file asks. The manual
steps here work with or without it. One command installs it, under "The update
helper" below.

## Checking the role accounts

Run `check-role-accounts.py` on the empty test machine, as root, after two roles have their accounts, runners and charters and before any role moves to its account on a machine that holds real work ([identities.md section 3](../docs/design/identities/unix-users.md#3-unix-users-and-what-protects-what)). Run it again after a change to the accounts, their runners or those files' owners.

```sh
sudo python3 deploy/check-role-accounts.py [flags] <role> <other role>
```

It prints one `ok` or `FAIL` line per check and exits 1 on any `FAIL`. A forbidden action that succeeds is a `FAIL`, and so is a probe that could not run. It creates no account, login or long-lived token: it says what is missing and stops. Without flags it starts throwaway role sessions, posts throwaway messages to the board, restarts `yardd`, and stops the sessions it started. It refuses a store that holds any ticket. It posts as the first configured role in name order with `activations = false` that is not one of the two roles under test (`chief` in the config `yard-setup` writes). If there is none, it posts nothing and exits 1; `--read-only` does not need one.

| Flag | What it does |
| --- | --- |
| `--read-only` | Only the account, file and socket checks. Starts nothing and may run beside real tickets; a file that does not exist yet, such as the session settings of a role that never ran, is a `FAIL`. Takes no other flag. |
| `--deploy` | Also deploys and rolls back under a running session. |
| `--moved-conversation` | Also tells a session of `yardd`'s user a random word, copies its conversation with `copy-role-conversations.py`, and resumes it as the first role. |
| `--lost-conversation` | Also deletes a throwaway conversation of the first role and prints the answers from before and from a fresh session side by side. |

Logins, by flag. Without `--read-only`, both role accounts need a harness login, since every session runs in its role's account; the script checks them before it posts or starts anything, names each missing one and stops with exit 1. `--moved-conversation` also needs one in `yardd`'s account (`yard`), the user it tells the word to. `--read-only` needs no login in any account, and `--lost-conversation` needs none in `yardd`'s account. Logging in on the test machine needs the owner's yes first. yard's role runs these two checks and files a ticket for any lost knowledge that matters.

## Before you start

You need a user with `sudo` on the host (the commands were written for Ubuntu 24.04), admin rights on each GitHub repo yard will serve, and logins for models of two families (section 7). Install `git`, a C compiler and `curl`, then Rust for yourself, the person building, and check out this repository:

```sh
sudo apt-get update
sudo apt-get install -y git build-essential curl
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
. "$HOME/.cargo/env"
git clone https://github.com/aakshintala/yard.git
cd yard/yard
```

Another user cannot enter your home directory, and `git` among others fails with `Permission denied` when started inside it. So a command that would, such as `git` or a harness run as another user, is written `(cd / && sudo -u <user> ...)`. The parentheses bring your shell back to the checkout.

## 1. Binaries and briefs

Each successful main push of the `yard` workflow keeps `yard-release-linux` (Linux x86-64), `yard-release-linux-arm64` (Linux 64-bit ARM), and `yard-release-macos` (macOS arm64) for 30 days. Each artifact contains both binaries and their briefs. The Linux binaries target `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu`, respectively, on Ubuntu 22.04. CI checks that neither binary needs a glibc symbol version above 2.35, so they run on any host with glibc 2.35 or newer, and the job fails and names the version if one does. The manual install below still builds the picked commit.

Build a commit a full run has passed, never main's head as it stands (`docs/design/worker.md`, section 9a).

**A Mac takes only a commit a Mac has tested.** The macOS tests, `check-macos`, are not in the push run: the `yard-macos` workflow runs them on main's newest commit every three hours, unless they already passed on it. `check-macos` has passed on a commit when a run of it there ended `success` and none failed; each workflow run counts by its newest attempt that ran the tests, so a later timed run that skipped them changes nothing. Unfinished, skipped or never run is not passed: the commit may still go on Linux hosts, and not on a Mac. A failed or cancelled `check-macos` keeps the commit off every host, Linux too; re-running that failed run in Actions replaces its result. `scripts/mac_check.py` checks a commit for the host it runs on, and the blocks below run it before they build. To start the tests (a hand start tests main's newest commit, so build that one):

```sh
gh workflow run yard-macos.yml --repo <owner/name> --ref main
```

`yard deploy start` refuses a deploy with a Mac in it until then, and names that command; `--without <mac>` leaves the Mac out. The update helper checks the same before it fetches.

On a first install there is no `yard` user, config or `yardd` yet, so pick the newest commit of main whose `yard` workflow run on GitHub finished with `success` and that `check-macos` allows on this host (above), then build and install it. Paste the whole block, parentheses included: it stops at the first command that fails, so a refused or unreadable answer from GitHub (its limit on anonymous requests, for one) or a failed checkout builds and installs nothing.

```sh
(
  set -euo pipefail
  answer=$(curl -fsSL 'https://api.github.com/repos/aakshintala/yard/actions/workflows/yard.yml/runs?branch=main&event=push&status=success&per_page=30')
  commits=$(grep '"head_sha"' <<<"$answer" | cut -d'"' -f4)
  commit=$(python3 scripts/mac_check.py aakshintala/yard $commits)
  [[ $commit =~ ^[0-9a-f]{40}$ ]]
  git checkout --detach "$commit"
  cargo build --release
  sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
  sudo install -d -m 755 /usr/local/share/yard/briefs
  sudo install -m 644 briefs/*.md /usr/local/share/yard/briefs/
)
```

From here on, follow the `deploy/INSTALL.md` of the commit the block checked out: the guide you started with may be newer than the build and name files or settings it doesn't have.

On a host that already runs `yardd` (the Upgrade section), build the commit `yard deploy pick` prints. Run the steps as one script with `bash -eu`, so a refused pick, a failed checkout or a failed build stops everything after it: nothing is built or installed from a checkout the pick did not name.

```sh
pick=$(sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard deploy pick --repo <owner/name>)
printf '%s\n' "$pick"
commit=$(printf '%s\n' "$pick" | head -n 1)
# From main: the checkout may be from before the script.
git fetch origin main
mac_check=$(git show origin/main:yard/scripts/mac_check.py)
python3 -c "$mac_check" <owner/name> "$commit"
git checkout --detach "$commit"
cargo build --release
sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
sudo install -d -m 755 /usr/local/share/yard/briefs
sudo install -m 644 briefs/*.md /usr/local/share/yard/briefs/
```

yardd reads the briefs at run time and will not start without all of them.

A repo may have its own briefs, which win file by file for its jobs (`docs/design/repos.md`, "A repo's own briefs"). Yard's repo normally uses the shipped briefs. When selecting a pipeline with no behaviour review, install `deploy/briefs/one-review/review.md` as `review.md` in a repo-specific briefs directory and set `briefs` in Yard's repo table to that directory; it supplies the combined review. For example:

```sh
sudo install -D -m 644 deploy/briefs/one-review/review.md /usr/local/share/yard/briefs-yard/review.md
```

Then set `briefs = "/usr/local/share/yard/briefs-yard"` in the `[repos."<owner>/<name>"]` table.

Yard's own repo also names its macOS check, so an app change built on a Linux host is checked on the Mac host before its merge, with no hand step (`docs/design/repos.md`, section 2, `host_checks`). Put this line in the same table; the host must be in `[hosts]` and run a worker. `app/Cargo.toml` holds the Rune pin:

```toml
host_checks = [{ name = "macos", host = "mac", paths = ["app/**", "app/Cargo.toml", "Cargo.lock"], command = 'cd app && cargo check --locked --target aarch64-apple-ios && cargo nextest run --locked --profile ci -E "$(bash ../yard/scripts/quarantine-skips.sh app --nextest)"' }]
```

## 2. Users and the socket group

Each kind of process has its own user (`docs/design/identities.md`, section 3): `yardd` runs as `yard`, the worker as `yard-worker`, and every lane job, check and git command in a worktree as `yard-lane`, in the runner (section 9). No lane job runs as `yard`, so none can read the store or act as admin. Role sessions are trusted owner-side work and run as yardd's uid, with admin access to the store and the owner's harness login; separate role users are not built.

```sh
sudo groupadd --system yard-clients
sudo useradd --system --create-home --home-dir /var/lib/yard --shell /usr/sbin/nologin yard
sudo useradd --system --create-home --home-dir /var/lib/yard-worker --shell /usr/sbin/nologin yard-worker
sudo useradd --system --create-home --home-dir /var/lib/yard-lane --shell /usr/sbin/nologin yard-lane
sudo chmod 700 /var/lib/yard
sudo chgrp yard-worker /var/lib/yard-lane
sudo chmod 710 /var/lib/yard-lane
sudo chmod 750 /var/lib/yard-worker
for user in yard yard-worker yard-lane; do sudo usermod -aG yard-clients "$user"; done
# Only where a role has its own user (this guide makes none), once per such user:
# sudo usermod -aG yard-clients yard-role-<name>
sudo usermod -aG yard-worker yard      # so `yard doctor` reads worker.toml and asks the runner
```

`yard` is also in `yard-worker`: `yard doctor`, run as `yard`, reads `/etc/yard/worker.toml` (root:`yard-worker`, 0640) and asks the runner, whose socket is 0660 group `yard-worker`, to run `cargo --version` as the lane user (t-1067). The token file is 0400 `yard-worker`, so the group does not reach it. The socket's group is `yard-clients` (`[service] socket_group`, section 7) and its mode is 0660. `/etc/yard/yard.toml` is in that group too (section 7), so every user that runs `yard` reads it and reaches the socket: that is why `yard`, `yard-worker` and `yard-lane` are members. A unit's `SupplementaryGroups=` reaches only its own processes, not a `sudo -u yard` shell (`yard doctor`, section 8) or `sudo -u yard-lane` (the clone, section 6). The worker and runner units name the group as well; `yardd`'s drop-in does (section 8). A role user picks the group up at its next login. The token a caller sends decides what it may do. With `socket_group` set, that drop-in makes `/run/yard` mode 0711 and nothing but the socket is in it: a member of the group passes through to the socket, and nobody lists the directory. A single-host install still makes the group, which `yard.toml` is in, but sets no `socket_group` and installs no drop-in: the socket keeps `yardd`'s group and `/run/yard` stays 0750. The database stays in `/var/lib/yard`, which only `yard` can enter.

`/var/lib/yard-lane` is group `yard-worker`, mode 0710, not 0700. The worker reads the free space on the lanes disk with `statvfs` on the runner's worktrees root, under it; under 0700 that call is refused, the disk is reported unreadable and every build is held. 0710 lets the worker's group pass through to that path and list nothing; the four directories under it (section 9) stay 0700, so the worker still cannot enter the clones or worktrees. This holds on every host with a runner, yardd's host and a lane host whose `yardd` is elsewhere (section 9). Section 10 lists every path's owner and mode.

## 3. Directories

Every path yardd writes must belong to `yard`. A relative path in the config is read against the config file's directory, `/etc/yard`, which `yard` cannot write, so give every path key an absolute path.

```sh
sudo install -d -o yard -g yard -m 0750 \
  /var/lib/yard/clones /var/lib/yard/worktrees /var/lib/yard/jobs /var/lib/yard/tmp
sudo install -d -o yard -g yard -m 0700 /srv/backup/yard   # on the second disk
```

With one disk, keep the backups in a directory on it.

## 4. Toolchain and harnesses

On every install, the activations of a role with no account of its own run in `yardd` as `yard`, so log `yard` in to each harness. Lane jobs and checks run as `yard-lane` and get their own toolchain and logins (section 9). Only a single-host install, whose jobs run in `yardd`, needs the check's toolchain for `yard`. Jobs and the check run with `[jobs] path` as their `PATH`.

- The check's tools depend on the repo's language. Install them where `[jobs] path` (and `worker.toml`'s `path`, section 9) finds them, for example with `sudo apt-get install` into `/usr/bin`. For a Rust repo whose `rust-toolchain.toml` pins a toolchain, `cargo` must be rustup's, installed as the user that runs the check, without its shell profile edits:

  ```sh
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | (cd / && sudo -u yard -H sh -s -- -y --no-modify-path --profile minimal)
  ```

  Its `cargo` is then in `/var/lib/yard/.cargo/bin`.
- Each harness: install its program where `[jobs] path` finds it, such as `/usr/local/bin` (its own instructions), then log the `yard` user in to it (spec 4.6, owner's steps): `(cd / && sudo -u yard -H <harness> login)`, with that harness's own login command.

Each model runs in the harness its `[harness.<name>]` table in `yard.toml` names, and `yard supervise` starts that harness itself. A host that must not run a harness lists it in `refuse_harness` in its `worker.toml` (section 9). `yard doctor` prints each harness's program and the version it reports.

## 5. GitHub Apps

Two Apps (spec 4.6): one the agents act through, and the reviewer, which only posts the review status. Make each on GitHub under Settings, Developer settings, GitHub Apps, New GitHub App. Any free name and homepage URL will do. Untick Webhook "Active": yard receives none. Under "Repository permissions" set, and nothing else:

| Permission | Agents App | Reviewer App |
| --- | --- | --- |
| Contents | Read and write | No access |
| Pull requests | Read and write | No access |
| Issues | Read and write | No access |
| Actions | Read and write | No access |
| Checks | Read-only | No access |
| Commit statuses | Read-only | Read and write |
| Workflows | Read and write, only if a role holds the `workflows` grant (the example config grants it to `switchyard`; `docs/design/identities.md`, section 5) | No access |
| Metadata | Read-only (GitHub adds it) | Read-only (GitHub adds it) |

On each App's page, note its App ID and generate a private key, which downloads a `.pem` file. Under "Install App", install both Apps on every repo yard serves. When `yard.toml` has a `[skills]` table (`docs/design/skills.md`), also install the agents App on that repo, so `yardd` can read it: `yardd` asks for a token with Contents read-only on it, and the reviewer App is not needed there.

Then, on each repo, under Settings, Rules, Rulesets, add a branch ruleset (the owner's step of spec 4.6): enforcement Active, target the default branch, and "Require status checks to pass" with each of the repo's CI checks and `yard/review`. Set the source of `yard/review` to the reviewer App, so nothing else can satisfy it. If GitHub does not offer that source before the App has posted its first status, add the check now and set its source after the first review. Keep the agents App out of the bypass list. Require no approving review: yard's review is the status. Leave the repo's "Allow auto-merge" off.

For a repo that sets `ci_verdict`, require `yard/ci` in place of the repo's CI checks and set its source to the reviewer App too. Both `yard/review` and `yard/ci` are tied to that App. If the reviewer App is replaced, the old App can no longer satisfy its required checks and merges stop: under Settings, Rules, Rulesets, set the source of each required check to the new reviewer App, or restore the saved rules. `yard/ci` applies only to a repo that sets `ci_verdict`.

Store each private key where only root can read it. The unit's `LoadCredential=` lines copy them, at each start, to a directory only the running `yardd` can read (`docs/design/identities.md`, section 5): a shell as `yard` cannot read the source files, and lanes and checks get GitHub tokens from `yard gh-token`, never a key.

```sh
sudo install -d -o root -g root -m 0700 /etc/yard/credentials
sudo install -o root -g root -m 0400 <agents-key> /etc/yard/credentials/agents.pem
sudo install -o root -g root -m 0400 <reviewer-key> /etc/yard/credentials/reviewer.pem
```

yardd will not start when a key a `key_credential` names is missing, unreadable or malformed. The unit itself starts with the folder empty or a key missing: its `SetCredential=` lines put `not-connected` in that file's place, and yardd exits saying the key file is missing. `yard doctor` asks the running `yardd` which keys it loaded.

yardd can also run before the Apps exist. With no repo, leave the `[github]` tables out of `yard.toml` and the folder empty: yardd starts, calls nothing on GitHub, and `yard doctor` and `yard check-perms` say `GitHub: not connected yet`. When the Apps are made, store both keys, add `[github]` and the repos, and restart yardd; `yard config reload` refuses a file that adds or removes the `[github]` table.

### Optional outside GitHub posting key

To allow yard to publish an outside issue or comment after the owner's explicit **Post it** approval, make a personal access token under the intended posting account's GitHub Settings, Developer settings, Personal access tokens. Give it permission to create issues and issue comments on the intended outside repositories (a classic token's `public_repo` scope works for public repositories). Prefer a short expiry and the smallest repository selection GitHub permits; GitHub's organization policy may still refuse the token. This is not either App's private key. Only the owner makes and installs it.

Store it without putting its value in a shell command or shell history: save it in a private file, then install that file:

```sh
sudo install -o root -g root -m 0400 <private-token-file> /etc/yard/credentials/outside.token
```

Add to `yard.toml`:

```toml
[github.outside]
key_credential = "outside.token"
```

Install the updated `yardd.service` (it has `LoadCredential=outside.token:...` and the `not-connected` default), run `sudo systemctl daemon-reload`, and restart `yardd`. `yard doctor` reports whether yardd loaded this optional key, never its value. Missing, unreadable or rejected keys leave manual posting available and do not stop yardd. `--login` on the ask must match the token's account. The only writes yard makes with it are create issue and create issue comment; uncertain outcomes are not retried. Neither `gh-token` nor a worker receives this token.

To disconnect, remove `/etc/yard/credentials/outside.token`, restart yardd, and revoke the token on GitHub; remove `[github.outside]` if no longer wanted. A sent or uncertain draft is never retried when a key is installed or replaced: ask again only after checking GitHub. Delete the original private token file once installed.

## 6. Clone, push credential and git identity

yardd fetches, commits and pushes in one clone per repo at `<clones>/owner/name`, with `git` from the system `PATH`. Git never prompts (`GIT_TERMINAL_PROMPT=0`), so a missing credential fails at once.

GitHub credentials come only from yard. Every git process yard starts asks `yard credential` for a GitHub token, which `yardd` mints: the conductor's own set for the conductor, and a read-only one for a job. No SSH key, deploy key or agent is used, and git refuses the `ssh` transport, so the host's own SSH login cannot reach a remote. Set the identity now. The clone is over `https` and needs `yardd` up, since the token comes from it: section 8 has the command.

```sh
(cd / && sudo -u yard -H git config --global user.name "yard")
(cd / && sudo -u yard -H git config --global user.email "<the address commits carry>")
```

A clone whose `origin` is `git@github.com:owner/name.git` or `ssh://git@github.com/owner/name.git` still works: yard's git config rewrites both to `https://github.com/owner/name.git`. An `origin` on any other ssh address, a `Host` alias included, is refused. Set it to the `https` address with `git remote set-url origin https://github.com/owner/name.git`.

Every git process yard starts, the conductor's and each job's, reads yard's own global git config at `<clones>/.yard-git/config` and no system config (`GIT_CONFIG_NOSYSTEM=1`). Its only credential helper for `github.com` is `yard credential`, so git never asks a helper from the host's own config. yard copies `user.name` and `user.email` from the yard user's global git config into it, so the `git config --global` lines above still name the commits. Other settings in the host's global git config, such as `url.<base>.insteadOf`, are not read. yard rewrites the file before it starts a git process whenever it differs from what yard writes, and starts none when it cannot write it. A job on the same user can still edit it between that rewrite and git's read; only the separate user of migration step 5 takes the file out of a job's reach. Git's `GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS` and `GIT_ASKPASS` from the environment are dropped.

A host other than `yardd`'s runs lanes through its own worker and runner, which reach `yardd` over the network API (`docs/design/identities.md`, ticket 7) with tokens `yardd` issues, never with a login the host holds. Section 9, "A lane host with `yardd` elsewhere", installs one.

The Mac is one too, with launchd daemons in place of systemd units (section 11).

## 7. Config

```sh
sudo install -o root -g yard-clients -m 0640 yard.example.toml /etc/yard/yard.toml
```

Edit it. Set at least:

| Key | Value |
| --- | --- |
| `database` | `/var/lib/yard/yard.db` |
| `clones` | `/var/lib/yard/clones` |
| `worktrees` | `/var/lib/yard/worktrees` |
| `[repos."owner/name"]` | One table per repo, replacing the example's (below) |
| `[github.agents]` `app_id`, `key_credential` | The agents App's id, `"agents.pem"`; delete `key_path` |
| `[github.reviewer]` `app_id`, `key_credential` | The reviewer App's id, `"reviewer.pem"`; delete `key_path` |
| `[jobs] state` | `/var/lib/yard/jobs` |
| `[jobs] briefs` | `/usr/local/share/yard/briefs` |
| `[jobs] check_tmp` | `/var/lib/yard/tmp` |
| `[jobs] path` | `/var/lib/yard/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin` |
| `[service] socket` | `/run/yard/yardd.sock` |
| `[service] backup_dir` | `/srv/backup/yard` |
| `[service] host` | The `[hosts]` entry yardd runs passes on |
| `[service] socket_group` | `yard-clients` |
| `[service] worker_listen` | The address its worker connects to: `127.0.0.1:7879` when the only worker is on this machine (no tailnet needed), or this host's tailnet address and a port when a lane host elsewhere connects |
| `[hosts.<name>] worker_token` | `/etc/yard/yardd-worker.token`, in the table of the host `[service] host` names |

The example's values are placeholders. Change these:

- The repo table's name: `[repos."example/widgets"]` becomes `[repos."owner/name"]`.
- `base_branch`: the repo's default branch, which may be `master` or another name rather than `main`.
- `role`: leave `"flywheel"` for now. The example gives it a table, as it does `surveyor` (`[tickets] unknown_filer`) and `switchyard`; section 8 adds your own role and switches to it.
- `check`: the command that exits 0 when the repo is good, in the repo's own language (`"make test"`, `"npm test"`; `"true"` if it has no tests).
- `check_tests`: a command that runs the tests named as its last arguments. The example's needs `cargo`; delete the line if you have none.
- `deep_paths` and `merge_uncounted`: the example's are a Rust repo's. Delete them or name your own.
- `required_checks` and `main_checks`: the names of the repo's CI checks, without `yard/review`, or both `[]` to count every check there is. A ticket's CI is never green on a repo that has no CI check, so add one first.
- Models: replace `model-a-small`, `model-a`, `model-a-large` and `model-b` everywhere in `[models]` and in each harness's `models` list with real model names. Every review, behaviour and verify list needs a model whose `family` differs from every build and fix model's.
- Harnesses: keep a `[harness.<name>]` table for each harness you installed (section 4) and delete the rest. Each model must be served by exactly one.

A single-host install (no worker) also deletes the host's `worker_token` line and `[service] worker_listen`, and leaves `socket_group` unset. It then skips section 9.

Every install, with a worker or without, sets `[console] listen` or `[client] url`, the address a job `yardd` starts as its own child reaches its network API at. Role activations run in `yardd` on every install until a role has its own account (section 4), so without one no role can start a session, and `yard doctor` fails with "no address for yardd's network API" once a role is configured. Unless the config already has a `[client] url`, add:

```toml
[console]
listen = "127.0.0.1:7878"
```

`[jobs] path` is required: `yardd` will not start without it, and says so naming the key and the file, with the `PATH` it was started with as a line to copy in. Every job and check `yardd` starts, and `yardd`'s own git, run with it as their `PATH`, and with nothing of the `PATH` of the shell or unit that started `yardd`. Name every directory a check's programs and the harnesses live in; `yard doctor` names a check's program it does not find there.

The `worker_token` is what keeps jobs off `yardd`'s user: with it, the host's jobs, checks and git commands run through the worker and its runner (section 9); without it they run inside `yardd`, as `yard`, which only a single-host install does. `[identity] enforce = "on"` is refused while the host has none.

Every user in `yard-clients` reads the same file, so its `yard` command finds the socket.

Write nothing to `/etc/yard/yardd-worker.token`. The worker registers with a token `yardd` issues (section 9), and `yardd` reads the file `worker_token` names only while it has issued no token for the host, so the file need not exist; `yardd` starts without it. An install from before that kept the same secret there and in the worker's file (`sudo install -m 600 -o yard -g yard <token-file> /etc/yard/yardd-worker.token`); it is used until a `worker:<host>` token is issued, and is not read after.

### Roles in `roles.d`

`yard role add` needs all of these, and refuses without them:

- The charter has a line `## May decide`.
- The model is one that `[models]` or a `[[models.pool]]` row lists.
- `[roles] authority` names the authority file, which every brief carries (at most 6000 bytes unless `authority_max_bytes` says otherwise).
- `[roles] auto_mode_rules` names a JSON file with an `autoMode` object, the owner's rules for Claude Code's auto mode.
- The name is not already a role: the example config already has `surveyor`, `flywheel` and `switchyard`.

Starter files are in `deploy/starter/`: a repo role's charter, an authority file, and auto-mode rules that allow nothing extra. Read and edit them to suit, install the two owner's files:

```sh
sudo install -o root -g yard-clients -m 0640 deploy/starter/authority.md deploy/starter/auto-mode.json /etc/yard/
```

and add to `yard.toml`:

```toml
[roles]
authority = "authority.md"
auto_mode_rules = "auto-mode.json"
```

A repo's `role` can name only a role that exists, so add your role first (section 8, after `yardd` is up) and then change `role`. Before adding a second role of your own, set `[roles] standup_chair` to the one that chairs the stand-up.

Set `[jobs] activation_check = ["python3", "-I", "<checkout>/yard/eval/canary.py", "role"]` in `yard.toml` so that a role starts only on a version of its tool that has passed the activation check (`docs/design/harness.md`, "When a tool updates"). `yardd` runs it as its own user, so that user needs the checkout, `cargo` on `yardd`'s `PATH` and a sign-in to the tool. Unset, the version first seen goes on unchecked, the chief is alerted with the roles affected, and a role is held once its tool updates until a check passes. Failed checks alert the chief, except an explicit owner sign-in failure alerts the owner. Set, the version in use is checked first and roles wait for it; `yard activation list` says why. `[]` turns the hold off. A role placed on another machine is checked there instead, by the command that machine's administrator set ("A new target machine's role account").

Each role's table is a file of its own in `/etc/yard/roles.d`, beside `yard.toml`: `roles.d/<name>.toml` holds the keys of the role's `[roles.<name>]` table with no table header, and `roles.d/<name>.md` is its charter. The file's name is the role's name. `[roles]` itself, with `standup_chair` and `standup_wait_minutes`, stays in `yard.toml`. Paths in a role's file, `charter` among them, are read against `yard.toml`'s directory, as every path of the config is.

```sh
sudo install -d -o yard -g yard-clients -m 2750 /etc/yard/roles.d
```

`/etc/yard/roles.d/coordinator.toml`:

```toml
charter = "roles.d/coordinator.md"
model = { model = "claude-opus-5-5", effort = "medium", family = "anthropic" }
max_tokens_per_day = 2000000
```

Config load reads `yard.toml`, then each `roles.d/*.toml` in name order. A name with a table in both places fails the load, naming both files.

`yard role add <name> --charter <file> --model <name> --max-tokens-per-day <n>` writes the two files, checks the whole config and reloads it, with no restart; a failed check leaves no file. It issues no token: a long session for the role needs `yard token issue`. `yard role remove <name>` moves the two files to `roles.d/removed/`, revokes the role's tokens, closes the open topics addressed to it and reloads. It is refused while the role has a running activation, takes an open park or holds an open commitment, and for a role still in `yard.toml`. Both are admin's alone. `yardd` writes `roles.d` as its own user, so the directory is `yard`'s; its set-group bit gives each file `yardd` writes the group `yard-clients`, and `yardd` makes each one 0640, so every `yard` command reads the roles as it reads `yard.toml`.

### Moving a role to `roles.d`

A `[roles.<name>]` table in `yard.toml` still loads, with one warning at each load naming the role and `roles.d/<name>.toml`. Move each such role once, by hand:

1. Cut the table's lines from `yard.toml`, without the `[roles.<name>]` header, into `/etc/yard/roles.d/<name>.toml`.
2. Move the role's charter to `/etc/yard/roles.d/<name>.md`, and set the file's `charter` to `"roles.d/<name>.md"`.
3. Run `yard config reload`. It checks the whole config first and changes nothing when the check fails; the load's warning for the role is gone.

The role is the same role: its name, tokens, lessons, journal and sessions are untouched. The reload's `config.reloaded` is the record of the move.

## 8. Start and check

```sh
sudo install -m 644 deploy/systemd/yardd.service /etc/systemd/system/
sudo install -d -m 755 /etc/systemd/system/yardd.service.d
sudo install -m 644 deploy/systemd/yardd.service.d/socket-group.conf /etc/systemd/system/yardd.service.d/
sudo systemctl daemon-reload
sudo systemctl enable --now yardd
```

The drop-in is for a config that sets `[service] socket_group` (yardd's host, as above). On a single-host install, skip the two lines that name `yardd.service.d`. yardd will not start while a path it writes is not writable by `yard` or a brief is missing; `journalctl -u yardd` names each.

Now clone each repo for `yardd`, with a token it mints (section 6):

```sh
(cd / && sudo -u yard -H git -c credential.helper= -c 'credential.helper=!yard --config /etc/yard/yard.toml credential' \
  -c credential.useHttpPath=true clone https://github.com/owner/name.git /var/lib/yard/clones/owner/name)
```

Add your role (section 7), with a model `[models]` lists in place of `<model>`, make it the repo's, and reload:

```sh
sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard role add coordinator --charter - --model <model> \
  --max-tokens-per-day 2000000 < deploy/starter/charter.md
sudo sed -i 's/^role = "flywheel"$/role = "coordinator"/' /etc/yard/yard.toml
sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard config reload
```

Then check:

```sh
(cd / && sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard doctor)
```

`yard doctor` checks what `yardd` needs to start and the rest: the key files, each clone (present, `origin` reachable, a git identity set), each harness's program and each program the check starts on `[jobs] path`. It prints one line per check and exits 1 if any failed. Run it as `yard`, after the start (the socket directory exists only while yardd runs). On a host with a worker, its lines about the worker do not pass until section 9 is done. `yard status` alone does not show that a ticket can run.

## 9. The worker and its runner

yardd's host runs its lanes through a worker (`docs/design/worker.md`, section 7), never in `yardd`. It is two processes, each with its own user (section 2), so the code a job runs cannot read the worker's token:

- `yard-worker.service` runs `yard worker` as `yard-worker`. It holds this host's worker token, talks to yardd and starts nothing itself.
- `yard-runner.service` runs `yard runner` as `yard-lane`, in `yard-lanes.slice`. It starts every job, check and git command the worker asks for, and listens on `/run/yard-runner/runner.sock` (mode 0660, owner `yard-lane`, group `yard-worker`). The worker cannot enter `yard-lane`'s directories: a job's supervisor listens for a decision or a note on a socket in `/run/yard-runner/runner.send/` (mode 0750, group `yard-worker`), which the worker reaches, and the supervisor takes one only from a user other than `yard-lane`; the runner lists the clones for the worker's `capacity`, and refuses a connection from `yard-lane` itself, so a job cannot use the socket.

A rented host is set up by yard. For a host with `rented` settings, `yardd` does this section's steps itself, with the scripts in `deploy/rented/`; you do two things: add the private network's rules it prints, and sign `yard-lane` in to each model tool through the terminal command it gives, within an hour, or it stops the machine; for a tool yard cannot check, run `touch ~/.yard-signed-in` there once signed in (`docs/design/machines.md`, "First-time setup"). It issues that host's worker token under your yes to rent it, so you run no `yard token issue`. On a work wake, yard checks that the lane user's systemd service is active and that the runner wants and follows it before the host takes jobs. "A rented lane host", at the end of this section, takes you from no account to a running machine. The steps below are for a host you own.

Directories. The runner's group is `yard-worker`, so it can reach what the worker shares with it and nothing that is the worker's alone. The worker keeps its lease in `/var/lib/yard-worker`, which the runner and its jobs can read and not write, so a lane cannot extend its own lease. It keeps its bare repositories in `/var/lib/yard-worker/bare`, which only it can enter: every push and remote branch delete runs there, never in a lane's worktree or clone, so no hook or config a lane plants sees the worker's token. The worker makes that directory, mode 0700, at its first start, and will not start when a directory above it is one another user could write. An existing `worker.toml` that sets no `bare` gets `bare` in the directory of its `lease`, which is `/var/lib/yard-worker/bare` when `lease` is the line below, so it starts unchanged. Without a `lease` line it would get `<state>/bare`, which a `state` of `/var/lib/yard-lane/jobs` puts where the worker cannot go: set `bare` or `lease` before you upgrade.

```sh
sudo install -d -o yard-lane -g yard-lane -m 0700 \
  /var/lib/yard-lane/clones /var/lib/yard-lane/worktrees /var/lib/yard-lane/jobs /var/lib/yard-lane/tmp
```

Then give `yard-lane` its toolchain (the rustup line is for a Rust check; section 4), each harness's login and a git identity:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | (cd / && sudo -u yard-lane -H sh -s -- -y --no-modify-path --profile minimal)
(cd / && sudo -u yard-lane -H <harness> login)
(cd / && sudo -u yard-lane -H git config --global user.name "yard")
(cd / && sudo -u yard-lane -H git config --global user.email "<the address commits carry>")
```

And its clone of each repo. Section 6's command does not work for this user: `yard credential` asks `yardd` as the caller, and `yard-lane` has no token outside a running job, so `yardd` refuses it (a public repo clones anyway, without one). Instead `yard`, as admin, mints a one-hour read-only token, and `yard-lane` uses it once. It passes on stdin, never in argv, and nothing stores it:

```sh
sudo install -d -o yard-lane -g yard-lane -m 0700 /var/lib/yard-lane/clones/owner
(cd / && sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard gh-token --read-only --repo owner/name |
  sudo -u yard-lane -H sh -c 'read -r YARD_GIT_TOKEN && export YARD_GIT_TOKEN &&
    git -c credential.helper= -c "credential.helper=!/usr/local/bin/yard credential" \
      -c credential.useHttpPath=true \
      clone https://github.com/owner/name.git /var/lib/yard-lane/clones/owner/name')
```

Its `cargo` lands in `/var/lib/yard-lane/.cargo/bin`, which `worker.toml`'s `path` puts first on the `PATH` of every job and check; the `PATH` of the runner's unit reaches none of them. Install each harness's program in `/usr/local/bin`, which that `path` also has. Until harness.md H10, each lane host also needed the `delegate` wrapper, which named the ruling for each model; H10 removed it, and a lane host now needs no `delegate` program. One harness needs a user session, which a system unit does not have, so let `yard-lane` keep one with nobody logged in:

```sh
sudo loginctl enable-linger yard-lane
```

The worker's token. The two users of section 2 come first: with a worker and runner on one user, every job could read the token. Issue it through `yardd`, which runs since section 8, as admin, and write it to the worker's `token_file` only, in `/var/lib/yard-worker`, a directory the worker writes: it rotates the token itself before it ends, through `worker.token.next` beside it. Only `yard-worker` reads it, not its group, which the runner shares. `<host>` is yardd's host's name in `[hosts]`. This is an owner step:

```sh
( umask 077; sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard token issue --identity worker:<host> > worker.token )
sudo install -m 400 -o yard-worker -g yard-worker worker.token /var/lib/yard-worker/worker.token
rm worker.token
```

An install from before kept it in `/etc/yard/worker.token`, a directory the worker cannot write, and the worker says "cannot rotate: /etc/yard is not the worker's to write" until it moves. Issue a new token as above, set `token_file` to the new path, restart the worker, then remove the old file and revoke the old token (`yard token list`, then `yard token revoke <id>`, as admin).

`yard status` and `yard doctor` on `yardd`'s host say when a worker's token was not issued, has under 7 days left or expired. An expired one cannot rotate: issue a new one as above.

The worker refuses to start without a global git `user.name` and `user.email` of its own, so set them for `yard-worker` as for the lane user:

```sh
(cd / && sudo -u yard-worker -H git config --global user.name "yard")
(cd / && sudo -u yard-worker -H git config --global user.email "<the address commits carry>")
```

The worker and the runner share one config. The runner ignores `token_file`:

```sh
sudo install -o root -g yard-worker -m 0640 worker.example.toml /etc/yard/worker.toml
```

Keep it at that mode: it may hold the worker's token. `yard doctor` checks its mode and owner by stat, so it passes as `yard`, which cannot read the file, and fails a file the group can write or another user can read, naming the mode it wants. Run as a user that cannot read it, doctor leaves out the worker token's lines, which need the file's contents.

Edit it. Set at least:

| Key | Value |
| --- | --- |
| `yardd` | yardd's `worker_listen` address |
| `host` | This host's name in `[hosts]` |
| `token_file` | `/var/lib/yard-worker/worker.token` |
| `state` | `/var/lib/yard-lane/jobs` |
| `check_tmp` | `/var/lib/yard-lane/tmp` |
| `clones` | `/var/lib/yard-lane/clones` |
| `worktrees` | `/var/lib/yard-lane/worktrees` |
| `path` | `/var/lib/yard-lane/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin`. Required: the worker and the runner will not start without it, and print the `PATH` they were started with as a line to copy in. Every job and check on this host runs with it as its `PATH` |

If a harness must not run on this host, list it in `refuse_harness` now (section 4). Then add these three lines, which the example leaves commented out:

```toml
runner = "/run/yard-runner/runner.sock"
lease = "/var/lib/yard-worker/lease"
bare = "/var/lib/yard-worker/bare"
```

The worker and the runner read `worker.toml` when they start. After any later edit, restart both: `sudo systemctl restart yard-runner yard-worker`.

Start both units. Starting the worker starts the runner first. Both units set `LimitNOFILE=65536:524288`: systemd's default soft limit of 1024 open files is too low for a repo's check, and yard's own store and worker tests fail with "Too many open files" under it.

```sh
sudo install -m 644 deploy/systemd/yard-lanes.slice deploy/systemd/yard-runner.service \
  deploy/systemd/yard-worker.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now yard-runner yard-worker
```

The runner refuses to start while it can read the token file or write the lease (`yard runner --confined`); `journalctl -u yard-runner` names what it found. Check:

```sh
systemctl status yard-runner yard-worker
sudo -u yard-lane cat /var/lib/yard-worker/worker.token    # Permission denied
sudo -u yard-worker stat -f /var/lib/yard-lane/worktrees   # prints the disk
sudo -u yard-worker ls /var/lib/yard-lane/clones           # Permission denied
sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard status    # the host's worker is connected
```

Tools a job keeps (`docs/design/worker.md`, section 9). Optional: with no `[tools]` in `yard.toml`, or no `tools` in `worker.toml`, jobs start unpinned. To pin them, set `[tools] repo` in `yard.toml` (`notify` and `forbid` are optional), make a directory the worker owns and the lane user can read and not write, and name it as `tools` in `worker.toml`:

```sh
sudo install -d -o yard-worker -g yard-worker -m 0755 /var/lib/yard-worker/tools
```

The worker refuses to start when the lane user can write that directory or anything in it, and names the path. Then, as a role, deploy the tools' base-branch head once: `yard tools deploy <sha>`. Until a host holds a version, `yard status` shows its launches waiting on that command. For each harness whose skills directory is set by an environment variable, add it under `[skills]` in `worker.toml` (the example names the form); a harness with an empty value starts unpinned, and the deploy note says so.

Owner's step: in the lane user's harness settings, where a harness allows tools by path, allow `<state>/*/tools/bin/` (with the `state` above, `/var/lib/yard-lane/jobs/*/tools/bin/`). Write it once, with the lane user's other settings. yard writes no harness settings and no deploy changes them.

Then check every path's owner and mode (section 10).

### A lane host with `yardd` elsewhere

A lane host whose `yardd` runs on another machine takes the same worker and runner, with the differences below. Follow this subsection top to bottom in place of sections 2 to 8 and the steps above; it names each step above it reuses. `<host>` is the lane host's name in `[hosts]`, `<url>` is `yardd`'s network API (the `[client] url` its own clients use, section 11 step 2), and `<listen>` is `yardd`'s `worker_listen`.

On this host there is no `yard` user, no `yard.toml` and no socket. `worker.toml` sets `url`, and with it the worker, the runner's git and every job reach `yardd` with `YARD_URL` and a token; nothing reads `YARD_CONFIG`. The worker unit still sets `YARD_CONFIG=/etc/yard/yard.toml`, which is unused here, and the file need not exist. `yard check-perms` and `yard doctor` read a `yard.toml`, so neither runs here: step 10 checks by hand.

1. On `yardd`'s host, for a new host, add its table to `/etc/yard/yard.toml` and restart `yardd`. The file `worker_token` names need not exist, and nothing is written to it: `yardd` reads it only while no `worker:<host>` token is issued, and with neither it refuses the host's worker.

   ```toml
   [hosts.<host>]
   worker_token = "/etc/yard/<host>-worker.token"
   ```

2. On the lane host, install `yard` from the commit `yardd` runs (section 1; a worker whose version or protocol differs is refused). It needs no `yardd`, no briefs and no App keys.

3. Users. Make the `yard-clients` group and leave it empty: both units name it in `SupplementaryGroups=`, and systemd fails to start a unit whose group is missing. Make no `yard` user. The lane user gets `/bin/bash` with a locked password, not `/usr/sbin/nologin`: a harness that runs jobs through a per-user daemon builds each job's environment from the user's login shell, which fails with `nologin`.

   ```sh
   sudo groupadd --system yard-clients
   sudo useradd --system --create-home --home-dir /var/lib/yard-worker --shell /usr/sbin/nologin yard-worker
   sudo useradd --system --create-home --home-dir /var/lib/yard-lane --shell /bin/bash yard-lane
   sudo passwd -l yard-lane
   sudo chmod 750 /var/lib/yard-worker
   sudo chgrp yard-worker /var/lib/yard-lane
   sudo chmod 710 /var/lib/yard-lane
   sudo install -d -o yard-lane -g yard-lane -m 0700 \
     /var/lib/yard-lane/clones /var/lib/yard-lane/worktrees /var/lib/yard-lane/jobs /var/lib/yard-lane/tmp
   ```

   `/var/lib/yard-lane` is 0710 in group `yard-worker` for the free-space reading (section 2). On an existing lane user, change the shell with `sudo usermod --shell /bin/bash yard-lane`, then restart its user manager, which keeps the old shell until then: `sudo systemctl restart user@$(id -u yard-lane).service`.

4. Git identity for both users. The worker refuses to start without a global `user.name` and `user.email` of its own, and the lane user's commits carry its own:

   ```sh
   for user in yard-worker yard-lane; do
     (cd / && sudo -u "$user" -H git config --global user.name "yard")
     (cd / && sudo -u "$user" -H git config --global user.email "<the address commits carry>")
   done
   ```

5. The worker's token, after the users of step 3: with a worker and runner on one user, every job could read it. On `yardd`'s host, issue it through `yardd`. The token must be one `yardd` issued: random bytes, such as `openssl rand` output, are refused at registration. Carry the file to the lane host and remove it on `yardd`'s:

   ```sh
   ( umask 077; sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard token issue --identity worker:<host> > <host>.token )
   ```

   On the lane host, write it to the worker's `token_file` only, in `/var/lib/yard-worker`, which the worker writes, so it can rotate the token. Only `yard-worker` reads it, not its group, which the runner shares. Then remove the carried file:

   ```sh
   sudo install -d -m 755 /etc/yard
   sudo install -m 400 -o yard-worker -g yard-worker <the carried file> /var/lib/yard-worker/worker.token
   ```

   The order, for a first install and for a replacement: issue, write the `token_file`, start or restart the worker (step 9), then revoke the old token by its id, as admin, on `yardd`'s host. An install from before kept the token in `/etc/yard/worker.token`, where the worker cannot rotate it: replace it this way at the new path, and set `token_file` to it.

   ```sh
   sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard token list          # names the old id
   sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard token revoke <id>
   ```

6. `worker.toml`. Install it as above (`sudo install -o root -g yard-worker -m 0640 worker.example.toml /etc/yard/worker.toml`) and set the keys of the table above, with `yardd` set to `<listen>`, `host` to `<host>`, and the `runner`, `lease` and `bare` lines. Add `url`, and set no `socket`:

   ```toml
   url = "<url>"
   ```

7. The lane user's tools. As `yard-lane`, install the toolchain (section 4, with its home in place of `/var/lib/yard`), each harness's program in `/usr/local/bin`, and log each harness in; keep its user session with `sudo loginctl enable-linger yard-lane`, as above. Jobs and checks get `worker.toml`'s `path` as their `PATH`, and nothing of the runner unit's. A harness installed per user, under `~/.local/bin`, needs that directory in `path`:

   ```toml
   path = "/var/lib/yard-lane/.local/bin:/var/lib/yard-lane/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin"
   ```

   `TMPDIR` should be the lane user's own tmp directory, not the shared `/tmp`:

   ```sh
   sudo install -d -m 755 /etc/systemd/system/yard-runner.service.d
   sudo tee /etc/systemd/system/yard-runner.service.d/lane-env.conf >/dev/null <<'EOF'
   [Service]
   Environment=TMPDIR=/var/lib/yard-lane/tmp
   EOF
   ```

   Give the login shell the same `PATH` as `path`, for a harness whose daemon reads it (step 3):

   ```sh
   sudo -u yard-lane tee /var/lib/yard-lane/.profile >/dev/null <<'EOF'
   export PATH="$HOME/.local/bin:$HOME/.cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin"
   EOF
   ```

   A check's environment is only `PATH`, `HOME`, `USER`, `LANG`, `CARGO_HOME` and `RUSTUP_HOME`, plus `check_env`. Anything else a check needs goes in `check_env`, in `yardd`'s `yard.toml` (`[jobs] check_env`, or the repo's own `check_env`).

8. The lane clone, one per repo. The `--config /etc/yard/yard.toml` form of section 6 does not work here: there is no `yard.toml`. The worker's user mints a one-hour read token, and the lane user uses it once. It passes on stdin, never in argv, and nothing stores it:

   ```sh
   sudo install -d -o yard-lane -g yard-lane -m 0700 /var/lib/yard-lane/clones/owner
   (cd / && sudo -u yard-worker sh -c 'YARD_URL=<url> YARD_TOKEN="$(cat /var/lib/yard-worker/worker.token)" \
       /usr/local/bin/yard gh-token --read-only --repo owner/name' |
     sudo -u yard-lane -H sh -c 'read -r YARD_GIT_TOKEN && export YARD_GIT_TOKEN &&
       git -c credential.helper= -c "credential.helper=!/usr/local/bin/yard credential" \
         -c credential.useHttpPath=true \
         clone https://github.com/owner/name.git /var/lib/yard-lane/clones/owner/name')
   ```

9. Start both units, as above:

   ```sh
   sudo install -m 644 deploy/systemd/yard-lanes.slice deploy/systemd/yard-runner.service \
     deploy/systemd/yard-worker.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now yard-runner yard-worker
   ```

   After any change to the drop-in, run `sudo systemctl daemon-reload` and restart both units. Then revoke the old token, if there was one (step 5).

10. Check by hand, in place of `yard check-perms` and `yard doctor`:

    ```sh
    systemctl is-active yard-runner yard-worker                   # active, twice
    sudo -u yard-lane cat /var/lib/yard-worker/worker.token       # Permission denied
    sudo -u yard-lane touch /var/lib/yard-worker/probe            # Permission denied
    sudo -u yard-worker stat -f /var/lib/yard-lane/worktrees      # prints the disk
    sudo -u yard-worker ls /var/lib/yard-lane/clones              # Permission denied
    sudo stat -c '%U %a' /var/lib/yard-worker/bare                # yard-worker 700
    sudo -u yard-worker sh -c 'YARD_URL=<url> YARD_TOKEN="$(cat /var/lib/yard-worker/worker.token)" \
      /usr/local/bin/yard gh-token --read-only --repo owner/name >/dev/null' && echo ok   # ok
    ```

    On `yardd`'s host, `yard status` shows `<host>` connected, with no disk condition.

### A rented lane host

Yard can rent a machine from boat.dev and use it as a lane host (`docs/design/machines.md`).
It puts the machine to sleep when no ticket needs it and wakes it for the next one.
Follow this subsection top to bottom; sections 1 to 8 come first, because `yardd` runs on a machine of your own.
None of the steps above is needed for the rented host: yard does them itself.
The boat.dev lane-host trial (t-3201) used a real account: setup took 28 minutes from the owner's yes to ready, with three commands and four sign-ins by the owner and two keys needed once.
The first ticket took 28 minutes without anyone stepping in; three tickets were built and merged.
Work started about 30 seconds after a short sleep and 1.5 to 2.5 minutes after a full stop; two full stops passed after the disk-settlement fix, and a deploy missed during sleep was applied on wake.
Yard counted $0.25, not compared with boat.dev's figure.
The owner is keeping the lane host and will be asked again on 2027-01-24, so its deletion was not tried; reaching the monthly limit was not tried either.
Other questions the trial did not answer are marked not tried in `docs/design/machines.md`, sections 6 and 9.

Know these things before you start:

- **The service can read the disk.** Whoever runs the service can read everything on the machine, and its disk holds your repos, the worker token, the machine's place on your private network and the model sign-ins you make there. Rent only if you trust the service that far.
- **A ticket that needs a Mac still needs one.** A rented machine runs Linux, so a ticket marked for a Mac waits for your Mac (section 11).
- **Keys expire.** A boat.dev key lasts 30 days unless you choose another time, and at most 365. Once it has expired yard can no longer start, stop or delete the machine, so put its last day in your calendar.
- **Yard never buys a plan or changes one.** You do that, and you end it yourself.

What it costs, as boat.dev stated it in December 2026 ([its pricing page](https://boat.dev/pricing) has today's figures):

| What | Price |
|---|---|
| The plan | From $20 a month; also $100, $250, $500, $1000 and $2000 |
| Size `small` | $0.018 an hour while it runs |
| Size `default`: 4 processors, 8 GB of memory, 51 GB of disk | $0.036 an hour while it runs |
| Size `large` | $0.072 an hour while it runs; needs the $100 plan or a larger one |
| Size `xlarge` | $0.200 an hour while it runs; needs the $250 plan or a larger one |
| A machine that sleeps | Nothing beyond the plan |

A free trial lasts 7 days, asks for a card, and lets a machine run for at most 2 hours at a time.
A sleeping machine's disk is kept for at least 14 days; yard wakes the machine for a few minutes before then, so the disk stays.
The model tools are paid for as anywhere else.

Every `yard` command below is run on `yardd`'s host, as its user and over its socket, because the commands that rent are refused over the network.
Define this once in the shell you use; `YARD_URL=socket` keeps the command on the socket although step 2 sets `[client] url`:

```sh
yardcmd() { (cd / && sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml YARD_URL=socket yard "$@"); }
```

Once `[client] url` is set, the other `sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard ...` commands of this guide need `YARD_URL=socket` too.

1. What `yardd` itself needs. Setup copies these to the machine or reads them, and stops before it makes a machine if one of the first three is missing.
   - A git identity for `yard` (section 6): `(cd / && sudo -u yard -H git config --global user.email)` prints an address.
   - A `yardd` built from a git checkout, as section 1 builds it.
   - Yard's own repo among the `[repos]` tables, with `[service] own_repo = "<owner>/<name>"` naming it: the machine fetches the build of the commit `yardd` runs from that repo's `yard` workflow, with a short-lived token from your GitHub App. GitHub keeps a build for 30 days, so update `yardd` first if it is older.
   - One role with `chief = true` and `activations = false`, in whose name yard asks you. `yard role add` cannot make one. If you have none, write `/etc/yard/roles.d/chief.toml` as `docs/design/setup.md` says under "Token, charter, authority".
   - A passkey, since only you can say yes to spending money. Step 2 makes one if you have none.

2. The private network. The machine reaches `yardd` over Tailscale, so neither needs a public address.
   1. Make an account at <https://tailscale.com> if you have none. Install Tailscale on `yardd`'s host and on the phone or laptop you will answer from (<https://tailscale.com/download>), and sign both in to that account. On `yardd`'s host that is `sudo tailscale up`.
   2. Run `tailscale ip -4` and `tailscale status` on `yardd`'s host. The first prints `<yardd's address>`; the second lists the other device's address, `<another device>` below.
   3. In Tailscale's admin console, under DNS, turn on MagicDNS and HTTPS certificates. `yardd`'s host then has a name such as `box.example.ts.net`.
   4. In `/etc/yard/yard.toml` set the keys below, adding each to its table if the table is there already: a second table of the same name fails the load. `<name>` is the full name of `yardd`'s host from the step before.

      ```toml
      [service]
      worker_listen = "<yardd's address>:7879"

      [client]
      url = "https://<name>"

      [console]
      listen = "127.0.0.1:7878"
      origin = "https://<name>"
      rp_id = "<name>"
      ```

      If `yardd`'s own host has a worker, its `/etc/yard/worker.toml` names that address in its `yardd` key; change it there too, and restart `yard-worker` after `yardd`.
   5. Restart `yardd` and put HTTPS in front of its network API:

      ```sh
      sudo systemctl restart yardd
      sudo tailscale serve --bg --https=443 http://127.0.0.1:7878
      ```

   6. If `yardcmd owner list` shows no passkey, run `yardcmd owner enroll --label phone`. It prints a code that is good for 10 minutes. Open `https://<name>/enrol` on the phone or laptop, type the code, and sign in to the console with the passkey it makes.

3. Tailscale's rules. In the admin console, open Access controls and edit the policy so that it holds the text below, with the two addresses filled in. Merge each part into the one of the same name that is already there.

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

   Rules only add access, and a new network's policy usually has one rule from `*` to everything, which would let the rented machine reach all your devices.
   In every rule whose source (`src`) is `*`, change the source to `autogroup:member`, which means your own devices.
   Tailscale refuses to save a policy whose `tests` fail, so a policy that saves has closed that hole.
   Yard never edits the policy.
   Setup checks from the machine that the rules hold, and stops with the text to add if they don't.

4. Tailscale's key. It must come after step 3, since a tag can be chosen only once the policy names it. In the admin console's settings, make an OAuth client ([Tailscale's page on them](https://tailscale.com/docs/features/oauth-clients)) with write access to the scopes `auth_keys` and `devices:core`, each with the tag `tag:yard-rented` and no other scope. Tailscale shows the client's secret once. Put both in a file of exactly two lines on `yardd`'s host, the client ID first and the secret second. This opens an editor on an empty file only root can read, then gives `yard` a copy only it can read:

   ```sh
   sudo install -m 0600 /dev/null /root/tailnet.key
   sudo nano /root/tailnet.key          # line 1: the client ID; line 2: the secret
   sudo install -o yard -g yard -m 0400 /root/tailnet.key /etc/yard/tailnet.key
   sudo rm /root/tailnet.key
   ```

5. The boat.dev account, plan and key.
   1. Sign up at <https://boat.dev> with GitHub, Google or a code sent by email.
   2. Choose a plan there. The $20 plan runs sizes `small` and `default`.
   3. Open <https://boat.dev/dashboard?tab=api-keys> and make a key with these scopes and no others: `sandbox.create`, `sandbox.read`, `sandbox.update`, `sandbox.stop`, `sandbox.resume`, `sandbox.delete-own`, `exec` and `account.read`. Choose how long it lasts, and note the day it ends ([boat.dev's page on keys](https://docs.boat.dev/api-keys)).
   4. Put the key, alone on one line, in a file on `yardd`'s host:

      ```sh
      sudo install -m 0600 /dev/null /root/boat.key
      sudo nano /root/boat.key
      sudo install -o yard -g yard -m 0400 /root/boat.key /etc/yard/boat.key
      sudo rm /root/boat.key
      ```

   5. On the computer you will sign in to the model tools from, install boat.dev's own command, open a new terminal and sign in ([its quickstart](https://docs.boat.dev/quickstart)). Step 9 needs it.

      ```sh
      curl -fsSL https://boat.dev/install | sh
      boat login
      ```

   Yard reads both key files at each use and copies them nowhere.
   To replace a key, make a new one, install it over the old file the same way, and then end the old one on the service's page.
   A new boat.dev key may not be allowed to delete a machine an older key made: yard then says so, and you delete that machine on boat.dev's dashboard.

6. The toolchain script, if your repos' checks need more than a plain Ubuntu machine has: compilers, test tools, a database. Write it as `/etc/yard/rented-toolchain.sh`, beside `yard.toml`. Setup runs it on the machine as root, for at most an hour, and runs it again when its text changes, so it must be safe to run twice. After setup finishes, a changed script runs at the machine's next start for work before it takes jobs; a wake only to keep the disk does not run it. It starts with a `#!` line and installs programs where every user finds them, such as `/usr/local/bin`. It is kept on the machine, so put no secret in it. It is also a good place to install the model tools. For a repo that needs `make` and a C compiler:

   ```sh
   #!/bin/sh
   set -eu
   export DEBIAN_FRONTEND=noninteractive
   apt-get update
   apt-get install -y build-essential
   ```

   Make it readable by `yard`: `sudo chmod 644 /etc/yard/rented-toolchain.sh`.

7. The config. Add this to `/etc/yard/yard.toml`. `rented-1` is the name you choose for the host; write no `worker_token` for it, because `yardd` issues that itself. Leave the `toolchain` line out if you wrote no script.

   ```toml
   [rentals.boat]
   kind = "boat"
   key_path = "/etc/yard/boat.key"

   [network]
   kind = "tailscale"
   tag = "tag:yard-rented"
   key_path = "/etc/yard/tailnet.key"

   [hosts.rented-1]
   lanes = 2                            # tickets it works on at once
   builds = 1                           # builds it runs at once

   [hosts.rented-1.rented]
   rental = "boat"
   size = "default"
   monthly_limit_usd = 40               # the plan's price counts, so at least that
   idle_minutes = 20                    # asleep after this long with nothing to do
   toolchain = "rented-toolchain.sh"
   ```

   On a free trial also set `worker_lease_secs = 6600` under `[service]`: a machine's deadline is that and 10 minutes more, and the trial allows 2 hours.
   Then restart `yardd` and check. Nothing is rented yet.

   ```sh
   sudo systemctl restart yardd
   yardcmd doctor
   ```

   These lines are about renting, and each must pass:

   | Line | When it fails |
   |---|---|
   | `[client] url for rented hosts` | Set `[client] url` to the network API address the rented host can reach |
   | `[rentals.boat] key`, `[network] key` | The file is missing, or others than `yard` can read it: install it again as in steps 4 and 5 |
   | `[rentals.boat] answers`, `[network] answers` | The service did not answer, or refused the key: it has expired, or lacks a scope |
   | `worker_lease_secs within [rentals.boat]'s longest deadline` | Set `worker_lease_secs` to the number it gives, or less |
   | `[hosts.rented-1.rented] price` | The service states no price for that `size`: check its name |

   A key given by `key_credential`, a file name in the unit's credentials, can't be seen by `yard doctor`, which then says `cannot check`; `key_path` avoids that.

8. The yes.

   ```sh
   yardcmd host rent rented-1
   ```

   It prints the number of a question, `P-<number>`, and rents nothing.
   Open the question in the console at `https://<name>`.
   It states the price, the plan, the limit and what the service can read.
   Choose `Yes, rent it`.
   Yard then makes the machine and sets it up; `yardcmd host list` shows the machine's state.
   Setup takes a while, mostly to clone your repos and run your script.
   Before installing the binary, yard fixes ownership and permissions on the installer-checked folders under `/usr/local`, without changing their contents; a link at one of those paths stops setup.
   A step that fails three times stops the machine, and yard tells you the step and puts its last 20 error lines, redacted and limited in length, under Show the detail.
   Put that right and run `yardcmd host rent rented-1` again: it goes on where it stopped and asks nothing new.

9. The model tools. When all else is done, yard tells you in the console that the machine waits for you to sign in, and gives the command that opens a terminal on it, `boat ssh <id>`. You have an hour. After that yard stops the machine, and `yardcmd host rent rented-1` starts it again with a new hour.
   1. On the computer of step 5, run that command.
   2. Become the user the jobs run as: `sudo -iu yard-lane`.
   3. Install each model tool your config has a `[harness.<name>]` table for, unless your script did. Follow the tool's own install page, and check that the program is in `~/.local/bin`, `~/.cargo/bin` or `/usr/local/bin`: nothing else is looked in.
   4. If Fiber is configured, its provider extensions must be installed and its hub running before sign-in: from the `yard-lane` shell, install the provider extensions you need and run `fiber hub install` (see also “A role's Fiber” below). The Fiber installer normally adds its extensions. Linger keeps the hub running after you leave.
   5. Sign in to each, with the tool's own command, as section 4 does for `yardd`'s host. Yard never copies a sign-in from another machine.
   6. If yard's message names a tool it cannot check, run `touch ~/.yard-signed-in` once you have signed in to it.

   Yard notices by itself, makes its last checks and tells you the host is set up.
   `yardcmd host list` then says `connected`, and the host takes tickets from then on, and none before.

10. From day to day you do nothing. Yard puts the machine to sleep after `idle_minutes` with nothing to do, wakes it for a ticket, stops it before the month's cost passes the limit, and leaves a sleeping machine out of a deploy and updates it when it wakes.
    The runner follows the lane user's systemd user service, which yard starts and checks again on wake, so the user's services can come back before work starts.
    After a full stop, files appear on a temporary disk while the real disk downloads, then the real disk replaces it.
    Yard makes the lane user's service and runner wait for that swap, up to 480 seconds, before starting: a socket, or anything else tied to a file opened before the swap, must be opened afterwards, or it remains tied to the retired disk.
    To do it by hand:

    ```sh
    yardcmd host list                     # state, and what this month has cost
    yardcmd host sleep rented-1           # once its jobs end; with --now, at once
    ```

    To raise the limit, change the config, restart `yardd` and run `yardcmd host rent rented-1`, which asks you again. For another size, delete the machine (step 11), change `size`, restart `yardd` and rent again.

11. To delete it, run:

    ```sh
    yardcmd host delete rented-1
    ```

    This too only asks: the question lists the tickets placed there and any work that is not pushed, because the disk is lost.
    Choose `Yes, delete it` in the console.
    Yard parks those tickets, ends the machine's token, takes it off the private network and has the service delete it.
    `yardcmd host list` says `leaving` until it is gone, then `not rented`.
    If the service refuses, yard tells you what to delete on the service's own page.

    To stop renting altogether, do the rest yourself, after the machine is gone and not before, since yard needs the keys to delete it:
    remove `[hosts.rented-1]`, `[hosts.rented-1.rented]`, `[network]` and `[rentals.boat]` from `yard.toml` and restart `yardd`;
    delete `/etc/yard/boat.key` and `/etc/yard/tailnet.key`;
    end the key on boat.dev's dashboard and the OAuth client in Tailscale's settings;
    and cancel the boat.dev plan, which costs the same whether or not you have a machine.

## 10. Paths, owners and modes

This table is what the steps above make, and what `yard check-perms` checks. A path with no line here is not one `yardd` relies on to keep a lane out.

| Path | Named by | Owner | Mode |
| --- | --- | --- | --- |
| `/var/lib/yard`: the store's directory | the directory of `database` | `yard` | 0700 |
| `/var/lib/yard/yard.db`: the store | `database` | `yard` | 0600 |
| `/srv/backup/yard`: backups | `[service] backup_dir` | `yard` | 0700 |
| `/run/yard/yardd.sock`: the socket | `[service] socket` | `yard`, group `yard-clients` | 0660 |
| `/etc/yard/credentials`: the App keys' source | `LoadCredential=` in `yardd.service` | root | 0700 |
| `/var/lib/yard/worktrees`: `yardd`'s worktrees root | `worktrees` | `yard` | 0750 |
| `/var/lib/yard-lane`: the lane user's home | the lane user's home (section 2) | `yard-lane`, group `yard-worker` | 0710 |
| `/var/lib/yard-lane/worktrees`: the runner's worktrees root | `worktrees` in `worker.toml` | `yard-lane` | 0700 |
| `/etc/yard/yardd-worker.token`: `yardd`'s copy of the worker token, only on an install from before the worker's token was issued; `yard check-perms` skips it when absent | `[hosts.<name>] worker_token` | `yard` | 0600 |
| `/var/lib/yard-worker/worker.token`: the worker's token | `token_file` in `worker.toml` | `yard-worker` | 0400 |
| `/var/lib/yard-worker`: the token's directory, where the worker rotates it, and the lease's | the directory of `token_file` | `yard-worker` | 0750 |
| `/run/yard-runner/runner.send`: a job's send socket, one a job | `runner` in `worker.toml`, extension `send` | `yard-lane`, group `yard-worker` | 0750, sockets 0660 |
| `/var/lib/yard-worker/bare`: the worker's bare repositories | `bare` in `worker.toml` | `yard-worker` | 0700 |
| A role's token file | the role's `[client] token_file` | `yard-role-<name>` | 0600 |
| A role account's home | account database for `[roles.<name>] account` | the role account | 0700 |
| A role's runner socket | `[roles.<name>] runner`, or the account's default socket | the role account and its own group | 0660 |

For each configured role account, `yard check-perms` also checks that its only groups are its own and `yard-clients`, and that it is not in `yard` or `yard-worker`.

`yard check-perms` does not check the lane user's home; section 9's `stat -f` and `ls` checks do it by hand. `yardd` makes the store 0600, and the socket and `/run/yard` (0711 with `socket_group`, else 0750) at each start. `/etc/yard/credentials` is checked when an App has `key_credential`.

```sh
sudo yard check-perms --config /etc/yard/yard.toml --worker-config /etc/yard/worker.toml
```

Run it as root, while `yardd` runs: the socket exists only then. It prints one line per path: `ok`, `FAIL` with the owner and mode the path has and those it should have, `cannot check:` with the reason (no such path, no access, no such user), or `skip` for a path that is not configured, such as a role token file in a config that names none, or one the caller cannot see. It reads `worker.toml` only when given `--worker-config`; without it the worker's lines are skipped, as on a single-host install. The Mac has no `yard.toml`; `deploy/macos/check-lane.sh` checks its paths (section 11). It exits 1 on any `FAIL`, else 2 on any `cannot check:`, else 0.

## 11. The Mac as a lane host

The Mac is a lane host like a box (section 9, A lane host with `yardd` elsewhere). It has its own `yard-worker` and `yard-lane` users. The worker and the runner run as launchd daemons, and every lane job, check and git command runs as `yard-lane`. Neither user is in `staff` or `admin`, so a lane job cannot enter the owner's home or open the owner's Keychain. So the Mac sets `only_marked = false` and claims any ticket, with first claim on tickets marked `host:mac` (`docs/design/order.md`, t-1102).

This section is for a Mac whose `yardd` runs on another machine. A Mac can also be yardd's host, with no other machine: that is decided and designed, and not built, so there are no steps for it yet (`docs/design/identities.md` section 3, "yardd's host (a Mac)"). There `yardd` runs as its own account, `yard`, and each role as another. Do not run `yardd` as the owner's own account, as `yard-lane`, or as any account that runs something else.

On any host, after three consecutive failed zero-token activation starts, all roles are held and the owner receives one alert naming the host and last stderr line. Repair the harness login or permissions of the account the roles run as, then run `yard activation resume` as admin. Restarting yardd or successfully reloading config also clears the hold; queued activations wait, with no timed retry (roles.md, section 7).

No GitHub credential is kept on a Mac that is a lane host only, or in its clones. Every git process yard starts on the Mac asks `yard credential` for a token. That command gets a 1-hour agents-App token from `yardd` over the network API: read-only for a job, and the conductor's set for the worker's push.

The owner does these steps by hand. They are not the team's (the keep list): sudo on the Mac, the users, each harness credential for `yard-lane`, and the tailnet's access rules. No lane signs (`docs/design/app.md`), so `yard-lane` needs no signing identity: an app build or test runs unsigned.

### On yardd's host, as root

1. `[service] worker_listen` is yardd's host's tailnet address (section 7). Allow the Mac to reach that port in the tailnet's access rules.
2. Turn on the network API, which the Mac's worker, git and jobs use. In `/etc/yard/yard.toml` set `[console]` as below, adding to the table section 7 may already have made (a second `[console]` table fails the load), restart `yardd`, then put HTTPS in front of the loopback port. `origin` is the name `tailscale serve` gives yardd's host: `yardd` answers a request whose `Host` is not that name or the loopback address with 421. The proxy also serves the console, which has its own sign-in. Allow the Mac to reach it in the tailnet's access rules.

   ```toml
   [console]
   listen = "127.0.0.1:7878"
   origin = "https://box.example.ts.net"
   ```

   ```sh
   sudo systemctl restart yardd
   sudo tailscale serve --bg --https=443 http://127.0.0.1:7878
   ```

3. Add the host and restart `yardd`. The file `worker_token` names need not exist and nothing is written to it (section 9, step 1).

   ```toml
   [hosts.mac]
   lanes = 1
   builds = 1
   worker_token = "/etc/yard/mac-worker.token"
   ```

4. Issue the Mac's token through `yardd`, after the Mac's users exist (step 2 below). It is the `worker:mac` identity and lasts 30 days; the worker rotates it with under 7 days left. A Mac off past its end comes back refused: issue another and replace the file. Carry the file to the Mac and remove it here.

   ```sh
   ( umask 077; sudo -u yard env YARD_CONFIG=/etc/yard/yard.toml yard token issue --identity worker:mac > mac.token )
   ```

### On the Mac, as the owner with sudo

1. Build `yard` from the commit yardd's host runs and install it. A worker whose version or protocol differs from `yardd`'s is refused, with a reason naming both builds.

   ```sh
   cargo build --release
   sudo install -d -m 755 /usr/local/bin
   sudo install -m 755 target/release/yard /usr/local/bin/yard
   ```

2. Users, groups and directories. The script makes `yard-worker` and `yard-lane` with `dscl`: hidden, no password, ids under 500, each in its own group only. It makes their homes and the paths below with the owners and modes of section 10, and fails if either user is in `staff` or `admin`:

   ```sh
   sudo sh deploy/macos/install-users.sh
   ```

   | Path | Owner | Mode | What |
   | --- | --- | --- | --- |
   | `/var/lib/yard-worker` | `yard-worker` | 0750 | Home: the token, the lease, `bare`, `log` |
   | `/var/lib/yard-lane` | `yard-lane`, group `yard-worker` | 0710 | Home: the worker reads the lanes disk's free space and lists nothing (section 2) |
   | `/var/lib/yard-lane/{clones,worktrees,jobs,tmp,log,.config/yard}` | `yard-lane` | 0700 | The runner's roots, its log and the harness credentials |
   | `/var/lib/yard-lane/run` | `yard-lane`, group `yard-worker` | 0750 | The runner's socket (0660). `/var/run` is emptied at boot |

   The owner's home must keep others out. macOS makes it 0750, group `staff`, which `yard-lane` is not in; check that it is no wider (`ls -ld ~`).

3. Xcode. Install the command-line tools, or Xcode for the iOS target that `host_checks` builds, and accept its licence once for every user: `sudo xcodebuild -license accept`. `yard-lane` needs no membership in `_developer`: no lane debugs or signs.

4. The lane user's toolchain, as `yard-lane`. Install rustup without its profile edits. The app pin in `app/rust-toolchain.toml` is channel `1.99.1`; rustup installs a pinned toolchain on first use, not its non-host targets. Install this pinned toolchain with the iOS target and the app's components. When that pin moves, run the command again with the new version:

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o /tmp/rustup-init.sh
   sudo -u yard-lane -H sh /tmp/rustup-init.sh -y --no-modify-path --profile minimal
   sudo -u yard-lane -H sh -c '"$HOME/.cargo/bin/rustup" toolchain install 1.99.1 --profile minimal --component clippy,rustfmt --target aarch64-apple-ios'
   sudo -u yard-lane -H tee /var/lib/yard-lane/.zprofile >/dev/null <<'SH'
   export PATH="$HOME/.local/bin:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin"
   SH
   ```

   Install each harness's program system-wide (`/opt/homebrew/bin` or `/usr/local/bin`) or as `yard-lane` under `~/.local/bin`. Install Fiber with its release installer, as `yard-lane`, without changing shell profiles:

   ```sh
   sudo -u yard-lane -H sh -c 'curl -fsSL https://github.com/aakshintala/fiber/releases/latest/download/install.sh | sh -s -- --no-path'
   ```

   The installer defaults to `~/.local/bin` (`FIBER_INSTALL_DIR` or `--dir` can change it). Keep its destination in `worker.toml`'s `path` and the lane user's login-shell `PATH`. If you choose another destination, change the Fiber executable in the hub plist and `check-lane.sh` too. `cargo nextest`, which the macOS check runs, installs as `yard-lane` with `cargo install --locked cargo-nextest`. Keep `/usr/sbin` before `/usr/bin`: nextest's build needs `/usr/sbin/dtrace`.

5. Harness credentials. A daemon has no login session and no login Keychain, so each harness reads its credential from a file under `yard-lane`'s home, owner `yard-lane`, mode 0600 (`docs/design/worker.md`, section 7). Do not turn on auto-login for `yard-lane`: it would weaken the Mac for every user. Write the file the runner's plist reads, `/var/lib/yard-lane/.config/yard/harness.env`, one `NAME=value` a line; model jobs get these variables, and checks do not:

   ```sh
   sudo -u yard-lane -H sh -c 'umask 077; cat > ~/.config/yard/harness.env'   # paste, then Ctrl-D
   ```

   | Harness | Credential on the Mac |
   | --- | --- |
   | `claude` | `CLAUDE_CODE_OAUTH_TOKEN=<token>` in `harness.env`. Make the token with `claude setup-token`, signed in as the owner; it lasts a year |
   | `grok` | Unsupported on the Mac until its login is shown to live in a file. On a box, the owner runs `grok login --device-auth` as `yard-lane`; do not set `XAI_API_KEY`, which may bill at API prices |
   | codex, where a harness runs it | Its auth file, `~/.codex/auth.json` under `yard-lane`'s home, with `cli_auth_credentials_store = "file"` in `~/.codex/config.toml` there: `sudo -u yard-lane -H codex login --device-auth` |
   | `fiber` | Supported as `yard-lane`: `sudo -u yard-lane -H /var/lib/yard-lane/.local/bin/fiber login codex --device` stores its credential under `~/.fiber/credentials/codex/`, not in the Keychain. Its hub runs as a LaunchDaemon (step 9) |

   List the unsupported ones in `refuse_harness` (step 7), so `yardd` offers the Mac no job on them. Write the lane user's harness settings now too, with tool paths under `/var/lib/yard-lane/jobs/*/tools/bin/` where a harness allows tools by path (section 9).

6. Git identity for both users, and the token. The worker refuses to start without a global `user.name` and `user.email` of its own:

   ```sh
   for user in yard-worker yard-lane; do
     sudo -u "$user" -H git config --global user.name "yard"
     sudo -u "$user" -H git config --global user.email "<the address commits carry>"
   done
   sudo install -m 400 -o yard-worker -g yard-worker <the carried file> /var/lib/yard-worker/worker.token
   rm <the carried file>
   ```

7. `/etc/yard/worker.toml`, root, group `yard-worker`, mode 0640 (`sudo install -o root -g yard-worker -m 0640 worker.example.toml /etc/yard/worker.toml`). Every path is absolute:

   ```toml
   yardd = "100.64.0.1:7879"
   host = "mac"
   url = "https://box.example.ts.net"
   token_file = "/var/lib/yard-worker/worker.token"
   yard = "/usr/local/bin/yard"
   state = "/var/lib/yard-lane/jobs"
   check_tmp = "/var/lib/yard-lane/tmp"
   clones = "/var/lib/yard-lane/clones"
   worktrees = "/var/lib/yard-lane/worktrees"
   path = "/var/lib/yard-lane/.local/bin:/var/lib/yard-lane/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin"
   runner = "/var/lib/yard-lane/run/runner.sock"
   lease = "/var/lib/yard-worker/lease"
   bare = "/var/lib/yard-worker/bare"
   only_marked = false
   refuse_harness = []
   ```

   `yardd` is yardd's host's `worker_listen`, and `url` its network API (`[client] url`). `path` is the `PATH` of every job and check on the Mac: name the directories of `cargo`, `git` and each harness's program. Set no `socket`.

8. The lane clone, one per repo, as section 9 step 8 makes it, with the Mac's paths: the worker's user mints a one-hour read token, and the lane user uses it once.

   ```sh
   sudo install -d -o yard-lane -g yard-lane -m 0700 /var/lib/yard-lane/clones/owner
   sudo -u yard-worker sh -c 'YARD_URL=<url> YARD_TOKEN="$(cat /var/lib/yard-worker/worker.token)" \
       /usr/local/bin/yard gh-token --read-only --repo owner/name' |
     sudo -u yard-lane -H sh -c 'read -r YARD_GIT_TOKEN && export YARD_GIT_TOKEN &&
       git -c credential.helper= -c "credential.helper=!/usr/local/bin/yard credential" \
         -c credential.useHttpPath=true \
         clone https://github.com/owner/name.git /var/lib/yard-lane/clones/owner/name'
   ```

9. The daemons. The plists are the launchd form of the systemd units: `UserName` and `GroupName` in place of `User=` and `Group=`, `AbandonProcessGroup` in place of `KillMode=process` (a job outlives a runner restart), and the same open-file limits. The runner's reads `harness.env`, so no secret is in a plist, which every user can read. Each daemon logs to `log` in its own home.

   Yard's Fiber driver starts no hub: it connects to `/var/lib/yard-lane/.fiber/run/hub`. Install `dev.yard.fiber-hub.plist` to keep that hub running as `yard-lane`, with `FIBER_HOME=/var/lib/yard-lane/.fiber`. It runs `fiber hub serve --installed`: `serve` is named in Fiber 1.0.0's [invocation reference, “The hub”](https://github.com/aakshintala/fiber/blob/v1.0.0/docs/invocation.md#the-hub), linked from its `docs/user/hub-clients.md`. Fiber's [service template](https://github.com/aakshintala/fiber/blob/v1.0.0/crates/cli/src/hub_unit.rs) adds `--installed` to disable idle exit and wait for an existing hub's run lock. Do not use `fiber hub install` here: its macOS service targets `gui/<uid>`, not the hidden account's `user/<uid>` domain. No login or auto-login is needed for this system daemon. `fiber ask` alone does not test this socket.

   ```sh
   sudo install -o root -g wheel -m 644 deploy/launchd/dev.yard.runner.plist \
     deploy/launchd/dev.yard.worker.plist deploy/launchd/dev.yard.fiber-hub.plist /Library/LaunchDaemons/
   sudo launchctl bootstrap system /Library/LaunchDaemons/dev.yard.fiber-hub.plist
   sudo launchctl bootstrap system /Library/LaunchDaemons/dev.yard.runner.plist
   sudo launchctl bootstrap system /Library/LaunchDaemons/dev.yard.worker.plist
   ```

   All three start at boot with nobody logged in. To restart one after a change, `sudo launchctl kickstart -k system/dev.yard.worker` (or `dev.yard.runner` or `dev.yard.fiber-hub`); jobs keep running through a worker or runner restart. After an edit to a plist, `bootout` and `bootstrap` it again. The runner's and the worker's ask the update helper's gate first, when it is installed ("The update helper", above). The hub logs to `/var/lib/yard-lane/log/fiber-hub.log`. After a Fiber update, restart this hub through launchd: Fiber's updater manages its own login service, not this daemon. The runner refuses to start while it can read the token or write the lease (`yard runner --confined`); `/var/lib/yard-lane/log/runner.log` names what it found.

10. Check. Start a job on the Mac first: the script fails while none runs. It checks that both daemons run, as their own users, that every running job runs as `yard-lane`, and that `yard-lane`, with a job's groups (primary group `yard-worker`), cannot list the owner's home, read the owner's login Keychain file, read the worker's token or write the lease. Before any refusal probes, the lane must be able to list its tmp folder and clones; a failed identity switch cannot count as confinement. The clones and worktrees paths come from the selected worker config (the default is `/etc/yard/worker.toml`), defaulting to `/var/lib/yard-lane/clones` and `/var/lib/yard-lane/worktrees`. A protected path that does not exist is a `FAIL`, not a refusal, and so is a home `dscl` does not name. With `--store <dir>`, name yardd's config folder: the lane must not be able to list it or read its `yard.db` (a private parent directory is sufficient). A missing store or database fails; without `--store`, that check is skipped. With `--app`, it also runs `cargo test --locked --lib` in `app/` as `yard-lane`:

    ```sh
    sudo sh deploy/macos/check-lane.sh --app /var/lib/yard-lane/clones/owner/name
    ```

    When `fiber` is not in `/etc/yard/worker.toml`'s `refuse_harness`, the script also asks its hub for status as `yard-lane`, with the same primary group as a job. A missing, stale or unresponsive socket fails, as does a stopped hub reported by a successful status command. `--worker-config <file>` selects another worker config for both the clones/worktrees paths and Fiber refusal check. The script reads the top-level string array, including multiline arrays and comments; the worker validates the full TOML. A refused Fiber prints `skip` instead. This probe starts no session and calls no model.

    The script does not file tickets. To see the Mac claim, on yardd's host `yard status` lists `mac` connected with `only_marked false`; then file one unmarked ticket and one marked with `yard ticket mark <id> host:mac`, and read each ticket's host once its job starts: the marked one runs on the Mac first, the unmarked one runs on whichever host is free.

Moving a Mac installed as the owner's account: stop the hand-started worker and runner (Ctrl-C), let each job in flight end or relaunch elsewhere, then follow the steps above. The new runner starts from fresh clones; the old `~/yard` is the owner's to remove once nothing runs in it (`docs/design/worker.md`, section 7, Moving an existing host to `yard-lane`). Issue a new token: the old one sat where every job could read it.

The lease binds on the Mac as on a box: it is in `/var/lib/yard-worker`, which `yard-lane` cannot write, so a job outlives a lost worker by no more than the lease (`docs/design/worker.md`, section 5). The worker says so in its `capacity` (`split`), so `yard job stop` on a down Mac ends a job past its lease, as on a box.

## 12. The review worker and its runner

`yard-setup base` does all of this section but the login: it makes the users, turns review trust on, issues the token (to `/var/lib/yard-review/review.token`, which the worker can rotate itself), writes `/etc/yard/review-worker.toml` and starts both units. `sudo sh deploy/setup/yard-setup login yard-review-run claude` is the login. The steps below are for an install made by hand.

Reviews run out of lanes' reach (`docs/design/identities.md`, section 3, ticket 6): a review worker holds `worker:review`'s token, and its runner fetches the pushed head into a checkout of its own. Until `yard review trust-on`, nothing here is needed: reviews run and post as before. After it, `yardd` posts `yard/review` only from `worker:review`'s records, so start the review worker before a ticket reaches review, or the conductor waits on it as on a down host.

Users. Neither is in `yard-worker` or `yard-lane`, and `yard-lane` is in neither of theirs. Only `yard-review` joins `yard-clients`; the runner and its jobs hold no yard token and do not reach the socket:

```sh
sudo useradd --system --create-home --home-dir /var/lib/yard-review --shell /usr/sbin/nologin yard-review
sudo useradd --system --create-home --home-dir /var/lib/yard-review-run --shell /usr/sbin/nologin -g yard-review yard-review-run
sudo chmod 700 /var/lib/yard-review-run
sudo chmod 750 /var/lib/yard-review
sudo usermod -aG yard-clients yard-review
sudo install -d -o yard-review-run -g yard-review -m 0700 \
  /var/lib/yard-review-run/clones /var/lib/yard-review-run/worktrees /var/lib/yard-review-run/jobs \
  /var/lib/yard-review-run/tmp
```

Then, as `yard-review-run`, set up the toolchain and harness logins (section 4), as for `yard-lane`. It needs no clone and no push credential: each job's checkout is fetched with a 1-hour `contents` read token the worker gets from `yardd` and passes in git's environment only.

Trust-on first, then the token. `yard review trust-on` is refused while `[identity] enforce` is not `"on"`, while any host runs its jobs in `yardd` (no `worker_token`), and while the store holds any `worker:review` token or record. After it, `yardd` refuses to start with either of the first two. As admin:

```sh
sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard review trust-on
sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard token issue --identity worker:review
```

Put the printed token in `/etc/yard/review.token`, owner `yard-review`, mode 0600:

```sh
sudo install -m 600 -o yard-review -g yard-review <token-file> /etc/yard/review.token
```

Config. Copy `worker.example.toml` to `/etc/yard/review-worker.toml` (owner root, group `yard-review`, mode 0640) and set:

| Key | Value |
| --- | --- |
| `yardd` | yardd's `worker_listen` address |
| `host` | `worker:review` |
| `token_file` | `/etc/yard/review.token` |
| `socket` | yardd's socket (`[service] socket`), which the worker asks for each fetch token; `yard-review` reaches it through `yard-clients`. Leave `url` unset, because yardd refuses this token over the network |
| `state` | `/var/lib/yard-review-run/jobs` |
| `check_tmp` | `/var/lib/yard-review-run/tmp` |
| `clones` | `/var/lib/yard-review-run/clones`, left empty |
| `worktrees` | `/var/lib/yard-review-run/worktrees` |
| `path` | The directories of `git` and each harness's program, such as `/usr/local/bin:/usr/sbin:/usr/bin:/bin`: every review job runs with it as its `PATH` |

and add:

```toml
review = true
runner = "/run/yard-review-runner/runner.sock"
lease = "/var/lib/yard-review/lease"
```

Start both units:

```sh
sudo install -m 644 deploy/systemd/yard-review-runner.service \
  deploy/systemd/yard-review-worker.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now yard-review-runner yard-review-worker
sudo -u yard-review-run cat /etc/yard/review.token    # Permission denied
sudo -u yard-lane ls /var/lib/yard-review-run/worktrees  # Permission denied
```

Where this host has the update helper ("The update helper", below), run its installer again after adding the review services, from the `yard/` directory of a checkout, with the kind of this host:

```sh
sudo sh deploy/install-update-helper.sh yardd owner/name   # yardd's host
sudo sh deploy/install-update-helper.sh lane owner/name    # a lane host
```

It adds both services to the helper's `services` and puts the gate on them, so a deploy moves the review worker to the new build. Until then no deploy restarts them, so one that waits for `worker:review` is undone on every host.

## A new target machine's role account

This sets up a second machine for one role ([role-machines.md section 4](../docs/design/role-machines.md#4-accounts-and-access)).
`yardd` accepts that machine for the role only when all of these hold, and otherwise refuses it with the reason and never picks another machine:

- the role has an account mapping for the host, `[roles.<name>.machines.<host>]`, which the command below writes;
- `[identity] enforce = "on"`;
- the role's model runs on a tool that passes its job's environment to its commands.
  Claude does; Fiber does not.

Before you start:

- Enforcement needs more on `yardd`'s host: every role with activations on has its own `account` and runner there ("A role's own runner", below), and `yardd`'s host has a worker.
  So the role you place away also keeps an account on `yardd`'s host, where a move brings it back.
- The second machine needs a worker and runner for that host ("A lane host with `yardd` elsewhere", section 9).
  Its `[hosts.<host>]` table may set `lanes = 0` and `builds = 0` if it runs no tickets.
  `yardd` needs `[service] worker_listen` for that worker to connect to.
- The second machine needs `/usr/local/bin/yardd` beside `/usr/local/bin/yard`, from the same build, root's and writable by nobody else.
  No service runs it there: the check of the role's tool starts one of its own for a moment.
  A lane host set up by hand has none, so copy it there; `yard-update.py` keeps it up to date from then on.
- No home, login or token on the second machine may be readable by every account there; the command names each one that is.
- You need SSH to the second machine as a user with sudo there, and sudo on `yardd`'s machine.
  Yard gets neither: the command runs as you, and leaves no key or sudo rule behind.
- Put the role's approved policy on `yardd`'s machine, in `/etc/yard/role-policy/<name>/`: `settings.json`, the tool settings its sessions run with, and `system.md`, its fixed brief.
  Both are root's and writable by nobody else, and so is every folder above them.
  Yard writes both for each session of the role, in `.activations/<name>/policy/<job key>/` beside its charter, and removes them when the session ends.
  Copy them from a running session, read them, and install what you approve:

  ```sh
  sudo install -d -m 0755 /etc/yard/role-policy /etc/yard/role-policy/<name>
  sudo install -m 0644 settings.json system.md /etc/yard/role-policy/<name>/
  ```
- `yardd` needs a `.activations` folder beside the role's charter file that its user can write.
  `roles.d` is already `yard`'s; for a charter in a folder `yard` cannot write, such as `/etc/yard`, make it: `sudo install -d -o yard -g yard-clients -m 2750 <charter folder>/.activations`.
  The group is `yard-clients`, which every role account with a runner is in: the account searches the folder and reads the activation files below it, and the set-group bit gives what yard makes inside it that group too.
  Nothing outside `yard` and `yard-clients` needs to reach it, so no other account gets any access.
  The role's account must be in `yard-clients` (`sudo usermod -aG yard-clients yard-role-<name>`), and its runner must be restarted after that: `sudo systemctl restart yard-role-runner@<name>`.
  `install -d` does not change what is already inside an existing folder: if the role has sessions there, stop them first, then `sudo chgrp -R yard-clients <charter folder>/.activations`.

Existing local roles and the shared account keep their setup.
Do not copy conversations, homes or logins to the new machine.
Every provisioning step requires administrator/owner approval.

### Adding the role

From `yard/` on `yardd`'s machine, as its administrator and not with `sudo`:

```sh
python3 deploy/role-machine.py add <host> --role <name>
python3 deploy/role-machine.py add <host> --role <name> --confirm
```

The first makes every check, prints what it would do and changes nothing.
The second does it.
Give `--role` more than once to add several roles with one restart of the worker.
`--ssh <destination>` says how your SSH reaches the machine when that is not the host's name in `yard.toml`.
The command asks for your sudo password on each machine when sudo wants one, and does not keep it.

With `--confirm` it does these in order, on Linux or macOS:

1. On the second machine, as root, it makes the account `yard-role-<name>`, its private home, its policy and its runner's configuration, through `deploy/provision-role.py`.
2. It starts the role's runner, now and at every boot, and waits until it listens.
3. It restarts that machine's worker once, if the worker has to pick up a new group; its jobs go on.
4. It asks each tool the role's models reach whether it is signed in there.
5. It adds `[roles.<name>.machines.<host>]` to the role's file on `yardd`'s machine, runs `yard config check`, then `yard config reload`.
   If either fails, it puts the old file back, and has `yardd` read it again if the reload was what failed.

If the machine's roles share a Claude sign-in (the next section), the role gets it before its runner starts.
It signs in to nothing else and does not place the role: it names each missing sign-in, and its threads stay where they are.

If it stops part way, set right what it names and run the same command again.
It keeps what is finished and does the rest.
It notes what it made in `role-machine/<name>.json` under `/etc/yard`, or under `/Library/Yard/config` on a Mac.
An account of that name without this note is never adopted, and neither is one made by hand with `provision-role.py`.
An unfinished attempt is cleared and made afresh only while its home is empty.

It refuses, before it changes anything, and names the section of this guide that helps:

- a host that has no worker, is rented, or is `yardd`'s own;
- a role with no `account` of its own on `yardd`'s machine;
- `[identity] enforce` that is not `"on"`;
- a role whose models run on a tool that is not supported away from `yardd`'s machine;
- a missing or unprotected policy, a configuration that already fails `yard config check`, or a `yardd` that does not run;
- a second machine that does not meet "Before you start".

### A tool check with no result

Until the role's tool check passes, `yard activation list` shows its activations as held, with the check's reason: `held: claude <version> is not checked for account yard-role-<name> on <host>: ...`.
The reason is the check's result for its first required step that did not pass, so `not_run` means that step never ran, and the reason then names the step and its detail.
A check that ends without a result is not a failure of the role: yard holds it and runs the check again by itself 30 minutes after that attempt, with no command from the administrator.
The check's report is `jobs/tool-check/claude.json` in the role's home on the second machine, where `jobs` is the runner's state folder; read it when the hold stays, since it says which step did not run.

### Signing the roles in to Claude

One Claude sign-in serves every role on the machine, those added later included.
Make it as the owner, on any machine where you are signed in to Claude, then give it to `<host>` the same day, from `yard/` on `yardd`'s machine:

```sh
claude setup-token
python3 deploy/role-machine.py sign-in <host>
```

The first prints a token that works for a year.
The second asks for it without showing it, and writes it to `~/.config/yard/harness.env` in each role account there.
Keep no other copy, and make a separate token for each machine.
`--ssh`, `--policy` and `--config` are as for `add`.

- Sessions use it from their next start; nothing is restarted, and a running session keeps the token it has.
- An account that had its own Claude sign-in uses this one from then on.
- To replace the token, run both commands again.
  `check` and `yard doctor` show its age, counted from the day you ran `sign-in`, and the chief is told once when 30 days are left.
- If it names a role that did not get it, set that right and run the second command again with the same token, or a new one if you no longer have it.
- Other tools renew their own sign-in file, so each of those is signed in once in each role's account, as `add` and `check` say.

To cut a lost or retired machine off, its token must stop working at Claude; a new token for the other machines is not needed, since each has its own.
Claude Code's own documentation (code.claude.com/docs/en/authentication, read 2027-01-01) gives no way to revoke one token made with `claude setup-token`, and the command has none.
Others report a list of authorization tokens in the settings on claude.ai where one can be deleted, and disagree on whether a deleted token stops working: UNVERIFIED.
So do not count on it: ask Anthropic's support to revoke the token, and treat it as working until its year is over.
On a machine you still have, remove its roles (below), then delete the copy kept for later roles: `sudo rm /etc/yard/role-machine/claude-sign-in`, or on a Mac `sudo rm /Library/Yard/config/role-machine/claude-sign-in`.

### Checking the role

When a role will not start there, or after you change anything by hand, run this from `yard/` on `yardd`'s machine:

```sh
python3 deploy/role-machine.py check <host> --role <name>
```

It changes nothing on either machine.
Without `--role` it checks every role that has a mapping for the host, and the age of the Claude sign-in they share.
`--ssh`, `--policy` and `--config` are as for `add`.
It prints one line for each thing the role needs: `ok`, or `FAIL` with what is wrong and the command or edit that fixes it.
It exits 1 when any line is `FAIL`.
A fix marked `on <host>` is for you to run there; a `deploy/` path in it is that of a copy of this folder you put there.

It covers:

- the mapping in `yard.toml` or `roles.d`, the one on the second machine, and the account itself;
- the policy digest: that the mapping names the policy you approved, and that the second machine has it whole;
- the runner: that it runs, listens and starts at boot, on a Mac also that `launchctl` has not disabled it;
- the settings file, below, and the activation check it sets: that the role can run its program and read its files;
- the worker there, its membership of the role's group, and its link to `yardd`;
- the role's `.activations` folder on `yardd`'s machine;
- each tool yard runs the role's models on, and its sign-in; a tool that cannot be asked is `ok`, and the line says so.

It prints the one settings file the runner reads, as the running process has it.
When the service was edited and the runner not restarted, a `service change` line names what waits for the next start; settle that before you remove a copy.
Edit that file and no other.
It fails for each other copy of the role's settings in a place this guide names, which are `target-role-<name>.toml` and `role-<name>.toml` in `/etc/yard` and in `/Library/Yard/config`.
Move any change you meant to make into the file in use, remove the copy, and restart the runner.

It does not repeat the reads of protected places; `provision-role.py --check`, below, does.

### What the account may reach

`deploy/provision-role.py` runs as root there.
It creates a dedicated account, private home and jobs/tmp/session/clones/worktrees (0700), a runner socket accessible only to that account and the worker's user, and protected root-owned configuration and policy.
It installs no tool or login and grants no sudo, admin, worker token, store or signing access.
Explicit repo credentials and tool logins require a separate owner grant.
A harness that requires the person's unlocked Keychain or desktop remains unavailable, not a fallback to that person's login.

It tries to read each protected place as the role, and fails if one can be read.
`role-machine.py` names them: root's home and each person's, the lane's and worker's homes, the worker's token, other roles' homes, and `/etc/yard/credentials` where there is one.
A worker machine has no store or signing key, so private files of root's in `role-canaries` beside the configuration stand in for them; the real ones are never copied there.
A sensitive place elsewhere on that machine is yours to protect.

The configuration is `/etc/yard/target-role-<name>.toml`, with the mapping in the `.json` beside it; on a Mac both are under `/Library/Yard/config`.
The role's runner reads that `.toml` and no other copy; `role-machine.py check` names the file in use and any other copy.
The mapping binds the role to the machine's uid/gid, private home, runner socket and worker uid.
Uids need not agree across machines.

On Linux the runner is `yard-target-role-runner@<name>`.
On a Mac it is the **system-domain LaunchDaemon** `com.yard.target-role.<name>`, not the person's LaunchAgent.
Both start with an empty login environment and the role's own HOME/PATH.
The runner also discards inherited environment at startup and verifies its actual account, private directories, protected configuration and policy.
No staff/admin group, Keychain, browser session, connector or SSH agent is inherited.

`activation_check` under `[role.target]` in the `.toml` is the command that checks a tool in the role's account before the role starts on a new version of it (`docs/design/harness.md`, "When a tool updates").
`role-machine.py` installs the check with all it reads in `role-check/<digest>` beside the configuration and sets the command.
Each version of it has its own folder, which is never changed: a role added later may bring another, and the earlier roles keep theirs.
It needs the role's own sign-in to the tool.
For an older account provisioned without it, the administrator adds that line and restarts the runner.
Until then a role placed there is held, and the reason says so, unless `[jobs] activation_check = []` disables the version and pass requirement.

On yardd's machine, for an activated role with a target machine mapping, yardd's startup and config-reload checks create `.activations/<role>` beside its charter and verify it is writable.
`yard doctor` checks whether the directory can be made or written without creating it, even when run as root.
A failure names the path; repair its permissions for yardd before starting or reloading.

After account, group or file changes on the second machine, check the account there again:

```sh
sudo python3 deploy/provision-role.py --check <protected-mapping.json>
```

It refuses changed uid/gid/home, group sharing, login shell/password, sudo, nonprivate directories, missing protected evidence, or any protected read that succeeds.
The tests use fake machines, so the first run on each kind of machine is also its real check.

Install a new approved policy there without editing an existing bundle:

```sh
sudo python3 deploy/provision-role.py --install-policy <protected-mapping.json> \
  --settings <approved-settings.json> --system <approved-fixed-brief.md>
```

Then set the digest it prints as the mapping's `policy_digest` on `yardd`'s machine and run `yard config reload`; `add` does not change the policy of a role already added.
The printed lowercase SHA-256 identifies settings then fixed brief, each prefixed by its u64 big-endian byte length.
Files live in the root-owned policy directory under `<digest>/settings.json` and `<digest>/system.md`, mode 0444.
Neither files nor parents may be role-writable or symlinks.
A `role_launch` order must name the mapped role and that digest; wrong peer uid, role, digest or ordinary lane/git calls are refused.

### Placing the role there

1. Sign each tool the command named in as the role's account on the second machine, with a login the owner approved for it.
   The program must be on the runner's `PATH`, `/usr/local/bin:/usr/bin:/bin`.

   ```sh
   (cd / && sudo -u yard-role-<name> -H <harness> login)
   ```

2. Place the role, as an admin or the owner.
   `role host` sets where its new threads start, and `role move` moves one existing thread.

   ```sh
   yard role host <name> <host>
   yard role move <name> --subject topic:<n> --host <host> --confirm
   ```

A moved thread starts a new conversation on the other machine from the board's memory; its old files stay where they were.
While the machine is unreachable its threads wait for it.

### Removing the role

Run this from `yard/` on yardd's machine, as an administrator whose SSH and `sudo` reach `<host>`.
The first command checks everything, prints what it would do and changes nothing; the second does it.

```sh
python3 deploy/role-machine.py remove <host> --role <name>
python3 deploy/role-machine.py remove <host> --role <name> --confirm
```

It is refused, and changes nothing, while yard still has any of these on `<host>`; it names each one:

- a queued or running session of the role, or a helper of one: wait for it or stop it;
- a thread placed there, idle ones included: move each with `yard role move <name> --subject topic:<n> --host <other> --confirm`;
- a move not finished, or a job lost there and not accounted for;
- the role's default: choose another machine with `yard role host <name> <other>`;
- a place in the role's `hosts` list: take `<host>` out of the list in the role's config, then run `yard config reload`.

`yard role show <name> --host <host>` prints how many of each there are, and its `--json` form names them.
It also refuses an account `role-machine.py add` did not make: take that one away by hand.

With `--confirm` it works in this order:

1. It takes the role's table for `<host>` out of yard's configuration, then runs `yard config check` and `yard config reload`.
   If either fails, or work came in meanwhile, it puts the file back and stops, with nothing on `<host>` changed.
2. It stops the role's runner for good, and stops there if the account still runs anything.
3. It removes the tools' sign-ins from the account's home, `~/.config/yard/harness.env` included, and asks each tool that can say whether it is still signed in.
   This does not revoke a login or key at its provider; do that there if it must stop working everywhere.
4. It removes the role's settings, policy, mapping and socket folder, and takes the worker out of the role's group.
   It then restarts the worker, whose jobs go on, because a running worker keeps the group until it restarts; a stopped worker is not started.

It keeps the account and every other file in its home, and says so.
Add `--delete-files` to delete the account and its whole home too; this cannot be undone.
You can also do that later, with the same command and `--delete-files`.
While the kept account is there, `add` refuses the role on that machine: delete it first.

After a failure, run the same command again: it goes on from what is left.

## A role's own runner

**Before upgrading a host already using `enforce = "on"`:** every role with activations on must have its own distinct `account`, different from yardd's user and every other activated role's account. Set up each account and runner below and check its home is 0700 and its groups are its own and `yard-clients`, never `yard` or `yard-worker`. Run `sudo yard check-perms` with the new build before switching; if the accounts are not ready, turn enforcement down before upgrading (the new build cannot load the old config with enforcement on). To remove an account later, turn enforcement down first. The chief's own session is not counted.

**Every step here needs the owner's yes:** it makes an account and a group, adds `yard` to the group and installs a unit that keeps running. No session uses the runner until the role's `account` is set, the last step below (`docs/design/identities.md`, section 3, A Unix user per role).

Once per role, on yardd's host, with `<name>` the role's name. The account and its group:

```sh
sudo useradd --system --user-group --create-home --home-dir /var/lib/yard-role-<name> \
  --shell /usr/sbin/nologin yard-role-<name>
sudo chmod 700 /var/lib/yard-role-<name>
sudo usermod -aG yard-clients yard-role-<name>
sudo usermod -aG yard-role-<name> yard    # yardd's user, the group's only other member
```

The account never joins `yard` or `yard-worker` and has no sudo. `yardd` picks the new group up at its next restart.

Config. `/etc/yard/role-<name>.toml`, owner root, group `yard-role-<name>`, mode 0640. No worker reads it, so `yardd` and `host` are required and unused. `token_file` names the lane worker's token file, which the runner must not be able to read:

```toml
yardd = "127.0.0.1:1"
host = "role:<name>"
token_file = "/var/lib/yard-worker/worker.token"
yard = "/usr/local/bin/yard"
state = "/var/lib/yard-role-<name>/jobs"
check_tmp = "/var/lib/yard-role-<name>/tmp"
clones = "/var/lib/yard-role-<name>/clones"
worktrees = "/var/lib/yard-role-<name>/worktrees"
path = "/usr/local/bin:/usr/sbin:/usr/bin:/bin"
runner = "/run/yard-role-<name>/runner.sock"

[role]
user = "yard"    # yardd's user: the only one it takes a connection or a send from
store = "/var/lib/yard/yard.db"
app_keys = ["/etc/yard/credentials/agents.pem", "/etc/yard/credentials/reviewer.pem"]
worker_tokens = ["/var/lib/yard-worker/worker.token", "/etc/yard/yardd-worker.token", "/etc/yard/review.token"]
```

The unit, from the `yard/` directory of a checkout:

```sh
sudo install -m 644 'deploy/systemd/yard-role-runner@.service' /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now yard-role-runner@<name>
sudo -u yard ls -l /run/yard-role-<name>/runner.sock    # srw-rw---- yard-role-<name> yard-role-<name>
```

It refuses to start, naming what it found, while it can read the store, a key or a token file. Where the host has the update helper ("The update helper", below), run its installer again after enabling the runner. It adds the enabled instance to `services` and installs its gate. Deploy and rollback restart the runner without ending its running role sessions; an unfinished install keeps it down at the gate. `yard doctor` fails, naming the runner, if it is missing, down, on another build from `yardd`, or absent from the helper's `services`. It says when it cannot check; in particular the root-only helper config needs read access for the services check. Before returning to a build that does not know the role `account` setting, remove that setting first.

### Copying a role's conversations

A role's saved Claude Code conversations and memory move with it. Copy them once its account exists, before the role is switched to it. The copy changes nothing for the role until then: `yardd` goes on using the originals, which stay where they are.

**None of the role's sessions may run while you copy, its helper jobs included.** A conversation copied while it is being written is cut short, and a later run does not replace it. `yard activation list --role <name>` shows the activations; let a running or queued one end, or stop it with `yard activation stop <id>`.

A kept helper (`yard job run --keep`) goes on after its activation ends: that list does not show it, and stopping the ended activation does not stop it. `yard commitment list --role <name> --state open` shows one still running as a commitment on `job:<id>:ended`. Let it end, or stop it with `yard job kill <id>`, until no such line is left.

From the `yard/` directory of a checkout, as root:

```sh
sudo python3 deploy/copy-role-conversations.py <name> <old folder> <new folder>
```

- `<old folder>` is where `yardd` runs the role's sessions now: `.activations/<name>` beside the role's charter file, so `/etc/yard/roles.d/.activations/<name>` for a role in `roles.d`.
- `<new folder>` is where they will run in the role's account: `session` beside the runner's `state` folder, so `/var/lib/yard-role-<name>/session`. Claude Code finds a conversation by that path, so a wrong one leaves the copy unused.
- `--yard-user <user>` names `yardd`'s user when it is not `yard`.
- `--claude-config <dir>` names `yardd`'s `CLAUDE_CONFIG_DIR`, when it runs with one: without it the originals are read from `.claude` in its home. This shows whether it does: `sudo cat /proc/$(systemctl show -p MainPID --value yardd)/environ | tr '\0' '\n' | grep CLAUDE_CONFIG_DIR`.

It copies that role's project folder only, from `~/.claude/projects` of `yardd`'s user (or `projects` under `--claude-config`) to `~/.claude/projects` of `yard-role-<name>`, owned by that account, directories 0700 and files 0600. It refuses a project folder that is a link, and copies no link inside one. It prints both folders, each file it copied and the totals.

It can be run again: it adds what is missing and never replaces a file already there. If the role has run since the last copy, it prints `kept, differs from the original:` for each conversation or memory file that has changed. To take the newer one, delete that copy from the role's account, with the role's sessions still stopped, and run it again. Conversations held on another tool than Claude Code are not copied: the first session on such a subject after the switch starts fresh with a full brief.

### Switching the role to its account

Log the account in to the role's harness, and copy its conversations (above), first. Then add to the role's file in `roles.d`:

```toml
account = "yard-role-<name>"
# runner = "/run/yard-role-<name>/runner.sock"    # the default
```

`yardd` takes it at the next reload. It refuses the change while a session or a plain helper job of the role runs, a kept one included, and names each; a `--slot` helper does not count. From then on a start that cannot reach the runner fails and names it: `yardd` never runs the session itself. To undo it, take the line out, under the same rule.

### A role's Fiber

**Every step here needs the owner's yes, the sign-in above all, and no role has been moved to Fiber.** A real run of the activation check in the account comes before the owner is asked to move a role (`docs/design/eval.md`, "The activation check").

For one role on Linux whose account and runner exist (above), with `[identity] enforce = "on"`. Its Fiber has its own home, login and hub and never uses the lanes'. The home may hold only what `docs/design/harness/tools.md`, "A role on Fiber", lists; a start refuses anything else and names it. `codex` below is the provider of the role's Fiber models: one per role.

1. A shell as the account, for steps 2 to 4. Linger keeps its hub running with nobody logged in:

   ```sh
   sudo loginctl enable-linger yard-role-<name>
   sudo -u yard-role-<name> -H env -u FIBER_HOME XDG_RUNTIME_DIR=/run/user/$(id -u yard-role-<name>) bash
   cd && export USER=yard-role-<name> PATH="$HOME/.local/bin:$PATH"
   ```

2. Install Fiber without its setup questions, whose answers and imports would put refused items in the home. Then remove what the installer adds that a role may not have, every extension but the provider's and the `docs` folder:

   ```sh
   curl -fsSL https://github.com/aakshintala/fiber/releases/latest/download/install.sh | sh -s -- --no-path --no-setup
   for dir in ~/.fiber/extensions/*/; do
     name="$(basename "$dir")"
     [ "$name" = codex ] || fiber extension remove --yes "$name"
   done
   rm -rf ~/.fiber/docs
   ```

   `fiber update` puts `docs` back, and running the installer again puts back the extensions too: repeat the removal after either.

3. Sign in. It prints a code to enter in a browser, and may ask which model reviews calls. Then set the reviewer to `codex/gpt-6.1-terra`, set its notes to the text below with the role's own repository for `<owner/repo>`, and read both back:

   ```sh
   fiber login codex --device
   fiber config set reviewer.model codex/gpt-6.1-terra
   fiber config get reviewer.model
   fiber config set reviewer.context "This account belongs to Yard's role for <owner/repo>. That GitHub repository is the role's own. Comments there on its pull requests and issues are routine, and may describe that repository's own code, diffs and CI results. Secrets, credentials, personal data and anything from another repository must never be posted."
   fiber config get reviewer.context
   ```

   The text is the owner's approval of 12-31 (P-24210), for every role on Fiber, word for word, with `<owner/repo>` replaced by the one repository the role owns.
   It covers one repository, the role's own: a role with several, or other wording, needs the owner's yes first.
   The trial of this text is in `docs/design/eval.md`, "Fiber 1.2.0 third trial"; `docs/design/harness/tools.md`, "A role on Fiber", says why the role's notes hold it.

4. The hub, as a service of that account:

   ```sh
   fiber hub install    # no --port: that setting is refused
   fiber hub status
   ```

5. Leave that shell. Put `/var/lib/yard-role-<name>/.local/bin` first in `path` in `/etc/yard/role-<name>.toml`, and restart the runner: `sudo systemctl restart yard-role-runner@<name>`.

Once the role's `account` is set and its model is a Fiber one, `yard doctor` checks the home, the login and the hub through the runner. Its line `[roles.<name>] fiber tool` passes, or names what is in the way.

To undo it, first give the role a model on another tool and let its Fiber sessions end. Then, in a shell as in step 1:

```sh
fiber hub uninstall
fiber logout codex --all
```

A hub still running after that holds no login. Look through `~/.fiber` for anything to keep, since it holds the role's Fiber conversations, then remove it and the two programs, `rm -r ~/.fiber ~/.local/bin/fiber ~/.local/bin/fiber-keeper`. Leave the shell, take the `path` entry out again, restart the runner, and run `sudo loginctl disable-linger yard-role-<name>` unless something else of the account needs it.

## 13. Moving a repo's tickets onto yard

A repo whose tickets live as GitHub issues run by older tools moves onto yard in one evening of ordered steps (`docs/design/move.md`, section 7). The import runs once, with yard paused, and the roles correct its tickets before yard resumes. A repo whose import tables have never been read against real issues may be rehearsed first against a copy: its real issues read into a scratch store with `--dry-run`. Fiber's switch skips that (`move.md` section 7). `<owner>/<name>` is the repo, `<role>` the name of the role running a command, and `<ticket>` the ticket the move is worked under.

### Rehearsing the switch (optional)

The rehearsal reads the real repo and writes nothing to it. It makes no other call against the repo, and it uses a scratch store and a scratch config, `deploy/rehearsal.toml`, never the running store or its config. A lane's token reads only its own ticket's repo, so a role runs it, not a lane. The role reads the repo with a read-only rehearsal App, not the agents App: the agents App's key is readable by `yardd` alone (section 5), and a role is never given it.

1. Check that a dry run makes no write to GitHub, from the `yard/` directory of a checkout at the release yardd's host runs:

   ```sh
   cargo test --lib a_dry_run_makes_no_write_to_github
   ```

   It runs a dry run against the fake `GitHub` and fails on any write call: a label, an issue, a comment or a publish.

2. Make the scratch directory and copy the config into it:

   ```sh
   scratch=$(mktemp -d)
   cp deploy/rehearsal.toml "$scratch/"
   ```

   The owner makes the rehearsal App once, installs it on the repo and gives its key file to the role that runs the rehearsal, mode 0600. It has `Issues: read` and `Metadata: read` and no other permission, so a dry run that wrote to GitHub would be refused by GitHub as well as by the test of step 1. In `$scratch/rehearsal.toml`, replace `<owner>/<name>` with the repo, fill `team_logins`, and set `app_id` and `key_path` to the rehearsal App's id and key file in both `[github.agents]` and `[github.reviewer]`. The key is read at use and never copied. The file has no `only_label`, so the dry run shows every open issue of the repo.

3. Run the dry run. `--direct` opens the scratch database itself, so no `yardd` is asked and no `yardd` runs on the scratch config:

   ```sh
   (cd "$scratch" && yard --direct --config rehearsal.toml import github <owner>/<name> --dry-run > dry-run.txt)
   ```

   The subshell leaves the shell in the checkout, so a second run of steps 2 and 3 finds `deploy/rehearsal.toml` again. The scratch `rehearsal.db` holds only the adapter's call log. A copy has no lanes to drain, so the rehearsal has no park files and no `--parks`.

4. Post the output on the ticket's topic:

   ```sh
   (echo "Dry run of <owner>/<name>: read it, reply with each difference"; echo; cat "$scratch/dry-run.txt") > "$scratch/post.md"
   yard post --from <role> --to all --kind post --ticket <ticket> --text-file "$scratch/post.md"
   ```

   The post opens with what it asks, in a sentence, and the output follows. `yard post` prints the post's line; its first field is the post id the replies name.

5. Each of the three roles reads it and replies on that topic with what it found, naming each difference by issue number, `read.md` starting with a line such as `<role>'s read: <n> differences`:

   ```sh
   yard post --from <role> --kind post --reply-to <post id> --text-file read.md
   ```

6. Fix each difference in the import tables of `deploy/rehearsal.toml`, by a PR, before the move's PR merges, then run steps 2 and 3 again until every role's read finds none. A dry run writes no ticket, so a second one starts from the same empty store.

7. Remove the scratch directory:

   ```sh
   rm -rf "$scratch"
   ```

### The switch

Steps 2, 3 and 8 are the old tools' own, and the rehearsal does not run them: a copy has no lanes to drain. For the first repo the old tools are the `switchyard` repo's, and their documents are:

- Step 2: `bin/lib/yard-off.sh`, which defines the marker (the repo label `yard-off`; the repo is off while it exists), and the `tkt-start`, `tkt-job` and `ship-pr` rows of `skills/implement/SKILL.md`, which show the refusals it causes.
- Step 3: `skills/autonomous-flywheel/SKILL.md` (the frontier, merging within the confirmed terms, the round report) and the park rule of `skills/implement/SKILL.md`.
- Step 8: `docs/agents/triage-labels.md`, the process labels to remove.

Another repo's tools have their own.

| # | Step | Who | Command |
| --- | --- | --- | --- |
| 0 | The go: the preconditions of `move.md` section 7 hold, and the owner chooses the evening | Owner | None |
| 1 | Check the preconditions | Coordinator | `sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor` exits 0, and `yard status` |
| 2 | Turn the old tools off for the repo. For the first repo's tools this is the `yard-off` label | Tooling role | The documents listed above for step 2 |
| 3 | Drain: park every running lane with its reason, pushing its branch, or let it merge | Scheduler role | The documents listed above for step 3 |
| 4 | Write one park file per parked ticket, below | Scheduler role | None |
| 4a | Stop launches and the issue poll, before anything else changes. A paused `yardd` polls no issue, so no ticket is made before the import maps it, and the pause survives the restart of 4b | Coordinator | `yard pause --reason "switch of <owner>/<name>"`, then `yard status` shows launching paused |
| 4b | Take the fence off the repo, as its own step: in `/etc/yard/yard.toml`, remove `only_label` from `[repos."<owner>/<name>"]`, and check that its import and export tables, `labels`, `ci_labels` and `team_logins` are the reviewed ones. After a rehearsal, copy those from it, but keep the running `check`: the rehearsal's `check = "false"` is a scratch value. Then restart. `yard status` must still show launching paused | Coordinator | `sudo systemctl restart yardd`, then `sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor`, then `yard status` |
| 5 | The import, once, while yard is paused. Note the newest hourly backup first: it is the way back if the mapping is wrong for the whole repo | Coordinator | `sudo -u yard ls -t /srv/backup/yard \| head -1`, then `yard import github <owner>/<name> --parks <dir>` |
| 6 | Read the tickets it made and correct the wrong ones in yard. Check the kind, diagnose-first and `outside` first: no command changes them on a ticket, and a second import skips every issue that has one. If they are wrong across the repo, restore the backup of step 5 ("Restore", below), fix the import tables and repeat step 5. If a few are wrong, replace each ticket, copying over its body, blockers and any ruling | Roles | `yard ticket list`, `yard ticket show <ticket>`; to replace one, `yard ticket new --kind <kind> [--diagnose-first] ...`, then `yard ticket close <old> --into <new>` |
| 7 | Start the roles on yard: their activations (`[roles.<name>] activations`, default on) and the dispatcher's launches | Coordinator | `yard resume`, then `yard status` and `yard activation list` |
| 8 | Remove the `yard` trial label and the process labels from every issue | Coordinator | The documents listed above for step 8 |

`<dir>` is the directory of park files, one per parked ticket, named `<issue number>.md`; any other name fails the run, naming it. The lines up to the first blank line are keys, in any order; the rest is what the ticket waits on:

```text
for: owner
round: 2
branch: fix/parser-tabs

Waits on the owner's answer to the question in the last ruling.
```

`for:` is a role's name or `owner` (default the scheduler role), `round:` the fix rounds the ticket used, and `branch:` the branch its work is on. A run with a file for an issue it does not import prints a warning and goes on.

To back out while the old tools are still installed (`move.md` section 8 names when they go), follow `move.md` section 8: `yard pause`, then `yard export github <owner>/<name>`, then remove the old tools' marker.

### The import tables, as rehearsed

The tables of `deploy/rehearsal.toml`, with every difference the three roles' reads found fixed. They are the first repo's, with its logins left as placeholders; another repo's labels differ. A test fails when this block and the file differ.

For a repo whose CI reports sightings through GitHub Actions, set `sighting_logins = ["github-actions[bot]"]` in its repo settings. Without `sighting_logins`, manually setting a sighting hold is refused.

```toml
[repos."<owner>/<name>"]
base_branch = "main"
# The role that owns the repo: its parks and its import triage.
role = "surveyor"
# Nothing runs a check in a rehearsal.
check = "false"
# The labels the import carries onto a ticket and yard keeps on the issue.
labels = ["area:*", "bug", "enhancement", "test-only", "red-main"]
# Labels a workflow of the repo reads; each must be carried.
ci_labels = ["bug"]
# No `only_label`: the dry run shows every open issue of the repo. The real
# switch removes the key from the running config before its import.
# The owner's login, the yard Apps' (`<slug>[bot]`) and the roles'. Any
# other author makes a ticket `outside`.
team_logins = ["<owner login>", "<agents App slug>[bot]", "<reviewer App slug>[bot]"]

[repos."<owner>/<name>".import]
kind = { "bug" = "bug", "enhancement" = "task", "test-only" = "task" }
diagnose_first = [{ title_prefix = "Flaky tests:" }]
skip_labels = ["security"]
low_labels = ["after-0.1.0", "future-candidate"]
fixes_main_labels = ["red-main"]
default_kind = "task"
triage = "surveyor"
scheduler = "flywheel"
# A ruling is `RULING-<issue>-<n>` or a ratified `DECISION-<issue>-<n>` at
# the start of a line, after any markdown emphasis. A line that starts
# `RATIFIED DECISION-...` is a reply, not a ruling. `D-<ticket>-<n>` is
# yard's own id: an export (INSTALL.md, "Backing out") writes it, and is
# refused when this pattern does not match what it writes.
ruling_pattern = '(?m)^[*_>\s]*((?:RULING|DECISION|D)-\d+-\d+)\b'
# The old tools post a plan as comments headed `<!-- post-plan i/n -->`.
plan_pattern = '(?m)^<!-- post-plan '

[repos."<owner>/<name>".import.state]
"ready-for-agent" = "ready"
"needs-plan" = "ready"
"blocked" = "blocked"
"ready-for-human" = { park = "owner" }
"needs-owner" = { park = "owner" }
"needs-triage" = { park = "surveyor" }

# The process label a back-out puts on an issue whose ticket's state has
# changed since the import.
[repos."<owner>/<name>".export.state]
ready = "ready-for-agent"
blocked = "blocked"
parked = "needs-triage"

[[repos."<owner>/<name>".import.blockers]]
pattern = '(?i)next (CI )?sighting'
then = { hold = "sighting" }

[[repos."<owner>/<name>".import.blockers]]
pattern = '(?i)on or after (\d{4}-\d{2}-\d{2})'
then = { hold = "date" }

[[repos."<owner>/<name>".import.blockers]]
pattern = '(?i)v0\.0\.1 cut|after release'
then = { gate = "Release v0.0.1 is cut" }

[[repos."<owner>/<name>".import.blockers]]
pattern = '(?i)owner (decision|answer)'
then = { park = "owner" }
```

## 14. Check machine

A machine that runs Fiber's check needs more than an empty Ubuntu gives it. Two scripts in `yard/deploy/` do that work. Neither holds a secret, and neither rents, sleeps or deletes a machine (`docs/design/machines.md`, section 5a).

### Setting up the machine

Run as root on the machine, from a checkout of the repo (`~/...` is the checkout's place):

```sh
sudo bash ~/yard/yard/deploy/setup-check-machine.sh <repo-url> <fiber-commit-sha>
```

The script runs these steps in order, and prints `<step> exit <code>` for each one (`(already done)` when it skipped it). It stops at the first step that fails, with that step's exit code:

| Step | Does |
|---|---|
| `apt` | Installs the system packages the check needs (build tools, `clang`, `mold`, `git`, `jq`, `zsh`, `fish`, `gdb`, `bubblewrap`, `python3` and others) |
| `shellcheck` | Installs shellcheck 0.11.0 to `/usr/local/bin`, from its GitHub release |
| `lane-user` | Creates the user `lane`, with no admin rights. All of the repo's code runs as `lane` |
| `rustup` | Installs rustup for `lane`, with no default toolchain |
| `nextest` | Installs cargo-nextest 0.9.152 for `lane` |
| `checkout` | Clones the repo for `lane` |
| `toolchain` | Installs the toolchain the repo pins, in that clone |
| `fetch` | Runs `cargo fetch --locked` in that clone, once for each `Cargo.lock` |
| `fiber` | Builds the older Fiber binary at the commit given in a temporary worktree, with its own build directory under `lane`'s home. It copies the binary to `/opt/yard-check/fiber`, owned by root, then removes the worktree and that build directory, and writes the commit beside the binary last. A run that fails in the removal is not "already done" and builds again |

Pins and their sources:

- shellcheck 0.11.0 and cargo-nextest 0.9.152 are pinned by version, and each archive's sha256 is checked before it is unpacked. The hashes come from our own download of each archive on 2026-12-28. Neither publisher provides a checksum file, so these are not checked against a published value.
- rustup's installer is pinned to 1.29.4, and its sha256 is the publisher's own `rustup-init.sha256` for that version, checked before it runs.

Environment variables named `YARD_CHECK_*` change the pins and the root path. They exist for the tests and are not for a real machine.

When every step passes, the last line the script prints is a version marker, `# yard-check-machine 1`, so yard can tell a machine set up by an older script. A run that stops at a failed step prints no marker.

### Preparing one check

Before preparing, as root, copy the script outside lane's home; preparation empties that home and must not delete its own script. From the setup checkout:

```sh
sudo install -d -m 755 /opt/yard-check
sudo install -m 755 ~/yard/yard/deploy/prepare-check.sh /opt/yard-check/prepare-check.sh
```

Before each check, as `lane` (not root):

```sh
bash /opt/yard-check/prepare-check.sh <repo-url> refs/yard/wip/<ticket> <sha> <base-sha> 32
```

The script adds `$HOME/.cargo/bin` to its own PATH, even with a plain caller PATH. Its export cannot change the caller's environment. The check command must set that PATH too. As `lane`, after preparation, substitute the repo's configured check command below:

```sh
cd ~/checkout
PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="$HOME/build" FIBER_CHECK_DISK_FLOORS=ci sh -c '<repo-check-command>'
```

Use the repo's configured `check` and `check_env` when different from this example. `FIBER_CHECK_DISK_FLOORS=ci` is machine-only; never add it to local checks. The check-machine settings `env` and `need_free_gb` describe this environment and the 32 decimal GB floor. Yard does all of this itself, through `run-check.sh`, for each check it sends; run it by hand only to try a machine.

The script does these things, in this order:

1. Fetches the saved commit from its `refs/yard/wip/` ref on the repo's origin, and refuses unless that commit is the sha given. Nothing is removed before this check.
2. Ends every process that `lane` runs, except itself and its parents.
3. Empties `lane`'s temp directory and the rest of its home. It keeps `~/.rustup`, `~/build`, and cargo's `bin`, `registry` and `git` directories.
4. Makes the checkout afresh, detached and clean, and sets `refs/remotes/origin/main` to the base sha given.
5. Runs `cargo clean -p` for each package the workspace has, so dependencies stay in `~/build`.
6. Checks the free space against the GB argument (32 above). When short, it removes `~/build`, then cargo's `registry` and `git` directories if still short, and prints what it removed and the space left. It exits 75 if still short.

Fiber's check needs about 31.4 GB free at its start. The empty machine has about 53 GB free.

The kept trees are writable by `lane`: rustup's toolchains, cargo's `bin` and downloads, and the build directory. Code from an earlier ticket can change them, and a later check trusts them. Only the older Fiber binary is root-owned.

The check-machine table's `setup_script` setting names a copy of `setup-check-machine.sh` beside `yard.toml`. No setting names `prepare-check.sh`: yard carries it and `run-check.sh`, and writes all three to the machine before each check. With `[check_machines] enabled = true` (default false), a listed repo's check goes to a machine when it would wait for a build slot (`yard/docs/design/machines.md`, "Sending a check").

## Logs

- yardd: `journalctl -u yardd`.
- The worker and the runner: `journalctl -u yard-worker` and `journalctl -u yard-runner`.
- Each job: `<[jobs] state>/<job key>/`. Nothing rotates them; remove the dirs of closed tickets by hand.

## Upgrade

As the chief or admin, on yardd's host:

```sh
yard deploy start     # the newest green commit; or name one by its full hash
yard deploy status    # the step, the rehearsal's result, what it waits on, each host's build
yard deploy rollback  # back to the build before, on every host or none
```

yardd then upgrades every host, or puts every host back, and posts the result to the chief. `yard deploy stop` ends it before any host has changed. `docs/design/worker.md`, section 9a, has the steps. Before anything stops, the new build is started on a private copy of the newest hourly backup; when that rehearsal fails, nothing is changed and `yard deploy status` gives the reason. It needs an hourly backup in `backup_dir` (`yard backup now` makes one) and free space beside the store of three times its size. The hand steps below do not rehearse. Install the update helper on every host before the deploy starts ("The update helper", below). When `start` refuses because a unit, a plist, the helper or its installer changed, install the new ones on each host first: the units as below or in section 11, the helper by running its script again from the new commit. On the Mac, the chief can install a newer helper with `sudo -n /usr/local/sbin/yard-admin helper <full commit>`; without `yard-admin`, run the script by hand with the admin's password. A changed plist or any other admin step on the Mac is still the owner's. A helper from before `yard deploy start` needs that script run again on yardd's host too: it makes the fetched builds readable for `yardd`, which checks `yard.toml` with the new build. Then add `--units-by-hand`. `rollback` refuses in the same way when the older build's differ: install that build's first. `--without <host>`, for both, leaves out a lane host that is off: it takes no jobs until it connects and gets the build. A review worker (section 12) is one of the deploy's hosts while it has a live token and review trust is on; `--without worker:review` leaves it out. Where it runs on a lane host left out, name both.

`rollback` also refuses when a migration ran since the last deploy, and names the store's copy from before it. Going back then takes the hand steps below with the older commit and that copy, and loses every record made since the copy.

Use the hand steps in the rest of this section only when the command cannot run: yardd is down, a host has no update helper, the running build is from before the command.

A yardd that serves more than one repo must be told which is yard's own, or `start` refuses. Do it in this order, since a build from before the key refuses a config that holds it:

1. Deploy a build that knows the key. A yardd with several repos whose build is older gets it by the hand steps below, once.
2. Add `own_repo = "<owner>/<name>"`, naming one of the `[repos]` tables, under `[service]` in `yard.toml`.
3. Run `yard config reload`.

Before `rollback` to a build from before the key, take the key out and reload. With several repos served, `rollback` then cannot compare the units: check them by hand and add `--units-by-hand`.

An install from before lanes left `yardd`'s user (no `yard-clients` group) does not take the steps below, which stop at one `yardd` restart: it takes "Moving an install off `yardd`'s user" at the end of this section, which stops every lane, orders the group, the users and the units before any start, and revokes every old credential before work resumes. Anything else:

Build the commit `yard deploy pick` prints (section 1; a refusal exits 1 and names the last green commit, and a line `this is a rollback from <sha>` says the pick is older than the running build) after section 1's Upgrade block has checked (its `mac_check.py` lines), checked out and built it, then:

```sh
sudo systemctl stop yardd
sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
sudo install -d -m 755 /usr/local/share/yard/briefs
sudo install -m 644 briefs/*.md /usr/local/share/yard/briefs/
sudo install -m 644 deploy/systemd/yardd.service /etc/systemd/system/
sudo systemctl daemon-reload
```

If your config still has the old example's relative `briefs = "briefs"`, yardd will not start, because that path is read against `/etc/yard`, where no briefs are. Before the start, set `briefs` to the absolute path: edit `/etc/yard/yard.toml` by hand, and in the `[jobs]` table set `briefs = "/usr/local/share/yard/briefs"`. If your config has no `[jobs] path`, yardd will not start either: add it in the `[jobs]` table with the `PATH` jobs run with today, which the refusal prints (`journalctl -u yardd`), and add `path` to each host's `worker.toml` with the `PATH` its runner's jobs had, before that host's new `yard` is installed. If your config has no `[tickets]` table, yardd will not start either: add one naming the role that hears about tickets whose filer is not a role, such as `[tickets]` with `unknown_filer = "surveyor"`. Then start the service and check it:

```sh
sudo systemctl start yardd
sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor
```

Then put the same commit's `yard` on each lane host (section 11 for a Mac) and restart its runner and worker: yardd refuses a worker of any other build, and a build from before `yard deploy start` cannot be moved in any other way (`docs/design/worker.md`, section 9a, "The first build with this").

### Moving an install off `yardd`'s user

An install from before lanes left `yardd`'s user has no `yard-clients` group, a config readable by group `yard`, and a store `yardd` made 0644. Until this move, every check and job ran as `yard`: it could read the store and the keys and act as admin, so any token issued so far may be in a lane's hands. This is the one upgrade that stops every lane (`docs/design/identities.md`, section 6, step 5). Do it in this order:

1. Leave no lane live. Stop each ticket's lane (`yard lane stop`), then stop `yardd` and end what it left running (`KillMode=process` lets jobs outlive it), and check nothing remains:

   ```sh
   sudo systemctl stop yardd
   sudo pkill -u yard
   pgrep -u yard          # prints nothing
   ```

   The next start reruns the passes this ended.
2. Make the group and users, with `yard` and `yard-lane` in the group (section 2), before any unit that names the group is installed.
3. Install the new binaries, briefs and units: the steps above, the drop-in and `yard-lanes.slice`, `yard-runner.service` and `yard-worker.service` (sections 8 and 9). Set the config as section 7 says: `[service] socket_group`, `worker_listen`, `worker_token`, group `yard-clients` on the file (`sudo chgrp yard-clients /etc/yard/yard.toml`), and `sudo chmod 600 /var/lib/yard/yard.db`. Write no worker token yet: step 5 issues it.
4. Start `yardd`, then set up the worker and its runner as section 9 says, which makes the lane user's clones (they need `yardd` up, section 6) and starts both units.
5. Void every credential issued before the move, as admin (`sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard token revoke --all`), then issue each role a new token (`yard token issue --identity role:<name> --bind-uid <uid>`) and put it in that role's token file, owner `yard-role-<name>`, mode 0600. Issue the worker's token and write it to its `token_file` only (section 9), then restart the worker; it replaces the old one, which no file holds now. Nothing resumes before this: a credential a check could read as `yard` stays valid until it is revoked.
6. Run `yard check-perms` (section 10), then let lanes run.

An install from before the keys moved has them in `/etc/yard/keys`: move them to `/etc/yard/credentials` as in section 5, and set `key_credential` in place of `key_path`, before installing the new unit: it loads the keys from that folder alone.

A stop kills running passes; the next start reruns them. Install the unit file too: a new build may ship unit settings, such as `OOMPolicy=continue`, that an installed copy lacks.

When the new build has a migration the old one does not know, `yardd` first writes a copy of the database to `[service] backup_dir`, named `yard-before-<last applied migration>-<UTC time>.db.zst`, then migrates. A store too old for the new build (contracts.md, Migrations: older than its `0000_baseline`) is refused, its schema and records unchanged: open it first with a build from before that squash. The time, `YYYYMMDDTHHMMSSZ`, makes each attempt's copy a new file, so no copy is overwritten. Restore the newest copy. An upgrade that was interrupted and retried leaves a copy of the half-migrated database, which the old binary refuses; if it does, restore the next newest. If the copy cannot be written, `yardd` does not start and the database is untouched. A migrated database is refused by the old binary, so to go back to the old build (`yard deploy rollback` refuses then), restore this copy (below) as well as installing the old binaries. `backup_keep` also keeps only the newest that many of these copies, counted apart from the hourly backups. The `yard` CLI makes the same copy if it is the first to open the database after an upgrade, so start `yardd` before any lane user runs `yard`.

### The update helper

Install it once per host, after the host's users, binaries and services, from the `yard/` directory of a checkout:

```sh
sudo sh deploy/install-update-helper.sh yardd owner/name   # yardd's host
sudo sh deploy/install-update-helper.sh lane owner/name    # a lane host, Linux or macOS
```

On a Mac set up before the helper existed, first install this checkout's runner and worker plists and `bootout` and `bootstrap` both (section 11, step 9): the script refuses plists that do not ask the helper's gate.

It ends with `The helper would accept this host.`, or names what to mend and exits 1. Mend it and run the same command again. A later run also updates the helper and its units from a newer checkout. It never replaces an existing config: it adds to its `services` only the review services installed here and missing there, says it kept the rest and prints what differs. From their next start, yardd, the worker and the runner stay down while an install is neither finished nor undone; their log then names the command that retries it.

The script writes the config, `/etc/yard-update.json`, root's, mode 0600, on each host that has `yard-update` ([UPDATE.md](UPDATE.md) says what each key is). Edit it only where a host differs from these. `request_uid` is the number `id -u` prints for `yard` on yardd's host and for `yard-worker` on a lane host. List the services in the order they start. The Linux examples below are for x86-64: on 64-bit ARM Linux the script writes `"platform": "linux-arm64"` instead, for both yardd's host and a lane host.

yardd's x86-64 Linux host, here one that also runs jobs. The script leaves out the worker and the runner when their units are not installed, and adds `yard-review-runner.service` and `yard-review-worker.service` after them where theirs are (section 12):

```json
{
  "repo": "owner/name",
  "request_uid": 123,
  "platform": "linux",
  "binaries": "/usr/local/bin",
  "briefs": "/usr/local/share/yard/briefs",
  "services": ["yardd.service", "yard-runner.service", "yard-worker.service"],
  "store": "/var/lib/yard/yard.db",
  "socket": "/run/yard/yardd.sock"
}
```

An x86-64 Linux lane host:

```json
{
  "repo": "owner/name",
  "request_uid": 123,
  "platform": "linux",
  "binaries": "/usr/local/bin",
  "briefs": "/usr/local/share/yard/briefs",
  "services": ["yard-runner.service", "yard-worker.service"]
}
```

A Mac lane host:

```json
{
  "repo": "owner/name",
  "request_uid": 456,
  "platform": "macos",
  "binaries": "/usr/local/bin",
  "briefs": "/usr/local/share/yard/briefs",
  "services": ["dev.yard.runner", "dev.yard.worker"]
}
```

## Back up now

`yardd` pushes a copy off the host once every 24 hours. When one is wanted sooner, such as after a host move or before a risky step, run it as admin or with the chief's role token, rather than copying the store by hand:

```sh
yard backup now
```

What it does and prints is in [contracts.md](../docs/contracts.md) (Off-host push).

## Restore

To put the database back to a backup: the `yard-before-*.db.zst` copy from an upgrade, or one of the hourly `yard-<unix time in ms>.db.zst` files. Unpack it onto the database with `zstd -d` (the `zstd` package; no flag is needed). A copy from before zstd ends `.db.gz`, unpacked with `gunzip -c <backup>`, or `.db`, copied as it is. A build from before zstd neither reads nor prunes `.db.zst` copies, so after a rollback they stay until this build runs again; nothing is lost, and `zstd -d` opens one.

```sh
sudo systemctl stop yardd
sudo -u yard zstd -d -f <[service] backup_dir>/<backup> -o /var/lib/yard/yard.db
sudo -u yard mkdir -p /var/lib/yard/files
sudo -u yard cp -R <[service] backup_dir>/files/. /var/lib/yard/files/
sudo rm -f /var/lib/yard/yard.db-wal /var/lib/yard/yard.db-shm
sudo systemctl start yardd
```

Use the `database` path from `yard.toml` in place of `/var/lib/yard/yard.db`, and restore the backup's `files/` beside that database: the database holds attachment records, not their bytes. For an off-host copy, take `files/` from the same backup destination. Copying into an existing `files/` leaves extra files in place; do not delete them as part of this restore. Remove the `-wal` and `-shm` files: they belong to the database that was replaced, and SQLite would apply them to the restored one. Whatever the service recorded after the backup is lost. To go back to an older build, install its binaries before the start.

### Reading a backup

A role reads the store from a backup copy while `yardd` is stopped, or from anywhere `yardd` cannot be reached, with `--backup` before a read:

```sh
yard --backup <copy or directory> ticket show <ticket>
yard --backup <copy or directory> ticket list
yard --backup <copy or directory> read --decisions --ticket <ticket>
yard --backup <copy or directory> journal list
```

It runs `read`, `ticket show`, `ticket list`, `journal list` and `journal show`, and refuses every other command before it opens anything. A `.db` copy is opened read-only where it is; a `.db.zst` or `.db.gz` copy is unpacked into a private temporary file, removed when the command ends. A directory means its newest copy, hourly or `yard-before-*`. The first line of the output names the file read and when it was taken; with `--json` the read's value is under `value`, beside `backup`.

The caller's token is found as for any command (`YARD_TOKEN`, `YARD_TOKEN_FILE` or `[client] token_file`) and must be a live role token in the copy itself: a token issued after the copy was taken is refused. The role sees what it sees through `yardd`, its own journal lines and no other's. The copy must be readable by the user running the command: `backup_dir` is `yard`'s own, mode 0700, so a role reads a pushed copy (`daily/` or `weekly/` at a `backup_push` destination) or one copied to it. The rules are in contracts.md (Migrations, "Reading a copy").

## Uninstall

The update helper goes first, if it is installed. On Linux its drop-ins go with it, because a service that still has one does not start without the helper:

```sh
sudo systemctl disable --now yard-update.path yard-update-boot.service
sudo rm /etc/systemd/system/yard-update.path /etc/systemd/system/yard-update.service \
  /etc/systemd/system/yard-update-boot.service /etc/systemd/system/*.service.d/yard-update.conf
sudo systemctl daemon-reload
sudo rm /usr/local/sbin/yard-update /etc/yard-update.json
sudo rm -r /var/lib/yard-update
```

On a Mac:

```sh
sudo launchctl bootout system/dev.yard.update
sudo rm /Library/LaunchDaemons/dev.yard.update.plist /usr/local/sbin/yard-update /etc/yard-update.json
sudo rm -r /var/lib/yard-update
```

The rest, on Linux:

```sh
sudo systemctl disable --now yard-worker yard-runner yardd
sudo rm /etc/systemd/system/yard-worker.service /etc/systemd/system/yard-runner.service \
  /etc/systemd/system/yard-lanes.slice
sudo rm -r /etc/systemd/system/yardd.service.d
sudo rm /etc/systemd/system/yardd.service /usr/local/bin/yard /usr/local/bin/yardd
sudo rm -r /usr/local/share/yard /etc/yard
sudo userdel --remove yard    # removes /var/lib/yard: the database, clones and job logs
sudo loginctl disable-linger yard-lane
sudo userdel --remove yard-lane     # the runner's clones, worktrees and job dirs
sudo userdel --remove yard-worker   # the lease
sudo groupdel yard-clients
```

The backups on the second disk stay until you remove them.

The CLI talks to yardd over the socket. `yard --direct` opens the database itself; use it only for tests and recovery while yardd is stopped.
