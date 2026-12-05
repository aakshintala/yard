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

The clone holds its own push credential (`docs/design/worker.md`, section 3, (a)). Make it first, so the clone of a private repo works: for example an SSH deploy key with write access, added to the repo on GitHub.

```sh
sudo -u yard -H install -d -m 0700 /var/lib/yard/.ssh
sudo -u yard -H ssh-keygen -t ed25519 -N '' -C yard -f /var/lib/yard/.ssh/id_ed25519
# Add /var/lib/yard/.ssh/id_ed25519.pub to owner/name as a deploy key with write access.
sudo -u yard -H ssh -o StrictHostKeyChecking=accept-new -T git@github.com   # records GitHub's host key
sudo -u yard -H git config --global user.name "yard"
sudo -u yard -H git config --global user.email "<the address commits carry>"
sudo -u yard -H git clone git@github.com:owner/name.git /var/lib/yard/clones/owner/name
```

A deploy key serves one repo. For a second repo, give it its own key and a `Host` alias in `/var/lib/yard/.ssh/config`, and clone through the alias.

Every git process yard starts, the conductor's and each job's, reads yard's own global git config at `<clones>/.yard-git/config` and no system config (`GIT_CONFIG_NOSYSTEM=1`). Its only credential helper for `github.com` is `yard credential`, so git never asks a helper from the host's own config. yard copies `user.name` and `user.email` from the yard user's global git config into it, so the `git config --global` lines above still name the commits. Other settings in the host's global git config, such as `url.<base>.insteadOf`, are not read.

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

## Logs

- yardd: `journalctl -u yardd`.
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
sudo systemctl disable --now yardd
sudo rm /etc/systemd/system/yardd.service /usr/local/bin/yard /usr/local/bin/yardd
sudo rm -r /usr/local/share/yard /etc/yard
sudo userdel --remove yard    # removes /var/lib/yard: the database, clones and job logs
```

The backups on the second disk stay until you remove them.

The CLI talks to yardd over the socket. `yard --direct` opens the database itself; use it only for tests and recovery while yardd is stopped.
