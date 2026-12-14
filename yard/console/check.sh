#!/usr/bin/env bash
# Checks the console without a browser or a dependency:
#   - app.js parses, and app.test.js runs it against a stub page (when node is installed);
#   - browser.test.js runs the page in headless Chrome: no request leaves the origin, and a wide table and long code
#     scroll inside the post at 390px, and a thread opens at and follows its newest post at 390px and 1280px
#     and the box of a reply, a new thread and Direct holds the text and Send, with no role control or chip, and @ opens
#     the roles above it, and the box of a thread and Direct grows from two to eight lines and keeps its text, cursor and
#     selection when a post arrives, at 390px and 1280px (skipped, with a line saying so, when no Chrome is found);
#   - every fixture parses and has every field docs/design/console-api.md names;
#   - every ticket, role and topic in a list has its detail fixture;
#   - a null appears only where the contract says "or null";
#   - no fixture names a home directory;
#   - app.css and index.html keep the zoom, wrapping and live-region rules, and a thread's header stays one row with its
#     title on one line (a text check, no browser);
#   - the vendored Markdown parser is the pinned file, by SHA-256, with its licence beside it;
#   - bad fixtures, written to a temp directory, are rejected (self-test).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

if command -v node >/dev/null 2>&1; then
  node --check "$here/app.js"
  node "$here/app.test.js"
  node "$here/chrome_dump.test.js"
  node "$here/browser.test.js"
else
  echo "check.sh: node not found, skipping the app.js syntax check"
fi

python3 -I - "$here" "$here/../docs/design/console-api.md" <<'PY'
import copy, glob, hashlib, json, os, re, shutil, sys, tempfile

# The vendored Markdown parser (console-cards.md, Markdown in the page): markdown-it 14.1.0, MIT licence
# (vendor/markdown-it.LICENSE), dist/markdown-it.min.js from the npm tarball. A new version changes this pin.
VENDORED = {"vendor/markdown-it.min.js": "38c70a1e7ca91ab40e2d9e6e60129851a717ed1c7d4acbbdd41bf9503791cf68"}
LICENCES = ["vendor/markdown-it.LICENSE"]


def check_vendor(root):
    errors = []
    for name, want in VENDORED.items():
        try:
            got = hashlib.sha256(open(os.path.join(root, name), "rb").read()).hexdigest()
        except OSError as e:
            errors.append(f"{name}: {e.strerror}")
            continue
        if got != want:
            errors.append(f"{name}: SHA-256 is {got}, but check.sh pins {want}")
    errors += [f"{name}: missing" for name in LICENCES if not os.path.exists(os.path.join(root, name))]
    return errors


def selftest_vendor(root):
    with tempfile.TemporaryDirectory() as tmp:
        os.mkdir(os.path.join(tmp, "vendor"))
        for name in VENDORED:
            open(os.path.join(tmp, name), "wb").write(open(os.path.join(root, name), "rb").read() + b"\n")
        for name in LICENCES:
            shutil.copy(os.path.join(root, name), os.path.join(tmp, name))
        if not any("SHA-256" in e for e in check_vendor(tmp)):
            sys.exit("check.sh: self-test: the vendor check accepted a changed parser")


HOME_RE = re.compile(r"(?<![\w.-])/(Users|home)(?![\w-])")
NOT_BUILT_RE = re.compile(r"not built \(t-\d+\)")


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


def rules(css):
    """Yields (selectors, declarations) for each flat rule; nested at-rules are read through."""
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    for sel, body in re.findall(r"([^{}]+)\{([^{}]*)\}", css):
        yield [x.strip() for x in sel.split(",")], body


def check_page(css, html):
    errors = []
    sized = [b for sels, b in rules(css) if "textarea" in sels and "input" in sels]
    if not any((m := re.search(r"font-size:\s*(\d+)px", b)) and int(m.group(1)) >= 16 for b in sized):
        errors.append("app.css: textarea and input must set font-size of 16px or more (iOS zooms below that)")
    if not any(".screen" in sels and ".list" in sels and re.search(r"overflow-wrap:\s*(anywhere|break-word)", b) for sels, b in rules(css)):
        errors.append("app.css: .screen and .list must set overflow-wrap")
    for sel in (".row .title", "dl.kv dd"):
        if not any(sel in sels and re.search(r"min-width:\s*0", b) for sels, b in rules(css)):
            errors.append(f"app.css: {sel} must set min-width: 0")
    if not any(re.fullmatch(r"a\.btn", sel) and re.search(r"display:\s*(block|flex|inline-flex)", b) for sels, b in rules(css) for sel in sels):
        errors.append("app.css: a.btn must set display to block, flex or inline-flex (min-height does not apply to an inline link)")
    # A thread's header is one row, its title one line cut with an ellipsis (Amendment 2026-12-07 (16)).
    if not any(".thread > header.one" in sels and re.search(r"flex-wrap:\s*nowrap", b) for sels, b in rules(css)):
        errors.append("app.css: .thread > header.one must set flex-wrap: nowrap (the header is one row)")
    if not any(".ttl" in sels and all(re.search(d, b) for d in (r"white-space:\s*nowrap", r"overflow:\s*hidden", r"text-overflow:\s*ellipsis")) for sels, b in rules(css)):
        errors.append("app.css: .ttl must set white-space: nowrap, overflow: hidden and text-overflow: ellipsis (the title is one line)")
    foot = re.search(r"<[^>]*id=\"foot\"[^>]*>", html)
    if not foot or re.search(r"role=|aria-live", foot.group(0)):
        errors.append("index.html: #foot must exist and must not be a live region")
    toast = re.search(r"<[^>]*id=\"toast\"[^>]*>", html)
    if not toast or re.search(r"\bhidden\b", toast.group(0)) or "aria-live" not in toast.group(0):
        errors.append("index.html: #toast must be a live region that is never hidden")
    return errors


def selftest_page(css, html):
    bad = [
        ("textarea 15px", css.replace("textarea, input { font-size: 16px; }", ""), html, "font-size"),
        ("no overflow-wrap", css.replace(".screen, .list { overflow-wrap: anywhere; }", ""), html, "overflow-wrap"),
        ("title can overflow", css.replace(".row .title { font-weight: 600; flex: 1; min-width: 0; }", ".row .title { flex: 1; }"), html, ".row .title"),
        ("link button inline", css.replace("a.btn { display: flex; align-items: center; }", ""), html, "a.btn"),
        ("header wraps", css.replace(".thread > header.one { flex-wrap: nowrap;", ".thread > header.one { flex-wrap: wrap;"), html, "header.one"),
        ("title wraps", css.replace("text-align: left; white-space: nowrap; overflow: hidden;", "text-align: left; overflow: hidden;"), html, ".ttl"),
        ("foot is a status", css, html.replace('id="foot"', 'id="foot" role="status"'), "#foot"),
        ("toast hidden", css, html.replace('id="toast"', 'id="toast" hidden'), "#toast"),
    ]
    for label, c, h, want in bad:
        if not any(want in e for e in check_page(c, h)):
            sys.exit(f"check.sh: self-test: the page check accepted a bad page ({label})")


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
            sys.exit(f"check.sh: self-test: the check accepted a bad fixture ({label})")

    # A row marked "not built (<ticket>)" needs no fixture field; the same row unmarked, or marked
    # without a ticket, does. The row is found by its field name, not its prose.
    text = open(doc).read()
    row = re.search(r"^\| `lessons_changed_7d` \| [^|]* \| ", text, flags=re.M)
    assert row, "check.sh: self-test: the lessons_changed_7d row moved"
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
            sys.exit(f"check.sh: self-test: wrong verdict on a missing field ({label})")


root, doc = sys.argv[1], sys.argv[2]
selftest(root, doc)
css, html = open(os.path.join(root, "app.css")).read(), open(os.path.join(root, "index.html")).read()
selftest_page(css, html)
selftest_vendor(root)
errors, checked = check_all(root, doc)
errors += check_page(css, html)
errors += check_vendor(root)
for e in errors:
    print("check.sh:", e)
if errors:
    sys.exit(1)
print(f"check.sh: {checked} fixtures match the contract")
PY
