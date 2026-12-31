#!/usr/bin/env bash
# The console's fixture contract, alone: no node, no Chrome, only python3. It
# reads docs/design/console-api.md and console/fixtures/ and fails when
#   - a fixture does not parse, or lacks a field console-api.md names (each
#     "### GET" section's `Fixture:` glob against its table of field paths; a
#     row marked "not built (t-<n>)" is skipped);
#   - a ticket, role or topic in a list has no detail fixture, or a topic's
#     closed_post is not its closing post, needs-you.json names a topic
#     topics.json does not list, or its unread differs from the topic fixtures;
#   - a null appears where the contract does not say "or null";
#   - a fixture names a home directory.
# Bad fixtures, written to a temp directory, must be rejected first (self-test).
# console/check.sh runs it whole as one of its parts.
#
# It is its own script so that a change to the contract or the fixtures is
# checked before merge (t-709): PR CI runs it on every PR, docs-only ones
# included, and the lane check runs it, both with --if-changed, so it runs
# when the PR changes yard/docs/design/console-api.md, yard/docs/design/app.md
# or yard/console/fixtures/ and says it skipped otherwise.
#
# Usage: contract.sh [--if-changed <ref>] [<console dir> [<contract doc>]]
#   --if-changed <ref>  run only when those paths differ between the merge base
#                       of HEAD and <ref> and the working tree
#                       (new untracked files included); a <ref> git
#                       cannot find runs the check (it never passes unread).
#   <console dir>       default the directory of this script;
#   <contract doc>      default <console dir>/../docs/design/console-api.md.
# A failed contract's last line is `contract.sh: failed: scan:contract`, which
# yardd reads as the failure's name.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

base=""
if [ "${1:-}" = --if-changed ]; then
  if [ $# -lt 2 ]; then
    echo "contract.sh: --if-changed needs a ref" >&2
    exit 2
  fi
  base="$2"
  shift 2
fi
root="${1:-$here}"
doc="${2:-$root/../docs/design/console-api.md}"

if [ -n "$base" ]; then
  crate="$(cd "$root/.." && pwd)"
  if mb="$(git -C "$crate" merge-base HEAD "$base" 2>/dev/null)"; then
    # Pathspecs are read from $crate, the directory above the console. A new
    # fixture not yet added to git counts as a change.
    paths=(docs/design/console-api.md docs/design/console-api docs/design/app.md docs/design/app console/fixtures)
    if git -C "$crate" diff --quiet "$mb" -- "${paths[@]}" &&
      [ -z "$(git -C "$crate" ls-files --others --exclude-standard -- "${paths[@]}")" ]; then
      echo "contract.sh: the contract and the fixtures are unchanged against $base; skipped"
      exit 0
    fi
  else
    echo "contract.sh: no merge base with $base; checking anyway"
  fi
fi

status=0
python3 -I - "$root" "$doc" <<'PY' || status=$?
import glob, json, os, re, shutil, sys, tempfile

HOME_RE = re.compile(r"(?<![\w.-])/(Users|home)(?![\w-])")
NOT_BUILT_RE = re.compile(r"not built \(t-\d+\)")


def read_contract(doc):
    """Expand indexed parts in order; ordinary contract files remain supported."""
    text = open(doc).read()
    folder = os.path.splitext(os.path.basename(doc))[0]
    part = re.compile(r"^- \[(" + re.escape(folder) + r"/[^\]]+\.md)\]\(\1\): ")
    lines = []
    for line in text.splitlines(keepends=True):
        match = part.match(line)
        if match:
            lines.append(open(os.path.join(os.path.dirname(doc), match.group(1))).read())
            lines.append("\n")
        else:
            lines.append(line)
    return "".join(lines)


def check_all(root, doc):
    """Returns (errors, number of fixtures checked)."""
    errors = []
    # Each "### GET" section names its fixture glob and a table of field paths.
    sections = re.split(r"^### ", read_contract(doc), flags=re.M)[1:]
    checked = 0
    for sec in sections:
        if not sec.startswith("GET "):
            continue
        sec = sec.split("\n## ")[0]
        m = re.search(r"Fixture: `([^`]+)`", sec)
        if not m:
            errors.append(f"{sec.splitlines()[0]}: no Fixture line")
            continue
        paths, types = [], {}
        for cell, typ, rest in re.findall(r"^\| (`[^|]+`) \| ([^|]*) \|(.*)$", sec, flags=re.M):
            if NOT_BUILT_RE.search(rest):  # the mark may sit in Meaning or in Source
                continue  # named ahead of its code: the ticket that builds it removes the mark
            for p in re.findall(r"[a-z0-9_\[\].]+", cell.replace("`", "")):
                paths.append(p)
                types[p] = typ
        files = sorted(glob.glob(os.path.join(root, m.group(1))))
        if not files:
            errors.append(f"{m.group(1)}: no fixture")
        for f in files:
            name = os.path.relpath(f, root)
            try:
                value = json.load(open(f))
            except ValueError as e:
                errors.append(f"{name}: {e}")
                continue
            checked += 1
            for path in paths:
                walk(name, value, path, types, errors)

    def ids(listing, key):
        return [x[key] for x in json.load(open(os.path.join(root, "fixtures", listing + ".json")))[listing]]
    for t in ids("tickets", "id"):
        if not os.path.exists(os.path.join(root, "fixtures", "tickets", t + ".json")):
            errors.append(f"tickets.json lists {t} but fixtures/tickets/{t}.json is missing")
    for r in ids("roles", "name"):
        if not os.path.exists(os.path.join(root, "fixtures", "roles", r + ".json")):
            errors.append(f"roles.json lists {r} but fixtures/roles/{r}.json is missing")
    for t in ids("topics", "id"):
        if not os.path.exists(os.path.join(root, "fixtures", "topics", f"{t}.json")):
            errors.append(f"topics.json lists {t} but fixtures/topics/{t}.json is missing")
    for t in json.load(open(os.path.join(root, "fixtures", "topics.json")))["topics"]:
        # The fixture cursor is the id of the post that closed the topic (the last answer or closed post).
        f = os.path.join(root, "fixtures", "topics", f"{t['id']}.json")
        if not os.path.exists(f):
            continue
        # A thread settles by an answer or by yardd's resolving event (t-695).
        ends = [p["id"] for p in json.load(open(f))["posts"]
                if p["kind"] == "answer" or (p["kind"] == "event" and p.get("detail") == "card resolved")]
        want = max(ends) if t["state"] == "closed" and ends else None
        if t.get("closed_post") != want:
            errors.append(f"topics.json: topic {t['id']} closed_post is {t.get('closed_post')}, its closing post is {want}")
    needs = json.load(open(os.path.join(root, "fixtures", "needs-you.json")))
    listed = set(ids("topics", "id"))
    for t in [x["id"] for x in needs["topics"]] + [a["topic"] for a in needs["alerts"] if a["topic"] is not None]:
        if t not in listed:
            errors.append(f"needs-you.json names topic {t} but topics.json does not list it")
    topics = {t["id"]: t for t in json.load(open(os.path.join(root, "fixtures", "topics.json")))["topics"]}
    for t in needs["topics"]:
        root_id = t["id"]
        detail = os.path.join(root, "fixtures", "topics", f"{root_id}.json")
        if root_id in topics and t.get("unread") != topics[root_id].get("unread"):
            errors.append(f"needs-you.json: topic {root_id} unread differs from topics.json")
        if os.path.exists(detail) and t.get("unread") != json.load(open(detail)).get("unread"):
            errors.append(f"needs-you.json: topic {root_id} unread differs from topics/{root_id}.json")

    for f in glob.glob(os.path.join(root, "fixtures", "**", "*.json"), recursive=True):
        text = open(f).read()
        try:
            json.loads(text)  # every fixture parses, not only those a GET section globs
        except ValueError as e:
            errors.append(f"{os.path.relpath(f, root)}: {e}")
        if HOME_RE.search(text):
            errors.append(f"{os.path.relpath(f, root)}: names a home directory")
    return errors, checked


def walk(name, value, path, types, errors):
    """Walks "a[].b.c": a list step checks every element. A null parent is valid only when
    the contract types that parent "or null"; the leaf's own null is the contract's to allow."""
    nodes = [value]
    parts = path.split(".")
    for i, part in enumerate(parts):
        key, many = part.removesuffix("[]"), part.endswith("[]")
        parent = ".".join(parts[:i])  # the path whose value each node is
        nxt = []
        for n in nodes:
            if n is None:
                if not parent.endswith("[]") and "null" in types.get(parent, ""):
                    continue
                errors.append(f"{name}: {path}: {parent or 'top level'} is null but the contract does not allow it")
                continue
            if not isinstance(n, dict) or key not in n:
                errors.append(f"{name}: missing {path}")
                nxt = []
                break
            v = n[key]
            if many:
                if not isinstance(v, list):
                    errors.append(f"{name}: {path}: not a list")
                    break
                nxt += v
            else:
                nxt.append(v)
        nodes = nxt
    t = types.get(path, "")
    if t and "null" not in t and None in nodes:
        errors.append(f"{name}: {path} is null but the contract does not allow it")


def selftest(root, doc):
    """Each bad fixture, written to a temp directory, must be rejected."""
    def set_at_doc(fix, mutate, against):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(root, "fixtures"), os.path.join(tmp, "fixtures"))
            f = os.path.join(tmp, "fixtures", fix)
            data = json.load(open(f))
            mutate(data)
            json.dump(data, open(f, "w"))
            return check_all(tmp, against)[0]

    def set_at(fix, mutate):
        return set_at_doc(fix, mutate, doc)

    cases = [
        ("question.options null", "topics/1.json", lambda d: d["question"].update(options=None), "options"),
        ("option for/against null", "topics/1.json", lambda d: d["question"]["options"][0].update({"for": None}), "for"),
        ("posts[].text missing", "topics/1.json", lambda d: d["posts"][0].pop("text"), "posts[].text"),
        ("topic detail missing", "topics.json", lambda d: d["topics"].append(dict(d["topics"][0], id=9999)), "topics/9999.json"),
        ("closed_post wrong", "topics.json", lambda d: d["topics"][2].update(closed_post=1), "closed_post"),
        ("non-nullable object null", "system.json", lambda d: d.update(launching=None), "launching"),
        ("non-nullable leaf null", "needs-you.json", lambda d: d["topics"][0].update(title=None), "title"),
        ("needs-you unread mismatch", "needs-you.json", lambda d: d["topics"][0].update(unread=False), "unread differs"),
        ("home dir without slash", "topics/1.json", lambda d: d["question"]["context"].append("/Users/alice"), "home directory"),
        ("lessons[].scope missing", "roles/flywheel.json", lambda d: d["lessons"][0].pop("scope"), "lessons[].scope"),
        ("commitments[].id null", "roles/flywheel.json", lambda d: d["commitments"][0].update(id=None), "commitments[].id"),
        ("repo_decisions[].doc missing", "roles/flywheel.json", lambda d: d["repo_decisions"][0].pop("doc"), "repo_decisions[].doc"),
        ("lessons_changed_7d missing", "roles/flywheel.json", lambda d: d.pop("lessons_changed_7d"), "lessons_changed_7d"),
        ("home dir /home/bob", "topics/1.json", lambda d: d["question"]["context"].append("see /home/bob"), "home directory"),
        ("findings[].cause missing", "tickets/t-44.json", lambda d: d["findings"][0].pop("cause"), "findings[].cause"),
        ("findings[].raised null", "tickets/t-44.json", lambda d: d["findings"][0].update(raised=None), "findings[].raised"),
        ("round_causes[].causes not a list", "tickets/t-44.json", lambda d: d["round_causes"][0].update(causes=None), "round_causes[].causes"),
        ("by_cause[].share missing", "rounds.json", lambda d: d["by_cause"][0].pop("share"), "by_cause[].share"),
        ("parks[].p90_secs missing", "rounds.json", lambda d: d["parks"][0].pop("p90_secs"), "parks[].p90_secs"),
        ("waits[].peak_tickets missing", "rounds.json", lambda d: d["waits"][0].pop("peak_tickets"), "waits[].peak_tickets"),
        ("blocked[].ticket missing", "rounds.json", lambda d: d["blocked"][0].pop("ticket"), "blocked[].ticket"),
        ("blocked[].title missing", "rounds.json", lambda d: d["blocked"][0].pop("title"), "blocked[].title"),
        ("blocked[].state missing", "rounds.json", lambda d: d["blocked"][0].pop("state"), "blocked[].state"),
        ("blocked[].tickets missing", "rounds.json", lambda d: d["blocked"][0].pop("tickets"), "blocked[].tickets"),
        ("blocked[].total_secs missing", "rounds.json", lambda d: d["blocked"][0].pop("total_secs"), "blocked[].total_secs"),
        ("blocked[].sole_secs missing", "rounds.json", lambda d: d["blocked"][0].pop("sole_secs"), "blocked[].sole_secs"),
        ("unassisted.total missing", "rounds.json", lambda d: d["unassisted"].pop("total"), "unassisted.total"),
    ]
    for label, fix, mutate, want in cases:
        errs = set_at(fix, mutate)
        if not any(want in e for e in errs):
            sys.exit(f"contract.sh: self-test: the check accepted a bad fixture ({label})")

    # A row marked "not built (<ticket>)" needs no fixture field; the same row unmarked, or marked
    # without a ticket, does. The row is found by its field name, not its prose.
    text = read_contract(doc)
    row = re.search(r"^\| `lessons_changed_7d` \| [^|]* \| ", text, flags=re.M)
    assert row, "contract.sh: self-test: the lessons_changed_7d row moved"
    drop = lambda d: d.pop("lessons_changed_7d")
    for label, prefix, skipped in [
        ("marked", "not built (t-0). ", True),
        ("marked after an escaped pipe", "A \\| B; not built (t-0). ", True),
        ("marked without a ticket", "not built (yet). ", False),
        ("unmarked", "", False),
    ]:
        with tempfile.TemporaryDirectory() as tmp:
            variant = os.path.join(tmp, "console-api.md")
            open(variant, "w").write(text[:row.end()] + prefix + text[row.end():])
            rejected = any("lessons_changed_7d" in e for e in set_at_doc("roles/flywheel.json", drop, variant))
        if rejected == skipped:
            sys.exit(f"contract.sh: self-test: wrong verdict on a missing field ({label})")


root, doc = sys.argv[1], sys.argv[2]
selftest(root, doc)
errors, checked = check_all(root, doc)
for e in errors:
    print("contract.sh:", e)
if errors:
    sys.exit(1)
print(f"contract.sh: {checked} fixtures match the contract")
PY
if [ "$status" = 1 ]; then
  echo "contract.sh: failed: scan:contract"
fi
exit "$status"
