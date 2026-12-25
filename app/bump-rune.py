#!/usr/bin/env python3
"""Moves the app's Rune pin to another commit of Rune's dev branch, and checks and reports the
bump (yard/docs/design/app.md, The toolkit; ticket 18).

    python3 app/bump-rune.py [COMMIT] [--from COMMIT] [--out FILE]

COMMIT is any commit of Rune's repository, the tip of `dev` when left out. The script:

1. rewrites every Rune `rev` in Cargo.toml, the `[patch.crates-io]` entries to the list in
   Rune's own Cargo.toml at that commit, and rust-toolchain.toml's channel to Rune's, in the
   app and in yard/ beside it (yard/docs/design/app.md, The toolkit);
2. builds for each platform: this host, and on a Mac the iPhone and its simulator, and runs
   `cargo clippy --all-targets -- -D warnings`;
3. runs the tests with UPDATE_SCREENS=1, so a rendered screen that moved is rewritten in
   screens/ rather than failing, and its diff is reported;
4. on a Mac, runs the start check (`yard-app --start-check`, ticket 9) once a file under src/ names
   the flag and the host build passed;
5. writes the report for the bump's pull request: each step's result, what the bump changed in
   the app, the diff of the rendered screens, and what changed in Rune between the two commits
   (a compare link, the count of commits, the lines CHANGELOG.md gained and each changelog note
   by its title, newest first). The report is at most 60,000 characters, so it fits a pull
   request's body: titles that do not fit are counted in its last line, `and K more: <link>`.

The report goes to target/rune-bump.md unless --out names another file; the full report, with
each note's text and every commit, to target/rune-bump-full.md. The exit status is 1
when a step failed, 3 when none failed but a step that needs a Mac was skipped (the bump is not
complete), 2 when the script refused to start; the report is written whenever the bump ran. Fix
what the bump broke and run the script again with --from naming the old commit, since Cargo.toml
then already holds the new one; the app's side of the bump is read back from target/rune-bump.json.
Runs on the Mac's own python3 (3.9), so it reads TOML with patterns rather than tomllib.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

APP_DIR = Path(__file__).resolve().parent
IOS_TARGETS = ["aarch64-apple-ios", "aarch64-apple-ios-sim"]
# The oldest iOS the app runs on, as install.py builds it: without it the link takes rustc's
# default and a C library built for the SDK's iOS fails to link.
MIN_IOS = "15.0"
# A Rune line in Cargo.toml: `<name> = { git = "<url>", rev = "<commit>" ... }`.
RUNE_LINE = re.compile(r'^([A-Za-z0-9_-]+)\s*=\s*\{\s*git\s*=\s*"([^"]+)",\s*rev\s*=\s*"([0-9a-f]+)"')
TABLE = re.compile(r"^\s*\[([^\]]+)\]\s*$")
SETEXT = re.compile(r"^\s{0,3}(?:=+|-+)\s*$")
HEADING = re.compile(r"^\s{0,3}#{1,6}\s+(.*?)\s*#*\s*$")
# The report goes in a pull request's body, which GitHub caps at 65,536 characters.
REPORT_CAP = 60_000


class Refused(Exception):
    """Stops the bump before anything is changed."""


def run(cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> tuple[bool, str]:
    """Runs `cmd`, echoing its output; whether it passed, and the last lines it wrote."""
    print(f"$ {' '.join(cmd)}", flush=True)
    try:
        proc = subprocess.run(
            cmd,
            cwd=cwd,
            env={**os.environ, **(env or {})},
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
    except OSError as e:
        message = f"could not run {cmd[0]}: {e}"
        print(message, flush=True)
        return False, message
    sys.stdout.write(proc.stdout)
    tail = "\n".join(proc.stdout.rstrip().splitlines()[-15:])
    return proc.returncode == 0, tail


def git(repo: Path, *args: str) -> str:
    out = subprocess.run(
        ["git", "-C", str(repo), *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
    )
    if out.returncode != 0:
        raise Refused(f"git {' '.join(args)} failed in {repo}: {out.stderr.strip()}")
    return out.stdout


def sections(text: str) -> list[tuple[str, list[str]]]:
    """A TOML file's lines grouped by table, the lines before the first under ""."""
    out: list[tuple[str, list[str]]] = [("", [])]
    for line in text.splitlines(keepends=True):
        m = TABLE.match(line)
        if m:
            out.append((m.group(1).strip(), []))
        out[-1][1].append(line)
    return out


def rune_pin(manifest: str) -> tuple[str, str]:
    """The one URL and commit every Rune line of the app's Cargo.toml names."""
    pins = {(m.group(2), m.group(3)) for line in manifest.splitlines() if (m := RUNE_LINE.match(line))}
    if len(pins) != 1:
        raise Refused(f"Cargo.toml should pin Rune to one URL and commit; it names {sorted(pins) or 'none'}")
    return pins.pop()


def patch_names(manifest: str) -> list[str]:
    """The crates a Cargo.toml's `[patch.crates-io]` table names, in its order."""
    names: list[str] = []
    for table, lines in sections(manifest):
        if table == "patch.crates-io":
            for line in lines[1:]:
                m = re.match(r"^([A-Za-z0-9_-]+)\s*=", line)
                if m:
                    names.append(m.group(1))
    return names


def toolchain(text: str) -> str | None:
    m = re.search(r'^\s*channel\s*=\s*"([^"]+)"', text, re.M)
    return m.group(1) if m else None


def rewrite_manifest(manifest: str, url: str, new: str, patches: list[str]) -> str:
    """Cargo.toml with every Rune rev at `new` and the patch table holding `patches`. With no
    patches the table goes, with the comment just above it; with patches and no table, one is
    added at the end."""
    out: list[list[str]] = []
    ours = [f'{name} = {{ git = "{url}", rev = "{new}" }}\n' for name in patches]
    found = False
    for table, lines in sections(manifest):
        if table == "patch.crates-io":
            found = True
            # The entries become Rune's list; the comments and blank lines before the first
            # entry and after the last stay where they were.
            entries = [i for i, line in enumerate(lines) if i and re.match(r"^[A-Za-z0-9_-]+\s*=", line)]
            first, last = (entries[0], entries[-1] + 1) if entries else (len(lines), len(lines))
            if patches:
                lines = lines[:first] + ours + lines[last:]
            else:
                # The header, its entries and the comment above it go; what follows stays.
                before = out[-1]
                while before and before[-1].lstrip().startswith("#"):
                    before.pop()
                lines = lines[last:]
                while lines and not lines[0].strip() and (not before or not before[-1].strip()):
                    lines = lines[1:]
        out.append(list(lines))
    if patches and not found:
        out.append(["\n", "[patch.crates-io]\n", *ours])
    text = "".join("".join(lines) for lines in out)
    return re.sub(r'(git\s*=\s*"' + re.escape(url) + r'",\s*rev\s*=\s*")[0-9a-f]+(")', r"\g<1>" + new + r"\2", text)


def partial(clone: Path) -> bool:
    """Whether a clone was made with a filter, so a blob it lacks is fetched from its remote."""
    out = subprocess.run(
        ["git", "-C", str(clone), "config", "--get-regexp", r"^(remote\..*\.promisor|extensions\.partialclone)$"],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    )
    return out.returncode == 0 and bool(out.stdout.strip())


def rune_clone(app: Path, url: str) -> Path:
    """A full clone of Rune under target/, fetched up to date.

    Full, with every blob: the report reads changelog files, and in a clone made with
    `--filter=blob:none` each read is a lazy fetch from the promisor remote, which failed on a
    Mac (ticket t-1072). A partial clone an earlier script left is made again in full.
    """
    clone = app / "target" / "rune-src"
    exists = (clone / ".git").exists() or (clone / "HEAD").exists()
    if exists and partial(clone):
        print(f"bump-rune: {clone} is a partial clone; cloning Rune again in full", flush=True)
        shutil.rmtree(clone)
        exists = False
    if not exists:
        clone.parent.mkdir(parents=True, exist_ok=True)
        print(f"$ git clone --bare {url} {clone}", flush=True)
        if subprocess.run(["git", "clone", "--quiet", "--bare", url, str(clone)]).returncode:
            raise Refused(f"could not clone Rune from {url}")
    else:
        git(clone, "fetch", "--quiet", "--force", url, "+refs/heads/*:refs/heads/*")
    return clone


def commit(clone: Path, rev: str) -> str:
    return git(clone, "rev-parse", "--verify", f"{rev}^{{commit}}").strip()


def show(clone: Path, rev: str, path: str) -> str:
    return git(clone, "show", f"{rev}:{path}")


def read_files(clone: Path, rev: str, paths: list[str]) -> dict[str, str]:
    """Each file's text at `rev`, read in one `git cat-file --batch`."""
    if not paths:
        return {}
    proc = subprocess.run(
        ["git", "-C", str(clone), "cat-file", "--batch"],
        input="".join(f"{rev}:{path}\n" for path in paths).encode(),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if proc.returncode != 0:
        raise Refused(f"git cat-file --batch failed in {clone}: {proc.stderr.decode(errors='replace').strip()}")
    out, data, at = {}, proc.stdout, 0
    for path in paths:
        end = data.index(b"\n", at)
        header = data[at:end].split()
        at = end + 1
        if len(header) == 3:
            size = int(header[2])
            out[path] = data[at : at + size].decode(errors="replace")
            at += size + 1
        else:
            raise Refused(f"{path} is not in Rune at {rev[:12]}: {data[at:end].decode(errors='replace')}")
    return out


def title(path: str, text: str) -> str:
    """A changelog note's title: its first Markdown heading, else its path."""
    lines = text.splitlines()
    for i, line in enumerate(lines):
        m = HEADING.match(line)
        if m and m.group(1):
            return m.group(1)
        # A Setext heading: a line of text underlined with === or ---.
        if line.strip() and i + 1 < len(lines) and SETEXT.match(lines[i + 1]) and not line.lstrip().startswith(("-", "*", "+", ">", "|")):
            return line.strip()
    return path


def newest_first(clone: Path, old: str, new: str, paths: list[str]) -> list[str]:
    """The notes in the order their commits made them, newest first."""
    rank: dict[str, int] = {}
    group = 0
    log = git(clone, "log", "-z", "--format=tformat:@@", "--name-only", "--diff-filter=A", f"{old}..{new}", "--", "changelog/")
    for line in log.split("\0"):
        line = line.removeprefix("\n")
        if line == "@@":
            group += 1
        elif line and line not in rank:
            rank[line] = group
    # Within one commit, and for a note no commit in the range made, the later name first.
    by_name = sorted(paths, reverse=True)
    return sorted(by_name, key=lambda p: rank.get(p, group + 1))


def rune_changes(clone: Path, url: str, old: str, new: str) -> tuple[list[str], list[str], list[str], list[str], list[str], str]:
    """The report's section on Rune: its head (the compare link, the count of commits and the
    lines CHANGELOG.md gained), the changelog notes' titles newest first, the full section, and
    the compare link, where the titles left out can be read."""
    head = [f"## What changed in Rune, {old[:12]} to {new[:12]}", ""]  # the compare link and the count
    compare = ""
    if url.startswith("https://github.com/"):
        compare = f"{url.removesuffix('.git')}/compare/{old}...{new}"
        head += [f"Compare: {compare}", ""]
    if git(clone, "merge-base", old, new).strip() != old:
        head += [f"{old[:12]} is not an ancestor of {new[:12]}: this bump moves the pin back or sideways.", ""]
    log = git(clone, "log", "--format=%h %s", f"{old}..{new}").splitlines()
    head += [f"Commits: {len(log)}.", ""]
    added = [
        line[1:]
        for line in git(clone, "diff", "--unified=0", old, new, "--", "CHANGELOG.md").splitlines()
        if line.startswith("+") and not line.startswith("+++")
    ]
    notes = [p for p in git(clone, "diff", "-z", "--name-only", "--diff-filter=A", old, new, "--", "changelog/").split("\0") if p]
    notes = newest_first(clone, old, new, notes)
    texts = read_files(clone, new, notes)
    extra = ["### Changelog", "", "Rune's CHANGELOG.md lists the changes that can move an app's output without a code change."]
    extra += [""] + (added if any(a.strip() for a in added) else ["No entry added to CHANGELOG.md."]) + [""]
    titles = [f"- {title(path, texts[path])}" for path in notes]
    full = head + extra
    for path in notes:
        full += [f"#### {path}", "", texts[path].rstrip(), ""]
    full += [f"### Commits ({len(log)})", ""] + [f"- {entry}" for entry in log] + [""]
    notes_head = [f"### Changelog notes ({len(titles)})", ""] if titles else []
    return head, extra, notes_head, titles, full, compare


def fit(pre: list[str], essential: list[str], extra: list[str], notes_head: list[str], titles: list[str], more_at: str, cap: int = REPORT_CAP) -> str:
    """The report in at most `cap` characters: `pre`, the `essential` lines (the compare link and
    the commit count), `extra`, then as many titles as fit, ending with how many were left out
    and where they are. When the rest does not fit, `extra` goes first, then the end of `pre`;
    the essential lines and the closing line stay."""

    def text(body: list[str]) -> str:
        return "\n".join(body).rstrip() + "\n"

    def closing(shown: int) -> list[str]:
        return [f"and {len(titles) - shown} more: {more_at}"] if shown < len(titles) else []

    if len(text(pre + essential + extra + notes_head + titles)) <= cap:
        return text(pre + essential + extra + notes_head + titles)
    pointer = ["The rest of this report is in target/rune-bump-full.md.", ""]
    tail = notes_head + closing(0)
    for middle in (extra, pointer):
        fixed = pre + essential + middle
        budget = cap - len(text(fixed + tail)) - 1
        if budget >= 0:
            shown: list[str] = []
            for t in titles:
                if len(t) + 1 > budget:
                    break
                shown.append(t)
                budget -= len(t) + 1
            return text(fixed + notes_head + shown + closing(len(shown)))
    # Even `pre` is too long: cut its end.
    keep = essential + pointer + tail
    room = cap - len(text(keep)) - len("\n\n(cut here)\n")
    cut = text(pre)[: max(room, 0)].rstrip()
    return text([cut, "", "(cut here)", ""] + keep)


def takes_start_check(app: Path) -> bool:
    """Whether any source file under src/ names the start check's flag."""
    return any("--start-check" in p.read_text() for p in sorted((app / "src").rglob("*.rs")))


def screens_diff(app: Path) -> list[str]:
    """The report's section on the rendered screens the tests rewrote."""
    # Against the commit the bump started from, so a drawing staged before a rerun still shows.
    stat = git(app, "diff", "HEAD", "--stat", "--", "screens/").rstrip()
    new = git(app, "ls-files", "--others", "--exclude-standard", "--", "screens/").split()
    lines = ["## Rendered screens", ""]
    if not stat and not new:
        return lines + ["No rendered screen changed.", ""]
    if stat:
        lines += ["```", stat, "```", "", "<details><summary>The diff</summary>", ""]
        lines += ["```diff", git(app, "diff", "HEAD", "--", "screens/").rstrip(), "```", "", "</details>", ""]
    lines += [f"New drawing: `{path}`" for path in new] + ([""] if new else [])
    lines += ["Say in the pull request why each screen moved."]
    return lines + [""]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("commit", nargs="?", default="dev", help="Rune commit to pin; the tip of dev by default")
    parser.add_argument("--from", dest="old", help="the commit the bump moves from; Cargo.toml's pin by default")
    parser.add_argument("--out", type=Path, help="the report; target/rune-bump.md by default")
    parser.add_argument("--app", type=Path, default=APP_DIR, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    app: Path = args.app.resolve()
    out: Path = args.out or app / "target" / "rune-bump.md"
    manifest_path, toolchain_path = app / "Cargo.toml", app / "rust-toolchain.toml"
    yard_toolchain_path = app.parent / "yard" / "rust-toolchain.toml"

    try:
        if not yard_toolchain_path.is_file():
            raise Refused(f"{yard_toolchain_path} is missing; yard pins the app's Rust version")
        manifest = manifest_path.read_text()
        url, pinned = rune_pin(manifest)
        clone = rune_clone(app, url)
        new = commit(clone, args.commit)
        pinned = commit(clone, pinned)
        old = commit(clone, args.old or pinned)
        if old == new:
            raise Refused(f"the pin is already {new[:12]}; name the commit it moved from with --from")
        # None at all once Rune's README says an app needs none: the app's table then goes.
        patches = patch_names(show(clone, new, "Cargo.toml"))
        channel = toolchain(show(clone, new, "rust-toolchain.toml"))
    except Refused as e:
        print(f"bump-rune: {e}", file=sys.stderr)
        return 2

    # What the app held before the bump. A rerun finds the files already bumped, so it reads the
    # first run's record when that was made from the commit --from names.
    state_path = app / "target" / "rune-bump.json"
    before_patches, before_channel = patch_names(manifest), toolchain(toolchain_path.read_text())
    if pinned != new:
        state_path.parent.mkdir(parents=True, exist_ok=True)
        state_path.write_text(json.dumps({"pin": old, "patches": before_patches, "channel": before_channel}))
    else:
        try:
            state = json.loads(state_path.read_text())
            if state["pin"] == old:
                before_patches, before_channel = state["patches"], state["channel"]
        except (OSError, ValueError, KeyError):
            pass
    # The app's order is kept, so an unchanged list leaves an unchanged table.
    patches = [n for n in before_patches if n in patches] + [n for n in patches if n not in before_patches]
    manifest_path.write_text(rewrite_manifest(manifest, url, new, patches))
    # Linux's rune-cli must move with the app, never an independently installed Rune.
    packager_pin = app / "package-linux-rune-rev"
    if packager_pin.exists():
        packager_pin.write_text(new + "\n")
    for path in (toolchain_path, yard_toolchain_path):
        text = path.read_text()
        if channel and channel != toolchain(text):
            path.write_text(re.sub(r'^(\s*channel\s*=\s*")[^"]+(")', r"\g<1>" + channel + r"\2", text, flags=re.M))

    app_lines = ["## What the bump changed in the app", ""]
    app_lines.append(f"- Every Rune `rev` in Cargo.toml: {old[:12]} to {new[:12]}.")
    gone = [n for n in before_patches if n not in patches]
    came = [n for n in patches if n not in before_patches]
    app_lines.append(
        "- `[patch.crates-io]`: "
        + ("; ".join(filter(None, [came and f"added {', '.join(came)}", gone and f"removed {', '.join(gone)}"])) or "the same crates")
        + ", as Rune's Cargo.toml lists them."
    )
    channel = channel or before_channel
    app_lines.append(f"- Rust toolchain: {before_channel} to {channel}." if channel != before_channel else f"- Rust toolchain: {before_channel}, unchanged.")
    app_lines.append("")

    steps: list[tuple[str, bool | None, str]] = []

    def step(name: str, cmd: list[str], env: dict[str, str] | None = None) -> bool:
        ok, tail = run(cmd, app, env)
        steps.append((name, ok, tail))
        return ok

    mac = sys.platform == "darwin"
    incomplete: list[str] = []  # steps that need a Mac, skipped here
    host_ok = step("Build for this host", ["cargo", "build", "--all-targets"])
    for target in IOS_TARGETS:
        if mac:
            step(f"Build for {target}", ["cargo", "build", "--target", target], {"IPHONEOS_DEPLOYMENT_TARGET": MIN_IOS})
        else:
            steps.append((f"Build for {target}", None, "skipped: the iPhone builds need a Mac"))
            incomplete.append(f"Build for {target}")
    step("Clippy", ["cargo", "clippy", "--all-targets", "--", "-D", "warnings"])
    step("Tests, rewriting moved screens", ["cargo", "test"], {"UPDATE_SCREENS": "1"})
    if not takes_start_check(app):
        steps.append(("Start check", None, "skipped: no file under src/ takes --start-check yet (app.md, ticket 9)"))
    elif not mac:
        steps.append(("Start check", None, "skipped: it checks the Mac's application delegate and needs a Mac"))
        incomplete.append("Start check")
    elif not host_ok:
        steps.append(("Start check", None, "skipped: the host build failed, so there is no fresh yard-app to run"))
    else:
        step("Start check", [str(app / "target" / "debug" / "yard-app"), "--start-check"])

    failed = [name for name, ok, _ in steps if ok is False]
    report = [f"# Rune bump: {old[:12]} to {new[:12]}", ""]
    verdict = (
        "Failed: " + ", ".join(failed) + "."
        if failed
        else "Incomplete, run it on a Mac: skipped " + ", ".join(incomplete) + "."
        if incomplete
        else "Every step passed."
    )
    report += [f"Made by `app/bump-rune.py`. {verdict}", ""]
    report += ["## Checks", "", "| Step | Result |", "|---|---|"]
    for name, ok, tail in steps:
        report.append(f"| {name} | {'passed' if ok else 'FAILED' if ok is False else tail} |")
    report.append("")
    for name, ok, tail in steps:
        if ok is False:
            report += [f"### {name}: the last lines", "", "```", tail, "```", ""]
    essential, extra, notes_head, titles, rune_full, compare = rune_changes(clone, url, old, new)
    screens = screens_diff(app)
    full_path = app / "target" / "rune-bump-full.md"
    full_path.parent.mkdir(parents=True, exist_ok=True)
    full_path.write_text("\n".join(report + app_lines + screens + rune_full).rstrip() + "\n")
    more_at = compare or "target/rune-bump-full.md"
    pre = report + app_lines + screens
    if len("\n".join(pre + essential + extra)) > REPORT_CAP and "<details><summary>The diff</summary>" in screens:
        # The screens' diff alone fills the body: the report keeps the stat and points at the rest.
        cut = screens.index("<details><summary>The diff</summary>")
        end = screens.index("</details>") + 1
        screens = screens[:cut] + ["The diff is in target/rune-bump-full.md.", ""] + screens[end:]
        pre = report + app_lines + screens
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(fit(pre, essential, extra, notes_head, titles, more_at))
    print(f"\nbump-rune: report written to {out}, the full report to {full_path}")
    if failed:
        print(f"bump-rune: failed: {', '.join(failed)}", file=sys.stderr)
    if incomplete and not failed:
        print(f"bump-rune: incomplete: {', '.join(incomplete)} need a Mac", file=sys.stderr)
    return 1 if failed else 3 if incomplete else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
