"""Hermetic tests of the scripts that prepare a rented lane host, in rented/.

They run under a temp folder that stands for `/`. The commands that need root,
the update helper and the wait for it are fakes on PATH; the helper's installer
is the real one. No user, service or network is touched.
"""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import shlex
import socket
import subprocess
import tempfile
import unittest
from unittest import mock

HERE = Path(__file__).parent
COMMIT = "0123456789abcdef0123456789abcdef01234567"
TOKEN = "ghs_notarealtoken0123456789"
EMAIL = "yard@example.com"
HELPER = ("install-update-helper.sh", "yard-update.py", "systemd/yard-update-gate.conf",
          "systemd/yard-update-boot.service", "systemd/yard-update.service",
          "systemd/yard-update.path")
FAKES = {
    "getent": 'grep "^$2:" "$FAKE/$1"',
    "groupadd": 'echo "$2:" >>"$FAKE/group"; echo "groupadd $2" >>"$FAKE/made"',
    "useradd": """home=$4 shell=$6 user=$7
echo "$user:x:1:1::$home:$shell" >>"$FAKE/passwd"
echo "useradd $user" >>"$FAKE/made"
mkdir -p "$ROOT$home"
echo "$ROOT$home $user:$user" >>"$FAKE/owners\"""",
    "passwd": """case $1 in
  -l) touch "$FAKE/locked" ;;
  -S) if [ -e "$FAKE/locked" ]; then echo "$2 L"; else echo "$2 P"; fi ;;
esac""",
    "chgrp": """old=$(grep "^$2 " "$FAKE/owners" | tail -n 1)
old=${old#* }
echo "$2 ${old%:*}:$1" >>"$FAKE/owners\"""",
    "runuser": 'user=$2; shift 3; FAKE_USER=$user exec "$@"',
    "mkdir": """/bin/mkdir "$@" || exit
for last; do :; done
[ -z "${FAKE_USER:-}" ] || echo "$last $FAKE_USER:$FAKE_USER" >>"$FAKE/owners\"""",
    "stat": """owner=$(grep "^$3 " "$FAKE/owners" | tail -n 1)
echo "${owner#* } $(/usr/bin/stat -c %a "$3")\"""",
    "id": '[ $# = 1 ] && echo 0 || echo 1002',
    "uname": 'case $1 in -s) echo Linux ;; *) echo x86_64 ;; esac',
    "chown": """case $1 in
  -R) find "$3" | while read -r p; do echo "$p $2"; done >>"$FAKE/owners" ;;
  *) echo "$2 $1" >>"$FAKE/owners" ;;
esac""",
    "systemctl": """case $1 in
  show)
    if [ -e "$FAKE/unit" ]; then
      case $2 in *Active*) cut -d/ -f1 "$FAKE/unit" ;; *) cut -d/ -f2 "$FAKE/unit" ;; esac
    else echo "${FAKE_ACTIVE:-inactive}"; fi ;;
  stop | reset-failed) rm "$FAKE/unit" ;;
  is-active)
    case $3 in yard-disk-settled.service) exit 1 ;; user@*.service) [ -e "$FAKE/$3" ] ;; *) [ -e "$FAKE/started" ] ;; esac ;;
  is-enabled) case $3 in yard-disk-settled.service) exit 1 ;; *) [ -e "$FAKE/started" ] ;; esac ;;
  start) case $2 in user@*.service) touch "$FAKE/$2" ;; esac ;;
  enable) touch "$FAKE/started"; echo "enable $*" >>"$FAKE/made" ;;
  restart) echo "$*" >>"$FAKE/made" ;;
esac""",
    "systemd-run": 'echo "$*" >>"$FAKE/made"; echo activating/start >"$FAKE/unit"',
    "journalctl": '[ "$3" = --lines=20 ] && printf "earlier cause\\nthe last line\\n"',
    "loginctl": """/bin/mkdir -p "$ROOT/var/lib/systemd/linger"
touch "$ROOT/var/lib/systemd/linger/$2\"""",
    "tailscale": """case $1 in
  status) cat "$FAKE/tailscale" ;;
  up)
    key=${2#--auth-key=file:}
    [ -s "$key" ] && [ "$3" = --shields-up ] || exit 1
    echo "tailscale up" >>"$FAKE/made"
    [ -z "${FAKE_REFUSED:-}" ] || { echo "the key was refused" >&2; exit 1; }
    name=${4#--hostname=}
    echo "{\\"BackendState\\":\\"Running\\",\\"Self\\":{\\"HostName\\":\\"$name\\"}}" >"$FAKE/tailscale" ;;
esac""",
    # A clone is a folder with its address in it, and needs the token.
    "git": """case $* in
  *--global*) exec /usr/bin/git "$@" ;;
  *config*) cat "$2/url" ;;
  *rev-parse*) [ -e "$2/url" ] ;;
  *clone*)
    for last; do from=${to:-}; to=$last; done
    echo "clone $from" >>"$FAKE/made"
    [ "$YARD_GIT_TOKEN" = "$FAKE_TOKEN" ] || exit 1
    /bin/mkdir -p "$to"; echo "$from" >"$to/url" ;;
esac""",
    "model-tool": '[ "$* $FAKE_USER" = "auth status yard-lane" ] && [ -e "$FAKE/signed-in" ]',
    # The helper takes the request while the script waits.
    "sleep": """state=$ROOT/var/lib/yard-update
[ -e "$state/request/request.json" ] || exit 0
mv "$state/request/request.json" "$FAKE/request.json"
if [ -n "${FAKE_REASON:-}" ]; then
  echo "{\\"reason\\": \\"$FAKE_REASON\\"}" >"$state/result.json"
  exit
fi
[ "${FAKE_ACTIVE:-}" != active ] || exit 0
build=$state/builds/$FAKE_COMMIT
/bin/mkdir -p "$build/briefs"
printf '#!/bin/sh\\necho "yard 1.0.0+0123456789ab"\\n' >"$build/yard"
echo yardd >"$build/yardd"
echo brief >"$build/briefs/build.md"
echo '{}' >"$build/verified.json\"""",
}


class RentedSetupTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.temp = Path(os.path.realpath(temp.name))
        self.root, self.fake, fakes = (self.temp / name for name in ("root", "fake", "bin"))
        old_mask = os.umask(0o022)
        self.addCleanup(os.umask, old_mask)
        for path in ("etc/systemd/system", "var/lib", "usr/local/bin", "run"):
            (self.root / path).mkdir(parents=True)
        self.fake.mkdir()
        fakes.mkdir()
        for name in ("group", "passwd", "owners", "made"):
            (self.fake / name).touch()
        for name, text in FAKES.items():
            (fakes / name).write_text(f"#!/bin/sh\n{text}\n")
            (fakes / name).chmod(0o755)
        self.said = ""

    def run_it(self, command, *arguments, code=0, stdin="", **environment):
        """As yardd sends it: the script's text is an argument, never a file."""
        name = arguments[0]
        done = subprocess.run(
            [*command, (HERE / "rented" / name).read_text(),
             *(["yard-setup"] if name.endswith(".sh") else []), *arguments[1:]],
            capture_output=True, text=True, input=stdin, env={
                "PATH": f"{self.temp / 'bin'}:/usr/bin:/bin", "ROOT": str(self.root),
                "FAKE": str(self.fake), "FAKE_COMMIT": COMMIT, "FAKE_TOKEN": TOKEN,
                "YARD_SETUP_TEST_ROOT": str(self.root), "YARD_SETUP_TEST_WAIT": "4",
                "YARD_UPDATE_TEST_ROOT": str(self.root),
                "YARD_UPDATE_TEST_UID": str(os.getuid()), **environment})
        output = done.stdout + done.stderr
        self.said += output
        self.assertEqual(done.returncode, code, output)
        return output

    def shell(self, *arguments, **options):
        return self.run_it(["/bin/sh", "-c"], *arguments, **options)

    def tree(self):
        return {str(path): (path.lstat().st_mode, path.read_bytes() if path.is_file() else None)
                for path in self.root.rglob("*")}

    def test_users_are_made_once_and_a_wrong_folder_is_mended(self):
        self.assertIn("no group", self.shell("users.sh", "check", EMAIL, code=1))
        self.shell("users.sh", "act", EMAIL)
        self.shell("users.sh", "check", EMAIL)
        self.shell("users.sh", "check", "other@example.com", code=1)
        before = self.tree()
        self.shell("users.sh", "act", EMAIL)
        self.assertEqual(self.tree(), before)
        self.assertEqual((self.fake / "made").read_text().splitlines(),
                         ["groupadd yard-clients", "useradd yard-worker", "useradd yard-lane"])
        # Every job's files are under it: nobody else may look in.
        home = self.root / "var/lib/yard-lane"
        home.chmod(0o755)
        self.assertIn("710", self.shell("users.sh", "check", EMAIL, code=1))
        self.shell("users.sh", "act", EMAIL)
        self.shell("users.sh", "check", EMAIL)

    def test_a_group_writable_usr_local_is_mended_before_the_binary_step(self):
        # Setup runs `act` only when `check` fails, so the accounts are already
        # right here: the check must still look at /usr/local.
        self.shell("users.sh", "act", EMAIL)
        (self.root / "usr/local").chmod(0o775)
        self.assertIn("/usr/local is writable by group",
                      self.shell("users.sh", "check", EMAIL, code=1))
        self.shell("users.sh", "act", EMAIL)
        self.shell("users.sh", "check", EMAIL)
        self.act()
        self.shell("binary.sh", "check", COMMIT)

    def test_the_installers_folders_alone_are_changed_and_no_link_is_followed(self):
        usr_local = self.root / "usr/local"
        (usr_local / "bin").chmod(0o775)
        (usr_local / "bin/tool").write_text("tool\n")
        (usr_local / "bin/tool").chmod(0o666)
        # The fake chown keeps each path's owner in this ledger: the tool's is seeded.
        tool = str(usr_local / "bin/tool")
        (self.fake / "owners").write_text(f"{tool} 1002:1002\n")
        self.shell("users.sh", "act", EMAIL)
        self.assertEqual((usr_local / "bin").stat().st_mode & 0o777, 0o755)
        self.assertEqual((usr_local / "bin/tool").stat().st_mode & 0o777, 0o666)
        owners = (self.fake / "owners").read_text().splitlines()
        self.assertEqual([line for line in owners if line.startswith(tool + " ")],
                         [f"{tool} 1002:1002"])
        target = self.root / "opt/elsewhere"
        target.mkdir(parents=True)
        target.chmod(0o775)
        (usr_local / "sbin").symlink_to(target)
        self.assertIn("/usr/local/sbin is a link",
                      self.shell("users.sh", "check", EMAIL, code=1))
        self.assertIn("/usr/local/sbin is a link",
                      self.shell("users.sh", "act", EMAIL, code=1))
        self.assertEqual(target.stat().st_mode & 0o777, 0o775)

    def send(self):
        """The two runs before `act`: the helper's files, then the token."""
        texts = [(HERE / name).read_text() for name in HELPER]
        texts[1] = "#!/bin/sh\nexit 0\n"
        folder = self.root / "run/yard-setup"
        self.run_it(["/usr/bin/python3", "-I", "-c"], "unpack.py", str(folder), *HELPER,
                    stdin=json.dumps(texts))
        self.token = folder / "github-token"
        self.shell("put-secret.sh", str(self.token), stdin=TOKEN)
        self.assertEqual(self.token.stat().st_mode & 0o777, 0o600)
        self.assertEqual(folder.stat().st_mode & 0o777, 0o700)

    def act(self, **options):
        self.send()
        output = self.shell("binary.sh", "act", COMMIT, "owner/name",
                            "/run/yard-setup/github-token", **options)
        self.assertFalse(self.token.exists())
        return output

    def test_the_helpers_own_verified_build_is_installed_once(self):
        self.shell("binary.sh", "check", COMMIT, code=1)
        self.act()
        self.shell("binary.sh", "check", COMMIT)
        request = json.loads((self.fake / "request.json").read_text())
        self.assertEqual((request["action"], request["commit"], request["token"]),
                         ("fetch", COMMIT, TOKEN))
        self.assertEqual((self.root / "usr/local/share/yard/briefs/build.md").read_text(),
                         "brief\n")
        # Again after a lost answer: the build is there, so nothing is fetched.
        (self.fake / "request.json").unlink()
        before = self.tree()
        self.act()
        self.assertEqual(self.tree(), before)
        self.assertFalse((self.fake / "request.json").exists())
        self.shell("binary.sh", "check", COMMIT.replace("0", "f"), code=1)
        self.assertNotIn(TOKEN, self.said)

    def test_a_fetch_that_runs_on_or_fails_installs_nothing(self):
        self.act(code=75, FAKE_ACTIVE="active")
        self.assertIn("no build: the token was refused",
                      self.act(code=1, FAKE_REASON="the token was refused"))
        self.assertEqual(list((self.root / "usr/local/bin").iterdir()), [])
        self.assertNotIn(TOKEN, self.said)

    def put(self, name, text=TOKEN):
        path = f"/run/yard-setup/{name}"
        self.shell("put-secret.sh", str(self.root) + path, stdin=text)
        return path

    def made(self):
        return (self.fake / "made").read_text().splitlines()

    def test_the_network_is_joined_with_a_key_that_does_not_stay(self):
        (self.fake / "tailscale").write_text('{"BackendState": "NeedsLogin"}')
        self.assertIn("NeedsLogin", self.shell("network.sh", "check", "yard-rented", code=1))
        self.shell("network.sh", "act", "yard-rented", self.put("join-key"), code=1,
                   FAKE_REFUSED="1")
        self.assertFalse((self.root / "run/yard-setup/join-key").exists())
        self.shell("network.sh", "act", "yard-rented", self.put("join-key"))
        self.assertFalse((self.root / "run/yard-setup/join-key").exists())
        self.shell("network.sh", "check", "yard-rented")
        self.shell("network.sh", "check", "another-name", code=1)
        self.assertNotIn(TOKEN, self.said)

    def test_the_probe_tells_an_open_port_from_a_refused_one(self):
        with socket.create_server(("127.0.0.1", 0)) as there, socket.socket() as gone:
            gone.bind(("127.0.0.1", 0))  # Bound and not listening: refused.
            ports = [str(each.getsockname()[1]) for each in (there, gone)]
            told = self.run_it(["/usr/bin/python3", "-I", "-c"], "probe.py", "127.0.0.1", *ports)
        self.assertEqual(told, "connected refused\n")

    def test_the_probe_says_when_a_port_timed_out(self):
        said = io.StringIO()
        with mock.patch("socket.create_connection", side_effect=TimeoutError), \
                mock.patch("sys.argv", ["probe.py", "192.0.2.1", "9"]), \
                contextlib.redirect_stdout(said):
            runpy.run_path(str(HERE / "rented/probe.py"))
        self.assertEqual(said.getvalue(), "timed-out\n")

    def test_the_worker_token_is_the_workers_alone_and_a_dead_one_does_not_pass(self):
        self.shell("users.sh", "act", EMAIL)
        live = hashlib.sha256(TOKEN.encode()).hexdigest()
        self.shell("token.sh", "check", stdin=live, code=1)
        file = self.root / "var/lib/yard-worker/worker.token"
        for _ in range(2):
            self.shell("token.sh", "act", self.put("worker-token"))
            self.assertFalse((self.root / "run/yard-setup/worker-token").exists())
            self.assertEqual((file.read_text(), file.stat().st_mode & 0o777), (TOKEN, 0o400))
            self.assertEqual(list(file.parent.glob("worker.token?*")), [])
            with (self.fake / "owners").open("a") as owners:
                owners.write(f"{file} yard-worker:yard-worker\n")
        self.shell("token.sh", "check", stdin=f"{'0' * 64}\n{live}")
        self.shell("token.sh", "check", stdin="0" * 64, code=1)
        self.shell("token.sh", "check", stdin="", code=1)
        # The worker rotated it and stopped before the rename.
        (file.parent / "worker.token.next").write_text("newer")
        self.shell("token.sh", "check", stdin=hashlib.sha256(b"newer").hexdigest())
        self.assertNotIn(TOKEN, self.said)

    def test_the_services_are_written_and_started_once(self):
        self.shell("users.sh", "act", EMAIL)
        files = [["/etc/yard/worker.toml", "host = 'rented'\n", "root:yard-worker", "640"],
                 ["/etc/systemd/system/yard-worker.service", "[Unit]\n", "root:root", "644"]]

        def run(mode, code=0):
            return self.run_it(["/usr/bin/python3", "-I", "-c"], "services.py", mode, code=code,
                               stdin=json.dumps({"files": files, "profile": "export PATH\n"}))

        self.assertIn("there is no /etc/yard/worker.toml", run("check", 1))
        run("act")
        # A newly installed oneshot may be neither active nor enabled.
        for state in ("is-active", "is-enabled"):
            result = subprocess.run([str(self.temp / "bin/systemctl"), state, "--quiet",
                                     "yard-disk-settled.service"],
                                    env={**os.environ, "FAKE": str(self.fake)}, check=False)
            self.assertNotEqual(result.returncode, 0, state)
        run("check")
        dropin = self.root / "etc/systemd/system/yard-runner.service.d/lane-user.conf"
        self.assertEqual(dropin.read_text(), "[Unit]\nWants=user@1002.service\nAfter=user@1002.service\n")
        units = self.root / "etc/systemd/system"
        settled = units / "yard-disk-settled.service"
        self.assertEqual(settled.read_text(),
                         "[Unit]\nDescription=Wait for the rented machine's disk to settle\n"
                         "[Service]\nType=oneshot\nRemainAfterExit=yes\nTimeoutStartSec=500\n"
                         "ExecStart=/bin/bash -c 'for i in {1..480}; do grep -Eq \"^[^ ]+ [^ ]+ [^ ]+ [^ ]+ /(etc|usr|var/lib/yard[^ ]*) .* ascii-lazyfs\" /proc/self/mountinfo || { echo \"settled after $i s\"; exit 0; }; sleep 1; done; echo \"not settled after 480 s\"'\n")
        for name in ("user@1002.service.d", "yard-runner.service.d"):
            disk_dropin = units / name / "yard-disk-settled.conf"
            expected = "[Unit]\nWants=yard-disk-settled.service\nAfter=yard-disk-settled.service\n"
            self.assertEqual(disk_dropin.read_text(), expected)
            disk_dropin.write_text("wrong\n")
            self.assertIn("other text", run("check", 1))
            run("act")
            run("check")
        settled.write_text("wrong\n")
        self.assertIn("other text", run("check", 1))
        run("act")
        run("check")
        # Exercise the installed wait command with mountinfo fixtures and a fake
        # sleep, so no real disk or eight-minute delay is needed.
        command = next(line.removeprefix("ExecStart=") for line in settled.read_text().splitlines()
                       if line.startswith("ExecStart="))
        command = shlex.split(command)
        mounts, sleeps = self.temp / "mountinfo", self.temp / "sleeps"
        sleep = self.temp / "bin/sleep"
        sleep.write_text('#!/bin/sh\necho sleep >>"$SLEEPS"\n'
                         'if [ "$CLEAR" = yes ]; then : >"$MOUNTS"; fi\n')
        sleep.chmod(0o755)
        command[-1] = command[-1].replace("/proc/self/mountinfo", str(mounts))
        env = {**os.environ, "PATH": f"{self.temp / 'bin'}:/usr/bin:/bin",
               "MOUNTS": str(mounts), "SLEEPS": str(sleeps), "CLEAR": "yes"}
        for mountpoint in ("/etc", "/usr", "/var/lib/yard-lane"):
            mounts.write_text(f"45 1 0:32 / {mountpoint} rw - fuse ascii-lazyfs-sys rw\n")
            sleeps.unlink(missing_ok=True)
            result = subprocess.run(command, env=env, capture_output=True, text=True, check=True)
            self.assertEqual(sleeps.read_text().splitlines(), ["sleep"])
            self.assertIn("settled after 2 s", result.stdout)
        mounts.write_text("45 1 0:32 / /var/lib/other rw - fuse ascii-lazyfs-sys rw\n")
        sleeps.unlink(missing_ok=True)
        subprocess.run(command, env=env, capture_output=True, text=True, check=True)
        self.assertFalse(sleeps.exists())
        mounts.write_text("45 1 0:32 / /etc rw - fuse ascii-lazyfs-sys rw\n")
        result = subprocess.run(command, env={**env, "CLEAR": "no"},
                                capture_output=True, text=True, check=True)
        self.assertEqual(len(sleeps.read_text().splitlines()), 480)
        self.assertIn("not settled after 480 s", result.stdout)
        before = self.tree()
        restarts = [line for line in self.made() if line.startswith("restart")]
        run("act")
        self.assertEqual(self.tree(), before)
        self.assertEqual([line for line in self.made() if line.startswith("restart")], restarts)
        # A wake can restore linger without starting the lane user's manager.
        (self.fake / "user@1002.service").unlink()
        self.assertTrue((self.root / "var/lib/systemd/linger/yard-lane").exists())
        self.assertIn("user@1002.service: is-active says no", run("check", 1))
        run("act")
        run("check")
        files[0][1] = "host = 'other'\n"
        self.assertIn("other text", run("check", 1))

    def test_services_check_rejects_a_lingering_user_service_that_is_not_running(self):
        self.shell("users.sh", "act", EMAIL)
        told = json.dumps({"files": [], "profile": "export PATH\n"})
        self.run_it(["/usr/bin/python3", "-I", "-c"], "services.py", "act", stdin=told)
        systemctl = self.temp / "bin/systemctl"
        systemctl.write_text("#!/bin/sh\ncase \"$*\" in *user@*.service*) exit 1;; esac\nexit 0\n")
        self.assertTrue((self.root / "var/lib/systemd/linger/yard-lane").exists())
        self.run_it(["/usr/bin/python3", "-I", "-c"], "services.py", "check", code=1, stdin=told)

    def test_a_unit_is_started_waited_for_and_cleared(self):
        unit = self.fake / "unit"
        self.shell("unit.sh", "poll", "clones", code=3)
        self.shell("unit.sh", "start", "clones", "/run/yard-setup/clones/clones.sh", "run")
        self.assertIn("--unit=yard-setup-clones.service", self.made()[-1])
        self.assertIn("--property=RuntimeMaxSec=1h", self.made()[-1])
        self.shell("unit.sh", "poll", "clones", code=75)
        unit.write_text("active/exited\n")
        self.shell("unit.sh", "poll", "clones")
        self.shell("unit.sh", "poll", "clones", code=3)
        unit.write_text("failed/failed\n")
        output = self.shell("unit.sh", "poll", "clones", code=1)
        self.assertIn("earlier cause", output)
        self.assertIn("the last line", output)
        self.shell("unit.sh", "poll", "clones", code=3)

    def test_each_repo_is_cloned_once_and_the_token_does_not_stay(self):
        self.shell("users.sh", "act", EMAIL)
        self.shell("clones.sh", "check", "owner/one", code=1)
        for repos in (["owner/one"], ["owner/one", "owner/two"]):
            # One token a line; a repo already cloned needs none that works.
            tokens = "another\n" * (len(repos) - 1) + TOKEN
            self.shell("clones.sh", "run", self.put("clone-token", tokens), *repos)
            self.assertFalse((self.root / "run/yard-setup/clone-token").exists())
            self.shell("clones.sh", "check", *repos)
        self.assertEqual([line for line in self.made() if line.startswith("clone")],
                         ["clone https://github.com/owner/one.git",
                          "clone https://github.com/owner/two.git"])
        self.shell("clones.sh", "run", self.put("clone-token"), "owner/three", code=1,
                   FAKE_TOKEN="another")
        self.assertFalse((self.root / "run/yard-setup/clone-token").exists())
        self.assertNotIn(TOKEN, "".join(self.made()) + self.said)
        for path, (_, text) in self.tree().items():
            self.assertNotIn(TOKEN.encode(), text or b"", path)

    def test_the_persons_script_runs_until_it_passes_and_then_not_again(self):
        theirs = self.root / "run/theirs"
        theirs.write_text('#!/bin/sh\necho ran >>"$FAKE/made"\n[ -e "$FAKE/ready" ]\n')
        self.shell("toolchain.sh", "run", "sum", "/run/theirs", code=1)
        self.shell("toolchain.sh", "check", "sum", code=1)
        (self.fake / "ready").touch()
        self.shell("toolchain.sh", "run", "sum", "/run/theirs")
        self.shell("toolchain.sh", "check", "sum")
        self.shell("toolchain.sh", "check", "another", code=1)
        self.assertEqual(self.made(), ["ran", "ran"])

    def test_a_tool_the_lane_user_is_not_signed_in_to_is_named(self):
        self.assertIn("not signed in to: model-tool",
                      self.shell("logins.sh", "model-tool auth status", code=1))
        (self.fake / "signed-in").touch()
        self.shell("logins.sh", "model-tool auth status")

    def test_the_persons_word_stands_for_a_tool_that_cannot_be_asked(self):
        self.shell("users.sh", "act", EMAIL)
        self.assertIn("yard-cannot-check", self.shell("logins.sh", "--person-says", code=1))
        (self.root / "var/lib/yard-lane/.yard-signed-in").touch()
        self.shell("logins.sh", "--person-says")

    def test_the_last_check_names_a_service_that_is_down_or_a_token_a_lane_can_read(self):
        self.shell("users.sh", "act", EMAIL)
        self.assertIn("yard-runner is not running", self.shell("check.sh", "check", code=1))
        (self.fake / "started").touch()
        # Every fake user is this one, so the lane can read the token here.
        (self.root / "var/lib/yard-worker/worker.token").write_text(TOKEN)
        self.assertIn("yard-lane can read", self.shell("check.sh", "check", code=1))
        self.assertNotIn(TOKEN, self.said)


if __name__ == "__main__":
    unittest.main()
