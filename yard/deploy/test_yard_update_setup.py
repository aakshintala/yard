"""Hermetic tests of what installs and starts the helper on both platforms:
install-update-helper.sh, the systemd units and the launchd plists.

The script installs under a temp folder that stands for `/`. Its commands that
need root, or that tell the platforms apart, are fakes on its PATH, and the
helper it installs is a stub. No sudo, service or user is touched.
"""

import configparser
import copy
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import shutil
import stat
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).parent
SPEC = importlib.util.spec_from_file_location("yard_update", HERE / "yard-update.py")
update = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(update)
USERS = {"yard": 1001, "yard-worker": 1002, "yard-lane": 1003}
UNITS = ("yard-update-boot.service", "yard-update.service", "yard-update.path")
SERVICES = {"yardd": ["yardd.service", "yard-runner.service", "yard-worker.service"],
            "lane": ["yard-runner.service", "yard-worker.service"],
            "mac": ["dev.yard.runner", "dev.yard.worker"]}
REVIEW = ["yard-review-runner.service", "yard-review-worker.service"]
FAKES = {
    "id": """[ $# = 1 ] && { echo "${FAKE_UID:-0}"; exit; }
case $2 in yard) echo 1001 ;; yard-worker) echo 1002 ;; *) exit 1 ;; esac""",
    "uname": 'case $1 in -s) echo "$FAKE_SYSTEM" ;; *) echo "$FAKE_MACHINE" ;; esac',
    "chown": 'echo "chown $1 ${2#"$YARD_UPDATE_TEST_ROOT"}" >>"$FAKE_LOG"',
    "systemctl": 'echo "systemctl $*" >>"$FAKE_LOG"',
    "launchctl": """loaded=$FAKE_LOG.loaded
case $1 in
  print) [ -e "$loaded" ] || exit 113
    [ -z "${FAKE_RUNNING:-}" ] || printf '\\tpid = 42\\n' ;;
  bootout) echo "launchctl $*" >>"$FAKE_LOG"; rm "$loaded" ;;
  bootstrap) echo "launchctl $1 $2 ${3#"$YARD_UPDATE_TEST_ROOT"}" >>"$FAKE_LOG"; touch "$loaded" ;;
esac""",
}
STUB = """#!/bin/sh
echo "helper $*" >>"$FAKE_LOG"
case "$1 ${FAKE_REFUSES:-}" in "--gate gate" | "--check check") exit 1 ;; esac
"""


class InstallerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(os.path.realpath(temp.name))
        old_mask = os.umask(0o022)
        self.addCleanup(os.umask, old_mask)
        fakes = self.temp / "fakes"
        fakes.mkdir()
        for name, text in FAKES.items():
            (fakes / name).write_text(f"#!/bin/sh\n{text}\n")
            (fakes / name).chmod(0o755)
        # The checkout, with a stub for the helper.
        self.source = self.temp / "deploy"
        self.source.mkdir()
        shutil.copy(HERE / "install-update-helper.sh", self.source)
        for name in ("systemd", "launchd"):
            shutil.copytree(HERE / name, self.source / name)
        (self.source / "yard-update.py").write_text(STUB)

    def host(self, kind):
        """A host set up as INSTALL.md says, without the helper."""
        self.kind, self.root = kind, self.temp / f"root-{kind}"
        self.mac = kind == "mac"
        self.private = self.root / "private" if self.mac else self.root
        self.units = self.root / ("Library/LaunchDaemons" if self.mac else "etc/systemd/system")
        for path in (self.units, self.private / "etc", self.private / "var/lib",
                     self.root / "usr/local/bin"):
            path.mkdir(parents=True, exist_ok=True)
        for name in SERVICES[kind]:
            source = HERE / "launchd" / f"{name}.plist"
            path = self.units / (source.name if self.mac else name)
            path.write_bytes(source.read_bytes() if self.mac else b"")
        self.config = self.private / "etc/yard-update.json"
        self.state = self.private / "var/lib/yard-update"
        self.program = self.root / "usr/local/sbin/yard-update"
        self.log = self.temp / f"log-{kind}"
        return self

    def run_script(self, *arguments, code=0, **environment):
        self.log.write_text("")
        arguments = arguments or ("yardd" if self.kind == "yardd" else "lane", "owner/repo")
        done = subprocess.run(
            ["/bin/sh", str(self.source / "install-update-helper.sh"), *arguments],
            capture_output=True, text=True, stdin=subprocess.DEVNULL, env={
                "PATH": f"{self.temp / 'fakes'}:/usr/bin:/bin:/usr/sbin:/sbin",
                "YARD_UPDATE_TEST_ROOT": str(self.root),
                "YARD_UPDATE_TEST_UID": str(os.getuid()), "FAKE_LOG": str(self.log),
                "FAKE_SYSTEM": "Darwin" if self.mac else "Linux",
                "FAKE_MACHINE": "arm64" if self.mac else "x86_64", **environment})
        self.assertEqual(done.returncode, code, done.stdout + done.stderr)
        return done.stdout + done.stderr

    def logged(self, *starts):
        return [line for line in self.log.read_text().splitlines() if line.startswith(starts)]

    def tree(self):
        return {str(path.relative_to(self.root)):
                (path.lstat().st_mode, path.read_bytes() if path.is_file() else None)
                for path in self.root.rglob("*")}

    def refused(self, message, *arguments, **environment):
        """It refuses, and nothing was changed."""
        before = self.tree()
        self.assertRegex(self.run_script(*arguments, code=1, **environment), message)
        self.assertEqual(self.tree(), before)
        self.assertEqual(self.logged("chown", "systemctl", "launchctl", "helper"), [])

    def test_install_guide_names_the_arm_platform_for_both_linux_hosts(self):
        guide = (HERE / "INSTALL.md").read_text()
        start = guide.index("### The update helper")
        end = guide.index("## Back up now", start)
        examples = guide[start:end]
        self.assertIn('on 64-bit ARM Linux the script writes `"platform": "linux-arm64"`', examples)
        self.assertIn("for both yardd's host and a lane host", examples)
        self.assertIn("yardd's x86-64 Linux host", examples)
        self.assertIn("An x86-64 Linux lane host", examples)

    def test_arm_hosts_use_systemd_and_keep_their_config(self):
        for kind in ("yardd", "lane"):
            with self.subTest(kind=kind):
                self.host(kind)
                self.run_script(FAKE_MACHINE="aarch64")
                value = json.loads(self.config.read_text())
                self.assertEqual(value["platform"], "linux-arm64")
                self.units_of(kind)
                with mock.patch.object(update.platform, "system", return_value="Linux"), \
                     mock.patch.object(update.platform, "machine", return_value="aarch64"), \
                     mock.patch.object(update, "read_file", return_value=copy.deepcopy(value)):
                    self.assertEqual("store" in update.config(0), kind == "yardd")
                before = self.config.read_text()
                self.run_script(FAKE_MACHINE="aarch64")
                self.assertEqual(self.config.read_text(), before)

    def test_each_kind_of_host(self):
        for kind in SERVICES:
            with self.subTest(kind=kind):
                self.host(kind)
                output = self.run_script()
                self.assertTrue(output.endswith("The helper would accept this host.\n"), output)
                private = "/private" if self.mac else ""
                state = private + "/var/lib/yard-update"
                asks = USERS["yard" if kind == "yardd" else "yard-worker"]
                # The one folder that is not root's is the request folder, and it
                # is the asking account's. Nothing is yard-lane's.
                owners = dict(line.split()[2:0:-1] for line in self.logged("chown"))
                self.assertEqual({path: owner for path, owner in owners.items()
                                  if owner != "0:0"}, {f"{state}/request": f"{asks}:0"})
                for path in (state, state + "/builds", "/usr/local/sbin/yard-update.new",
                             private + "/etc/yard-update.json.new"):
                    self.assertEqual(owners[path], "0:0")
                # Everything it made was given an owner, and only the request
                # folder can be written by anyone but its owner's.
                for path, mode in ((self.state, 0o755), (self.state / "builds", 0o755),
                                   (self.state / "request", 0o700), (self.program, 0o755),
                                   (self.config, 0o600)):
                    self.assertEqual(stat.S_IMODE(path.stat().st_mode), mode, path)
                for path, (mode, _) in self.tree().items():
                    self.assertFalse(mode & 0o022, path)
                self.assertEqual(list(self.root.rglob("*.new")), [])
                self.assertTrue((self.root / "usr/local/share/yard/briefs").is_dir())
                self.units_of(kind)
                self.accepted(json.loads(self.config.read_text()), asks)
                # The gate is asked before anything can be kept down by it.
                self.assertEqual(self.logged("helper"), ["helper --gate", "helper --check"])

    def test_a_rented_host_gets_the_helper_before_its_services_and_yard(self):
        self.host("lane")
        for name in SERVICES["lane"]:
            (self.units / name).unlink()
        self.refused("not installed", "lane", "owner/repo")
        self.assertIn("once yard is", self.run_script("rented", "owner/repo"))
        self.accepted(json.loads(self.config.read_text()), USERS["yard-worker"])
        self.units_of("lane")
        self.assertEqual(self.logged("helper"), ["helper --gate"])
        # With yard there, the helper's own check decides again.
        (self.root / "usr/local/bin/yard").touch()
        self.run_script("rented", "owner/repo", code=1, FAKE_REFUSES="check")

    def units_of(self, kind):
        """What starts the helper is in place and on. No service is restarted."""
        if self.mac:
            path = self.units / "dev.yard.update.plist"
            self.assertEqual(path.read_bytes(),
                             (HERE / "launchd/dev.yard.update.plist").read_bytes())
            self.assertEqual(self.logged("launchctl bootstrap"), [
                "launchctl bootstrap system /Library/LaunchDaemons/dev.yard.update.plist"])
            self.assertEqual(self.logged("systemctl"), [])
            return
        for name in UNITS:
            self.assertEqual((self.units / name).read_bytes(),
                             (HERE / "systemd" / name).read_bytes())
        for name in SERVICES[kind]:
            self.assertEqual((self.units / f"{name}.d/yard-update.conf").read_bytes(),
                             (HERE / "systemd/yard-update-gate.conf").read_bytes())
        self.assertEqual(self.logged("systemctl", "launchctl"), [
            "systemctl daemon-reload",
            "systemctl enable yard-update-boot.service yard-update.path",
            "systemctl restart yard-update.path"])

    def accepted(self, value, asks):
        """The helper takes the config the script wrote."""
        self.assertEqual((value["repo"], value["request_uid"], value["services"]),
                         ("owner/repo", asks, SERVICES[self.kind]))
        machine = ("Darwin", "arm64") if self.mac else ("Linux", "x86_64")
        with mock.patch.object(update.platform, "system", return_value=machine[0]), \
             mock.patch.object(update.platform, "machine", return_value=machine[1]), \
             mock.patch.object(update, "read_file", return_value=copy.deepcopy(value)):
            self.assertEqual("store" in update.config(0), self.kind == "yardd")

    def test_a_second_run_keeps_the_config_and_says_what_differs(self):
        for kind in SERVICES:
            with self.subTest(kind=kind):
                self.host(kind).run_script()
                before = self.tree()
                self.assertIn("it is the one this script would write", self.run_script())
                self.assertEqual(self.tree(), before)
                self.assertEqual(self.logged("launchctl"), [])
                changed = json.dumps(dict(json.loads(self.config.read_text()),
                                          repo="other/repo", migrate_minutes=40))
                self.config.write_text(changed)
                output = self.run_script()
                for line in ("kept ", '-  "migrate_minutes": 40', '-  "repo": "other/repo"',
                             '+  "repo": "owner/repo"'):
                    self.assertIn(line, output)
                self.assertNotIn('"platform": ', output.replace('   "platform"', ""))
                self.assertEqual(self.config.read_text(), changed)
                self.config.write_text("not JSON")
                self.assertIn("which is not JSON", self.run_script())
                self.assertEqual(self.config.read_text(), "not JSON")

    def test_a_newer_program_and_plist_replace_the_old(self):
        self.host("mac").run_script()
        (self.source / "yard-update.py").write_text(STUB + "# newer\n")
        with open(self.source / "launchd/dev.yard.update.plist", "a") as plist:
            plist.write("<!-- newer -->\n")
        self.run_script()
        self.assertIn("# newer", self.program.read_text())
        self.assertEqual([line.split()[1] for line in self.logged("launchctl")],
                         ["bootout", "bootstrap"])

    def test_the_state_of_an_older_helper_is_made_readable_and_kept(self):
        self.host("mac").run_script()
        path = self.state / "state.json"
        path.write_text('{"installed": null}')
        path.chmod(0o600)
        self.run_script()
        self.assertEqual((path.read_text(), stat.S_IMODE(path.stat().st_mode)),
                         ('{"installed": null}', 0o644))

    def test_an_edited_configs_own_services_are_gated_too(self):
        self.host("lane").run_script()
        value = json.loads(self.config.read_text())
        value["services"].append("other.service")
        self.config.write_text(json.dumps(value))
        self.run_script()
        self.assertTrue((self.units / "other.service.d/yard-update.conf").is_file())

    def add_review_units(self):
        for name in REVIEW:
            (self.units / name).write_bytes(b"")

    def gated(self, names):
        for name in names:
            self.assertEqual((self.units / f"{name}.d/yard-update.conf").read_bytes(),
                             (HERE / "systemd/yard-update-gate.conf").read_bytes())

    def test_review_services_that_are_installed_are_listed_and_gated(self):
        for kind in ("yardd", "lane"):
            with self.subTest(kind=kind):
                self.host(kind).add_review_units()
                self.assertIn("would accept", self.run_script())
                self.assertEqual(json.loads(self.config.read_text())["services"],
                                 SERVICES[kind] + REVIEW)
                self.gated(SERVICES[kind] + REVIEW)

    def test_a_second_run_adds_the_review_services_and_keeps_the_rest(self):
        for kind in ("yardd", "lane"):
            with self.subTest(kind=kind):
                self.host(kind).run_script()
                # Without them, none is listed or gated.
                for name in REVIEW:
                    self.assertFalse((self.units / f"{name}.d").exists())
                value = json.loads(self.config.read_text())
                self.assertEqual(value["services"], SERVICES[kind])
                # An order and keys that are the owner's own.
                value["services"] = value["services"][::-1] + ["other.service"]
                value = dict({"migrate_minutes": 40}, **value)
                self.config.write_text(json.dumps(value))
                self.add_review_units()
                output = self.run_script()
                self.assertIn("added to the services in ", output)
                self.assertIn(" ".join(REVIEW), output)
                value["services"] += REVIEW
                written = json.loads(self.config.read_text())
                self.assertEqual(list(written.items()), list(value.items()))
                self.assertEqual(stat.S_IMODE(self.config.stat().st_mode), 0o600)
                self.assertEqual(list(self.root.rglob("*.new")), [])
                self.gated(REVIEW)
                before = self.tree()
                self.assertNotIn("added to the services", self.run_script())
                self.assertEqual(self.tree(), before)
                # One that is gone is not removed.
                for name in REVIEW:
                    (self.units / name).unlink()
                kept = self.config.read_text()
                self.run_script()
                self.assertEqual(self.config.read_text(), kept)

    def test_a_second_run_adds_enabled_role_runners_and_gates_them(self):
        self.host("yardd").run_script()
        template = self.units / "yard-role-runner@.service"
        template.write_bytes(b"")
        wants = self.units / "multi-user.target.wants"
        wants.mkdir()
        (wants / "yard-role-runner@fiber.service").symlink_to(template)
        # A name that cannot be a role must not become shell words or units.
        (wants / "yard-role-runner@bad name.service").symlink_to(template)
        self.run_script()
        name = "yard-role-runner@fiber.service"
        self.assertEqual(json.loads(self.config.read_text())["services"], SERVICES["yardd"] + [name])
        self.gated([name])
        before = self.config.read_text()
        self.run_script()
        self.assertEqual(self.config.read_text(), before)

    def test_it_says_when_the_helper_would_not_accept_the_host(self):
        self.host("lane")
        output = self.run_script(code=1, FAKE_REFUSES="check")
        self.assertIn("would NOT accept this host", output)
        self.assertNotIn("would accept", output)

    def test_no_gate_is_installed_that_would_keep_the_services_down(self):
        self.host("yardd")
        self.assertIn("no unit was", self.run_script(code=1, FAKE_REFUSES="gate"))
        self.assertEqual(sorted(path.name for path in self.units.iterdir()),
                         sorted(SERVICES["yardd"]))
        self.assertEqual(self.logged("systemctl"), [])

    def test_a_link_is_never_followed(self):
        state, config = "var/lib/yard-update", "etc/yard-update.json"
        for number, path in enumerate((
                "usr/local/sbin", "usr/local/sbin/yard-update", "usr/local/share",
                "usr/local/share/yard/briefs", config, state, state + "/builds",
                state + "/request", state + "/state.json",
                "etc/systemd/system/yard-update.path",
                "etc/systemd/system/yard-worker.service.d",
                "etc/systemd/system/yard-worker.service.d/yard-update.conf")):
            with self.subTest(path=path):
                self.host("lane")
                target = self.temp / f"target-{number}"
                target.mkdir()
                (self.root / path).parent.mkdir(parents=True, exist_ok=True)
                (self.root / path).symlink_to(target)
                self.refused(f"/{path} is a link")
                self.assertEqual(os.listdir(target), [])
                shutil.rmtree(self.root)

    def test_a_folder_others_can_write_is_refused(self):
        self.host("lane")
        for path, mode in (("etc", 0o777), ("usr/local", 0o775), ("var/lib", 0o757)):
            with self.subTest(path=path):
                (self.root / path).chmod(mode)
                self.refused(f"/{path} must be root's")
                (self.root / path).chmod(0o755)
        self.refused("must be root's", YARD_UPDATE_TEST_UID=str(os.getuid() + 1))

    def test_a_state_folder_others_can_write_is_refused_before_a_look_inside(self):
        """Its writer could swap state.json for a link after any check of it."""
        self.host("lane").run_script()
        target = self.temp / "target"
        target.write_text("")
        target.chmod(0o600)
        path = self.state / "state.json"
        for mode in (0o775, 0o757):
            for swapped in (False, True):
                with self.subTest(mode=mode, swapped=swapped):
                    if swapped:
                        path.symlink_to(target)
                    else:
                        path.write_text("{}")
                    self.state.chmod(mode)
                    self.refused("/var/lib/yard-update must be root's")
                    self.assertEqual(stat.S_IMODE(target.stat().st_mode), 0o600)
                    self.state.chmod(0o755)
                    path.unlink()

    def test_the_wrong_host_or_use_is_refused(self):
        self.host("lane")
        self.refused("run it as root", FAKE_UID="1003")
        for arguments in (("lane",), ("lane", "owner"), ("lane", "owner/repo\nx/y z"),
                          ("mac", "owner/repo")):
            self.refused("usage|owner/name|yardd, lane or rented", *arguments)
        self.refused("yardd.service is not installed", "yardd", "owner/repo")
        self.refused("no builds for this system", FAKE_MACHINE="riscv64")
        (self.units / "yard-runner.service").unlink()
        self.refused("yard-runner.service or yard-worker.service is not installed")
        self.host("yardd").refused("this is yardd's host", "lane", "owner/repo")

    def test_a_mac_needs_plists_that_ask_the_gate_and_no_running_helper(self):
        self.host("mac")
        self.refused("yardd's host is Linux", "yardd", "owner/repo")
        plist = self.units / "dev.yard.worker.plist"
        gated = plist.read_text()
        plist.write_text(gated.replace("--gate", ""))
        self.refused("dev.yard.worker.plist is missing or does not ask")
        plist.write_text(gated)
        self.run_script()
        self.refused("the helper is running", FAKE_RUNNING="1")


class UnitTests(unittest.TestCase):
    def unit(self, name):
        parser = configparser.ConfigParser(interpolation=None, strict=False)
        parser.optionxform = str
        parser.read(HERE / "systemd" / name)
        return parser

    def test_the_gate_orders_the_boot_repair_first_and_does_not_start_it(self):
        gate = self.unit("yard-update-gate.conf")
        # Requires= or Wants= would start the boot unit from inside the helper.
        self.assertEqual(dict(gate["Unit"]), {"After": "yard-update-boot.service"})
        self.assertEqual(dict(gate["Service"]),
                         {"ExecStartPre": "+/usr/local/sbin/yard-update --gate"})

    def test_a_request_starts_the_helper(self):
        path, service = self.unit("yard-update.path"), self.unit("yard-update.service")
        self.assertEqual(dict(path["Path"]), {
            "PathExists": "/var/lib/yard-update/request/request.json",
            "Unit": "yard-update.service"})
        self.assertEqual(path["Install"]["WantedBy"], "paths.target")
        self.assertEqual(service["Service"]["ExecStart"], "/usr/local/sbin/yard-update")
        self.assertIn("yard-update-boot.service", service["Unit"]["After"].split())
        self.assertEqual(service["Unit"]["StartLimitIntervalSec"], "0")

    def test_boot_repairs_and_nothing_cuts_a_run_short(self):
        boot = self.unit("yard-update-boot.service")
        self.assertEqual(boot["Service"]["ExecStart"], "/usr/local/sbin/yard-update --boot")
        self.assertEqual(boot["Install"]["WantedBy"], "multi-user.target")
        for unit in (boot, self.unit("yard-update.service")):
            self.assertEqual((unit["Service"]["Type"], unit["Service"]["TimeoutStartSec"]),
                             ("oneshot", "infinity"))
            # As root, which is what no User= means.
            self.assertNotIn("User", unit["Service"])

    def plist(self, name):
        with open(HERE / "launchd" / f"{name}.plist", "rb") as source:
            return plistlib.load(source)

    def test_launchd_starts_the_helper_on_a_request_and_at_boot(self):
        value = self.plist("dev.yard.update")
        self.assertEqual(value["ProgramArguments"], ["/usr/local/sbin/yard-update"])
        self.assertEqual(value["WatchPaths"], ["/private/var/lib/yard-update/request"])
        self.assertIs(value["RunAtLoad"], True)
        for key in ("UserName", "KeepAlive"):
            self.assertNotIn(key, value)

    def test_a_macs_services_start_only_through_the_gate(self):
        with tempfile.TemporaryDirectory() as temp:
            helper, yard = Path(temp) / "helper", Path(temp) / "yard"
            yard.write_text('#!/bin/sh\necho "yard $*"\n')
            yard.chmod(0o755)
            for name, starts in (("dev.yard.runner", "yard runner --confined\n"),
                                 ("dev.yard.worker", "yard worker\n")):
                value = self.plist(name)
                self.assertIs(value["KeepAlive"], True)
                command = [part.replace("/usr/local/sbin/yard-update", str(helper))
                           .replace("/usr/local/bin/yard", str(yard))
                           for part in value["ProgramArguments"]]
                for gate, printed in ((None, starts), ("exit 0", starts), ("exit 1", "")):
                    with self.subTest(name=name, gate=gate):
                        helper.unlink(missing_ok=True)
                        if gate:
                            helper.write_text(f'#!/bin/sh\n[ "$*" = --gate ] || exit 1\n{gate}\n')
                            helper.chmod(0o755)
                        done = subprocess.run(command, capture_output=True, text=True)
                        self.assertEqual(done.stdout, printed)
                        self.assertEqual(done.returncode, 0 if printed else 1)


def load_tests(loader, tests, pattern):
    """Partition discovery into stable, exhaustive parts for nextest."""
    part = os.environ.get("YARD_UPDATE_TEST_PART")
    if part is None:
        return tests
    cases = []

    def collect(suite):
        for test in suite:
            if isinstance(test, unittest.TestSuite):
                collect(test)
            else:
                cases.append(test)

    collect(tests)
    cases.sort(key=lambda case: case.id())
    declared = os.environ["YARD_UPDATE_TEST_PARTS"].split(",")
    assert declared == [str(index) for index in range(8)], "missing update helper part"
    parts = [cases[index::len(declared)] for index in range(len(declared))]
    assert all(parts), "each update helper part must contain a case"
    assert sorted(case.id() for group in parts for case in group) == [
        case.id() for case in cases
    ], "every discovered case must belong to exactly one part"
    index = int(part)
    assert 0 <= index < len(parts), "unknown update helper part"
    return unittest.TestSuite(parts[index])


if __name__ == "__main__":
    unittest.main()
