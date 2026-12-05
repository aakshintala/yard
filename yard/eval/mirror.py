#!/usr/bin/env python3
"""The eval's mirrors (docs/design/eval.md, section 3 and ticket E2).

  mirror.py make     make a pair's two mirrors from one pinned commit, with closed placeholders
  mirror.py check    the pair's first checks: green on both, same required checks, a shared cache key
  mirror.py file     file the pair's ticket on both mirrors; a setup fault unless it is issue NN on both
  mirror.py archive  archive a pair's two mirrors

Nothing here deletes a mirror: every `gh` call goes through `gh()`, which refuses
one that names a delete, and no text a user wrote reaches its argv (titles and
bodies go on stdin). Standard library only. Talks to GitHub through `gh`.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ARMS = ("old", "yard")
PLACEHOLDER = "placeholder"
SETUP_FAULT = 3


class SetupFault(Exception):
    """A fault in a mirror, found before any ticket ran on it (section 8)."""


def load_config(path):
    with open(path) as f:
        return json.load(f)


def gh(*args, data=None):
    """Runs `gh` and returns its stdout parsed as JSON (None when empty)."""
    for a in args:
        if "delete" in a.lower():
            raise ValueError("refused: a mirror script never deletes (%s)" % " ".join(args))
    argv = ["gh", *args]
    if data is not None:
        argv += ["--input", "-"]
    run = subprocess.run(argv, input=json.dumps(data) if data is not None else None, capture_output=True, text=True)
    if run.returncode:
        raise RuntimeError("%s: %s" % (" ".join(argv), run.stderr.strip() or run.stdout.strip()))
    return json.loads(run.stdout) if run.stdout.strip() else None


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=True).stdout


def mirrors(cfg, product, pair, owner=None):
    """The pair's mirrors as {arm: "owner/name"}; pair is two digits named by config."""
    if pair not in cfg["pairs"]:
        raise SystemExit("pair %r is not one of config's pairs" % pair)
    p_owner, name = product.split("/")
    return {arm: "%s/%s-eval-%s-%s" % (owner or p_owner, name, pair, arm) for arm in ARMS}


def issues(repo):
    """Every issue and pull request of repo, by number."""
    pages = gh("api", "--paginate", "--slurp", "repos/%s/issues?state=all&per_page=100" % repo)
    return {i["number"]: i for page in pages for i in page}


# --- make -----------------------------------------------------------------


def create(repo):
    try:
        gh("repo", "view", repo, "--json", "name")
        print("%s: exists, resuming" % repo, file=sys.stderr)
    except RuntimeError:
        gh("repo", "create", repo, "--public", "--disable-wiki")
    gh("api", "-X", "PUT", "repos/%s/actions/permissions" % repo, data={"enabled": True, "allowed_actions": "all"})


def fill(repo, clone, commit, branch, git_base):
    """Pushes the pinned commit as the base branch and nothing else: fetched by id
    into an empty repository, so no other branch, tag or later commit can go."""
    url = "%s%s.git" % (git_base, repo)
    heads = subprocess.run(["git", "ls-remote", url], capture_output=True, text=True, check=True).stdout.split("\n")
    refs = {line.split("\t")[1]: line.split("\t")[0] for line in heads if line}
    if refs:
        if refs != {"refs/heads/" + branch: commit, "HEAD": commit} and refs != {"refs/heads/" + branch: commit}:
            raise SetupFault("%s already holds refs other than %s at %s: %s" % (repo, branch, commit, sorted(refs)))
        return
    with tempfile.TemporaryDirectory() as tmp:
        git(tmp, "init", "-q")
        git(tmp, "fetch", "-q", "--no-tags", os.path.abspath(clone) if os.path.isdir(clone) else clone, commit)
        if git(tmp, "rev-parse", "FETCH_HEAD").strip() != commit:
            raise SetupFault("%s is not a full commit id" % commit)
        git(tmp, "push", "-q", url, "%s:refs/heads/%s" % (commit, branch))
    gh("api", "-X", "PATCH", "repos/%s" % repo, data={"default_branch": branch})


def needs_secrets(text):
    """A workflow that is not a PR check or reads a secret (other than the job's
    own token) or a repo variable is disabled on a mirror."""
    reads = re.search(r"\$\{\{[^}]*\b(?:secrets\.(?!GITHUB_TOKEN\b)|vars\.)", text)
    return bool(reads) or not re.search(r"(?m)^\s*(?:on:.*\bpull_request\b|-?\s*pull_request\b|pull_request:)", text)


def disable_workflows(repo, clone, commit):
    paths = [p for p in git(clone, "ls-tree", "--name-only", commit, ".github/workflows/").split("\n") if p.endswith((".yml", ".yaml"))]
    off = []
    for path in paths:
        if needs_secrets(git(clone, "show", "%s:%s" % (commit, path))):
            gh("api", "-X", "PUT", "repos/%s/actions/workflows/%s/disable" % (repo, os.path.basename(path)))
            off.append(os.path.basename(path))
    return off


def base_rulesets(product, branch):
    """The product repo's rulesets that cover its base branch."""
    found = []
    for summary in gh("api", "repos/%s/rulesets" % product) or []:
        r = gh("api", "repos/%s/rulesets/%d" % (product, summary["id"]))
        include = r.get("conditions", {}).get("ref_name", {}).get("include", [])
        if r.get("target") == "branch" and set(include) & {"~DEFAULT_BRANCH", "~ALL", "refs/heads/" + branch}:
            found.append(r)
    if not found:
        raise SetupFault("%s has no ruleset on %s" % (product, branch))
    return found


def copy_rulesets(repo, rulesets):
    """Copies each ruleset; its bypass list names the product's actors and stays behind."""
    have = {r["name"]: r["id"] for r in gh("api", "repos/%s/rulesets" % repo) or []}
    ids = {}
    for r in rulesets:
        if r["name"] not in have:
            body = {k: r[k] for k in ("name", "target", "enforcement", "conditions", "rules")}
            have[r["name"]] = gh("api", "-X", "POST", "repos/%s/rulesets" % repo, data=body)["id"]
        ids[r["name"]] = have[r["name"]]
    return ids


def placeholders(repo, pair):
    """Files and closes NN-1 placeholders, the first issues on the mirror. Resumes
    over placeholders already there; anything else on the mirror is a setup fault."""
    want = int(pair) - 1
    have = issues(repo)
    for n, i in have.items():
        if n > want or i["title"] != PLACEHOLDER or "pull_request" in i:
            raise SetupFault("%s: #%d (%s) is not a placeholder; the mirror is remade" % (repo, n, i["title"]))
    for n in range(1, want + 1):
        if n not in have:
            got = gh("api", "-X", "POST", "repos/%s/issues" % repo, data={"title": PLACEHOLDER, "body": ""})["number"]
            if got != n:
                raise SetupFault("%s: placeholder %d was filed as #%d" % (repo, n, got))
        if have.get(n, {}).get("state") != "closed":
            gh("api", "-X", "PATCH", "repos/%s/issues/%d" % (repo, n), data={"state": "closed"})


def cmd_make(cfg, args):
    pair = mirrors(cfg, args.product, args.pair, args.owner)
    rulesets = base_rulesets(args.product, args.branch)
    out = {}
    for arm, repo in pair.items():
        create(repo)
        fill(repo, args.clone, args.commit, args.branch, args.git_base)
        disabled = disable_workflows(repo, args.clone, args.commit)
        ids = copy_rulesets(repo, rulesets)
        placeholders(repo, args.pair)
        out[arm] = {"repo": repo, "commit": args.commit, "rulesets": ids, "disabled": disabled}
    print(json.dumps(out, indent=2))
    print("Install the agents and reviewer Apps on %s only." % pair["yard"], file=sys.stderr)


# --- check ----------------------------------------------------------------


def required_checks(rulesets):
    return sorted(
        c["context"]
        for r in rulesets
        for rule in r.get("rules", [])
        if rule["type"] == "required_status_checks"
        for c in rule["parameters"]["required_status_checks"]
    )


def cmd_check(cfg, args):
    """A pair starts only when its first checks finished green on both mirrors with the
    product's required checks, and both saved a build cache under one key (section 3)."""
    want = required_checks(base_rulesets(args.product, args.branch))
    keys = []
    for arm, repo in mirrors(cfg, args.product, args.pair, args.owner).items():
        mine = [gh("api", "repos/%s/rulesets/%d" % (repo, s["id"])) for s in gh("api", "repos/%s/rulesets" % repo) or []]
        if required_checks(mine) != want:
            raise SetupFault("%s requires %s, the product %s" % (repo, required_checks(mine), want))
        pages = gh("api", "--paginate", "--slurp", "repos/%s/commits/%s/check-runs?per_page=100" % (repo, args.commit))
        runs = [r for page in pages for r in page["check_runs"]]
        if not runs or any(r["status"] != "completed" for r in runs):
            raise SetupFault("%s: the first checks at %s have not finished" % (repo, args.commit))
        bad = sorted(r["name"] for r in runs if r["conclusion"] not in ("success", "skipped", "neutral"))
        missing = sorted(set(want) - {r["name"] for r in runs if r["conclusion"] == "success"})
        if bad or missing:
            raise SetupFault("%s: failed %s, required and not green %s" % (repo, bad, missing))
        pages = gh("api", "--paginate", "--slurp", "repos/%s/actions/caches?per_page=100" % repo)
        keys.append({c["key"] for page in pages for c in page["actions_caches"]})
    shared = keys[0] & keys[1]
    if not shared:
        raise SetupFault("no build cache key saved on both mirrors")
    print(json.dumps({"required": want, "cache_keys": sorted(shared)}, indent=2))


# --- file -----------------------------------------------------------------


def cmd_file(cfg, args):
    """Files the frozen ticket on both mirrors, then holds only if issue NN is open on
    both and carries the ticket's title (section 3). Filing again is a no-op."""
    n = int(args.pair)
    with open(args.issue) as f:
        title, _, body = f.read().partition("\n")
    title = title.lstrip("# ").strip()
    body = body.strip("\n")
    pair = mirrors(cfg, args.product, args.pair, args.owner)
    for repo in pair.values():
        have = issues(repo)
        if n not in have and max(have, default=0) == n - 1:
            gh("api", "-X", "POST", "repos/%s/issues" % repo, data={"title": title, "body": body})
    for repo in pair.values():
        got = issues(repo).get(n)
        if not got or "pull_request" in got or got["state"] != "open" or got["title"] != title:
            raise SetupFault("%s: issue #%d is %s, not the open ticket %r" % (repo, n, got and (got["state"], got["title"]), title))
    print(json.dumps({arm: "%s#%d" % (repo, n) for arm, repo in pair.items()}))


# --- archive --------------------------------------------------------------


def cmd_archive(cfg, args):
    for repo in mirrors(cfg, args.product, args.pair, args.owner).values():
        gh("repo", "archive", repo, "--yes")
        print("archived %s" % repo)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--config", default=os.path.join(HERE, "config"))
    sub = p.add_subparsers(dest="cmd", required=True)
    for name in ("make", "check", "file", "archive"):
        s = sub.add_parser(name)
        s.add_argument("--product", required=True, help="owner/name of the product repo")
        s.add_argument("--pair", required=True, help="two digits, one of config's pairs")
        s.add_argument("--owner", help="the mirrors' owner; the product's by default")
        if name in ("make", "check"):
            s.add_argument("--commit", required=True, help="the pinned commit, a full id")
            s.add_argument("--branch", default="main", help="the product's base branch")
        if name == "make":
            s.add_argument("--clone", required=True, help="a clone of the product repo holding the commit")
            s.add_argument("--git-base", default="https://github.com/")
        if name == "file":
            s.add_argument("--issue", required=True, help="the frozen issue: its title on the first line")
    args = p.parse_args(argv)
    cfg = load_config(args.config)
    try:
        {"make": cmd_make, "check": cmd_check, "file": cmd_file, "archive": cmd_archive}[args.cmd](cfg, args)
    except SetupFault as e:
        print("setup fault: %s" % e, file=sys.stderr)
        return SETUP_FAULT
    return 0


if __name__ == "__main__":
    sys.exit(main())
