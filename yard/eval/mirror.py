#!/usr/bin/env python3
"""The eval's mirrors (docs/design/eval.md, section 3 and ticket E2).

  mirror.py make     make a pair's two mirrors from its pin (the draw's, or config's for an undrawn pair), with closed placeholders
  mirror.py check    the pair's first checks: green on both, same required checks, a shared cache key
  mirror.py file     file the pair's ticket (the draw's NN.md) on both mirrors; a setup fault unless it is issue NN on both
  mirror.py archive  archive a pair's two mirrors
  mirror.py bench-make     make a bench mirror of one ticket and configuration from its pin (bench.md, section 5)
  mirror.py bench-archive  archive a bench mirror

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
    """Runs `gh`. Its stdout is parsed as JSON for `api` and `--json` calls, which print
    JSON; other commands (`repo create`, `repo archive`) print a URL or a status line,
    which is dropped. None when there is nothing to parse."""
    for a in args:
        if "delete" in a.lower():
            raise ValueError("refused: a mirror script never deletes (%s)" % " ".join(args))
    argv = ["gh", *args]
    if data is not None:
        argv += ["--input", "-"]
    run = subprocess.run(argv, input=json.dumps(data) if data is not None else None, capture_output=True, text=True)
    if run.returncode:
        raise RuntimeError("%s: %s" % (" ".join(argv), run.stderr.strip() or run.stdout.strip()))
    if not run.stdout.strip() or not (args[0] == "api" or "--json" in args):
        return None
    return json.loads(run.stdout)


def git(repo, *args):
    return subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=True).stdout


def pin(cfg, pair, d):
    """The pair's pinned commit: the draw's (section 4) when the pair is drawn, else the
    one config's `pins` gives for a pair no draw holds (the smoke pair, a check pair)."""
    if d:
        with open(os.path.join(d, "draw.json")) as f:
            drawn = json.load(f)["pairs"].get(pair)
        if drawn:
            return drawn["pin"]
    if cfg.get("pins", {}).get(pair):
        return cfg["pins"][pair]
    raise SystemExit("pair %s has no pin: it is not in the draw%s and config's pins do not name it" % (pair, " at " + d if d else " (no --dir)"))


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


def actions(repo, enabled):
    gh("api", "-X", "PUT", "repos/%s/actions/permissions" % repo, data={"enabled": True, "allowed_actions": "all"} if enabled else {"enabled": False})


RUN_BRANCHES = "refs/heads/bench/"


def remote_refs(url):
    out = subprocess.run(["git", "ls-remote", url], capture_output=True, text=True, check=True).stdout.split("\n")
    return {line.split("\t")[1]: line.split("\t")[0] for line in out if line}


def fill(repo, clone, commit, branch, stage, git_base, pair):
    """Pushes the pinned commit as the base branch and nothing else: fetched by id
    into an empty repository, so no other branch, tag or later commit can go.

    The first push must not start a workflow that reads secrets, and a workflow can
    only be disabled once the repository has it. So Actions are off while the commit
    goes to a staging branch (made the default, so the repository lists its
    workflows); the workflows that are not PR checks are disabled; Actions go on; the
    commit is pushed as the base branch, which runs the first checks with those
    workflows already off; the staging branch is removed."""
    url = "%s%s.git" % (git_base, repo)
    head, base, st = "refs/heads/", "refs/heads/" + branch, "refs/heads/" + stage
    refs = remote_refs(url)
    ours = {r: v for r, v in refs.items() if not r.startswith(RUN_BRANCHES)}  # earlier runs' branches are their record
    if set(ours) - {base, st, "HEAD"} or set(ours.values()) - {commit}:
        raise SetupFault("%s already holds refs other than %s at %s: %s" % (repo, branch, commit, sorted(refs)))
    disabled = []
    with tempfile.TemporaryDirectory() as tmp:
        if base not in refs:
            actions(repo, False)
            git(tmp, "init", "-q")
            git(tmp, "fetch", "-q", "--no-tags", os.path.abspath(clone) if os.path.isdir(clone) else clone, commit)
            if git(tmp, "rev-parse", "FETCH_HEAD").strip() != commit:
                raise SetupFault("%s is not a full commit id" % commit)
            if st not in refs:
                git(tmp, "push", "-q", url, "%s:%s" % (commit, st))
            gh("api", "-X", "PATCH", "repos/%s" % repo, data={"default_branch": stage})
            disabled = disable_workflows(repo, clone, commit)
            actions(repo, True)
            git(tmp, "push", "-q", url, "%s:%s" % (commit, base))
        else:
            disabled = disable_workflows(repo, clone, commit)
            actions(repo, True)
        gh("api", "-X", "PATCH", "repos/%s" % repo, data={"default_branch": branch})
        if st in refs or base not in refs:
            git(tmp, "init", "-q")
            git(tmp, "push", "-q", url, ":" + st)
    return disabled


def needs_secrets(text):
    """A workflow that is not a PR check or reads a secret (other than the job's
    own token) or a repo variable is disabled on a mirror."""
    reads = re.search(r"\$\{\{[^}]*\b(?:secrets\.(?!GITHUB_TOKEN\b)|vars\.)", text)
    return bool(reads) or not re.search(r"(?m)^\s*(?:on:.*\bpull_request\b|-?\s*pull_request\b|pull_request:)", text)


def runs_on_push(text):
    return bool(re.search(r"(?m)^\s*(?:on:.*\bpush\b|-\s*push\b|push:)", text))


def workflows(clone, commit):
    """{path: text} of the pinned commit's workflow files."""
    paths = [p for p in git(clone, "ls-tree", "--name-only", commit, ".github/workflows/").split("\n") if p.endswith((".yml", ".yaml"))]
    return {p: git(clone, "show", "%s:%s" % (commit, p)) for p in paths}


def disable_workflows(repo, clone, commit):
    off = []
    for path, text in workflows(clone, commit).items():
        if needs_secrets(text):
            gh("api", "-X", "PUT", "repos/%s/actions/workflows/%s/disable" % (repo, os.path.basename(path)))
            off.append(os.path.basename(path))
    return off


def ref_pattern(pattern):
    """A ruleset ref pattern as GitHub reads it: `*` stays inside a path part, `**` crosses."""
    out = ""
    for part in re.split(r"(\*\*|\*|\?)", pattern):
        out += {"**": ".*", "*": "[^/]*", "?": "[^/]"}.get(part, re.escape(part))
    return out


def covers(ruleset, branch):
    """Whether a branch ruleset applies to `branch`, the repo's default branch:
    an include matches it and no exclude does."""
    ref = ruleset.get("conditions", {}).get("ref_name", {})

    def hits(patterns):
        return any(p in ("~ALL", "~DEFAULT_BRANCH") or re.fullmatch(ref_pattern(p), "refs/heads/" + branch) for p in patterns)

    return ruleset.get("target") == "branch" and hits(ref.get("include", [])) and not hits(ref.get("exclude", []))


def base_rulesets(product, branch):
    """The product repo's rulesets that cover its base branch."""
    found = []
    for summary in gh("api", "repos/%s/rulesets" % product) or []:
        r = gh("api", "repos/%s/rulesets/%d" % (product, summary["id"]))
        if covers(r, branch):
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
        if n > want or i["title"] != PLACEHOLDER or "pull_request" in i or i.get("body"):
            raise SetupFault("%s: #%d (%s) is not a placeholder with an empty body; the mirror is remade" % (repo, n, i["title"]))
    for n in range(1, want + 1):
        if n not in have:
            got = gh("api", "-X", "POST", "repos/%s/issues" % repo, data={"title": PLACEHOLDER, "body": ""})["number"]
            if got != n:
                raise SetupFault("%s: placeholder %d was filed as #%d" % (repo, n, got))
        if have.get(n, {}).get("state") != "closed":
            gh("api", "-X", "PATCH", "repos/%s/issues/%d" % (repo, n), data={"state": "closed"})


def cmd_make(cfg, args):
    pair = mirrors(cfg, args.product, args.pair, args.owner)
    commit = pin(cfg, args.pair, args.dir)
    rulesets = base_rulesets(args.product, args.branch)
    out = {}
    for arm, repo in pair.items():
        create(repo)
        disabled = fill(repo, args.clone, commit, args.branch, "eval-%s-stage" % args.pair, args.git_base, args.pair)
        ids = copy_rulesets(repo, rulesets)
        placeholders(repo, args.pair)
        out[arm] = {"repo": repo, "commit": commit, "rulesets": ids, "disabled": disabled}
    print(json.dumps(out, indent=2))
    print("Install the agents and reviewer Apps on %s only." % pair["yard"], file=sys.stderr)


# --- check ----------------------------------------------------------------


def required_checks(rulesets):
    """Sorted (context, integration id or None) of the rulesets' required checks."""
    return sorted(
        ((c["context"], c.get("integration_id")) for r in rulesets for rule in r.get("rules", []) if rule["type"] == "required_status_checks" for c in rule["parameters"]["required_status_checks"]),
        key=lambda c: (c[0], c[1] or 0),
    )


def green(want, runs):
    """The required checks with no successful run: by name, and by app where the rule names one."""
    ok = [r for r in runs if r["conclusion"] == "success"]
    return [c for c in want if not any(r["name"] == c[0] and (c[1] is None or (r.get("app") or {}).get("id") == c[1]) for r in ok)]


def cmd_check(cfg, args):
    """A pair starts only when its first checks finished green on both mirrors with the
    product's required checks, every workflow that runs on the first push has run, and
    both saved a build cache under one key (section 3)."""
    commit = pin(cfg, args.pair, args.dir)
    want = required_checks(base_rulesets(args.product, args.branch))
    expected = {p for p, text in workflows(args.clone, commit).items() if runs_on_push(text) and not needs_secrets(text)}
    keys = []
    for arm, repo in mirrors(cfg, args.product, args.pair, args.owner).items():
        mine = [r for r in (gh("api", "repos/%s/rulesets/%d" % (repo, s["id"])) for s in gh("api", "repos/%s/rulesets" % repo) or []) if covers(r, args.branch)]
        if required_checks(mine) != want:
            raise SetupFault("%s requires %s, the product %s" % (repo, required_checks(mine), want))
        pages = gh("api", "--paginate", "--slurp", "repos/%s/commits/%s/check-runs?per_page=100" % (repo, commit))
        runs = [r for page in pages for r in page["check_runs"]]
        pages = gh("api", "--paginate", "--slurp", "repos/%s/actions/runs?head_sha=%s&event=push&per_page=100" % (repo, commit))
        wf = [r for page in pages for r in page["workflow_runs"]]
        unstarted = sorted(expected - {r["path"] for r in wf})
        if unstarted:
            raise SetupFault("%s: no first-push run yet of %s" % (repo, unstarted))
        if not runs or any(r["status"] != "completed" for r in runs + wf):
            raise SetupFault("%s: the first checks at %s have not finished" % (repo, commit))
        bad = sorted([r["name"] for r in runs if r["conclusion"] not in ("success", "skipped", "neutral")] + [r["path"] for r in wf if r["conclusion"] not in ("success", "skipped", "neutral")])
        missing = [c[0] for c in green(want, runs)]
        if bad or missing:
            raise SetupFault("%s: failed %s, required and not green %s" % (repo, bad, missing))
        pages = gh("api", "--paginate", "--slurp", "repos/%s/actions/caches?per_page=100" % repo)
        keys.append({c["key"] for page in pages for c in page["actions_caches"]})
    shared = keys[0] & keys[1]
    if not shared:
        raise SetupFault("no build cache key saved on both mirrors")
    print(json.dumps({"required": sorted({c[0] for c in want}), "cache_keys": sorted(shared)}, indent=2))


# --- file -----------------------------------------------------------------


def cmd_file(cfg, args):
    """Files the frozen ticket on both mirrors, then holds only if issue NN is open on
    both and carries the ticket's title (section 3). Filing again is a no-op."""
    n = int(args.pair)
    with open(os.path.join(args.dir, "%s.md" % args.pair)) as f:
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
        if not got or "pull_request" in got or got["state"] != "open" or got["title"] != title or (got.get("body") or "").replace("\r\n", "\n").strip("\n") != body:
            raise SetupFault("%s: issue #%d is %s, not the open ticket %r with the frozen text" % (repo, n, got and (got["state"], got["title"]), title))
    print(json.dumps({arm: "%s#%d" % (repo, n) for arm, repo in pair.items()}))


# --- the bench's mirrors (docs/design/bench.md, section 5; D-568-1) --------

BENCH_NAME = re.compile(r"[A-Za-z0-9_.-]+")


def bench_mirror(product, suite, ticket, configuration, owner=None):
    """A bench mirror, named by suite, ticket and configuration: one per ticket per configuration."""
    for part in (suite, ticket, configuration):
        if not BENCH_NAME.fullmatch(part):
            raise SystemExit("%r cannot be part of a repository name" % part)
    p_owner, name = product.split("/")
    return "%s/%s-bench-%s-%s-%s" % (owner or p_owner, name, suite, ticket, configuration)


def run_branch(run):
    """The branch a bench run works on in every mirror."""
    if not BENCH_NAME.fullmatch(run) or ".." in run or run.startswith("."):
        raise SystemExit("%r cannot be part of a branch name" % run)
    return "bench/" + run


def branch_exists(repo, run, git_base="https://github.com/"):
    """Whether the mirror already holds the run's branch; a mirror not made yet holds none."""
    try:
        return RUN_BRANCHES + run in remote_refs("%s%s.git" % (git_base, repo))
    except subprocess.CalledProcessError:
        return False


def close_old_pulls(repo, run):
    """Closes the open pull requests an earlier run left, each with a comment naming this run."""
    closed = []
    for page in gh("api", "--paginate", "--slurp", "repos/%s/pulls?state=open&per_page=100" % repo):
        for pr in page:
            n = pr["number"]
            gh("api", "-X", "POST", "repos/%s/issues/%d/comments" % (repo, n), data={"body": "Closed: bench run %s started on this mirror." % run})
            gh("api", "-X", "PATCH", "repos/%s/pulls/%d" % (repo, n), data={"state": "closed"})
            closed.append(n)
    return closed


def make_bench(product, repo, clone, commit, run, branch="main", git_base="https://github.com/"):
    """Makes a bench mirror as `make` makes an arm's, without placeholders, or reuses the one
    an earlier run left (D-568-3): unarchives it, branches `bench/<run>` at the pin without
    touching any earlier branch, makes that the default branch and closes the pull requests
    of earlier runs. Nothing is force-pushed or deleted. A run that already has its branch
    here is refused."""
    work = run_branch(run)
    rulesets = base_rulesets(product, branch)
    create(repo)
    if gh("repo", "view", repo, "--json", "isArchived")["isArchived"]:
        gh("repo", "unarchive", repo, "--yes")
    refs = remote_refs("%s%s.git" % (git_base, repo))
    if "refs/heads/" + work in refs:
        raise SetupFault("%s already has the branch %s: use another run id" % (repo, work))
    have = refs.get("refs/heads/" + branch)
    if have and have != commit:
        raise SetupFault("%s holds %s at %s, not the suite's pin %s" % (repo, branch, have, commit))
    disabled = [] if have else fill(repo, clone, commit, branch, "bench-stage", git_base, None)
    ids = copy_rulesets(repo, rulesets)
    gh("api", "-X", "POST", "repos/%s/git/refs" % repo, data={"ref": "refs/heads/" + work, "sha": commit})
    gh("api", "-X", "PATCH", "repos/%s" % repo, data={"default_branch": work})
    closed = close_old_pulls(repo, run)
    return {"repo": repo, "commit": commit, "branch": work, "rulesets": ids, "disabled": disabled, "closed_pulls": closed}


def file_bench(repo, title, body, run):
    """Files the run's ticket as a new issue of the mirror, once: filing again finds it by the
    run's marker in its body. Returns the issue's number, which the collection script reads."""
    marker = "<!-- bench run: %s -->" % run
    text = body.rstrip("\n") + "\n\n" + marker + "\n"
    for n, i in sorted(issues(repo).items()):
        if marker in (i.get("body") or ""):
            if "pull_request" in i or i["state"] != "open" or i["title"] != title:
                raise SetupFault("%s: issue #%d is not the open ticket %r" % (repo, n, title))
            return n
    return gh("api", "-X", "POST", "repos/%s/issues" % repo, data={"title": title, "body": text})["number"]


def cmd_bench_make(cfg, args):
    repo = bench_mirror(args.product, args.suite, args.ticket, args.configuration, args.owner)
    print(json.dumps(make_bench(args.product, repo, args.clone, args.commit, args.run, args.branch, args.git_base), indent=2))


def cmd_bench_archive(cfg, args):
    repo = bench_mirror(args.product, args.suite, args.ticket, args.configuration, args.owner)
    gh("repo", "archive", repo, "--yes")
    print("archived %s" % repo)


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
            s.add_argument("--dir", help="the draw's directory: a drawn pair's pin is its draw.json's; a pair no draw holds takes config's pins")
            s.add_argument("--branch", default="main", help="the product's base branch")
            s.add_argument("--clone", required=True, help="a clone of the product repo holding the commit")
        if name == "make":
            s.add_argument("--git-base", default="https://github.com/")
        if name == "file":
            s.add_argument("--dir", required=True, help="the draw's directory, holding the frozen issue NN.md: its title on the first line")
    for name in ("bench-make", "bench-archive"):
        s = sub.add_parser(name)
        s.add_argument("--product", required=True, help="owner/name of yard's repo")
        s.add_argument("--suite", required=True, help="the suite's name, its directory under bench/")
        s.add_argument("--ticket", required=True, help="the drawn ticket, t-<n>")
        s.add_argument("--configuration", required=True, help="the configuration's name in suite.toml")
        s.add_argument("--owner", help="the mirror's owner; the product's by default")
        if name == "bench-make":
            s.add_argument("--commit", required=True, help="the ticket's pin, in full")
            s.add_argument("--run", required=True, help="the run's id: its branch is bench/<run>")
            s.add_argument("--clone", required=True, help="a clone of yard's repo holding the commit")
            s.add_argument("--branch", default="main", help="the base branch")
            s.add_argument("--git-base", default="https://github.com/")
    args = p.parse_args(argv)
    cfg = load_config(args.config)
    cmds = {"make": cmd_make, "check": cmd_check, "file": cmd_file, "archive": cmd_archive, "bench-make": cmd_bench_make, "bench-archive": cmd_bench_archive}
    try:
        cmds[args.cmd](cfg, args)
    except SetupFault as e:
        print("setup fault: %s" % e, file=sys.stderr)
        return SETUP_FAULT
    return 0


if __name__ == "__main__":
    sys.exit(main())
