#!/usr/bin/env python3
"""Section 8.2's second `yardd`: build it, start it, stop it (docs/design/eval.md,
section 8.2; bench.md, section 5). The bench's run and the eval's yard arm both use it.

  second_yardd.py build  build `yardd` and `yard` from a commit into <dir>/bin
  second_yardd.py start  start <dir>/bin/yardd on a config inside <dir>
  second_yardd.py stop   stop the instance started in <dir>

An instance's directory holds its binary, its config and, by the config's relative
paths, its database, clones, worktrees and socket. It is started with `YARD_URL`,
`YARD_CONFIG`, `YARD_TOKEN` and `YARD_JOB` cleared (a token it did not issue makes it
refuse every request), from its own directory, so nothing of the real `yardd` reaches
it. No service is installed: the process lives while the run that started it does.
Standard library only.
"""
import argparse
import os
import shutil
import signal
import subprocess
import sys
import time

BINARIES = ("yardd", "yard")
PIDFILE = "yardd.pid"
LOG = "yardd.log"


def bin_path(d, name):
    return os.path.join(d, "bin", name)


def build(commit, clone, d, run=subprocess.run):
    """Checks the commit out beside the binary and builds both programs from it. The
    crate is the repo's `yard/` directory; its target directory is the instance's own,
    so the real `yardd`'s builds are not touched."""
    src = os.path.join(d, "src")
    if not os.path.isdir(src):
        run(["git", "-C", clone, "worktree", "add", "--detach", src, commit], check=True)
    head = run(["git", "-C", src, "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
    if head != commit:
        raise SystemExit("%s is at %s, not %s: remove it and build again" % (src, head, commit))
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(d, "target"))
    run(["cargo", "build", "--release", "--locked", "--bin", "yardd", "--bin", "yard"], cwd=os.path.join(src, "yard"), env=env, check=True)
    os.makedirs(os.path.join(d, "bin"), exist_ok=True)
    for name in BINARIES:
        shutil.copy2(os.path.join(d, "target", "release", name), bin_path(d, name))


def instance_env(environ=None):
    """The environment an instance starts in: the caller's, without the real `yardd`'s address,
    config, token or job: a token the instance did not issue makes it refuse every request."""
    env = dict(os.environ if environ is None else environ)
    for name in ("YARD_URL", "YARD_CONFIG", "YARD_TOKEN", "YARD_JOB"):
        env.pop(name, None)
    return env


def yard(d, config, *args, run=subprocess.run, **kw):
    """Runs this instance's own `yard` against its config."""
    return run([bin_path(d, "yard"), "--config", config, *args], env=instance_env(), cwd=d, capture_output=True, text=True, **kw)


def start(d, config, wait_secs=60, popen=subprocess.Popen, run=subprocess.run, sleep=time.sleep):
    """Starts the instance and waits until `yard status` answers through its socket."""
    if not os.path.abspath(config).startswith(os.path.abspath(d) + os.sep):
        raise SystemExit("the config %s is not inside the instance's directory %s" % (config, d))
    with open(os.path.join(d, LOG), "a") as log:
        p = popen([bin_path(d, "yardd"), "--config", config], cwd=d, env=instance_env(), stdout=log, stderr=log, start_new_session=True)
    with open(os.path.join(d, PIDFILE), "w") as f:
        f.write("%d\n" % p.pid)
    for _ in range(wait_secs):
        if p.poll() is not None:
            raise SystemExit("yardd in %s exited %s: see %s" % (d, p.returncode, os.path.join(d, LOG)))
        if yard(d, config, "status", run=run).returncode == 0:
            return p.pid
        sleep(1)
    stop(d)
    raise SystemExit("yardd in %s did not answer `yard status` in %d seconds" % (d, wait_secs))


def alive(pid, kill=os.kill):
    """Whether the process is running. A child of ours that was killed and not reaped still
    answers `kill(pid, 0)`, so it is reaped first."""
    try:
        if os.waitpid(pid, os.WNOHANG)[0] == pid:
            return False
    except ChildProcessError:
        pass
    try:
        kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


def leftovers(d, run=subprocess.run):
    """Process ids, other than this one and its parent, whose command line holds the instance's
    directory: yard's jobs run in sessions of their own and outlive `yardd`."""
    out = run(["ps", "-axo", "pid=,args="], capture_output=True, text=True).stdout
    mine = {os.getpid(), os.getppid()}
    marker = os.path.abspath(d) + os.sep
    found = []
    for line in out.splitlines():
        pid, _, args = line.strip().partition(" ")
        if pid.isdigit() and int(pid) not in mine and marker in args:
            found.append(int(pid))
    return found


def stop(d, wait_secs=30, kill=os.kill, sleep=time.sleep, run=subprocess.run):
    """Stops the process this script started in `d`, by the id it wrote: SIGTERM, then SIGKILL
    when it has not gone in `wait_secs`. Then every leftover process of the instance, its jobs,
    is killed the same way. Raises while anything of the instance is alive, and keeps the
    pidfile then, so a second call finishes the job."""
    path = os.path.join(d, PIDFILE)
    if not os.path.exists(path):
        return False
    with open(path) as f:
        pid = int(f.read().strip())

    def gone(pids):
        return not any(alive(p, kill) for p in pids)

    def end(pids):
        for sig in (signal.SIGTERM, signal.SIGKILL):
            for p in pids:
                try:
                    kill(p, sig)
                except ProcessLookupError:
                    pass
            for _ in range(wait_secs):
                if gone(pids):
                    return
                sleep(1)
        if not gone(pids):
            raise RuntimeError("could not stop %s in %s" % (", ".join(str(p) for p in pids if alive(p, kill)), d))

    end([pid])
    rest = leftovers(d, run)
    if rest:
        end(rest)
    os.remove(path)
    return True


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("--commit", required=True, help="the recorded commit, in full")
    b.add_argument("--clone", required=True, help="a clone of yard's repo holding the commit")
    s = sub.add_parser("start")
    s.add_argument("--config", required=True, help="the instance's config, inside --dir")
    sub.add_parser("stop")
    for x in (b, s, sub.choices["stop"]):
        x.add_argument("--dir", required=True, help="the instance's directory, outside the real yardd's")
    args = p.parse_args(argv)
    if args.cmd == "build":
        build(args.commit, args.clone, args.dir)
    elif args.cmd == "start":
        print(start(args.dir, args.config))
    else:
        stop(args.dir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
