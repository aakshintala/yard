#!/usr/bin/env bash
# Checks the console without a browser or a dependency:
#   - pause.test.js runs pause.js, the break-glass pause page, against a stub page (when node is installed);
#   - contract.sh, the fixture contract: every fixture parses and has every field docs/design/console-api.md names,
#     every ticket, role and topic in a list has its detail fixture, a null appears only where the contract says
#     "or null", and no fixture names a home directory (its header owns that rule; it also runs alone);
#   - enrol.html keeps the zoom and wrapping rules in its own style (a text check, no browser);
#   - the vendored Markdown parser is the pinned file, by SHA-256, with its licence beside it;
#   - a bad page and a changed parser are rejected (self-test).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

if command -v node >/dev/null 2>&1; then
  node --check "$here/pause.js"
  node "$here/pause.test.js"
else
  echo "check.sh: node not found, skipping pause.test.js"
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


def check_page(html):
    """enrol.html's own style: no zoom on its input, and long text wraps."""
    errors = []
    m = re.search(r"<style>(.*?)</style>", html, re.S)
    css = m.group(1) if m else ""
    sized = [b for sels, b in rules(css) if "input" in sels]
    if not any((m := re.search(r"font-size:\s*(\d+)px", b)) and int(m.group(1)) >= 16 for b in sized):
        errors.append("enrol.html: input must set font-size of 16px or more (iOS zooms below that)")
    if not any("body" in sels and re.search(r"overflow-wrap:\s*(anywhere|break-word)", b) for sels, b in rules(css)):
        errors.append("enrol.html: body must set overflow-wrap")
    return errors


def selftest_page(html):
    bad = [
        ("input 15px", re.sub(r"(input\{[^}]*)font-size:17px", r"\1font-size:15px", html), "font-size"),
        ("no overflow-wrap", html.replace("overflow-wrap:anywhere;", ""), "overflow-wrap"),
    ]
    for label, h, want in bad:
        if h == html:
            sys.exit(f"check.sh: self-test: the bad page ({label}) is the same as enrol.html: update the self-test")
        if not any(want in e for e in check_page(h)):
            sys.exit(f"check.sh: self-test: the page check accepted a bad page ({label})")


root = sys.argv[1]
html = open(os.path.join(root, "enrol.html")).read()
selftest_page(html)
selftest_vendor(root)
errors = check_page(html)
errors += check_vendor(root)
for e in errors:
    print("check.sh:", e)
if errors:
    sys.exit(1)
print("check.sh: enrol.html and the vendored parser pass")
PY
exit "$contract"
