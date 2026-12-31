"""Security and recovery journeys for the setup handover commands."""

import base64
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import pty
import select
import signal
import subprocess
import tempfile
import termios
import time
import tomllib
import urllib.error
import unittest
from unittest import mock

HERE = Path(__file__).parent
spec = importlib.util.spec_from_file_location("handover", HERE / "setup_handover.py")
handover = importlib.util.module_from_spec(spec)
spec.loader.exec_module(handover)


class TerminalInput(io.StringIO):
    def isatty(self):
        return True


class HandoverTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.etc = self.root / "etc/yard"
        self.state = self.root / "var/lib/yard-setup"
        self.etc.mkdir(parents=True)
        self.state.mkdir(parents=True)
        (self.etc / "credentials").mkdir()
        self.config = self.etc / "yard.toml"
        self.good = self.etc / "yard.toml.good"
        self.config.write_text('[models]\nreview_family = "prefer_different"\n')
        self.good.write_text('[models]\nreview_family = "prefer_different"\n')
        for name, value in (("ROOT", self.root), ("ETC", self.etc), ("STATE", self.state),
                            ("CONFIG", self.config), ("GOOD", self.good),
                            ("YARD", self.root / "usr/local/bin/yard")):
            patch = mock.patch.object(handover, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        env = mock.patch.dict(os.environ, {"YARD_SETUP_TEST_ROOT": str(self.root)}, clear=False)
        env.start()
        self.addCleanup(env.stop)

    def config_run(self, source, answer="y\n", check=True, reload=True, running=True):
        def yard(_file, *args):
            return check if args == ("config", "check") else reload
        with mock.patch.object(handover, "yard", side_effect=yard), \
                mock.patch.object(handover, "active", return_value=running), \
                mock.patch("sys.stdin", TerminalInput(answer)), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            handover.main(["config", str(source)])
        return output.getvalue()

    def test_config_snapshots_shown_bytes_and_rejects_links_and_shows_controls(self):
        source = self.root / "proposal"
        source.write_bytes(b'[models]\nvalue = "safe\\x1b[31m"\n'.replace(b'\\x1b', b'\x1b'))
        original = source.read_bytes()

        class Swap(TerminalInput):
            def readline(self, *args):
                source.write_text("swapped")
                return super().readline(*args)

        with mock.patch.object(handover, "yard", return_value=True), \
                mock.patch.object(handover, "active", return_value=True), \
                mock.patch("sys.stdin", Swap("y\n")), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            handover.main(["config", str(source)])
        self.assertEqual(self.config.read_bytes(), original)
        self.assertEqual(self.good.read_bytes(), original)
        self.assertIn("\\u001b", output.getvalue())
        self.assertNotIn("\x1b", output.getvalue())
        link = self.root / "link"
        link.symlink_to(source)
        with self.assertRaises(OSError):
            self.config_run(link)

    def test_config_refusal_rolls_back_and_down_preserves_last_good(self):
        source = self.root / "proposal"
        source.write_text("new config\n")
        old = self.config.read_bytes()
        with self.assertRaises(handover.Refusal):
            self.config_run(source, reload=False)
        self.assertEqual(self.config.read_bytes(), old)
        self.assertEqual(self.good.read_bytes(), old)
        with self.assertRaises(handover.Refusal):
            self.config_run(source, check=False)
        self.assertEqual(self.config.read_bytes(), old)
        self.assertIn("yardd is down", self.config_run(source, running=False))
        self.assertEqual(self.config.read_text(), "new config\n")
        self.assertEqual(self.good.read_bytes(), old)
        with mock.patch.object(handover, "yard", return_value=True), \
                mock.patch.object(handover, "active", return_value=True), \
                mock.patch("sys.stdin", TerminalInput("y\n")), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            handover.main(["config", "--good"])
        self.assertIn("new config", out.getvalue())
        self.assertEqual(self.config.read_bytes(), old)

    def test_config_runs_check_and_reload_as_yard_in_production(self):
        source = self.root / "proposal"
        source.write_text("new config\n")
        original_atomic_file = handover.atomic_file
        def atomic_file(directory, data, mode, group=None):
            return original_atomic_file(directory, data, mode)
        calls = []
        def run(args, **kwargs):
            calls.append(args)
            return subprocess.CompletedProcess(args, 0)
        with mock.patch.dict(os.environ, {"YARD_SETUP_TEST_ROOT": ""}), \
                mock.patch.object(handover, "atomic_file", side_effect=atomic_file), \
                mock.patch.object(handover.subprocess, "run", side_effect=run), \
                mock.patch.object(handover, "active", return_value=True), \
                mock.patch("sys.stdin", TerminalInput("y\n")), \
                contextlib.redirect_stdout(io.StringIO()):
            handover.main(["config", str(source)])
        self.assertEqual(len(calls), 2)
        for args, action in zip(calls, ("check", "reload")):
            config = args[8]
            self.assertEqual(args, ["runuser", "-u", "yard", "--", "env",
                                    f"YARD_CONFIG={config}", str(handover.YARD),
                                    "--config", config, "config", action])
        self.assertEqual(calls[1][8], str(self.config))
        self.assertEqual(self.config.read_text(), "new config\n")

    def test_families_checks_a_copy_and_leaves_real_config_unchanged(self):
        layouts = (self.config.read_text(),
                   'models = { review_family = "prefer_different", build = { small = ["x"] } }\n')
        for layout in layouts:
            self.config.write_text(layout)
            before = self.config.read_bytes()
            for result, expected in ((subprocess.CompletedProcess([], 0, b"", b""), "two families"),
                                     (subprocess.CompletedProcess([], 1, b"", b"has no entry of a family outside the build and fix lists"), "one family")):
                def fake(args, **_kwargs):
                    candidate = Path(args[args.index("--config") + 1])
                    self.assertEqual(candidate.parent, self.etc)
                    parsed = tomllib.loads(candidate.read_text())
                    self.assertEqual(parsed["models"]["review_family"], "different")
                    original = tomllib.loads(layout)
                    original["models"]["review_family"] = "different"
                    self.assertEqual(parsed, original)
                    return result
                with mock.patch.object(handover.subprocess, "run", side_effect=fake), \
                        contextlib.redirect_stdout(io.StringIO()) as out:
                    handover.main(["families"])
                self.assertEqual(out.getvalue().strip(), expected)
                self.assertEqual(self.config.read_bytes(), before)

    def test_answer_accepts_only_decided_values_and_requires_terminal(self):
        with mock.patch("sys.stdin", io.StringIO()):
            with self.assertRaises(handover.Refusal):
                handover.main(["answer", "3", "yes"])
        with mock.patch("sys.stdin", TerminalInput()), contextlib.redirect_stdout(io.StringIO()):
            for step in ("1", "2", "3", "8", "9"):
                with self.assertRaises(handover.Refusal):
                    handover.main(["answer", step, "skip"])
            handover.main(["answer", "3", "yes"])
            handover.main(["answer", "7", "skip"])
            handover.main(["answer", "7", "restore"])
        self.assertEqual(json.loads((self.state / "state.json").read_text()), {"3": "yes"})

    def test_report_redacts_each_journal_and_omits_on_bad_inventory(self):
        (self.etc / "credentials/agents.pem").write_text("stored-opaque-value\nsecond-key-line\n")
        worker = self.root / "var/lib/yard-worker/worker.token"
        worker.parent.mkdir(parents=True)
        worker.write_text("worker-opaque-value")
        review = self.root / "var/lib/yard-review/review.token"
        review.parent.mkdir(parents=True)
        review.write_text("review-opaque-value")
        chief = self.root / "var/lib/yard-chief/.config/yard/token"
        chief.parent.mkdir(parents=True)
        chief.write_text("chief-opaque-value")
        envfile = self.root / "var/lib/yard-lane/.config/yard/harness.env"
        envfile.parent.mkdir(parents=True)
        envfile.write_text("export API_TOKEN='lane-opaque-value'\n")
        (self.state / "harness-env.json").write_text(json.dumps(["/var/lib/yard-lane/.config/yard/harness.env"]))
        secrets = ["stored-opaque-value", "second-key-line", "worker-opaque-value",
                   "review-opaque-value", "chief-opaque-value", "lane-opaque-value", "ghp_abc123", "gho_abc123",
                   "ghu_abc123", "ghs_abc123", "ghr_abc123", "github_pat_abc123",
                   "sk-abc123", "eyJabc.abcdef.signature", "arbitrary-bearer", "basic-value",
                   "-----BEGIN PRIVATE KEY-----\nopaque-pem\n-----END PRIVATE KEY-----"]
        log = "\n".join(secrets[:-3]) + "\nAuthorization: Bearer arbitrary-bearer\nAuthorization: Basic basic-value\n" + secrets[-1]
        def fake(*args, **_kwargs):
            data = log if args[0] == "journalctl" else "ActiveState=active\n"
            return subprocess.CompletedProcess(args, 0, data.encode(), b"")
        with mock.patch.object(handover, "command", side_effect=fake), contextlib.redirect_stdout(io.StringIO()):
            handover.main(["report"])
            report = (self.state / "report.txt").read_text()
            for service in handover.SERVICES:
                self.assertIn(service, report)
            for secret in secrets:
                self.assertNotIn(secret, report)
            self.assertIn("[removed", report)
            envfile.write_text("not an assignment\n")
            handover.main(["report"])
        omitted = (self.state / "report.txt").read_text()
        self.assertEqual(omitted.count("Log omitted:"), len(handover.SERVICES))
        self.assertIn("cannot parse harness.env", omitted)
        envfile.write_text("API_TOKEN=lane-opaque-value\n")
        (self.etc / "credentials/bad.pem").symlink_to(self.root / "missing")
        with mock.patch.object(handover, "command", side_effect=fake), contextlib.redirect_stdout(io.StringIO()):
            handover.main(["report"])
        self.assertIn("cannot read bad.pem", (self.state / "report.txt").read_text())
        (self.etc / "credentials/bad.pem").unlink()
        review.unlink()
        review.symlink_to(self.root / "missing")
        with mock.patch.object(handover, "command", side_effect=fake), contextlib.redirect_stdout(io.StringIO()):
            handover.main(["report"])
        omitted = (self.state / "report.txt").read_text()
        self.assertEqual(omitted.count("Log omitted:"), len(handover.SERVICES))
        self.assertIn("cannot read review.token", omitted)

    def terminal_key(self, outcome):
        for path in ("var/lib/yard", "var/lib/yard-lane", "var/lib/yard-worker",
                     "var/lib/yard-chief", "var/log"):
            (self.root / path).mkdir(parents=True, exist_ok=True)
        (self.root / "var/log/yardd.log").touch()
        master, slave = pty.openpty()
        pid = os.fork()
        if pid == 0:
            try:
                os.close(master)
                os.dup2(slave, 0)
                os.dup2(slave, 1)
                os.dup2(slave, 2)
                sysin = os.fdopen(os.dup(0), "r")
                sysout = os.fdopen(os.dup(1), "w", buffering=1)
                import sys
                sys.stdin, sys.stdout, sys.stderr = sysin, sysout, sysout
                handover.active = lambda: False
                def verify(_data, _app):
                    if outcome == "refused":
                        raise handover.Refusal("GitHub refused it: 401")
                    return "Example App"
                handover.verify_app = verify
                try:
                    handover.main(["key", "github-app", "123"])
                except (handover.Refusal, KeyboardInterrupt) as error:
                    print("refused", error)
                sysout.flush()
            finally:
                os._exit(0)
        output = bytearray()
        def wait_for(text):
            until = time.monotonic() + 10
            while text not in output and time.monotonic() < until:
                readable, _, _ = select.select([master], [], [], max(0, until - time.monotonic()))
                if readable:
                    output.extend(os.read(master, 4096))
            self.assertIn(text, output)
        try:
            wait_for(b"Which App")
            os.write(master, b"agents\n")
            wait_for(b"paste/file")
            os.write(master, b"paste\n")
            wait_for(b"Nothing will show")
            secret = b"unique-made-up-private-key-81726354"
            os.write(master, secret + b"\n")
            processes = subprocess.run(["ps", "-e", "-o", "args="], capture_output=True, check=True).stdout
            self.assertNotIn(secret, processes)
            self.assertNotIn(secret[:8], processes)
            if outcome == "interrupt":
                os.kill(pid, signal.SIGINT)
            else:
                os.write(master, b"\x04")
            os.waitpid(pid, 0)
            while select.select([master], [], [], 0)[0]:
                try:
                    output.extend(os.read(master, 4096))
                except OSError:
                    break
            self.assertTrue(termios.tcgetattr(slave)[3] & termios.ECHO)
            self.assertNotIn(secret, output)
            self.assertNotIn(secret[:8], output)
            processes = subprocess.run(["ps", "-e", "-o", "args="], capture_output=True, check=True).stdout
            self.assertNotIn(secret, processes)
            self.assertNotIn(secret[:8], processes)
            for directory in (self.root / "var/lib", self.root / "var/log"):
                for path in directory.rglob("*"):
                    if path.is_file():
                        self.assertNotIn(secret, path.read_bytes())
                        self.assertNotIn(secret[:8], path.read_bytes())
            target = self.etc / "credentials/agents.pem"
            self.assertEqual(target.exists(), outcome == "success")
            if target.exists():
                self.assertEqual(target.read_bytes(), secret + b"\n")
                self.assertEqual(target.stat().st_mode & 0o777, 0o400)
        finally:
            os.close(master)
            os.close(slave)

    def test_hidden_key_echo_and_no_leak_on_success_refusal_and_interrupt(self):
        for outcome in ("refused", "interrupt", "success"):
            with self.subTest(outcome=outcome):
                self.terminal_key(outcome)

    def test_key_checks_private_key_signature_github_identity_and_offline(self):
        key = subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048"],
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True).stdout
        public = subprocess.run(["openssl", "pkey", "-pubout"], input=key, stdout=subprocess.PIPE,
                                stderr=subprocess.DEVNULL, check=True).stdout
        public_file = self.root / "public.pem"
        public_file.write_bytes(public)

        class Response:
            def __enter__(self):
                return io.BytesIO(b'{"id":123,"name":"Example App"}')
            def __exit__(self, *_args):
                return False

        class Opener:
            def open(self, request, timeout):
                self.assertions(request, timeout)
                return Response()
            def assertions(self, request, timeout):
                self_outer.assertEqual(request.full_url, "https://api.github.com/app")
                self_outer.assertEqual(timeout, 20)
                token = request.get_header("Authorization").removeprefix("Bearer ").encode()
                header, payload, signature = token.split(b".")
                signature_file = self_outer.root / "signature"
                signature_file.write_bytes(base64.urlsafe_b64decode(signature + b"=" * (-len(signature) % 4)))
                verified = subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(public_file),
                                           "-signature", str(signature_file)], input=header + b"." + payload,
                                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                self_outer.assertEqual(verified.returncode, 0, verified.stderr)
                decoded = json.loads(base64.urlsafe_b64decode(payload + b"=" * (-len(payload) % 4)))
                self_outer.assertIn(decoded["iss"], ("123", "124"))
        self_outer = self
        with mock.patch.object(handover.urllib.request, "build_opener", return_value=Opener()):
            self.assertEqual(handover.verify_app(key, 123), "Example App")
            with self.assertRaises(handover.Refusal):
                handover.verify_app(key, 124)
            with self.assertRaises(handover.Refusal):
                handover.verify_app(b"not a key", 123)
        with mock.patch.object(handover.urllib.request, "build_opener") as opener:
            opener.return_value.open.side_effect = urllib.error.URLError("offline")
            with self.assertRaisesRegex(handover.Refusal, "could not be reached"):
                handover.verify_app(key, 123)
        self.assertFalse((self.etc / "credentials/agents.pem").exists())

    def test_key_from_file_does_not_delete_it_and_status_reports_result(self):
        source = self.root / "download.pem"
        source.write_bytes(b"fake private key")
        with mock.patch("sys.stdin", TerminalInput("reviewer\nfile\n" + str(source) + "\n")), \
                mock.patch.object(handover, "verify_app", return_value="Example App"), \
                mock.patch.object(handover, "active", return_value=False), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            handover.main(["key", "github-app", "123"])
            handover.main(["status-keys"])
        self.assertTrue(source.exists())
        self.assertIn("Delete the downloaded key file", out.getvalue())
        self.assertIn("github-app reviewer: stored", out.getvalue())
        self.assertIn("check: passed", out.getvalue())
        self.assertNotIn("fake private key", out.getvalue())
        installed = self.etc / "credentials/reviewer.pem"
        installed.unlink()
        installed.write_text("a different key")
        with contextlib.redirect_stdout(io.StringIO()) as changed:
            handover.main(["status-keys"])
        self.assertIn("github-app reviewer: stored", changed.getvalue())
        self.assertIn("check: not passed", changed.getvalue())

    def test_key_and_answer_refuse_nonterminal_and_chief(self):
        with mock.patch("sys.stdin", io.StringIO()):
            with self.assertRaises(handover.Refusal):
                handover.main(["key", "github-app", "123"])
        with mock.patch("sys.stdin", TerminalInput()), mock.patch.dict(os.environ, {"SUDO_USER": "yard-chief"}):
            with self.assertRaises(handover.Refusal):
                handover.main(["key", "github-app", "123"])


if __name__ == "__main__":
    unittest.main()
