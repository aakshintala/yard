"""Hermetic install, previous, keep, undo and recovery tests of the helper.

The host is a temp folder with fake services, a fake clock and a fake yardd.
Nothing real is stopped, started, slept for or asked.
"""

import fcntl
import importlib.util
import itertools
import json
import os
from pathlib import Path
import shutil
import socket
import stat
import tempfile
import threading
import unittest
from unittest import mock

from test_yard_update import FakeGitHub

SPEC = importlib.util.spec_from_file_location("yard_update", Path(__file__).with_name("yard-update.py"))
update = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(update)
NEW = "a" * 40
OLD = "b" * 40
OLDER = "c" * 40
YARDD = update.YARDD
WORKER = "yard-worker.service"
RUNNER = "yard-runner.service"
OLD_STORE = {"yard.db": "old store", "yard.db-wal": "old log"}


class Killed(BaseException):
    """The helper's process dies here. Not an Exception: it cannot clean up."""


class Clock:
    def __init__(self):
        self.now = 1_000_000.0
        self.on_sleep = lambda: None

    def time(self):
        return self.now

    monotonic = time

    def sleep(self, seconds):
        self.now += seconds
        self.on_sleep()


def files(commit):
    """A whole build. Each has a brief the others lack."""
    return {"yard": f"#!/bin/sh\nprintf 'yard 0.1.0+{commit[:12]}\\n'\n",
            "yardd": f"yardd {commit}", "briefs/build.md": f"build {commit}",
            f"briefs/only-{commit[0]}.md": commit}


def write(folder, build):
    for name, text in build.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        path.chmod(0o755 if name in update.BINARIES else 0o644)


class Host:
    """What outlives a killed helper: the disk, the services and the time."""

    helper = None               # the start time of the helper's process, while it lives
    helpers = itertools.count(1)

    def __init__(self, root, names, yardd):
        self.root, self.names, self.clock = root, names, Clock()
        self.up = {}
        self.pids = itertools.count(100)
        self.log = []
        self.mute = set()       # builds whose yardd never answers
        self.broken = set()     # (service, build) that does not stay up
        self.refuses = set()    # (service, build) whose start fails
        self.marker = None      # called when a new yardd starts
        self.wrong = []
        (root / "request").mkdir(mode=0o700)
        (root / "builds").mkdir()
        (root / "bin").mkdir()
        (root / "share").mkdir()
        self.install(OLD)
        self.stage(NEW)
        (root / "state.json").write_text(json.dumps({"installed": OLD}))
        self.settings = {"repo": "owner/repo", "platform": "linux", "request_uid": os.getuid(),
                         "binaries": str(root / "bin"), "briefs": str(root / "share"),
                         "services": names, "migrate_minutes": 15}
        self.yardd = yardd
        if yardd:
            (root / "data").mkdir()
            self.settings.update(store=str(root / "data/yard.db"),
                                 socket=str(root / "run/yardd.sock"))
            for name, text in OLD_STORE.items():
                (root / "data" / name).write_text(text)
            (root / "data/yard.db").chmod(0o640)
            (root / "data/yard.db.lock").touch()
        for name in names:
            self.start(name)
        self.log.clear()

    def install(self, commit):
        for name, text in files(commit).items():
            write(self.root, {("share/" + name[7:]) if "/" in name else "bin/" + name: text})
        for name in update.BINARIES:
            (self.root / "bin" / name).chmod(0o755)

    def stage(self, commit, age=60):
        build = self.root / "builds" / commit
        write(build, files(commit))
        (build / "verified.json").write_text(
            json.dumps({"commit": commit, "fetched_at": int(self.clock.now - age)}))

    def installed(self):
        """The one whole build on disk, or what is there instead."""
        found = {path.name: path.read_text() for path in (self.root / "bin").iterdir()}
        found.update({"briefs/" + path.name: path.read_text()
                      for path in (self.root / "share").iterdir()})
        for commit in (OLD, NEW, OLDER):
            if found == files(commit):
                return commit
        return found

    def store(self):
        return {path.name: path.read_text() for path in (self.root / "data").iterdir()
                if path.name != "yard.db.lock"}

    # Services, as the helper sees them.

    def build(self):
        text = (self.root / "bin/yard").read_text()
        return next(commit for commit in (OLD, NEW, OLDER) if commit[:12] in text)

    def stop(self, name):
        self.log.append(("stop", name))
        self.up.pop(name, None)

    def start(self, name):
        self.log.append(("start", name))
        if name in self.up:
            return
        update.gate(str(self.root), uid=os.getuid())
        commit = self.build()
        if (name, commit) in self.refuses:
            raise update.subprocess.CalledProcessError(1, "systemctl")
        self.up[name] = (next(self.pids), commit)
        if name == YARDD and self.yardd:
            if commit != NEW:
                if self.store() != OLD_STORE:
                    self.wrong.append(f"an old yardd started on {self.store()}")
                state = json.loads((self.root / "state.json").read_text())
                if state.get("operation", {}) and state["operation"]["replaced"] and \
                        self.result()["outcome"] != "working":
                    self.wrong.append("an old yardd started on a result other than working")
                return
            if (self.root / "data/migrating").exists():
                self.wrong.append("yardd started beside a leftover marker")
            for file in OLD_STORE:
                (self.root / "data" / file).write_text("migrated")
            (self.root / "data/yard.db-shm").write_text("migrated")
            if self.marker:
                self.marker()

    def pid(self, name):
        if name not in self.up:
            return None
        pid, commit = self.up[name]
        # A crash loop: another process at each look.
        return next(self.pids) if (name, commit) in self.broken else pid

    def ask(self, path, uid):
        if YARDD not in self.up or self.up[YARDD][1] in self.mute:
            return None
        return self.up[YARDD][1][:12]

    # The helper.

    def request(self, **value):
        value.setdefault("id", value["action"] + "-1")
        (self.root / "request/request.json").write_text(json.dumps(value))

    def result(self):
        try:
            return json.loads((self.root / "result.json").read_text())
        except FileNotFoundError:
            return {"outcome": None}

    def state(self):
        return json.loads((self.root / "state.json").read_text())

    def run(self, boot=False, github=update.GitHub):
        fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY)
        Host.helper = next(self.helpers)
        try:
            update.Helper(fd, self.settings, uid=os.getuid(), services=self,
                          clock=self.clock, ask=self.ask).run(github, boot=boot)
        finally:
            Host.helper = None
            os.close(fd)
        return self.result()

    def when_answering(self, after=0, **value):
        """Send `value` once, `after` seconds after yardd answered."""
        sent = []

        def look():
            operation = self.state().get("operation") or {}
            if not sent and operation.get("step") == "answering" and \
                    self.clock.now - operation["answered"] >= after:
                sent.append(value)
                self.request(**value)
        self.clock.on_sleep = look


class Case(unittest.TestCase):
    def setUp(self):
        old_mask = os.umask(0o022)
        self.addCleanup(os.umask, old_mask)
        cwd = os.open(".", os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, cwd)
        self.addCleanup(os.fchdir, cwd)
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        # The temp folder's parents are not root's, so only the last is checked.
        self.patch(update, "absolute_directory",
                   lambda path, uid=0: update.directory(path, None, os.getuid()))
        self.patch(os, "fsync", lambda fd: None)
        self.boot = 1
        self.patch(update, "process", self.process)
        self.count = itertools.count()

    def patch(self, *arguments):
        patcher = mock.patch.object(*arguments)
        patcher.start()
        self.addCleanup(patcher.stop)

    def process(self, pid):
        """The helper's process, the one there is and only while Host.run runs."""
        update.require(Host.helper is not None, "no such process")
        return {"boot": self.boot, "pid": pid, "started": Host.helper}

    def host(self, yardd=True, names=None):
        root = Path(self.temp.name) / str(next(self.count))
        root.mkdir()
        return Host(root, names or ([YARDD, RUNNER, WORKER] if yardd else [RUNNER, WORKER]), yardd)

    def reboot(self, host):
        self.boot += 1
        host.up.clear()
        host.log.clear()

    def stays_down(self, host, message):
        for name in host.names:
            with self.assertRaisesRegex(update.Refused, message):
                host.start(name)

    def whole(self, host, commit, outcome):
        """`commit` is all there is: files, store, state, processes, result."""
        self.assertEqual(host.installed(), commit)
        state = host.state()
        self.assertEqual((state["installed"], state["operation"]), (commit, None))
        self.assertEqual({name: up[1] for name, up in host.up.items()},
                         {name: commit for name in host.names})
        if host.yardd:
            self.assertEqual(host.store(), OLD_STORE if commit != NEW else
                             dict.fromkeys([*OLD_STORE, "yard.db-shm"], "migrated"))
        self.assertFalse((host.root / "store-copy").exists())
        result = host.result()
        self.assertEqual((result["outcome"], result["running"]), (outcome, commit))
        self.assertEqual(host.wrong, [])
        return result


class YarddHostTests(Case):
    def test_bootstrap_undo_reports_old_build_for_worker_rollback(self):
        host = self.host()
        (host.root / "state.json").unlink()
        # The fetch before an install is where the helper can learn the whole
        # name of a build of which the binary says only 12 digits.
        shutil.rmtree(host.root / "builds" / NEW)
        github = FakeGitHub()
        listed = github.get
        github.get = lambda path: {"sha": OLD} if path == "/commits/" + OLD[:12] else listed(path)
        self.patch(update.time, "time", lambda: host.clock.now)
        host.request(action="fetch", commit=NEW, token="read")
        self.assertEqual(host.run(github=lambda repo, token: github)["outcome"], "fetched")
        host.request(action="install", commit=NEW)
        host.when_answering(action="undo")
        result = host.run()
        self.assertEqual(host.installed(), OLD)
        self.assertEqual(result["outcome"], "restored")
        self.assertEqual(result["running"], OLD)

    def test_a_fetch_that_cannot_name_the_hand_built_build_is_refused(self):
        host = self.host()
        (host.root / "state.json").unlink()
        shutil.rmtree(host.root / "builds" / NEW)
        github = FakeGitHub()
        listed = github.get

        def get(path):
            if path == "/commits/" + OLD[:12]:
                raise OSError("unreachable")
            return listed(path)
        github.get = get
        self.patch(update.time, "time", lambda: host.clock.now)
        host.request(action="fetch", commit=NEW, token="read")
        result = host.run(github=lambda repo, token: github)
        self.assertEqual(result["outcome"], "refused")
        self.assertIn("rollback needs", result["reason"])
        self.assertFalse((host.root / "builds" / NEW).exists())

    def test_excluded_review_on_yardds_host_is_reported_without_undo(self):
        review = "yard-review-worker.service"
        host = self.host(names=[YARDD, RUNNER, WORKER, review])
        host.broken.add((review, NEW))
        host.request(action="install", commit=NEW, review_left_out=True)
        host.when_answering(action="keep")
        result = host.run()
        self.assertEqual(result["outcome"], "installed", result["reason"])
        self.assertIn(review, result["reason"])
        self.assertEqual(host.installed(), NEW)

    def test_arm_install_keep_and_undo_with_and_without_store(self):
        for yardd in (True, False):
            for end in ("keep", "undo"):
                with self.subTest(yardd=yardd, end=end):
                    host = self.host(yardd=yardd)
                    host.settings["platform"] = "linux-arm64"
                    host.request(action="install", commit=NEW)
                    if yardd:
                        host.when_answering(action=end)
                    elif end == "undo":
                        host.refuses.add((WORKER, NEW))
                    host.run()
                    self.whole(host, NEW if end == "keep" else OLD,
                               "installed" if end == "keep" else "restored")

    def test_arm_starts_down_services_without_a_request(self):
        host = self.host()
        host.settings["platform"] = "linux-arm64"
        host.stop(WORKER)
        host.log.clear()
        host.run()
        self.assertEqual(host.log, [("start", WORKER)])

    def test_an_install_answers_and_keep_ends_it(self):
        host = self.host()
        host.request(action="install", commit=NEW, id="deploy-1")
        seen = []
        host.when_answering(action="keep", after=60)
        look = host.clock.on_sleep
        host.clock.on_sleep = lambda: (seen.append(host.result()), look())
        result = self.whole_after(host, NEW, "installed")
        answering = next(value for value in seen if value["outcome"] == "answering")
        self.assertEqual((answering["id"], answering["commit"], answering["running"]),
                         ("deploy-1", NEW, NEW))
        self.assertIsNotNone(answering["from"])
        self.assertIsNone(answering["to"])
        self.assertEqual((result["id"], result["action"]), ("keep-1", "keep"))
        self.assertGreaterEqual(result["to"] - result["from"], 60)
        self.assertEqual(host.state()["previous"], OLD)
        # Stopped last to first, started first to last.
        self.assertEqual(host.log, [("stop", WORKER), ("stop", RUNNER), ("stop", YARDD),
                                    ("start", YARDD), ("start", RUNNER), ("start", WORKER)])

    def whole_after(self, host, commit, outcome):
        host.run()
        return self.whole(host, commit, outcome)

    def test_a_yardd_that_never_answers_gives_the_old_build_and_store_back(self):
        host = self.host()
        host.mute.add(NEW)
        host.request(action="install", commit=NEW, id="deploy-1")
        began = host.clock.now
        result = self.whole_after(host, OLD, "restored")
        self.assertEqual((result["id"], result["commit"], result["reason"]),
                         ("deploy-1", NEW, "yardd did not answer in two minutes"))
        self.assertIsNotNone(result["from"])
        self.assertIsNotNone(result["to"])
        self.assertAlmostEqual(host.clock.now - began, 120, delta=5)
        self.assertEqual(stat.S_IMODE((host.root / "data/yard.db").stat().st_mode), 0o640)
        self.assertEqual(stat.S_IMODE((host.root / "result.json").stat().st_mode), 0o644)

    def test_a_yardd_that_does_not_start_gives_the_old_build_and_store_back(self):
        host = self.host()
        host.refuses.add((YARDD, NEW))
        host.request(action="install", commit=NEW)
        self.assertEqual(self.whole_after(host, OLD, "restored")["reason"],
                         "a service did not start")

    def test_neither_keep_nor_undo_in_15_minutes_undoes_it(self):
        host = self.host()
        host.request(action="install", commit=NEW, id="deploy-1")
        began = host.clock.now
        result = self.whole_after(host, OLD, "restored")
        self.assertEqual((result["id"], result["reason"]),
                         ("deploy-1", "neither keep nor undo came in 15 minutes"))
        self.assertAlmostEqual(host.clock.now - began, 900, delta=5)

    def test_undo_restores_and_answers_the_undo(self):
        host = self.host()
        host.request(action="install", commit=NEW)
        host.when_answering(action="undo")
        result = self.whole_after(host, OLD, "restored")
        self.assertEqual((result["id"], result["action"]), ("undo-1", "undo"))

    def test_another_request_while_unconfirmed_is_refused_and_ends_nothing(self):
        host = self.host()
        host.request(action="install", commit=NEW)
        host.when_answering(action="install", commit=NEW, id="other")
        seen = []
        look = host.clock.on_sleep
        host.clock.on_sleep = lambda: (seen.append(host.result()), look())
        self.whole_after(host, OLD, "restored")
        self.assertIn(("other", "refused", NEW),
                      [(value.get("id"), value["outcome"], value.get("running")) for value in seen])

    def test_previous_is_an_install_that_can_be_undone(self):
        for end, commit, outcome in (("keep", OLD, "installed"), ("undo", NEW, "restored")):
            with self.subTest(end=end):
                host = self.host(names=[YARDD, "yard-role-runner@fiber.service", RUNNER, WORKER])
                host.request(action="install", commit=NEW)
                host.when_answering(action="keep")
                host.run()
                self.assertEqual(host.up["yard-role-runner@fiber.service"][1], NEW)
                # The store the new yardd left is what an undo must bring back,
                # and what the older yardd is started on.
                taken = host.store()
                host.yardd = False
                shutil.rmtree(host.root / "builds" / NEW)
                host.request(action="previous", commit=OLD, id="back")
                host.when_answering(action=end, id="end")
                result = host.run()
                self.assertEqual((host.installed(), result["outcome"], result["id"]),
                                 (commit, outcome, "end"))
                taken.pop("yard.db-shm")
                if end == "undo":
                    self.assertEqual(host.store(), taken)
                self.assertEqual(host.state()["installed"], commit)
                self.assertEqual(host.state()["previous"], NEW if end == "keep" else OLD)
                self.assertEqual(host.up["yard-role-runner@fiber.service"][1], commit)

    def test_the_marker_pauses_the_two_minutes(self):
        host = self.host()
        marker = host.root / "data/migrating"
        host.mute.add(NEW)

        def migrate():
            marker.touch()
            done = host.clock.now + 600

            def look():
                if host.clock.now >= done and marker.exists():
                    marker.unlink()
                    host.mute.clear()
                    host.when_answering(action="keep")
            host.clock.on_sleep = look
        host.marker = migrate
        host.request(action="install", commit=NEW)
        self.whole_after(host, NEW, "installed")

    def test_a_migration_past_migrate_minutes_is_restored(self):
        host = self.host()
        host.mute.add(NEW)
        host.settings["migrate_minutes"] = 5
        host.marker = lambda: (host.root / "data/migrating").symlink_to("/nowhere")
        host.request(action="install", commit=NEW)
        began = host.clock.now
        result = self.whole_after(host, OLD, "restored")
        self.assertEqual(result["reason"], "migrating the store passed migrate_minutes")
        self.assertAlmostEqual(host.clock.now - began, 300, delta=5)

    def test_a_migration_nobody_saw_is_charged_to_its_limit(self):
        def slow_later_service(host):
            """The runner starts slowly while yardd migrates for 6 minutes."""
            real = host.start
            marker = host.root / "data/migrating"

            def migrate():
                marker.touch()
                done.append(host.clock.now + 360)

            def look():
                if done and host.clock.now >= done[0] and marker.exists():
                    marker.unlink()
                    host.mute.clear()

            def start(name):
                real(name)
                if name == RUNNER:
                    host.clock.sleep(400)
            done = []
            host.mute.add(NEW)
            host.marker, host.start, host.clock.on_sleep = migrate, start, look

        def over_before_the_first_look(host):
            host.marker = lambda: host.clock.sleep(301)

        def over_between_two_looks(host):
            """The marker is seen, and the answer comes 301 seconds later."""
            marker = host.root / "data/migrating"
            host.mute.add(NEW)
            host.marker = marker.touch

            def look():
                if marker.exists():
                    marker.unlink()
                    host.mute.clear()
                    host.clock.now += 301
            host.clock.on_sleep = look
        for hidden in (slow_later_service, over_before_the_first_look, over_between_two_looks):
            with self.subTest(hidden=hidden.__name__):
                host = self.host()
                host.settings["migrate_minutes"] = 5
                hidden(host)
                host.request(action="install", commit=NEW)
                self.assertEqual(self.whole_after(host, OLD, "restored")["reason"],
                                 "migrating the store passed migrate_minutes")

    def test_a_slow_start_after_the_answer_is_no_migration(self):
        host = self.host()
        host.settings["migrate_minutes"] = 1
        real = host.start

        def start(name):
            real(name)
            if name == RUNNER:
                host.clock.sleep(100)
        host.start = start
        host.request(action="install", commit=NEW)
        host.when_answering(action="keep")
        self.whole_after(host, NEW, "installed")

    def test_the_store_is_not_restored_under_a_command_that_has_it_open(self):
        host = self.host()
        host.request(action="install", commit=NEW, id="deploy-1")
        host.when_answering(action="undo")
        migrated = dict.fromkeys([*OLD_STORE, "yard.db-shm"], "migrated")
        with open(host.root / "data/yard.db.lock") as held:
            look = host.clock.on_sleep

            def open_store():
                if (host.state().get("operation") or {}).get("step") == "answering":
                    fcntl.flock(held, fcntl.LOCK_SH)
                look()
            host.clock.on_sleep = open_store
            with self.assertRaisesRegex(update.Refused, "run the helper again"):
                host.run()
            self.assertEqual(host.store(), migrated)
        self.assertEqual((host.installed(), host.up), (NEW, {}))
        result = host.result()
        self.assertEqual((result["id"], result["outcome"], result["reason"], result["running"]),
                         ("undo-1", "working",
                          "the undo failed (the store is in use); run the helper again", NEW))
        self.whole_after(host, OLD, "restored")

    def test_a_linked_socket_is_refused_before_anything_stops(self):
        host = self.host()
        (host.root / "run").mkdir()
        (host.root / "run/yardd.sock").symlink_to(host.root / "other.sock")
        host.request(action="install", commit=NEW)
        result = host.run()
        self.assertEqual((result["outcome"], result["reason"]),
                         ("refused",
                          "helper config key 'socket' names a link, or no socket of yard's"))
        self.assertEqual((host.installed(), host.log), (OLD, []))

    def test_a_marker_left_by_a_stopped_yardd_pauses_nothing(self):
        host = self.host()
        host.mute.add(NEW)

        def die():
            (host.root / "data/migrating").touch()
            host.up.pop(YARDD)
        host.marker = die
        (host.root / "data/migrating").touch()  # an earlier leftover goes too
        host.request(action="install", commit=NEW)
        self.assertEqual(self.whole_after(host, OLD, "restored")["reason"],
                         "yardd did not answer in two minutes")

    def test_the_store_copy_shares_the_migration_limit(self):
        host = self.host()
        host.settings["migrate_minutes"] = 1
        with open(host.root / "data/yard.db.lock") as held:
            fcntl.flock(held, fcntl.LOCK_SH)
            host.request(action="install", commit=NEW)
            result = self.whole_after(host, OLD, "restored")
        self.assertEqual(result["reason"], "the store is in use")
        self.assertIsNone(result["from"])

        host = self.host()
        real = update.copy_file

        def slow(source, name, *arguments, **options):
            if name == "yard.db":
                host.clock.now += 61
            return real(source, name, *arguments, **options)
        host.settings["migrate_minutes"] = 1
        host.request(action="install", commit=NEW)
        with mock.patch.object(update, "copy_file", slow):
            result = self.whole_after(host, OLD, "restored")
        self.assertEqual(result["reason"], "copying the store passed migrate_minutes")

    def test_a_linked_store_is_not_followed(self):
        host = self.host()
        secret = host.root / "secret"
        secret.write_text("secret")
        (host.root / "data/yard.db-wal").unlink()
        (host.root / "data/yard.db-wal").symlink_to(secret)
        host.wrong = mock.MagicMock()  # the store is not the usual one
        host.request(action="install", commit=NEW)
        self.assertEqual(host.run()["outcome"], "restored")
        self.assertEqual((host.installed(), secret.read_text()), (OLD, "secret"))


class LaneHostTests(Case):
    def test_excluded_review_crash_does_not_undo_install(self):
        # This is the helper request sent for --without worker:review.
        review = "yard-review-worker.service"
        host = self.host(yardd=False, names=[RUNNER, WORKER, review])
        self.assertIn(review, host.up)
        host.broken.add((review, NEW))
        host.request(action="install", commit=NEW, review_left_out=True)
        result = host.run()
        self.assertEqual(result["outcome"], "installed", result["reason"])
        self.assertIn(review, result["reason"])
        self.assertEqual(host.installed(), NEW)

    def test_excluded_review_failure_does_not_prevent_undo(self):
        review = "yard-review-worker.service"
        for failure in ("stop", "start"):
            with self.subTest(failure=failure):
                host = self.host(yardd=False, names=[RUNNER, WORKER, review])
                host.broken.add((WORKER, NEW))
                if failure == "start":
                    host.refuses.add((review, OLD))
                else:
                    stop = host.stop

                    def fail_on_undo(name):
                        if name == review and host.state()["operation"]["step"] == "undoing":
                            raise update.Refused("a service did not stop")
                        stop(name)
                    host.stop = fail_on_undo
                host.request(action="install", commit=NEW, review_left_out=True)
                result = host.run()
                self.assertEqual(result["outcome"], "restored")
                self.assertEqual(host.installed(), OLD)
                self.assertEqual(host.up[RUNNER][1], OLD)
                self.assertEqual(host.up[WORKER][1], OLD)

    def test_included_review_crash_undoes_install(self):
        review = "yard-review-worker.service"
        host = self.host(yardd=False, names=[RUNNER, WORKER, review])
        host.broken.add((review, NEW))
        host.request(action="install", commit=NEW)
        result = host.run()
        self.assertEqual(result["outcome"], "restored")
        self.assertEqual(host.installed(), OLD)

    def test_excluded_review_start_failure_does_not_undo_install(self):
        review = "yard-review-runner.service"
        host = self.host(yardd=False, names=[RUNNER, WORKER, review])
        host.refuses.add((review, NEW))
        host.request(action="install", commit=NEW, review_left_out=True)
        result = host.run()
        self.assertEqual(result["outcome"], "installed", result["reason"])
        self.assertIn(review, result["reason"])
        self.assertEqual(host.installed(), NEW)

    def test_excluded_review_is_ignored_on_previous_too(self):
        review = "yard-review-worker.service"
        host = self.host(yardd=False, names=[RUNNER, WORKER, review])
        host.request(action="install", commit=NEW)
        self.assertEqual(host.run()["outcome"], "installed")
        host.broken.add((review, OLD))
        host.request(action="previous", commit=OLD, review_left_out=True)
        result = host.run()
        self.assertEqual(result["outcome"], "installed", result["reason"])
        self.assertIn(review, result["reason"])
        self.assertEqual(host.installed(), OLD)

    def test_an_install_ends_after_60_seconds_up(self):
        host = self.host(yardd=False)
        host.request(action="install", commit=NEW, id="deploy-1")
        began = host.clock.now
        host.run()
        result = self.whole(host, NEW, "installed")
        self.assertEqual((result["id"], result["from"], result["to"]), ("deploy-1", None, None))
        self.assertGreaterEqual(host.clock.now - began, 60)

    def test_a_worker_that_fails_gives_the_old_build_back(self):
        for failure, reason in (("broken", "a service did not stay up for 60 seconds"),
                                ("refuses", "a service did not start")):
            with self.subTest(failure=failure):
                host = self.host(yardd=False)
                getattr(host, failure).add((WORKER, NEW))
                host.request(action="install", commit=NEW)
                host.run()
                self.assertEqual(self.whole(host, OLD, "restored")["reason"], reason)

    def test_a_review_worker_that_was_already_down_does_not_undo_the_install(self):
        """It cannot start with either build, as with a token file it cannot
        read. yardd decides whether the deploy needs it."""
        review = "yard-review-worker.service"
        host = self.host(yardd=False, names=[RUNNER, WORKER, "yard-review-runner.service", review])
        real = host.start

        def start(name):
            real(name)
            if name == review:
                host.up.pop(name)  # it starts, then exits at once
        host.start = start
        host.up.pop(review)
        host.request(action="install", commit=NEW)
        result = host.run()
        self.assertEqual((result["outcome"], host.installed()), ("installed", NEW))
        self.assertNotIn(review, host.up)

    def test_a_worker_that_dies_within_60_seconds_gives_the_old_build_back(self):
        host = self.host(yardd=False)
        dies = host.clock.now + 50
        host.clock.on_sleep = lambda: (host.up.pop(WORKER, None)
                                       if dies <= host.clock.now < dies + 1 else None)
        host.request(action="install", commit=NEW)
        host.run()
        self.whole(host, OLD, "restored")

    def test_previous_swaps_back_and_forth_without_the_staged_build(self):
        host = self.host(yardd=False)
        host.request(action="install", commit=NEW)
        host.run()
        shutil.rmtree(host.root / "builds" / NEW)
        for number, commit in enumerate((OLD, NEW, OLD)):
            host.request(action="previous", commit=commit, id=f"previous-{number}")
            host.run()
            self.whole(host, commit, "installed")

    def test_a_host_set_up_without_yardd_gets_back_what_it_had(self):
        host = self.host(yardd=False)
        (host.root / "bin/yardd").unlink()
        before = host.installed()
        host.broken.add((WORKER, NEW))
        host.request(action="install", commit=NEW)
        self.assertEqual(host.run()["outcome"], "restored")
        self.assertEqual(host.installed(), before)

    def test_a_service_that_will_not_stop_leaves_the_old_build_running(self):
        host = self.host(yardd=False)
        real = host.stop

        def stop(name):
            if name == RUNNER:
                raise update.Refused("a service did not stop")
            real(name)
        host.stop = stop
        host.request(action="install", commit=NEW)
        host.run()
        self.assertEqual(self.whole(host, OLD, "restored")["reason"], "a service did not stop")

    def test_an_undo_that_fails_stays_in_the_journal_for_the_next_run(self):
        host = self.host(yardd=False)
        host.broken.add((WORKER, NEW))
        host.refuses.add((WORKER, OLD))
        host.request(action="install", commit=NEW)
        with self.assertRaisesRegex(update.Refused, "run the helper again"):
            host.run()
        self.assertEqual(host.state()["operation"]["step"], "restarting")
        # The runner did start. It is stopped again, and nothing more starts.
        self.assertIn(("start", RUNNER), host.log)
        self.assertEqual(host.up, {})
        self.stays_down(host, r"the undo failed: a service did not start.*"
                              r"run: sudo /usr/local/sbin/yard-update$")
        result = host.result()
        self.assertEqual((result["outcome"], result["reason"], result["running"]),
                         ("working", "the undo failed (a service did not start); "
                          "run the helper again", OLD))
        host.refuses.clear()
        host.run()
        self.whole(host, OLD, "restored")


    def test_a_failed_undo_stops_what_it_can(self):
        """Also on yardd's host, and when one of them will not stop."""
        host = self.host()
        host.mute.add(NEW)
        host.refuses.add((WORKER, OLD))
        real = host.stop

        def stop(name):
            if name == RUNNER and host.build() == OLD and host.state()["operation"].get("failed"):
                raise update.Refused("a service did not stop")
            real(name)
        host.stop = stop
        host.request(action="install", commit=NEW)
        with self.assertRaisesRegex(update.Refused, "run the helper again"):
            host.run()
        self.assertEqual(list(host.up), [RUNNER])
        host.refuses.clear()
        host.run()
        self.whole(host, OLD, "restored")


class RefusalTests(Case):
    def refused(self, host, **value):
        host.request(**value)
        up = dict(host.up)
        result = host.run()
        self.assertEqual((result["outcome"], result["running"]), ("refused", OLD))
        self.assertEqual((host.installed(), host.up, host.log), (OLD, up, []))
        self.assertIsNone(host.state().get("operation"))
        return result["reason"]

    def test_keep_and_undo_with_nothing_unconfirmed(self):
        for action in ("keep", "undo"):
            self.assertEqual(self.refused(self.host(), action=action), "nothing to keep or undo")

    def test_an_install_needs_a_build_fetched_in_24_hours(self):
        host = self.host()
        self.assertEqual(self.refused(host, action="install", commit=OLDER, id="1"),
                         "build not fetched in the last 24 hours")
        host.stage(NEW, age=update.DAY + 1)
        self.assertEqual(self.refused(host, action="install", commit=NEW, id="2"),
                         "build not fetched in the last 24 hours")

    def test_a_linked_or_wrong_build_is_refused(self):
        host = self.host()
        write(host.root / "builds" / NEW, {"yard": files(OLDER)["yard"]})
        self.assertEqual(self.refused(host, action="install", commit=NEW, id="1"),
                         "wrong binary version")
        shutil.rmtree(host.root / "builds" / NEW)
        host.stage(OLDER)
        (host.root / "builds" / NEW).symlink_to(OLDER)
        self.refused(host, action="install", commit=NEW, id="2")

    def test_previous_refuses_another_build(self):
        host = self.host()
        self.assertEqual(self.refused(host, action="previous", commit=OLDER),
                         "that is not the build before this one")

    def test_the_running_build_is_already_installed(self):
        for action in ("previous", "install"):
            with self.subTest(action=action):
                host = self.host()
                host.stage(OLD)
                host.request(action=action, commit=OLD)
                result = host.run()
                self.assertEqual((result["outcome"], host.log), ("installed", []))
                self.assertEqual(self.refused(host, action="undo"), "nothing to keep or undo")

    def test_a_request_is_not_run_twice(self):
        host = self.host(yardd=False)
        host.request(action="install", commit=NEW, id="deploy-1")
        host.run()
        host.log.clear()
        before = host.result()
        host.request(action="previous", commit=OLD, id="deploy-1")
        self.assertEqual((host.run(), host.log), (before, []))

    def test_a_second_helper_does_nothing(self):
        host = self.host()
        fd = os.open(host.root / "lock", os.O_RDWR | os.O_CREAT, 0o600)
        self.addCleanup(os.close, fd)
        fcntl.flock(fd, fcntl.LOCK_EX)
        host.request(action="install", commit=NEW)
        with self.assertRaises(BlockingIOError):
            host.run()
        self.assertEqual((host.installed(), host.log), (OLD, []))


class InterruptionTests(Case):
    """The helper is killed before and after every change it makes, then run
    again: by hand, or at boot with every service down."""

    def killed_at(self, host, point):
        """Run once, killed at change number `point`. False when it ended first."""
        left = [point]

        def around(real):
            def call(*arguments, **options):
                for before in (True, False):
                    if not before:
                        value = real(*arguments, **options)
                    left[0] -= 1
                    if left[0] == 0:
                        raise Killed
                return value
            return call

        def around_open(real):
            def call(path, flags, *arguments, **options):
                # Only opens that make a file; dying after one leaves it empty.
                fd = real(path, flags, *arguments, **options)
                if flags & os.O_CREAT:
                    left[0] -= 1
                    if left[0] == 0:
                        os.close(fd)
                        raise Killed
                return fd
            return call
        with mock.patch.object(host, "start", around(host.start)), \
             mock.patch.object(host, "stop", around(host.stop)), \
             mock.patch.object(os, "open", around_open(os.open)), \
             mock.patch.object(os, "rename", around(os.rename)), \
             mock.patch.object(os, "unlink", around(os.unlink)), \
             mock.patch.object(os, "mkdir", around(os.mkdir)):
            try:
                host.run()
            except Killed:
                return True
        return False

    def every_kill(self, yardd, prepare, boot):
        ends = set()
        for point in itertools.count(1):
            host = self.host(yardd=yardd)
            prepare(host)
            killed = self.killed_at(host, point)
            host.clock.on_sleep = lambda: None
            with self.subTest(point=point):
                if host.result()["outcome"] == "restored":
                    self.assertEqual({name: up[1] for name, up in host.up.items()},
                                     {name: OLD for name in host.names})
            if boot:
                self.reboot(host)
            operation = host.state().get("operation")
            if operation and operation["step"] != "keeping":
                # Whatever step it was killed at, a service that ends now, and
                # is started again by the service manager, stays down.
                running, host.up = host.up, {}
                self.stays_down(host, "neither finished nor undone")
                host.up = running
            if boot:
                host.log.clear()
                host.run(boot=True)
                self.assertEqual(host.log, [])
                self.assertIsNone(host.state().get("operation"))
                for name in host.names:
                    host.start(name)
            # A request the killed helper had not taken runs now, and is undone
            # on yardd's host since nobody keeps it.
            for _ in range(2):
                host.run()
            outcome = host.result()["outcome"]
            with self.subTest(point=point):
                if outcome is None:
                    # Killed as it took the request, before anything changed.
                    self.assertEqual((host.installed(), host.state()), (OLD, {"installed": OLD}))
                else:
                    self.whole(host, NEW if outcome == "installed" else OLD, outcome)
                    self.assertIn(outcome, ("installed", "restored"))
                self.assertEqual(sorted(path.name for path in (host.root / "bin").iterdir()),
                                 ["yard", "yardd"])
            ends.add(outcome)
            shutil.rmtree(host.root)
            if not killed:
                self.assertGreater(point, 40)
                return ends

    def test_an_install_that_is_kept(self):
        def prepare(host):
            host.request(action="install", commit=NEW)
            host.when_answering(action="keep")
        for boot in (False, True):
            self.assertLessEqual({"installed", "restored"}, self.every_kill(True, prepare, boot))

    def test_an_install_whose_yardd_never_answers(self):
        def prepare(host):
            host.mute.add(NEW)
            host.request(action="install", commit=NEW)
        for boot in (False, True):
            self.assertNotIn("installed", self.every_kill(True, prepare, boot))

    def test_an_install_on_a_lane_host(self):
        def prepare(host):
            host.request(action="install", commit=NEW)
        for boot in (False, True):
            self.assertLessEqual({"installed", "restored"}, self.every_kill(False, prepare, boot))

    def test_an_install_on_a_lane_host_whose_worker_fails(self):
        def prepare(host):
            host.broken.add((WORKER, NEW))
            host.request(action="install", commit=NEW)
        for boot in (False, True):
            self.assertNotIn("installed", self.every_kill(False, prepare, boot))

    def answered(self):
        """A host whose helper died while it waited for keep or undo."""
        host = self.host()
        host.request(action="install", commit=NEW, id="deploy-1")

        def die():
            if host.result()["outcome"] == "answering":
                raise Killed
        host.clock.on_sleep = die
        with self.assertRaises(Killed):
            host.run()
        host.clock.on_sleep = lambda: None
        return host

    def test_a_keep_or_undo_sent_after_the_helper_died_is_honoured(self):
        for action, commit, outcome in (("keep", NEW, "installed"), ("undo", OLD, "restored")):
            with self.subTest(action=action):
                host = self.answered()
                host.request(action=action)
                host.run()
                self.assertEqual(self.whole(host, commit, outcome)["action"], action)

    def test_a_late_keep_and_no_request_are_undone(self):
        for late in (True, False):
            with self.subTest(late=late):
                host = self.answered()
                if late:
                    host.clock.now += update.CONFIRM_SECONDS
                    host.request(action="keep")
                host.run()
                result = self.whole(host, OLD, "restored")
                self.assertEqual((result["id"], result["reason"]),
                                 ("deploy-1", "the helper stopped at step answering"))

    def test_boot_refuses_while_a_service_runs(self):
        host = self.answered()
        with self.assertRaisesRegex(update.Refused, "before the services start"):
            host.run(boot=True)
        self.assertEqual(host.installed(), NEW)

    def test_boot_with_nothing_unfinished_leaves_a_request_alone(self):
        host = self.host()
        host.request(action="install", commit=NEW)
        host.run(boot=True)
        self.assertTrue((host.root / "request/request.json").exists())
        self.assertEqual((host.installed(), host.log), (OLD, []))


class GateTests(Case):
    """Which services may start (D-1358-1). Host.start asks the gate for every
    service that is not up, so each test above also shows that an ordinary
    install, and a by-hand run that finishes an undo, is not blocked by it."""

    def failed_undo(self):
        """A yardd's host rebooted halfway through an install, whose undo at
        boot fails: the saved build has lost a file."""
        host = self.host(names=[YARDD, "yard-role-runner@fiber.service", RUNNER, WORKER])
        host.mute.add(NEW)
        host.request(action="install", commit=NEW, id="deploy-1")

        def die():
            if (host.state().get("operation") or {}).get("step") == "answering" or YARDD in host.up:
                raise Killed
        host.clock.on_sleep = die
        with self.assertRaises(Killed):
            host.run()
        host.clock.on_sleep = lambda: None
        self.reboot(host)
        slot = host.root / f"saved-{host.state()['operation']['slot']}"
        slot.rename(host.root / "away")
        with self.assertRaisesRegex(update.Refused, "run the helper again"):
            host.run(boot=True)
        self.assertEqual((host.up, host.log), ({}, []))
        return host, slot

    def test_an_undo_that_does_not_finish_keeps_the_services_down(self):
        host, slot = self.failed_undo()
        self.stays_down(host, r"the undo failed: .*run: sudo /usr/local/sbin/yard-update$")
        # The one command that retries it. It starts them itself.
        (host.root / "away").rename(slot)
        host.run()
        self.whole(host, OLD, "restored")

    def test_a_request_does_not_start_a_failed_undo_again_and_again(self):
        host, _ = self.failed_undo()
        host.request(action="keep")
        with self.assertRaises(update.Refused):
            host.run()
        self.assertEqual(os.listdir(host.root / "request"), [])
        self.stays_down(host, "the undo failed")

    def test_no_state_starts_the_services(self):
        host = self.host()
        (host.root / "state.json").unlink()
        update.gate(str(host.root), uid=os.getuid())
        update.gate(str(host.root / "missing"), uid=os.getuid())

    def test_a_state_that_cannot_be_read_keeps_the_services_down(self):
        def linked(path):
            path.rename(path.with_name("elsewhere"))
            path.symlink_to("elsewhere")
        for spoil in (lambda path: path.write_text("{"), lambda path: path.write_text("[]"),
                      lambda path: path.write_text('{"operation": 1}'), linked,
                      lambda path: path.chmod(0o666)):
            host = self.host()
            host.up.clear()
            spoil(host.root / "state.json")
            self.stays_down(host, r"state.json cannot be read .*run: sudo /usr/local/sbin/yard-update$")
            # A request is answered, not left to start the helper for ever.
            host.request(action="install", commit=NEW)
            with self.assertRaisesRegex(update.Refused, "state.json cannot be read"):
                host.run()
            self.assertEqual(host.result()["outcome"], "refused")
            self.assertIn("state.json cannot be read", host.result()["reason"])
            self.assertEqual(os.listdir(host.root / "request"), [])
            # Mended, the command the gate names starts all of them.
            (host.root / "state.json").unlink()
            (host.root / "state.json").write_text(json.dumps(
                {"installed": OLD, "operation": None}))
            host.run()
            self.assertEqual(list(host.up), host.names)

    def test_an_install_that_is_decided_starts_the_services(self):
        host = self.host()
        (host.root / "state.json").write_text(json.dumps(
            {"installed": NEW, "operation": {"step": "keeping", "services": None}}))
        update.gate(str(host.root), uid=os.getuid())

    def test_the_gate_closes_when_the_helper_that_opened_it_is_gone(self):
        for step in ("starting", "answering", "restarting"):
            with self.subTest(step=step):
                host = self.host()
                host.up.clear()
                self.patch(Host, "helper", 1)
                (host.root / "state.json").write_text(json.dumps(
                    {"installed": OLD, "operation": {"step": step,
                                                     "services": self.process(42)}}))
                update.gate(str(host.root), uid=os.getuid())
                # Killed, then its pid is another process's, then a reboot.
                Host.helper = None
                self.stays_down(host, f"it stopped at step {step}")
                Host.helper = 2
                self.stays_down(host, f"it stopped at step {step}")
                Host.helper = 1
                update.gate(str(host.root), uid=os.getuid())
                self.reboot(host)
                self.stays_down(host, f"it stopped at step {step}")

    def test_a_refused_config_answers_the_request_and_stops_no_service(self):
        host = self.host()
        host.up.clear()
        host.request(action="install", commit=NEW, id="deploy-1")
        with update.opened(os.open(host.root, os.O_RDONLY)) as root, \
             mock.patch.object(update.os, "geteuid", return_value=0), \
             mock.patch.object(update, "refuse_waiting",
                               lambda fd, reason, real=update.refuse_waiting:
                               real(fd, reason, os.getuid())), \
             mock.patch.object(update, "absolute_directory", lambda path: os.dup(root)), \
             mock.patch.object(update, "config",
                               side_effect=update.Refused("helper config key 'repo' is wrong")):
            with self.assertRaisesRegex(update.Refused, "'repo'"):
                update.main(["--boot"])
            self.assertEqual(os.listdir(host.root / "request"), ["request.json"])
            with self.assertRaisesRegex(update.Refused, "'repo'"):
                update.main([])
        result = host.result()
        self.assertEqual((result["id"], result["outcome"], result["reason"]),
                         ("deploy-1", "refused", "helper config key 'repo' is wrong"))
        self.assertEqual(os.listdir(host.root / "request"), [])
        for name in host.names:
            host.start(name)


    def test_a_run_with_nothing_to_do_starts_only_what_is_down(self):
        host = self.host()
        host.stop(WORKER)
        host.log.clear()
        host.run()
        self.assertEqual(host.log, [("start", WORKER)])
        # launchd tries again by itself, and any change of the request folder
        # starts the helper there: it leaves a daemon somebody unloaded alone.
        host.settings["platform"] = "macos"
        host.stop(WORKER)
        host.log.clear()
        host.run()
        self.assertEqual(host.log, [])


class CheckTests(Case):
    """`--check`, which install-update-helper.sh ends with."""

    def check(self, host, **changes):
        account = mock.Mock(pw_uid=os.getuid())
        settings = dict(host.settings, **changes)
        with update.opened(os.open(host.root, os.O_RDONLY)) as root, \
             mock.patch.object(update.pwd, "getpwnam", return_value=account) as named, \
             mock.patch.object(update, "config", return_value=settings):
            wrong = update.check(root, root, os.getuid())
        named.assert_called_once_with("yard" if host.yardd else "yard-worker")
        return wrong

    def test_a_whole_host_is_accepted(self):
        for yardd in (True, False):
            self.assertEqual(self.check(self.host(yardd=yardd)), [])

    def test_every_problem_is_named(self):
        host = self.host()
        (host.root / "request").chmod(0o770)
        (host.root / "bin/yardd").chmod(0o777)
        (host.root / "share/build.md").unlink()
        (host.root / "share/build.md").symlink_to("/dev/null")
        (host.root / "data/yard.db").unlink()
        (host.root / "state.json").write_text("{")
        wrong = self.check(host, request_uid=os.getuid())
        for what in ("state.json", "request", str(host.root / "bin/yardd"),
                     str(host.root / "share/build.md"), "the store"):
            with self.subTest(what=what):
                self.assertEqual(len([line for line in wrong if line.startswith(what + ":")]), 1)
        self.assertEqual(len(wrong), 5)

    def test_a_lock_or_result_the_helper_would_refuse_is_named(self):
        def linked(path):
            path.rename(path.with_name("elsewhere"))
            path.symlink_to("elsewhere")
        for name, text in (("lock", ""), ("result.json", '{"id": "deploy-1"}')):
            for spoil in (None, linked, lambda path: path.chmod(0o666),
                          lambda path: (path.unlink(), path.mkdir())):
                with self.subTest(name=name, spoil=spoil):
                    host = self.host()
                    path = host.root / name
                    path.write_text(text)
                    self.assertEqual(self.check(host), [])
                    if spoil:
                        spoil(path)
                        wrong = self.check(host)
                        self.assertEqual([line.split(":")[0] for line in wrong], [name])
        (host.root / "result.json").rmdir()
        (host.root / "result.json").write_text("[]")
        self.assertEqual(self.check(host), ["result.json: is not an object"])

    def test_only_the_hosts_own_account_may_ask(self):
        # Root gave request/ to another account than the one the config names.
        host = self.host(yardd=False)
        wrong = self.check(host, request_uid=os.getuid() + 1)
        self.assertTrue(any("is not the uid of yard-worker" in line for line in wrong))
        self.assertTrue(any(line.startswith("request:") for line in wrong))


class ProcessTests(unittest.TestCase):
    """What the gate knows the helper by, on real processes."""

    def test_a_process_is_itself_until_it_is_killed(self):
        child = update.subprocess.Popen(["sleep", "60"])
        self.addCleanup(child.wait)
        self.addCleanup(child.kill)
        seen = update.process(child.pid)
        self.assertEqual(json.loads(json.dumps(seen)), update.process(child.pid))
        self.assertNotEqual(seen, update.process(os.getpid()))
        child.kill()
        # Dead, but not collected: it still has its pid.
        os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOWAIT)
        with self.assertRaisesRegex(update.Refused, "no such process"):
            update.process(child.pid)
        child.wait()
        with self.assertRaisesRegex(update.Refused, "no such process"):
            update.process(child.pid)

    def test_a_macs_process_is_read_from_ps(self):
        def shown(output):
            done = update.subprocess.CompletedProcess([], 0, output, b"")
            with mock.patch.object(update.sys, "platform", "darwin"), \
                 mock.patch.object(update, "boot_id", return_value="boot"), \
                 mock.patch.object(update.subprocess, "run", return_value=done):
                return update.process(42)
        self.assertEqual(shown(b"Ss   Tue Dec  1 07:42:00 2026    \n"),
                         {"boot": "boot", "pid": 42, "started": "Tue Dec 1 07:42:00 2026"})
        for output in (b"", b"Z    Tue Dec  1 07:42:00 2026\n"):
            with self.assertRaises(update.Refused):
                shown(output)


class ServicesTests(unittest.TestCase):
    def shown(self, target, output, code=0):
        services = update.Services(target)
        done = update.subprocess.CompletedProcess([], code, output, b"")
        with mock.patch.object(update.subprocess, "run", return_value=done) as run:
            return services.pid("name"), run.call_args.args[0]

    def test_systemd_pid_is_of_an_active_unit_only(self):
        pid, command = self.shown("linux", b"MainPID=42\nActiveState=active\n")
        self.assertEqual(pid, 42)
        self.assertEqual(command, ("systemctl", "show", "-p", "ActiveState", "-p", "MainPID",
                                   "--", "name"))
        self.assertIsNone(self.shown("linux", b"MainPID=0\nActiveState=failed\n")[0])
        self.assertIsNone(self.shown("linux", b"MainPID=42\nActiveState=activating\n")[0])

    def test_launchd_pid(self):
        pid, command = self.shown("macos", b"system/name = {\n\tstate = running\n\tpid = 42\n}\n")
        self.assertEqual((pid, command), (42, ("launchctl", "print", "system/name")))
        self.assertIsNone(self.shown("macos", b"system/name = {\n\tstate = waiting\n}\n")[0])
        self.assertIsNone(self.shown("macos", b"", code=113)[0])

    def test_launchd_stop_waits_and_start_retries(self):
        services = update.Services("macos")
        with mock.patch.object(update.time, "sleep"), \
             mock.patch.object(services, "call") as call:
            with mock.patch.object(services, "loaded", side_effect=[True, True, False]):
                services.stop("name")
            call.assert_called_once_with("launchctl", "bootout", "system/name", check=False)
            with mock.patch.object(services, "loaded", side_effect=[False, False, False, True]):
                services.start("name")
            self.assertEqual(call.call_args.args[-1], "/Library/LaunchDaemons/name.plist")
            with mock.patch.object(services, "loaded", return_value=False), \
                 self.assertRaises(update.Refused):
                services.start("name")


@unittest.skipUnless(hasattr(os, "O_PATH"), "yardd's host is Linux")
class AskTests(unittest.TestCase):
    def setUp(self):
        # The temp folder's parents are not yard's. The walk itself is real.
        patcher = mock.patch.object(update, "owned", lambda *arguments, **options: None)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_a_link_in_the_socket_path_is_not_followed(self):
        with tempfile.TemporaryDirectory() as temp:
            temp = os.path.realpath(temp)
            os.mkdir(temp + "/real")
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(temp + "/real/s")
                server.listen()
                server.setblocking(False)
                os.symlink("s", temp + "/real/link")
                os.symlink("real", temp + "/parent")
                for path in ("/real/link", "/parent/s"):
                    with self.subTest(path=path), \
                         self.assertRaisesRegex(update.Refused, "'socket'.* a link"):
                        update.ask_build(temp + path, os.getuid())
                with self.assertRaises(update.Refused):
                    update.ask_build(temp + "/real/s", os.getuid() + 1)
                with self.assertRaises(BlockingIOError):
                    server.accept()

    def test_a_path_replaced_after_the_check_is_not_connected_to(self):
        with tempfile.TemporaryDirectory() as temp:
            path = os.path.realpath(temp) + "/s"
            with socket.socket(socket.AF_UNIX) as checked, \
                 socket.socket(socket.AF_UNIX) as other:
                checked.bind(path)
                checked.listen()
                checked.setblocking(False)
                other.bind(path + "-other")
                other.listen()
                other.setblocking(False)
                real = update.open_socket

                def replaced(*arguments):
                    fd = real(*arguments)
                    os.unlink(path)
                    os.symlink(path + "-other", path)
                    return fd
                with mock.patch.object(update, "open_socket", replaced):
                    self.assertIsNone(update.ask_build(path, os.getuid()))
                checked.accept()[0].close()
                with self.assertRaises(BlockingIOError):
                    other.accept()

    def test_the_line_yardd_answers(self):
        """The same bytes as `BUILD_QUERY` in src/service/server.rs."""
        with tempfile.TemporaryDirectory() as temp:
            path = os.path.realpath(temp) + "/s"
            self.assertIsNone(update.ask_build(path, os.getuid()))
            with socket.socket(socket.AF_UNIX) as server:
                server.bind(path)
                server.listen()
                got = []

                def serve():
                    for answer in (b'{"build":"aaaaaaaaaaaa"}\n', b'{"exit":2}\n', b""):
                        peer, _ = server.accept()
                        with peer:
                            got.append(peer.recv(100))
                            peer.sendall(answer)
                thread = threading.Thread(target=serve)
                thread.start()
                self.assertEqual([update.ask_build(path, os.getuid()) for _ in range(3)],
                                 ["aaaaaaaaaaaa", None, None])
                thread.join()
                self.assertEqual(got, [b'{"build":true}\n'] * 3)


if __name__ == "__main__":
    unittest.main()
