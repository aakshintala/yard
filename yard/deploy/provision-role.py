#!/usr/bin/env python3
"""Provision a fresh target role account, or check its boundary/install policy.

Administrator-only, deliberately separate from the role runner and the worker.
Never migrates an existing account or copies a login. See INSTALL.md.
"""
import argparse
import grp
import hashlib
import json
import os
from pathlib import Path
import plistlib
import pwd
import re
import shutil
import stat
import subprocess
import sys


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True,
                          env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"}).stdout


def digest(settings, system):
    h = hashlib.sha256()
    for value in (settings, system):
        h.update(len(value).to_bytes(8, "big"))
        h.update(value)
    return h.hexdigest()


def protected(path):
    """Reject role-writable ancestors and symlinks, including a missing file."""
    path = Path(path)
    if not path.is_absolute():
        raise ValueError("protected path must be absolute")
    for part in (path, *path.parents):
        info = part.lstat()
        if info.st_uid != 0 or info.st_mode & 0o022 or stat.S_ISLNK(info.st_mode):
            raise ValueError("protected path must be root-owned and not writable or linked")


def folder(path, uid, gid, mode):
    path = Path(path)
    # Never repair a preexisting account's folder or follow a role's symlink.
    protected(path.parent)
    if path.exists() or path.is_symlink():
        raise ValueError("provisioning destination already exists")
    path.mkdir(mode=mode)
    os.chown(path, uid, gid)
    path.chmod(mode)


def write_root(path, data, gid=0, mode=0o640):
    path = Path(path)
    protected(path.parent)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as file:
        file.write(data)
        file.flush()
        os.fchown(file.fileno(), 0, gid)
        os.fchmod(file.fileno(), mode)


def probe(account, paths):
    """Try real reads as the role, with no root/owner login environment."""
    def become_role():
        os.setgroups([account.pw_gid])
        os.setgid(account.pw_gid)
        os.setuid(account.pw_uid)
    # A failed probe is not evidence of denied access. The child distinguishes
    # PermissionError from missing files, bad code and any other failure.
    code = """import sys
for path in sys.argv[1:]:
    try:
        f = open(path, 'rb')
    except PermissionError:
        continue
    except IsADirectoryError:
        # open(2), unlike Python open(), can test directory read permission.
        import os
        fd = os.open(path, os.O_RDONLY)
        os.close(fd)
        sys.exit(1)
    except Exception:
        sys.exit(2)
    else:
        f.close()
        sys.exit(1)
"""
    result = subprocess.run([sys.executable, "-I", "-c", code, *map(str, paths)],
                            env={"HOME": account.pw_dir, "PATH": "/usr/bin:/bin"},
                            preexec_fn=become_role, capture_output=True)
    if result.returncode != 0:
        raise ValueError("protected read probe failed or exposed a protected location")


def check_account(mapping):
    if mapping["account"] != "yard-role-" + mapping["role"]:
        raise ValueError("mapping must name the role's dedicated account")
    account = pwd.getpwnam(mapping["account"])
    if account.pw_uid != mapping["uid"] or account.pw_gid != mapping["gid"] or account.pw_uid == 0:
        raise ValueError("account uid/gid mapping changed")
    if account.pw_dir != mapping["home"] or account.pw_shell not in ("/usr/sbin/nologin", "/usr/bin/false"):
        raise ValueError("role home or non-login shell changed")
    if grp.getgrgid(account.pw_gid).gr_name != account.pw_name:
        raise ValueError("role primary group must be its own")
    if sys.platform == "darwin":
        for key, expected in (("IsHidden", "1"), ("Password", "*")):
            if run("dscl", ".", "-read", "/Users/" + account.pw_name, key).strip() != key + ": " + expected:
                raise ValueError("Mac role must be hidden with no password")
    else:
        password = run("getent", "shadow", account.pw_name).split(":")[1]
        if not password.startswith(("!", "*")):
            raise ValueError("Linux role password must be locked")
    if set(os.getgrouplist(account.pw_name, account.pw_gid)) != {account.pw_gid}:
        raise ValueError("role must belong only to its own group (never staff/admin/sudo)")
    for name in ("", "jobs", "tmp", "session", "clones", "worktrees"):
        path = Path(account.pw_dir) / name
        info = path.lstat()
        if not stat.S_ISDIR(info.st_mode) or info.st_uid != account.pw_uid or stat.S_IMODE(info.st_mode) != 0o700:
            raise ValueError("role writable directories must be private (0700), owned and not links")
    if shutil.which("sudo"):
        result = subprocess.run(["sudo", "-n", "-l", "-U", account.pw_name],
                                capture_output=True, env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"})
        denial = result.stdout + result.stderr
        # sudo-rs exits 0 on a denial; sudo exits 1. Either one, with a denial line
        # that starts the line (a listing's indented entries never count).
        denial_lines = [line for line in denial.splitlines() if line.startswith(b"User ")]
        if result.returncode not in (0, 1) or b"may run the following commands" in denial or not any(
                text in line for line in denial_lines for text in
                (b"not allowed to run sudo", b"may not run sudo")):
            raise ValueError("role has sudo permissions or sudo denial could not be verified")
    for path in mapping["protected"]:
        # Check existence as root first; missing evidence is not a successful denial.
        Path(path).stat()
    probe(account, mapping["protected"])
    return account


def create_account(name, home, platform):
    try:
        pwd.getpwnam(name)
    except KeyError:
        pass
    else:
        raise ValueError("account already exists; use --check, never adopt a person's account")
    try:
        grp.getgrnam(name)
    except KeyError:
        pass
    else:
        raise ValueError("role group already exists; never adopt a shared group")
    if platform == "linux":
        run("useradd", "--system", "--user-group", "--no-create-home", "--home-dir", str(home),
            "--shell", "/usr/sbin/nologin", name)
    elif platform == "darwin":
        ids = set()
        for kind, key in (("Users", "UniqueID"), ("Groups", "PrimaryGroupID")):
            for line in run("dscl", ".", "-list", "/" + kind, key).splitlines():
                ids.add(int(line.split()[-1]))
        uid = next((n for n in range(450, 500) if n not in ids), None)
        if uid is None:
            raise ValueError("no free hidden account id")
        run("dscl", ".", "-create", "/Groups/" + name)
        run("dscl", ".", "-create", "/Groups/" + name, "PrimaryGroupID", str(uid))
        for key, value in (("UniqueID", str(uid)), ("PrimaryGroupID", str(uid)),
                           ("NFSHomeDirectory", str(home)), ("UserShell", "/usr/bin/false"),
                           ("Password", "*"), ("IsHidden", "1")):
            run("dscl", ".", "-create", "/Users/" + name, key, value)
    else:
        raise ValueError("only Linux and macOS are supported")
    return pwd.getpwnam(name)


def install_policy(mapping, settings_file, system_file):
    root = Path(mapping["policy"])
    protected(root)
    settings, system = Path(settings_file).read_bytes(), Path(system_file).read_bytes()
    json.loads(settings)  # Refuse broken settings before publishing any bundle.
    key = digest(settings, system)
    bundle = root / key
    # Immutable, content-addressed bundles. Never edit one under a running job.
    if bundle.exists():
        for name, data in (("settings.json", settings), ("system.md", system)):
            protected(bundle / name)
            if (bundle / name).read_bytes() != data:
                raise ValueError("installed bundle differs from its digest")
    else:
        folder(bundle, 0, 0, 0o755)
        write_root(bundle / "settings.json", settings, mode=0o444)
        write_root(bundle / "system.md", system, mode=0o444)
    return key


def check_command(text):
    """The activation check's argv. Its program and every absolute path in it
    must be the administrator's, since the role runs what they hold."""
    if text is None:
        raise ValueError("--activation-check is required: a role on another machine is held without it")
    argv = json.loads(text)
    if not isinstance(argv, list) or not argv or not all(isinstance(a, str) and a for a in argv):
        raise ValueError("activation check must be a JSON list of strings")
    if not Path(argv[0]).is_absolute():
        raise ValueError("activation check program must be absolute")
    for arg in argv:
        if Path(arg).is_absolute():
            # A distribution links its python3: what counts is the file it ends at.
            protected(os.path.realpath(arg))
            for part in (Path(arg), *Path(arg).parents):
                info = part.lstat()
                if info.st_uid != 0 or (info.st_mode & 0o022 and not stat.S_ISLNK(info.st_mode)):
                    raise ValueError("activation check path must be root-owned and not writable")
    return argv


def install_service(mapping, config, service):
    """Let the service peer (a user name) reach the runner's socket, and install
    what starts the runner. Each part already in place is left as it is."""
    name, home = mapping["account"], mapping["home"]
    if sys.platform == "linux":
        run("usermod", "-aG", name, service)
        unit = Path(__file__).parent / "systemd/yard-target-role-runner@.service"
        destination = Path("/etc/systemd/system/yard-target-role-runner@.service")
        # The template is shared; do not overwrite an administrator's unit.
        if not destination.exists():
            write_root(destination, unit.read_bytes(), mode=0o644)
    else:
        run("dseditgroup", "-o", "edit", "-a", service, "-t", "user", name)
        daemon = dict(Label="com.yard.target-role." + mapping["role"], UserName=name, GroupName=name,
                      ProgramArguments=["/usr/bin/env", "-i", "HOME=" + home,
                                        "PATH=/usr/local/bin:/usr/bin:/bin", "/usr/local/bin/yard",
                                        "runner", "--confined", "--config", str(config)],
                      WorkingDirectory=home, Umask=0o077, RunAtLoad=True, KeepAlive=True)
        destination = Path("/Library/LaunchDaemons") / (daemon["Label"] + ".plist")
        if not destination.exists():
            write_root(destination, plistlib.dumps(daemon), mode=0o644)


def provision(args):
    role = args.role
    if not re.fullmatch(r"[a-z][a-z0-9_-]{0,31}", role) or role in ("owner", "admin", "all", "yardd"):
        raise ValueError("invalid stable role identity")
    platform = sys.platform
    if platform not in ("linux", "darwin"):
        raise ValueError("only Linux and macOS are supported")
    activation_check = check_command(args.activation_check)
    name = "yard-role-" + role
    service = pwd.getpwnam(args.service_user)
    if service.pw_uid == 0 or service.pw_name == name:
        raise ValueError("service peer must be a distinct non-root account")
    probes = [*args.owner_home, args.store, *args.key, *args.worker_token, *args.other_role_home]
    for path in probes:
        if not Path(path).is_absolute():
            raise ValueError("protected probes must be absolute")
        Path(path).stat()
    base = Path("/var/lib" if platform == "linux" else "/Library/Yard")
    etc = Path("/etc/yard" if platform == "linux" else "/Library/Yard/config").resolve()
    runtime = Path("/run" if platform == "linux" else "/Library/Yard/run")
    # Parents are an explicit administrator prerequisite, not directories made
    # recursively through an unchecked existing tree.
    for path in (base, etc, runtime):
        protected(path)
    home = base / name
    policy = etc / ("target-policy-" + role)
    config = etc / ("target-role-" + role + ".toml")
    mapping_file = etc / ("target-role-" + role + ".json")
    socket_dir = runtime / name
    for path in (home, policy, config, mapping_file, socket_dir):
        if path.exists() or path.is_symlink():
            raise ValueError("target provisioning destination already exists")
    account = create_account(name, home, platform)
    folder(home, account.pw_uid, account.pw_gid, 0o700)
    # Home is role-owned, but newly created and no role service is running yet.
    for child in ("jobs", "tmp", "session", "clones", "worktrees"):
        path = home / child
        path.mkdir(mode=0o700)
        os.chown(path, account.pw_uid, account.pw_gid)
    folder(policy, 0, 0, 0o755)
    folder(socket_dir, account.pw_uid, account.pw_gid, 0o750)
    mapping = dict(role=role, account=name, uid=account.pw_uid, gid=account.pw_gid,
                   home=str(home), policy=str(policy), socket=str(socket_dir / "runner.sock"),
                   service_uid=service.pw_uid, protected=probes)
    check_account(mapping)
    key = install_policy(mapping, args.settings, args.system)
    # JSON strings are valid TOML basic strings for these administrator paths.
    q = json.dumps
    text = '\n'.join(f'{key} = {q(value)}' for key, value in dict(
        yardd="127.0.0.1:1", host="role:" + role, token_file=args.worker_token[0],
        yard="/usr/local/bin/yard", state=str(home / "jobs"), check_tmp=str(home / "tmp"),
        clones=str(home / "clones"), worktrees=str(home / "worktrees"),
        path="/usr/local/bin:/usr/bin:/bin", runner=mapping["socket"]).items())
    text += '\n[role]\n' + '\n'.join(f'{key} = {q(value)}' for key, value in dict(
        user=str(service.pw_uid), store=args.store, app_keys=args.key, worker_tokens=args.worker_token).items())
    text += '\n[role.target]\n' + '\n'.join(f'{key} = {q(value)}' for key, value in dict(
        name=role, account=name, home=str(home), policy=str(policy), protected=probes,
        activation_check=activation_check).items()) + '\n'
    write_root(config, text.encode(), account.pw_gid)
    # The trusted worker reads this mapping; keep writes administrator-only.
    write_root(mapping_file, (json.dumps(mapping, indent=2) + '\n').encode(), service.pw_gid)
    install_service(mapping, config, service.pw_name)
    print(json.dumps(dict(mapping=str(mapping_file), policy_digest=key,
                          status="installed; restart service peer for group membership, then enable runner")))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", type=Path, help="check an installed protected mapping only")
    parser.add_argument("--install-policy", type=Path, help="install a policy for an existing mapping")
    parser.add_argument("--install-service", type=Path,
                        help="finish the group and service of an existing mapping")
    parser.add_argument("--settings", type=Path)
    parser.add_argument("--system", type=Path)
    parser.add_argument("--role")
    parser.add_argument("--service-user")
    parser.add_argument("--owner-home", action="append")
    parser.add_argument("--other-role-home", action="append")
    parser.add_argument("--store")
    parser.add_argument("--key", action="append")
    parser.add_argument("--worker-token", action="append")
    parser.add_argument("--activation-check", metavar="JSON",
                        help="the command, as a JSON list, that checks a harness's tool in the role's account")
    args = parser.parse_args()
    if os.geteuid() != 0:
        parser.error("run as the machine administrator (root)")
    chosen = [file for file in (args.check, args.install_policy, args.install_service) if file]
    if len(chosen) > 1:
        parser.error("choose check, policy or service installation")
    if chosen:
        file = chosen[0]
        protected(file)
        mapping = json.loads(file.read_text())
        check_account(mapping)
        if args.install_policy:
            if not args.settings or not args.system:
                parser.error("policy installation needs --settings and --system")
            print(install_policy(mapping, args.settings, args.system))
        elif args.install_service:
            install_service(mapping, file.with_suffix(".toml"),
                            pwd.getpwuid(mapping["service_uid"]).pw_name)
        else:
            print("ok: account mapping, private directories, groups, sudo and protected read probes")
    else:
        if not all((args.role, args.service_user, args.owner_home, args.other_role_home,
                    args.store, args.key, args.worker_token, args.settings, args.system)):
            parser.error("provisioning needs role, service user, owner/other-role homes, store, keys, tokens and policy")
        provision(args)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, subprocess.SubprocessError) as error:
        sys.exit("provision-role: " + str(error))
