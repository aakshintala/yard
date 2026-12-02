#!/usr/bin/env bash
# Checks the console without a browser or a dependency:
#   - app.js parses (when node is installed);
#   - every fixture parses and has every field docs/design/console-api.md names;
#   - every ticket and role in a list has its detail fixture;
#   - no fixture names a home directory.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"

if command -v node >/dev/null 2>&1; then
  node --check "$here/app.js"
else
  echo "check.sh: node not found, skipping the app.js syntax check"
fi

python3 -I - "$here" "$here/../docs/design/console-api.md" <<'PY'
import glob, json, os, re, sys

root, doc = sys.argv[1], sys.argv[2]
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
    paths = []
    for row in re.findall(r"^\| `([^|]+)` \|", sec, flags=re.M):
        paths += re.findall(r"[a-z_\[\].]+", row.replace("`", ""))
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
            # Walk "a[].b.c": a list step checks every element; a null parent ends the walk.
            nodes = [value]
            for part in path.split("."):
                key, many = part.removesuffix("[]"), part.endswith("[]")
                nxt = []
                for n in nodes:
                    if n is None:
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

def ids(listing, key):
    return [x[key] for x in json.load(open(os.path.join(root, "fixtures", listing + ".json")))[listing]]
for t in ids("tickets", "id"):
    if not os.path.exists(os.path.join(root, "fixtures", "tickets", t + ".json")):
        errors.append(f"tickets.json lists {t} but fixtures/tickets/{t}.json is missing")
for r in ids("roles", "name"):
    if not os.path.exists(os.path.join(root, "fixtures", "roles", r + ".json")):
        errors.append(f"roles.json lists {r} but fixtures/roles/{r}.json is missing")

for f in glob.glob(os.path.join(root, "fixtures", "**", "*.json"), recursive=True):
    if re.search(r"/(Users|home)/", open(f).read()):
        errors.append(f"{os.path.relpath(f, root)}: names a home directory")

for e in errors:
    print("check.sh:", e)
if errors:
    sys.exit(1)
print(f"check.sh: {checked} fixtures match the contract")
PY
