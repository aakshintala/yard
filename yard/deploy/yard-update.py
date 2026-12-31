#!/usr/bin/python3 -I
"""Root's yard-update helper: fetch, install and undo a yard build (worker.md §9a).

The installed helper and config are provisioned by hand, never copied from a
downloaded build. All network origins, disk destinations and service names come
from root's config or constants, not requests.

One process does one request. An install or a `previous` is journaled in
state.json: each step is written there before it is done, so a later run can
undo whatever a stopped one left. Nothing is ever resumed forwards, except the
last step of an operation that had already ended. Whatever runs with an
operation unfinished ends that one first.

A request file starts it, and so does boot. `--gate` is what yardd, the worker
and the runner run before they start: it refuses while an operation is
unfinished. `--check` says whether the helper would accept this host.
"""

import contextlib
import fcntl
import hashlib
import io
import json
import os
from pathlib import PurePosixPath
import platform
import pwd
import re
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import tarfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

LIMIT = 512 * 1024 * 1024
WORKFLOW = ".github/workflows/yard.yml"
DAY = 24 * 60 * 60
ANSWER_SECONDS = 2 * 60
CONFIRM_SECONDS = 15 * 60
UP_SECONDS = 30
STABLE_SECONDS = 60
RESTORE_LOCK_SECONDS = 60
YARDD = "yardd.service"
REVIEW_SERVICES = {"yard-review-runner.service", "yard-review-worker.service"}
BINARIES = ("yard", "yardd")
BRIEF = r"[a-z0-9_-]+\.md"
# In the binaries and briefs folders, and beside the store: never a name yard reads.
PARTIAL = ".yard-update-"
RETRY = "sudo /usr/local/sbin/yard-update"
CLEAN_ENV = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": "/"}


class Refused(Exception):
    """An untrusted input failed a check; never include its contents in logs."""


def require(ok, reason):
    if not ok:
        raise Refused(reason)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON field")
        result[key] = value
    return result


def decode(data):
    try:
        return json.loads(data, object_pairs_hook=unique_object)
    except (ValueError, UnicodeError):
        raise Refused("invalid JSON") from None


def owned(info, uid, directory=False):
    require(info.st_uid in (uid if isinstance(uid, tuple) else (uid,)), "wrong owner")
    require((stat.S_ISDIR if directory else stat.S_ISREG)(info.st_mode),
            "not a plain directory" if directory else "not a plain file")
    require(info.st_mode & 0o022 == 0, "group or other writable")


def directory(name, parent=None, uid=0):
    fd = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                 dir_fd=parent)
    try:
        owned(os.fstat(fd), uid, directory=True)
        return fd
    except BaseException:
        os.close(fd)
        raise


def absolute_directory(path, uid=0):
    """Check every component, not just the final directory. No symlinks.

    `uid` is a tuple for the store's and the socket's folders, which belong to yard."""
    require(path.startswith("/"), "directory must be absolute")
    fd = directory("/")
    try:
        for part in PurePosixPath(path).parts[1:]:
            require(part not in (".", ".."), "invalid directory")
            child = directory(part, fd, uid)
            os.close(fd)
            fd = child
        return fd
    except BaseException:
        os.close(fd)
        raise


@contextlib.contextmanager
def opened(fd):
    try:
        yield fd
    finally:
        os.close(fd)


def open_file(parent, name, uid):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                 dir_fd=parent)
    try:
        info = os.fstat(fd)
        owned(info, uid)
        require(info.st_nlink == 1, "hard-linked file")
        return os.fdopen(fd, "rb")
    except BaseException:
        os.close(fd)
        raise


def remove(parent, name):
    with contextlib.suppress(FileNotFoundError):
        os.unlink(name, dir_fd=parent)


def copy_file(source, name, target, target_name, uid, mode=None, owner=None, tick=None):
    """Copy one plain file to a new, synced one, and return the source's stat.

    `tick` runs between chunks, for a caller with a time limit."""
    with open_file(source, name, uid) as data:
        info = os.fstat(data.fileno())
        remove(target, target_name)
        fd = os.open(target_name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     0o600, dir_fd=target)
        with os.fdopen(fd, "wb") as output:
            while True:
                if tick:
                    tick()
                chunk = data.read(1024 * 1024)
                if not chunk:
                    break
                output.write(chunk)
            output.flush()
            if owner:
                os.fchown(output.fileno(), *owner)
            os.fchmod(output.fileno(), info.st_mode & 0o777 if mode is None else mode)
            os.fsync(output.fileno())
    return info


def read_file(parent, name, uid, limit=65536):
    with open_file(parent, name, uid) as source:
        info = os.fstat(source.fileno())
        require(info.st_size <= limit, "file too large")
        data = source.read(limit + 1)
        require(len(data) <= limit, "file too large")
        return decode(data)


def config(parent):
    """Root's config. Every refusal names the key, never its value."""
    value = read_file(parent, "yard-update.json", 0)
    require(isinstance(value, dict), "helper config must be an object")
    needed = ("repo", "request_uid", "platform", "binaries", "briefs", "services")
    for key in value:
        require(key in needed + ("migrate_minutes", "store", "socket", "source"),
                f"unknown helper config key {ascii(key)}")
    require(value.get("source", "ci") in ("ci", "release"),
            "helper config key 'source' must be ci or release")
    for key in needed:
        require(key in value, f"missing helper config key '{key}'")
    for key, other in (("store", "socket"), ("socket", "store")):
        require(key in value or other not in value,
                f"missing helper config key '{key}': '{other}' needs it")
    require(isinstance(value["repo"], str) and
            re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", value["repo"]),
            "helper config key 'repo' must be owner/name")
    require(type(value["request_uid"]) is int and value["request_uid"] > 0,
            "helper config key 'request_uid' must be a uid other than root's")
    actual = {("Linux", "x86_64"): "linux", ("Linux", "aarch64"): "linux-arm64",
              ("Darwin", "arm64"): "macos"}.get(
        (platform.system(), platform.machine()))
    require(actual is not None and value["platform"] == actual,
            "helper config key 'platform' is not this host's")
    require(actual in ("linux", "linux-arm64") or "store" not in value,
            "helper config keys 'store' and 'socket' are refused on macOS: yardd's host is Linux")
    for key in ("binaries", "briefs", "store", "socket"):
        if key in value:
            path = value[key]
            require(isinstance(path, str) and re.fullmatch(r"(/[^/\0]+)+", path) and
                    not {".", ".."} & set(path.split("/")),
                    f"helper config key '{key}' must be an absolute path without . or ..")
    names = value["services"]
    pattern = (r"[A-Za-z0-9_][A-Za-z0-9_.@-]*" +
               (r"\.service" if actual in ("linux", "linux-arm64") else ""))
    require(isinstance(names, list) and names and
            all(isinstance(name, str) and re.fullmatch(pattern, name) for name in names) and
            len(set(names)) == len(names),
            "helper config key 'services' must list each service's name once")
    require("store" not in value or YARDD in names,
            f"helper config key 'services' must name {YARDD} on yardd's host")
    minutes = value.setdefault("migrate_minutes", 15)
    require(type(minutes) is int and minutes > 0,
            "helper config key 'migrate_minutes' must be a whole number of minutes")
    return value


def request(value, source="ci"):
    require(isinstance(value, dict), "request must be an object")
    action = value.get("action")
    fields = {"fetch": {"commit", "token"} if source == "ci" else {"commit"},
              "fetch_release": {"commit"}, "install": {"commit"},
              "previous": {"commit"}, "keep": set(), "undo": set()}
    require(isinstance(action, str) and action in fields, "unknown action")
    require(action != "fetch_release" or source == "release", "release source required")
    optional = {"review_left_out"} if action in ("install", "previous") else set()
    require(set(value) - optional == {"id", "action"} | fields[action], "wrong request fields")
    if "review_left_out" in value:
        require(value["review_left_out"] is True, "review_left_out must be true")
    require(isinstance(value["id"], str) and
            re.fullmatch(r"[A-Za-z0-9_-]{1,128}", value["id"]), "invalid request id")
    if "commit" in value:
        require(isinstance(value["commit"], str) and
                re.fullmatch(r"[0-9a-f]{40}", value["commit"]), "commit must be a full hash")
    if "token" in value:
        require(isinstance(value["token"], str) and
                re.fullmatch(r"[A-Za-z0-9_.-]+", value["token"]), "invalid token")
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class GitHub:
    """Fixed GitHub API; signed artifact redirects never receive the token."""

    def __init__(self, repo, token):
        self.base = "https://api.github.com/repos/" + repo
        self.token = token
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)

    def open(self, path):
        require(path.startswith("/") and not path.startswith("//"), "invalid API path")
        headers = {"Accept": "application/vnd.github+json",
                   "X-GitHub-Api-Version": "2022-11-28", "User-Agent": "yard-update"}
        if self.token is not None:
            headers["Authorization"] = "Bearer " + self.token
        return self.opener.open(urllib.request.Request(self.base + path, headers=headers), timeout=60)

    def get(self, path):
        with self.open(path) as response:
            data = response.read(16 * 1024 * 1024 + 1)
        require(len(data) <= 16 * 1024 * 1024, "GitHub response too large")
        return decode(data)

    def pages(self, path, key):
        result = []
        for page in range(1, 101):
            value = self.get(path + ("&" if "?" in path else "?") +
                             f"per_page=100&page={page}")
            result.extend(value[key])
            if len(result) >= value["total_count"]:
                return result
            require(bool(value[key]), "incomplete GitHub listing")
        raise Refused("GitHub listing too large")

    def release_pages(self, path):
        result = []
        for page in range(1, 101):
            items = self.get(path + ("&" if "?" in path else "?") + f"per_page=100&page={page}")
            require(isinstance(items, list), "invalid release listing")
            result.extend(items)
            if len(items) < 100:
                return result
        raise Refused("release listing too large")

    def release_asset(self, asset_id, limit):
        require(type(asset_id) is int and asset_id > 0, "invalid release asset")
        require(self.token is None, "release fetch refuses tokens")
        path = f"/releases/assets/{asset_id}"
        req = urllib.request.Request(self.base + path, headers={
            "Accept": "application/octet-stream", "User-Agent": "yard-update",
            "X-GitHub-Api-Version": "2022-11-28"})
        try:
            response = self.opener.open(req, timeout=60)
        except urllib.error.HTTPError as error:
            try:
                require(error.code == 302, "release asset download refused")
                url = error.headers.get("Location", "")
            finally:
                error.close()
            parsed = urllib.parse.urlsplit(url)
            require(parsed.scheme == "https" and parsed.hostname in
                    ("github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com")
                    and parsed.port in (None, 443) and not parsed.username and not parsed.password,
                    "unsafe release download redirect")
            response = self.opener.open(url, timeout=60)
        with response:
            data = response.read(limit + 1)
        require(len(data) <= limit, "release asset too large")
        return data

    def download(self, artifact_id):
        try:
            response = self.open(f"/actions/artifacts/{artifact_id}/zip")
        except urllib.error.HTTPError as error:
            try:
                require(error.code == 302, "artifact download refused")
                url = error.headers.get("Location", "")
            finally:
                error.close()
            parsed = urllib.parse.urlsplit(url)
            require(parsed.scheme == "https" and parsed.hostname and
                    not parsed.username and not parsed.password, "unsafe download redirect")
            # The URL is GitHub's signed download URL, never a request field.
            # No Authorization header and no further redirects.
            response = self.opener.open(url, timeout=60)
        with response:
            data = response.read(LIMIT + 1)
        require(len(data) <= LIMIT, "artifact too large")
        return data


def mac_verdict(runs):
    """scripts/mac_check.py's `verdict`; this helper is installed alone."""
    newest = {}
    for run in runs:
        if run["name"] == "check-macos" and run["conclusion"] != "skipped":
            suite = run["check_suite"]["id"]
            if suite not in newest or run["id"] > newest[suite]["id"]:
                newest[suite] = run
    ended = [run["conclusion"] for run in newest.values()]
    if any(end not in (None, "success", "neutral") for end in ended):
        return False
    return True if "success" in ended else None


def verified_download(github, commit, target):
    commits = github.get("/commits?sha=main&per_page=50")
    require(commit in [item["sha"] for item in commits[:50]], "commit not among main's last 50")
    runs = github.pages(f"/actions/runs?branch=main&event=push&head_sha={commit}", "workflow_runs")
    require(bool(runs), "no push runs")
    require(all(run["head_sha"] == commit and run["head_branch"] == "main" and
                run["event"] == "push" and run["status"] == "completed" and
                run["conclusion"] == "success" for run in runs), "commit not green")
    full = [run for run in runs if run["name"] == "yard" and run["path"] == WORKFLOW]
    require(bool(full), "no successful yard workflow")
    checks = github.pages(f"/commits/{commit}/check-runs?filter=latest", "check_runs")
    statuses = github.pages(f"/commits/{commit}/status", "statuses")
    # The timed Mac tests (yard-macos.yml) need not have finished, except for
    # a Mac, which needs check-macos passed. A failed one refuses every host.
    # A later run that skipped the tests must not hide it, so every run is read.
    mac = mac_verdict(github.pages(
        f"/commits/{commit}/check-runs?check_name=check-macos&filter=all", "check_runs"))
    passing = ("success", "neutral", "skipped")
    require(bool(checks or statuses) and mac is not False and all(
            check["conclusion"] in passing if check["status"] == "completed"
            else check.get("name") == "check-macos-due"
            for check in checks if check.get("name") != "check-macos") and
            all(status["state"] == "success" for status in statuses), "checks not green")
    require(target != "macos" or mac is True,
            "check-macos has not passed on this commit: `gh workflow run yard-macos.yml "
            "--ref main` starts it on main's newest commit")
    run = max(full, key=lambda item: item["id"])
    workflow = github.get(f'/actions/workflows/{run["workflow_id"]}')
    require(workflow["name"] == "yard" and workflow["path"] == WORKFLOW,
            "wrong workflow")
    artifacts = github.pages(f'/actions/runs/{run["id"]}/artifacts', "artifacts")
    artifacts = [a for a in artifacts if a["name"] == "yard-release-" + target]
    require(len(artifacts) == 1, "missing or ambiguous release artifact")
    artifact = artifacts[0]
    provenance = artifact["workflow_run"]
    require(not artifact["expired"] and provenance["id"] == run["id"] and
            provenance["head_sha"] == commit and provenance["head_branch"] == "main" and
            provenance["repository_id"] == run["repository"]["id"] and
            provenance["head_repository_id"] == run["repository"]["id"],
            "wrong artifact provenance")
    require(type(artifact["id"]) is int and artifact["id"] > 0, "invalid artifact id")
    digest = artifact.get("digest", "")
    require(isinstance(digest, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", digest),
            "missing artifact digest")
    data = github.download(artifact["id"])
    require("sha256:" + hashlib.sha256(data).hexdigest() == digest, "artifact digest mismatch")
    return data, {"commit": commit, "run": run["id"], "artifact": artifact["id"],
                  "digest": digest, "fetched_at": int(time.time())}


def verified_release(github, commit, target):
    """Find a published release whose tag resolves to the requested commit."""
    mac = mac_verdict(github.pages(
        f"/commits/{commit}/check-runs?check_name=check-macos&filter=all", "check_runs"))
    require(mac is not False, "check-macos failed on this commit")
    require(target != "macos" or mac is True, "check-macos has not passed on this commit")
    matches = []
    for release in github.release_pages("/releases"):
        if release.get("draft") is not False:
            continue
        tag = release.get("tag_name")
        require(isinstance(tag, str) and 0 < len(tag) <= 255, "invalid release tag")
        resolved = github.get("/commits/" + urllib.parse.quote(tag, safe=""))
        if resolved.get("sha") == commit:
            matches.append(release)
    require(len(matches) == 1, "missing or ambiguous published release")
    release = matches[0]
    release_id = release["id"]
    require(type(release_id) is int and release_id > 0, "invalid release id")
    assets = github.release_pages(f"/releases/{release_id}/assets")
    name = {"linux": "yard-linux-x86_64.tar.gz", "linux-arm64": "yard-linux-aarch64.tar.gz",
            "macos": "yard-macos-arm64.tar.gz"}[target]
    def asset(wanted):
        found = [item for item in assets if item.get("name") == wanted]
        require(len(found) == 1, "missing or ambiguous release asset")
        return found[0]["id"]
    sums = github.release_asset(asset("SHA256SUMS"), 1024 * 1024)
    try:
        lines = sums.decode("ascii").splitlines()
    except UnicodeError:
        raise Refused("invalid release checksums") from None
    entries = [line for line in lines if line.endswith("  " + name)]
    require(len(entries) == 1 and re.fullmatch(r"[0-9a-f]{64}  " + re.escape(name), entries[0]),
            "missing or ambiguous release checksum")
    data = github.release_asset(asset(name), LIMIT)
    digest = hashlib.sha256(data).hexdigest()
    require(digest == entries[0][:64], "release checksum mismatch")
    return data, {"commit": commit, "release": release_id, "digest": "sha256:" + digest,
                  "fetched_at": int(time.time())}


def unpack_release(data, destination, commit):
    """Check the whole release archive, staging only the programs and briefs."""
    seen, total = set(), 0
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for entry in archive:
            name = entry.name
            parts = PurePosixPath(name).parts
            require(name not in seen and not name.startswith("/") and
                    all(part not in (".", "..") for part in parts) and
                    str(PurePosixPath(name)) == name, "unsafe archive path")
            seen.add(name)
            require(entry.isfile(), "archive contains a link or special file")
            total += entry.size
            require(total <= 1024 * 1024 * 1024, "expanded release too large")
            allowed = name in BINARIES or (len(parts) == 2 and parts[0] == "briefs" and
                                          re.fullmatch(BRIEF, parts[1]))
            if allowed:
                path = os.path.join(destination, *parts)
                os.makedirs(os.path.dirname(path), mode=0o755, exist_ok=True)
                with archive.extractfile(entry) as source, open(path, "xb") as output:
                    shutil.copyfileobj(source, output)
                os.chmod(path, 0o755 if name in BINARIES else 0o644)
    require(set(BINARIES) <= seen and any(re.fullmatch(r"briefs/" + BRIEF, n) for n in seen),
            "incomplete release")
    require(stamp(os.path.join(destination, "yard")) == commit[:12], "wrong binary version")


def unpack(data, destination, commit):
    """Extract regular allowlisted files ourselves; never ZipFile.extractall."""
    seen = set()
    total = 0
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for entry in archive.infolist():
            name = entry.filename
            parts = PurePosixPath(name).parts
            require(name not in seen and not name.startswith("/") and
                    all(part not in (".", "..") for part in parts) and
                    str(PurePosixPath(name)) == name.rstrip("/"), "unsafe archive path")
            seen.add(name)
            mode = entry.external_attr >> 16
            require(stat.S_IFMT(mode) in (0, stat.S_IFREG, stat.S_IFDIR),
                    "archive contains a link or special file")
            allowed = name in ("yard", "yardd") or (
                len(parts) == 2 and parts[0] == "briefs" and
                re.fullmatch(BRIEF, parts[1]))
            if entry.is_dir():
                require(name == "briefs/", "unexpected archive directory")
                continue
            require(allowed, "unexpected archive file")
            total += entry.file_size
            require(total <= 1024 * 1024 * 1024, "expanded artifact too large")
            path = os.path.join(destination, *parts)
            os.makedirs(os.path.dirname(path), mode=0o755, exist_ok=True)
            with archive.open(entry) as source, open(path, "xb") as output:
                shutil.copyfileobj(source, output)
            os.chmod(path, 0o755 if name in ("yard", "yardd") else 0o644)
    require({"yard", "yardd"} <= seen and
            any(name.startswith("briefs/") and name.endswith(".md") for name in seen),
            "incomplete release")
    require(stamp(os.path.join(destination, "yard")) == commit[:12], "wrong binary version")


def stamp(path):
    """The commit, 12 digits, that a `yard` binary says it was built from."""
    version = subprocess.run([path, "--version"], check=True, capture_output=True,
                             stdin=subprocess.DEVNULL, timeout=300, cwd="/", env=CLEAN_ENV)
    match = re.fullmatch(rb"yard [0-9]+\.[0-9]+\.[0-9]+\+([0-9a-f]{12})\n", version.stdout)
    return match.group(1).decode() if match else None


def recent(build, commit, uid, now, source=None):
    """Whether this helper fetched the build in the last 24 hours from source."""
    metadata = read_file(build, "verified.json", uid)
    require(metadata["commit"] == commit, "staged build is another commit's")
    same_source = source is None or ("release" in metadata) == (source == "release")
    return same_source and 0 <= now - metadata["fetched_at"] <= DAY


def open_socket(path, uid):
    """An O_PATH descriptor of yardd's socket itself, or None when there is none.
    Its folder is yard's or root's; a link anywhere in the path is refused."""
    path = PurePosixPath(path)
    try:
        with opened(absolute_directory(str(path.parent), (0, uid))) as parent:
            fd = os.open(path.name, os.O_PATH | os.O_NOFOLLOW, dir_fd=parent)
    except FileNotFoundError:
        return None
    except (OSError, Refused):
        raise Refused("the folder of helper config key 'socket' is a link, or "
                      "writable by others than yard") from None
    info = os.fstat(fd)
    if not stat.S_ISSOCK(info.st_mode) or info.st_uid != uid:
        os.close(fd)
        raise Refused("helper config key 'socket' names a link, or no socket of yard's")
    return fd


def ask_build(path, uid):
    """The build the yardd on this socket runs, or None when it does not answer."""
    end = time.monotonic() + 2
    data = b""
    fd = open_socket(path, uid)
    if fd is None:
        return None
    try:
        with opened(fd), socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
            peer.settimeout(2)
            # The very socket checked above, whatever the path names by now.
            # Only yardd's host asks, and that is Linux.
            peer.connect(f"/proc/self/fd/{fd}")
            peer.sendall(b'{"build":true}\n')
            while b"\n" not in data and len(data) < 4096 and time.monotonic() < end:
                chunk = peer.recv(4096)
                if not chunk:
                    break
                data += chunk
        return json.loads(data)["build"]
    except (OSError, ValueError, KeyError, TypeError):
        return None


class Services:
    """The host's service manager: systemd on Linux, launchd on macOS."""

    def __init__(self, target):
        self.macos = target == "macos"

    def call(self, *command, check=True):
        return subprocess.run(command, check=check, capture_output=True, timeout=180,
                              stdin=subprocess.DEVNULL, cwd="/", env=CLEAN_ENV)

    def pid(self, name):
        """The running service's process, or None: stopped, failed or restarting."""
        if self.macos:
            shown = self.call("launchctl", "print", "system/" + name, check=False)
            match = re.search(rb"^\s*pid = ([0-9]+)$", shown.stdout, re.MULTILINE)
            return int(match.group(1)) if match and shown.returncode == 0 else None
        shown = self.call("systemctl", "show", "-p", "ActiveState", "-p", "MainPID", "--", name)
        fields = dict(line.split(b"=", 1) for line in shown.stdout.splitlines() if b"=" in line)
        pid = int(fields.get(b"MainPID", 0))
        return pid if fields.get(b"ActiveState") == b"active" and pid else None

    def loaded(self, name):
        return self.call("launchctl", "print", "system/" + name, check=False).returncode == 0

    def stop(self, name):
        if not self.macos:
            self.call("systemctl", "stop", "--", name)
            return
        # KeepAlive would restart a killed daemon, so it is unloaded. bootout can
        # return before the process has gone.
        if self.loaded(name):
            self.call("launchctl", "bootout", "system/" + name, check=False)
        for _ in range(60):
            if not self.loaded(name):
                return
            time.sleep(1)
        raise Refused("a service did not stop")

    def start(self, name):
        if not self.macos:
            # A unit that hit its start limit refuses a start until this.
            self.call("systemctl", "reset-failed", "--", name, check=False)
            self.call("systemctl", "start", "--", name)
            return
        for _ in range(5):
            if self.loaded(name):
                return
            # Refused for a moment after a bootout.
            self.call("launchctl", "bootstrap", "system",
                      f"/Library/LaunchDaemons/{name}.plist", check=False)
            if self.loaded(name):
                return
            time.sleep(1)
        raise Refused("a service did not start")


# What a step can fail with. Never BaseException: a killed helper undoes nothing
# itself, and the next run does.
FAILURES = (Refused, OSError, KeyError, TypeError, ValueError, zipfile.BadZipFile, tarfile.TarError,
            subprocess.SubprocessError)


def why(error, otherwise):
    # Neither exception text, response bodies nor tokens reach a log.
    return str(error) if isinstance(error, Refused) else otherwise


def boot_id():
    """This boot's own id, another after each start of the host."""
    if sys.platform == "darwin":
        value = subprocess.run(["sysctl", "-n", "kern.bootsessionuuid"], check=True,
                               capture_output=True, stdin=subprocess.DEVNULL, timeout=30,
                               cwd="/", env=CLEAN_ENV).stdout.decode().strip()
    else:
        with open("/proc/sys/kernel/random/boot_id") as source:
            value = source.read().strip()
    require(bool(value), "this boot has no id")
    return value


def process(pid):
    """A living process, named so that no other is ever taken for it: a pid is
    used again, within a boot and after it. Refuses when none has the pid. Any
    user may ask this of root's processes."""
    if sys.platform == "darwin":
        # UTC: the same process must read the same when the clocks change.
        shown = subprocess.run(["ps", "-o", "state=", "-o", "lstart=", "-p", str(int(pid))],
                               check=False, capture_output=True, stdin=subprocess.DEVNULL,
                               timeout=30, cwd="/", env=dict(CLEAN_ENV, TZ="UTC")
                               ).stdout.decode()
        state, _, started = " ".join(shown.split()).partition(" ")
    else:
        try:
            with open(f"/proc/{int(pid)}/stat") as source:
                # The program's name, in brackets, may hold spaces and brackets.
                fields = source.read().rpartition(")")[2].split()
        except (FileNotFoundError, ProcessLookupError):
            fields = []
        state, started = (fields[0], fields[19]) if len(fields) > 19 else ("", "")
    # A killed process that its parent has not collected yet still has its pid.
    require(bool(started) and state[0] not in "ZX", "no such process")
    return {"boot": boot_id(), "pid": pid, "started": started}


def open_lock(root, uid, flags=0):
    lock = os.open("lock", os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK | flags, 0o600,
                   dir_fd=root)
    try:
        owned(os.fstat(lock), uid)
    except BaseException:
        os.close(lock)
        raise
    return lock


def read_state(root, uid):
    try:
        state = read_file(root, "state.json", uid)
    except FileNotFoundError:
        state = {}
    require(isinstance(state, dict) and
            isinstance(state.get("operation"), (dict, type(None))),
            "state.json is not an object, or its operation is not")
    # `slot` is the saved-<n> folder that holds the previous build. An
    # operation saves the running build in the other one, so until it ends
    # both the running and the previous build are whole.
    return {key: state.get(key) for key in ("installed", "previous", "slot", "operation")}


def gate(path, uid=0):
    """Whether a service may start (D-1358-1); refuses when it may not.

    It reads state.json only, so a refused config stops no service, and takes no
    lock, so the helper can start services through it: the helper names its own
    process in the operation while it lets them start, and they do only as long
    as that process lives. On a Mac this runs as the service's own user, who
    could not open the lock to see whether a helper holds it."""
    try:
        with opened(absolute_directory(path)) as root:
            operation = read_state(root, uid)["operation"]
    except FileNotFoundError:
        return  # No helper directory: nothing was ever installed.
    except FAILURES as error:
        raise Refused(f"{path}/state.json cannot be read "
                      f"({why(error, 'a link, or not readable')}), so an install may be "
                      f"unfinished and this service stays down. Mend it, then run: {RETRY}"
                      ) from None
    # `keeping` is an install that is decided: the build is whole and only its
    # leftovers are still to be removed.
    if not operation or operation.get("step") == "keeping":
        return
    left = "it is unfinished"
    with contextlib.suppress(*FAILURES):
        if process(operation["services"]["pid"]) == operation["services"]:
            return
    with contextlib.suppress(*FAILURES):
        left = operation.get("failed") or f"it stopped at step {operation['step']}"
    raise Refused(f"an install is neither finished nor undone ({left}), so this service "
                  f"stays down. To undo it and start the services, run: {RETRY}")


class Helper:
    def __init__(self, root, settings, uid=0, services=None, clock=time, ask=ask_build):
        owned(os.fstat(root), uid, directory=True)
        self.root, self.settings, self.uid = root, settings, uid
        self.services = services or Services(settings["platform"])
        self.clock, self.ask = clock, ask
        self.yardd_host = "store" in settings
        self.boot = False
        self.state = None

    def atomic(self, name, value, mode):
        temporary = name + ".partial"
        # Under the exclusively locked, root-owned directory. O_EXCL refuses
        # any leftover link; a previous partial is never followed.
        remove(self.root, temporary)
        fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     mode, dir_fd=self.root)
        with os.fdopen(fd, "w") as output:
            json.dump(value, output)
            output.flush()
            os.fsync(output.fileno())
        os.rename(temporary, name, src_dir_fd=self.root, dst_dir_fd=self.root)
        os.fsync(self.root)

    # The journal.

    def load(self):
        return read_state(self.root, self.uid)

    def save(self):
        # Readable by all: on a Mac the gate runs as each service's own user.
        self.atomic("state.json", self.state, 0o644)

    def step(self, name, **fields):
        self.state["operation"].update(fields, step=name)
        self.save()

    def result(self, value, outcome, reason, running, operation=None):
        # Only a validated request reaches here, or None for one that was not.
        value, operation = value or {}, operation or {}
        self.atomic("result.json", {"id": value.get("id"), "action": value.get("action"),
                    "commit": value.get("commit"), "outcome": outcome, "reason": reason,
                    "running": running, "from": operation.get("from"),
                    "to": operation.get("to")}, 0o644)

    def take(self, request_dir):
        """The waiting request, checked and deleted, or None when there is none
        or it is the one the last result answers."""
        require(stat.S_IMODE(os.fstat(request_dir).st_mode) == 0o700,
                "request directory must be mode 0700")
        try:
            value = read_file(request_dir, "request.json", self.settings["request_uid"])
        except FileNotFoundError:
            return None
        finally:
            remove(request_dir, "request.json")
        value = request(value, self.settings.get("source", "ci"))
        require(value["action"] != "fetch_release" or self.settings["repo"].lower() == "aakshintala/yard",
                "release source must name Yard's public repo")
        try:
            last = read_file(self.root, "result.json", self.uid)
        except FileNotFoundError:
            last = {}
        return None if last.get("id") == value["id"] else value

    def requests(self):
        return directory("request", self.root, self.settings["request_uid"])

    def run(self, github_factory=GitHub, boot=False):
        """Do the waiting request, or end an operation a stopped helper left.

        `boot` is a run ordered before the services: it repairs files and starts
        and stops nothing, since the service manager is about to."""
        with self.locked():
            # Saved builds and the store copy are named relative to the root.
            os.fchdir(self.root)
            self.boot = boot
            try:
                self.state = self.load()
            except FAILURES as error:
                reason = f"state.json cannot be read ({why(error, 'a link, or not readable')})"
                self.refuse(reason)
                raise Refused(reason) from None
            self.work(github_factory)

    @contextlib.contextmanager
    def locked(self):
        """One helper at a time. The lock file is in root's directory and only
        root can open it. A lock on the directory itself could be taken, and the
        helper stopped for good, by any user who can read it."""
        with opened(open_lock(self.root, self.uid, os.O_CREAT)) as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield

    def refuse(self, reason):
        """Answer a waiting request with why no request can be done, under the
        lock. Left there it would start the helper again and again."""
        if self.boot:
            return
        state = self.state or {}
        operation = state.get("operation")
        with contextlib.suppress(*FAILURES), opened(self.requests()) as request_dir:
            waits = "request.json" in os.listdir(request_dir)
            value = None
            with contextlib.suppress(*FAILURES):
                value = self.take(request_dir)
                waits = value is not None
            if waits:
                self.result(value, "refused", reason,
                            None if operation else state.get("installed"), operation)

    def work(self, github_factory):
        if self.state["operation"]:
            self.recover()
            return
        if self.boot:
            return
        value = None
        with opened(self.requests()) as request_dir:
            if self.settings["platform"] in ("linux", "linux-arm64") and \
                    "request.json" not in os.listdir(request_dir):
                self.start_down()
                return
            try:
                value = self.take(request_dir)
                if value is None:
                    return
                require(value["action"] not in ("keep", "undo"), "nothing to keep or undo")
                if value["action"] in ("fetch", "fetch_release"):
                    self.fetch(value, github_factory)
                    self.result(value, "fetched", "", self.state["installed"])
                    return
                started = self.begin(value)
            except FAILURES as error:
                self.result(value, "refused",
                            why(error, "request failed validation or staging"),
                            self.state["installed"])
                return
        if started:
            self.change()

    def fetch(self, value, github_factory):
        commit = value["commit"]
        source = self.settings.get("source", "ci")
        github = github_factory(self.settings["repo"], value.get("token"))
        self.name_installed(github)
        if source == "release":
            data, metadata = verified_release(github, commit, self.settings["platform"])
        else:
            data, metadata = verified_download(github, commit, self.settings["platform"])
        with opened(directory("builds", self.root, self.uid)) as builds:
            try:
                # An absolute path is needed for exec; fchdir also avoids resolving
                # the root prefix again. The helper is single-threaded/one-shot.
                os.fchdir(builds)
                with tempfile.TemporaryDirectory(prefix=".fetch-", dir=".") as staging:
                    if source == "release":
                        unpack_release(data, os.path.abspath(staging), commit)
                    else:
                        unpack(data, os.path.abspath(staging), commit)
                    with open(os.path.join(staging, "verified.json"), "x") as output:
                        json.dump(metadata, output)
                    # Never traverse or trust an existing build, including a
                    # symlink. A recent build of this same source is kept; an
                    # older build or one from another source is replaced.
                    stale = ".stale-" + commit
                    shutil.rmtree(stale, ignore_errors=True)
                    if os.path.lexists(commit):
                        with opened(directory(commit, builds, self.uid)) as build:
                            require(not recent(build, commit, self.uid, time.time(), source),
                                    "build already staged")
                        os.rename(commit, stale)
                    for base, _, files in os.walk(staging):
                        for name in files:
                            with open(os.path.join(base, name), "rb") as source:
                                os.fsync(source.fileno())
                        with opened(os.open(base, os.O_RDONLY | os.O_DIRECTORY)) as fd:
                            os.fsync(fd)
                    # yardd, as its own user, runs the new build's config check.
                    os.chmod(staging, 0o755)
                    os.rename(staging, commit)
                    os.fsync(builds)
                    shutil.rmtree(stale, ignore_errors=True)
            finally:
                os.fchdir(self.root)

    def name_installed(self, github):
        """A build installed by hand says only 12 digits of its commit, and
        going back to it takes all 40. This fetch can ask GitHub for them.
        yardd's host refuses the fetch when it cannot, before anything changed:
        its workers are sent back by that name."""
        try:
            running = stamp(f"{self.settings['binaries']}/yard")
            known = self.state["installed"]
            if known is not None and running is not None and known[:12] == running:
                return
            require(running is not None, "the installed yard names no commit")
            commit = github.get(f"/commits/{running}")["sha"]
            require(re.fullmatch(r"[0-9a-f]{40}", commit) and commit.startswith(running),
                    "not the commit of the installed build")
            self.state["installed"] = commit
            self.save()
        except FAILURES:
            if self.yardd_host:
                self.state["installed"] = None
                raise Refused("could not record the full commit of the installed build, "
                              "which a rollback needs") from None

    # A build's files: yard, yardd and briefs/*.md. A source is builds/<commit>
    # or saved-<n>.

    def folder(self, key):
        try:
            return absolute_directory(self.settings[key])
        except (OSError, Refused):
            raise Refused(f"the folder of helper config key '{key}' is missing, "
                          "a link, or writable by others than root") from None

    def saved(self, slot):
        return directory(f"saved-{slot}", self.root, self.uid)

    def binaries_in(self, source):
        """yard, and yardd unless this is the saved build of a lane host that
        was set up by hand without one."""
        names = [name for name in BINARIES if name in os.listdir(source)]
        require("yard" in names and ("yardd" in names or not self.yardd_host),
                "a stored build is not whole")
        return names

    @staticmethod
    def briefs_in(parent):
        return sorted(name for name in os.listdir(parent) if re.fullmatch(BRIEF, name))

    def save_running(self, slot):
        """Copy the installed files, whatever put them there, to saved-<slot>."""
        name = f"saved-{slot}"
        with contextlib.suppress(FileNotFoundError):
            shutil.rmtree(name)
        os.mkdir(name, 0o755)
        os.mkdir(name + "/briefs", 0o755)
        with opened(self.saved(slot)) as target, \
             opened(directory("briefs", target, self.uid)) as target_briefs:
            with opened(self.folder("binaries")) as binaries:
                copy_file(binaries, "yard", target, "yard", self.uid, 0o755)
                # A lane host set up by hand has no yardd.
                with contextlib.suppress(FileNotFoundError):
                    copy_file(binaries, "yardd", target, "yardd", self.uid, 0o755)
            with opened(self.folder("briefs")) as briefs:
                for brief in self.briefs_in(briefs):
                    copy_file(briefs, brief, target_briefs, brief, self.uid, 0o644)
            os.fsync(target_briefs)
            os.fsync(target)
        os.fsync(self.root)

    def stage(self, source, commit):
        """Put the new binaries beside the old and run yard once: macOS can hold
        a new file's first run for minutes, and the old build still runs now."""
        with opened(self.folder("binaries")) as binaries:
            for name in self.binaries_in(source):
                copy_file(source, name, binaries, PARTIAL + name, self.uid, 0o755)
        require(stamp(f"{self.settings['binaries']}/{PARTIAL}yard") == commit[:12],
                "wrong binary version")

    def put(self, source, staged):
        """Make the installed files the source's, each one by rename."""
        with opened(self.folder("binaries")) as binaries:
            names = self.binaries_in(source)
            for name in names:
                if not staged:
                    copy_file(source, name, binaries, PARTIAL + name, self.uid, 0o755)
                os.rename(PARTIAL + name, name, src_dir_fd=binaries, dst_dir_fd=binaries)
            if "yardd" not in names:
                remove(binaries, "yardd")
            os.fsync(binaries)
        with opened(self.folder("briefs")) as briefs, \
             opened(directory("briefs", source, self.uid)) as wanted:
            names = self.briefs_in(wanted)
            for name in names:
                copy_file(wanted, name, briefs, PARTIAL + "brief", self.uid, 0o644)
                os.rename(PARTIAL + "brief", name, src_dir_fd=briefs, dst_dir_fd=briefs)
            for name in set(self.briefs_in(briefs)) - set(names):
                remove(briefs, name)
            os.fsync(briefs)

    def clean(self):
        with opened(self.folder("binaries")) as binaries:
            for name in BINARIES:
                remove(binaries, PARTIAL + name)
        with opened(self.folder("briefs")) as briefs:
            remove(briefs, PARTIAL + "brief")

    # The store. Its folder is yard's, so every name in it is opened from a
    # checked folder and never through a link.

    def store(self):
        path = PurePosixPath(self.settings["store"])
        return (absolute_directory(str(path.parent), (0, self.settings["request_uid"])),
                path.name)

    def lock_store(self, parent, name, seconds):
        """The exclusive lock yardd holds while it runs, so that no `--direct`
        command has the store open. None when nothing ever made its file."""
        try:
            lock = open_file(parent, name + ".lock", self.settings["request_uid"])
        except FileNotFoundError:
            return None
        end = self.clock.monotonic() + seconds
        while True:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return lock
            except BlockingIOError:
                if self.clock.monotonic() >= end:
                    lock.close()
                    raise Refused("the store is in use") from None
                self.clock.sleep(1)

    def drop_store_copy(self):
        with contextlib.suppress(FileNotFoundError):
            shutil.rmtree("store-copy")

    def copy_store(self):
        """Copy the stopped yardd's store and return the seconds left for the
        new one's migration, which shares this limit."""
        limit = self.settings["migrate_minutes"] * 60
        began = self.clock.monotonic()

        def left():
            seconds = limit - (self.clock.monotonic() - began)
            require(seconds > 0, "copying the store passed migrate_minutes")
            return seconds

        self.drop_store_copy()
        os.mkdir("store-copy", 0o700)
        parent, name = self.store()
        with opened(parent), opened(directory("store-copy", self.root, self.uid)) as target:
            lock = self.lock_store(parent, name, limit)
            try:
                uid = self.settings["request_uid"]
                info = copy_file(parent, name, target, "db", uid, 0o600, tick=left)
                with contextlib.suppress(FileNotFoundError):
                    copy_file(parent, name + "-wal", target, "db-wal", uid, 0o600, tick=left)
                os.fsync(target)
            finally:
                if lock:
                    lock.close()
        os.fsync(self.root)
        self.state["operation"]["store"] = {"gid": info.st_gid,
                                            "mode": stat.S_IMODE(info.st_mode)}
        return left()

    def restore_store(self, kept):
        parent, name = self.store()
        with opened(parent), opened(directory("store-copy", self.root, self.uid)) as source:
            # Never beside a `--direct` command that has the store open: its writes
            # would be lost, or go into the restored store's log.
            lock = self.lock_store(parent, name, RESTORE_LOCK_SECONDS)
            try:
                owner = (self.settings["request_uid"], kept["gid"])
                # The new store's log must not be read into the old store, so it
                # goes first. A stop in between is undone again from the copy.
                copy_file(source, "db", parent, PARTIAL + "db", self.uid, kept["mode"], owner)
                for suffix in ("-wal", "-shm"):
                    remove(parent, name + suffix)
                os.rename(PARTIAL + "db", name, src_dir_fd=parent, dst_dir_fd=parent)
                with contextlib.suppress(FileNotFoundError):
                    copy_file(source, "db-wal", parent, PARTIAL + "wal", self.uid,
                              kept["mode"], owner)
                    os.rename(PARTIAL + "wal", name + "-wal",
                              src_dir_fd=parent, dst_dir_fd=parent)
                os.fsync(parent)
            finally:
                if lock:
                    lock.close()

    def drop_marker(self):
        parent, _ = self.store()
        with opened(parent):
            remove(parent, "migrating")

    def migrating(self):
        """yardd's marker is there and yardd runs: one that stopped or failed
        may leave the marker behind. Its content is never read."""
        parent, _ = self.store()
        with opened(parent):
            try:
                os.stat("migrating", dir_fd=parent, follow_symlinks=False)
            except FileNotFoundError:
                return False
        return self.services.pid(YARDD) is not None

    # Services and their health.

    def stop_services(self, ignored=()):
        failed = set()
        if not self.boot:
            for name in reversed(self.settings["services"]):
                try:
                    self.services.stop(name)
                except FAILURES:
                    if name not in ignored:
                        raise
                    failed.add(name)
        return failed

    def stop_all(self):
        """After a failed undo: one that will not stop must not keep the others up."""
        if not self.boot:
            for name in reversed(self.settings["services"]):
                with contextlib.suppress(*FAILURES):
                    self.services.stop(name)

    def start_services(self, names=None, ignored=()):
        if self.boot:
            return
        failed = None
        # One that fails must not keep the others down.
        for name in self.settings["services"] if names is None else names:
            try:
                self.services.start(name)
            except FAILURES as error:
                if name not in ignored and name not in self.already_down():
                    failed = error
        if failed:
            raise Refused("a service did not start") from None

    def already_down(self):
        return (self.state.get("operation") or {}).get("down", [])

    def start_down(self):
        """A run by hand with nothing to do: start what the gate kept down, after
        state.json was mended. systemd tries yardd and the runner again, but not
        the worker, whose start failed with the runner's. launchd tries all."""
        self.start_services([name for name in self.settings["services"]
                             if self.services.pid(name) is None])

    def start_yardd(self, commit, migrate_left, ignored=()):
        """Start the services in order, and wait for yardd's answer before those
        after it: their starts could hide how long it migrated."""
        names = self.settings["services"]
        place = names.index(YARDD)
        self.start_services(names[:place], ignored=ignored)
        began = self.clock.monotonic()
        self.start_services([YARDD])
        self.wait_answer(commit, migrate_left, began)
        self.start_services(names[place + 1:], ignored=ignored)

    def wait_answer(self, commit, migrate_left, last):
        """`last` is when yardd's start began. The time between two looks is a
        migration's when the marker stood at either, and also when nobody could
        see: up to the first look, and before the answer."""
        waited = 0
        marked = True
        while True:
            answered = self.ask(self.settings["socket"],
                                self.settings["request_uid"]) == commit[:12]
            before, marked = marked, not answered and self.migrating()
            now = self.clock.monotonic()
            if answered or before or marked:
                migrate_left -= now - last
                require(migrate_left > 0, "migrating the store passed migrate_minutes")
            else:
                waited += now - last
                require(waited < ANSWER_SECONDS, "yardd did not answer in two minutes")
            if answered:
                return
            last = now
            self.clock.sleep(1)

    def review_pid(self, name):
        try:
            return self.services.pid(name)
        except FAILURES:
            return None

    def watch_review(self, names):
        """Report excluded services that are down or restart during a minute."""
        began = self.clock.monotonic()
        initial = {name: self.review_pid(name) for name in names}
        down = {name for name, pid in initial.items() if pid is None}
        while self.clock.monotonic() - began < STABLE_SECONDS:
            self.clock.sleep(1)
            down.update(name for name, pid in initial.items()
                        if self.review_pid(name) != pid)
        return sorted(down)

    def wait_stable(self, ignored=()):
        began = self.clock.monotonic()
        pids = None
        review_pids = {}
        down = set()
        names = [name for name in self.settings["services"]
                 if name not in ignored and name not in self.already_down()]
        while True:
            now = self.clock.monotonic()
            seen = [self.services.pid(name) for name in names]
            for name in ignored:
                pid = self.review_pid(name)
                if pid is None or (name in review_pids and review_pids[name] != pid):
                    down.add(name)
                review_pids[name] = pid
            if pids is None and None not in seen:
                pids, since = seen, now
            elif pids is None:
                require(now - began < UP_SECONDS, "a service did not start")
            else:
                require(seen == pids, "a service did not stay up for 60 seconds")
                if now - since >= STABLE_SECONDS:
                    return sorted(down)
            self.clock.sleep(1)

    # An operation: install or previous, then its end.

    def begin(self, value):
        """Everything that can refuse with the old build still running. True once
        an operation is ready to stop the services."""
        commit = value["commit"]
        try:
            running = stamp(f"{self.settings['binaries']}/yard")
        except (OSError, subprocess.CalledProcessError):
            running = None
        # state.json does not know of a build installed by hand since.
        old = self.state["installed"]
        if old is None or running != old[:12]:
            old = self.state["installed"] = commit if running == commit[:12] else None
        builds = value["action"] == "install"
        if builds:
            with opened(self.source(value)) as source:
                require(recent(source, commit, self.uid, self.clock.time(),
                               self.settings.get("source", "ci")),
                        "build not fetched in the last 24 hours")
        if old == commit:
            self.save()
            self.result(value, "installed", "", commit)
            return False
        require(builds or self.state["previous"] == commit,
                "that is not the build before this one")
        if self.yardd_host:
            # Refuse a linked socket now, not after yardd was stopped for it.
            fd = open_socket(self.settings["socket"], self.settings["request_uid"])
            if fd is not None:
                os.close(fd)
        self.state["operation"] = {
            "request": value, "step": "saving", "old": old,
            "slot": 1 if self.state["slot"] == 0 else 0,
            "replaced": False, "from": None, "to": None,
            # A review service that was down before cannot show a fault of the
            # new build; yardd knows whether the deploy needs it.
            "down": [name for name in self.settings["services"]
                     if name.startswith("yard-review-") and self.review_pid(name) is None],
            # The old build is whole until `stopping`.
            "services": process(os.getpid())}
        try:
            self.save()
            self.result(value, "working", "", old)
            self.save_running(self.state["operation"]["slot"])
            with opened(self.source(value)) as source:
                self.stage(source, commit)
        except FAILURES:
            with contextlib.suppress(*FAILURES):
                self.clean()
            self.state["operation"] = None
            self.save()
            raise
        return True

    def source(self, value):
        if value["action"] == "previous":
            return self.saved(self.state["slot"])
        with opened(directory("builds", self.root, self.uid)) as builds:
            try:
                return directory(value["commit"], builds, self.uid)
            except FileNotFoundError:
                raise Refused("build not fetched in the last 24 hours") from None

    def change(self):
        operation = self.state["operation"]
        value = operation["request"]
        try:
            ignored = (REVIEW_SERVICES & set(self.settings["services"])
                       if value.get("review_left_out") else set())
            self.step("stopping", services=None)
            failed_review = self.stop_services(ignored)
            if self.yardd_host:
                self.step("copying")
                migrate_left = self.copy_store()
            self.step("installing", replaced=True)
            with opened(self.source(value)) as source:
                self.put(source, staged=True)
            if self.yardd_host:
                self.step("starting", services=process(os.getpid()),
                          **{"from": int(self.clock.time())})
                self.drop_marker()
                self.start_yardd(value["commit"], migrate_left, ignored)
                if ignored:
                    down = sorted(set(self.watch_review(ignored)) | failed_review)
                    if down:
                        self.step("starting", warning="review services down or not restarted: " + ", ".join(down))
                self.step("answering", answered=int(self.clock.time()))
                self.result(value, "answering", "", value["commit"], operation)
            else:
                self.step("starting", services=process(os.getpid()))
                self.start_services(ignored=ignored)
                down = sorted(set(self.wait_stable(ignored)) | failed_review)
                if down:
                    self.step("starting", warning="review services down or not restarted: " + ", ".join(down))
        except FAILURES as error:
            self.undo(value, why(error, f"failed at step {operation['step']}"))
            return
        if self.yardd_host:
            self.wait_confirmed()
        else:
            self.keep(value)

    def wait_confirmed(self):
        """Hold the unconfirmed build until keep, undo or 15 minutes. A path unit
        starts no second helper while this one runs, so requests are read here."""
        operation = self.state["operation"]
        end = self.clock.monotonic() + CONFIRM_SECONDS
        while self.clock.monotonic() < end:
            value = None
            try:
                with opened(self.requests()) as request_dir:
                    value = self.take(request_dir)
                require(value is None or value["action"] in ("keep", "undo"),
                        "an unconfirmed build waits for keep or undo")
            except Refused as error:
                self.result(value, "refused", str(error), operation["request"]["commit"],
                            operation)
                value = None
            except OSError:
                value = None
            if value:
                self.end(value)
                return
            self.clock.sleep(1)
        self.undo(operation["request"], "neither keep nor undo came in 15 minutes")

    def end(self, value):
        if value["action"] == "keep":
            self.keep(value)
        else:
            self.undo(value, "undo was asked for")

    def keep(self, value):
        """The new build stays. One write of state.json decides it."""
        operation = self.state["operation"]
        self.state.update(installed=operation["request"]["commit"],
                          previous=operation["old"], slot=operation["slot"])
        self.step("keeping", final=value,
                  to=int(self.clock.time()) if operation["from"] is not None else None)
        self.finish_keep()

    def finish_keep(self):
        operation = self.state["operation"]
        self.result(operation["final"], "installed", operation.get("warning", ""),
                    self.state["installed"], operation)
        self.close_operation()

    def close_operation(self):
        self.drop_store_copy()
        self.clean()
        self.state["operation"] = None
        self.save()

    def undo(self, value, reason):
        """The old build goes back, and the store with it if the new yardd may
        have run on it. `value` is the request the result answers."""
        operation = self.state["operation"]
        # Before `installing` the old files are all in place: only starting the
        # services is left to do, and not even that before `stopping`.
        touched = operation["step"] != "saving"
        self.step("undoing" if operation["replaced"] else "restarting",
                  final=value, reason=reason, touched=touched, services=None)
        self.retry()

    def retry(self):
        """Finish an undo. A host left down is the worst end, so try again; if
        that fails too the journal stays, for the next run to go on from."""
        operation = self.state["operation"]
        for left in (2, 1, 0):
            try:
                if operation["step"] == "undoing":
                    self.put_back()
                self.finish_undo()
                return
            except FAILURES as error:
                if left == 0:
                    # The services stay down until a later run finishes this, also
                    # those that did start, and a waiting request must not start
                    # one run after another.
                    with contextlib.suppress(*FAILURES):
                        self.step(operation["step"], services=None,
                                  failed=f"the undo failed: {why(error, 'a step failed')}")
                    self.stop_all()
                    if not self.boot:
                        self.drop_request()
                    back = operation["step"] == "restarting"
                    self.result(operation["final"], "working",
                                f"the undo failed ({why(error, 'a step failed')}); "
                                "run the helper again",
                                operation["old"] if back else operation["request"]["commit"],
                                operation)
                    raise Refused("the undo did not finish; run the helper again") from None
                self.clock.sleep(5)

    def put_back(self):
        operation = self.state["operation"]
        ignored = REVIEW_SERVICES if operation["request"].get("review_left_out") else ()
        self.stop_services(ignored)
        if operation["from"] is not None:
            if operation["to"] is None:
                self.step("undoing", to=int(self.clock.time()))
            self.restore_store(operation["store"])
            self.drop_marker()
        with opened(self.saved(operation["slot"])) as source:
            self.put(source, staged=False)
        # The new build's yardd or worker may have asked for something the old
        # one, or its restored store, knows nothing of.
        self.drop_request()
        self.step("restarting")

    def drop_request(self):
        with contextlib.suppress(OSError, Refused), opened(self.requests()) as request_dir:
            remove(request_dir, "request.json")

    def finish_undo(self):
        operation = self.state["operation"]
        # Not `restored` until the services started. An old yardd that reads
        # `working` only answers, and reads again; it does not go on with the
        # deploy that its restored store still says is running.
        if operation["touched"] and not self.boot:
            self.step("restarting", services=process(os.getpid()))
            self.result(operation["final"], "working",
                        "the old build is back; its services are starting",
                        operation["old"], operation)
            ignored = REVIEW_SERVICES if operation["request"].get("review_left_out") else ()
            self.start_services(ignored=ignored)
        self.result(operation["final"], "restored", operation["reason"],
                    operation["old"], operation)
        self.state["installed"] = operation["old"]
        self.close_operation()

    def recover(self):
        """End the operation a stopped helper left. Only one that yardd answered
        can still be kept; every other is undone."""
        operation = self.state["operation"]
        if self.boot:
            require(all(self.services.pid(name) is None for name in self.settings["services"]),
                    "--boot is for before the services start; run without it")
        if operation["step"] == "keeping":
            self.finish_keep()
            return
        if operation["step"] in ("undoing", "restarting"):
            self.retry()
            return
        value = None
        if not self.boot:
            # Any other request is dropped, so that its refusal does not hide
            # this operation's result.
            with contextlib.suppress(*FAILURES), opened(self.requests()) as request_dir:
                value = self.take(request_dir)
        if value and operation["step"] == "answering":
            age = self.clock.time() - operation["answered"]
            if value["action"] == "undo" or (value["action"] == "keep" and
                                             0 <= age < CONFIRM_SECONDS):
                self.end(value)
                return
        self.undo(operation["request"], f"the helper stopped at step {operation['step']}")


def refuse_waiting(root, reason, uid=0):
    """Answer a waiting request with why root's config is refused. The config
    cannot say whose requests are, but root gave `request/` its owner."""
    owner = os.stat("request", dir_fd=root, follow_symlinks=False).st_uid
    require(owner != 0, "request directory is root's")
    helper = Helper(root, {"request_uid": owner, "platform": None}, uid)
    with helper.locked():
        with contextlib.suppress(*FAILURES):
            helper.state = helper.load()
        helper.refuse(reason)


def config_reason(error):
    return why(error, "helper config is missing, a link, or not readable")


def check(etc, root, uid=0):
    """Everything on this host the helper would refuse, not only the first."""
    wrong = []

    def look(what, test):
        try:
            test()
        except FAILURES as error:
            wrong.append(f"{what}: {why(error, 'missing, a link, or not readable')}")

    def plain(parent, name):
        open_file(parent, name, uid).close()

    def lock():
        with contextlib.suppress(FileNotFoundError):
            os.close(open_lock(root, uid))

    def result():
        with contextlib.suppress(FileNotFoundError):
            require(isinstance(read_file(root, "result.json", uid), dict), "is not an object")

    look("state.json", lambda: read_state(root, uid))
    look("lock", lock)
    look("result.json", result)
    look("builds", lambda: os.close(directory("builds", root, uid)))
    try:
        settings = config(etc)
    except FAILURES as error:
        return wrong + [config_reason(error)]
    helper = Helper(root, settings, uid)

    def requests():
        with opened(helper.requests()) as fd:
            require(stat.S_IMODE(os.fstat(fd).st_mode) == 0o700, "must be mode 0700")

    def account():
        name = "yard" if helper.yardd_host else "yard-worker"
        require(pwd.getpwnam(name).pw_uid == settings["request_uid"],
                f"is not the uid of {name}, who alone may ask on this kind of host")

    def binaries():
        with opened(helper.folder("binaries")) as fd:
            for name in helper.binaries_in(fd):
                look(f"{settings['binaries']}/{name}", lambda: plain(fd, name))

    def briefs():
        with opened(helper.folder("briefs")) as fd:
            for name in helper.briefs_in(fd):
                look(f"{settings['briefs']}/{name}", lambda: plain(fd, name))

    def store():
        parent, name = helper.store()
        with opened(parent):
            open_file(parent, name, settings["request_uid"]).close()

    def yardd_socket():
        fd = open_socket(settings["socket"], settings["request_uid"])
        if fd is not None:
            os.close(fd)

    look("helper config key 'request_uid'", account)
    look("request", requests)
    look("the installed binaries", binaries)
    look("the installed briefs", briefs)
    if helper.yardd_host:
        look("the store", store)
        look("yardd's socket", yardd_socket)
    return wrong


def main(arguments):
    require(arguments in ([], ["--boot"], ["--gate"], ["--check"]),
            "usage: yard-update [--boot | --gate | --check]")
    # macOS's /etc and /var are OS symlinks. Use their canonical OS locations;
    # do not generally resolve symlinks in a privileged helper.
    private = "/private" if sys.platform == "darwin" else ""
    place = private + "/var/lib/yard-update"
    if arguments == ["--gate"]:
        gate(place)
        return
    require(os.geteuid() == 0, "yard-update must run as root")
    os.umask(0o022)
    with opened(absolute_directory(private + "/etc")) as etc, \
         opened(absolute_directory(place)) as root:
        if arguments == ["--check"]:
            wrong = check(etc, root)
            for line in wrong:
                print(f"yard-update: {line}", file=sys.stderr)
            require(not wrong, "this host is not accepted")
            print("yard-update: this host is accepted")
            return
        try:
            settings = config(etc)
        except FAILURES as error:
            reason = config_reason(error)
            if not arguments:
                with contextlib.suppress(*FAILURES):
                    refuse_waiting(root, reason)
            raise Refused(reason) from None
        Helper(root, settings).run(boot=bool(arguments))


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except Refused as error:
        # Every reason is this file's own text, or names a key of root's config.
        print(f"yard-update: {error}", file=sys.stderr)
        sys.exit(1)
    except BlockingIOError:
        print("yard-update: another run of the helper is not finished", file=sys.stderr)
        sys.exit(1)
    except (OSError, subprocess.SubprocessError):
        print("yard-update: unsafe configuration or helper directory", file=sys.stderr)
        sys.exit(1)
