# Installing yardd

yardd runs as a systemd system unit, so it starts at boot with nobody logged in. These steps are for the box (Linux). Run them from the `yard/` directory of a checkout. `owner/name` stands for each repo yard serves; repeat its steps per repo.

## 1. Binaries and briefs

```sh
cargo build --release
sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
sudo install -d -m 755 /usr/local/share/yard/briefs
sudo install -m 644 briefs/*.md /usr/local/share/yard/briefs/
```

yardd reads the briefs at run time and will not start without all of them.

## 2. Users and the socket group

```sh
sudo useradd --system --create-home --home-dir /var/lib/yard --shell /usr/sbin/nologin yard
sudo chmod 700 /var/lib/yard
sudo usermod -aG yard <lane-user>     # once per lane user
```

The socket's group is `yard`, yardd's primary group, and its mode is 0660. The unit makes `/run/yard` (mode 0750) for it, so a lane user in the group reaches the socket and nothing else of yardd's. The database stays in `/var/lib/yard`, which only `yard` can enter. A lane user picks up the group at their next login.

## 3. Directories

Every path yardd writes must belong to `yard`. A relative path in the config is read against the config file's directory, `/etc/yard`, which `yard` cannot write, so give every path key an absolute path.

```sh
sudo install -d -o yard -g yard -m 0750 \
  /var/lib/yard/clones /var/lib/yard/worktrees /var/lib/yard/jobs /var/lib/yard/tmp
sudo install -d -o yard -g yard -m 0700 /srv/backup/yard   # on the second disk
```

## 4. Toolchain and delegate

Jobs and the check run with `[jobs] path` as their `PATH`. systemd's default `PATH` has neither of the programs below.

- The check: `yard/rust-toolchain.toml` pins a toolchain, so `cargo` must be rustup's. Install rustup as `yard`, without its shell profile edits:

  ```sh
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o rustup-init.sh
  sudo -u yard -H sh rustup-init.sh -y --no-modify-path --profile minimal
  ```

  Its `cargo` is then in `/var/lib/yard/.cargo/bin`.
- `delegate`: install it in `/usr/local/bin` (its own instructions), then log the `yard` user in to each harness it runs (spec 4.6, owner's steps), for example `sudo -u yard -H <harness> login`.

## 5. GitHub Apps

Two Apps (spec 4.6): one the agents act through, and the reviewer, which only posts the review status. Note each App's id, and store each private key where only root can read it. The unit's `LoadCredential=` lines copy them, at each start, to a directory only the running `yardd` can read (`docs/design/identities.md`, section 5): a shell as `yard` cannot read the source files, and lanes and checks get GitHub tokens from `yard gh-token`, never a key.

```sh
sudo install -d -o root -g root -m 0700 /etc/yard/credentials
sudo install -o root -g root -m 0400 <agents-key> /etc/yard/credentials/agents.pem
sudo install -o root -g root -m 0400 <reviewer-key> /etc/yard/credentials/reviewer.pem
```

yardd will not start when a key is missing. `yard doctor` asks the running `yardd` which keys it loaded.

## 6. Clone, push credential and git identity

yardd fetches, commits and pushes in one clone per repo at `<clones>/owner/name`, with `git` from the system `PATH`. Git never prompts (`GIT_TERMINAL_PROMPT=0`), so a missing credential fails at once.

GitHub credentials come only from yard. Every git process yard starts asks `yard credential` for a GitHub token, which `yardd` mints: the conductor's own set for the conductor, and a read-only one for a job. No SSH key, deploy key or agent is used, and git refuses the `ssh` transport, so the host's own SSH login cannot reach a remote. Clone over `https`, and run the clone after `yardd` is up (section 8), since the token comes from it:

```sh
sudo -u yard -H git config --global user.name "yard"
sudo -u yard -H git config --global user.email "<the address commits carry>"
sudo -u yard -H git -c credential.helper= -c 'credential.helper=!yard --config /etc/yard/yard.toml credential' \
  -c credential.useHttpPath=true clone https://github.com/owner/name.git /var/lib/yard/clones/owner/name
```

A clone whose `origin` is `git@github.com:owner/name.git` or `ssh://git@github.com/owner/name.git` still works: yard's git config rewrites both to `https://github.com/owner/name.git`. An `origin` on any other ssh address, a `Host` alias included, is refused. Set it to the `https` address with `git remote set-url origin https://github.com/owner/name.git`.

Every git process yard starts, the conductor's and each job's, reads yard's own global git config at `<clones>/.yard-git/config` and no system config (`GIT_CONFIG_NOSYSTEM=1`). Its only credential helper for `github.com` is `yard credential`, so git never asks a helper from the host's own config. yard copies `user.name` and `user.email` from the yard user's global git config into it, so the `git config --global` lines above still name the commits. Other settings in the host's global git config, such as `url.<base>.insteadOf`, are not read. yard rewrites the file before it starts a git process whenever it differs from what yard writes, and starts none when it cannot write it. A job on the same user can still edit it between that rewrite and git's read; only the separate user of migration step 5 takes the file out of a job's reach. Git's `GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS` and `GIT_ASKPASS` from the environment are dropped.

No ticket is placed on a host other than `yardd`'s until both the network API (`docs/design/identities.md`, ticket 7) and migration step 5 have landed. Until then the conductor pushes for every ticket, and on such a host that push, and any job, could use whatever login the host holds.

## 7. Config

```sh
sudo install -o root -g yard -m 0640 yard.example.toml /etc/yard/yard.toml
```

Edit it. Set at least:

| Key | Value |
| --- | --- |
| `database` | `/var/lib/yard/yard.db` |
| `clones` | `/var/lib/yard/clones` |
| `worktrees` | `/var/lib/yard/worktrees` |
| `[repos."owner/name"]` | One table per repo, replacing the example's |
| `[github.agents]` `app_id`, `key_credential` | The agents App's id, `"agents.pem"` |
| `[github.reviewer]` `app_id`, `key_credential` | The reviewer App's id, `"reviewer.pem"` |
| `[jobs] state` | `/var/lib/yard/jobs` |
| `[jobs] briefs` | `/usr/local/share/yard/briefs` |
| `[jobs] check_tmp` | `/var/lib/yard/tmp` |
| `[jobs] path` | `/var/lib/yard/.cargo/bin:/usr/local/bin:/usr/bin:/bin` |
| `[service] socket` | `/run/yard/yardd.sock` |
| `[service] backup_dir` | `/srv/backup/yard` |
| `[service] host` | The `[hosts]` entry yardd runs passes on |

Lane users read the same file (group `yard`), so their `yard` command finds the socket.

## 8. Start and check

```sh
sudo install -m 644 deploy/systemd/yardd.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now yardd
sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor
```

yardd will not start while a path it writes is not writable by `yard` or a brief is missing; `journalctl -u yardd` names each. `yard doctor` checks those and the rest: the key files, each clone (present, `origin` reachable, a git identity set), `delegate` and each program the check starts on `[jobs] path`. It prints one line per check and exits 1 if any failed. Run it as `yard`, after the start (the socket directory exists only while yardd runs). `yard status` alone does not show that a ticket can run.

## 9. The worker and its runner

The box runs its lanes through a worker (`docs/design/worker.md`, section 7). It is two processes, each with its own user, so the code a job runs cannot read the worker's token:

- `yard-worker.service` runs `yard worker` as `yard-worker`. It holds this host's worker token, talks to yardd and starts nothing itself.
- `yard-runner.service` runs `yard runner` as `yard-lane`, in `yard-lanes.slice`. It starts every job, check and git command the worker asks for, and listens on `/run/yard-runner/runner.sock` (mode 0660, owner `yard-lane`, group `yard-worker`). The worker cannot enter `yard-lane`'s directories: the runner lists the clones for the worker's `capacity`, and refuses a connection from `yard-lane` itself, so a job cannot use the socket.

Users and directories. The runner's group is `yard-worker`, so it can reach what the worker shares with it and nothing that is the worker's alone. The worker keeps its lease in `/var/lib/yard-worker`, which the runner and its jobs can read and not write, so a lane cannot extend its own lease.

```sh
sudo useradd --system --create-home --home-dir /var/lib/yard-worker --shell /usr/sbin/nologin yard-worker
sudo useradd --system --create-home --home-dir /var/lib/yard-lane --shell /usr/sbin/nologin yard-lane
sudo chmod 750 /var/lib/yard-worker
sudo chmod 700 /var/lib/yard-lane
sudo install -d -o yard-lane -g yard-lane -m 0700 \
  /var/lib/yard-lane/clones /var/lib/yard-lane/worktrees /var/lib/yard-lane/jobs /var/lib/yard-lane/tmp
```

Then, as `yard-lane` with its home in place of `/var/lib/yard`, set up the toolchain and harness logins (section 4) and each clone, its push credential and its git identity (section 6). Its `cargo` lands in `/var/lib/yard-lane/.cargo/bin`, which `yard-runner.service` puts first on the `PATH` of every job and check (an `Environment=PATH=` line in the unit; `worker.toml` has no `PATH` key). Install `delegate` in `/usr/local/bin`, which that `PATH` also has. One harness needs a user session, which a system unit does not have, so let `yard-lane` keep one with nobody logged in:

```sh
sudo loginctl enable-linger yard-lane
```

The token file is an owner step. Make a token (`openssl rand -hex 32`). The worker's copy must be readable by `yard-worker` alone, not by its group, which the runner shares:

```sh
sudo install -m 400 -o yard-worker -g yard-worker <token-file> /etc/yard/worker.token
```

yardd's copy goes in a file `yard` can read, named by `worker_token` in the host's `[hosts.<name>]` table in `/etc/yard/yard.toml`. Set `[service] worker_listen` there too, and restart yardd.

The worker and the runner share one config. The runner ignores `token_file`:

```sh
sudo install -o root -g yard-worker -m 0640 worker.example.toml /etc/yard/worker.toml
```

Edit it. Set at least:

| Key | Value |
| --- | --- |
| `yardd` | yardd's `worker_listen` address |
| `host` | This host's name in `[hosts]` |
| `token_file` | `/etc/yard/worker.token` |
| `state` | `/var/lib/yard-lane/jobs` |
| `check_tmp` | `/var/lib/yard-lane/tmp` |
| `clones` | `/var/lib/yard-lane/clones` |
| `worktrees` | `/var/lib/yard-lane/worktrees` |

and add these two lines, which the example leaves commented out:

```toml
runner = "/run/yard-runner/runner.sock"
lease = "/var/lib/yard-worker/lease"
```

Start both units. Starting the worker starts the runner first:

```sh
sudo install -m 644 deploy/systemd/yard-lanes.slice deploy/systemd/yard-runner.service \
  deploy/systemd/yard-worker.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now yard-runner yard-worker
```

The runner refuses to start while it can read the token file or write the lease (`yard runner --confined`); `journalctl -u yard-runner` names what it found. Check:

```sh
systemctl status yard-runner yard-worker
sudo -u yard-lane cat /etc/yard/worker.token    # Permission denied
yard status                                     # the host's worker is connected
```

Tools a job keeps (`docs/design/worker.md`, section 9). Optional: with no `[tools]` in `yard.toml`, or no `tools` in `worker.toml`, jobs start unpinned. To pin them, set `[tools] repo` in `yard.toml` (`notify` and `forbid` are optional), make a directory the worker owns and the lane user can read and not write, and name it as `tools` in `worker.toml`:

```sh
sudo install -d -o yard-worker -g yard-worker -m 0755 /var/lib/yard-worker/tools
```

The worker refuses to start when the lane user can write that directory or anything in it, and names the path. Then, as a role, deploy the tools' base-branch head once: `yard tools deploy <sha>`. Until a host holds a version, `yard status` shows its launches waiting on that command. For each harness whose skills directory is set by an environment variable, add it under `[skills]` in `worker.toml` (the example names the form); a harness with an empty value starts unpinned, and the deploy note says so.

Owner's step: in the lane user's harness settings, where a harness allows tools by path, allow `<state>/*/tools/bin/` (with the `state` above, `/var/lib/yard-lane/jobs/*/tools/bin/`). Write it once, with the lane user's other settings. yard writes no harness settings and no deploy changes them.

## Logs

- yardd: `journalctl -u yardd`.
- The worker and the runner: `journalctl -u yard-worker` and `journalctl -u yard-runner`.
- Each job: `<[jobs] state>/<job key>/`. Nothing rotates them; remove the dirs of closed tickets by hand.

## Upgrade

Build, then:

```sh
sudo systemctl stop yardd
sudo install -m 755 target/release/yard target/release/yardd /usr/local/bin/
sudo install -d -m 755 /usr/local/share/yard/briefs
sudo install -m 644 briefs/*.md /usr/local/share/yard/briefs/
sudo install -m 644 deploy/systemd/yardd.service /etc/systemd/system/
sudo systemctl daemon-reload
```

If your config still has the old example's relative `briefs = "briefs"`, yardd will not start, because that path is read against `/etc/yard`, where no briefs are. Before the start, set `briefs` to the absolute path: edit `/etc/yard/yard.toml` by hand, and in the `[jobs]` table set `briefs = "/usr/local/share/yard/briefs"`. If your config has no `[tickets]` table, yardd will not start either: add one naming the role that hears about tickets whose filer is not a role, such as `[tickets]` with `unknown_filer = "surveyor"`. Then start the service and check it:

```sh
sudo systemctl start yardd
sudo -u yard YARD_CONFIG=/etc/yard/yard.toml yard doctor
```

An install from before the keys moved has them in `/etc/yard/keys`: move them to `/etc/yard/credentials` as in section 5, and set `key_credential` in place of `key_path`, before installing the new unit, which will not start without them.

A stop kills running passes; the next start reruns them. Install the unit file too: a new build may ship unit settings, such as `OOMPolicy=continue`, that an installed copy lacks.

When the new build has a migration the old one does not know, `yardd` first writes a copy of the database to `[service] backup_dir`, named `yard-before-<last applied migration>-<UTC time>.db` (`yard-before-user_version_<n>-<UTC time>.db` for a store from before migrations were named), then migrates. The time, `YYYYMMDDTHHMMSSZ`, makes each attempt's copy a new file, so no copy is overwritten. Restore the newest copy. An upgrade that was interrupted and retried leaves a copy of the half-migrated database, which the old binary refuses; if it does, restore the next newest. If the copy cannot be written, `yardd` does not start and the database is untouched. A migrated database is refused by the old binary, so to go back to the old build, restore this copy (below) as well as installing the old binaries. `backup_keep` also keeps only the newest that many of these copies, counted apart from the hourly backups. The `yard` CLI makes the same copy if it is the first to open the database after an upgrade, so start `yardd` before any lane user runs `yard`.

## Restore

To put the database back to a backup: the `yard-before-*.db` copy from an upgrade, or one of the hourly `yard-<unix time>.db` files.

```sh
sudo systemctl stop yardd
sudo -u yard cp <[service] backup_dir>/<backup> /var/lib/yard/yard.db
sudo rm -f /var/lib/yard/yard.db-wal /var/lib/yard/yard.db-shm
sudo systemctl start yardd
```

Use the `database` path from `yard.toml` in place of `/var/lib/yard/yard.db`. Remove the `-wal` and `-shm` files: they belong to the database that was replaced, and SQLite would apply them to the restored one. Whatever the service recorded after the backup is lost. To go back to an older build, install its binaries before the start.

## Uninstall

```sh
sudo systemctl disable --now yard-worker yard-runner yardd
sudo rm /etc/systemd/system/yard-worker.service /etc/systemd/system/yard-runner.service \
  /etc/systemd/system/yard-lanes.slice
sudo rm /etc/systemd/system/yardd.service /usr/local/bin/yard /usr/local/bin/yardd
sudo rm -r /usr/local/share/yard /etc/yard
sudo userdel --remove yard    # removes /var/lib/yard: the database, clones and job logs
sudo loginctl disable-linger yard-lane
sudo userdel --remove yard-lane     # the runner's clones, worktrees and job dirs
sudo userdel --remove yard-worker   # the lease
```

The backups on the second disk stay until you remove them.

The CLI talks to yardd over the socket. `yard --direct` opens the database itself; use it only for tests and recovery while yardd is stopped.
