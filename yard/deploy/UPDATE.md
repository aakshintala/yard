# Fetching checked yard builds

`yard-update.py` implements the **fetch-only** slice of the helper in
`docs/design/worker.md`, section 9a (the amended contract on
`design/chief-deploys`). It does not install anything, restart a service, change
manual installs, or replace itself. `install`, `previous`, `keep` and `undo` are
recognized and refused until the install/recovery slices implement them. Do not
wire this slice to a deploy controller or a boot/path watcher yet.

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

Write `/etc/yard-update.json` as root, mode 0600, with exactly these keys. Replace
`123` with the numeric uid of `yard` or `yard-worker` from `id -u`. Only root may
change this choice; the requester cannot select another repository or platform.
Use `linux` for x86-64 Linux, `macos` for arm64 macOS; other hosts are refused.

```json
{"repo":"owner/name","request_uid":123,"platform":"linux"}
```

The helper and its config are installed by hand and are not in release artifacts.
All root-controlled parent directories must be root-owned and not writable by
group or others. The request directory must be owned by the configured account
and have mode 0700. The helper opens request files without following links,
requires a regular single-link file of that owner, limits the file to 64 KiB,
and removes it after reading, including on a rejected parse. Never log a request:
it contains a read-only GitHub token (contents, actions and checks read access).

## One fetch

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
is the staging directory renamed to `builds/<commit>/`. Existing builds are not
followed or overwritten; fetch a commit once, then refer to its verified build.
A crash before publication can leave an unused `.fetch-*` directory, never a
partly published build. An operator may remove those directories while no helper
is running. A crash after publication but before the result is written leaves a
whole checked build; a retry with a different id refuses to overwrite it.

`verified.json` in the build records the full commit, run and artifact ids,
GitHub digest and fetch time for the later install slice's 24-hour check.
`result.json` is written atomically with mode 0644, outside the store, with the
contract's fields. Its outcome is `fetched` or `refused`; its reason contains no
request data or token. Root's `state.json`, if present, supplies `installed` as
the result's `running` commit; fetch never writes state. No state means a manual
install whose commit the helper does not yet know. A refused request or a
successful fetch leaves installed files, the store and all services untouched.
Host config validation and install/restart/recovery are not provided by this
fetch-only entry point.

## Release producer and tests

The `yard` workflow publishes `yard-release-linux` and `yard-release-macos` only
on pushes to main, with 30-day retention. Linux builds x86-64 glibc on Ubuntu 22.04
and CI fails it if a binary needs a glibc symbol version above 2.35. macOS targets arm64. Both build the
locked dependencies and package the same commit's binaries and briefs.
Release job failures make the push run non-green. Nothing is published on PRs.
The release workflow is owned by t-1351; this helper slice changes no workflow.

Run the entire helper test file from `yard/`, through a build slot:

```sh
yard slot run -- python3 -B -m unittest discover -s deploy -p 'test_*.py' -v
```

The tests use local GitHub fakes and temporary directories only, never real
credentials, network, services or installation paths. Owner checks use
synthetic `fstat` metadata where an unprivileged test cannot change a file's uid.
