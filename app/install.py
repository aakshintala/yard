#!/usr/bin/env python3
"""Builds the Yard app, signs it for development and installs it: on this Mac into
/Applications, or on an iPhone over the cable or the network (yard/docs/design/app.md, Install).

    python3 app/install.py mac|iphone [--settings FILE] [--yard-config FILE] [--check]
    python3 app/install.py icon mac|simulator APP

The settings file is ~/.config/yard/app/signing.toml unless --settings or YARD_APP_SIGNING
names another; app/signing.example.toml shows its keys. The console's host, the app's
associated domain, is `[console] rp_id` in yard's config (--yard-config), or console_host in
the settings file when no config is named; given both, they must agree. The first act is a preflight of the
settings file, the profile, the toolchain and the signing certificate, which says what is
missing and how to add it. --check stops after it. The second form puts the app icon into a
bundle the run scripts made.

With `keychain` in the settings file, the identity is looked up in that keychain alone, and the
keychain is first in the user's search list while the bundle is signed; the list is then put back
as it was. Signing may stop on a Keychain prompt for the certificate's key. Runs on
the Mac's own python3 (3.9), so it reads the settings file itself rather than with tomllib.
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import hashlib
import json
import os
import plistlib
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import xml.parsers.expat
from pathlib import Path

APP_DIR = Path(__file__).resolve().parent
EXAMPLE = APP_DIR / "signing.example.toml"
# The app icon's one source: an Icon Composer file, its layers SVGs in light, dark and tinted
# looks, compiled by actool when a bundle is made.
ICON = APP_DIR / "icon" / "AppIcon.icon"
DEFAULT_SETTINGS = Path.home() / ".config" / "yard" / "app" / "signing.toml"
EXECUTABLE = "yard-app"
# The notification service extension (src/bin/notify.rs), the Mac's and the iPhone's: its
# executable, the class its Info.plist names, and the suffix of its identifier after the app's.
NOTIFY_EXECUTABLE = "yard-notify"
PRINCIPAL = "YardNotificationService"
NOTIFY_SUFFIX = ".notify"
MIN_IOS = "15.0"
MIN_MAC = "13.0"
IOS_TARGET = "aarch64-apple-ios"
SIM_TARGET = "aarch64-apple-ios-sim"
# Where the installed Mac app goes; the app reads its profile from inside it at run time.
MAC_DEST = Path("/Applications/Yard.app")
# How long install_mac waits for a running copy of the app to quit (D-827-1).
QUIT_WAIT = 10.0
# The clock and the pause quit_app waits by; a test replaces them to run its wait without time.
CLOCK = time.monotonic
SLEEP = time.sleep

KEYS = {
    "": {"team", "bundle_id", "console_host", "identity", "keychain"},
    "mac": {"profile", "notify_profile"},
    "iphone": {"profile", "device", "notify_profile"},
}
NAME = {"mac": "Mac", "iphone": "iPhone"}
PROFILE_PLATFORM = {"mac": "OSX", "iphone": "iOS"}


class Refused(Exception):
    """Problems that stop the install, each a line saying what is wrong and how to fix it."""

    def __init__(self, problems: list[str]):
        super().__init__("\n".join(problems))
        self.problems = problems


ESCAPES = {"b": "\b", "t": "\t", "n": "\n", "f": "\f", "r": "\r", '"': '"', "\\": "\\"}
VALUE = r"""\s*=\s*(?:"((?:[^"\\]|\\.)*)"|'([^']*)')\s*(?:#.*)?"""


def unescape(body: str) -> str:
    """A TOML basic string's body with its escapes resolved; ValueError on an unknown one."""
    out, i = [], 0
    while i < len(body):
        c = body[i]
        if c != "\\":
            out.append(c)
            i += 1
        elif body[i + 1] in ESCAPES:
            out.append(ESCAPES[body[i + 1]])
            i += 2
        elif body[i + 1] in "uU":
            n = 4 if body[i + 1] == "u" else 8
            digits = body[i + 2:i + 2 + n]
            if len(digits) != n or not re.fullmatch(r"[0-9A-Fa-f]+", digits):
                raise ValueError(f"bad escape \\{body[i + 1]}{digits}")
            out.append(chr(int(digits, 16)))
            i += 2 + n
        else:
            raise ValueError(f"unknown escape \\{body[i + 1]}")
    return "".join(out)


def parse_settings(text: str) -> dict[str, dict[str, str]]:
    """The subset of TOML the settings file uses: `[section]` lines and `key = "value"` lines,
    the value a basic string (with its escapes) or a literal one in single quotes."""
    out: dict[str, dict[str, str]] = {"": {}}
    section = ""
    problems = []
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = re.fullmatch(r"\[\s*([A-Za-z_]+)\s*\]\s*(#.*)?", line)
        if m:
            section = m.group(1)
            if section not in KEYS:
                problems.append(f"line {n}: unknown section [{section}]")
            out.setdefault(section, {})
            continue
        m = re.fullmatch(r"([A-Za-z_]+)" + VALUE, line)
        if not m:
            problems.append(f'line {n}: not a `key = "value"` line: {line}')
            continue
        key = m.group(1)
        try:
            value = m.group(3) if m.group(3) is not None else unescape(m.group(2))
        except ValueError as e:
            problems.append(f"line {n}: {e}")
            continue
        if section in KEYS and key not in KEYS[section]:
            where = f"[{section}]" if section else "the top"
            problems.append(f"line {n}: unknown key {key} at {where}")
        out.setdefault(section, {})[key] = value
    if problems:
        raise Refused(problems)
    return out


def placeholders() -> set[str]:
    """Every value the example file writes, its commented-out lines included."""
    text = EXAMPLE.read_text()
    return set(re.findall(r'^\s*#?\s*[A-Za-z_]+\s*=\s*"([^"]*)"', text, re.M))


def yard_rp_id(path: Path) -> str:
    """`[console] rp_id` in yard's config at `path`. Only that key is read, by lines: a
    `[console]` header opens the table, any other table header closes it."""
    if not path.is_file():
        raise Refused([f"No yard config at {path}: name yard's yard.toml with --yard-config"])
    section = None
    for raw in path.read_text().splitlines():
        line = raw.strip()
        m = re.fullmatch(r"\[\[?\s*([^\]]+?)\s*\]\]?\s*(#.*)?", line)
        if m:
            section = m.group(1)
            continue
        if section != "console":
            continue
        m = re.fullmatch(r"rp_id" + VALUE, line)
        if m:
            try:
                return m.group(2) if m.group(2) is not None else unescape(m.group(1))
            except ValueError as e:
                raise Refused([f"[console] rp_id in {path}: {e}"])
    raise Refused([
        f"{path} has no [console] rp_id: the console's host, which the app's passkeys are bound to"
    ])


def load_settings(path: Path, platform: str, yard_config: Path | None = None) -> dict[str, str]:
    """The settings for `platform`, flattened (both platforms' profiles are required, so that
    each is checked before any build): team, bundle_id, console_host, profile (absolute),
    and identity, keychain (absolute), device and notify_profile (absolute) when set. console_host
    is `[console] rp_id` of `yard_config` when one is named, else the settings file's own; the two
    must agree."""
    if not path.is_file():
        raise Refused([
            f"No settings file at {path}. Copy {EXAMPLE} there and fill it in, "
            "or name another with --settings or YARD_APP_SIGNING."
        ])
    settings = parse_settings(path.read_text())
    top, own = settings[""], settings.get(platform, {})
    problems = []
    examples = placeholders()
    for section, values in settings.items():
        for key, value in values.items():
            if value in examples:
                name = f"[{section}] {key}" if section else key
                problems.append(f'{name} still holds the example\'s value "{value}": replace it')
    for key in ("team", "bundle_id"):
        if not top.get(key):
            problems.append(f"{key} is missing at the top of the settings file")
    for each in PROFILE_PLATFORM:
        if not settings.get(each, {}).get("profile"):
            problems.append(f"[{each}] profile is missing: the path of the {NAME[each]}'s development profile")
    team = top.get("team", "")
    if team and not re.fullmatch(r"[A-Z0-9]{10}", team):
        problems.append(f'team "{team}" is not a Team ID: ten capital letters and digits')
    bundle = top.get("bundle_id", "")
    if bundle and not re.fullmatch(r"[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+", bundle):
        problems.append(f'bundle_id "{bundle}" is not an identifier such as com.example.yard')
    host = top.get("console_host", "")
    if yard_config is not None:
        try:
            rp_id = yard_rp_id(yard_config)
        except Refused as e:
            problems += e.problems
        else:
            if not rp_id.strip():
                problems.append(
                    f"[console] rp_id in {yard_config} is empty: it is the console's host, "
                    "which the app's passkeys are bound to"
                )
            elif host and host != rp_id:
                problems.append(
                    f'console_host "{host}" in the settings file differs from [console] rp_id '
                    f'"{rp_id}" in {yard_config}: remove console_host, or make the two the same'
                )
            host = rp_id
    elif not host:
        problems.append(
            "The console's host is not given: name yard's config with --yard-config (its "
            "[console] rp_id), or set console_host at the top of the settings file"
        )
    if re.fullmatch(r"[A-Za-z0-9.-]+:[0-9]*", host):
        problems.append(
            "console_host is a host name with no port. The app's associated domain is served "
            "on port 443 of that host (app.md)."
        )
    elif host and not re.fullmatch(r"[A-Za-z0-9.-]+", host):
        problems.append(f'console_host "{host}" is not a host name: leave out https:// and any path')
    if problems:
        raise Refused(problems)
    def absolute(value: str) -> str:
        file = Path(os.path.expanduser(value))
        return str(file if file.is_absolute() else path.parent / file)

    flat = {"team": team, "bundle_id": bundle, "console_host": host, "profile": absolute(own["profile"])}
    if own.get("notify_profile"):
        flat["notify_profile"] = absolute(own["notify_profile"])
    if top.get("identity"):
        flat["identity"] = top["identity"]
    if top.get("keychain"):
        # Absolute even beside a relative --settings: `security` and `codesign` look for a relative
        # name under ~/Library/Keychains.
        flat["keychain"] = os.path.abspath(absolute(top["keychain"]))
    if own.get("device"):
        flat["device"] = own["device"]
    return flat


# The types of the profile's fields the script reads; a field of another type is a profile
# that cannot be read, not a crash further on.
PROFILE_FIELDS = {
    "Platform": list,
    "TeamIdentifier": list,
    "Entitlements": dict,
    "DeveloperCertificates": list,
    "ProvisionedDevices": list,
    "ExpirationDate": datetime.datetime,
}


def parse_profile(data: bytes) -> dict:
    """The property list inside a provisioning profile. The profile is a signed CMS message
    whose content, the list, is stored in it as plain XML."""
    start, end = data.find(b"<?xml"), data.find(b"</plist>")
    if start < 0 or end < start:
        raise ValueError("holds no property list")
    profile = plistlib.loads(data[start:end + len(b"</plist>")])
    if not isinstance(profile, dict):
        raise ValueError("its property list is not a dictionary")
    for key, kind in PROFILE_FIELDS.items():
        if key in profile and not isinstance(profile[key], kind):
            raise ValueError(f"{key} is not a {kind.__name__}")
    ents = profile.get("Entitlements", {})
    for key in ("application-identifier", "com.apple.application-identifier"):
        if key in ents and not isinstance(ents[key], str):
            raise ValueError(f"Entitlements {key} is not a string")
    for key in ("Platform", "TeamIdentifier", "ProvisionedDevices"):
        if not all(isinstance(each, str) for each in profile.get(key, [])):
            raise ValueError(f"{key} holds more than strings")
    if not all(isinstance(each, bytes) for each in profile.get("DeveloperCertificates", [])):
        raise ValueError("DeveloperCertificates holds more than certificates")
    return profile


def now() -> datetime.datetime:
    """Now in UTC, naive. YARD_INSTALL_NOW (an ISO time) stands in for it in a test."""
    fixed = os.environ.get("YARD_INSTALL_NOW")
    if fixed:
        return datetime.datetime.fromisoformat(fixed).replace(tzinfo=None)
    return datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)


def check_profile(settings: dict[str, str], platform: str) -> tuple[dict, bytes]:
    """The profile and its bytes, once it is for this platform, team and identifier, has push
    and associated domains, and has not ended. The bytes are the ones checked: the bundle embeds
    them, not a second read of the file."""
    name = NAME[platform]
    path = Path(settings["profile"])
    if not path.is_file():
        raise Refused([f"The {name} profile is not at {path}: download it from the developer site"])
    try:
        data = path.read_bytes()
        profile = parse_profile(data)
    except (OSError, ValueError, plistlib.InvalidFileException, xml.parsers.expat.ExpatError) as e:
        raise Refused([f"The {name} profile at {path} could not be read: {e}"]) from e
    problems = []
    platforms = profile.get("Platform", [])
    if PROFILE_PLATFORM[platform] not in platforms:
        problems.append(f"The {name} profile is for {', '.join(platforms) or 'no platform'}, not the {name}")
    teams = profile.get("TeamIdentifier", [])
    if settings["team"] not in teams:
        problems.append(
            f"The {name} profile is for team {', '.join(teams) or '(none)'}; "
            f"the settings file says {settings['team']}"
        )
    ents = profile.get("Entitlements", {})
    app_id = ents.get("application-identifier") or ents.get("com.apple.application-identifier", "")
    held = app_id.split(".", 1)[1] if "." in app_id else app_id
    if held != settings["bundle_id"]:
        problems.append(
            f"The {name} profile is for identifier {held or '(none)'}; "
            f"the settings file says {settings['bundle_id']}"
        )
    if not (ents.get("aps-environment") or ents.get("com.apple.developer.aps-environment")):
        problems.append(
            f"The {name} profile does not allow push: turn on Push Notifications for the "
            "identifier, then make the profile again"
        )
    if "com.apple.developer.associated-domains" not in ents:
        problems.append(
            f"The {name} profile does not allow associated domains: turn on Associated Domains "
            "for the identifier, then make the profile again"
        )
    ends = profile.get("ExpirationDate")
    if ends is not None and ends <= now():
        problems.append(f"The {name} profile ended on {ends:%d %b %Y}: make it again on the developer site")
    if problems:
        raise Refused(problems)
    return profile, data


def check_notify_profile(settings: dict[str, str], platform: str) -> tuple[dict, bytes] | None:
    """The notification extension's profile and its bytes, once it is for this platform, the team
    and the extension's identifier (`<bundle_id>.notify`) and has not ended; None when the settings
    name none, and the device then shows the role-only line (app.md, Encrypted notifications)."""
    if not settings.get("notify_profile"):
        return None
    name = f"{NAME[platform]} notification extension"
    path = Path(settings["notify_profile"])
    if not path.is_file():
        raise Refused([f"The {name} profile is not at {path}: download it from the developer site"])
    try:
        data = path.read_bytes()
        profile = parse_profile(data)
    except (OSError, ValueError, plistlib.InvalidFileException, xml.parsers.expat.ExpatError) as e:
        raise Refused([f"The {name} profile at {path} could not be read: {e}"]) from e
    problems = []
    platforms = profile.get("Platform", [])
    if PROFILE_PLATFORM[platform] not in platforms:
        problems.append(
            f"The {name} profile is for {', '.join(platforms) or 'no platform'}, not the {NAME[platform]}"
        )
    teams = profile.get("TeamIdentifier", [])
    if settings["team"] not in teams:
        problems.append(
            f"The {name} profile is for team {', '.join(teams) or '(none)'}; "
            f"the settings file says {settings['team']}"
        )
    ents = profile.get("Entitlements", {})
    app_id = ents.get("application-identifier") or ents.get("com.apple.application-identifier", "")
    held = app_id.split(".", 1)[1] if "." in app_id else app_id
    want = settings["bundle_id"] + NOTIFY_SUFFIX
    if held != want:
        problems.append(f"The {name} profile is for identifier {held or '(none)'}; it must be {want}")
    ends = profile.get("ExpirationDate")
    if ends is not None and ends <= now():
        problems.append(f"The {name} profile ended on {ends:%d %b %Y}: make it again on the developer site")
    if problems:
        raise Refused(problems)
    return profile, data


def this_mac_udid() -> str | None:
    """This Mac's provisioning UDID, as `system_profiler SPHardwareDataType` prints it (the one a
    Mac is registered by), else its hardware UUID; None when neither can be read."""
    shown = run("system_profiler", "SPHardwareDataType").stdout
    for label in ("Provisioning UDID", "Hardware UUID"):
        found = re.search(rf"^\s*{label}:\s*(\S+)", shown, re.M)
        if found:
            return found.group(1)
    return None


def mac_notify_problem(udid: str | None, notify: dict) -> str | None:
    """Why the Mac's notification extension profile will not run on this Mac: it does not list
    it. macOS refuses to run the embedded extension then, and notifications keep the role-only
    line. None when it lists this Mac, or when the Mac's UDID is unknown."""
    if udid and udid not in notify.get("ProvisionedDevices", [udid]):
        return "This Mac is not in the Mac notification extension profile: register it, then make the profile again"
    return None


def run(*cmd: str, **kw) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, check=False, text=True, capture_output=True, **kw)


def toolchain_problems() -> list[str]:
    """The Rust toolchain the app pins and its iOS device and simulator targets, whichever
    platform is installed: the first act of the script checks both."""
    if not shutil.which("rustup"):
        return ["rustup is missing: install it from https://rustup.rs"]
    pinned = re.search(r'channel\s*=\s*"([^"]+)"', (APP_DIR / "rust-toolchain.toml").read_text())
    channel = pinned.group(1) if pinned else "stable"
    if run("rustup", "run", channel, "rustc", "--version").returncode != 0:
        return [f"The Rust toolchain {channel} is missing. Add it with: rustup toolchain install {channel}"]
    installed = run("rustup", "target", "list", "--installed", "--toolchain", channel).stdout.split()
    return [
        f"The Rust target {t} is missing. Add it with: rustup target add {t} --toolchain {channel}"
        for t in (IOS_TARGET, SIM_TARGET)
        if t not in installed
    ]


def choose_identity(settings: dict[str, str], profile: dict, platform: str) -> str:
    """The signing identity among the certificates the profile allows: the one named by
    `identity`, or the only one. With `keychain` set, only that keychain is looked in, so a
    certificate that another keychain holds too is counted once."""
    keychain = settings.get("keychain")
    only = [keychain] if keychain else []
    where = f"the keychain {keychain}" if keychain else "the keychain"
    listed = run("security", "find-identity", "-v", "-p", "codesigning", *only).stdout
    identities = re.findall(r'^\s*\d+\)\s+([0-9A-F]{40})\s+"([^"]+)"', listed, re.M)
    allowed = {hashlib.sha1(c).hexdigest().upper() for c in profile.get("DeveloperCertificates", [])}
    fitting = [(h, n) for h, n in identities if h in allowed]
    want = settings.get("identity")
    if want:
        named = [(h, n) for h, n in fitting if want in (h, n)]
        if named:
            return named[0][0]
        command = " ".join(["security find-identity -v -p codesigning", *map(shlex.quote, only)])
        raise Refused([
            f'identity "{want}" is not a certificate in {where} that the {NAME[platform]} '
            f"profile allows. `{command}` lists the keychain's"
        ])
    if len(fitting) == 1:
        return fitting[0][0]
    if not fitting:
        add = "into that keychain" if keychain else "on this Mac"
        raise Refused([
            f"No certificate in {where} is one the {NAME[platform]} profile allows: install "
            f"the Apple Development certificate and its key {add}, or add this Mac's "
            "certificate to the profile and download it again"
        ])
    names = "; ".join(n for _, n in fitting)
    raise Refused([
        f"{where[0].upper()}{where[1:]} holds more than one certificate the profile allows ({names}): "
        "name one as identity"
    ])


def preflight(settings_path: Path, platform: str,
              yard_config: Path | None = None) -> tuple[dict[str, str], dict, bytes, str, tuple[dict, bytes] | None]:
    """Every problem found before the build, all at once. The last is the notification
    extension's checked profile and its bytes, or None when the platform's settings name none."""
    problems: list[str] = []
    settings, profile, data, identity, notify = None, None, b"", "", None
    try:
        settings = load_settings(settings_path, platform, yard_config)
        profile, data = check_profile(settings, platform)
    except Refused as e:
        problems += e.problems
    if settings is not None:
        try:
            notify = check_notify_profile(settings, platform)
        except Refused as e:
            problems += e.problems
    if settings is not None:
        # The other platform's profile too: a wrong one is found now, not at the next install
        # on that platform.
        other = "iphone" if platform == "mac" else "mac"
        try:
            check_profile(load_settings(settings_path, other, yard_config), other)
        except Refused as e:
            problems += e.problems
    if sys.platform != "darwin":
        problems.append("The app is built and signed only on a Mac")
    else:
        problems += toolchain_problems()
        if platform == "iphone" and run("xcrun", "--find", "devicectl").returncode != 0:
            problems.append("devicectl is missing: install Xcode 15 or later, then run xcode-select -s on it")
        if profile is not None:
            try:
                identity = choose_identity(settings, profile, platform)
            except Refused as e:
                problems += e.problems
        if platform == "mac" and notify is not None:
            why = mac_notify_problem(this_mac_udid(), notify[0])
            if why:
                problems.append(why)
        if identity and notify is not None:
            allowed = {hashlib.sha1(c).hexdigest().upper() for c in notify[0].get("DeveloperCertificates", [])}
            if identity not in allowed:
                problems.append(
                    f"The {NAME[platform]} notification extension profile does not allow the "
                    "certificate the app is signed with: add it to that profile and download it again"
                )
    if problems:
        raise Refused(problems)
    return settings, profile, data, identity, notify


def git(*args: str) -> str:
    return run("git", *args, cwd=APP_DIR).stdout.strip()


def build(platform: str, page_viewer: bool = False) -> Path:
    """The release executable. Cargo builds every binary, so the notification extension's
    (NOTIFY_EXECUTABLE) is beside it."""
    env = dict(os.environ)
    cmd = ["cargo", "build", "--release", "--locked"]
    if page_viewer:
        cmd += ["--features", "page-viewer"]
    if platform == "iphone":
        env["IPHONEOS_DEPLOYMENT_TARGET"] = MIN_IOS
        cmd += ["--target", IOS_TARGET]
        out = APP_DIR / "target" / IOS_TARGET / "release" / EXECUTABLE
    else:
        out = APP_DIR / "target" / "release" / EXECUTABLE
    subprocess.run(cmd, cwd=APP_DIR, env=env, check=True)
    return out


def info_plist(platform: str, settings: dict[str, str], commit: str) -> dict:
    version = re.search(r'^version\s*=\s*"([^"]+)"', (APP_DIR / "Cargo.toml").read_text(), re.M).group(1)
    info = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleName": "Yard",
        "CFBundleDisplayName": "Yard",
        "CFBundleIdentifier": settings["bundle_id"],
        "CFBundleExecutable": EXECUTABLE,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        # The About sheet reads the commit from here.
        "YardCommit": commit,
        # The console's host, the one the associated domain names: a kept origin on another host
        # is offered this one at launch (app.md, Sign-in).
        "YardConsoleHost": settings["console_host"],
        # Rises with every commit, so the device takes each install as newer.
        "CFBundleVersion": git("rev-list", "--count", "HEAD") or "1",
    }
    if platform == "mac":
        info |= {"LSMinimumSystemVersion": MIN_MAC, "NSHighResolutionCapable": True}
    else:
        info |= {
            "LSRequiresIPhoneOS": True,
            "MinimumOSVersion": MIN_IOS,
            "CADisableMinimumFrameDurationOnPhone": True,
            "UIDeviceFamily": [1],
            "UILaunchScreen": {},
            "UIApplicationSceneManifest": {"UIApplicationSupportsMultipleScenes": False},
            "UIRequiredDeviceCapabilities": ["arm64"],
            "UISupportedInterfaceOrientations": ["UIInterfaceOrientationPortrait"],
        }
    return info


def entitlements(platform: str, settings: dict[str, str]) -> dict:
    """Development signing, push through Apple's sandbox, and the console's host as an associated
    domain the device fetches directly (`?mode=developer`, Sign-in), and the Keychain group the app
    shares with its notification extension, where the notification key is kept."""
    team, app_id = settings["team"], f"{settings['team']}.{settings['bundle_id']}"
    domains = [f"webcredentials:{settings['console_host']}?mode=developer"]
    if platform == "mac":
        return {
            "com.apple.application-identifier": app_id,
            "com.apple.developer.team-identifier": team,
            "com.apple.developer.aps-environment": "development",
            "com.apple.developer.associated-domains": domains,
            "keychain-access-groups": [app_id],
            "com.apple.security.get-task-allow": True,
        }
    return {
        "application-identifier": app_id,
        "com.apple.developer.team-identifier": team,
        "aps-environment": "development",
        "com.apple.developer.associated-domains": domains,
        "keychain-access-groups": [app_id],
        "get-task-allow": True,
    }


def notify_info_plist(platform: str, settings: dict[str, str], commit: str) -> dict:
    """The notification extension's Info.plist: its versions are the app's, as the system
    requires of an extension inside it."""
    app = info_plist(platform, settings, commit)
    info = {
        "CFBundleDevelopmentRegion": "en",
        "CFBundleName": "YardNotify",
        "CFBundleDisplayName": "Yard",
        "CFBundleIdentifier": settings["bundle_id"] + NOTIFY_SUFFIX,
        "CFBundleExecutable": NOTIFY_EXECUTABLE,
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundlePackageType": "XPC!",
        "CFBundleShortVersionString": app["CFBundleShortVersionString"],
        "CFBundleVersion": app["CFBundleVersion"],
        "NSExtension": {
            "NSExtensionPointIdentifier": "com.apple.usernotifications.service",
            "NSExtensionPrincipalClass": PRINCIPAL,
        },
    }
    if platform == "mac":
        return info | {"LSMinimumSystemVersion": MIN_MAC}
    return info | {
        "MinimumOSVersion": MIN_IOS,
        "UIDeviceFamily": [1],
        "UIRequiredDeviceCapabilities": ["arm64"],
    }


def notify_entitlements(platform: str, settings: dict[str, str]) -> dict:
    """The extension's own identifier, and the app's Keychain group, where it reads the key. On
    the Mac an extension must run in the App Sandbox, or the system does not load it; the app
    itself stays outside it."""
    team = settings["team"]
    app_id = f"{team}.{settings['bundle_id']}{NOTIFY_SUFFIX}"
    group = {"keychain-access-groups": [f"{team}.{settings['bundle_id']}"]}
    if platform == "mac":
        return {
            "com.apple.application-identifier": app_id,
            "com.apple.developer.team-identifier": team,
            "com.apple.security.app-sandbox": True,
            **group,
            "com.apple.security.get-task-allow": True,
        }
    return {
        "application-identifier": app_id,
        "com.apple.developer.team-identifier": team,
        **group,
        "get-task-allow": True,
    }


class Interrupted(BaseException):
    """A signal that ends the script, raised so that what it changed is put back first."""

    def __init__(self, signum: int):
        super().__init__(signum)
        self.signum = signum


STOPS = (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)


def ignore_stops() -> None:
    for each in STOPS:
        signal.signal(each, signal.SIG_IGN)


def interrupted(signum: int, frame: object) -> None:
    # A second signal must not cut the restore short.
    ignore_stops()
    raise Interrupted(signum)


def search_list() -> list[str]:
    """The user's keychain search list, in order. A list that cannot be read whole is refused:
    putting back a part of it would drop the rest."""
    listed = run("security", "list-keychains", "-d", "user")
    lines = [line.strip() for line in listed.stdout.splitlines() if line.strip()]
    if listed.returncode != 0 or not all(len(line) > 1 and line[0] == line[-1] == '"' for line in lines):
        why = listed.stderr.strip() or listed.stdout.strip() or listed.returncode
        raise Refused([f"The keychain search list could not be read: {why}"])
    return [line[1:-1] for line in lines]


def set_search_list(keychains: list[str]) -> subprocess.CompletedProcess:
    return run("security", "list-keychains", "-d", "user", "-s", *keychains)


@contextlib.contextmanager
def searched_first(keychain: str | None):
    """Puts `keychain` first in the user's search list for the body, then puts back the list as
    it was, also when the body fails or SIGINT, SIGTERM or SIGHUP arrives. `codesign` needs
    this: `--keychain` alone finds nothing outside the list, and fails when a keychain ahead of
    the named one holds the same certificate. With no `keychain` the list is left alone."""
    if not keychain:
        yield
        return
    before = search_list()
    handlers = {each: signal.getsignal(each) for each in STOPS}
    try:
        for each, handler in handlers.items():
            # One already ignored (nohup) stays ignored.
            if handler != signal.SIG_IGN:
                signal.signal(each, interrupted)
        done = set_search_list([keychain] + [k for k in before if k != keychain])
        if done.returncode != 0:
            why = done.stderr.strip() or done.returncode
            raise Refused([f"The keychain search list could not be set: {why}"])
        yield
    finally:
        try:
            # Ignored signals are inherited, so one sent to the process group spares `security`.
            ignore_stops()
        finally:
            restored = set_search_list(before)
            for each, handler in handlers.items():
                signal.signal(each, handler)
            if restored.returncode != 0:
                command = " ".join(["security list-keychains -d user -s", *map(shlex.quote, before)])
                why = restored.stderr.strip() or restored.returncode
                raise Refused([
                    f"The keychain search list could not be put back ({why}). Put it back with: {command}"
                ])


def sign(identity: str, ents: dict, path: Path, keychain: str | None = None) -> None:
    only = ["--keychain", keychain] if keychain else []
    with tempfile.NamedTemporaryFile("wb", suffix=".entitlements", delete=False) as f:
        f.write(plistlib.dumps(ents))
    try:
        subprocess.run(
            ["codesign", "--force", "--timestamp=none", *only, "--sign", identity,
             "--entitlements", f.name, str(path)],
            check=True,
        )
    finally:
        os.unlink(f.name)


def add_icon(platform: str, app: Path) -> None:
    """Puts the app icon into the bundle `app`: actool compiles the Icon Composer file into its
    resources and the keys it names are added to its Info.plist. `platform` is mac, iphone or
    simulator. On macOS 26 and iOS 26 the system draws the glass from the file's layers; for older
    systems actool flattens it into images (the Mac's AppIcon.icns, the iPhone's PNGs)."""
    if platform == "mac":
        info, resources = app / "Contents" / "Info.plist", app / "Contents" / "Resources"
        target = ["--platform", "macosx", "--minimum-deployment-target", MIN_MAC, "--target-device", "mac"]
    else:
        info, resources = app / "Info.plist", app
        sdk = "iphoneos" if platform == "iphone" else "iphonesimulator"
        target = ["--platform", sdk, "--minimum-deployment-target", MIN_IOS, "--target-device", "iphone"]
    resources.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as folder:
        partial = Path(folder) / "icon.plist"
        # actool takes the icon's name from the file's: AppIcon.icon is the icon AppIcon.
        cmd = ["xcrun", "actool", str(ICON), "--compile", str(resources),
               "--app-icon", ICON.stem, "--output-partial-info-plist", str(partial), *target,
               "--errors", "--warnings", "--output-format", "human-readable-text"]
        done = run(*cmd)
        if done.returncode != 0:
            print(done.stdout + done.stderr, file=sys.stderr)
            raise subprocess.CalledProcessError(done.returncode, cmd)
        keys = plistlib.loads(partial.read_bytes())
    if not keys:
        raise Refused([f"actool named no icon for the {platform} bundle"])
    info.write_bytes(plistlib.dumps(plistlib.loads(info.read_bytes()) | keys))


def bundle(platform: str, settings: dict[str, str], binary: Path, identity: str, commit: str, profile: bytes,
           notify: bytes | None = None) -> Path:
    """Yard.app under target/install/<platform>, with the checked profile's bytes embedded and
    signed. With the extension's checked profile `notify`, the extension goes in the app's PlugIns
    as YardNotify.appex (Contents/PlugIns on the Mac), its executable from beside `binary`, signed
    before the app."""
    app = APP_DIR / "target" / "install" / platform / "Yard.app"
    if app.exists():
        shutil.rmtree(app)
    if platform == "mac":
        contents = app / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        shutil.copy2(binary, contents / "MacOS" / EXECUTABLE)
        info, embedded = contents / "Info.plist", contents / "embedded.provisionprofile"
    else:
        app.mkdir(parents=True)
        shutil.copy2(binary, app / EXECUTABLE)
        info, embedded = app / "Info.plist", app / "embedded.mobileprovision"
    info.write_bytes(plistlib.dumps(info_plist(platform, settings, commit)))
    add_icon(platform, app)
    embedded.write_bytes(profile)
    print("Signing; the Keychain may ask for the certificate's key.")
    if notify is not None:
        if platform == "mac":
            appex = app / "Contents" / "PlugIns" / "YardNotify.appex"
            inner, exe_dir, embedded = appex / "Contents", appex / "Contents" / "MacOS", "embedded.provisionprofile"
        else:
            appex = app / "PlugIns" / "YardNotify.appex"
            inner, exe_dir, embedded = appex, appex, "embedded.mobileprovision"
        exe_dir.mkdir(parents=True)
        shutil.copy2(binary.with_name(NOTIFY_EXECUTABLE), exe_dir / NOTIFY_EXECUTABLE)
        (inner / "Info.plist").write_bytes(plistlib.dumps(notify_info_plist(platform, settings, commit)))
        (inner / embedded).write_bytes(notify)
    keychain = settings.get("keychain")
    with searched_first(keychain):
        if notify is not None:
            sign(identity, notify_entitlements(platform, settings), appex, keychain)
        sign(identity, entitlements(platform, settings), app, keychain)
    return app


def app_running() -> bool:
    """Whether a process runs the executable of the app at MAC_DEST."""
    return run("pgrep", "-f", "--", str(MAC_DEST / "Contents" / "MacOS" / EXECUTABLE)).returncode == 0


def quit_app(bundle_id: str) -> bool:
    """Asks a running app to quit with a normal quit request, never a signal, so replacing its
    bundle doesn't leave it running against files that no longer match it (t-827). Whether it was
    running: then the install opens the new copy. Refused, with the bundle untouched, when it is
    still running after QUIT_WAIT seconds."""
    if not app_running():
        return False
    print("Yard is running; asking it to quit.")
    # One deadline bounds the quit request and the wait for the exit together: a hung app may
    # never answer the Apple event, and the install must still stop when the wait is over.
    ends = CLOCK() + QUIT_WAIT
    try:
        run("osascript", "-e", f'tell application id "{bundle_id}" to quit', timeout=QUIT_WAIT)
    except subprocess.TimeoutExpired:
        pass
    while app_running():
        if CLOCK() >= ends:
            raise Refused(["Yard is still running and did not quit; quit it, then run install.py mac again"])
        SLEEP(0.25)
    return True


def install_mac(app: Path, settings: dict[str, str]) -> None:
    if MAC_DEST.exists():
        try:
            held = plistlib.loads((MAC_DEST / "Contents" / "Info.plist").read_bytes()).get("CFBundleIdentifier")
        except (OSError, plistlib.InvalidFileException):
            held = None
        if held != settings["bundle_id"]:
            raise Refused([f"{MAC_DEST} is another app ({held or 'unreadable'}): move it away first"])
    relaunch = quit_app(settings["bundle_id"])
    # Copy beside the old app and swap only once the copy is whole, so a failed or interrupted
    # copy leaves the app that works.
    new = MAC_DEST.with_name(MAC_DEST.name + ".installing")
    old = MAC_DEST.with_name(MAC_DEST.name + ".old")
    # An earlier install that stopped between its two renames left the working app as .old and
    # nothing in place: put it back before anything is deleted.
    if old.exists() and not MAC_DEST.exists():
        os.rename(old, MAC_DEST)
    for stale in (new, old):
        if stale.exists():
            shutil.rmtree(stale)
    try:
        subprocess.run(["ditto", str(app), str(new)], check=True)
    except BaseException:
        shutil.rmtree(new, ignore_errors=True)
        raise
    if MAC_DEST.exists():
        os.rename(MAC_DEST, old)
    try:
        os.rename(new, MAC_DEST)
    except BaseException:
        if old.exists():
            os.rename(old, MAC_DEST)
        raise
    if old.exists():
        shutil.rmtree(old)
    print(f"Installed {MAC_DEST}.")
    if relaunch:
        opened = run("open", str(MAC_DEST))
        if opened.returncode != 0:
            raise Refused([f"{MAC_DEST} is installed but did not open ({opened.stderr.strip() or opened.returncode}): open it"])
        print("Opened the new copy.")


def choose_device(settings: dict[str, str], profile: dict, notify: dict | None = None) -> str:
    """The iPhone named by `device`, or the only one paired with this Mac, which the iPhone
    profile and the notification extension's profile (`notify`, when there is one) both list.
    A named phone devicectl lists, by identifier, UDID, serial number or name, is checked the
    same way; one it does not list is passed on for devicectl to report."""
    named = settings.get("device")
    with tempfile.TemporaryDirectory() as d:
        out = Path(d) / "devices.json"
        listed = run("xcrun", "devicectl", "list", "devices", "--json-output", str(out))
        if listed.returncode != 0:
            why = (listed.stderr.strip() or listed.stdout.strip() or "no output").splitlines()[-1]
            raise Refused([f"devicectl could not list the devices ({listed.returncode}): {why}"])
        devices = json.loads(out.read_text())["result"]["devices"] if out.exists() else []
    if named:
        phone = next(
            (
                d for d in devices
                if named in (
                    d.get("identifier"),
                    d.get("hardwareProperties", {}).get("udid"),
                    d.get("hardwareProperties", {}).get("serialNumber"),
                    d.get("deviceProperties", {}).get("name"),
                )
            ),
            None,
        )
        if phone is None:
            return named
    else:
        phones = [
            d for d in devices
            if d.get("hardwareProperties", {}).get("platform") == "iOS"
            and d.get("connectionProperties", {}).get("pairingState") == "paired"
        ]
        if len(phones) != 1:
            found = "none is" if not phones else f"{len(phones)} are"
            raise Refused([
                f"Pair one iPhone with this Mac ({found}): connect it by cable and trust this Mac, "
                "or name one as [iphone] device"
            ])
        phone = phones[0]
    udid = phone.get("hardwareProperties", {}).get("udid")
    name = phone.get("deviceProperties", {}).get("name", udid)
    # The extension's profile too: a phone it does not list will not run the embedded extension,
    # and its notifications keep the role-only line.
    for which, held in (("iPhone", profile), ("notification extension", notify)):
        if udid and held is not None and udid not in held.get("ProvisionedDevices", [udid]):
            raise Refused([f"{name} is not in the {which} profile: register it, then make the profile again"])
    return phone["identifier"]


def install_iphone(app: Path, settings: dict[str, str], profile: dict, notify: dict | None = None) -> None:
    device = choose_device(settings, profile, notify)
    subprocess.run(["xcrun", "devicectl", "device", "install", "app", "--device", device, str(app)], check=True)
    print(
        "Installed on the iPhone. The first time, trust the developer under Settings, General, "
        "VPN & Device Management before it opens."
    )


def main(argv: list[str]) -> int:
    if argv[:1] == ["icon"]:
        # The run scripts' bundles take the icon this way: icon mac|simulator APP.
        if len(argv) != 3 or argv[1] not in ("mac", "simulator"):
            print("usage: install.py icon mac|simulator APP", file=sys.stderr)
            return 2
        add_icon(argv[1], Path(argv[2]))
        return 0
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("platform", choices=["mac", "iphone"])
    parser.add_argument("--settings", type=Path, help=f"the settings file (default {DEFAULT_SETTINGS})")
    parser.add_argument("--yard-config", type=Path,
                        help="yard's config, whose [console] rp_id is the console's host")
    parser.add_argument("--check", action="store_true", help="stop after the preflight")
    parser.add_argument("--page-viewer", action="store_true", help="build the inspection copy")
    args = parser.parse_args(argv)
    yard_config = args.yard_config.expanduser() if args.yard_config else None
    settings_path = args.settings or Path(os.environ.get("YARD_APP_SIGNING") or DEFAULT_SETTINGS)
    try:
        settings, profile, data, identity, notify = preflight(settings_path.expanduser(), args.platform, yard_config)
        if args.check:
            print(f"Ready to build for the {NAME[args.platform]}.")
            return 0
        commit = git("rev-parse", "--short=12", "HEAD") or "unknown"
        if git("status", "--porcelain", "--", "."):
            commit += " with changes"
        app = bundle(args.platform, settings, build(args.platform, args.page_viewer), identity, commit, data,
                     notify[1] if notify else None)
        if notify is None:
            print(
                f"No [{args.platform}] notify_profile in the settings: the app is built without its "
                "notification extension, so notifications show the role-only line."
            )
        if args.platform == "mac":
            install_mac(app, settings)
        else:
            install_iphone(app, settings, profile, notify[0] if notify else None)
    except Interrupted as e:
        print(f"install.py {args.platform}: stopped by {signal.Signals(e.signum).name}", file=sys.stderr)
        return 128 + e.signum
    except Refused as e:
        print(f"install.py {args.platform}: refused:", file=sys.stderr)
        for line in e.problems:
            print(f"- {line}", file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as e:
        print(f"install.py {args.platform}: {' '.join(map(str, e.cmd))} failed ({e.returncode})", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
