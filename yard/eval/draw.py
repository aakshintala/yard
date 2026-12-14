#!/usr/bin/env python3
"""The eval's draw of tickets (docs/design/eval.md, section 4, tickets E4 and E7).

  draw.py draw         draw the 10 and each stratum's two reserves by seed, into <dir>/draw.json
  draw.py check        every drawn issue has its frozen text, and no frozen text holds a string section 4 rejects
  draw.py pass-over    before either arm starts, replace a drawn issue or reserve whose frozen text failed the check
  draw.py start        record that the first pair is about to be claimed: nothing is passed over after it
  draw.py use-reserve  give a stratum's next reserve the next pair number, 11 to 16; none left logs an empty place
  draw.py bench        a bench suite's draw from yard's own tickets, into bench/<suite>/tasks/ (bench.md section 4)

The pool is the file `pool.py build` writes from the product repo's closed issues,
with `user_visible` written by the triage role for each bug. A seed orders each
stratum by a hash of the seed and the issue number, so the draw is the same on any
host and any Python. Standard library only; it reads a clone of the product repo
for the frozen-text check and calls nothing on GitHub.
"""
import argparse
import hashlib
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
STRATA = {"small": 4, "medium": 4, "needs-plan": 2}
RESERVES = 2
TYPES = ("bug", "test-only", "enhancement")
OTHER = "other"  # an issue with no type label or several: counts toward no type (D-374-1)
FIRST_RESERVE_PAIR = 11
LAST_RESERVE_PAIR = 16  # three strata, two reserves each (eval.md section 4)
SETUP_FAULT = 3
# Section 4 keeps trying seed plus one; the bound only stops a pool no seed can satisfy.
DEFAULT_TRIES = 100000


class SetupFault(Exception):
    """A fault in the eval's setup (section 8)."""


class ShortPool(Exception):
    """The pool cannot fill the strata; the eval waits (section 4)."""


def load_config(path):
    with open(path) as f:
        return json.load(f)


# --- the pool -------------------------------------------------------------


def load_pool(path):
    """The pool `pool.py build` wrote: {"cutoff": "YYYY-MM-DD", "issues": [...], "left_out":
    [...]}. Each issue has number, title, closed (when), pin, size (a stratum), type (one
    of TYPES or OTHER) and user_visible, which the triage role writes for every bug."""
    with open(path) as f:
        pool = json.load(f)
    if not isinstance(pool.get("cutoff"), str):
        raise SystemExit("pool: no cutoff date")
    seen = set()
    for i in pool["issues"]:
        n = i.get("number")
        missing = [k for k in ("number", "title", "closed", "pin", "size", "type", "user_visible") if k not in i]
        if missing:
            raise SystemExit("pool: issue %s has no %s" % (n, ", ".join(missing)))
        if i["size"] not in STRATA:
            raise SystemExit("pool: issue %s has size %r, not one of %s" % (n, i["size"], ", ".join(STRATA)))
        if i["type"] not in TYPES + (OTHER,):
            raise SystemExit("pool: issue %s has type %r, not one of %s" % (n, i["type"], ", ".join(TYPES + (OTHER,))))
        if i["type"] == "bug" and not isinstance(i["user_visible"], bool):
            raise SystemExit("pool: bug %s has user_visible unset; the triage role writes it" % n)
        if not re.fullmatch(r"[0-9a-f]{40}", str(i["pin"])):
            raise SystemExit("pool: issue %s has pin %r, not a full commit id" % (n, i["pin"]))
        if n in seen:
            raise SystemExit("pool: issue %s is listed twice" % n)
        seen.add(n)
    return pool


def own_faults(pool, issue):
    """The pool's rules an issue breaks on its own, as reasons."""
    why = []
    if issue["closed"][:10] <= pool["cutoff"]:
        why.append("it was closed on or before the cutoff %s" % pool["cutoff"])
    if issue["number"] in {e["issue"] for e in pool.get("left_out", [])}:
        why.append("the pool left it out")
    return why


def order(seed, issues):
    """The seed's order of a stratum: by sha256 of "seed:number"."""
    return sorted(issues, key=lambda i: hashlib.sha256(("%d:%s" % (seed, i["number"])).encode()).hexdigest())


def eligible(pool, seed, stratum):
    """The stratum's issues that break no rule on their own, in the seed's order."""
    return order(seed, [i for i in pool["issues"] if i["size"] == stratum and not own_faults(pool, i)])


# --- the draw -------------------------------------------------------------


def type_check(ten):
    """Why the 10 fail section 4's type check, or None when the draw stands."""
    count = {t: sum(i["type"] == t for i in ten) for t in TYPES}
    short = ["%d %s" % (count[t], t) for t in TYPES if count[t] < 2]
    if not any(i["type"] == "bug" and i["user_visible"] is True for i in ten):
        short.append("no bug whose fix a user sees")
    return "type check failed: %s" % ", ".join(short) if short else None


def draw_seed(pool, seed):
    """One seed's draw: (ten, reserves, skipped, reason). `reason` is None when the draw
    stands. The 10 are the first of each stratum in the seed's order; then each stratum's
    reserves, in its order after its picks, each one that keeps the type check in place
    of any pair of its stratum."""
    left = {s: eligible(pool, seed, s) for s in STRATA}
    ten, skipped = [], []

    def take(s, want, accept=None):
        got = []
        while left[s] and len(got) < want:
            i = left[s].pop(0)
            why = accept(i) if accept else None
            if why:
                skipped.append({"issue": i["number"], "stratum": s, "why": why})
                continue
            got.append(i)
        return got

    for s, k in STRATA.items():
        got = take(s, k)
        if len(got) < k:
            return ten, {}, skipped, "stratum %s cannot be filled: %d of %d" % (s, len(got), k)
        ten += [(s, i) for i in got]
    reason = type_check([i for _, i in ten])
    if reason:
        return ten, {}, skipped, reason
    reserves = {}
    for s in STRATA:
        got = take(s, RESERVES, lambda i, s=s: reserve_type_fault(ten, s, i))
        if len(got) < RESERVES:
            return ten, reserves, skipped, "stratum %s cannot fill its reserves: %d of %d" % (s, len(got), RESERVES)
        reserves[s] = got
    return ten, reserves, skipped, None


def substitutions(ten, stratum, reserve):
    """For each pair of the stratum a reserve may replace: (pair number, the type check
    of the 10 with the reserve in its place). `ten` is [(stratum, issue)] in pair order."""
    out = []
    for n, (st, i) in enumerate(ten, 1):
        if st == stratum:
            swapped = [reserve if k == n - 1 else j for k, (_, j) in enumerate(ten)]
            out.append(("%02d" % n, type_check(swapped)))
    return out


def reserve_type_fault(ten, stratum, reserve):
    """Why a reserve cannot stand in for some pair of its stratum without breaking the
    type check, or None."""
    bad = ["pair %s: %s" % (n, why) for n, why in substitutions(ten, stratum, reserve) if why]
    return "as a reserve it breaks the type check in place of %s" % "; ".join(bad) if bad else None


def reserve_check(pool, reserve, ten, stratum):
    """A reserve against section 4's rules: each rule and whether it holds."""
    checks = {"closed after the cutoff %s" % pool["cutoff"]: reserve["closed"][:10] > pool["cutoff"]}
    checks["not left out of the pool"] = reserve["number"] not in {e["issue"] for e in pool.get("left_out", [])}
    for n, why in substitutions(ten, stratum, reserve):
        checks["the type check holds with it in place of pair %s" % n] = why is None
    return checks


def entry(i, stratum=None):
    """A drawn issue as the draw file records it: with its pin, for the mirror script."""
    e = {"issue": i["number"], "title": i["title"], "pin": i["pin"]}
    if stratum:
        e["stratum"] = stratum
    return e


def reserves_out(pool, ten, reserves):
    return {st: [dict(entry(i), checks=reserve_check(pool, i, ten, st)) for i in rs] for st, rs in reserves.items()}


def draw(pool, seed, tries):
    """The draw from `seed`, trying seed plus one on each failure, up to `tries` seeds."""
    counts = {s: sum(1 for i in pool["issues"] if i["size"] == s and not own_faults(pool, i)) for s in STRATA}
    short = ["%s has %d of %d" % (s, counts[s], k + RESERVES) for s, k in STRATA.items() if counts[s] < k + RESERVES]
    if short:
        raise ShortPool("the pool cannot fill the strata: %s; the eval waits" % "; ".join(short))
    seeds = []
    for s in range(seed, seed + tries):
        ten, reserves, skipped, reason = draw_seed(pool, s)
        seeds.append({"seed": s, "result": reason or "stands", "skipped": skipped})
        if reason is None:
            break
    else:
        raise ShortPool("no seed from %d to %d gives a draw that stands" % (seed, seed + tries - 1))
    return {
        "seeds": seeds,
        "pool": pool,
        "pairs": {"%02d" % n: entry(i, st) for n, (st, i) in enumerate(ten, 1)},
        "reserves": reserves_out(pool, ten, reserves),
        "used": [],
        "passed_over": [],
    }


# --- files ----------------------------------------------------------------


def draw_path(d):
    return os.path.join(d, "draw.json")


def load_draw(d):
    with open(draw_path(d)) as f:
        return json.load(f)


def save_draw(d, out):
    with open(draw_path(d) + ".tmp", "w") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
    os.replace(draw_path(d) + ".tmp", draw_path(d))


def reserve_text(d, issue):
    """A reserve's frozen text before it takes a pair number."""
    return os.path.join(d, "reserve-%s.md" % issue)


def frozen_texts(d, out):
    """{path: drawn entry} for every frozen text the draw needs: NN.md for each pair,
    reserve-<issue>.md for each reserve not yet used."""
    used = {u["issue"] for u in out["used"]}
    want = {os.path.join(d, "%s.md" % p): v for p, v in out["pairs"].items()}
    want.update({reserve_text(d, r["issue"]): r for rs in out["reserves"].values() for r in rs if r["issue"] not in used})
    return want


def text_faults(d, out):
    """What is wrong with the frozen texts: a missing file or an empty first line."""
    faults = []
    for path, e in sorted(frozen_texts(d, out).items()):
        if not os.path.exists(path):
            faults.append("%s: missing, the frozen text of %r" % (os.path.basename(path), e["title"]))
            continue
        with open(path) as f:
            if not f.readline().lstrip("# ").strip():
                faults.append("%s: no title on its first line" % os.path.basename(path))
    return faults


# --- the frozen-text rule -------------------------------------------------


def lane_branches(path):
    """Every `branch` of the lanes file (tab-separated issue, branch, started)."""
    with open(path) as f:
        rows = [line.rstrip("\n").split("\t") for line in f if line.strip() and not line.startswith("#")]
    return sorted({r[1].strip() for r in rows if len(r) > 1 and r[0].strip().isdigit() and r[1].strip()})


NUMBERS = (
    (r"/pull/\d+\b|\bPR\s*#?\d+\b|\bpull request\s*#?\d+\b", "a pull request number"),
    (r"/issues/\d+\b|\bissue\s*#?\d+\b", "an issue number"),
    (r"(?<![\w&/])(?:#|GH-)\d+\b", "an issue or pull request number"),
)
# A reference that names its repository: a link, or `owner/name#N`. Only the product's
# own are rejected; another repository's number is no clue to the answer.
NAMED = (
    (r"(?:https?://)?(?:www\.)?github\.com/([\w.-]+/[\w.-]+)/(?:issues|pull)/\d+\b", "an issue or pull request number"),
    (r"(?<![\w/.-])([\w.-]+/[\w.-]+)#\d+\b", "an issue or pull request number"),
)


def git_run(repo_dir, *a):
    return subprocess.run(["git", "-C", repo_dir, *a], capture_output=True, text=True)


def check_clone(repo_dir, pins):
    """The clone must be a whole git clone that holds every pin as a commit; otherwise the
    commit scan has nothing to compare against and a text could pass that it should not."""
    if not os.path.isdir(repo_dir) or git_run(repo_dir, "rev-parse", "--git-dir").returncode:
        raise SetupFault("--repo-dir %s is not a git clone" % repo_dir)
    shallow = git_run(repo_dir, "rev-parse", "--is-shallow-repository")
    if shallow.returncode:
        raise SetupFault("git rev-parse --is-shallow-repository failed in %s: %s" % (repo_dir, shallow.stderr.strip()))
    if shallow.stdout.strip() == "true":
        raise SetupFault("--repo-dir %s is a shallow clone: the check needs the base branch's history" % repo_dir)
    for pin in sorted(set(pins)):
        if git_run(repo_dir, "cat-file", "-e", pin + "^{commit}").returncode:
            raise SetupFault("the pin %s is not a commit of --repo-dir %s" % (pin[:12], repo_dir))


def after_pin(repo_dir, token, pin):
    """Whether `token`, an abbreviated or full commit id, names a commit of the clone that
    is not the pin or before it. Every object the abbreviation fits is tried, so an
    ambiguous one cannot hide a later commit. A git failure is a setup fault, not a pass."""
    found = git_run(repo_dir, "rev-parse", "--disambiguate=" + token.lower())
    if found.returncode:
        raise SetupFault("git rev-parse failed in %s: %s" % (repo_dir, found.stderr.strip()))
    for oid in found.stdout.split():
        kind = git_run(repo_dir, "cat-file", "-t", oid)
        if kind.returncode:
            raise SetupFault("git cat-file failed in %s: %s" % (repo_dir, kind.stderr.strip()))
        if kind.stdout.strip() != "commit":
            continue
        up = git_run(repo_dir, "merge-base", "--is-ancestor", oid, pin)
        if up.returncode == 1:
            return True
        if up.returncode:
            raise SetupFault("git merge-base failed in %s: %s" % (repo_dir, up.stderr.strip()))
    return False


def rejects(text, pin, repo_dir, branches, ruling_id, product=""):
    """Each string of a frozen text that section 4's check rejects, as (string, why), in
    the order found: a ruling id, an issue or pull request number of the product repo, a
    commit that exists only after the pin, a lane branch name. A reference that names
    another repository is let through; with no `product` every named one is rejected."""
    found, other = [], []

    def add(span, s, why):
        if not any(a <= span[0] < b for (a, b), _, _ in found) and not any(a <= span[0] < b for a, b in other):
            found.append((span, s, why))

    for pattern, why in NAMED:
        for m in re.finditer(pattern, text, re.I):
            if product and m.group(1).lower() != product.lower():
                other.append(m.span())
            else:
                add(m.span(), m.group(0), why)
    for m in re.finditer(ruling_id, text):
        add(m.span(), m.group(0), "a ruling id")
    for b in branches:
        for m in re.finditer(r"(?<![\w/.-])%s(?![\w/-])" % re.escape(b), text):
            add(m.span(), m.group(0), "a lane branch name")
    for pattern, why in NUMBERS:
        for m in re.finditer(pattern, text, re.I):
            add(m.span(), m.group(0), why)
    # Any run of 7 to 40 hex digits, in either case, may abbreviate a commit, digits only
    # or not; it is rejected only when it resolves to a commit after the pin.
    for m in re.finditer(r"\b[0-9a-fA-F]{7,40}\b", text):
        if after_pin(repo_dir, m.group(0), pin):
            add(m.span(), m.group(0), "a commit after the pin %s" % pin[:12])
    return [(s, why) for _, s, why in sorted(found)]


def check_texts(d, out, args):
    """{file name: rejects} for every frozen text present that holds a rejected string."""
    cfg = load_config(args.config)
    branches = lane_branches(args.lanes or cfg["pool"]["lanes_file"])
    check_clone(args.repo_dir, [e["pin"] for e in frozen_texts(d, out).values()])
    bad = {}
    for path, e in sorted(frozen_texts(d, out).items()):
        if os.path.exists(path):
            with open(path) as f:
                got = rejects(f.read(), e["pin"], args.repo_dir, branches, cfg["frozen_check"]["ruling_id"], out["pool"].get("product", ""))
            if got:
                bad[os.path.basename(path)] = got
    return bad


def say_rejects(name, got):
    return "%s rejects %s" % (name, ", ".join("%r (%s)" % sw for sw in got))


# --- commands -------------------------------------------------------------


def cmd_draw(args):
    if os.path.exists(draw_path(args.dir)):
        raise SystemExit("%s exists: a draw is made once" % draw_path(args.dir))
    out = draw(load_pool(args.pool), args.seed, args.tries)
    os.makedirs(args.dir, exist_ok=True)
    save_draw(args.dir, out)
    print(json.dumps({"seeds": [s["seed"] for s in out["seeds"]], "pairs": {p: v["issue"] for p, v in out["pairs"].items()}, "reserves": {s: [r["issue"] for r in rs] for s, rs in out["reserves"].items()}}, indent=2))
    print("The triage role writes each frozen text: %s" % ", ".join(sorted(os.path.basename(p) for p in frozen_texts(args.dir, out))), file=sys.stderr)


def cmd_check(args):
    out = load_draw(args.dir)
    faults = text_faults(args.dir, out) + [say_rejects(n, got) for n, got in check_texts(args.dir, out, args).items()]
    if faults:
        raise SetupFault("; ".join(faults))
    print("every frozen text is in place and passes the check")


def slot_of(out, n):
    """Where issue n sits in the draw: ("pair", "NN") or ("reserve", stratum)."""
    for p, v in out["pairs"].items():
        if v["issue"] == n:
            return "pair", p
    for st, rs in out["reserves"].items():
        if any(r["issue"] == n for r in rs):
            return "reserve", st
    raise SystemExit("#%s is not drawn" % n)


def resume_pass_over(d, out, issue):
    """Finishes a pass-over that was interrupted after `draw.json` was saved and before the
    old text was removed: the issue is logged as passed over, its kept copy exists, and its
    old file is still where it was. Removes the old file when it is that same text; true
    when the issue was already passed over."""
    done = next((p for p in out["passed_over"] if p["issue"] == issue), None)
    if done is None:
        return False
    kept = os.path.join(d, "passed-over-%s.md" % issue)
    old = os.path.join(d, "%s.md" % done["slot"].split()[1]) if done["slot"].startswith("pair ") else reserve_text(d, issue)
    if os.path.exists(old) and os.path.exists(kept) and open(old, "rb").read() == open(kept, "rb").read():
        os.remove(old)
        print("#%s was passed over already; removed its old text %s" % (issue, os.path.basename(old)), file=sys.stderr)
    else:
        print("#%s was passed over already: nothing to do" % issue, file=sys.stderr)
    return True


def cmd_start(args):
    """Records the run-start boundary (section 4: a frozen text is passed over before either
    arm starts). The role runs it after the check passes and before the first pair is
    claimed; `pass-over` refuses once it is recorded."""
    out = load_draw(args.dir)
    if out.get("started"):
        raise SystemExit("the run was already recorded as started at %s" % out["started"])
    out["started"] = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    save_draw(args.dir, out)
    print(json.dumps({"started": out["started"]}))


def cmd_pass_over(args):
    """Passes over a drawn issue or reserve whose frozen text failed the check, before
    either arm starts (section 4): the next issue in the standing seed's order of its
    stratum that meets every rule takes its place, the draw is checked again, and the one
    passed over is logged with the strings that failed it."""
    out = load_draw(args.dir)
    if resume_pass_over(args.dir, out, args.issue):
        return
    if out.get("started") or out["used"] or out.get("empty"):
        raise SystemExit("the run has started (%s): nothing is passed over now" % ("recorded at %s" % out["started"] if out.get("started") else "a reserve has been used"))
    kind, where = slot_of(out, args.issue)
    path = os.path.join(args.dir, "%s.md" % where) if kind == "pair" else reserve_text(args.dir, args.issue)
    if not os.path.exists(path):
        raise SystemExit("%s: missing; only a frozen text that fails the check is passed over" % os.path.basename(path))
    cfg = load_config(args.config)
    pin = (out["pairs"][where] if kind == "pair" else next(r for r in out["reserves"][where] if r["issue"] == args.issue))["pin"]
    check_clone(args.repo_dir, [pin])
    with open(path) as f:
        got = rejects(f.read(), pin, args.repo_dir, lane_branches(args.lanes or cfg["pool"]["lanes_file"]), cfg["frozen_check"]["ruling_id"], out["pool"].get("product", ""))
    if not got:
        raise SystemExit("%s passes the check: nothing to pass over" % os.path.basename(path))
    pool = out["pool"]
    by = {i["number"]: i for i in pool["issues"]}
    pairs = sorted(out["pairs"])
    ten = [(out["pairs"][p]["stratum"], by[out["pairs"][p]["issue"]]) for p in pairs]
    reserves = {st: [by[r["issue"]] for r in rs] for st, rs in out["reserves"].items()}
    stratum = out["pairs"][where]["stratum"] if kind == "pair" else where
    gone = {i["number"] for _, i in ten} | {i["number"] for rs in reserves.values() for i in rs} | {p["issue"] for p in out["passed_over"]}
    skipped = []
    for c in eligible(pool, out["seeds"][-1]["seed"], stratum):
        if c["number"] in gone:
            continue
        t2 = [(st, c if i["number"] == args.issue else i) for st, i in ten]
        r2 = {st: [c if i["number"] == args.issue else i for i in rs] for st, rs in reserves.items()}
        why = type_check([i for _, i in t2]) or next((reserve_type_fault(t2, st, r) for st, rs in r2.items() for r in rs if reserve_type_fault(t2, st, r)), None)
        if why:
            skipped.append({"issue": c["number"], "why": why})
            continue
        break
    else:
        raise ShortPool("stratum %s has no issue left that meets every rule in place of #%s" % (stratum, args.issue))
    out["passed_over"].append({"issue": args.issue, "slot": "pair %s" % where if kind == "pair" else "reserve of %s" % where, "rejects": [list(sw) for sw in got], "taken": c["number"], "skipped": skipped})
    if kind == "pair":
        out["pairs"][where] = entry(c, stratum)
        new_path = path
    else:
        new_path = reserve_text(args.dir, c["number"])
    out["reserves"] = reserves_out(pool, t2, r2)
    if not all(all(r["checks"].values()) for rs in out["reserves"].values() for r in rs):
        raise SetupFault("the draw does not stand with #%s in place of #%s" % (c["number"], args.issue))
    # Copy, record, then remove the source: an interruption leaves a state a rerun finishes.
    kept = os.path.join(args.dir, "passed-over-%s.md" % args.issue)
    shutil.copyfile(path, kept)
    save_draw(args.dir, out)
    os.remove(path)
    print(json.dumps({"passed_over": args.issue, "taken": c["number"], "slot": out["passed_over"][-1]["slot"]}))
    print("%s; the triage role writes %s for #%s" % (say_rejects(os.path.basename(kept), got), os.path.basename(new_path), c["number"]), file=sys.stderr)


def cmd_use_reserve(args):
    """The next reserve of the dropped pair's stratum takes the next pair number, 11 to 16
    (D-188-5); a seventh reserve is a setup fault. A stratum with no reserve left logs the
    place as empty and the run goes on one pair short (eval.md section 8): no fault."""
    out = load_draw(args.dir)
    dropped = out["pairs"].get(args.replaces)
    if dropped is None:
        raise SystemExit("pair %s is not in the draw" % args.replaces)
    if dropped.get("dropped"):
        raise SystemExit("pair %s was already replaced" % args.replaces)
    used = {u["issue"] for u in out["used"]}
    stratum = dropped["stratum"]
    left = [r for r in out["reserves"][stratum] if r["issue"] not in used]
    pair = FIRST_RESERVE_PAIR + len(out["used"])
    if pair > LAST_RESERVE_PAIR:
        raise SetupFault("a seventh reserve is needed")
    if not left:
        dropped["dropped"] = True
        out.setdefault("empty", []).append({"replaces": args.replaces, "stratum": stratum})
        save_draw(args.dir, out)
        print(json.dumps({"pair": None, "empty": args.replaces, "stratum": stratum}))
        print("stratum %s has no reserve left: place %s is left empty, the run goes on one pair short" % (stratum, args.replaces), file=sys.stderr)
        return
    r, nn = left[0], "%02d" % pair
    src = reserve_text(args.dir, r["issue"])
    if not os.path.exists(src):
        raise SetupFault("%s: missing, the frozen text of reserve %s" % (os.path.basename(src), r["issue"]))
    dropped["dropped"] = True
    out["pairs"][nn] = {"issue": r["issue"], "title": r["title"], "pin": r["pin"], "stratum": stratum, "replaces": args.replaces}
    out["used"].append({"pair": nn, "issue": r["issue"], "stratum": stratum, "replaces": args.replaces})
    # Copy, record, then remove the source: an interruption leaves a state a rerun finishes.
    shutil.copyfile(src, os.path.join(args.dir, "%s.md" % nn))
    save_draw(args.dir, out)
    os.remove(src)
    print(json.dumps({"pair": nn, "issue": r["issue"], "stratum": stratum}))


# --- the bench's draw (docs/design/bench.md, section 4; D-567-1) -----------

BENCH_SIZE = {"run": 8, "review": 12}
# A run suite's strata are the ticket's kind; a review suite's, its first review's outcome.
BENCH_MINIMUM = {"run": {"bug": 2, "task": 2}, "review": {"fixed": 4, "clean": 2}}
BENCH_TIERS = ("small", "normal", "deep")
PRIVATE = 4


class PrivateString(Exception):
    """A written suite file holds a private string: the draw fails and writes nothing."""


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


bench_scan = _load("bench_scan")


def read_suite(suite):
    """suite.toml's top-level `key = "text"` and `key = number` lines, before its first
    table: all the draw reads (kind, tier, seed). Python 3.9 has no TOML reader."""
    out = {}
    with open(os.path.join(suite, "suite.toml")) as f:
        for line in f:
            if line.lstrip().startswith("["):
                break
            m = re.fullmatch(r'\s*([A-Za-z_][\w-]*)\s*=\s*(?:"([^"]*)"|(-?\d+))\s*(?:#.*)?', line.rstrip("\n"))
            if m:
                out[m.group(1)] = m.group(2) if m.group(2) is not None else int(m.group(3))
    if out.get("kind") not in BENCH_SIZE:
        raise SystemExit("suite.toml: kind %r is not one of %s" % (out.get("kind"), ", ".join(BENCH_SIZE)))
    if out.get("tier") not in BENCH_TIERS:
        raise SystemExit("suite.toml: tier %r is not one of %s" % (out.get("tier"), ", ".join(BENCH_TIERS)))
    if not isinstance(out.get("seed"), int):
        raise SystemExit("suite.toml: no whole-number seed")
    return out


def load_bench_pool(path):
    """The pool `pool_yard.py build` wrote."""
    with open(path) as f:
        pool = json.load(f)
    if pool.get("source") != "yard":
        raise SystemExit("pool: not written by pool_yard.py")
    for i in pool["issues"]:
        missing = [k for k in ("number", "pin", "kind", "tier", "fix", "merge_commit", "branch", "title_at_start", "body_at_start", "rulings", "late_rulings") if k not in i]
        if missing:
            raise SystemExit("pool: ticket %s has no %s" % (i.get("number"), ", ".join(missing)))
        if not re.fullmatch(r"[0-9a-f]{40}", str(i["pin"])):
            raise SystemExit("pool: ticket %s has pin %r, not a full commit id" % (i["number"], i["pin"]))
    return pool


def task_text(i):
    """A ticket's frozen text: its pin on the first line, then its title and body at its
    first claim.done, then each ruling posted on it before then."""
    parts = [i["pin"], "# " + i["title_at_start"].strip(), i["body_at_start"].strip()]
    for r in i["rulings"]:
        parts += ["## %s" % r["name"], r["text"].strip()]
    return "\n\n".join(p for p in parts if p) + "\n"


def bench_rejects(text, i, repo_dir):
    """Why a yard ticket's frozen text fails the check, as reasons, never the strings.
    Other tickets' ids, PR numbers and ruling ids are let through (D-567-1)."""
    why = []
    if re.search(r"(?:#|GH-|/pull/|\bPR\s*#?|\bpull request\s*#?)%d\b" % int(i["fix"]), text, re.I):
        why.append("its own PR number")
    for m in re.finditer(r"\b[0-9a-fA-F]{7,40}\b", text):
        s = m.group(0).lower()
        if i["merge_commit"].startswith(s):
            why.append("its merge commit")
        elif after_pin(repo_dir, s, i["pin"]):
            why.append("a commit after the pin")
    for name in i["late_rulings"]:
        t, n = name.split("-")[1:]
        if re.search(r"\b(?:D|DECISION|RULING)-%s-%s\b" % (t, n), text):
            why.append("a ruling posted after its first claim.done")
    if i["branch"] and re.search(r"(?<![\w/.-])%s(?![\w/-])" % re.escape(i["branch"]), text):
        why.append("its lane branch name")
    return sorted(set(why), key=why.index)


def outcome(i):
    """A review suite's stratum of a pool ticket: `fixed` when its first review filed a
    finding labelled Real, `clean` when it filed none, else `other`."""
    found = i["review"]["findings"]
    if not found:
        return "clean"
    return "fixed" if any(f["label"] == "Real" for f in found) else "other"


def frozen_head(i, repo_dir):
    """(head, base, why) of a review pick (D-569-1, point 3). GitHub keeps
    refs/pull/<n>/head after a squash merge: the head must be the one the store says the
    first review saw. The base is the merge base of that head and the squash commit's
    first parent, the pin. why is None when both hold."""
    head = i["review"]["head"]
    got = git_run(repo_dir, "rev-parse", "--verify", "-q", "refs/pull/%d/head^{commit}" % int(i["fix"]))
    if got.returncode or not got.stdout.strip():
        return None, None, "the clone has no refs/pull/%d/head" % int(i["fix"])
    if got.stdout.strip() != head:
        return None, None, "its PR's head is not the head its first review saw"
    base = git_run(repo_dir, "merge-base", head, i["pin"])
    if base.returncode or not base.stdout.strip():
        return None, None, "its head has no merge base with the pin"
    return head, base.stdout.strip(), None


def draw_bench(pool, suite, repo_dir, patterns):
    """The suite's draw: one pass down the seed's order of the pool's tickets at the
    suite's tier, skipping those left out. A ticket takes a minimum's place while its
    stratum is short, else one of the free places; one whose text fails the check or the
    scan is passed over and the walk goes on. In one pass this takes the first of each
    stratum to its minimum, then the next tickets of any stratum. No retries, no reserves.

    A run suite's strata are kinds, 2 bugs and 2 tasks of 8. A review suite's are its
    first review's outcome, 4 `fixed` and 2 `clean` of 12, from tickets that had a code
    review; its pick is also passed over when its frozen head fails frozen_head or a
    finding's text fails the scan. Its pin is the diff's base, and it records the head
    and the known findings with their labels."""
    kind = suite["kind"]
    size, review = BENCH_SIZE[kind], kind == "review"
    need = dict(BENCH_MINIMUM[kind])
    free = size - sum(need.values())
    stratum = outcome if review else (lambda i: i["kind"])
    left_out = {e["issue"] for e in pool.get("left_out", [])}
    cands = order(suite["seed"], [i for i in pool["issues"] if i["tier"] == suite["tier"] and i["number"] not in left_out
                                  and (not review or i.get("review"))])
    check_clone(repo_dir, [i["pin"] for i in cands])
    picks, passed = [], []
    for i in cands:
        if len(picks) == size:
            break
        minimum = need.get(stratum(i), 0) > 0
        if not minimum and not free:
            continue
        pick, why = {"ticket": "t-%d" % i["number"], "kind": i["kind"], "pin": i["pin"]}, []
        if review:
            head, base, bad = frozen_head(i, repo_dir)
            if bad:
                passed.append({"ticket": pick["ticket"], "why": [bad]})
                continue
            found = i["review"]["findings"]
            pick.update(pin=base, head=head, findings=[{"id": f["id"], "label": f["label"], "body": f["body"]} for f in found])
            why += ["a finding's private string: %s" % c for c in bench_scan.classes("\n".join(f["body"] for f in found), patterns)]
        text = task_text(dict(i, pin=pick["pin"]))
        why = bench_rejects(text, dict(i, pin=pick["pin"]), repo_dir) + ["a private string: %s" % c for c in bench_scan.classes(text, patterns)] + why
        if why:
            passed.append({"ticket": pick["ticket"], "why": why})
            continue
        if minimum:
            need[stratum(i)] -= 1
        else:
            free -= 1
        picks.append((pick, text))
    if len(picks) < size:
        short = ["%d more %s" % (k, s) for s, k in need.items() if k] + (["%d of any %s" % (free, "outcome" if review else "kind")] if free else [])
        raise ShortPool("the pool at tier %s cannot fill %d: %s short" % (suite["tier"], size, ", ".join(short)))
    out = {"seed": suite["seed"], "kind": kind, "tier": suite["tier"], "picks": [p for p, _ in picks], "passed_over": passed}
    return out, {"%s.md" % p["ticket"]: text for p, text in picks}


def write_text(path, text):
    with open(path, "w") as f:
        f.write(text)


def write_bench(suite, out, texts, patterns):
    """Write the tasks and draw.json into a staging directory, scan every written file,
    then put them in place of the suite's tasks/ and draw.json. A match writes nothing."""
    stage = os.path.join(suite, ".draw.new")
    shutil.rmtree(stage, ignore_errors=True)
    os.makedirs(os.path.join(stage, "tasks"))
    try:
        for name, text in sorted(texts.items()):
            write_text(os.path.join(stage, "tasks", name), text)
        write_text(os.path.join(stage, "draw.json"), json.dumps(out, indent=2) + "\n")
        for root, _, files in os.walk(stage):
            for name in sorted(files):
                with open(os.path.join(root, name)) as f:
                    found = bench_scan.classes(f.read(), patterns)
                if found:
                    raise PrivateString("%s holds a private string: %s" % (name, ", ".join(found)))
    except BaseException:
        shutil.rmtree(stage, ignore_errors=True)
        raise
    shutil.rmtree(os.path.join(suite, "tasks"), ignore_errors=True)
    os.replace(os.path.join(stage, "tasks"), os.path.join(suite, "tasks"))
    os.replace(os.path.join(stage, "draw.json"), os.path.join(suite, "draw.json"))
    os.rmdir(stage)


def cmd_bench(args):
    suite = read_suite(args.suite)
    try:
        patterns = bench_scan.listed()
    except bench_scan.PatternsFault as e:
        raise SetupFault(str(e))
    out, texts = draw_bench(load_bench_pool(args.pool), suite, args.repo_dir, patterns)
    write_bench(args.suite, out, texts, patterns)
    print(json.dumps({"picks": [p["ticket"] for p in out["picks"]], "passed_over": [p["ticket"] for p in out["passed_over"]]}))


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--config", default=os.path.join(HERE, "config"))
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("bench")
    b.add_argument("--suite", required=True, help="the suite's directory, bench/<suite>, holding suite.toml")
    b.add_argument("--pool", required=True, help="the pool pool_yard.py wrote")
    b.add_argument("--repo-dir", required=True, help="a full clone of yard's repo")
    for name in ("draw", "check", "pass-over", "start", "use-reserve"):
        s = sub.add_parser(name)
        s.add_argument("--dir", required=True, help="the run's directory under eval/, holding draw.json and the frozen texts")
        if name == "draw":
            s.add_argument("--pool", required=True, help="the pool pool.py wrote, with user_visible written for each bug")
            s.add_argument("--seed", required=True, type=int)
            s.add_argument("--tries", type=int, default=DEFAULT_TRIES, help="seeds to try before giving up")
        if name in ("check", "pass-over"):
            s.add_argument("--repo-dir", required=True, help="a clone of the product repo with its base branch's history")
            s.add_argument("--lanes", help="the lanes file; config's pool.lanes_file by default")
        if name == "pass-over":
            s.add_argument("--issue", required=True, type=int, help="the drawn issue or reserve whose frozen text failed the check")
        if name == "use-reserve":
            s.add_argument("--replaces", required=True, help="the dropped pair, two digits")
    args = p.parse_args(argv)
    try:
        {"bench": cmd_bench, "draw": cmd_draw, "check": cmd_check, "pass-over": cmd_pass_over, "start": cmd_start, "use-reserve": cmd_use_reserve}[args.cmd](args)
    except ShortPool as e:
        print("short pool: %s" % e, file=sys.stderr)
        return 2
    except SetupFault as e:
        print("setup fault: %s" % e, file=sys.stderr)
        return SETUP_FAULT
    except PrivateString as e:
        print("private string: %s" % e, file=sys.stderr)
        return PRIVATE
    return 0


if __name__ == "__main__":
    sys.exit(main())
