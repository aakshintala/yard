#!/usr/bin/env python3
"""The eval's draw of tickets (docs/design/eval.md, section 4 and ticket E4).

  draw.py draw         draw the 10 and each stratum's two reserves by seed, into <dir>/draw.json
  draw.py check        every drawn issue has its frozen text beside the draw file
  draw.py use-reserve  give a stratum's next reserve the next pair number, 11 to 16; none left logs an empty place
  draw.py hold         mark the 10 and the reserves blocked on the product repo, with a comment
  draw.py release      remove the eval's mark and comment when the run ends, or for one urgent issue (--issue N), keeping a label it did not add (D-188-2, D-188-5)

The pool is a JSON file the triage role writes before the draw, every issue sized.
A seed orders each stratum by a hash of the seed and the issue number, so the draw
is the same on any host and any Python. Standard library only. Talks to GitHub
through `gh`; no text a user wrote reaches its argv (comments go on stdin).
"""
import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys

STRATA = {"small": 4, "medium": 4, "needs-plan": 2}
RESERVES = 2
TYPES = ("bug", "test", "enhancement")
FIRST_RESERVE_PAIR = 11
LAST_RESERVE_PAIR = 16  # three strata, two reserves each (eval.md section 4)
SETUP_FAULT = 3
# Section 4 keeps trying seed plus one; the bound only stops a pool no seed can satisfy.
DEFAULT_TRIES = 100000
# Section 4's left-out rules that an issue breaks on its own, by the pool's field.
LEFT_OUT = {
    "started": "a lane has started it",
    "macos": "it must run on macOS",
    "blocked": "it is behind an open blocker",
    "ci": "its fix touches CI or the gate",
    "flake": "it is a flake ticket",
}
LABEL = "blocked"
COMMENT = "Held for the paired eval of yard (docs/design/eval.md) until its run ends: no lane starts this issue and no ruling is written on it here."


class SetupFault(Exception):
    """A fault in the eval's setup (section 8)."""


class ShortPool(Exception):
    """The pool cannot fill the strata; the eval waits (section 4)."""


# --- the pool -------------------------------------------------------------


def load_pool(path):
    """The triage role's pool: {"cutoff": "YYYY-MM-DD", "issues": [...]}. Each issue has
    number, title, filed (date), size (a stratum), type (one of TYPES), user_visible,
    files (its expected files) and each LEFT_OUT field as a boolean."""
    with open(path) as f:
        pool = json.load(f)
    if not isinstance(pool.get("cutoff"), str):
        raise SystemExit("pool: no cutoff date")
    seen = set()
    for i in pool["issues"]:
        n = i.get("number")
        missing = [k for k in ("number", "title", "filed", "size", "type", "user_visible", "files", *LEFT_OUT) if k not in i]
        if missing:
            raise SystemExit("pool: issue %s has no %s" % (n, ", ".join(missing)))
        if i["size"] not in STRATA:
            raise SystemExit("pool: issue %s has size %r, not one of %s" % (n, i["size"], ", ".join(STRATA)))
        if i["type"] not in TYPES:
            raise SystemExit("pool: issue %s has type %r, not one of %s" % (n, i["type"], ", ".join(TYPES)))
        if n in seen:
            raise SystemExit("pool: issue %s is listed twice" % n)
        seen.add(n)
    return pool


def own_faults(pool, issue):
    """The left-out rules an issue breaks on its own, as reasons."""
    why = [LEFT_OUT[k] for k in LEFT_OUT if issue[k]]
    if issue["filed"] <= pool["cutoff"]:
        why.insert(0, "it was filed on or before the cutoff %s" % pool["cutoff"])
    return why


def overlaps(issue, others):
    """The issues among `others` whose expected files overlap this one's."""
    mine = set(issue["files"])
    return [o["number"] for o in others if mine & set(o["files"])]


def order(seed, issues):
    """The seed's order of a stratum: by sha256 of "seed:number"."""
    return sorted(issues, key=lambda i: hashlib.sha256(("%d:%s" % (seed, i["number"])).encode()).hexdigest())


# --- the draw -------------------------------------------------------------


def type_check(ten):
    """Why the 10 fail section 4's type check, or None when the draw stands."""
    count = {t: sum(i["type"] == t for i in ten) for t in TYPES}
    short = ["%d %s" % (count[t], t) for t in TYPES if count[t] < 2]
    if not any(i["type"] == "bug" and i["user_visible"] for i in ten):
        short.append("no bug whose fix a user sees")
    return "type check failed: %s" % ", ".join(short) if short else None


def draw_seed(pool, seed):
    """One seed's draw: (ten, reserves, skipped, reason). `reason` is None when the draw
    stands. The 10 are taken stratum by stratum in STRATA's order, each the first in the
    seed's order that breaks no left-out rule against those already taken; then each
    stratum's reserves, in its order after its picks, against the 10 and the reserves."""
    eligible = {s: order(seed, [i for i in pool["issues"] if i["size"] == s and not own_faults(pool, i)]) for s in STRATA}
    taken, ten, skipped = [], [], []

    def take(s, want, accept=None):
        got = []
        while eligible[s] and len(got) < want:
            i = eligible[s].pop(0)
            clash = overlaps(i, taken)
            if clash:
                skipped.append({"issue": i["number"], "stratum": s, "why": "its expected files overlap issues %s" % clash})
                continue
            why = accept(i) if accept else None
            if why:
                skipped.append({"issue": i["number"], "stratum": s, "why": why})
                continue
            taken.append(i)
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


def reserve_check(pool, reserve, chosen, ten, stratum):
    """A reserve against section 4's rules: each rule and whether it holds."""
    checks = {"filed after the cutoff %s" % pool["cutoff"]: reserve["filed"] > pool["cutoff"]}
    checks.update({"not: " + why: not reserve[k] for k, why in LEFT_OUT.items()})
    others = [o for o in chosen if o["number"] != reserve["number"]]
    checks["no expected file shared with the 10 or the other reserves (%s)" % ", ".join(str(o["number"]) for o in others)] = not overlaps(reserve, others)
    for n, why in substitutions(ten, stratum, reserve):
        checks["the type check holds with it in place of pair %s" % n] = why is None
    return checks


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
    chosen = [i for _, i in ten] + [i for rs in reserves.values() for i in rs]
    pairs = {"%02d" % n: {"issue": i["number"], "title": i["title"], "stratum": st} for n, (st, i) in enumerate(ten, 1)}
    return {
        "seeds": seeds,
        "pool": pool,
        "pairs": pairs,
        "reserves": {st: [{"issue": i["number"], "title": i["title"], "checks": reserve_check(pool, i, chosen, ten, st)} for i in rs] for st, rs in reserves.items()},
        "used": [],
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
    """{path: title wanted} for every frozen text the draw needs: NN.md for each pair,
    reserve-<issue>.md for each reserve not yet used."""
    used = {u["issue"] for u in out["used"]} | set(out.get("released", []))
    want = {os.path.join(d, "%s.md" % p): v["title"] for p, v in out["pairs"].items()}
    want.update({reserve_text(d, r["issue"]): r["title"] for rs in out["reserves"].values() for r in rs if r["issue"] not in used})
    return want


def text_faults(d, out):
    """What is wrong with the frozen texts: a missing file or an empty first line."""
    faults = []
    for path, title in sorted(frozen_texts(d, out).items()):
        if not os.path.exists(path):
            faults.append("%s: missing, the frozen text of %r" % (os.path.basename(path), title))
            continue
        with open(path) as f:
            if not f.readline().lstrip("# ").strip():
                faults.append("%s: no title on its first line" % os.path.basename(path))
    return faults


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
    faults = text_faults(args.dir, load_draw(args.dir))
    if faults:
        raise SetupFault("; ".join(faults))
    print("every frozen text is in place")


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
    left = [r for r in out["reserves"][stratum] if r["issue"] not in used and r["issue"] not in out.get("released", [])]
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
    out["pairs"][nn] = {"issue": r["issue"], "title": r["title"], "stratum": stratum, "replaces": args.replaces}
    out["used"].append({"pair": nn, "issue": r["issue"], "stratum": stratum, "replaces": args.replaces})
    # Copy, record, then remove the source: an interruption leaves a state a rerun finishes.
    shutil.copyfile(src, os.path.join(args.dir, "%s.md" % nn))
    save_draw(args.dir, out)
    os.remove(src)
    print(json.dumps({"pair": nn, "issue": r["issue"], "stratum": stratum}))


def held(out):
    """Every issue the run holds: the 10 and all the reserves, used or not, less any
    released early as urgent."""
    every = {v["issue"] for v in out["pairs"].values()} | {r["issue"] for rs in out["reserves"].values() for r in rs}
    return sorted(every - set(out.get("released", [])))


def gh(*args, stdin=None):
    run = subprocess.run(["gh", *args], input=stdin, capture_output=True, text=True)
    if run.returncode:
        raise RuntimeError("gh %s: %s" % (" ".join(args), run.stderr.strip() or run.stdout.strip()))
    return run.stdout


def issue_state(product, n):
    """(label names, body, comments as (id, body)) of a product issue. A comment's id is
    the number its url ends in."""
    got = json.loads(gh("issue", "view", str(n), "-R", product, "--json", "labels,body,comments"))
    comments = [(c["url"].rsplit("-", 1)[-1], c["body"]) for c in got.get("comments", [])]
    return {l["name"] for l in got["labels"]}, got.get("body") or "", comments


def is_open(product, n):
    return json.loads(gh("issue", "view", str(n), "-R", product, "--json", "state"))["state"] == "OPEN"


# The old tools' blocking sentence (move.md section 3): a sentence or list item with a
# blocking word; each #N in it is a blocker.
BLOCK_WORD = re.compile(r"(?i)\bblock(s|ed|er|ing)?\b")


def blocking_sentences(text):
    return [s for s in re.split(r"(?<=[.!?])\s+|\n+", text) if BLOCK_WORD.search(s)]


def open_blocker(product, n, texts):
    """Why an issue is still blocked at release, read the way the old tools read a blocker
    from its body and comments: "gained", "unknown" (a blocking sentence names no issue, a
    date or an answer owed, so it cannot be checked), or None when it names no open blocker.
    A failed read is "unknown" too."""
    try:
        sentences = [s for t in texts for s in blocking_sentences(t)]
        refs = {int(r) for s in sentences for r in re.findall(r"#(\d+)", s)} - {n}
        if any(is_open(product, r) for r in sorted(refs)):
            return "gained"
        return "unknown" if any(not re.search(r"#\d+", s) for s in sentences) else None
    except (RuntimeError, ValueError, KeyError):
        return "unknown"


def cmd_hold(args):
    """Marks each held issue blocked with one comment naming the eval. The label and the
    comment are each checked on their own, so a hold cut off between them is finished by
    running it again, and holding twice comments nothing more. Before it adds the label it
    records, once, whether the issue already carried it (section 4, D-188-2)."""
    out = load_draw(args.dir)
    for n in held(out):
        have, _, comments = issue_state(args.product, n)
        record = out.setdefault("held", {})
        if str(n) not in record:
            record[str(n)] = {"had_label": args.label in have}
            save_draw(args.dir, out)
        did = []
        if args.label not in have:
            gh("issue", "edit", str(n), "-R", args.product, "--add-label", args.label)
            did.append("labelled")
        if COMMENT not in [b.strip() for _, b in comments]:
            gh("issue", "comment", str(n), "-R", args.product, "--body-file", "-", stdin=COMMENT)
            did.append("commented")
        print("#%s: %s" % (n, " and ".join(did) if did else "already held"))


LEFT_BLOCKED = {
    "had": "left blocked: blocked before the hold",
    "gained": "left blocked: gained a blocker during the run",
    "unknown": "left blocked: the blocker check could not be made",
}


def cmd_release(args):
    """Removes the eval's comment from each held issue. The label comes off only when the
    eval added it and the issue names no open blocker now; otherwise it stays and the issue
    is listed as left blocked, for the run's report (D-188-2). With --issue N it does this
    for that one issue, as the urgent release of eval.md section 8, and records it as
    released so the end-of-run release and a later hold leave it alone; the rule is the
    same (D-188-5). Running it again gives the same list."""
    out = load_draw(args.dir)
    record = out.get("held", {})
    if args.issue is not None and args.issue not in held(out):
        raise SystemExit("#%s is not held by this draw" % args.issue)
    left = {}
    for n in [args.issue] if args.issue is not None else held(out):
        have, body, comments = issue_state(args.product, n)
        for cid, text in comments:
            if text.strip() == COMMENT:
                gh("api", "-X", "DELETE", "repos/%s/issues/comments/%s" % (args.product, cid))
        if str(n) not in record:
            why = "unknown"
        elif record[str(n)]["had_label"]:
            why = "had"
        else:
            why = open_blocker(args.product, n, [body] + [t for _, t in comments if t.strip() != COMMENT])
        if why:
            left[n] = LEFT_BLOCKED[why]
        elif args.label in have:
            gh("issue", "edit", str(n), "-R", args.product, "--remove-label", args.label)
        print("#%s: %s" % (n, left.get(n, "released")))
    if args.issue is not None:
        out.setdefault("released", []).append(args.issue)
        save_draw(args.dir, out)
    if left:
        print("Left blocked, for the run's report:\n%s" % "\n".join("#%s %s" % kv for kv in left.items()))


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    for name in ("draw", "check", "use-reserve", "hold", "release"):
        s = sub.add_parser(name)
        s.add_argument("--dir", required=True, help="the run's directory under eval/, holding draw.json and the frozen texts")
        if name == "draw":
            s.add_argument("--pool", required=True, help="the triage role's sized pool (JSON)")
            s.add_argument("--seed", required=True, type=int)
            s.add_argument("--tries", type=int, default=DEFAULT_TRIES, help="seeds to try before giving up")
        if name == "use-reserve":
            s.add_argument("--replaces", required=True, help="the dropped pair, two digits")
        if name in ("hold", "release"):
            s.add_argument("--product", required=True, help="owner/name of the product repo")
            s.add_argument("--label", default=LABEL, help="the product repo's blocked label")
        if name == "release":
            s.add_argument("--issue", type=int, help="release this one issue early, as an urgent release (it stays released)")
    args = p.parse_args(argv)
    try:
        {"draw": cmd_draw, "check": cmd_check, "use-reserve": cmd_use_reserve, "hold": cmd_hold, "release": cmd_release}[args.cmd](args)
    except ShortPool as e:
        print("short pool: %s" % e, file=sys.stderr)
        return 2
    except SetupFault as e:
        print("setup fault: %s" % e, file=sys.stderr)
        return SETUP_FAULT
    return 0


if __name__ == "__main__":
    sys.exit(main())
