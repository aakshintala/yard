"""Setup step `services` of a rented lane host (docs/design/machines.md,
"First-time setup"): worker.toml, the units, and both services running.
yardd sends this text to the machine and runs it as root:

    python3 -I services.py check|act

Standard input is a JSON object: `files`, a list of [path, text, owner:group,
mode], and `profile`, the text of yard-lane's `.profile`. `check` changes
nothing and exits 1 naming the first thing that is not so. No secret is in it.
"""

import json
import os
import subprocess
import sys

R = os.environ.get("YARD_SETUP_TEST_ROOT", "")
if not R:
    os.environ["PATH"] = "/usr/bin:/bin:/usr/sbin:/sbin"
UNITS = ("yard-runner.service", "yard-worker.service")
LANE = ("runuser", "-u", "yard-lane", "--", "env", f"HOME={R}/var/lib/yard-lane", "/bin/sh", "-c")


def call(*command, **options):
    return subprocess.run(command, capture_output=True, text=True, **options)


def need(*command, **options):
    done = call(*command, **options)
    if done.returncode:
        said = (done.stderr.strip() or "it said nothing").splitlines()[-1]
        sys.exit(f"services: {command[0]} failed: {said}")


def wrong(path, text, owner, mode):
    real = R + path
    if os.path.islink(real) or not os.path.isfile(real):
        return f"there is no {path}"
    with open(real, encoding="utf-8") as file:
        if file.read() != text:
            return f"{path} has other text"
    if call("stat", "-c", "%U:%G %a", real).stdout.strip() != f"{owner} {mode}":
        return f"{path} is not {owner} with mode {mode}"
    return None


def lane_user_unit():
    result = call("id", "-u", "yard-lane")
    uid = result.stdout.strip()
    if result.returncode or not uid.isdecimal():
        sys.exit("services: cannot find yard-lane's uid")
    return f"user@{uid}.service"


def service_files(files, user_unit):
    settled = "yard-disk-settled.service"
    disk_unit = ("[Unit]\nDescription=Wait for the rented machine's disk to settle\n"
                 "[Service]\nType=oneshot\nRemainAfterExit=yes\nTimeoutStartSec=500\n"
                 "ExecStart=/bin/bash -c 'for i in {1..480}; do grep -Eq \"^[^ ]+ [^ ]+ [^ ]+ [^ ]+ /(etc|usr|var/lib/yard[^ ]*) .* ascii-lazyfs\" /proc/self/mountinfo || { echo \"settled after $i s\"; exit 0; }; sleep 1; done; echo \"not settled after 480 s\"'\n")
    disk_dropin = f"[Unit]\nWants={settled}\nAfter={settled}\n"
    return files + [[f"/etc/systemd/system/{settled}", disk_unit, "root:root", "644"],
                    [f"/etc/systemd/system/{user_unit}.d/yard-disk-settled.conf",
                     disk_dropin, "root:root", "644"],
                    ["/etc/systemd/system/yard-runner.service.d/yard-disk-settled.conf",
                     disk_dropin, "root:root", "644"],
                    ["/etc/systemd/system/yard-runner.service.d/lane-user.conf",
                     f"[Unit]\nWants={user_unit}\nAfter={user_unit}\n", "root:root", "644"]]


def check(files, profile):
    user_unit = lane_user_unit()
    for file in service_files(files, user_unit):
        if words := wrong(*file):
            return words
    # As the lane user, so nothing it could plant is followed as root.
    if call(*LANE, 'cat "$HOME/.profile"').stdout != profile:
        return "yard-lane's .profile has other text"
    if not os.path.exists(f"{R}/var/lib/systemd/linger/yard-lane"):
        return "yard-lane does not linger"
    if call("systemctl", "is-active", "--quiet", user_unit).returncode:
        return f"{user_unit}: is-active says no"
    for unit in UNITS:
        for state in ("is-enabled", "is-active"):
            if call("systemctl", state, "--quiet", unit).returncode:
                return f"{unit}: {state} says no"
    return None


def act(files, profile):
    user_unit = lane_user_unit()
    changed = False
    for path, text, owner, mode in service_files(files, user_unit):
        if not wrong(path, text, owner, mode):
            continue
        changed = True
        real = R + path
        os.makedirs(os.path.dirname(real), 0o755, exist_ok=True)
        with open(real + ".new", "w", encoding="utf-8") as file:
            os.fchmod(file.fileno(), 0o600)
            file.write(text)
        os.replace(real + ".new", real)
        need("chown", owner, real)
        os.chmod(real, int(mode, 8))
    if call(*LANE, 'cat "$HOME/.profile"').stdout != profile:
        need(*LANE, 'rm -f "$HOME/.profile" && cat >"$HOME/.profile"', input=profile)
    need("loginctl", "enable-linger", "yard-lane")
    need("systemctl", "daemon-reload")
    need("systemctl", "start", user_unit)
    need("systemctl", "enable", "--now", *UNITS)
    if changed:
        need("systemctl", "restart", *UNITS)


os.umask(0o022)
os.chdir("/")
told = json.load(sys.stdin)
if sys.argv[1:] == ["check"]:
    if said := check(told["files"], told["profile"]):
        sys.exit(f"services: {said}")
elif sys.argv[1:] == ["act"]:
    act(told["files"], told["profile"])
else:
    sys.exit("usage: services.py check|act")
