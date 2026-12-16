#!/usr/bin/env python3
"""The bench's pool of yard's own tickets (docs/design/bench.md, section 4; D-567-1).

  pool_yard.py build   the pool file from yard's store and the repo's history

The same pool.json shape as pool.py, read from yard's store through `yard --json
query` (tickets, events, decisions) and from a clone of the repo, read-only. A ticket
is kept when it was claimed, merged once by a PR no other ticket's merge names, and
its merge commit is one commit on the base branch (a squash merge, so its parent is
the pin). Each ticket kept gets its kind, its tier at its first `claim.done`, its
title and body as they stood then, the rulings posted on it before then, and its
first code review: the head it saw and each finding labelled as bench_review.py does. Each
ticket left out is written with every rule that left it out: eval.md section 4's
(reopened, reverted, named by a later ticket, flake, macOS paths, CI paths, the hand
list) and bench.md's (touched `[models]`, a brief or the review rubric, or the gate's
scripts; an open blocker or a park for an owner answer at its first `claim.done`; a
tier at start that cannot be told; a merge commit that closes another issue, or
another commit on the base branch, or another merged ticket's text, that names the ticket or its PR;
a merged PR other than its own, or one of that PR's commits, that names the ticket).

Merged PRs and their commits come from the hosting service through `gh`, read-only,
and are cached per repo in one file (`--prs-cache`), so a later build reads the file
and does not fetch the history again; `--refetch` fetches it anew.

The hand list is tab-separated `ticket` (the number), `rule`, `why`. Standard
library only.
"""
import argparse
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
KINDS = ("bug", "task", "sweep")
TIERS = ("small", "normal", "deep")
PAGE = 500  # yard query's row limit


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


pool_py = _load("pool")
bench_review = _load("bench_review")


class SetupFault(Exception):
    """The store, the clone or the hosting service cannot be read."""


# --- the hosting service ----------------------------------------------------

# Every merged PR of the repo, 50 a page: its title, body, the issues GitHub records it
# closing (with their repository) and its commits' messages. A PR with more than 100
# commits or 50 closing references is read on, page by page, by PR_MORE.
PRS_QUERY = """
query($owner: String!, $name: String!, $endCursor: String) {
  repository(owner: $owner, name: $name) {
    pullRequests(states: MERGED, first: 50, after: $endCursor, orderBy: {field: CREATED_AT, direction: ASC}) {
      pageInfo { hasNextPage endCursor }
      nodes {
        number title body
        closingIssuesReferences(first: 50) { pageInfo { hasNextPage endCursor } nodes { number repository { nameWithOwner } } }
        commits(first: 100) { pageInfo { hasNextPage endCursor } nodes { commit { message } } }
      }
    }
  }
}
"""

# One PR's later pages of its closing references and commits; a connection already read
# to its end is asked from its last cursor and comes back empty.
PR_MORE = """
query($owner: String!, $name: String!, $number: Int!, $refs: String, $commits: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      closingIssuesReferences(first: 50, after: $refs) { pageInfo { hasNextPage endCursor } nodes { number repository { nameWithOwner } } }
      commits(first: 100, after: $commits) { pageInfo { hasNextPage endCursor } nodes { commit { message } } }
    }
  }
}
"""


def gh_graphql(query, variables, paginate=False):
    """The JSON `gh api graphql` returns: a list of pages when `paginate`."""
    cmd = ["gh", "api", "graphql"] + (["--paginate", "--slurp"] if paginate else []) + ["-f", "query=" + query]
    for k, v in variables.items():
        cmd += ["-F" if isinstance(v, int) else "-f", "%s=%s" % (k, v)]
    run = subprocess.run(cmd, capture_output=True, text=True)
    if run.returncode:
        raise SetupFault("gh could not read the merged PRs: %s" % (run.stderr.strip() or run.stdout.strip()))
    return json.loads(run.stdout or "[]")


def fetch_prs(repo, graphql=gh_graphql):
    """Every merged PR of `repo` as {number, title, body, closes, commits}, from `gh`.
    `closes` holds the numbers of the issues of `repo` itself that the PR closes."""
    owner, name = repo.split("/", 1)
    out = []
    for page in graphql(PRS_QUERY, {"owner": owner, "name": name}, paginate=True):
        for n in page["data"]["repository"]["pullRequests"]["nodes"]:
            refs, commits = n["closingIssuesReferences"], n["commits"]
            ref_nodes, commit_nodes = list(refs["nodes"]), list(commits["nodes"])
            while refs["pageInfo"]["hasNextPage"] or commits["pageInfo"]["hasNextPage"]:
                more = graphql(PR_MORE, {"owner": owner, "name": name, "number": n["number"],
                                         "refs": refs["pageInfo"]["endCursor"], "commits": commits["pageInfo"]["endCursor"]}
                               )["data"]["repository"]["pullRequest"]
                if refs["pageInfo"]["hasNextPage"]:
                    refs = more["closingIssuesReferences"]
                    ref_nodes += refs["nodes"]
                if commits["pageInfo"]["hasNextPage"]:
                    commits = more["commits"]
                    commit_nodes += commits["nodes"]
            out.append({"number": n["number"], "title": n["title"] or "", "body": n["body"] or "",
                        "closes": [r["number"] for r in ref_nodes if r["repository"]["nameWithOwner"].lower() == repo.lower()],
                        "commits": [c["commit"]["message"] for c in commit_nodes]})
    return out


def default_cache(repo):
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return os.path.join(base, "yard-bench", "prs-%s.json" % repo.replace("/", "--"))


def merged_prs(repo, path, fetch=fetch_prs, refetch=False):
    """The repo's merged PRs, read from the cache file at `path` when it holds this
    repo's, else fetched and written there."""
    if not refetch and os.path.exists(path):
        with open(path) as f:
            cached = json.load(f)
        if cached.get("repo") == repo:
            return cached["prs"]
    prs = fetch(repo)
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=os.path.dirname(os.path.abspath(path)), suffix=".tmp")
    with os.fdopen(fd, "w") as f:
        json.dump({"repo": repo, "prs": prs}, f)
    os.replace(tmp, path)
    return prs


def named_by_pr(prs, ticket, pr):
    """The first merged PR other than `pr` that names the ticket: it closes the ticket's
    issue, or its title, body or a commit's message names the ticket or its issue."""
    for o in prs:
        if o["number"] == pr:
            continue
        if ticket["github_issue"] and ticket["github_issue"] in o.get("closes", ()):
            return o["number"]
        texts = [o.get("title") or "", o.get("body") or ""] + list(o.get("commits") or ())
        if any(names_ticket(x, ticket["id"], pr, ticket["github_issue"]) for x in texts):
            return o["number"]
    return None


# --- the store ------------------------------------------------------------


def yard_query(binary):
    """A query function over `yard --json query`: SQL in, (columns, rows, more) out."""

    def query(sql):
        run = subprocess.run([binary, "--json", "query", sql], capture_output=True, text=True)
        try:
            out = json.loads(run.stdout) if run.stdout.strip() else {}
        except ValueError:
            out = {}
        if run.returncode or "error" in out or "rows" not in out:
            raise SetupFault("yard query failed: %s" % (out.get("error") or run.stderr.strip() or run.stdout.strip()))
        return out["columns"], out["rows"], bool(out.get("more"))

    return query


def every(query, select, key, where):
    """Every row of `select ... where`, as dicts, paged by `key` past the row limit."""
    out, last = [], None
    while True:
        cond = where + ("" if last is None else " AND %s > %d" % (key, last))
        cols, rows, more = query("%s WHERE %s ORDER BY %s LIMIT %d" % (select, cond, key, PAGE))
        out += [dict(zip(cols, r)) for r in rows]
        if len(rows) < PAGE and not more:
            return out
        last = out[-1][key]


def read_store(query, repo):
    """The repo's tickets, their events in order, their decisions by ticket id, and
    every finding's text by finding id."""
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        raise SystemExit("--repo %r is not owner/name" % repo)
    tickets = every(query, "SELECT id, github_issue, title, body, kind, tier, labels, branch, created_at FROM tickets", "id", "repo = '%s'" % repo)
    ids = {t["id"] for t in tickets}
    events, decisions = {}, {}
    for e in every(query, "SELECT seq, ticket_id, name, payload, at FROM events", "seq",
                   "ticket_id IN (SELECT id FROM tickets WHERE repo = '%s')" % repo):
        e["payload"] = json.loads(e["payload"]) if isinstance(e["payload"], str) else e["payload"]
        events.setdefault(e["ticket_id"], []).append(e)
    for d in every(query, "SELECT id, ticket_id, n, text, at, after_seq, retracted_at FROM decisions", "id",
                   "ticket_id IN (SELECT id FROM tickets WHERE repo = '%s')" % repo):
        if d["ticket_id"] in ids:
            decisions.setdefault(d["ticket_id"], []).append(d)
    findings = {f["id"]: f["body"] for f in every(query, "SELECT id, body FROM findings", "id",
                "review_id IN (SELECT id FROM reviews WHERE ticket_id IN (SELECT id FROM tickets WHERE repo = '%s'))" % repo)}
    return tickets, events, decisions, findings


def iso(at):
    """A store time (milliseconds, or seconds in an old row) as UTC ISO 8601."""
    secs = at / 1000 if at > 10 ** 11 else at
    return datetime.fromtimestamp(secs, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


# --- one ticket's record ---------------------------------------------------


def first(events, name):
    return next((e for e in events if e["name"] == name), None)


def at_claim(ticket, events, claim):
    """(title, body) as they stood at the first `claim.done`: each later edit undone,
    newest first. Each edit records the text it replaced."""
    title, body = ticket["title"], ticket["body"]
    for e in reversed([e for e in events if e["seq"] > claim["seq"]]):
        p = e["payload"]
        if e["name"] == "ticket.edited":
            title = p.get("title", title) if isinstance(p.get("title"), str) else title
            body = p.get("body", body) if isinstance(p.get("body"), str) else body
        elif e["name"] == "ticket.body_changed" and isinstance(p.get("old"), str):
            body = p["old"]
    return title, body


def tier_at_claim(ticket, events, claim):
    """The tier at the first `claim.done`, or None when the record cannot tell it: a
    `tier.set` after the claim names only the new tier, so the one before is unknown
    unless an earlier `tier.set` named it."""
    sets = [e for e in events if e["name"] == "tier.set"]
    before = [e for e in sets if e["seq"] < claim["seq"]]
    if not any(e["seq"] > claim["seq"] for e in sets):
        return ticket["tier"]
    return before[-1]["payload"].get("tier") if before else None


def owner_park_open(events, claim):
    """Whether a park for an owner answer was open at the first `claim.done`."""
    taker = None
    for e in events:
        if e["seq"] >= claim["seq"]:
            break
        if e["name"] in ("parked", "spend.stopped"):
            taker = e["payload"].get("for") or ""
        elif e["name"] == "park.moved" and taker is not None:
            taker = e["payload"].get("to") or ""
        elif e["name"] in ("unparked", "close.requested"):
            taker = None
    return taker == "owner"


def open_blocker(events, by_ticket, claim):
    """The first blocker of the ticket still open at its first `claim.done`, or None. A
    `ticket.blocked` event names the blocker; the blocker is closed once its own
    `merge.done` came before the claim. An unblock leaves no event, so a ticket
    unblocked by hand before the claim reads as blocked: it is left out, which costs a
    ticket and never leaks one."""
    for e in events:
        if e["name"] == "ticket.blocked" and e["seq"] < claim["seq"]:
            by = e["payload"].get("blocker")
            if not any(m["name"] == "merge.done" and m["seq"] < claim["seq"] for m in by_ticket.get(by, ())):
                return by
    return None


def rulings_split(decisions, claim):
    """(rulings in force at the first `claim.done`, names of those posted after), in
    number order. A decision is placed by `after_seq`, else by its time. A retraction
    stops a decision from its time on: one retracted before the claim was never given
    to the lane and is in neither list; one retracted at or after it was, so it stays."""
    before, after = [], []
    for d in sorted(decisions, key=lambda d: d["n"]):
        early = d["after_seq"] < claim["seq"] if d.get("after_seq") is not None else d["at"] < claim["at"]
        name = "D-%d-%d" % (d["ticket_id"], d["n"])
        if not early:
            after.append(name)
        elif d.get("retracted_at") is None or d["retracted_at"] > claim["at"]:
            before.append({"name": name, "text": d["text"]})
    return before, after


# --- the repo --------------------------------------------------------------


def git(repo_dir, *a):
    run = subprocess.run(["git", "-C", repo_dir, *a], capture_output=True, text=True)
    return run.returncode, run.stdout


def models_sections(text):
    """The `[models]` and `[models.*]` tables of a TOML text, as one string."""
    out, keep = [], False
    for line in text.splitlines():
        m = re.match(r"\s*\[\[?\s*([^\]]+?)\s*\]\]?", line)
        if m:
            keep = m.group(1) == "models" or m.group(1).startswith("models.")
        if keep:
            out.append(line.rstrip())
    return "\n".join(out)


def touches_models(repo_dir, commit, paths):
    for p in paths:
        if not p.endswith(".toml"):
            continue
        old = git(repo_dir, "show", "%s^:%s" % (commit, p))
        new = git(repo_dir, "show", "%s:%s" % (commit, p))
        if models_sections(old[1] if old[0] == 0 else "") != models_sections(new[1] if new[0] == 0 else ""):
            return True
    return False


def names_ticket(text, tid, pr, issue=None):
    rx = r"(?<![\w-])t-%d\b" % tid
    if pr is not None:
        rx += r"|(?:(?<![\w/.-])#|/pull/|\bPR\s*#?)%d\b" % pr
    if issue:
        rx += r"|(?<![\w/.-])#%d\b" % issue
    return bool(re.search(rx, text or "", re.I))


CLOSES = re.compile(r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s*:?\s+(?:#(\d+)|t-(\d+))", re.I)


def commit_messages(repo_dir, branch):
    """Every commit of the base branch as (sha, message)."""
    out = git(repo_dir, "log", branch, "--format=%H%x1f%B%x1e")[1]
    return [tuple(r.strip("\n").split("\x1f", 1)) for r in out.split("\x1e") if r.strip()]


def closes_other(message, ticket):
    """Whether a merge commit's message closes an issue or ticket other than this one."""
    for issue, tid in CLOSES.findall(message):
        if (tid and int(tid) != ticket["id"]) or (issue and int(issue) != ticket["github_issue"]):
            return True
    return False


# --- the pool ----------------------------------------------------------------


def first_review(events, findings):
    """The first code review, as a `review` suite's draw reads it (bench.md, section 4):
    the head it saw and each finding it filed with its text and label. None when the
    ticket had no code review."""
    rv = bench_review.first_review(events)
    if rv is None:
        return None
    label = bench_review.labels(events)
    return {"head": rv.get("commit"), "findings": [{"id": f, "label": label[f], "body": findings.get(f, "")} for f in rv.get("findings", [])]}


def build(query, repo, repo_dir, branch, cfg, hand=(), merged_by_host=()):
    """The pool. `merged_by_host` is the repo's merged PRs as merged_prs gives them."""
    if git(repo_dir, "rev-parse", "--git-dir")[0]:
        raise SetupFault("--repo-dir %s is not a git clone" % repo_dir)
    if git(repo_dir, "rev-parse", "--verify", "-q", branch + "^{commit}")[0]:
        raise SetupFault("--branch %s is not a commit of %s" % (branch, repo_dir))
    signals = cfg["pool"]["signals"]
    bench = cfg["bench"]["signals"]
    tickets, events, decisions, findings = read_store(query, repo)
    commits = commit_messages(repo_dir, branch)
    messages = dict(commits)
    merged = {i for i, ev in events.items() if any(e["name"] == "merge.done" for e in ev)}
    prs = {}
    for t in tickets:
        for e in events.get(t["id"], []):
            if e["name"] == "merge.done":
                prs.setdefault(e["payload"].get("pr"), set()).add(t["id"])
    hand_rules = {}
    for r in hand:
        hand_rules.setdefault(int(r["issue"]), []).append({"rule": r["rule"], "why": r["why"]})
    kept, left = [], []
    for t in tickets:
        ev = events.get(t["id"], [])
        why = []

        def out(rule, text):
            why.append({"rule": rule, "why": text})

        claim, merges = first(ev, "claim.done"), [e for e in ev if e["name"] == "merge.done"]
        if not merges:
            continue  # never merged: not a candidate, so not listed
        if not claim or len(merges) != 1:
            out("merged", "it was merged more than once" if claim else "it has no claim.done")
            left.append({"issue": t["id"], "title": t["title"], "rules": why})
            continue
        pr, commit = merges[0]["payload"].get("pr"), str(merges[0]["payload"].get("commit") or "")
        if len(prs.get(pr, ())) > 1:
            out("shared", "its PR #%s also merged another ticket" % pr)
        if len(prs.get(pr, ())) <= 1:
            if closes_other(messages.get(commit, ""), t):
                out("shared", "its merge commit also closes another issue or ticket")
            if any(sha != commit and names_ticket(m, t["id"], pr, t["github_issue"]) for sha, m in commits):
                out("shared", "another commit on %s names it or its PR" % branch)
            # A PR's body is written from its ticket's text, so a merged ticket's text that
            # names this one stands for a PR's description that does (descriptions.md, 4).
            if any(o["id"] != t["id"] and o["id"] in merged and names_ticket("%s\n%s" % (o["title"], o["body"]), t["id"], pr, t["github_issue"]) for o in tickets):
                out("shared", "another merged ticket's text names it or its PR")
        other = named_by_pr(merged_by_host, t, pr)
        if other is not None:
            out("named_by_pr", "%s: PR #%d" % (bench["named_by_pr"]["why"], other))
        if t["kind"] not in KINDS:
            out("kind", "its kind %r is not one of %s" % (t["kind"], ", ".join(KINDS)))
        parents = git(repo_dir, "rev-list", "--parents", "-n", "1", commit)
        pin = None
        if not re.fullmatch(r"[0-9a-f]{40}", commit) or parents[0]:
            out("not_found", "its merge commit is not in the clone")
        elif len(parents[1].split()) != 2:
            out("not_squash", "its merge commit has %d parents" % (len(parents[1].split()) - 1))
        elif git(repo_dir, "merge-base", "--is-ancestor", commit, branch)[0]:
            out("not_on_base", "its merge commit is not on %s" % branch)
        else:
            pin = parents[1].split()[1]
        if any(e["name"] in ("ticket.reopened", "issue.reopened") for e in ev):
            out("reopened", signals["reopened"]["why"])
        title, body = at_claim(t, ev, claim)
        if re.search(signals["flake"]["title"], title) or (t["branch"] or "").startswith(signals["flake"]["branch_prefix"]):
            out("flake", signals["flake"]["why"])
        if open_blocker(ev, events, claim) is not None:
            out("blocked", bench["blocked"]["why"])
        if owner_park_open(ev, claim):
            out("owner_park", bench["owner_park"]["why"])
        tier = tier_at_claim(t, ev, claim)
        if tier not in TIERS:
            out("tier_unknown", bench["tier_unknown"]["why"])
        if pin:
            paths = git(repo_dir, "diff-tree", "--no-commit-id", "--name-only", "-r", commit)[1].split("\n")
            paths = [p for p in paths if p]
            for rule in ("macos", "ci"):
                if any(re.search(rx, p) for rx in signals[rule]["paths"] for p in paths):
                    out(rule, signals[rule]["why"])
            if any(re.search(rx, p) for rx in bench["gate"]["paths"] for p in paths):
                out("gate", bench["gate"]["why"])
            if any(re.search(rx, p) for rx in bench["brief"]["paths"] for p in paths):
                out("brief", bench["brief"]["why"])
            if touches_models(repo_dir, commit, paths):
                out("models", bench["models"]["why"])
            if git(repo_dir, "log", branch, "--format=%H", "--grep", "This reverts commit " + commit)[1].strip():
                out("reverted", signals["reverted"]["why"])
        merged_at = merges[0]["at"]
        if any(o["id"] != t["id"] and o["created_at"] > merged_at and (names_ticket(o["body"], t["id"], pr) or names_ticket(o["title"], t["id"], pr)) for o in tickets):
            out("corrected", signals["corrected"]["why"])
        why += hand_rules.get(t["id"], [])
        if why:
            left.append({"issue": t["id"], "title": t["title"], "rules": why})
            continue
        before, late = rulings_split(decisions.get(t["id"], []), claim)
        kept.append({
            "number": t["id"], "title": t["title"], "closed": iso(merged_at), "started": iso(claim["at"]),
            "pin": pin, "kind": t["kind"], "tier": tier, "fix": pr, "merge_commit": commit,
            "branch": (claim["payload"].get("worktree") or {}).get("branch") or t["branch"] or "",
            "title_at_start": title, "body_at_start": body, "rulings": before, "late_rulings": late,
            "review": first_review(ev, findings),
        })
    return {"source": "yard", "repo": repo, "branch": branch, "issues": kept, "left_out": left}


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--config", default=os.path.join(HERE, "config"))
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("--repo", required=True, help="the repo's owner/name, as yard's store names it")
    b.add_argument("--repo-dir", required=True, help="a full clone of the repo")
    b.add_argument("--out", required=True)
    b.add_argument("--branch", default="main", help="the base branch, as the clone names it")
    b.add_argument("--yard", default="yard", help="the yard binary")
    b.add_argument("--left-out", help="the hand list: tab-separated ticket, rule, why")
    b.add_argument("--prs-cache", help="the file that caches the repo's merged PRs (default under ~/.cache/yard-bench)")
    b.add_argument("--refetch", action="store_true", help="fetch the merged PRs again, not from the cache")
    args = p.parse_args(argv)
    with open(args.config) as f:
        cfg = json.load(f)
    hand = pool_py.read_tsv(args.left_out, ("issue", "rule", "why")) if args.left_out else ()
    try:
        if not re.fullmatch(r"[\w.-]+/[\w.-]+", args.repo):
            raise SystemExit("--repo %r is not owner/name" % args.repo)
        prs = merged_prs(args.repo, args.prs_cache or default_cache(args.repo), refetch=args.refetch)
        out = build(yard_query(args.yard), args.repo, args.repo_dir, args.branch, cfg, hand, prs)
    except SetupFault as e:
        print("setup fault: %s" % e, file=sys.stderr)
        return 3
    with open(args.out, "w") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
    for e in out["left_out"]:
        print("t-%d left out: %s" % (e["issue"], "; ".join("%s (%s)" % (r["why"], r["rule"]) for r in e["rules"])))
    print("kept %d, left out %d" % (len(out["issues"]), len(out["left_out"])))
    return 0


if __name__ == "__main__":
    sys.exit(main())
