"""Hermetic tests for public-release fetches and their network boundary."""

import hashlib
import io
import json
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
import urllib.error
from unittest import mock

import test_yard_update as fixtures

update = fixtures.update
COMMIT = fixtures.COMMIT


def archive(version=COMMIT[:12], extra=None):
    result = io.BytesIO()
    files = {"yard": f"#!/bin/sh\nprintf 'yard 0.1.0+{version}\\n'\n".encode(),
             "yardd": b"binary", "briefs/build.md": b"brief",
             "deploy/yard-update.py": b"not installed"}
    with tarfile.open(fileobj=result, mode="w:gz") as tar:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
        if extra:
            tar.addfile(extra)
    return result.getvalue()


class FakeRelease:
    def __init__(self):
        self.data = archive()
        self.sum = hashlib.sha256(self.data).hexdigest()
        self.draft = False
        self.sha = COMMIT
        self.missing = False

    def listing(self, path):
        if path == "/releases":
            return [] if self.missing else [{"id": 7, "tag_name": "v1", "draft": self.draft}]
        return [{"id": 1, "name": "SHA256SUMS", "state": "uploaded"},
                {"id": 2, "name": "yard-linux-x86_64.tar.gz", "state": "uploaded"}]

    def get(self, path):
        return {"sha": self.sha}

    def asset(self, asset_id, limit):
        return (f"{self.sum}  yard-linux-x86_64.tar.gz\n".encode()
                if asset_id == 1 else self.data)


class ReleaseFetchTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        cwd = os.open(".", os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, cwd)
        self.addCleanup(os.fchdir, cwd)
        self.fd = os.open(self.root, os.O_RDONLY | os.O_DIRECTORY)
        self.addCleanup(os.close, self.fd)
        (self.root / "request").mkdir(mode=0o700)
        (self.root / "builds").mkdir()
        self.installed = self.root / "installed"
        self.installed.write_bytes(b"running build")
        (self.root / "state.json").write_text(json.dumps({"installed": fixtures.OLD}))
        self.settings = {"source": "release", "repo": "owner/repo", "platform": "linux",
                         "request_uid": os.getuid()}
        self.value = {"id": "release-1", "action": "fetch", "commit": COMMIT}
        self.github = FakeRelease()

    def run_fetch(self):
        (self.root / "result.json").unlink(missing_ok=True)
        (self.root / "request/request.json").write_text(json.dumps(self.value))
        with mock.patch.object(update, "PublicGitHub", return_value=self.github):
            update.Helper(self.fd, self.settings, uid=os.getuid()).run()
        self.assertEqual(self.installed.read_bytes(), b"running build")
        self.assertEqual(json.loads((self.root / "state.json").read_text())["installed"], fixtures.OLD)
        return json.loads((self.root / "result.json").read_text())

    def test_release_is_verified_and_staged(self):
        self.assertEqual(self.run_fetch()["outcome"], "fetched")
        build = self.root / "builds" / COMMIT
        self.assertTrue((build / "yard").is_file())
        self.assertTrue((build / "briefs/build.md").is_file())
        self.assertFalse((build / "deploy").exists())
        self.assertEqual(json.loads((build / "verified.json").read_text())["commit"], COMMIT)

    def test_rejections_leave_running_build_untouched(self):
        for case in ("sum", "commit", "binary", "draft", "missing", "token", "link"):
            with self.subTest(case=case):
                self.github = FakeRelease()
                self.value.pop("token", None)
                if case == "sum": self.github.sum = "0" * 64
                if case == "commit": self.github.sha = fixtures.OLD
                if case == "binary":
                    self.github.data = archive(fixtures.OLD[:12])
                    self.github.sum = hashlib.sha256(self.github.data).hexdigest()
                if case == "draft": self.github.draft = True
                if case == "missing": self.github.missing = True
                if case == "token": self.value["token"] = "secret"
                if case == "link":
                    link = tarfile.TarInfo("deploy/link")
                    link.type = tarfile.SYMTYPE
                    link.linkname = "/etc/passwd"
                    self.github.data = archive(extra=link)
                    self.github.sum = hashlib.sha256(self.github.data).hexdigest()
                self.assertEqual(self.run_fetch()["outcome"], "refused")
                self.assertEqual(list((self.root / "builds").iterdir()), [])

    def test_redirect_and_oversized_download_leave_running_build(self):
        client = update.PublicGitHub()
        for case in ("redirect", "oversized"):
            with self.subTest(case=case):
                if case == "redirect":
                    result = urllib.error.HTTPError("https://api.github.com/x", 302, "redirect",
                                                    {"Location": "https://evil.example/file"}, None)
                    opened = mock.patch.object(client.opener, "open", side_effect=result)
                else:
                    response = mock.MagicMock()
                    response.__enter__.return_value.read.return_value = b"123456789"
                    opened = mock.patch.object(client.opener, "open", return_value=response)
                with opened, mock.patch.object(self.github, "asset", side_effect=lambda *_:
                                              client.read("https://api.github.com/x", 8)):
                    self.assertEqual(self.run_fetch()["outcome"], "refused")
                    self.assertEqual(list((self.root / "builds").iterdir()), [])

    def test_network_failure_and_oversize_leave_running_build(self):
        for error in (update.Refused("GitHub release network failure"),
                      update.Refused("release file too large"),
                      update.Refused("GitHub release access refused or rate limited")):
            with self.subTest(error=error), mock.patch.object(self.github, "listing", side_effect=error):
                self.assertEqual(self.run_fetch()["outcome"], "refused")
                self.assertEqual(list((self.root / "builds").iterdir()), [])


class NetworkTests(unittest.TestCase):
    def test_redirect_to_other_site_and_oversize_are_refused(self):
        github = update.PublicGitHub()
        redirect = urllib.error.HTTPError("https://api.github.com/x", 302, "redirect",
                                          {"Location": "https://evil.example/file"}, None)
        with mock.patch.object(github.opener, "open", side_effect=redirect) as opener:
            with self.assertRaisesRegex(update.Refused, "unsafe release redirect"):
                github.read("https://api.github.com/x", 8)
            self.assertEqual(opener.call_count, 1)
        response = mock.MagicMock()
        response.__enter__.return_value.read.return_value = b"123456789"
        with mock.patch.object(github.opener, "open", return_value=response):
            with self.assertRaisesRegex(update.Refused, "too large"):
                github.read("https://api.github.com/x", 8)

    def test_source_config(self):
        config = fixtures.ConfigAndNetworkTests()
        self.assertEqual(config.config(dict(config.LANE, source="release"))["source"], "release")
        with self.assertRaises(update.Refused):
            config.config(dict(config.LANE, source="other"))


if __name__ == "__main__":
    unittest.main()
