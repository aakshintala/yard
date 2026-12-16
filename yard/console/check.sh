#!/usr/bin/env bash
# Checks the console without a browser or a dependency:
#   - app.js parses, and app.test.js runs it against a stub page (when node is installed); pause.test.js does the same
#     for pause.js, the break-glass pause page;
#   - browser.test.js runs the page in headless Chrome: no request leaves the origin, and a wide table and long code
#     scroll inside the post at 390px, and a thread opens at and follows its newest post at 390px and 1280px
#     and the box of a reply, a new thread and Direct holds the text and Send, with no role control or chip, and @ opens
#     the roles above it, and the box of a thread and Direct grows from two to eight lines and keeps its text, cursor and
#     selection when a post arrives, at 390px and 1280px (skipped, with a line saying so, when no Chrome is found);
#   - contract.sh, the fixture contract: every fixture parses and has every field docs/design/console-api.md names,
#     every ticket, role and topic in a list has its detail fixture, a null appears only where the contract says
#     "or null", and no fixture names a home directory (its header owns that rule; it also runs alone);
#   - app.css and index.html keep the zoom, wrapping and live-region rules, and a thread's header stays one row with its
#     title on one line (a text check, no browser);
#   - the vendored Markdown parser is the pinned file, by SHA-256, with its licence beside it;
#   - a bad page and a changed parser are rejected (self-test).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

if command -v node >/dev/null 2>&1; then
  node --check "$here/app.js"
  node "$here/app.test.js"
  node --check "$here/pause.js"
  node "$here/pause.test.js"
  node "$here/chrome_dump.test.js"
  node "$here/browser.test.js"
else
  echo "check.sh: node not found, skipping the app.js syntax check"
fi

# The contract's failure is reported after the page and vendor checks have run too.
contract=0
bash "$here/contract.sh" "$here" || contract=$?

python3 -I - "$here" <<'PY'
import hashlib, os, re, shutil, sys, tempfile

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


root = sys.argv[1]
css, html = open(os.path.join(root, "app.css")).read(), open(os.path.join(root, "index.html")).read()
selftest_page(css, html)
selftest_vendor(root)
errors = check_page(css, html)
errors += check_vendor(root)
for e in errors:
    print("check.sh:", e)
if errors:
    sys.exit(1)
print("check.sh: the page and the vendored parser pass")
PY
exit "$contract"
