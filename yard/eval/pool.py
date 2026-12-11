#!/usr/bin/env python3
"""The eval's closed pool (docs/design/eval.md, section 4 and ticket E7).

  pool.py build   the pool file from the product repo's issues closed as completed after a cutoff

An issue is kept only when exactly one merged pull request closes it, that pull
request closes no other issue and came from a lane of the old tools (its head branch
is the lanes file's branch for the issue), and no other merged pull request names
it. The left-out signals of `eval/config` and the hand list then remove more. Each
issue kept gets its pin (the parent of its fix's squash commit), its size from the
merged diff and needs-plan from its labels when its lane started; each issue left
out is written with every rule that left it out.

The lanes file is tab-separated `issue`, `branch`, `started` (UTC, ISO 8601), written
by the role that runs the eval from the old tools' journals (D-374-1). The hand list
is tab-separated `issue`, `rule`, `why`. Standard library only. Talks to GitHub
through `gh`, read-only.
"""
import argparse
import json
import os
import re
import subprocess
import sys
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
TYPE_LABELS = ("bug", "test-only", "enhancement")

# One query per issue: what GitHub records as closing it, each closing pull request's
# own closing references, and the body's edit history. `diff` of a UserContentEdit is
# the whole body as it stood after that edit, and the oldest edit is the body as filed
# (read from live issues: the newest edit's `diff` equals the issue's body, the oldest
# edit is stamped with the creation time). Each connection says whether it holds every
# node; a history cut short is not read (`hasNextPage`).
QUERY = """
query($owner: String!, $name: String!, $n: Int!) {
  repository(owner: $owner, name: $name) {
    issue(number: $n) {
      lastEditedAt
      userContentEdits(first: 100) { pageInfo { hasNextPage } nodes { editedAt deletedAt diff } }
      closedByPullRequestsReferences(first: 20, includeClosedPrs: true) {
        pageInfo { hasNextPage }
        nodes { number merged closingIssuesReferences(first: 20) { pageInfo { hasNextPage } nodes { number } } }
      }
    }
  }
}
"""


def load_config(path):
    with open(path) as f:
        return json.load(f)


def gh(*args):
    run = subprocess.run(["gh", *args], capture_output=True, text=True)
    if run.returncode:
        raise RuntimeError("gh %s: %s" % (" ".join(args[:3]), run.stderr.strip() or run.stdout.strip()))
    return json.loads(run.stdout) if run.stdout.strip() else None


def pages(path):
    """Every item of a paginated REST list."""
    return [x for page in gh("api", "--paginate", "--slurp", path) or [] for x in page]


def when(s):
    """A UTC time from ISO 8601, with or without a `Z`."""
    t = datetime.fromisoformat(s.strip().replace("Z", "+00:00"))
    return (t if t.tzinfo else t.replace(tzinfo=timezone.utc)).astimezone(timezone.utc)


def read_tsv(path, fields):
    """Rows of a tab-separated file as dicts; a first line naming the fields, blank lines
    and `#` lines are skipped."""
    rows = []
    with open(path) as f:
        for k, line in enumerate(f, 1):
            line = line.rstrip("\n")
            if not line.strip() or line.startswith("#"):
                continue
            cells = line.split("\t")
            if k == 1 and cells[0] == fields[0]:
                continue
            if len(cells) < len(fields) or not cells[0].strip().isdigit():
                raise SystemExit("%s:%d: want %s, tab-separated" % (path, k, ", ".join(fields)))
            rows.append(dict(zip(fields, (c.strip() for c in cells))))
    return rows


def load_lanes(path):
    """{issue: {"branch", "started"}} from the lanes file, one line per issue."""
    lanes = {}
    for r in read_tsv(path, ("issue", "branch", "started")):
        n = int(r["issue"])
        if n in lanes:
            raise SystemExit("%s: issue %d is listed twice; give its earliest start only" % (path, n))
        lanes[n] = {"branch": r["branch"], "started": when(r["started"])}
    return lanes


def load_hand(path):
    """{issue: [(rule, why)]} from the triage role's hand list."""
    hand = {}
    for r in read_tsv(path, ("issue", "rule", "why")):
        hand.setdefault(int(r["issue"]), []).append((r["rule"], r.get("why", "")))
    return hand


def reverts_commit(message, sha):
    """Whether a commit message says it reverts commit `sha` (git's "This reverts commit <id>")."""
    return any(sha.startswith(m.lower()) for m in re.findall(r"(?i)\breverts? commit ([0-9a-f]{7,40})", message))


def names(text, n):
    """Whether text names issue or pull request n: `#n`, `owner/name#n`, or a link to it."""
    return bool(re.search(r"(?<![\w&])#%d\b|\w/[\w.-]+#%d\b|/(?:issues|pull)/%d\b" % (n, n, n), text or ""))


def labels_at(events, t):
    """The issue's label names at time t, replayed from its labeled and unlabeled events."""
    have = set()
    for e in sorted((e for e in events if e.get("event") in ("labeled", "unlabeled")), key=lambda e: e["created_at"]):
        if when(e["created_at"]) > t:
            break
        (have.add if e["event"] == "labeled" else have.discard)(e["label"]["name"])
    return have


def at_start(issue, timeline, edits, started):
    """(title, body) as they stood at `started`, or None when the body's edit history
    does not hold it. The title is read back through the renames after `started`."""
    renames = sorted((e for e in timeline if e.get("event") == "renamed" and when(e["created_at"]) > started), key=lambda e: e["created_at"])
    title = renames[0]["rename"]["from"] if renames else issue["title"]
    last = edits.get("lastEditedAt")
    if not last or when(last) <= started:
        return title, issue.get("body") or ""
    if edits["userContentEdits"]["pageInfo"]["hasNextPage"]:
        return None
    before = [e for e in edits.get("userContentEdits", {}).get("nodes", []) if e.get("editedAt") and when(e["editedAt"]) <= started]
    if not before:
        return None
    e = max(before, key=lambda e: when(e["editedAt"]))
    if e.get("deletedAt") or e.get("diff") is None:
        return None
    return title, e["diff"]


def issue_type(labels):
    """`bug`, `test-only` or `enhancement` from the issue's labels; `other` for none or more
    than one (D-374-1)."""
    have = [t for t in TYPE_LABELS if t in labels]
    return have[0] if len(have) == 1 else "other"


def matches(path, patterns):
    return any(re.search(p, path) for p in patterns)


class Repo:
    """What the pool reads of the product repo, each list fetched once."""

    def __init__(self, product, branch, cutoff):
        self.product, self.branch = product, branch
        self.owner, self.name = product.split("/")
        since = "%sT00:00:00Z" % cutoff
        # Issues changed since the cutoff: the closed ones the pool draws from, and the
        # later ones that may correct a fix.
        self.issues = [i for i in pages("repos/%s/issues?state=all&since=%s&per_page=100" % (product, since)) if "pull_request" not in i]
        self.pulls = [p for p in pages("repos/%s/pulls?state=closed&per_page=100" % product) if p.get("merged_at")]
        self.commits = pages("repos/%s/commits?sha=%s&since=%s&per_page=100" % (product, branch, since))

    def graph(self, n):
        got = gh("api", "graphql", "-f", "query=" + QUERY, "-F", "owner=" + self.owner, "-F", "name=" + self.name, "-F", "n=%d" % n)
        return got["data"]["repository"]["issue"]

    def timeline(self, n):
        return pages("repos/%s/issues/%d/timeline?per_page=100" % (self.product, n))

    def pull(self, n):
        return gh("api", "repos/%s/pulls/%d" % (self.product, n))

    def files(self, n):
        return [f["filename"] for f in pages("repos/%s/pulls/%d/files?per_page=100" % (self.product, n))]

    def commit(self, sha):
        return gh("api", "repos/%s/commits/%s" % (self.product, sha))


def judge(repo, cfg, issue, lane, hand):
    """(entry for the pool or None, the rules that left it out as [{"rule", "why"}])."""
    n, sig = issue["number"], cfg["signals"]
    out = []

    def leave(rule, why):
        out.append({"rule": rule, "why": why})

    g = repo.graph(n)
    timeline = repo.timeline(n)
    closers = [p for p in g["closedByPullRequestsReferences"]["nodes"] if p["merged"]]
    fix = pr = commit = None
    if g["closedByPullRequestsReferences"]["pageInfo"]["hasNextPage"]:
        leave("incomplete history", "more than %d pull requests reference it, so the one that closed it cannot be told" % len(g["closedByPullRequestsReferences"]["nodes"]))
    elif len(closers) != 1:
        leave("one fix", "closed by %d merged pull requests%s" % (len(closers), (": " + ", ".join("#%d" % p["number"] for p in closers)) if closers else ""))
    else:
        fix = closers[0]
        others = sorted({c["number"] for c in fix["closingIssuesReferences"]["nodes"]} - {n})
        if fix["closingIssuesReferences"]["pageInfo"]["hasNextPage"]:
            leave("incomplete history", "its fix #%d closes more issues than were read" % fix["number"])
        elif others:
            leave("one fix", "its fix #%d also closes %s" % (fix["number"], ", ".join("#%d" % o for o in others)))
    named = sorted(
        {e["source"]["issue"]["number"] for e in timeline if e.get("event") == "cross-referenced" and (e.get("source", {}).get("issue", {}).get("pull_request") or {}).get("merged_at")}
        - {p["number"] for p in closers}
    )
    if named:
        leave("named elsewhere", "merged pull requests %s also name it" % ", ".join("#%d" % k for k in named))
    if lane is None:
        leave("work started", "work-started time cannot be told: no lane record")
    if fix:
        pr = repo.pull(fix["number"])
        if lane is not None and pr["head"]["ref"] != lane["branch"]:
            leave("from a lane", "its fix #%d came from %s, not the lane's branch %s" % (fix["number"], pr["head"]["ref"], lane["branch"]))
        # The pin is the parent of the fix's commit, so the fix must be one squash commit:
        # a single parent whose additions, deletions and changed files equal the pull
        # request's own. A merge commit has two parents; a rebase merge reports its last
        # commit, whose parent already holds the earlier ones.
        commit = repo.commit(pr["merge_commit_sha"])
        whole = (commit["stats"]["additions"], commit["stats"]["deletions"], sorted(f["filename"] for f in commit.get("files", []))) == (pr["additions"], pr["deletions"], sorted(repo.files(pr["number"])))
        if len(commit["parents"]) != 1 or not whole:
            leave("fix shape", "its fix #%d is not one squash commit (%s)" % (fix["number"], "a merge commit with %d parents" % len(commit["parents"]) if len(commit["parents"]) != 1 else "the merged commit holds %d commits' diff only in part: a rebase merge" % pr["commits"] if pr["commits"] > 1 else "the merged commit does not hold the pull request's whole diff"))
    started = lane["started"] if lane else None
    labels = labels_at(timeline, started) if started else set()
    if started:
        held = sorted(labels & set(sig["blocked"]["labels"]))
        if held:
            leave("blocked", "%s: it carried %s when its lane started" % (sig["blocked"]["why"], ", ".join(held)))
    if any(e.get("event") == "reopened" for e in timeline):
        leave("reopened", sig["reopened"]["why"])
    title_flake = re.search(sig["flake"]["title"], issue["title"])
    if title_flake or (lane and lane["branch"].startswith(sig["flake"]["branch_prefix"])):
        leave("flake", "%s: %s" % (sig["flake"]["why"], "its title says %r" % title_flake.group(0) if title_flake else "its branch is %s" % lane["branch"]))
    if pr:
        files = repo.files(pr["number"])
        for rule in ("macos", "ci"):
            hit = [f for f in files if matches(f, sig[rule]["paths"])]
            if hit:
                leave(rule, "%s: %s" % (sig[rule]["why"], ", ".join(hit[:3])))
        merged, sha = when(pr["merged_at"]), pr["merge_commit_sha"]
        reverts = [c["sha"][:12] for c in repo.commits if when(c["commit"]["committer"]["date"]) > merged and reverts_commit(c["commit"]["message"], sha)]
        reverts += ["#%d" % p["number"] for p in repo.pulls if p["number"] != pr["number"] and when(p["merged_at"]) > merged and p["title"].startswith("Revert") and (names(p["title"], pr["number"]) or names(p.get("body"), pr["number"]))]
        if reverts:
            leave("reverted", "%s by %s" % (sig["reverted"]["why"], ", ".join(reverts)))
        later = [i["number"] for i in repo.issues if when(i["created_at"]) > merged and (names(i.get("body"), pr["number"]) or names(i.get("body"), n))]
        if later:
            leave("corrected", "%s: %s" % (sig["corrected"]["why"], ", ".join("#%d" % k for k in later)))
    text = at_start(issue, timeline, g, started) if started else None
    if started and text is None:
        leave("frozen text", "the title and body at work start cannot be read from the edit history")
    for rule, why in hand.get(n, []):
        leave("by hand: " + rule, why)
    if out:
        return None, out
    lines = pr["additions"] + pr["deletions"]
    plan = cfg["needs_plan_label"] in labels
    size = "needs-plan" if plan else "small" if lines <= 100 and pr["changed_files"] <= 3 else "medium"
    entry = {
        "number": n,
        "title": issue["title"],
        "closed": issue["closed_at"],
        "started": lane["started"].strftime("%Y-%m-%dT%H:%M:%SZ"),
        "branch": lane["branch"],
        "fix": pr["number"],
        "pin": commit["parents"][0]["sha"],
        "lines": lines,
        "files": pr["changed_files"],
        "needs_plan": plan,
        "size": size,
        "type": issue_type({l["name"] for l in issue.get("labels", [])}),
        "user_visible": None,
        "title_at_start": text[0],
        "body_at_start": text[1],
    }
    return entry, out


def build(product, branch, cutoff, lanes, hand, cfg):
    repo = Repo(product, branch, cutoff)
    closed = sorted(
        (i for i in repo.issues if i.get("state") == "closed" and i.get("state_reason") == "completed" and i.get("closed_at") and i["closed_at"][:10] > cutoff),
        key=lambda i: i["number"],
    )
    kept, left = [], []
    for i in closed:
        entry, why = judge(repo, cfg, i, lanes.get(i["number"]), hand)
        if entry:
            kept.append(entry)
        else:
            left.append({"issue": i["number"], "title": i["title"], "rules": why})
    return {"product": product, "branch": branch, "cutoff": cutoff, "issues": kept, "left_out": left}


def cmd_build(cfg, args):
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", args.cutoff):
        raise SystemExit("--cutoff is a date, YYYY-MM-DD")
    pc = cfg["pool"]
    out = build(args.product, args.branch, args.cutoff, load_lanes(args.lanes or pc["lanes_file"]), load_hand(args.left_out or pc["left_out_file"]), pc)
    with open(args.out + ".tmp", "w") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
    os.replace(args.out + ".tmp", args.out)
    for e in out["left_out"]:
        print("#%d left out: %s" % (e["issue"], "; ".join("%s (%s)" % (r["why"], r["rule"]) for r in e["rules"])))
    sizes = {s: sum(i["size"] == s for i in out["issues"]) for s in ("small", "medium", "needs-plan")}
    print("kept %d (%s), left out %d" % (len(out["issues"]), ", ".join("%s %d" % kv for kv in sizes.items()), len(out["left_out"])))
    bugs = [i["number"] for i in out["issues"] if i["type"] == "bug"]
    if bugs:
        print("The triage role writes user_visible for each bug before the draw: %s" % ", ".join("#%d" % b for b in bugs), file=sys.stderr)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--config", default=os.path.join(HERE, "config"))
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("build")
    s.add_argument("--product", required=True, help="owner/name of the product repo")
    s.add_argument("--branch", default="main", help="the product's base branch")
    s.add_argument("--cutoff", required=True, help="YYYY-MM-DD; issues closed after this day")
    s.add_argument("--lanes", help="the lanes file; config's pool.lanes_file by default")
    s.add_argument("--left-out", help="the hand list; config's pool.left_out_file by default")
    s.add_argument("--out", required=True, help="the pool file to write, eval/<run>/pool.json")
    args = p.parse_args(argv)
    {"build": cmd_build}[args.cmd](load_config(args.config), args)
    return 0


if __name__ == "__main__":
    sys.exit(main())
