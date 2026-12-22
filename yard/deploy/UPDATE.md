# Fetching and installing checked yard builds

`yard-update.py` is the root helper of `docs/design/worker.md`, section 9a. It
fetches a build CI made, installs it, and puts the old one back when the new one
does not work or nobody confirms it. It never replaces itself, its config, a unit
or a plist.

Nothing starts it yet: root runs it by hand, once per request. The path unit,
the launchd job and the run at boot are t-1358's, and `yard deploy` is not built.

## Root's one-time setup

The helper needs Python 3.9 or newer at `/usr/bin/python3`, with its standard
library and working system TLS roots. That interpreter and its libraries must
be root-controlled; on macOS install the command-line tools first. Install this
file as root, not into a service user's writable tools directory:

```sh
sudo install -d -m 0755 /usr/local/sbin
sudo install -o root -m 0755 deploy/yard-update.py /usr/local/sbin/yard-update
sudo install -d -o root -m 0755 /var/lib/yard-update
sudo install -d -o root -m 0700 /var/lib/yard-update/builds
# Use yard on yardd's host, yard-worker on a lane host. Never yard-lane.
sudo install -d -o yard -m 0700 /var/lib/yard-update/request
```

On macOS use `sudo mkdir -p` and `sudo chown`/`sudo chmod` for directories
(the system's `install -d` differs from GNU install). `/var` and `/etc` are OS
symlinks there: the helper opens `/private/var` and `/private/etc` directly,
then refuses links in every remaining path component.

Write `/etc/yard-update.json` as root, mode 0600. INSTALL.md, "The update
helper's config", has one for each kind of host. An unknown or missing key
refuses the config, and the message names it.

| Key | Holds |
|---|---|
| `repo` | `owner/name`, the one repo builds come from |
| `request_uid` | The numeric uid (`id -u`) of `yard` on yardd's host, of `yard-worker` on a lane host |
| `platform` | `linux` (x86-64) or `macos` (arm64); any other host is refused |
| `binaries` | The folder that holds `yard` and `yardd` |
| `briefs` | The folder that holds the briefs. Its `*.md` files are replaced as a set: one the build does not have is removed |
| `services` | The systemd units, with `.service`, or launchd labels, in the order they start. They stop in reverse |
| `store`, `socket` | yardd's host only, both or neither: the paths of the store and of yardd's socket. `services` must then name `yardd.service`. The socket must be `yard`'s. Refused on macOS |
| `migrate_minutes` | Optional, default 15: the limit on copying and migrating the store, together |

Paths are absolute, with no `.`, `..` or link in them. The binaries and the
briefs folder and every folder above them must be root's and not writable by
group or others; some systems make `/usr/local` group-writable, and the helper
then refuses and names the key.

The helper and its config are installed by hand and are not in release artifacts.
All root-controlled parent directories must be root-owned and not writable by
group or others. The request directory must be owned by the configured account
and have mode 0700. The helper opens request files without following links,
requires a regular single-link file of that owner, limits the file to 64 KiB,
and removes it after reading, including on a rejected parse. Never log a request:
it contains a read-only GitHub token (contents, actions and checks read access).

## Fetch

The configured account writes `request/request.json` by rename, mode 0600:

```json
{"id":"deploy-42-1","action":"fetch","commit":"0123456789abcdef0123456789abcdef01234567","token":"github_pat_example"}
```

An operator then runs `sudo /usr/local/sbin/yard-update`. No request can supply a
path, command, URL or download origin. Unknown, missing, duplicate and
action-inapplicable JSON fields are refused. Repeating the id in the last result
does not repeat work. A directory lock serializes invocations.

The helper independently reads main's last 50 commits, all push runs at the
requested full hash, the commit's checks, the identity of the `yard` workflow,
and the selected run's artifact provenance. Every push run must have completed
successfully. Checks must be complete and successful, neutral or skipped, as in
`yard deploy pick`. GitHub API failures fail closed. The download's SHA-256 must
match GitHub's artifact digest. The token is sent only to the fixed GitHub API,
not to its signed download redirect. HTTP proxies from the environment are not
used, and redirects cannot downgrade to HTTP.

A checked archive contains exactly `yard`, `yardd` and `briefs/*.md`, matching
the release producer in t-1351. Extraction rejects links, special files,
traversal, duplicate paths, unexpected files and excessive sizes. The helper
executes the staged `yard --version` with a five-minute limit and a
minimal environment, requiring the expected 12-character build hash. Only then
is the staging directory renamed to `builds/<commit>/`. An existing build is
never followed, and is replaced only when it is over 24 hours old, too old to
install. Old builds are not deleted: root may remove any of them while no helper
runs, since the running and the previous build are kept elsewhere.
A crash before publication can leave an unused `.fetch-*` directory, never a
partly published build. An operator may remove those directories while no helper
is running. A crash after publication but before the result is written leaves a
whole checked build; a retry with a different id refuses to overwrite it, and it
can be installed as it is.

`verified.json` in the build records the full commit, run and artifact ids,
GitHub digest and fetch time, which `install` checks. A fetch, refused or not,
leaves the installed files, the store and all services untouched.

## Install, previous, keep and undo

```json
{"id":"deploy-42-2","action":"install","commit":"0123456789abcdef0123456789abcdef01234567"}
{"id":"deploy-42-3","action":"keep"}
{"id":"deploy-42-3","action":"undo"}
{"id":"deploy-43-1","action":"previous","commit":"89abcdef0123456789abcdef0123456789abcdef"}
```

- `install` puts a build on this host that this helper fetched in the last 24
  hours. `previous` puts back the build before this one, and `commit` must name
  it. If the build asked for is already running, both change nothing and the
  result is `installed`.
- On a lane host both end by themselves: every service must stay up, as the same
  process, for 60 seconds. If one does not, the old build goes back.
- On yardd's host the store is copied while yardd is stopped, and the new yardd
  must say on its socket, within two minutes, that it is the new build. The time
  it spends migrating the store does not count towards the two minutes. The services
  listed after yardd start once it has answered. If it does not answer, the old
  build and the store's copy go back. If it does, the result is `answering` and the helper keeps running until a `keep` or an `undo`
  is written to `request/request.json`. After 15 minutes with neither it undoes
  the install by itself. An undo loses what yardd recorded since `from`.
- `keep` and `undo` are refused when nothing waits for them.

The helper copies the running build before it changes anything, so a build that
was installed by hand can come back too. `state.json` then holds no commit for
it, `running` in a result is null, and `previous` cannot name it.

A build from before t-1357 cannot tell the helper which build it is. On yardd's
host, going back to one with `previous` therefore ends as `restored`.

`result.json` is written atomically with mode 0644, outside the store:

| `outcome` | Means |
|---|---|
| `working` | An install or a `previous` has begun, or the old build is back and its services are starting, or the undo failed and must be run again (`reason` says which) |
| `fetched` | The build is in `builds/` |
| `answering` | The new yardd runs and waits for `keep` or `undo` |
| `installed` | The build asked for runs, and is final |
| `restored` | The old build is back, with its store, and its services were started (after `--boot`, the host starts them); `reason` says why |
| `refused` | Nothing changed; `reason` says why |

The result carries the id of the request that ended the work: the `keep` or the
`undo`, or the `install` or `previous` itself when the helper ended it alone.
`running` is the build now installed. `from` and `to` are the Unix seconds between
which the new yardd ran unconfirmed, and are null on a lane host. No reason holds
request data or a token.

## A helper that was stopped

Each step of an install is written to `state.json` before it is done. When the
helper was killed or the host lost power, run it again: it first ends the
unfinished work, before any new request. It undoes it, unless it was already
kept, or unless a new yardd had answered and a `keep` (within the 15 minutes) or
an `undo` now waits. Any other request it finds then is dropped.

At boot, before the services start, run `yard-update --boot`. It does the same
with files only: it starts and stops nothing, reads no request, and refuses while
a service runs. On a Mac, where nothing orders it before the services, run it
without `--boot`.

An undo that fails is tried three times. If the helper then exits with `the undo
did not finish`, mend what stops it (a full disk, a unit that will not start, a `yard --direct`
command that has the store open) and run it again. `reason` names it when it can.

For whoever writes the unit (t-1358): one run lasts over 15 minutes on yardd's
host, so it can have no start time limit.

## Release producer and tests

The `yard` workflow publishes `yard-release-linux` and `yard-release-macos` only
on pushes to main, with 30-day retention. Linux builds x86-64 glibc on Ubuntu 22.04
and CI fails it if a binary needs a glibc symbol version above 2.35. macOS targets arm64. Both build the
locked dependencies and package the same commit's binaries and briefs.
Release job failures make the push run non-green. Nothing is published on PRs.

Run both helper test files from `yard/`, through a build slot:

```sh
yard slot run -- python3 -B -m unittest discover -s deploy -p 'test_*.py' -v
```

The tests use local fakes of GitHub, the services, yardd and the clock, and
temporary directories only, never real credentials, network, services or
installation paths. One set kills the helper before and after every change it
makes and runs it again: one whole build must be left, old or new. Owner checks use
synthetic `fstat` metadata where an unprivileged test cannot change a file's uid.
