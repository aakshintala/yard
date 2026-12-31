#!/usr/bin/env python3
"""Put yard/docs one sentence per line and split the biggest documents (t-3132).

    python3 yard/scripts/split_docs.py split            rewrite the unsplit files
    python3 yard/scripts/split_docs.py verify <commit>  prove no word was lost
    python3 yard/scripts/split_docs.py carry            move a branch's edits

A split document's old file becomes its index: a marker comment, the opening
text, then in the old order one line per part (and any section kept in place).
`split` leaves an index alone, so a second run changes nothing.

A branch that edited an old file before the split merged: merge main, then run
`carry`. It splits the merge base's copy and the branch's copy with the same
table and three-way merges them onto main's parts; a real clash is left as
conflict markers.

A reference-style link keeps working: a file that uses a definition held by
another part gets a copy of it under a comment at its end. A table, quote, HTML
block or heading changes only in a link target the split would otherwise break;
fences, indented code and definitions do not change at all.

The branch that makes the migration does the opposite when main moves: take
main's version of the old files and run `split` again.
"""
import argparse
import posixpath
import re
import subprocess
import sys
import tempfile
from pathlib import Path

DOCS = "yard/docs"
MOCKS = "yard/docs/design/mocks/"
MARKER = ("<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs "
          "`python3 yard/scripts/split_docs.py carry`. -->")
COPIED = "\n\n<!-- Link definitions copied by split_docs.py. -->\n"

# For each split document: (part name, the heading line the part starts at), in
# document order. A part runs to the next start, so a new section joins the part
# before it. KEEP names the parts that stay in the index itself.
KEEP = None
TABLE = {
    "yard/docs/contracts.md": [
        ("roles", "## Role placement records"),
        ("shared-ports", "## Shared values below storage"),
        ("migrations", "## Migrations"),
        ("events", "## Events"),
        ("reviews", "## Reviews"),
        ("position", "## How the position is derived"),
        ("adapters", "## Adapters"),
        ("service", "## Service"),
        ("connections", "### A check or build job's log"),
        ("config", "## Config"),
        ("console", "## Console"),
        ("board", "## Board"),
        ("rules", "## Rules"),
    ],
    "yard/docs/design/console-api.md": [
        ("rules", "## The page's end"),
        ("read-role-machines", "## Read endpoints"),
        ("read-board", "### GET /api/needs-you"),
        ("read-tickets", "### Model picks"),
        ("read-roles", "### GET /api/roles"),
        ("read-system", "### GET /api/system"),
        ("writes", "## Write endpoints"),
        ("passkey", "## Passkey"),
        ("board", "## The board"),
        ("posts-by-yardd", "## What `yardd` posts"),
        ("tickets", "## Tickets"),
        ("screens-shell", "## Screens"),
        ("screens-threads", "### A channel and a role's page"),
        ("screens-composing", "### A post's actions"),
        ("search-files-pictures", "## Search"),
        ("notifications", "## Notifications"),
        ("system", "## System"),
        ("settings-reports", "## Settings"),
        ("sessions", "## Sessions"),
        ("old-fixtures", "## Old topic fixtures"),
    ],
    "yard/docs/design/roles.md": [
        ("what-a-role-is", "## Where roles run today"),
        ("memory", "## 2. Memory"),
        ("activations", "## 3. Activations"),
        ("activation-endings", "### How an activation ends"),
        ("self-improvement", "## 4. The self-improvement run"),
        ("cost-and-running", "## 5. Two activations of one role at once"),
        ("sessions", "## 10. How a session keeps its context"),
    ],
    "yard/docs/design/app.md": [
        ("toolkit", "## Decisions"),
        ("threads", "## How a channel draws its list"),
        ("platforms", "## On the Mac"),
        (KEEP, "## Setting up the address"),
        ("sign-in", "## Writes during an update"),
        ("notifications", "## Notifications"),
        ("direct-and-recovery", "## Server"),
        ("cards-and-files", "## How the app draws cards"),
        ("composer", "## The box on iPhone"),
        ("tickets-and-reports", "## Role names"),
    ],
    "yard/docs/design/identities.md": [
        ("identities", "## 0. The one rule"),
        ("tokens", "## 2. Tokens"),
        ("unix-users", "## 3. Unix users and what protects what"),
        ("lane-hosts", "### A Unix user per role"),
        ("passkey-and-answers", "## 4. The owner's passkey"),
        ("app-keys-and-threats", "## 5. The two GitHub App keys and optional outside key"),
    ],
    "yard/docs/design/worker.md": [
        ("transport", "## The problem"),
        ("recovery", "## 3. Worktrees, clones, git and GitHub"),
        ("capacity", "## 6. Lane cap and build slots per host"),
        ("linux", "## 7. Linux pieces"),
        ("deploying", "## 9. A job keeps the tools it started with"),
    ],
    "yard/docs/design/pipeline.md": [
        ("overview", "## CI failure history reads"),
        ("graph", "## 1. The pipeline is a graph in config"),
        ("graph-position", "### Splitting a big ticket"),
        ("jobs-and-sessions", "## 2. A job ends through a tool"),
        ("checks", "## 5. The check and its receipt"),
        ("watch", "## 6. Measures"),
    ],
    "yard/docs/design/parks.md": [
        ("waits", "## The problem"),
        ("takers", "## 2. Every park has one taker"),
        ("no-lane-agent", "## 3. No lane agent"),
        ("unanswered", "## 4. A park nobody acts on"),
    ],
    "yard/docs/design/harness.md": [
        ("layer", "## The problem"),
        ("messages-and-logs", "## 2. A message reaches a running session"),
        ("activations", "## An activation's launch"),
        ("tools", "## What a role needs from its tool"),
    ],
    "yard/docs/design/repos.md": [
        ("settings", "## The problem"),
        ("builds", "## 3. Build directories belong to slots, not lanes"),
        ("sharing", "## 4. Which checks count"),
    ],
}

FENCE = re.compile(r"^\s*(`{3,}|~{3,})")
# These files change form together in the next migration slice.
DEFERRED = {"yard/docs/contracts.md", *(f"yard/docs/design/{name}.md" for name in
    ("roles", "identities", "worker", "pipeline", "parks", "harness", "repos"))}
TABLE = {path: parts for path, parts in TABLE.items() if path not in DEFERRED}

ITEM = re.compile(r"^(\s*(?:[-*+]|\d{1,9}[.)])\s+(?:\[[ xX]\]\s+)?)(\S.*)$")
HEADING = re.compile(r"^ {0,3}#{1,6}(\s|$)")
RULE = re.compile(r"^\s*([-=_*])(\s*\1){2,}\s*$|^\s*(=+|-+)\s*$")
LINKDEF = re.compile(r"^ {0,3}\[[^\]]+\]:")
HTML = re.compile(r"^\s*<(!|\?|/?[A-Za-z][\w-]*(\s|/?>|$))")
DELIMITER = re.compile(r"^\s*\|?\s*:?-+:?\s*(\|\s*:?-*:?\s*)*$")
CODE = re.compile(r"(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)", re.S)
LINK = re.compile(r"(\]\()([^()\s]+(?:\([^()\s]*\)[^()\s]*)*)((?:\s+\"[^\"]*\")?\))")
ABBREVIATION = re.compile(r"(?i)(^|[(\[\"'])(e\.g|i\.e|vs|cf|viz|approx)\.$")
REFERENCE = re.compile(r"\[([^\[\]]+)\]\[\]|\[([^\[\]]+)\](?![(\[])")
ENDS = re.compile(r"[.!?][)\]\"'*_`”’]*$")
# What a new line must not open with: it would start a block of its own.
BLOCK_START = re.compile(r"^([-+*](\s|$)|\d{1,9}[.)](\s|$)|#|>|\||```|~~~|<|=|---|:-)")
STARTS = re.compile(r"^[(\[\"'*_“‘]*[A-Za-z0-9`]")
# "etc." ends a sentence only before a capital.
ETC = re.compile(r"(?i)(^|[(\[\"'])(etc|incl|resp)\.$")


def parse(text):
    """The document as (kind, lines) blocks; `text` blocks are the ones to reflow."""
    lines = text.split("\n")
    blocks, i, in_list = [], 0, False
    while i < len(lines):
        line = lines[i]
        fence = FENCE.match(line)
        end = i + 1
        if fence:
            mark = fence.group(1)
            close = re.compile(r"^\s*%s{%d,}\s*$" % (mark[0], len(mark)))
            while end < len(lines) and not close.match(lines[end]):
                end += 1
            end, kind = end + 1, "fence"
        elif not line.strip():
            kind = "blank"
        elif line.lstrip().startswith("<!--"):
            end = i
            while end < len(lines) - 1 and "-->" not in lines[end]:
                end += 1
            end, kind = end + 1, "html"
        elif HTML.match(line):
            while end < len(lines) and lines[end].strip():
                end += 1
            kind = "html"
        elif HEADING.match(line):
            kind, in_list = "heading", False
        elif table_at(lines, i):
            while end < len(lines) and lines[end].strip() and "|" in lines[end]:
                end += 1
            kind = "table"
        elif RULE.match(line):
            kind = "rule"
        elif LINKDEF.match(line):
            kind = "linkdef"
        elif line.lstrip().startswith(">"):
            while end < len(lines) and lines[end].strip():
                end += 1
            kind = "quote"
        elif line.startswith(("    ", "\t")) and not in_list and (not blocks or blocks[-1][0] in ("blank", "code")):
            kind = "code"
        else:
            item = ITEM.match(line)
            in_list = bool(item) or (in_list and line[0].isspace())
            while end < len(lines) and continues(lines, end):
                end += 1
            kind = "text"
        blocks.append((kind, lines[i:end]))
        i = end
    return blocks


def table_at(lines, i):
    if lines[i].lstrip().startswith("|"):
        return True
    return ("|" in lines[i] and i + 1 < len(lines) and "|" in lines[i + 1]
            and bool(DELIMITER.match(lines[i + 1])))


def continues(lines, i):
    line = lines[i]
    stripped = line.strip()
    if not stripped or FENCE.match(line) or HEADING.match(line) or table_at(lines, i) or RULE.match(line):
        return False
    if stripped.startswith((">", "<!--")):
        return False
    # Only a bullet, or a list numbered from 1, interrupts plain text (CommonMark).
    item = ITEM.match(line)
    if item and (re.match(r"\s*([-*+]|1[.)])\s", line) or ITEM.match(lines[i - 1]) or lines[i - 1][:1].isspace()):
        return False
    return True


def sentences(text):
    """`text` cut at sentence ends outside code spans."""
    spans = [m.span() for m in CODE.finditer(text)]
    out, start = [], 0
    for space in re.finditer(r"\s+", text):
        if any(a < space.start() < b for a, b in spans):
            continue
        before = text[start:space.start()]
        after = text[space.end():]
        word = before.rsplit(None, 1)[-1] if before.strip() else ""
        if (ENDS.search(word) and not ABBREVIATION.search(word)
                and not (ETC.search(word) and after[:1].islower())
                and STARTS.match(after) and not BLOCK_START.match(after)):
            out.append(before)
            start = space.end()
    out.append(text[start:])
    return out


def reflow(text):
    out = []
    for kind, lines in parse(text):
        if kind != "text":
            out += lines
            continue
        item = ITEM.match(lines[0])
        first = item.group(1) if item else lines[0][:len(lines[0]) - len(lines[0].lstrip())]
        rest = " " * len(first.expandtabs(4)) if item else first
        pieces = [item.group(2) if item else lines[0].lstrip()] + [x.lstrip() for x in lines[1:]]
        run, prefix = [], first
        for n, piece in enumerate(pieces):
            hard = n < len(pieces) - 1 and (piece.endswith("  ") or piece.endswith("\\"))
            run.append(piece if hard else piece.rstrip())
            if hard or n == len(pieces) - 1:
                for sentence in sentences(" ".join(run)):
                    out.append(prefix + sentence)
                    prefix = rest
                run = []
    return "\n".join(out)


def headings(text):
    """(line number, heading line) for each heading outside fences and comments."""
    n = 0
    for kind, lines in parse(text):
        if kind == "heading":
            yield n, lines[0].rstrip()
        n += len(lines)


def slugs(lines):
    """GitHub's anchor for each heading line, in order."""
    seen, out = {}, []
    for line in lines:
        title = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", line.lstrip("# ").rstrip("# "))
        slug = re.sub(r"[^\w\- ]", "", title.lower()).replace(" ", "-")
        count = seen.get(slug, 0)
        seen[slug] = count + 1
        out.append(f"{slug}-{count}" if count else slug)
    return out


def chunk(path, text):
    """(part name or KEEP, lines) in order; the first is the opening text."""
    lines = text.split("\n")
    found = list(headings(text))
    cuts, after = [], -1
    for name, start in TABLE[path]:
        at = next((n for n, h in found if n > after and h == start), None)
        if at is None:
            raise SystemExit(f"split_docs: {path} has no heading {start!r}; fix TABLE in split_docs.py")
        cuts.append((at, name))
        after = at
    ends = [at for at, _ in cuts[1:]] + [len(lines)]
    return [(KEEP, lines[:cuts[0][0]])] + [(name, lines[at:end]) for (at, name), end in zip(cuts, ends)]


def trimmed(lines):
    while lines and not lines[-1].strip():
        lines = lines[:-1]
    while lines and not lines[0].strip():
        lines = lines[1:]
    return lines


def is_index(text):
    return text.startswith(MARKER)


def rewrite(text, old, new, anchors):
    """Re-points the relative links of a file that moved from `old` to `new`."""
    def target(match):
        link = match.group(2)
        if re.match(r"[a-zA-Z][\w+.-]*:|/", link):
            return match.group(0)
        path, _, anchor = link.partition("#")
        was = posixpath.normpath(posixpath.join(posixpath.dirname(old), path)) if path else old
        now, moved = anchors.get((was, anchor), (was, anchor)) if anchor else (was, anchor)
        if (now, moved) == (was, anchor) and old == new:
            return match.group(0)
        relative = "" if now == new and moved else posixpath.relpath(now, posixpath.dirname(new) or ".")
        if path.endswith("/") and relative:
            relative += "/"
        return match.group(1) + relative + ("#" + moved if moved else "") + match.group(3)

    out = []
    for kind, lines in parse(text):
        block = "\n".join(lines)
        if kind not in ("fence", "code", "linkdef"):
            spans = [m.span() for m in CODE.finditer(block)]
            block = LINK.sub(lambda m: m.group(0) if any(a <= m.start() < b for a, b in spans) else target(m), block)
        out.append(block)
    return "\n".join(out)


def definitions(text):
    """{label: line} of the reference definitions outside fences and comments."""
    return {line[line.index("[") + 1:line.index("]:")].lower(): line
            for kind, lines in parse(text) if kind == "linkdef" for line in lines}


def with_definitions(text, defined):
    """`text` with a copy of each definition it uses and does not hold."""
    used = set()
    for kind, lines in parse(text):
        if kind not in ("fence", "code", "linkdef"):
            prose = CODE.sub("", "\n".join(lines))
            used.update((m.group(1) or m.group(2)).lower() for m in REFERENCE.finditer(prose))
    wanted = used - set(definitions(text))
    copies = [line for label, line in defined.items() if label in wanted]
    return text.rstrip("\n") + COPIED + "\n".join(copies) + "\n" if copies else text


def transform(files):
    """{path: text} of the documents before, to {path: text} after. Pure."""
    out, origin, anchors, indexes = {}, {}, {}, {}
    for path, text in files.items():
        if not path.startswith(MOCKS) and path not in DEFERRED and not is_index(text):
            text = reflow(text)
        if path not in TABLE or is_index(text):
            out[path], origin[path] = text, path
            continue
        folder = path[:-len(".md")]
        chunks = chunk(path, text)
        old_slugs = iter(slugs([h for _, h in headings(text)]))
        here, order = {}, []
        for number, (name, lines) in enumerate(chunks):
            dest = path if name is KEEP else f"{folder}/{name}.md"
            heads = [h for _, h in headings("\n".join(lines))]
            here.setdefault(dest, []).extend(heads)
            order.append((name, dest, lines, heads, number))
        # Old anchors are numbered over the whole document, new ones per file.
        taken = {dest: iter(slugs(heads)) for dest, heads in here.items()}
        for _, dest, _, heads, _ in order:
            for _ in heads:
                anchors[(path, next(old_slugs))] = (dest, next(taken[dest]))
        indexes[path] = order
    for path, order in indexes.items():
        for name, dest, lines, _, _ in order:
            if name is not KEEP:
                out[dest], origin[dest] = "\n".join(trimmed(lines)) + "\n", path
    for path, text in out.items():
        if path not in DEFERRED and not path.startswith(MOCKS):
            out[path] = rewrite(text, origin[path], path, anchors)
    for path, order in indexes.items():
        pieces, listed = [MARKER], []
        for name, dest, lines, heads, number in order:
            if name is KEEP:
                if listed:
                    pieces.append("\n".join(listed))
                    listed = []
                kept = "\n".join(trimmed(lines))
                if kept:
                    pieces.append(rewrite(kept, path, path, anchors))
                continue
            link = posixpath.relpath(dest, posixpath.dirname(path))
            titles = " · ".join(h.lstrip("# ") for h in heads if re.match(r"#{2,3} ", h))
            listed.append(f"- [{link}]({link}): {titles}")
        if listed:
            pieces.append("\n".join(listed))
        out[path] = "\n\n".join(pieces) + "\n"
        defined = definitions(files[path])
        for dest in {dest for _, dest, _, _, _ in order}:
            out[dest] = with_definitions(out[dest], defined)
    return out


def assemble(path, files):
    """A document's whole text: an index with its parts put back in order."""
    text = files[path]
    if not is_index(text):
        return text
    text = text.split(COPIED)[0]
    folder = posixpath.basename(path)[:-len(".md")]
    part = re.compile(r"^- \[(%s/[^\]]+\.md)\]\(\1\): " % re.escape(folder))
    out = []
    for line in text[len(MARKER):].split("\n"):
        match = part.match(line)
        if match:
            name = posixpath.join(posixpath.dirname(path), match.group(1))
            if name not in files:
                raise ValueError(f"{name} is listed in {path} and missing")
            out.append(files[name].split(COPIED)[0])
        else:
            out.append(line)
    return "\n".join(out)


def unlinked(text):
    return LINK.sub(r"\1\3", text)


def blocks_of(text, *kinds):
    return ["\n".join(lines).rstrip("\n") for kind, lines in parse(text) if kind in kinds]


def changed_block(was, expected, now):
    """Whether a block that must be kept changed between `was` and `now`."""
    exact = ("fence", "code", "linkdef")
    kept = (*exact, "table", "heading", "html", "quote", "rule")
    # `expected` is what `split` makes of the old file: it holds the only link
    # targets that may differ, and `was` holds every other byte.
    return (blocks_of(was, *exact) != blocks_of(now, *exact)
            or blocks_of(expected, *kept) != blocks_of(now, *kept)
            or list(map(unlinked, blocks_of(was, *kept))) != list(map(unlinked, blocks_of(now, *kept))))


def git(root, *args):
    return subprocess.run(["git", "-C", str(root), *args], check=True, capture_output=True).stdout.decode()


def at_commit(root, commit):
    names = git(root, "ls-tree", "-r", "-z", "--name-only", commit, "--", DOCS).split("\0")
    return {n: git(root, "show", f"{commit}:{n}") for n in names if n.endswith(".md")}


def on_disk(root):
    return {p.relative_to(root).as_posix(): p.read_bytes().decode() for p in sorted((root / DOCS).rglob("*.md"))}


def write(root, path, text):
    file = root / path
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_bytes(text.encode())


def split(root):
    before = on_disk(root)
    after = transform(before)
    # A part left from an earlier run of a document that is whole again is stale.
    for doc in TABLE:
        if doc in before and not is_index(before[doc]):
            for stale in before:
                if stale.startswith(doc[:-len(".md")] + "/") and stale not in after:
                    (root / stale).unlink()
    for path, text in after.items():
        if before.get(path) != text:
            write(root, path, text)
            print(f"wrote {path} ({len(text.encode())} bytes)")


def verify(root, commit):
    old, new = at_commit(root, commit), on_disk(root)
    expected = transform(old)
    parts = tuple(doc[:-len(".md")] + "/" for doc in TABLE)
    failed, checked = False, 0
    for path in old:
        if path.startswith(parts):
            continue  # read through its index
        try:
            was, now = assemble(path, old), assemble(path, new)
            wanted = assemble(path, expected)
        except (KeyError, ValueError) as error:
            print(f"FAIL {path}: missing {error}")
            failed = True
            continue
        checked += 1
        a, b = unlinked(was).split(), unlinked(now).split()
        if a != b:
            at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
            print(f"FAIL {path}: words differ at word {at}: {a[at:at + 8]} became {b[at:at + 8]}")
            failed = True
        elif changed_block(was, wanted, now):
            print(f"FAIL {path}: a fence, table, heading, HTML, quote or link definition changed")
            failed = True
        elif any(text.partition(COPIED)[2] != new.get(name, "").partition(COPIED)[2]
                 for name, text in expected.items()
                 if name == path or name.startswith(path[:-len(".md")] + "/")):
            print(f"FAIL {path}: a copied link definition changed")
            failed = True
        elif path in TABLE and is_index(new[path]):
            folder = path[:-len(".md")] + "/"
            sizes = ", ".join(f"{n[len(folder):]} {len(t.encode())}" for n, t in new.items() if n.startswith(folder))
            print(f"ok {path}: {len(a)} words; part bytes: {sizes}")
    print(f"{checked} documents checked" + ("; FAILED" if failed else "; nothing lost"))
    return 1 if failed else 0


def merge(current, base, branch):
    """git merge-file of the three texts: (merged, whether it clashed)."""
    with tempfile.TemporaryDirectory() as tmp:
        names = []
        for name, text in (("main", current), ("base", base), ("branch", branch)):
            names.append(str(Path(tmp, name)))
            Path(names[-1]).write_bytes(text.encode())
        run = subprocess.run(["git", "merge-file", "-p", "-L", "main", "-L", "base", "-L", "branch", *names],
                             capture_output=True)
    if not 0 <= run.returncode < 128:
        raise SystemExit(f"split_docs: git merge-file failed: {run.stderr.decode()}")
    return run.stdout.decode(), run.returncode > 0


def carry(root):
    try:
        theirs = git(root, "rev-parse", "-q", "--verify", "MERGE_HEAD").strip()
    except subprocess.CalledProcessError:
        raise SystemExit("split_docs: run `git merge origin/main` first, then carry while it is unfinished")
    base = git(root, "merge-base", "HEAD", theirs).strip()
    base_files, branch_files, main = at_commit(root, base), at_commit(root, "HEAD"), at_commit(root, theirs)
    changed = [p for p in branch_files if p in base_files and branch_files[p] != base_files[p]]
    for doc in changed:
        if doc in TABLE and not is_index(main.get(doc, "")):
            raise SystemExit(f"split_docs: {doc} is not split on the branch being merged; nothing to carry")
    old, ours = transform(base_files), transform(branch_files)
    clashed = []
    for doc in changed:
        folder = doc[:-len(".md")] + "/"
        paths = [doc]
        if doc in TABLE:
            paths += sorted({p for p in (*old, *ours, *main) if p.startswith(folder)})
        for path in paths:
            was, mine = old.get(path, ""), ours.get(path, "")
            if was == mine:
                # git may have followed a rename into this part; put main's back.
                if path not in main:
                    continue
                text, clash = main[path], False
            else:
                text, clash = merge(main.get(path, ""), was, mine)
            write(root, path, text)
            if clash:
                clashed.append(path)
            else:
                git(root, "add", "--", path)
    for path in clashed:
        print(f"conflict: {path}")
    print(f"carried {len(changed)} documents" + ("; resolve the conflicts, then git add" if clashed else ""))
    return 1 if clashed else 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2], help="the repo root")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("split")
    commands.add_parser("verify").add_argument("commit")
    commands.add_parser("carry")
    args = parser.parse_args(argv)
    if args.command == "split":
        split(args.root)
        return 0
    return verify(args.root, args.commit) if args.command == "verify" else carry(args.root)


if __name__ == "__main__":
    sys.exit(main())
