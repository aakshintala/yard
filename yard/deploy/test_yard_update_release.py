"""Public-release fetches, exercised through the helper's request boundary."""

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

import test_yard_update as fixture

update = fixture.update
COMMIT, OLD = fixture.COMMIT, fixture.OLD
NAME = "yard-linux-x86_64.tar.gz"


def release_archive(version=COMMIT[:12]):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w:gz") as archive:
        for name, data in {
            "yard": f"#!/bin/sh\nprintf 'yard 0.1.0+{version}\\n'\n".encode(),
            "yardd": b"yardd", "briefs/build.md": b"brief", "deploy/unit": b"unit",
        }.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            archive.addfile(entry, io.BytesIO(data))
    return out.getvalue()


class ReleaseGitHub:
    def __init__(self):
        self.data = release_archive()
        self.sums = (hashlib.sha256(self.data).hexdigest() + "  " + NAME + "\n").encode()
        self.releases = [{"id": 1, "draft": False, "tag_name": "v1"}]
        self.assets = [{"id": 2, "name": "SHA256SUMS"}, {"id": 3, "name": NAME}]
        self.sha = COMMIT
        self.error = None
        self.checks = []

    def pages(self, path, key):
        return self.checks

    def release_pages(self, path):
        if self.error:
            raise self.error
        return self.releases if path == "/releases" else self.assets

    def get(self, path):
        return {"sha": self.sha}

    def release_asset(self, asset_id, limit):
        return self.sums if asset_id == 2 else self.data


class ReleaseFetchTests(unittest.TestCase):
    def setUp(self):
        self.fixture = fixture.FetchTests()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.f = self.fixture
        self.f.settings["source"] = "release"
        self.f.value.pop("token")
        self.f.github = ReleaseGitHub()

    def test_a_recent_ci_stage_is_replaced_by_the_release_stage(self):
        self.f.settings["repo"] = "aakshintala/yard"
        self.f.value["action"] = "fetch_release"
        self.assertEqual(self.f.run_helper()["outcome"], "fetched")
        metadata = self.f.root / "builds" / COMMIT / "verified.json"
        value = json.loads(metadata.read_text())
        value.pop("release")
        value["run"] = 42
        metadata.write_text(json.dumps(value))
        self.f.value["id"] += "x"
        self.assertEqual(self.f.run_helper()["outcome"], "fetched")
        self.assertEqual(json.loads(metadata.read_text())["release"], 1)

    def test_release_for_mac_requires_a_passing_mac_check(self):
        self.f.settings["platform"] = "macos"
        self.f.refused()

    def test_coordinated_release_fetch_requires_the_correct_source_and_repo(self):
        self.f.value["action"] = "fetch_release"
        self.f.settings["repo"] = "aakshintala/yard"
        self.assertEqual(self.f.run_helper()["outcome"], "fetched")

        # Neither a CI helper nor one configured for another public repo may
        # silently use a different source for this deploy.
        for source, repo in (("ci", "aakshintala/yard"), ("release", "example/other")):
            with self.subTest(source=source, repo=repo):
                self.f.settings.update(source=source, repo=repo)
                self.f.value["id"] += "x"
                result = self.f.run_helper()
                self.assertEqual(result["outcome"], "refused")

    def test_published_release_is_staged_without_touching_installed_build(self):
        self.assertEqual(self.f.run_helper()["outcome"], "fetched")
        build = self.f.root / "builds" / COMMIT
        self.assertTrue((build / "yard").exists())
        self.assertFalse((build / "deploy").exists())
        self.assertEqual(json.loads((build / "verified.json").read_text())["release"], 1)

    def test_unsafe_redirect_and_oversized_archive_leave_running_build_untouched(self):
        for failure in ("redirect", "oversized"):
            with self.subTest(failure=failure):
                self.f.github = ReleaseGitHub()
                transport = update.GitHub("owner/repo", None)
                original = self.f.github.release_asset
                def download(asset_id, limit):
                    return original(asset_id, limit) if asset_id == 2 else transport.release_asset(asset_id, 10)
                self.f.github.release_asset = download
                response = (urllib.error.HTTPError("https://api.github.com", 302, "redirect",
                                                  {"Location": "https://evil.example/file"}, None)
                            if failure == "redirect" else io.BytesIO(b"x" * 11))
                if failure == "redirect":
                    with mock.patch.object(transport.opener, "open", side_effect=response):
                        self.f.refused()
                else:
                    with mock.patch.object(transport.opener, "open", return_value=response):
                        self.f.refused()

    def test_failures_do_not_change_the_running_build_or_stage_a_build(self):
        cases = ("token", "draft", "missing", "wrong_commit", "wrong_sum", "wrong_program",
                 "network", "rate_limit", "missing_asset")
        for case in cases:
            with self.subTest(case=case):
                self.f.github = ReleaseGitHub()
                self.f.value.pop("token", None)
                if case == "token":
                    self.f.value["token"] = "secret"
                elif case == "draft":
                    self.f.github.releases[0]["draft"] = True
                elif case == "missing":
                    self.f.github.releases = []
                elif case == "wrong_commit":
                    self.f.github.sha = OLD
                elif case == "wrong_sum":
                    self.f.github.sums = ("0" * 64 + "  " + NAME + "\n").encode()
                elif case == "wrong_program":
                    self.f.github.data = release_archive(OLD[:12])
                    self.f.github.sums = (hashlib.sha256(self.f.github.data).hexdigest() + "  " + NAME + "\n").encode()
                elif case == "network":
                    self.f.github.error = OSError("network down")
                elif case == "rate_limit":
                    self.f.github.error = urllib.error.HTTPError("https://api.github.com", 403, "rate limit", {}, None)
                else:
                    self.f.github.assets = []
                self.f.refused()


class ReleaseTransportTests(unittest.TestCase):
    def test_public_asset_download_directly_and_via_github_redirect(self):
        github = update.GitHub("owner/repo", None)
        url = "https://release-assets.githubusercontent.com/asset?signature=example"
        redirect = urllib.error.HTTPError("https://api.github.com", 302, "redirect", {"Location": url}, None)
        for responses in ([io.BytesIO(b"public asset")], [redirect, io.BytesIO(b"public asset")]):
            with self.subTest(redirect=len(responses) == 2):
                with mock.patch.object(github.opener, "open", side_effect=responses) as opened:
                    self.assertEqual(github.release_asset(3, 100), b"public asset")
                request = opened.call_args_list[0].args[0]
                self.assertEqual(request.full_url, "https://api.github.com/repos/owner/repo/releases/assets/3")
                self.assertIsNone(request.get_header("Authorization"))
                if len(responses) == 2:
                    self.assertEqual(opened.call_args_list[1].args[0], url)

    def test_refuses_other_sites_and_oversized_assets_without_authorization(self):
        github = update.GitHub("owner/repo", None)
        for url in ("https://evil.example/file", "http://release-assets.githubusercontent.com/file",
                    "https://release-assets.githubusercontent.com.evil.example/file"):
            with self.subTest(url=url):
                error = urllib.error.HTTPError("https://api.github.com", 302, "redirect", {"Location": url}, None)
                with mock.patch.object(github.opener, "open", side_effect=error) as call:
                    with self.assertRaises(update.Refused):
                        github.release_asset(3, 10)
                    self.assertIsNone(call.call_args.args[0].get_header("Authorization"))
        with mock.patch.object(github.opener, "open", return_value=io.BytesIO(b"x" * 11)):
            with self.assertRaises(update.Refused):
                github.release_asset(3, 10)


if __name__ == "__main__":
    unittest.main()
