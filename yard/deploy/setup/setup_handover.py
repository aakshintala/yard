#!/usr/bin/env python3
"""The privileged setup handovers, called by yard-setup (setup.md §5)."""

import base64
import datetime
import difflib
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import tempfile
import termios
import time
import unicodedata
import urllib.error
import urllib.request

ROOT = Path(os.environ.get("YARD_SETUP_TEST_ROOT", "/"))
ETC = ROOT / "etc/yard"
STATE = ROOT / "var/lib/yard-setup"
CONFIG = ETC / "yard.toml"
GOOD = ETC / "yard.toml.good"
YARD = ROOT / "usr/local/bin/yard"
SERVICES = ("yardd.service", "yard-worker.service", "yard-runner.service",
            "yard-update.service", "yard-update-boot.service", "yard-update.path")


class Refusal(Exception):
    pass


def command(*args, input_data=None):
    return subprocess.run(args, input=input_data, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=30, check=False)


def read_plain(path):
    """Open each path component without following links, then read the file once."""
    parts = Path(os.path.abspath(path)).parts
    fd = os.open("/", os.O_RDONLY | os.O_DIRECTORY)
    try:
        for index, part in enumerate(parts[1:]):
            flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK
            if index < len(parts) - 2:
                flags |= os.O_DIRECTORY
            next_fd = os.open(part, flags, dir_fd=fd)
            os.close(fd)
            fd = next_fd
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise Refusal("not a regular file")
        with os.fdopen(fd, "rb") as file:
            fd = -1
            return file.read()
    finally:
        if fd != -1:
            os.close(fd)


def atomic_file(directory, data, mode, group=None):
    fd, name = tempfile.mkstemp(prefix=".yard-setup-", dir=directory)
    try:
        os.fchmod(fd, mode)
        if group is not None and not os.environ.get("YARD_SETUP_TEST_ROOT"):
            import grp
            os.fchown(fd, 0, grp.getgrnam(group).gr_gid)
        with os.fdopen(fd, "wb") as file:
            fd = -1
            file.write(data)
            file.flush()
            os.fsync(file.fileno())
        return Path(name)
    except BaseException:
        if fd != -1:
            os.close(fd)
        os.unlink(name)
        raise


def visible(data):
    text = data.decode("utf-8", errors="surrogateescape")
    def show(c):
        if 0xDC80 <= ord(c) <= 0xDCFF:
            return f"\\x{ord(c) - 0xDC00:02x}"
        if c == "\\":
            return "\\\\"
        if c != "\n" and unicodedata.category(c).startswith("C"):
            return f"\\u{ord(c):04x}" if ord(c) <= 0xFFFF else f"\\U{ord(c):08x}"
        return c
    return "".join(map(show, text))


def yard(config, *args):
    env = dict(os.environ, YARD_CONFIG=str(config))
    args = [str(YARD), "--config", str(config), *args]
    if not os.environ.get("YARD_SETUP_TEST_ROOT"):
        args = ["runuser", "-u", "yard", "--", "env", f"YARD_CONFIG={config}", *args]
    return subprocess.run(args, env=env).returncode == 0


def active():
    return command("systemctl", "is-active", "--quiet", "yardd.service").returncode == 0


def config(source):
    lock = os.open(ETC / ".yard-setup.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        config_locked(source)
    finally:
        os.close(lock)


def config_locked(source):
    proposed = read_plain(GOOD if source == "--good" else source)
    old = read_plain(CONFIG)
    candidate = atomic_file(ETC, proposed, 0o640, "yard-clients")
    backup = None
    try:
        diff = difflib.unified_diff(visible(old).splitlines(keepends=True),
                                    visible(proposed).splitlines(keepends=True),
                                    fromfile="installed", tofile="proposed")
        sys.stdout.writelines(diff)
        print("Install this configuration? [y/N] ", end="", flush=True)
        if sys.stdin.readline().strip().lower() not in ("y", "yes"):
            raise Refusal("not installed")
        if not yard(candidate, "config", "check"):
            raise Refusal("config check refused; nothing installed")
        backup = atomic_file(ETC, old, 0o640, "yard-clients")
        installed = False
        try:
            os.replace(candidate, CONFIG)
            candidate = None
            installed = True
            if not active():
                print("Installed; yardd is down. Start yardd to use it.")
                installed = False
                return
            if not yard(CONFIG, "config", "reload"):
                raise Refusal("yardd refused the config; the old file was restored")
            # The daemon has accepted this file; never undo it without a reload.
            installed = False
            good = atomic_file(ETC, proposed, 0o640, "yard-clients")
            os.replace(good, GOOD)
            print("Installed and reloaded. Some changes may need a restart.")
        except BaseException:
            if installed:
                os.replace(backup, CONFIG)
                backup = None
            raise
    finally:
        for path in (candidate, backup):
            if path is not None:
                path.unlink(missing_ok=True)


def toml_string(value):
    return json.dumps(value, ensure_ascii=False).replace("\x7f", "\\u007f")


def toml_inline(value):
    """Render parsed TOML without changing table or array ordering."""
    if isinstance(value, dict):
        return "{ " + ", ".join(toml_string(key) + " = " + toml_inline(item)
                                  for key, item in value.items()) + " }"
    if isinstance(value, list):
        return "[" + ", ".join(toml_inline(item) for item in value) + "]"
    if isinstance(value, str):
        return toml_string(value)
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return repr(value)
    if isinstance(value, (datetime.datetime, datetime.date, datetime.time)):
        return value.isoformat()
    raise Refusal("unsupported config value")


def families():
    import tomllib
    data = read_plain(CONFIG)
    parsed = tomllib.loads(data.decode("utf-8"))
    if not isinstance(parsed.get("models"), dict):
        raise Refusal("no models table")
    # Keep the copy beside yard.toml: all relative files and included folders
    # are then resolved by yard in exactly the same way as the real config.
    parsed["models"]["review_family"] = "different"
    text = "".join(toml_string(name) + " = " + toml_inline(value) + "\n"
                   for name, value in parsed.items())
    temp = atomic_file(ETC, text.encode("utf-8"), 0o640, "yard-clients")
    try:
        env = dict(os.environ, YARD_CONFIG=str(temp))
        result = subprocess.run([str(YARD), "--config", str(temp), "config", "check"],
                                env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        if result.returncode == 0:
            print("two families")
        elif b"has no entry of a family outside the build and fix lists" in result.stdout + result.stderr:
            print("one family")
        else:
            raise Refusal("could not check model families")
    finally:
        temp.unlink(missing_ok=True)


def answer(step, value):
    if not sys.stdin.isatty():
        raise Refusal("answer requires a terminal on standard input")
    if not ((step == "3" and value == "yes") or
            (step in ("4", "5", "6", "7") and value in ("skip", "restore"))):
        raise Refusal("unsupported step or answer")
    path = STATE / "state.json"
    try:
        state = json.loads(read_plain(path))
        if not isinstance(state, dict):
            raise ValueError()
    except FileNotFoundError:
        state = {}
    except (ValueError, UnicodeError):
        raise Refusal("invalid setup state")
    if value == "restore":
        state.pop(step, None)
    else:
        state[step] = value
    temp = atomic_file(STATE, (json.dumps(state, sort_keys=True) + "\n").encode(), 0o644)
    os.replace(temp, path)
    print("Answer recorded.")


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=")


def verify_app(key_data, app_id):
    check = command("openssl", "pkey", "-check", "-noout", input_data=key_data)
    if check.returncode:
        raise Refusal("the private key is not well formed")
    now = int(time.time())
    payload = b".".join((b64(b'{"alg":"RS256","typ":"JWT"}'),
                         b64(json.dumps({"iat": now - 60, "exp": now + 540,
                                         "iss": str(app_id)}, separators=(",", ":")).encode())))
    fd = os.memfd_create("yard-key", os.MFD_CLOEXEC)
    try:
        os.write(fd, key_data)
        os.lseek(fd, 0, os.SEEK_SET)
        signature = subprocess.run(["openssl", "dgst", "-sha256", "-sign", f"/proc/self/fd/{fd}"],
                                   input=payload, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   pass_fds=(fd,), timeout=30, check=False)
    finally:
        os.close(fd)
    if signature.returncode:
        raise Refusal("the private key could not sign")
    token = (payload + b"." + b64(signature.stdout)).decode("ascii")
    request = urllib.request.Request("https://api.github.com/app", headers={
        "Accept": "application/vnd.github+json", "Authorization": "Bearer " + token,
        "User-Agent": "yard-setup", "X-GitHub-Api-Version": "2022-11-28"})
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *unused):
            return None

    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(request, timeout=20) as response:
            app = json.load(response)
    except urllib.error.HTTPError as error:
        raise Refusal(f"GitHub refused it: {error.code}") from None
    except (OSError, ValueError):
        raise Refusal("GitHub could not be reached or returned an invalid response; key not stored") from None
    if app.get("id") != app_id or not isinstance(app.get("name"), str):
        raise Refusal("GitHub named a different App; key not stored")
    return app["name"]


def load_key_metadata():
    try:
        data = json.loads(read_plain(STATE / "keys.json"))
        if not isinstance(data, dict):
            raise ValueError()
        return data
    except FileNotFoundError:
        return {}


def save_key_metadata(data):
    temp = atomic_file(STATE, (json.dumps(data) + "\n").encode(), 0o644)
    os.replace(temp, STATE / "keys.json")


def key(app_id):
    if not sys.stdin.isatty():
        raise Refusal("key requires a terminal on standard input")
    if os.environ.get("SUDO_USER") == "yard-chief":
        raise Refusal("yard-chief cannot enter keys")
    if not app_id.isascii() or not app_id.isdecimal() or int(app_id) <= 0:
        raise Refusal("App ID must be a positive integer")
    choice = input("Which App (agents or reviewer)? ").strip()
    if choice not in ("agents", "reviewer"):
        raise Refusal("choose agents or reviewer")
    mode = input("Paste a key or enter a file path (paste/file)? ").strip()
    if mode == "file":
        source = input("Downloaded key file: ").strip()
        data = read_plain(source)
        print("Delete the downloaded key file yourself after this step.")
    elif mode == "paste":
        fd = sys.stdin.fileno()
        old = termios.tcgetattr(fd)
        new = termios.tcgetattr(fd)
        new[3] &= ~termios.ECHO
        def interrupt(_signal, _frame):
            raise KeyboardInterrupt()
        signals = {number: signal.signal(number, interrupt) for number in (signal.SIGTERM, signal.SIGHUP)}
        try:
            termios.tcsetattr(fd, termios.TCSANOW, new)
            print("Paste the key. Nothing will show. Then press Ctrl-D on an empty line.", flush=True)
            chunks = []
            while True:
                part = os.read(fd, 4096)
                if not part:
                    break
                chunks.append(part)
                if sum(map(len, chunks)) > 65536:
                    raise Refusal("key is too large")
            data = b"".join(chunks)
        finally:
            termios.tcsetattr(fd, termios.TCSANOW, old)
            for number, handler in signals.items():
                signal.signal(number, handler)
            print()
    else:
        raise Refusal("choose paste or file")
    try:
        name = verify_app(data, int(app_id))
    except Refusal as error:
        metadata = load_key_metadata()
        record = metadata.get(choice, {})
        record["last_error"] = str(error)
        metadata[choice] = record
        save_key_metadata(metadata)
        raise
    directory = ETC / "credentials"
    temp = atomic_file(directory, data, 0o400)
    installed_key = directory / (choice + ".pem")
    os.replace(temp, installed_key)
    info = installed_key.stat()
    metadata = load_key_metadata()
    metadata[choice] = {"stored": True, "checked": True,
                        "when": datetime.datetime.now(datetime.timezone.utc).isoformat(),
                        "device": info.st_dev, "inode": info.st_ino, "mtime_ns": info.st_mtime_ns}
    save_key_metadata(metadata)
    if active() and command("systemctl", "restart", "yardd.service").returncode:
        raise Refusal("key stored, but yardd did not restart")
    print('Stored github-app. GitHub knows it as "' + visible(name.encode()) + '". Nothing to copy back.')


def secret_inventory():
    """D-3106-2: Yard-owned credentials, not provider-managed login files."""
    paths = []
    credentials = ETC / "credentials"
    try:
        info = credentials.lstat()
    except FileNotFoundError:
        info = None
    if info is not None:
        if not stat.S_ISDIR(info.st_mode):
            raise Refusal("credentials is not a directory")
        def fail_walk(error):
            raise Refusal("cannot read credentials: " + type(error).__name__)
        for directory, dirs, files in os.walk(credentials, followlinks=False, onerror=fail_walk):
            for name in dirs:
                if (Path(directory) / name).is_symlink():
                    raise Refusal("credential directory is a link")
            paths.extend(Path(directory) / name for name in files)
    paths.extend((ROOT / "var/lib/yard-worker/worker.token",
                  ROOT / "var/lib/yard-review/review.token",
                  ROOT / "var/lib/yard-chief/.config/yard/token"))
    # This release's only login runs Claude's own login; it does not write a
    # harness.env. When that changes the writer must maintain this root-owned
    # list of the files it wrote, not inspect a provider's own credentials.
    manifest = STATE / "harness-env.json"
    if manifest.exists():
        entries = json.loads(read_plain(manifest))
        if not isinstance(entries, list) or not all(isinstance(x, str) and x.startswith("/") for x in entries):
            raise Refusal("invalid harness.env inventory")
        paths.extend(ROOT / item.lstrip("/") for item in entries)
    secrets = set()
    for path in paths:
        try:
            data = read_plain(path).decode("utf-8")
        except FileNotFoundError:
            continue
        except (OSError, UnicodeError, Refusal) as error:
            raise Refusal("cannot read " + path.name + ": " + type(error).__name__) from None
        if path.name == "harness.env":
            import shlex
            try:
                for line in data.splitlines():
                    words = shlex.split(line, comments=True)
                    if words and words[0] == "export":
                        words = words[1:]
                    for word in words:
                        name, separator, value = word.partition("=")
                        if not separator or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", name):
                            raise ValueError()
                        if value:
                            secrets.add(value)
            except ValueError:
                raise Refusal("cannot parse harness.env") from None
        else:
            if data.strip():
                secrets.add(data.strip())
                secrets.update(line for line in data.splitlines() if line)
    return sorted(secrets, key=len, reverse=True)


def redact(text, secrets):
    text = re.sub(r"-----BEGIN [^-\n]*PRIVATE KEY-----.*?(?:-----END [^-\n]*PRIVATE KEY-----|\Z)",
                  "[removed private key]", text, flags=re.DOTALL)
    for secret in secrets:
        text = text.replace(secret, "[removed secret]")
    text = re.sub(r"\b(?:gh[pousr]_|github_pat_|sk-)[A-Za-z0-9_-]+", "[removed token]", text)
    text = re.sub(r"\beyJ[A-Za-z0-9_-]*\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+", "[removed JWT]", text)
    text = re.sub(r"(?i)(authorization\s*[:=]\s*)[^\r\n]*", r"\1[removed]", text)
    return re.sub(r"(?i)(\bbearer(?:\s+|\s*[:=]\s*))[^\s,;]+", r"\1[removed]", text)


def report():
    try:
        secrets = secret_inventory()
        reason = None
    except (OSError, ValueError, UnicodeError, Refusal) as error:
        secrets = []
        reason = str(error)
    sections = []
    for unit in SERVICES:
        sections.append(unit)
        try:
            status = command("systemctl", "show", unit, "--property=ActiveState,SubState")
            if status.returncode or reason is not None:
                raise Refusal("state unavailable")
            sections.append(redact(status.stdout.decode("utf-8"), secrets).rstrip())
        except Exception:
            sections.append("state unavailable")
        if reason:
            sections.append("Log omitted: " + reason)
            continue
        try:
            journal = command("journalctl", "-u", unit, "-n", "100", "--no-pager", "-o", "cat")
            if journal.returncode:
                raise Refusal("journal could not be read")
            sections.append(redact(journal.stdout.decode("utf-8"), secrets).rstrip())
        except Exception:
            sections.append("Log omitted: reading or redaction failed")
    if reason is None:
        for title, args in (("Disk space", ("df", "-h", str(ROOT))),
                            ("Update helper", (str(ROOT / "usr/local/sbin/yard-update"), "--check"))):
            try:
                result = command(*args)
                sections.append(title + "\n" + redact((result.stdout + result.stderr).decode("utf-8"), secrets))
            except Exception:
                sections.append(title + " unavailable")
    temp = atomic_file(STATE, ("\n".join(sections) + "\n").encode(), 0o644)
    os.replace(temp, STATE / "report.txt")
    print("Report written.")


def key_status(as_json):
    try:
        metadata = json.loads(read_plain(STATE / "keys.json"))
        if not isinstance(metadata, dict):
            raise ValueError()
    except (FileNotFoundError, OSError, ValueError, Refusal):
        metadata = {}
    keys = []
    for name in ("agents", "reviewer"):
        item = metadata.get(name, {})
        if not isinstance(item, dict):
            item = {}
        stored = item.get("stored") is True
        checked = stored and item.get("checked") is True
        if os.access(ETC / "credentials", os.R_OK | os.X_OK):
            try:
                info = (ETC / "credentials" / (name + ".pem")).lstat()
                stored = stat.S_ISREG(info.st_mode)
                checked = checked and stored and all((item.get("device") == info.st_dev,
                                                     item.get("inode") == info.st_ino,
                                                     item.get("mtime_ns") == info.st_mtime_ns))
            except FileNotFoundError:
                stored = checked = False
        last_error = item.get("last_error")
        keys.append({"name": "github-app " + name, "stored": stored,
                     "when": item.get("when") if checked else None,
                     "checked": checked,
                     "last_error": last_error if isinstance(last_error, str) else None})
    if as_json:
        print(json.dumps(keys), end="")
    else:
        for item in keys:
            print(f"{item['name']}: {'stored' if item['stored'] else 'not stored'}; "
                  f"when: {item['when'] or '-'}; check: {'passed' if item['checked'] else 'not passed'}")
            if item["last_error"]:
                print("last check: " + item["last_error"])


def main(args):
    if args in (["status-keys"], ["status-keys", "--json"]):
        key_status(len(args) == 2)
    elif len(args) == 2 and args[0] == "config":
        config(args[1])
    elif args == ["families"]:
        families()
    elif len(args) == 3 and args[0] == "answer":
        answer(args[1], args[2])
    elif len(args) == 3 and args[:2] == ["key", "github-app"]:
        key(args[2])
    elif args == ["report"]:
        report()
    else:
        raise Refusal("invalid setup command or arguments")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (OSError, Refusal, ValueError, subprocess.SubprocessError) as error:
        sys.exit("yard-setup: " + str(error))
    except KeyboardInterrupt:
        sys.exit("yard-setup: interrupted")
