#!/usr/bin/env python3
"""Copies one role's saved Claude Code conversations and memory from yardd's
account to the role's own account, before the role is switched to it
(docs/design/identities.md section 3, "A Unix user per role", item 6;
deploy/INSTALL.md, "Copying a role's conversations").

  sudo python3 deploy/copy-role-conversations.py <role> <old folder> <new folder>

With --claude-config <dir> the originals are read from <dir>, for a yardd that
runs with CLAUDE_CONFIG_DIR set.

<old folder> is where yardd runs the role's sessions now, and <new folder>
where they will run in the role's account. Run it as root, while none of the
role's sessions run: a conversation copied while it is written is cut short,
and a later run does not replace it.

It copies the one project folder Claude Code keeps for <old folder>, to the
name it derives from <new folder>. The originals stay, and a file already
there is never replaced. It prints each file it copied, and each one it kept
that differs from the original.

Root only starts the two halves. The reader runs as yardd's user and the
writer as the role's, so a link planted in either home reaches nothing its
owner could not reach already, and every copy is the role's own.
"""

import argparse
import os
from pathlib import Path
import pwd
import re
import stat
import sys
import tarfile

CHUNK = 1 << 20
# Beside the project folders, never in one: no saved file can have this path,
# and no project folder this name, which does not start with "-".
TEMP = ".yard-copy.tmp"


class Refused(Exception):
    pass


def project_name(folder):
    """The name Claude Code gives a working folder's project folder, as
    `sessions_dir` in harness/src/claude.rs has it."""
    return re.sub(r"[^A-Za-z0-9]", "-", str(folder))


def account(name):
    try:
        return pwd.getpwnam(name)
    except KeyError:
        raise Refused(f"there is no user {name}") from None


def become(user):
    """Give up root for good, for `user`'s own ids and groups."""
    os.initgroups(user.pw_name, user.pw_gid)
    os.setgid(user.pw_gid)
    os.setuid(user.pw_uid)
    os.umask(0o077)


def plan(role, old, new, yard_user, config=None):
    """The two accounts and the two project folders, or a refusal."""
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]*", role):
        raise Refused(f"{role!r} is not a role's name")
    for folder in (old, new) if config is None else (old, new, config):
        if not os.path.isabs(folder):
            raise Refused(f"{folder} is not an absolute path")
    # A process sees its working folder with every link resolved.
    old, new = Path(os.path.realpath(old)), Path(os.path.realpath(new))
    # `activation_dir` in src/activations.rs. It keeps a wrong argument from
    # handing this role another role's conversations.
    if old.parent.name != ".activations" or old.name != role:
        raise Refused(f"{old} is not {role}'s folder: it must end in .activations/{role}")
    if old.parent.is_dir():
        for other in sorted(os.listdir(old.parent)):
            if other != role and project_name(other) == project_name(role):
                raise Refused(f"the roles {role} and {other} share one project folder: "
                              "their conversations cannot be told apart")
    reader, writer = account(yard_user), account(f"yard-role-{role}")
    if writer.pw_uid in (0, reader.pw_uid):
        raise Refused(f"{writer.pw_name} is not an account of its own")
    home = os.stat(writer.pw_dir)
    if home.st_uid != writer.pw_uid or stat.S_IMODE(home.st_mode) & 0o077:
        raise Refused(f"{writer.pw_dir} must be owned by {writer.pw_name}, mode 0700")
    config = Path(reader.pw_dir, ".claude") if config is None else Path(config)
    source = config / "projects" / project_name(old)
    target = Path(writer.pw_dir, ".claude/projects", project_name(new))
    if source.is_symlink():
        raise Refused(f"{source} is a link: it may lead to another role's conversations")
    if not source.is_dir():
        raise Refused(f"{role} has nothing saved at {source}")
    return reader, writer, source, target


def fail(error):
    raise error


def read(source, stream):
    """Send every regular file under `source`, following no link, `source`
    itself included."""
    # Everything is opened relative to this descriptor or one under it, so a
    # folder swapped for a link while this runs leads nowhere else.
    root = os.open(source, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        with tarfile.open(fileobj=stream, mode="w|", format=tarfile.PAX_FORMAT) as tar:
            for folder, folders, files, inside in os.fwalk(".", onerror=fail, dir_fd=root):
                folders.sort()
                links = [f for f in folders
                         if stat.S_ISLNK(os.lstat(f, dir_fd=inside).st_mode)]
                for name in sorted(files + links):
                    relative = os.path.normpath(os.path.join(folder, name))
                    if not stat.S_ISREG(os.lstat(name, dir_fd=inside).st_mode):
                        print(f"skipped, not a regular file: {relative!r}", flush=True)
                        continue
                    opened = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK,
                                     dir_fd=inside)
                    with open(opened, "rb") as file:
                        tar.addfile(tar.gettarinfo(arcname=relative, fileobj=file), file)
    finally:
        os.close(root)


def same(data, path):
    """Whether the file at `path` holds just what is left of `data`."""
    try:
        opened = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except OSError:
        return False
    with open(opened, "rb") as file:
        if not stat.S_ISREG(os.fstat(opened).st_mode):
            return False
        while chunk := data.read(CHUNK):
            if file.read(len(chunk)) != chunk:
                return False
        return not file.read(1)


def write(target, stream):
    """Put each file that is not under `target` there, whole or not at all."""
    copied, there, differ = [], 0, 0
    target.mkdir(mode=0o700, parents=True, exist_ok=True)
    target.chmod(0o700)
    temp = target.parent / TEMP
    temp.unlink(missing_ok=True)  # A run that was killed left it.
    with tarfile.open(fileobj=stream, mode="r|") as tar:
        for member in tar:
            path, data = target / member.name, tar.extractfile(member)
            if os.path.lexists(path):
                if same(data, path):
                    there += 1
                else:
                    differ += 1
                    print(f"kept, differs from the original: {member.name!r}")
                continue
            path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            try:
                with open(os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as file:
                    while chunk := data.read(CHUNK):
                        file.write(chunk)
                os.utime(temp, (member.mtime, member.mtime))
                os.link(temp, path)  # Unlike a rename, never replaces.
            finally:
                temp.unlink(missing_ok=True)
            copied.append(member.name)
            print(f"copied: {member.name!r}")
    conversations = sum("/" not in name and name.endswith(".jsonl") for name in copied)
    memory = sum(name.startswith("memory/") for name in copied)
    print(f"{len(copied)} files copied ({conversations} conversations, {memory} memory files), "
          f"{there} already there, {differ} kept that differ", flush=True)


def child(user, work, folder, mine, other):
    """Run `work` on `folder` as `user`, with the pipe's end `mine`."""
    pid = os.fork()
    if pid:
        return pid
    code = 1
    try:
        os.close(other)
        become(user)
        with open(mine, "rb" if work is write else "wb") as stream:
            work(folder, stream)
        code = 0
    except BaseException as error:
        print(f"copy-role-conversations.py: as {user.pw_name}: {error}", file=sys.stderr)
    finally:
        try:
            sys.stdout.flush()
            sys.stderr.flush()
        finally:
            os._exit(code)


def main(arguments=None):
    parser = argparse.ArgumentParser(
        description="Copy one role's saved conversations and memory to its own account. "
                    "Stop the role's sessions first.")
    parser.add_argument("role")
    parser.add_argument("old", help="the folder yardd runs the role's sessions in now")
    parser.add_argument("new", help="the folder they will run in, in the role's account")
    parser.add_argument("--yard-user", default="yard", help="yardd's user (default: yard)")
    parser.add_argument("--claude-config", metavar="DIR",
                        help="yardd's CLAUDE_CONFIG_DIR, when it has one "
                             "(default: .claude in yardd's home)")
    given = parser.parse_args(arguments)
    try:
        if os.geteuid() != 0:
            raise Refused("run as root")
        reader, writer, source, target = plan(
            given.role, given.old, given.new, given.yard_user, given.claude_config)
    except (Refused, OSError) as error:
        print(f"copy-role-conversations.py: {error}", file=sys.stderr)
        return 1
    print(f"{given.role}: {source} -> {target}", flush=True)
    out, into = os.pipe()
    children = [child(reader, read, source, into, out), child(writer, write, target, out, into)]
    os.close(out)
    os.close(into)
    ends = [os.waitpid(pid, 0)[1] for pid in children]
    if any(ends):
        print("copy-role-conversations.py: the copy is not complete: run it again",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
