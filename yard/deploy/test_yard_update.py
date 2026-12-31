"""Hermetic fetch-helper tests: no GitHub, service, sudo or installed build."""

import copy
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import stat
import tempfile
import unittest
from unittest import mock
import zipfile

SPEC = importlib.util.spec_from_file_location("yard_update", Path(__file__).with_name("yard-update.py"))
update = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(update)
COMMIT = "a" * 40
OLD = "b" * 40
# Made up, in the shape of a GitHub installation token of today: `ghs_`, seven
# digits, `_`, then three dotted parts, the last with `-` and `_`.
TODAYS_TOKEN = "ghs_1234567_" + ".".join(("a" * 36, "b" * 254, "c-d_" * 10 + "eee"))


def archive(version=COMMIT[:12], extra=None):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as output:
        files = {"yard": f"#!/bin/sh\nprintf 'yard 0.1.0+{version}\\n'\n",
                 "yardd": "not executed", "briefs/build.md": "brief"}
        for name, value in files.items():
            output.writestr(name, value)
        if extra:
            output.writestr(*extra)
    return data.getvalue()


def mac_run(conclusion, status="completed", run=1, suite=1):
    return {"name": "check-macos", "status": status, "conclusion": conclusion,
            "id": run, "check_suite": {"id": suite}}


class FakeGitHub:
    def __init__(self, data=None):
        self.data = archive() if data is None else data
        self.commits = [{"sha": COMMIT}]
        self.runs = [{"id": 42, "workflow_id": 7, "head_sha": COMMIT, "head_branch": "main",
                      "event": "push", "status": "completed", "conclusion": "success",
                      "name": "yard", "path": update.WORKFLOW, "repository": {"id": 9}}]
        self.checks = [mac_run("success")]
        self.statuses = []
        self.workflow = {"name": "yard", "path": update.WORKFLOW}
        self.artifacts = [{"id": 123, "name": "yard-release-linux", "expired": False,
                           "digest": "sha256:" + hashlib.sha256(self.data).hexdigest(),
                           "workflow_run": {"id": 42, "head_sha": COMMIT,
                                            "head_branch": "main", "repository_id": 9,
                                            "head_repository_id": 9}}]
        self.calls = []

    def get(self, path):
        self.calls.append(path)
        if path.startswith("/commits?"):
            return self.commits
        if path == "/actions/workflows/7":
            return self.workflow
        raise AssertionError(path)

    def pages(self, path, key):
        self.calls.append(path)
        return {"workflow_runs": self.runs, "check_runs": self.checks,
                "statuses": self.statuses, "artifacts": self.artifacts}[key]

    def download(self, artifact_id):
        self.calls.append(("download", artifact_id))
        return self.data


class FetchTests(unittest.TestCase):
    def setUp(self):
        # Provision root-style fixtures regardless of a lane's shared umask.
        old_mask = os.umask(0o022)
        self.addCleanup(os.umask, old_mask)
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.cwd = os.open(".", os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, self.cwd)
        self.addCleanup(os.fchdir, self.cwd)
        self.fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, self.fd)
        (self.root / "request").mkdir(mode=0o700)
        (self.root / "builds").mkdir()
        self.installed = self.root / "installed"
        self.installed.mkdir()
        for name in ("yard", "yardd", "store", "briefs"):
            (self.installed / name).write_text("old " + name)
        (self.root / "state.json").write_text(json.dumps({"installed": OLD}))
        self.baseline = self.snapshot()
        self.settings = {"repo": "owner/repo", "platform": "linux", "request_uid": os.getuid()}
        self.github = FakeGitHub()
        self.value = {"id": "deploy-1-1", "action": "fetch", "commit": COMMIT, "token": "ghp_secret"}

    def snapshot(self):
        return {str(p.relative_to(self.root)): p.read_bytes()
                for p in self.root.rglob("*") if p.is_file() and
                (p.is_relative_to(self.installed) or p.name == "state.json")}

    def run_helper(self, value=None):
        path = self.root / "request/request.json"
        if not path.exists() and not path.is_symlink():
            path.write_text(json.dumps(self.value if value is None else value))
        helper = update.Helper(self.fd, self.settings, uid=os.getuid())
        helper.run(lambda repo, token: self.github)
        result = json.loads((self.root / "result.json").read_text())
        self.assertEqual(self.snapshot(), self.baseline)
        self.assertFalse(path.exists())
        self.assertNotIn("ghp_secret", json.dumps(result))
        return result

    def refused(self):
        # Each matrix row must exercise the helper, not the idempotent replay.
        (self.root / "result.json").unlink(missing_ok=True)
        result = self.run_helper()
        self.assertEqual(result["outcome"], "refused")
        self.assertEqual(result["running"], OLD)
        self.assertEqual(list((self.root / "builds").iterdir()), [])

    def test_each_host_fetches_its_own_platform_artifact(self):
        original = self.github.artifacts[0]
        self.github.artifacts = [dict(original, id=i, name="yard-release-" + platform)
                                 for i, platform in enumerate(("linux", "linux-arm64", "macos"), 1)]
        for i, platform in enumerate(("linux", "linux-arm64", "macos"), 1):
            with self.subTest(platform=platform):
                root = self.root / platform
                root.mkdir()
                (root / "request").mkdir(mode=0o700)
                (root / "builds").mkdir()
                (root / "request/request.json").write_text(json.dumps(self.value))
                with update.opened(os.open(root, os.O_RDONLY | os.O_DIRECTORY)) as fd:
                    helper = update.Helper(fd, dict(self.settings, platform=platform), uid=os.getuid())
                    helper.run(lambda repo, token: self.github)
                self.assertEqual(json.loads((root / "result.json").read_text())["outcome"], "fetched")
                self.assertEqual(self.github.calls[-1], ("download", i))

    def test_verified_artifact_is_staged_and_version_checked(self):
        with mock.patch.object(update.subprocess, "run", wraps=update.subprocess.run) as run:
            result = self.run_helper()
        self.assertEqual(result["outcome"], "fetched")
        self.assertEqual(result["running"], OLD)
        self.assertEqual(run.call_count, 1)
        self.assertEqual(run.call_args.args[0][1:], ["--version"])
        build = self.root / "builds" / COMMIT
        metadata = json.loads((build / "verified.json").read_text())
        self.assertEqual(metadata["digest"], self.github.artifacts[0]["digest"])
        self.assertEqual(metadata["run"], 42)
        self.assertEqual(metadata["artifact"], 123)
        self.assertEqual(metadata["commit"], COMMIT)
        self.assertGreater(metadata["fetched_at"], 0)
        # yardd's user runs its config check from here.
        self.assertEqual(stat.S_IMODE(build.stat().st_mode), 0o755)
        self.assertEqual(stat.S_IMODE((build / "yard").stat().st_mode), 0o755)
        self.assertEqual(stat.S_IMODE((self.root / "result.json").stat().st_mode), 0o644)

    def test_missing_request_preserves_result_and_replay(self):
        original = self.run_helper()
        result_path = self.root / "result.json"
        original_bytes = result_path.read_bytes()
        calls = list(self.github.calls)
        helper = update.Helper(self.fd, {**self.settings, "services": []}, uid=os.getuid())
        helper.run(lambda repo, token: self.github)
        self.assertEqual(result_path.read_bytes(), original_bytes)
        self.assertEqual(self.github.calls, calls)
        self.assertEqual(self.run_helper(), original)
        self.assertEqual(self.github.calls, calls)

    def test_a_token_in_todays_shape_is_fetched_with(self):
        self.value["token"] = TODAYS_TOKEN
        result = self.run_helper()
        self.assertEqual(result["outcome"], "fetched")
        self.assertNotIn(TODAYS_TOKEN, json.dumps(result))

    def test_a_token_with_other_characters_is_refused(self):
        for token in ("", " ", "ghs_a b", "ghs_a\n", "ghs_a\r\nX: y", "ghs_a\tb",
                      "ghs_a\0", "ghs_a\x7f", "ghs_a+b", "ghs_a/b", "ghs_é", 1, None):
            with self.subTest(token=token):
                self.value["token"] = token
                self.refused()
        self.assertEqual(self.github.calls, [])

    def test_non_main_commit(self):
        self.github.commits = [{"sha": OLD}]
        self.refused()

    def test_only_last_fifty_commits_count(self):
        self.github.commits = [{"sha": OLD}] * 50 + [{"sha": COMMIT}]
        self.refused()

    def test_short_and_non_hex_commits(self):
        for commit in ("a" * 12, "g" * 40, "../" + "a" * 37, 1):
            with self.subTest(commit=commit):
                self.value["commit"] = commit
                self.refused()
        self.assertEqual(self.github.calls, [])

    def test_red_or_unfinished_push_runs(self):
        for field, value in (("conclusion", "failure"), ("conclusion", "cancelled"),
                             ("conclusion", "skipped"), ("status", "queued"),
                             ("status", "in_progress")):
            with self.subTest(field=field, value=value):
                original = copy.deepcopy(self.github.runs)
                self.github.runs[0][field] = value
                self.refused()
                self.github.runs = original

    def test_missing_push_run(self):
        self.github.runs = []
        self.refused()

    def test_pull_request_and_other_workflow_and_wrong_commit(self):
        for field, value in (("event", "pull_request"), ("name", "other"),
                             ("path", ".github/workflows/other.yml"),
                             ("head_sha", OLD), ("head_branch", "topic")):
            with self.subTest(field=field):
                original = copy.deepcopy(self.github.runs)
                self.github.runs[0][field] = value
                self.refused()
                self.github.runs = original

    def test_workflow_identity_is_verified_independently(self):
        self.github.workflow["path"] = ".github/workflows/other.yml"
        self.refused()

    def test_another_red_push_run_is_not_ignored(self):
        red = copy.deepcopy(self.github.runs[0])
        red.update(id=43, name="other", conclusion="failure")
        self.github.runs.append(red)
        self.refused()

    def test_red_and_pending_checks(self):
        for status, conclusion in (("completed", "failure"), ("queued", None)):
            with self.subTest(status=status):
                self.github.checks = [{"status": status, "conclusion": conclusion}]
                self.refused()
        self.github.checks = []
        self.refused()

    def test_a_mac_takes_only_a_commit_a_mac_has_passed(self):
        # An unfinished check-macos holds no Linux host; a failed one holds every host.
        original = self.github.artifacts[0]
        self.github.artifacts = [dict(original, name="yard-release-" + platform)
                                 for platform in ("linux", "macos")]
        green = {"name": "check", "status": "completed", "conclusion": "success"}
        cases = {
            "unfinished": ([mac_run(None, "in_progress")], "fetched", "refused"),
            "not run": ([], "fetched", "refused"),
            "skipped": ([mac_run("skipped")], "fetched", "refused"),
            "failed": ([mac_run("failure")], "refused", "refused"),
            "passed, then skipped": ([mac_run("success"), mac_run("skipped", run=2, suite=2)],
                                     "fetched", "fetched"),
        }
        for case, (mac, *outcomes) in cases.items():
            self.github.checks = [green, *mac]
            for platform, outcome in zip(("linux", "macos"), outcomes):
                with self.subTest(case=case, platform=platform):
                    root = self.root / f"{case}-{platform}"
                    root.mkdir()
                    (root / "request").mkdir(mode=0o700)
                    (root / "builds").mkdir()
                    (root / "request/request.json").write_text(json.dumps(self.value))
                    with update.opened(os.open(root, os.O_RDONLY | os.O_DIRECTORY)) as fd:
                        helper = update.Helper(fd, dict(self.settings, platform=platform), uid=os.getuid())
                        helper.run(lambda repo, token: self.github)
                    self.assertEqual(json.loads((root / "result.json").read_text())["outcome"], outcome)

    def test_red_and_pending_commit_statuses(self):
        for state in ("failure", "error", "pending"):
            with self.subTest(state=state):
                self.github.statuses = [{"context": "yard/ci", "state": state}]
                self.refused()

    def test_wrong_artifact_provenance(self):
        for field, value in (("id", 43), ("head_sha", OLD), ("head_branch", "topic"),
                             ("repository_id", 10), ("head_repository_id", 10)):
            with self.subTest(field=field):
                original = copy.deepcopy(self.github.artifacts)
                self.github.artifacts[0]["workflow_run"][field] = value
                self.refused()
                self.github.artifacts = original

    def test_missing_expired_or_ambiguous_artifact(self):
        original = copy.deepcopy(self.github.artifacts)
        for artifacts in ([], original * 2, [dict(original[0], expired=True)],
                          [dict(original[0], name="yard-release-macos")]):
            with self.subTest(artifacts=artifacts):
                self.github.artifacts = artifacts
                self.refused()

    def test_digest_mismatch_or_missing(self):
        for digest in (None, "sha256:" + "0" * 64, "md5:abc", ""):
            with self.subTest(digest=digest):
                self.github.artifacts[0]["digest"] = digest
                with mock.patch.object(update.subprocess, "run") as run:
                    self.refused()
                run.assert_not_called()

    def test_missing_or_extra_request_fields(self):
        original = self.value.copy()
        for field in original:
            with self.subTest(missing=field):
                self.value = {k: v for k, v in original.items() if k != field}
                self.refused()
        for field in ("path", "url", "command"):
            with self.subTest(extra=field):
                self.value = dict(original, **{field: "untrusted"})
                self.refused()
        self.assertEqual(self.github.calls, [])

    def test_a_build_too_old_to_install_is_fetched_again(self):
        now = 1_000_000
        clock = mock.patch.object(update.time, "time", lambda: now)
        clock.start()
        self.addCleanup(clock.stop)
        self.run_helper()
        build = self.root / "builds" / COMMIT
        for age, outcome, fetched in ((60, "refused", 1_000_000),
                                      (update.DAY, "refused", 1_000_000),
                                      (update.DAY + 1, "fetched", 1_000_000 + update.DAY + 1)):
            with self.subTest(age=age):
                now = 1_000_000 + age
                (self.root / "result.json").unlink()
                self.assertEqual(self.run_helper()["outcome"], outcome)
                self.assertEqual(json.loads((build / "verified.json").read_text())["fetched_at"],
                                 fetched)
        self.assertEqual([path.name for path in (self.root / "builds").iterdir()], [COMMIT])

    def test_symlink_request_is_not_read_or_followed(self):
        target = self.root / "secret"
        target.write_text(json.dumps(self.value))
        (self.root / "request/request.json").symlink_to(target)
        self.refused()
        self.assertEqual(json.loads(target.read_text()), self.value)
        self.assertEqual(self.github.calls, [])

    def test_wrong_owner_request(self):
        path = self.root / "request/request.json"
        path.write_text(json.dumps(self.value))
        inode = path.stat().st_ino
        fstat = os.fstat

        def wrong_owner(fd):
            info = fstat(fd)
            if info.st_ino == inode:
                values = list(info)
                values[4] = os.getuid() + 1
                return os.stat_result(values)
            return info

        with mock.patch.object(update.os, "fstat", side_effect=wrong_owner):
            self.refused()
        self.assertEqual(self.github.calls, [])

    def test_hardlink_fifo_and_oversize_requests(self):
        path = self.root / "request/request.json"
        target = self.root / "secret"
        target.write_text(json.dumps(self.value))
        os.link(target, path)
        self.refused()
        os.mkfifo(path)
        self.refused()
        path.write_bytes(b" " * 65537)
        self.refused()
        self.assertEqual(self.github.calls, [])

    def test_duplicate_json_keys(self):
        (self.root / "request/request.json").write_text('{"id":"first","id":"second"}')
        self.refused()

    def test_repeated_request_id_does_not_download_again(self):
        result = self.run_helper()
        calls = list(self.github.calls)
        self.assertEqual(self.run_helper(), result)
        self.assertEqual(self.github.calls, calls)

    def test_wrong_version_or_timeout_is_never_staged(self):
        self.github = FakeGitHub(archive(version=OLD[:12]))
        self.refused()
        self.github = FakeGitHub(archive())
        with mock.patch.object(update.subprocess, "run", side_effect=update.subprocess.TimeoutExpired("yard", 300)):
            self.refused()

    def test_archive_paths_symlinks_and_extra_files(self):
        link = zipfile.ZipInfo("briefs/link.md")
        link.create_system = 3
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        for name, body in (("../escape", "bad"), ("/absolute", "bad"),
                           ("briefs/../escape", "bad"), ("yard-update", "bad"),
                           (link, "/etc/passwd")):
            with self.subTest(name=name):
                self.github = FakeGitHub(archive(extra=(name, body)))
                self.refused()

    def test_incomplete_and_duplicate_archives(self):
        data = io.BytesIO()
        with zipfile.ZipFile(data, "w") as output:
            output.writestr("yard", "incomplete")
        self.github = FakeGitHub(data.getvalue())
        self.refused()
        with self.assertWarns(UserWarning):
            self.github = FakeGitHub(archive(extra=("briefs/build.md", "duplicate")))
        with mock.patch.object(update.subprocess, "run") as run:
            self.refused()
        run.assert_not_called()

    def test_builds_directory_symlink(self):
        (self.root / "builds").rmdir()
        (self.root / "builds").symlink_to(self.installed, target_is_directory=True)
        result = self.run_helper()
        self.assertEqual(result["outcome"], "refused")

    def test_staged_commit_symlink_does_not_overwrite_target(self):
        (self.root / "builds" / COMMIT).symlink_to(self.installed, target_is_directory=True)
        result = self.run_helper()
        self.assertEqual(result["outcome"], "refused")
        self.assertTrue((self.root / "builds" / COMMIT).is_symlink())
        self.assertEqual(len(list((self.root / "builds").iterdir())), 1)

    def test_root_owned_directories_refuse_writable_modes_and_wrong_owner(self):
        for mode in (0o777, 0o775):
            (self.root / "result.json").unlink(missing_ok=True)
            os.chmod(self.root / "builds", mode)
            self.assertEqual(self.run_helper()["outcome"], "refused")
        os.chmod(self.root / "builds", 0o755)
        with self.assertRaises(update.Refused):
            update.directory("builds", self.fd, os.getuid() + 1)


class ConfigAndNetworkTests(unittest.TestCase):
    def test_root_file_reader_refuses_owners_links_and_writable_files(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            path = root / "yard-update.json"
            path.write_text("{}")
            path.chmod(0o600)
            fd = os.open(temp, os.O_RDONLY | os.O_DIRECTORY)
            self.addCleanup(os.close, fd)
            self.assertEqual(update.read_file(fd, path.name, os.getuid()), {})
            with self.assertRaises(update.Refused):
                update.read_file(fd, path.name, os.getuid() + 1)
            path.chmod(0o666)
            with self.assertRaises(update.Refused):
                update.read_file(fd, path.name, os.getuid())
            (root / "link").symlink_to(path)
            with self.assertRaises(OSError):
                update.read_file(fd, "link", os.getuid())
            (root / "directory-link").symlink_to(root, target_is_directory=True)
            with self.assertRaises(OSError):
                update.directory("directory-link", fd, os.getuid())

    def test_action_specific_fields_and_identifiers(self):
        for action in ("keep", "undo"):
            value = {"id": "deploy-1", "action": action}
            self.assertEqual(update.request(value), value)
            for field in ("commit", "token"):
                with self.subTest(action=action, field=field):
                    with self.assertRaises(update.Refused):
                        update.request({"id": "deploy-1", "action": action, field: COMMIT})
        for action in ("install", "previous"):
            value = {"id": "deploy-1", "action": action, "commit": COMMIT}
            self.assertEqual(update.request(value), value)
            self.assertEqual(update.request(dict(value, review_left_out=True)),
                             dict(value, review_left_out=True))
            for wrong in (dict(value, token="secret"), {"id": "deploy-1", "action": action},
                          dict(value, review_left_out=False), dict(value, review_left_out=1),
                          dict(value, review_left_out=None)):
                with self.subTest(wrong=wrong), self.assertRaises(update.Refused):
                    update.request(wrong)
        for identifier in ("../escape", "", 123, "a" * 129):
            with self.subTest(identifier=identifier), self.assertRaises(update.Refused):
                update.request({"id": identifier, "action": "keep"})

    LANE = {"repo": "owner/repo", "request_uid": 123, "platform": "linux",
            "binaries": "/usr/local/bin", "briefs": "/usr/local/share/yard/briefs",
            "services": ["yard-runner.service", "yard-worker.service"]}
    YARDD = dict(LANE, services=["yardd.service"], store="/var/lib/yard/yard.db",
                 socket="/run/yard/yardd.sock")
    MAC = dict(LANE, platform="macos", services=["dev.yard.runner", "dev.yard.worker"])

    def config(self, value):
        host = {"macos": ("Darwin", "arm64"), "linux": ("Linux", "x86_64"),
                "linux-arm64": ("Linux", "aarch64")}[value["platform"]]
        with mock.patch.object(update.platform, "system", return_value=host[0]), \
             mock.patch.object(update.platform, "machine", return_value=host[1]), \
             mock.patch.object(update, "read_file", return_value=copy.deepcopy(value)) as read:
            result = update.config(0)
            read.assert_called_once_with(0, "yard-update.json", 0)
            return result

    def test_config_of_each_kind_of_host(self):
        for good in (self.LANE, self.YARDD, self.MAC,
                     dict(self.LANE, platform="linux-arm64"),
                     dict(self.YARDD, platform="linux-arm64")):
            with self.subTest(good=good):
                self.assertEqual(self.config(good), dict(good, migrate_minutes=15))
        self.assertEqual(self.config(dict(self.YARDD, migrate_minutes=40))["migrate_minutes"], 40)
        for source in ("ci", "release"):
            with self.subTest(source=source):
                self.assertEqual(self.config(dict(self.LANE, source=source))["source"], source)
        for source in ("other", None):
            with self.subTest(source=source), self.assertRaisesRegex(update.Refused, "'source'"):
                self.config(dict(self.LANE, source=source))

    def test_arm_config_refuses_another_hosts_platform(self):
        for configured in ("linux", "macos"):
            with self.subTest(configured=configured), \
                 mock.patch.object(update.platform, "system", return_value="Linux"), \
                 mock.patch.object(update.platform, "machine", return_value="aarch64"), \
                 mock.patch.object(update, "read_file", return_value=dict(self.LANE, platform=configured)), \
                 self.assertRaisesRegex(update.Refused, "'platform'"):
                update.config(0)

    def test_config_refusals_name_the_key(self):
        for key in self.LANE:
            if key != "platform":
                with self.subTest(missing=key):
                    value = {k: v for k, v in self.LANE.items() if k != key}
                    with self.assertRaisesRegex(update.Refused, f"missing .*'{key}'"):
                        self.config(value)
        for good, changes, message in (
                (self.LANE, {"url": "https://example.invalid"}, "unknown .*'url'"),
                (self.LANE, {"store": "/var/lib/yard/yard.db"}, "missing .*'socket'"),
                (self.LANE, {"socket": "/run/yard/yardd.sock"}, "missing .*'store'"),
                (self.MAC, {"store": "/a/b", "socket": "/a/c"}, "'store' and 'socket'.*macOS"),
                (self.LANE, {"repo": "../owner/repo"}, "'repo'"),
                (self.LANE, {"request_uid": 0}, "'request_uid'"),
                (self.LANE, {"request_uid": True}, "'request_uid'"),
                (self.LANE, {"binaries": "usr/local/bin"}, "'binaries'"),
                (self.LANE, {"briefs": "/usr/local/../briefs"}, "'briefs'"),
                (self.YARDD, {"store": "yard.db"}, "'store'"),
                (self.YARDD, {"socket": 7}, "'socket'"),
                (self.LANE, {"services": []}, "'services'"),
                (self.LANE, {"services": "yard-worker.service"}, "'services'"),
                (self.LANE, {"services": ["--force.service"]}, "'services'"),
                (self.LANE, {"services": ["a.service", "a.service"]}, "'services'"),
                (self.YARDD, {"services": ["yard-worker.service"]}, "'services'.*yardd.service"),
                (self.LANE, {"migrate_minutes": 0}, "'migrate_minutes'")):
            with self.subTest(changes=changes):
                with self.assertRaisesRegex(update.Refused, message):
                    self.config(dict(good, **changes))
        with mock.patch.object(update.platform, "system", return_value="Linux"), \
             mock.patch.object(update.platform, "machine", return_value="x86_64"), \
             mock.patch.object(update, "read_file", return_value=dict(self.MAC)), \
             self.assertRaisesRegex(update.Refused, "'platform'"):
            update.config(0)

    def test_pagination_collects_every_run(self):
        github = update.GitHub("owner/repo", "secret")
        with mock.patch.object(github, "get", side_effect=[
                {"total_count": 2, "workflow_runs": [1]},
                {"total_count": 2, "workflow_runs": [2]}]) as get:
            self.assertEqual(github.pages("/actions/runs?event=push", "workflow_runs"), [1, 2])
            self.assertIn("&per_page=100&page=2", get.call_args.args[0])

    def test_download_redirect_does_not_leak_token(self):
        github = update.GitHub("owner/repo", "secret")
        redirect = update.urllib.error.HTTPError("api", 302, "redirect",
                    {"Location": "https://storage.example.invalid/signed"}, None)
        response = mock.MagicMock()
        response.read.return_value = b"archive"
        with mock.patch.object(github, "open", side_effect=redirect), \
             mock.patch.object(github.opener, "open", return_value=response) as opened:
            self.assertEqual(github.download(123), b"archive")
            opened.assert_called_once_with("https://storage.example.invalid/signed", timeout=60)

    def test_non_https_download_redirect_is_refused(self):
        github = update.GitHub("owner/repo", "secret")
        redirect = update.urllib.error.HTTPError("api", 302, "redirect",
                    {"Location": "http://example.invalid/signed"}, None)
        with mock.patch.object(github, "open", side_effect=redirect), \
             mock.patch.object(github.opener, "open") as opened:
            with self.assertRaises(update.Refused):
                github.download(123)
            opened.assert_not_called()


if __name__ == "__main__":
    unittest.main()
