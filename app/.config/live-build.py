#!/usr/bin/env python3
"""Build live-test programs, either as nextest setup or under the caller's lock."""
import fcntl
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

app = Path(__file__).resolve().parent.parent
cargo = os.environ.get("CARGO", "cargo")


def build(target):
    # A split CI run builds the programs once, on another machine (app.yml).
    prebuilt = os.environ.get("YARD_LIVE_PREBUILT")
    if prebuilt:
        take(Path(prebuilt), target / "debug")
        return
    # Cargo supplies these for the app's test process, but not for nextest's
    # setup script. They belong to the app, not to the yard being built.
    env = {
        key: value for key, value in os.environ.items()
        if key not in {"CARGO_MANIFEST_DIR", "CARGO_MANIFEST_LINKS", "OUT_DIR"}
        and not key.startswith("CARGO_PKG_")
    }
    env["CARGO_TARGET_DIR"] = str(target)
    subprocess.run(
        [cargo, "build", "--locked", "--bins", "--example", "app_store"],
        cwd=app / "../yard", env=env, check=True,
    )


def take(prebuilt, debug):
    (debug / "examples").mkdir(parents=True, exist_ok=True)
    for name, to in (("yardd", "yardd"), ("yard", "yard"), ("app_store", "examples/app_store")):
        # Renamed into place: a program another test has started is never written over.
        new = debug / f"{to}.new"
        shutil.copyfile(prebuilt / name, new)
        new.chmod(0o755)
        os.replace(new, debug / to)


if len(sys.argv) == 3 and sys.argv[1] == "--locked-target":
    # The Rust caller holds app-tests.lock through build and copy.
    build(Path(sys.argv[2]))
elif len(sys.argv) == 1:
    metadata = json.loads(subprocess.check_output(
        [cargo, "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=app
    ))
    target = Path(metadata["target_directory"]) / "yard-live"
    target.mkdir(parents=True, exist_ok=True)
    with (target / "app-tests.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        build(target)
else:
    sys.exit("usage: live-build.py [--locked-target TARGET]")
