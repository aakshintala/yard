#!/usr/bin/env python3
"""Prebuild the live-test programs under the same lock as build_and_take."""
import fcntl
import json
import os
from pathlib import Path
import subprocess

app = Path(__file__).resolve().parent.parent
cargo = os.environ.get("CARGO", "cargo")
metadata = json.loads(subprocess.check_output(
    [cargo, "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=app
))
target = Path(metadata["target_directory"]) / "yard-live"
target.mkdir(parents=True, exist_ok=True)
with (target / "app-tests.lock").open("w") as lock:
    fcntl.flock(lock, fcntl.LOCK_EX)
    subprocess.run(
        [cargo, "build", "--locked", "--bins", "--example", "app_store"],
        cwd=app / "../yard", env={**os.environ, "CARGO_TARGET_DIR": str(target)}, check=True,
    )
