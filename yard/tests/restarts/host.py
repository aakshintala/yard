"""A stand-in Linux host for the restart suite's deploy and rollback (t-2596):
it runs the real `deploy/yard-update.py` as the test's own user.

Three things stand in for the host, all here and none in the helper: a service
manager that starts and stops the real yardd, runner and worker; folders under
the test's own directory, owned by the test user, where the helper checks
root's ownership from `/` down; and a second build that is this build's `yard`
and `yardd` with the stamped commit changed.

    host.py lay <root> <yard> <yardd> <briefs> <commit>
        Install this build under <root>/host, write the release zip of the
        second build (of <commit>) and print the zip's digest.
    host.py serve <root> <helper.py> <api>
        Start the services, then run the helper on each request, asking the
        GitHub at <api>. Ends, and stops the services, when stdin closes.

Edit it for: what the stand-in host does.
"""

import hashlib
import importlib.util
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import threading
import time
import traceback
import zipfile

SERVICES = ["yardd.service", "yard-runner.service", "yard-worker.service"]


def build_of(yard):
    """The 12 digits of the commit `yard --version` names."""
    said = subprocess.run([yard, "--version"], check=True, capture_output=True, text=True)
    return said.stdout.strip().rsplit("+", 1)[1]


def lay(root, yard, yardd, briefs, commit):
    os.umask(0o022)
    host = root / "host"
    for folder in ("bin", "briefs", "update/builds", "release"):
        (host / folder).mkdir(parents=True, exist_ok=True)
    (host / "update/request").mkdir(mode=0o700)
    for name, source in (("yard", yard), ("yardd", yardd)):
        # Without its symbols a test build is a third the size to copy and zip.
        subprocess.run(["strip", "-o", host / "bin" / name, source], check=True)
        os.chmod(host / "bin" / name, 0o755)
    for brief in Path(briefs).glob("*.md"):
        shutil.copyfile(brief, host / "briefs" / brief.name)
        os.chmod(host / "briefs" / brief.name, 0o644)

    old = build_of(host / "bin/yard")
    archive = host / "release/yard.zip"
    with zipfile.ZipFile(archive, "w") as release:
        for name in ("yard", "yardd"):
            data = (host / "bin" / name).read_bytes()
            assert old.encode() in data, f"{name} holds no stamp to change"
            release.writestr(name, data.replace(old.encode(), commit[:12].encode()))
        for brief in sorted((host / "briefs").iterdir()):
            release.write(brief, "briefs/" + brief.name)

    # A host whose running build its helper installed: without this the helper
    # keeps no build from before the first deploy to roll back to.
    state = host / "update/state.json"
    state.write_text(json.dumps({"installed": old.ljust(40, "0")}))
    os.chmod(state, 0o644)
    print("sha256:" + hashlib.sha256(archive.read_bytes()).hexdigest())


class Manager:
    """The service manager: each service is a child of this process."""

    def __init__(self, root):
        self.root = root
        self.running = {}
        worker = root / "worker"
        config = worker / "worker.toml"
        line = next(l for l in config.read_text().splitlines() if l.startswith("runner = "))
        self.socket = Path(line.split("=", 1)[1].strip().strip('"'))
        yard, yardd = root / "host/bin/yard", root / "host/bin/yardd"
        self.commands = {
            "yardd.service": ([yardd, "--config", root / "yard.toml"], root / "yardd.log"),
            "yard-runner.service": ([yard, "runner", "--config", config], worker / "runner.log"),
            "yard-worker.service": ([yard, "worker", "--config", config], worker / "worker.log"),
        }

    def pid(self, name):
        child = self.running.get(name)
        return child.pid if child and child.poll() is None else None

    def start(self, name):
        if self.pid(name):
            return
        command, log = self.commands[name]
        if name == "yard-runner.service":
            self.socket.unlink(missing_ok=True)
        with open(log, "ab") as output:
            self.running[name] = subprocess.Popen(
                command, cwd=self.root, stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL, stderr=output)
        if name == "yard-runner.service":
            end = time.monotonic() + 30
            while not self.socket.exists():
                assert self.pid(name) and time.monotonic() < end, "the runner never bound"
                time.sleep(0.05)

    def stop(self, name):
        child = self.running.pop(name, None)
        if not child:
            return
        child.terminate()
        try:
            child.wait(10)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()


def stand_in_ownership(helper, sandbox):
    """Check folders under `sandbox` from there down, as the test user's, in
    place of from `/` down, as root's."""
    checked = helper.absolute_directory
    me = os.getuid()

    def absolute_directory(path, uid=0):
        if not PurePosixPath(path).is_relative_to(sandbox):
            return checked(path, uid)
        fd = helper.directory(sandbox, uid=me)
        for part in PurePosixPath(path).relative_to(sandbox).parts:
            child = helper.directory(part, fd, uid or me)
            os.close(fd)
            fd = child
        return fd

    helper.absolute_directory = absolute_directory


def serve(root, script, api):
    os.umask(0o022)
    sys.dont_write_bytecode = True
    spec = importlib.util.spec_from_file_location("yard_update", script)
    helper = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(helper)
    stand_in_ownership(helper, str(root))

    services = Manager(root)

    def close():
        sys.stdin.read()
        for name in reversed(SERVICES):
            services.stop(name)
        os._exit(0)

    threading.Thread(target=close, daemon=True).start()

    def github(repo, token):
        client = helper.GitHub(repo, token)
        client.base = f"{api}/repos/{repo}"
        return client

    update = root / "host/update"
    settings = {
        "repo": "example/widgets", "request_uid": os.getuid(), "platform": "linux",
        "binaries": str(root / "host/bin"), "briefs": str(root / "host/briefs"),
        "services": SERVICES, "store": str(root / "yard.db"),
        "socket": str(root / "yardd.sock"), "migrate_minutes": 15,
    }
    fd = helper.directory(str(update), uid=os.getuid())
    for name in SERVICES:
        services.start(name)
    while True:
        if (update / "request/request.json").exists():
            try:
                helper.Helper(fd, settings, os.getuid(), services).run(github)
            except Exception:
                traceback.print_exc()
        time.sleep(0.05)


if __name__ == "__main__":
    mode, root, *rest = sys.argv[1:]
    {"lay": lay, "serve": serve}[mode](Path(root), *rest)
