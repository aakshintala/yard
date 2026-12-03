#!/usr/bin/env bash
# Checks the console without a browser or a dependency:
#   - app.js parses, and app.test.js runs it against a stub page (when node is installed);
#   - every fixture parses and has every field docs/design/console-api.md names;
#   - every ticket, role and topic in a list has its detail fixture;
#   - a null appears only where the contract says "or null";
#   - no fixture names a home directory;
#   - bad fixtures, written to a temp directory, are rejected (self-test).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

if command -v node >/dev/null 2>&1; then
  node --check "$here/app.js"
  node "$here/app.test.js"
else
  echo "check.sh: node not found, skipping the app.js syntax check"
fi

python3 -I - "$here" "$here/../docs/design/console-api.md" <<'PY'
import copy, glob, json, os, re, shutil, sys, tempfile

HOME_RE = re.compile(r"(?<![\w.-])/(Users|home)(?![\w-])")


def check_all(root, doc):
    """Returns (errors, number of fixtures checked)."""
    errors = []
    # Each "### GET" section names its fixture glob and a table of field paths.
    sections = re.split(r"^### ", open(doc).read(), flags=re.M)[1:]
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
        for cell, typ in re.findall(r"^\| (`[^|]+`) \| ([^|]*) \|", sec, flags=re.M):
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
        ends = [p["id"] for p in json.load(open(f))["posts"] if p["kind"] in ("answer", "closed")]
        want = max(ends) if t["state"] == "closed" and ends else None
        if t.get("closed_post") != want:
            errors.append(f"topics.json: topic {t['id']} closed_post is {t.get('closed_post')}, its closing post is {want}")
    needs = json.load(open(os.path.join(root, "fixtures", "needs-you.json")))
    listed = set(ids("topics", "id"))
    for t in [x["id"] for x in needs["topics"]] + [a["topic"] for a in needs["alerts"] if a["topic"] is not None]:
        if t not in listed:
            errors.append(f"needs-you.json names topic {t} but topics.json does not list it")

    for f in glob.glob(os.path.join(root, "fixtures", "**", "*.json"), recursive=True):
        if HOME_RE.search(open(f).read()):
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
    def set_at(fix, mutate):
        with tempfile.TemporaryDirectory() as tmp:
            shutil.copytree(os.path.join(root, "fixtures"), os.path.join(tmp, "fixtures"))
            f = os.path.join(tmp, "fixtures", fix)
            data = json.load(open(f))
            mutate(data)
            json.dump(data, open(f, "w"))
            return check_all(tmp, doc)[0]

    cases = [
        ("question.options null", "topics/1.json", lambda d: d["question"].update(options=None), "options"),
        ("option for/against null", "topics/1.json", lambda d: d["question"]["options"][0].update({"for": None}), "for"),
        ("posts[].text missing", "topics/1.json", lambda d: d["posts"][0].pop("text"), "posts[].text"),
        ("topic detail missing", "topics.json", lambda d: d["topics"].append(dict(d["topics"][0], id=9999)), "topics/9999.json"),
        ("closed_post wrong", "topics.json", lambda d: d["topics"][2].update(closed_post=1), "closed_post"),
        ("non-nullable object null", "system.json", lambda d: d.update(launching=None), "launching"),
        ("non-nullable leaf null", "needs-you.json", lambda d: d["topics"][0].update(title=None), "title"),
        ("home dir without slash", "topics/1.json", lambda d: d["question"]["context"].append("/Users/alice"), "home directory"),
        ("lessons[].scope missing", "roles/flywheel.json", lambda d: d["lessons"][0].pop("scope"), "lessons[].scope"),
        ("commitments[].id null", "roles/flywheel.json", lambda d: d["commitments"][0].update(id=None), "commitments[].id"),
        ("lessons_changed_7d missing", "roles/flywheel.json", lambda d: d.pop("lessons_changed_7d"), "lessons_changed_7d"),
        ("home dir /home/bob", "topics/1.json", lambda d: d["question"]["context"].append("see /home/bob"), "home directory"),
    ]
    for label, fix, mutate, want in cases:
        errs = set_at(fix, mutate)
        if not any(want in e for e in errs):
            sys.exit(f"check.sh: self-test: the check accepted a bad fixture ({label})")


root, doc = sys.argv[1], sys.argv[2]
selftest(root, doc)
errors, checked = check_all(root, doc)
for e in errors:
    print("check.sh:", e)
if errors:
    sys.exit(1)
print(f"check.sh: {checked} fixtures match the contract")
PY
