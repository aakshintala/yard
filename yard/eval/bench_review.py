#!/usr/bin/env python3
"""A review suite's known findings (docs/design/bench.md, section 4; D-569-1).

labels(events) reads one ticket's events, in order, as pool_yard.read_store gives
them, and labels each finding of its first code review:

  Real     a `fixed` claim that a verify closed, on a round whose commit changed code
  False    a `not_a_defect` claim that a verify closed
  Unknown  anything else: a `fixed` claim on an unchanged head, `cannot`, a finding
           still open, and any fix record from before forms (no `claims`)

The rest is the review branch of `yard bench run` (section 5; D-569-2): placing each
throwaway ticket at its review, reading the review an instance recorded, the blind
strip the judges read, and section 6's measures under eval.md section 7's rule C.

  bench_review.py score <results/run dir>   write recall, false and new findings into
                                            each <diff>.<configuration>.json from the
                                            judges' judges/<diff>.json

Standard library only.
"""
import argparse
import json
import os
import random
import re
import sqlite3
import sys
import tempfile

REAL, FALSE, UNKNOWN = "Real", "False", "Unknown"
# Said to the instance: why the ticket's first job stops, and the ruling its placement cites.
STOP_WHY = "bench review run: the ticket starts at its review, not its build"
PLACE_RULING = ("bench review run (bench.md, section 5; D-569-2): the ticket's branch holds the "
                "frozen head a first review saw; it starts at the code review, with no PR and no merge")


def first_review(events):
    """The first code review's `review.done` payload, or None."""
    for e in events:
        p = e["payload"]
        if e["name"] == "review.done" and p.get("kind", "code") == "code":
            return p
    return None


def labels(events):
    """{finding id: label} for the first code review's findings; {} with no review."""
    first = first_review(events)
    if first is None:
        return {}
    out = {f: UNKNOWN for f in first.get("findings", [])}
    settled = set()
    head = None
    sent = {}  # finding -> (claim word, whether its fix changed code), since the last verify
    for e in events:
        p = e["payload"] if isinstance(e["payload"], dict) else {}
        if e["name"] == "fix.done":
            changed = head is not None and p.get("commit") != head
            for f, text in p.get("claims", []):
                if f in out:
                    sent[f] = (text.split(":", 1)[0].strip(), changed)
        elif e["name"] == "verify.done":
            open_ = set(p.get("open", []))
            for f, (word, changed) in sent.items():
                if f in settled or f in open_:
                    continue
                settled.add(f)
                if word == "fixed" and changed:
                    out[f] = REAL
                elif word == "not_a_defect":
                    out[f] = FALSE
            sent = {}
        # Any record with a commit names the branch's head at that point: a fix that
        # changed no file records the head before it, so the same commit means no change.
        if isinstance(p.get("commit"), str):
            head = p["commit"]
    return out


# --- the review run (bench.md, section 5) ------------------------------------


def push(git, clone, repo, commit, branch, git_base="https://github.com/"):
    """Pushes one commit of the clone as a branch of the mirror, and nothing else: fetched
    by id into an empty repository, as mirror.fill pushes a pin. git is mirror.git."""
    url = "%s%s.git" % (git_base, repo)
    with tempfile.TemporaryDirectory() as tmp:
        git(tmp, "init", "-q")
        git(tmp, "fetch", "-q", "--no-tags", os.path.abspath(clone) if os.path.isdir(clone) else clone, commit)
        git(tmp, "push", "-q", url, "%s:refs/heads/%s" % (commit, branch))


def _read(db, sql, args=()):
    try:
        con = sqlite3.connect("file:%s?mode=ro" % db, uri=True)
        try:
            return con.execute(sql, args).fetchall()
        finally:
            con.close()
    except sqlite3.Error:
        return []


def next_ticket(db):
    """The id the instance gives the next ticket it files: the run files every one. The
    store's ids never go back, so a sequence moved on by start_ids counts as well."""
    top = _read(db, "SELECT max(id) FROM tickets")
    seq = _read(db, "SELECT seq FROM sqlite_sequence WHERE name = 'tickets'")
    return max([0] + [r[0] or 0 for r in top + seq]) + 1


TICKET_BRANCH = re.compile(r"refs/heads/yard/t-(\d+)")


def ticket_branch_ids(refs):
    """The ticket ids whose branch `yard/t-<n>` a mirror holds, from its refs."""
    return {int(m.group(1)) for m in map(TICKET_BRANCH.fullmatch, refs) if m}


def start_ids(db, after):
    """Moves the instance's next ticket id past `after`, never back. A reused mirror keeps
    earlier runs' ticket branches, and a fresh instance starts its ids at 1, so the run
    starts them past every branch the mirror holds rather than push onto one (D-569-2).
    yardd does not change: the store's ids come from its sequence, which only grows."""
    con = sqlite3.connect(db, timeout=30)
    try:
        with con:
            if not con.execute("SELECT 1 FROM sqlite_sequence WHERE name = 'tickets'").fetchall():
                con.execute("INSERT INTO sqlite_sequence (name, seq) VALUES ('tickets', 0)")
            con.execute("UPDATE sqlite_sequence SET seq = max(seq, ?, (SELECT coalesce(max(id), 0) FROM tickets)) WHERE name = 'tickets'", (after,))
    finally:
        con.close()


def review_of(db, ticket_id):
    """The first code review the instance recorded for the ticket: {commit, findings:
    [{id, body}], cost_usd}, or None before it."""
    for (payload,) in _read(db, "SELECT payload FROM events WHERE ticket_id = ? AND name = 'review.done' ORDER BY seq", (ticket_id,)):
        p = json.loads(payload)
        if p.get("kind", "code") != "code":
            continue
        ids = [int(f) for f in p.get("findings", [])]
        bodies = dict(_read(db, "SELECT id, body FROM findings WHERE id IN (%s)" % ",".join("?" * len(ids)), ids)) if ids else {}
        cost = _read(db, "SELECT cost_usd FROM jobs WHERE id = ?", (p.get("job"),))
        return {"commit": p.get("commit"), "findings": [{"id": f, "body": bodies.get(f, "")} for f in ids],
                "cost_usd": float(cost[0][0] or 0) if cost else 0.0}
    return None


def advance(world, inst, cur, shown):
    """One pass of a review ticket's placement; True once its review is recorded. Filed,
    the ticket is claimed onto the frozen head and its first job starts: it is stopped,
    which parks it. Unparking starts nothing only while the ticket cannot be dispatched,
    so the ticket is marked `run` first (parks.md, "Tickets no lane works": no pass or job
    starts, whatever its parks), unparked with a ruling, which is the decision `yard ticket
    place` needs, placed at code_review, and only then released. No build job can start
    between the unpark and the placement. pipeline.md's normal review step then runs;
    nothing else of yardd changes. Each command's progress is kept in cur["placing"], so a
    pass that fails part-way continues where it stopped."""
    t, d, config = "t-%d" % cur["id"], inst["dir"], inst["config"]
    step = cur.setdefault("placing", "filed")
    if step == "filed":
        try:
            world.inst(d, config, "lane", "stop", t, "--why", STOP_WHY)
        except RuntimeError:
            return False  # not claimed yet: no live claim to stop
        cur["placing"] = step = "stopping"
        return False
    if step == "stopping":
        if ((shown or {}).get("waiting") or {}).get("reason") != "stopped":
            return False
        step = "unparkable"
    if step == "unparkable":
        world.inst(d, config, "ticket", "mark", t, "run")
        cur["placing"] = step = "held"
    if step == "held":
        out = world.inst(d, config, "unpark", t, "--ruling", PLACE_RULING)
        cur["decision"] = "D-%d-%d" % (cur["id"], out["n"])
        cur["placing"] = step = "unparked"
    if step == "unparked":
        world.inst(d, config, "ticket", "place", t, "code_review", "--decision", cur["decision"])
        cur["placing"] = step = "placed_held"
    if step == "placed_held":
        world.inst(d, config, "ticket", "mark", t, "run", "--clear")
        cur["placing"] = "placed"
        return False
    got = world.review_of(os.path.join(d, inst["db"]), cur["id"])
    if got is None:
        return False
    cur["review"] = got
    return True


def blind(seed, ticket, known, ran):
    """The judges' strip for one diff and the key to it, apart. The strip lists every
    configuration's findings, shuffled by the suite's seed, under ids that name no
    configuration, and the known findings without their labels. ran: [{configuration,
    review}]. Returns (strip, key): key maps each strip id to its configuration and finding."""
    rows = [(r["configuration"], f) for r in ran for f in r["review"]["findings"]]
    random.Random("%s:%s" % (seed, ticket)).shuffle(rows)
    strip = {"ticket": ticket, "known": [{"id": k["id"], "body": k["body"]} for k in known], "findings": []}
    key = {}
    for i, (conf, f) in enumerate(rows, 1):
        strip["findings"].append({"id": "f%d" % i, "body": f["body"]})
        key["f%d" % i] = {"configuration": conf, "finding": f["id"]}
    return strip, key


def verdict(judged):
    """Rule C (eval.md section 7): what both judges give counts, a match or no match; a
    split counts as the ruling role rules it, blind, and is None until it has."""
    a, b = judged.get("a"), judged.get("b")
    if a is not None and a == b:
        return a
    return judged.get("ruling")


def score(known, key, judges, conf):
    """Section 6's measures of one configuration on one diff. judges: {strip id: {a, b,
    ruling}}, each a {match: known id or null, defect: bool}. Unknown known findings
    count in neither recall nor false findings."""
    label = {k["id"]: k["label"] for k in known}
    mine = sorted(f for f, k in key.items() if k["configuration"] == conf)
    got = {f: verdict(judges.get(f, {})) for f in mine}
    pending = [f for f, v in got.items() if v is None]
    if pending:
        return {"pending": pending}
    real = {k for k, lab in label.items() if lab == REAL}
    found = {v["match"] for v in got.values() if v["match"] in real}
    false = [f for f, v in got.items() if (v["match"] is not None and label.get(v["match"]) == FALSE) or (v["match"] is None and not v["defect"])]
    new = [f for f, v in got.items() if v["match"] is None and v["defect"]]
    return {"recall": {"found": len(found), "of": len(real)}, "false_findings": len(false), "new_findings": new}


def measures(cur, known):
    """A diff and configuration's measures at the run's end, before the judges."""
    counts = {lab: sum(1 for k in known if k["label"] == lab) for lab in (REAL, FALSE, UNKNOWN)}
    rv = cur["review"]
    return {"ticket": cur["ticket"], "configuration": cur["configuration"], "head": cur["head"],
            "reviewed": rv["commit"], "head_moved": rv["commit"] != cur["head"], "filed": len(rv["findings"]),
            "cost_usd": rv["cost_usd"], "known": counts, "unknown": counts[UNKNOWN], "judged": None}


def moved(r):
    """Whether a review saw another commit than the frozen head."""
    return r["review"]["commit"] != r["head"]


def write_review_results(results, seed, tasks, ran, write):
    """The blind strip, its key and each diff and configuration's measures, through
    `write(path, value)`: bench_run's scanned write. ran holds every completed review,
    one that saw another commit than the frozen head included: its measures are written
    (with head_moved), but it is left out of the strip, since its findings are on another
    diff than the known ones."""
    for d in ("blind", "key"):
        os.makedirs(os.path.join(results, d), exist_ok=True)
    for ticket, t in sorted(tasks.items()):
        mine = [r for r in ran if r["ticket"] == ticket and "review" in r]
        if not mine:
            continue
        judged = [r for r in mine if not moved(r)]
        if judged:
            strip, key = blind(seed, ticket, t["findings"], judged)
            write(os.path.join(results, "blind", ticket + ".json"), strip)
            write(os.path.join(results, "key", ticket + ".json"), key)
        for r in mine:
            write(os.path.join(results, "%s.%s.json" % (ticket, r["configuration"])), measures(r, t["findings"]))


def cmd_score(results, write):
    """Reads judges/<diff>.json and writes each configuration's measures with them. A
    configuration is found from its measures file, not from the key: one that filed nothing
    has no finding in the key and is scored all the same."""
    with open(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(results))), "draw.json")) as f:
        known = {p["ticket"]: p["findings"] for p in json.load(f)["picks"]}
    pending = 0
    for name in sorted(os.listdir(results)):
        path = os.path.join(results, name)
        if not name.endswith(".json") or name == "run.json":
            continue
        with open(path) as f:
            m = json.load(f)
        if not isinstance(m, dict) or "configuration" not in m or "known" not in m or m.get("head_moved"):
            continue
        ticket = m["ticket"]
        try:
            with open(os.path.join(results, "key", ticket + ".json")) as f:
                key = json.load(f)
        except OSError:
            key = {}
        try:
            with open(os.path.join(results, "judges", ticket + ".json")) as f:
                judges = json.load(f)
        except OSError:
            judges = {}
        m["judged"] = score(known[ticket], key, judges, m["configuration"])
        pending += "pending" in m["judged"]
        write(path, m)
    return pending


def main(argv=None):
    p = argparse.ArgumentParser(prog="bench_review.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("score")
    s.add_argument("results", help="bench/<suite>/results/<run>")
    args = p.parse_args(argv)
    import importlib.util

    spec = importlib.util.spec_from_file_location("bench_run", os.path.join(os.path.dirname(os.path.abspath(__file__)), "bench_run.py"))
    bench_run = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bench_run)

    patterns = bench_run.bench_scan.listed()
    pending = cmd_score(args.results, lambda path, value: bench_run.write_scanned(path, value, patterns))
    if pending:
        print("%d measures wait on a ruling for a split" % pending, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
