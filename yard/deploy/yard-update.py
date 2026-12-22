#!/usr/bin/python3 -I
"""Root's fetch-only yard-update helper (worker.md §9a).

No install or service operation belongs in this slice. The installed helper and
config are provisioned by hand, never copied from a downloaded build. All network
origins and disk destinations come from root's config or constants, not requests.
"""

import contextlib
import fcntl
import hashlib
import io
import json
import os
from pathlib import PurePosixPath
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile

LIMIT = 512 * 1024 * 1024
WORKFLOW = ".github/workflows/yard.yml"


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
    require(info.st_uid == uid, "wrong owner")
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


def absolute_directory(path):
    """Check every component, not just the final directory. No symlinks."""
    require(path.startswith("/"), "directory must be absolute")
    fd = directory("/")
    try:
        for part in PurePosixPath(path).parts[1:]:
            require(part not in (".", ".."), "invalid directory")
            child = directory(part, fd)
            os.close(fd)
            fd = child
        return fd
    except BaseException:
        os.close(fd)
        raise


def read_file(parent, name, uid, limit=65536):
    fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                 dir_fd=parent)
    with os.fdopen(fd, "rb") as source:
        info = os.fstat(source.fileno())
        owned(info, uid)
        require(info.st_nlink == 1, "hard-linked file")
        require(info.st_size <= limit, "file too large")
        data = source.read(limit + 1)
        require(len(data) <= limit, "file too large")
        return decode(data)


def config(parent):
    value = read_file(parent, "yard-update.json", 0)
    require(isinstance(value, dict) and set(value) == {"repo", "request_uid", "platform"},
            "invalid helper config fields")
    require(isinstance(value["repo"], str) and
            re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", value["repo"]),
            "invalid repository")
    require(type(value["request_uid"]) is int and value["request_uid"] > 0,
            "invalid request owner")
    actual = {("Linux", "x86_64"): "linux", ("Darwin", "arm64"): "macos"}.get(
        (platform.system(), platform.machine()))
    require(actual is not None and value["platform"] == actual, "wrong platform")
    return value


def request(value):
    require(isinstance(value, dict), "request must be an object")
    action = value.get("action")
    fields = {"fetch": {"commit", "token"}, "install": {"commit"},
              "previous": set(), "keep": set(), "undo": set()}
    require(isinstance(action, str) and action in fields, "unknown action")
    require(set(value) == {"id", "action"} | fields[action], "wrong request fields")
    require(isinstance(value["id"], str) and
            re.fullmatch(r"[A-Za-z0-9_-]{1,128}", value["id"]), "invalid request id")
    if "commit" in value:
        require(isinstance(value["commit"], str) and
                re.fullmatch(r"[0-9a-f]{40}", value["commit"]), "commit must be a full hash")
    if "token" in value:
        require(isinstance(value["token"], str) and
                re.fullmatch(r"[A-Za-z0-9_]+", value["token"]), "invalid token")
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
        return self.opener.open(urllib.request.Request(self.base + path, headers={
            "Authorization": "Bearer " + self.token,
            "Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "yard-update"}), timeout=60)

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
    require(bool(checks or statuses) and all(check["status"] == "completed" and
            check["conclusion"] in ("success", "neutral", "skipped") for check in checks) and
            all(status["state"] == "success" for status in statuses), "checks not green")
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
                re.fullmatch(r"[a-z0-9_-]+\.md", parts[1]))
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
    version = subprocess.run([os.path.join(destination, "yard"), "--version"],
                             check=True, capture_output=True, timeout=300,
                             cwd=destination, env={"PATH": "/usr/bin:/bin", "HOME": "/"})
    require(re.fullmatch(rb"yard [0-9]+\.[0-9]+\.[0-9]+\+" + commit[:12].encode() + rb"\n",
                         version.stdout), "wrong binary version")


class Helper:
    def __init__(self, root, settings, uid=0):
        owned(os.fstat(root), uid, directory=True)
        self.root, self.settings, self.uid = root, settings, uid

    def atomic(self, name, value, mode):
        temporary = name + ".partial"
        # Under the exclusively locked, root-owned directory. O_EXCL refuses
        # any leftover link; a previous partial is never followed.
        with contextlib.suppress(FileNotFoundError):
            os.unlink(temporary, dir_fd=self.root)
        fd = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     mode, dir_fd=self.root)
        with os.fdopen(fd, "w") as output:
            json.dump(value, output)
            output.flush()
            os.fsync(output.fileno())
        os.rename(temporary, name, src_dir_fd=self.root, dst_dir_fd=self.root)
        os.fsync(self.root)

    def run(self, github_factory=GitHub):
        # flock the directory, not a user-replaceable lock file.
        fcntl.flock(self.root, fcntl.LOCK_EX | fcntl.LOCK_NB)
        request_dir = directory("request", self.root, self.settings["request_uid"])
        value = None
        running = None
        try:
            require(stat.S_IMODE(os.fstat(request_dir).st_mode) == 0o700,
                    "request directory must be mode 0700")
            try:
                state = read_file(self.root, "state.json", self.uid)
                running = state.get("installed")
            except FileNotFoundError:
                pass
            try:
                value = read_file(request_dir, "request.json", self.settings["request_uid"])
            except FileNotFoundError:
                return
            finally:
                with contextlib.suppress(FileNotFoundError):
                    os.unlink("request.json", dir_fd=request_dir)
            value = request(value)
            try:
                last = read_file(self.root, "result.json", self.uid)
            except FileNotFoundError:
                last = {}
            if last.get("id") == value["id"]:
                return
            require(value["action"] == "fetch", "action not supported by fetch-only helper")
            github = github_factory(self.settings["repo"], value["token"])
            data, metadata = verified_download(github, value["commit"], self.settings["platform"])
            builds = directory("builds", self.root, self.uid)
            try:
                # An absolute path is needed for exec; fchdir also avoids resolving
                # the root prefix again. The helper is single-threaded/one-shot.
                os.fchdir(builds)
                with tempfile.TemporaryDirectory(prefix=".fetch-", dir=".") as staging:
                    unpack(data, os.path.abspath(staging), value["commit"])
                    with open(os.path.join(staging, "verified.json"), "x") as output:
                        json.dump(metadata, output)
                    # Never traverse, replace or trust an existing build, including
                    # a symlink. A duplicate fetch is safe to refuse.
                    require(not os.path.lexists(value["commit"]), "build already staged")
                    for base, _, files in os.walk(staging):
                        for name in files:
                            with open(os.path.join(base, name), "rb") as source:
                                os.fsync(source.fileno())
                        fd = os.open(base, os.O_RDONLY | os.O_DIRECTORY)
                        os.fsync(fd)
                        os.close(fd)
                    os.rename(staging, value["commit"])
                    os.fsync(builds)
            finally:
                os.fchdir(self.root)
                os.close(builds)
            self.result(value, "fetched", "", running)
        except Refused as error:
            self.result(value, "refused", str(error), running)
        except (OSError, KeyError, TypeError, ValueError,
                zipfile.BadZipFile, subprocess.SubprocessError):
            # Neither exception text, response bodies nor tokens reach a log.
            self.result(value, "refused", "fetch request failed validation or staging", running)
        finally:
            os.close(request_dir)

    def result(self, value, outcome, reason, running):
        # Only validated identifiers may be echoed, never arbitrary request data.
        try:
            safe = request(value)
        except Refused:
            safe = {}
        self.atomic("result.json", {"id": safe.get("id"), "action": safe.get("action"),
                    "commit": safe.get("commit"), "outcome": outcome, "reason": reason,
                    "running": running, "from": None, "to": None}, 0o644)


def main():
    require(os.geteuid() == 0, "yard-update must run as root")
    os.umask(0o022)
    # macOS's /etc and /var are OS symlinks. Use their canonical OS locations;
    # do not generally resolve symlinks in a privileged helper.
    etc = absolute_directory("/private/etc" if sys.platform == "darwin" else "/etc")
    try:
        settings = config(etc)
    finally:
        os.close(etc)
    root = absolute_directory("/private/var/lib/yard-update" if sys.platform == "darwin"
                              else "/var/lib/yard-update")
    try:
        Helper(root, settings).run()
    finally:
        os.close(root)


if __name__ == "__main__":
    try:
        main()
    except (Refused, OSError):
        print("yard-update: unsafe configuration or helper directory", file=sys.stderr)
        sys.exit(1)
