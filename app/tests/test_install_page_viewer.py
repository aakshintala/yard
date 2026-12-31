#!/usr/bin/env python3
"""The inspection install must use the ordinary signing and preserve the installed app."""
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

APP = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("yard_install", APP / "install.py")
install = importlib.util.module_from_spec(spec)
spec.loader.exec_module(install)


class InspectionInstall(unittest.TestCase):
    def test_option_only_changes_cargo_features_not_signing_or_install(self):
        calls = []
        for option in ([], ["--page-viewer"]):
            with self.subTest(option=option), \
                    patch.object(install, "preflight", return_value=({"bundle_id": "example"}, {}, b"profile", "identity", None)), \
                    patch.object(install, "git", return_value="commit"), \
                    patch.object(install.subprocess, "run") as run, \
                    patch.object(install, "bundle", return_value=Path("Yard.app")) as bundle, \
                    patch.object(install, "install_iphone") as phone:
                self.assertEqual(install.main(["iphone", *option]), 0)
                calls.append((run.call_args.args[0], bundle.call_args, phone.call_args))
        normal, viewer = calls
        self.assertEqual(normal[0], ["cargo", "build", "--release", "--locked", "--target", install.IOS_TARGET])
        self.assertEqual(viewer[0], ["cargo", "build", "--release", "--locked", "--features", "page-viewer", "--target", install.IOS_TARGET])
        self.assertEqual(viewer[1], normal[1])
        self.assertEqual(viewer[2], normal[2])


if __name__ == "__main__":
    unittest.main()
