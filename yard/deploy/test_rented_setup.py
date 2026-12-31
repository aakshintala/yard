"""Hermetic tests of the scripts that prepare a rented lane host, in rented/.

They run under a temp folder that stands for `/`. The commands that need root,
the update helper and the wait for it are fakes on PATH; the helper's installer
is the real one. No user, service or network is touched.
"""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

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
    "chown": ":",
    "systemctl": '[ "$1" != show ] || echo "${FAKE_ACTIVE:-inactive}"',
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
                "FAKE": str(self.fake), "FAKE_COMMIT": COMMIT,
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


if __name__ == "__main__":
    unittest.main()
