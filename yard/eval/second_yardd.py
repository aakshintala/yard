#!/usr/bin/env python3
"""Section 8.2's second `yardd`: build it, start it, stop it (docs/design/eval.md,
section 8.2; bench.md, section 5). The bench's run and the eval's yard arm both use it.

  second_yardd.py build  build `yardd` and `yard` from a commit into <dir>/bin
  second_yardd.py start  start <dir>/bin/yardd on a config inside <dir>
  second_yardd.py stop   stop the instance started in <dir>
  second_yardd.py watch  wait for EOF on stdin, then stop the instance in <dir>

An instance's directory holds its binary, its config and, by the config's relative
paths, its database, clones, worktrees and socket. It is started with `YARD_URL`,
`YARD_CONFIG`, `YARD_TOKEN` and `YARD_JOB` cleared (a token it did not issue makes it
refuse every request), from its own directory, so nothing of the real `yardd` reaches
it. No service is installed: the process lives while the run that started it does. A
watcher, started before `yardd`, holds the read end of a pipe the run keeps open; when the run ends in any way,
SIGKILL included, the pipe closes and the watcher stops the instance (t-748).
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
_tethers = {}  # instance directory -> the write end of its watcher's pipe, open while this process lives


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


def tether(d, popen=subprocess.Popen):
    """Starts the watcher for the instance in `d`: `watch` in a session of its own, so a kill of
    this process's group spares it, reading a pipe whose only write end this process holds. When
    this process ends, however it ends, the kernel closes that end and the watcher stops the
    instance. The write end is not inherited by any child, `yardd` included."""
    d = os.path.abspath(d)
    r, w = os.pipe()
    try:
        with open(os.path.join(d, LOG), "a") as log:
            popen([sys.executable, "-I", os.path.abspath(__file__), "watch", "--dir", d], stdin=r, stdout=log, stderr=log, start_new_session=True)
    except BaseException:
        os.close(w)
        raise
    finally:
        os.close(r)
    old = _tethers.pop(d, None)
    if old is not None:
        os.close(old)
    _tethers[d] = w


def watch(d, stdin=None, **kw):
    """The watcher's body: blocks until its pipe closes, then stops the instance. With no pidfile
    yet (the starter died between spawning `yardd` and writing it), it ends the instance's processes
    by their command lines, as `stop` does for the jobs that outlive `yardd`."""
    (stdin or sys.stdin.buffer).read()
    if stop(d, **kw):
        return True
    rest = leftovers(d, kw.get("run", subprocess.run))
    if rest:
        end_all(rest, d, **{k: v for k, v in kw.items() if k != "run"})
    return False


def start(d, config, wait_secs=60, popen=subprocess.Popen, run=subprocess.run, sleep=time.sleep, tie=True):
    """Starts the instance and waits until `yard status` answers through its socket. With `tie`,
    a watcher stops the instance when this process ends (`tether`)."""
    if not os.path.abspath(config).startswith(os.path.abspath(d) + os.sep):
        raise SystemExit("the config %s is not inside the instance's directory %s" % (config, d))
    if tie:
        tether(d)  # first: from here on, a starter that dies for any reason takes the instance with it
    with open(os.path.join(d, LOG), "a") as log:
        p = popen([bin_path(d, "yardd"), "--config", config], cwd=d, env=instance_env(), stdout=log, stderr=log, start_new_session=True)
    try:
        with open(os.path.join(d, PIDFILE), "w") as f:
            f.write("%d\n" % p.pid)
    except BaseException:
        p.kill()
        raise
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
    return not zombie(pid)


def zombie(pid, read=None):
    """Whether the process has ended and only waits for its parent to reap it (Linux, from
    `/proc/<pid>/stat`): `kill(pid, 0)` still finds it, though it no longer runs. Who reaps it
    is not this run's to say: a check's supervisor adopts orphans (t-1196). Elsewhere, False."""
    if read is None:
        def read(path):
            with open(path) as f:
                return f.read()
    try:
        text = read(f"/proc/{pid}/stat")
    except OSError:
        return False
    fields = text.rpartition(")")[2].split()
    return bool(fields) and fields[0] == "Z"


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


def end_all(pids, d, wait_secs=30, kill=os.kill, sleep=time.sleep):
    """SIGTERM, then SIGKILL, each of `pids` until none is alive; raises when one survives."""
    def gone():
        return not any(alive(p, kill) for p in pids)

    for sig in (signal.SIGTERM, signal.SIGKILL):
        for p in pids:
            try:
                kill(p, sig)
            except ProcessLookupError:
                pass
        for _ in range(wait_secs):
            if gone():
                return
            sleep(1)
    if not gone():
        raise RuntimeError("could not stop %s in %s" % (", ".join(str(p) for p in pids if alive(p, kill)), d))


def stop(d, wait_secs=30, kill=os.kill, sleep=time.sleep, run=subprocess.run):
    """Stops the process this script started in `d`, by the id it wrote: SIGTERM, then SIGKILL
    when it has not gone in `wait_secs`. Then every leftover process of the instance, its jobs,
    is killed the same way. Raises while anything of the instance is alive, and keeps the
    pidfile then, so a second call finishes the job."""
    path = os.path.join(d, PIDFILE)
    if not os.path.exists(path):
        return False
    with open(path) as f:
        text = f.read().strip()
    pids = [int(text)] if text.isdigit() else []  # a starter killed mid-write leaves it empty
    end_all(pids, d, wait_secs, kill, sleep)
    rest = leftovers(d, run)
    if rest:
        end_all(rest, d, wait_secs, kill, sleep)
    try:
        os.remove(path)
    except FileNotFoundError:  # the watcher stopped it too
        pass
    w = _tethers.pop(d, None)
    if w is not None:
        os.close(w)  # the watcher wakes, finds no pidfile and exits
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
    sub.add_parser("watch")
    for x in (b, s, sub.choices["stop"], sub.choices["watch"]):
        x.add_argument("--dir", required=True, help="the instance's directory, outside the real yardd's")
    args = p.parse_args(argv)
    if args.cmd == "build":
        build(args.commit, args.clone, args.dir)
    elif args.cmd == "start":
        print(start(args.dir, args.config, tie=False))  # this command exits at once: the caller stops it
    elif args.cmd == "watch":
        watch(args.dir)
    else:
        stop(args.dir)
    return 0


if __name__ == "__main__":
    sys.exit(main())
