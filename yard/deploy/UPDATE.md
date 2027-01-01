# Fetching and installing checked yard builds

`yard-update.py` is the root helper of `docs/design/worker.md`, section 9a. It
fetches a build CI made, installs it, and puts the old one back when the new one
does not work or nobody confirms it. It never replaces itself, its config, a unit
or a plist.

A request file starts it, and so does boot: a systemd path unit and a boot unit
on Linux, one launchd job on macOS. yardd writes the requests on its own
host and `yard worker` on a lane host, once `yard deploy start` has begun a
deploy. What each does with a refused request is in
`docs/design/worker.md`, section 9a.

## A helper that refuses GitHub's tokens

GitHub's tokens now hold `.` and `-`. A helper installed before it took them
refuses every `fetch` with `invalid token`, and since it never replaces itself,
no deploy can bring the new one. Install it again by hand on each host, from a
newer checkout (below), before `yard deploy start` can work.

## Root's one-time setup

The helper needs Python 3.9 or newer at `/usr/bin/python3`, with its standard
library and working system TLS roots. That interpreter and its libraries must
be root-controlled; on macOS install the command-line tools first.

Set the host up first (INSTALL.md): its users, binaries and services. Then, from
the `yard/` directory of a checkout root trusts, one command installs the helper:

```sh
sudo sh deploy/install-update-helper.sh yardd owner/name   # yardd's host
sudo sh deploy/install-update-helper.sh lane owner/name    # a lane host, Linux or macOS
```

A third kind, `rented`, is for `yardd` alone: it runs it on a new rented lane
host, before that host has its services or `yard` (docs/design/machines.md,
"First-time setup").

It installs only the helper: `/usr/local/sbin/yard-update`, the folders in
`/var/lib/yard-update`, the config, and the units or the plist. It checks the
owner and mode of every path the helper checks, and refuses a link in any of
them. `request/` is `yard`'s on yardd's host and `yard-worker`'s on a lane host,
never `yard-lane`'s. It ends by saying whether the helper would accept this host,
and exits 1 if not. It restarts no service: each asks the gate (below) from its
next start.

It can be run again. It replaces the program and the units, but never an existing
config. It adds one thing to it: on Linux, each of
`yard-review-runner.service` and `yard-review-worker.service` whose unit is
installed on this host, and each enabled `yard-role-runner@<name>.service`
instance, when `services` does not name it. It keeps every other
key and the order of the services there, writes the file by a rename, prints what
it added and removes nothing; a second run changes nothing. It then says that it
kept the config and prints how it differs from the one it would write.

After enabling a role runner, run the installer again too: it adds the runner
and installs its gate. Deploys and rollbacks restart it with the other services;
its running role sessions continue. An unfinished install keeps it down at the
gate. `yard doctor` fails and names an account's missing or down runner, a
runner on a different build from `yardd`, or one absent from `services`. It says
when it cannot check a build or read the root-only helper config; run it with
access to that config to check the services list. Before going back to a build
that does not know the role `account` setting, remove that setting first.

So after adding the review services (INSTALL.md, section 12), run it again on
their host. The helper then stops and starts them with that host's other
services, and `yard deploy start` counts `worker:review` as one of its hosts
while it has a live token and review trust is on. `--without worker:review` leaves
it out. `--without <lane host>` leaves out that host only: where the review worker
runs on that machine, name both, or it does not come back on the new build and the
deploy is undone everywhere.

On macOS `/var` and `/etc` are the system's own links: the helper opens
`/private/var` and `/private/etc`, then refuses links in every remaining path
component.

The config is `/etc/yard-update.json`, root's, mode 0600. INSTALL.md, "The
update helper", shows the one the script writes for each kind of host. An unknown
or missing key refuses the config, and the message names it. After an edit,
`sudo /usr/local/sbin/yard-update --check` says whether the helper accepts it; run
the script again when the edit names another service, which needs the gate below.

| Key | Holds |
|---|---|
| `repo` | `owner/name`, the one repo builds come from |
| `request_uid` | The numeric uid (`id -u`) of `yard` on yardd's host, of `yard-worker` on a lane host |
| `platform` | `linux` (x86-64), `linux-arm64` (64-bit ARM Linux), or `macos` (arm64); a platform that does not match the host is refused |
| `binaries` | The folder that holds `yard` and `yardd` |
| `briefs` | The folder that holds the briefs. Its `*.md` files are replaced as a set: one the build does not have is removed |
| `services` | The systemd units, with `.service`, or launchd labels, in the order they start. They stop in reverse |
| `store`, `socket` | yardd's host only, both or neither: the paths of the store and of yardd's socket. `services` must then name `yardd.service`. The socket must be `yard`'s. Refused on macOS |
| `migrate_minutes` | Optional, default 15: the limit on copying and migrating the store, together |

Paths are absolute, with no `.`, `..` or link in them. The binaries and the
briefs folder and every folder above them must be root's and not writable by
group or others; some systems make `/usr/local` group-writable, and the helper
then refuses and names the key.

The helper, its config and its units are not in release artifacts, and the helper
never replaces them: run the script again from a newer checkout to update them.
All root-controlled parent directories must be root-owned and not writable by
group or others. The request directory must be owned by the configured account
and have mode 0700. The helper opens request files without following links,
requires a regular single-link file of that owner, limits the file to 64 KiB,
and removes it after reading, including on a rejected parse. Never log a request:
it contains a read-only GitHub token (contents, actions and checks read access).

## Fetch

Root's helper config may set `"source": "release"` to fetch a published release
from its configured `repo` without a token. `"source": "ci"` or an absent
`source` keeps the existing CI fetch. A release fetch request omits `token`:

```json
{"id":"deploy-42-1","action":"fetch","commit":"0123456789abcdef0123456789abcdef01234567"}
```

The helper finds exactly one published release whose tag resolves to that full
commit, downloads its platform archive and `SHA256SUMS` without credentials,
and verifies the sum before extracting the programs and briefs. Drafts,
ambiguous or missing releases and assets, network errors, rate limits, unsafe
redirects and oversized downloads are refused. Redirects are limited to HTTPS
on GitHub's download hosts. This config enables the helper only; `yard deploy`
does not yet pick or send release fetches.

For the CI source, the configured account writes `request/request.json` by rename, mode 0600:

```json
{"id":"deploy-42-1","action":"fetch","commit":"0123456789abcdef0123456789abcdef01234567","token":"github_pat_example"}
```

That starts the helper. launchd can miss a change while the helper is ending, so
on a Mac a requester whose id does not show up in `result.json` writes the request
again. The log is `journalctl -u yard-update` on Linux and
`/var/log/yard-update.log` on macOS. Root can also run
`sudo /usr/local/sbin/yard-update` by hand. No request can supply a
path, command, URL or download origin. Unknown, missing, duplicate and
action-inapplicable JSON fields are refused. Repeating the id in the last result
does not repeat work. A lock on the file `lock` serializes invocations.

For CI, the helper independently reads main's last 50 commits, all push runs at the
requested full hash, the commit's checks, the identity of the `yard` workflow,
and the selected run's artifact provenance. Every push run must have completed
successfully. Checks must be complete and successful, neutral or skipped, as in
`yard deploy pick`. GitHub API failures fail closed. The download's SHA-256 must
match GitHub's artifact digest. The token is sent only to the fixed GitHub API,
not to its signed download redirect. HTTP proxies from the environment are not
used, and redirects cannot downgrade to HTTP.

A checked CI archive contains exactly `yard`, `yardd` and `briefs/*.md`, matching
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

`verified.json` in a CI build records the full commit, run and artifact ids,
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

At boot, on Linux, `yard-update-boot.service` runs `yard-update --boot` before the
services start. It does the same with files only: it starts and stops nothing,
reads no request, and refuses while a service runs. On a Mac launchd orders no
jobs, so the job runs the helper without `--boot`, which stops and starts the
services itself.

An undo that fails is tried three times. After the third the helper stops all the
configured services, also those that did start. If the helper then exits with `the undo
did not finish`, mend what stops it (a full disk, a unit that will not start, a `yard --direct`
command that has the store open) and run it again. `reason` names it when it can.

### The gate

yardd, the worker and the runner run `yard-update --gate` each time they start
(`ExecStartPre=` in a drop-in on Linux, the plist's shell line on macOS):

| `state.json` | The service |
|---|---|
| None: nothing was ever installed | starts |
| No install in progress | starts, also when the helper's run failed, for example on a refused config |
| An install in progress, and the helper doing it runs and is starting the services | starts |
| An install in progress otherwise, also when its helper was killed | stays down |
| There, but cannot be read | stays down |

A service that stays down logs what failed and the command that retries it,
`sudo /usr/local/sbin/yard-update`. That run finishes the undo and starts the
services; one that finds nothing to undo and no request starts, on Linux, the
configured services that are down. The gate decides at a start only: it stops no
service that already runs, so after a helper was killed, run it again soon.

## Release producer and tests

From a checkout with the named commit and an authenticated `gh`, make and review
a candidate's draft and publish it (or discard it). Once it has passed its
checks, make the final release on the same commit and publish that. Supply the token from `yard gh-token`
through `GH_TOKEN` in the environment, not on a command line:

```sh
export GH_TOKEN="$(yard gh-token --repo owner/name)"
sh yard/deploy/release.sh <commit> v1.0.0-rc.1
sh yard/deploy/release.sh --publish v1.0.0-rc.1
# After the checks:
sh yard/deploy/release.sh <commit> v1.0.0
sh yard/deploy/release.sh --publish v1.0.0
# Or, instead of publishing a draft:
sh yard/deploy/release.sh --discard <tag>
```

The number must match the three `Cargo.toml` files, and the notes are
`yard/deploy/releases/<number>.md` at that commit (design/release.md, section 2).
A script adds a check record with `add_line` in `deploy/checks_record.py`; by
hand, from the repo root:

```sh
python3 -c 'import sys; sys.path.insert(0, "yard/deploy"); import checks_record as c; c.add_line("checks.jsonl", "<full commit>", "interview-ubuntu", "passed", {"ubuntu": "24.04"})'
```

The fields, the file the command reads (`--checks`) and the owner's yes are in
design/setup.md, section 1.

The producer checks the green push run, and for a candidate its artifact digests,
before making a draft. Publish checks its complete asset set against `SHA256SUMS`; discard never
removes a published release. These public releases are separate from the CI
files described below. Until the setup installer is built, no `install.sh` is
included; ARM is omitted if that commit has no ARM build.

The `yard` workflow publishes `yard-release-linux`, `yard-release-linux-arm64` and `yard-release-macos` only
on pushes to main, with 30-day retention. Linux builds x86-64 and ARM64 glibc on Ubuntu 22.04
and CI fails either if a binary needs a glibc symbol version above 2.35. macOS targets arm64. All build the
locked dependencies and package the same commit's binaries and briefs.
Release job failures make the push run non-green. Nothing is published on PRs.

The push run does not test on macOS; `check-macos` does, on a timer (INSTALL.md,
section 1). A `fetch` on a `macos` host also needs a passing `check-macos` run of
that commit (INSTALL.md says what counts). A Linux host's fetch does not wait for an unfinished
one; a failed one refuses every host's. `release.sh` needs the pass too. A
helper installed before this rule refuses every host's fetch while `check-macos`
is unfinished and asks nothing more of a Mac: copy the new `yard-update.py` to
each host by hand.

Run all the helper's test files from `yard/`, through a build slot:

```sh
yard slot run -- python3 -B -m unittest discover -s deploy -p 'test_*.py' -v
```

The tests use local fakes of GitHub, the services, yardd and the clock, and
temporary directories only, never real credentials, network, services or
installation paths. One set kills the helper before and after every change it
makes and runs it again: one whole build must be left, old or new. Owner checks use
synthetic `fstat` metadata where an unprivileged test cannot change a file's uid.
