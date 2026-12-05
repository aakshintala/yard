"""Tests of mirror.py against a fake `gh` and local bare repos. Run: python3 -m unittest discover -s eval (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("mirror", os.path.join(HERE, "mirror.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

PRODUCT = "acme/widget"

# A fake `gh` for the calls mirror.py makes. State is one JSON file; each repo
# created gets a bare git repo under FAKE_GH_GIT, which the script pushes to.
FAKE_GH = r'''
import json, os, subprocess, sys
state_path = os.environ["FAKE_GH_STATE"]
with open(state_path) as f:
    st = json.load(f)
args = sys.argv[1:]
st["calls"].append(args)
data = json.load(sys.stdin) if "--input" in args else None
out = None
def save():
    with open(state_path, "w") as f:
        json.dump(st, f)
def fail(msg):
    save(); print(msg, file=sys.stderr); sys.exit(1)
def repo(name):
    if name not in st["repos"]:
        fail("no repo " + name)
    return st["repos"][name]
if args[:2] == ["repo", "view"]:
    repo(args[2]); out = {"name": args[2]}
elif args[:2] == ["repo", "create"]:
    if args[2] in st["repos"]:
        fail("exists")
    st["repos"][args[2]] = {"issues": [], "rulesets": [], "archived": False, "disabled": [], "check_runs": {}, "caches": []}
    subprocess.run(["git", "init", "-q", "--bare", os.path.join(os.environ["FAKE_GH_GIT"], args[2] + ".git")], check=True)
elif args[:2] == ["repo", "archive"]:
    repo(args[2])["archived"] = True
elif args[0] == "api":
    rest = [a for a in args[1:] if a not in ("--paginate", "--slurp", "--input", "-")]
    method = "GET"
    if rest[0] == "-X":
        method, rest = rest[1], rest[2:]
    path, _, query = rest[0].partition("?")
    parts = path.split("/")
    name = "/".join(parts[1:3])
    r = repo(name)
    tail = parts[3:]
    slurp = "--slurp" in args
    if tail == [] and method == "PATCH":
        r.update(data)
    elif tail == ["actions", "permissions"]:
        r["actions"] = data
    elif tail[:2] == ["actions", "workflows"]:
        r["disabled"].append(tail[2])
    elif tail == ["actions", "caches"]:
        out = [{"actions_caches": [{"key": k} for k in r["caches"]]}]
    elif tail[:1] == ["commits"]:
        out = [{"check_runs": r["check_runs"].get(tail[1], [])}]
    elif tail == ["issues"] and method == "POST":
        n = len(r["issues"]) + 1
        r["issues"].append(dict(data, number=n, state="open"))
        out = {"number": n}
    elif tail == ["issues"]:
        out = [list(reversed(r["issues"]))]
    elif tail[:1] == ["issues"] and method == "PATCH":
        r["issues"][int(tail[1]) - 1].update(data)
    elif tail == ["rulesets"] and method == "POST":
        out = dict(data, id=100 + len(st["repos"]) * 10 + len(r["rulesets"]))
        r["rulesets"].append(out)
    elif tail == ["rulesets"]:
        out = [{"id": x["id"], "name": x["name"]} for x in r["rulesets"]]
    elif tail[:1] == ["rulesets"]:
        out = next(x for x in r["rulesets"] if x["id"] == int(tail[1]))
    else:
        fail("fake gh: no route %s %s" % (method, path))
else:
    fail("fake gh: unknown %s" % args)
save()
if out is not None:
    print(json.dumps(out))
'''

RULESET = {
    "id": 7,
    "name": "main",
    "target": "branch",
    "enforcement": "active",
    "bypass_actors": [{"actor_id": 1, "actor_type": "Team", "bypass_mode": "always"}],
    "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
    "rules": [
        {"type": "pull_request", "parameters": {}},
        {"type": "required_status_checks", "parameters": {"required_status_checks": [{"context": "test"}, {"context": "lint"}]}},
    ],
}

PR_CHECK = "on:\n  pull_request:\n  push:\n    branches: [main]\njobs:\n  test:\n    steps:\n      - run: echo ${{ secrets.GITHUB_TOKEN }}\n"
RELEASE = "on:\n  push:\n    tags: ['v*']\njobs:\n  release:\n    steps:\n      - run: echo ${{ secrets.NPM_TOKEN }}\n"


def sh(cwd, *argv):
    return subprocess.run(argv, cwd=cwd, capture_output=True, text=True, check=True).stdout.strip()


class Mirrors(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = self.tmp.name
        self.state = os.path.join(t, "state.json")
        self.gitdir = os.path.join(t, "remotes") + "/"
        os.makedirs(self.gitdir + "acme")
        bindir = os.path.join(t, "bin")
        os.mkdir(bindir)
        with open(os.path.join(bindir, "gh"), "w") as f:
            f.write("#!%s\n%s" % (sys.executable, FAKE_GH))
        os.chmod(os.path.join(bindir, "gh"), 0o755)
        self.write({"calls": [], "repos": {PRODUCT: {"issues": [], "rulesets": [RULESET], "archived": False}}})
        env = {"PATH": bindir + os.pathsep + os.environ["PATH"], "FAKE_GH_STATE": self.state, "FAKE_GH_GIT": self.gitdir}
        patcher = mock.patch.dict(os.environ, env)
        patcher.start()
        self.addCleanup(patcher.stop)
        self.addCleanup(self.tmp.cleanup)
        # The product clone: the pinned commit, then a later commit, another branch and tags.
        self.clone = os.path.join(t, "clone")
        os.mkdir(self.clone)
        sh(self.clone, "git", "init", "-q", "-b", "main")
        sh(self.clone, "git", "config", "user.email", "t@example.com")
        sh(self.clone, "git", "config", "user.name", "t")
        os.makedirs(os.path.join(self.clone, ".github/workflows"))
        for name, text in (("ci.yml", PR_CHECK), ("release.yml", RELEASE)):
            with open(os.path.join(self.clone, ".github/workflows", name), "w") as f:
                f.write(text)
        sh(self.clone, "git", "add", ".")
        sh(self.clone, "git", "commit", "-q", "-m", "base")
        sh(self.clone, "git", "commit", "-q", "--allow-empty", "-m", "pinned")
        self.pinned = sh(self.clone, "git", "rev-parse", "HEAD")
        sh(self.clone, "git", "tag", "v1")
        sh(self.clone, "git", "commit", "-q", "--allow-empty", "-m", "later")
        self.later = sh(self.clone, "git", "rev-parse", "HEAD")
        sh(self.clone, "git", "tag", "v2")
        sh(self.clone, "git", "checkout", "-q", "-b", "feature")
        sh(self.clone, "git", "commit", "-q", "--allow-empty", "-m", "feature")
        self.feature = sh(self.clone, "git", "rev-parse", "HEAD")

    def read(self):
        with open(self.state) as f:
            return json.load(f)

    def write(self, st):
        with open(self.state, "w") as f:
            json.dump(st, f)

    def run_cmd(self, *argv):
        err = io.StringIO()
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = m.main(list(argv))
        return code, out.getvalue(), err.getvalue()

    def make(self, pair):
        code, out, err = self.run_cmd(
            "make", "--product", PRODUCT, "--pair", pair, "--commit", self.pinned, "--clone", self.clone, "--git-base", self.gitdir
        )
        self.assertEqual(code, 0, err)
        return json.loads(out)

    def issue_file(self, title):
        path = os.path.join(self.tmp.name, "issue.md")
        with open(path, "w") as f:
            f.write("# %s\n\nThe frozen text.\n" % title)
        return path

    def file(self, pair, title):
        return self.run_cmd("file", "--product", PRODUCT, "--pair", pair, "--issue", self.issue_file(title))

    def test_pair_07s_first_open_issue_is_7_on_both_after_six_closed_placeholders(self):
        made = self.make("07")
        self.assertEqual({a: made[a]["repo"] for a in m.ARMS}, {"old": "acme/widget-eval-07-old", "yard": "acme/widget-eval-07-yard"})
        code, _, err = self.file("07", "Widgets lose their colour")
        self.assertEqual(code, 0, err)
        st = self.read()
        for arm in m.ARMS:
            issues = st["repos"]["acme/widget-eval-07-%s" % arm]["issues"]
            self.assertEqual([(i["number"], i["title"], i["state"]) for i in issues[:6]], [(n, "placeholder", "closed") for n in range(1, 7)])
            self.assertTrue(all(i["body"] == "" for i in issues[:6]))
            opened = [i for i in issues if i["state"] == "open"]
            self.assertEqual([(i["number"], i["title"], i["body"]) for i in opened], [(7, "Widgets lose their colour", "The frozen text.")])
        # Filing again files nothing more.
        self.assertEqual(self.file("07", "Widgets lose their colour")[0], 0)
        self.assertEqual(len(self.read()["repos"]["acme/widget-eval-07-old"]["issues"]), 7)

    def test_a_mirror_holds_one_ref_and_no_commit_past_the_pinned_one(self):
        self.make("07")
        for arm in m.ARMS:
            bare = self.gitdir + "acme/widget-eval-07-%s.git" % arm
            self.assertEqual(sh(bare, "git", "for-each-ref", "--format=%(refname) %(objectname)"), "refs/heads/main " + self.pinned)
            reachable = set(sh(bare, "git", "rev-list", "--all").split())
            self.assertEqual(reachable, set(sh(self.clone, "git", "rev-list", self.pinned).split()))
            # Not even unreachable: every commit object in the mirror is the pinned one or before it.
            objects = sh(bare, "git", "cat-file", "--batch-all-objects", "--batch-check=%(objectname) %(objecttype)").split("\n")
            commits = {line.split()[0] for line in objects if line.endswith(" commit")}
            self.assertEqual(commits, reachable)
            self.assertNotIn(self.later, commits)
            self.assertNotIn(self.feature, commits)

    def test_make_copies_the_base_ruleset_disables_secret_workflows_and_enables_actions(self):
        self.make("20")
        st = self.read()
        for arm in m.ARMS:
            r = st["repos"]["acme/widget-eval-20-%s" % arm]
            self.assertEqual(r["disabled"], ["release.yml"])
            self.assertTrue(r["actions"]["enabled"])
            self.assertEqual(r["default_branch"], "main")
            (copied,) = r["rulesets"]
            self.assertEqual(copied["rules"], RULESET["rules"])
            self.assertNotIn("bypass_actors", copied)
            self.assertEqual(len(r["issues"]), 19)

    def test_make_resumes_and_refuses_a_mirror_holding_anything_but_placeholders(self):
        self.make("03")
        self.make("03")  # a second run changes nothing
        st = self.read()
        self.assertEqual(len(st["repos"]["acme/widget-eval-03-yard"]["rulesets"]), 1)
        self.assertEqual(len(st["repos"]["acme/widget-eval-03-yard"]["issues"]), 2)
        st["repos"]["acme/widget-eval-03-yard"]["issues"].append({"number": 3, "title": "stray", "body": "", "state": "open"})
        self.write(st)
        code, _, err = self.run_cmd(
            "make", "--product", PRODUCT, "--pair", "03", "--commit", self.pinned, "--clone", self.clone, "--git-base", self.gitdir
        )
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("not a placeholder", err)

    def test_filing_is_a_setup_fault_unless_issue_nn_is_the_open_ticket_on_both(self):
        self.make("07")
        st = self.read()
        # Something took number 7 on one mirror before the ticket was filed.
        st["repos"]["acme/widget-eval-07-old"]["issues"].append({"number": 7, "title": "stray", "body": "", "state": "open"})
        self.write(st)
        code, _, err = self.file("07", "Widgets lose their colour")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("widget-eval-07-old: issue #7", err)

    def test_filing_is_a_setup_fault_when_issue_nn_is_closed(self):
        self.make("07")
        self.assertEqual(self.file("07", "Widgets lose their colour")[0], 0)
        st = self.read()
        st["repos"]["acme/widget-eval-07-yard"]["issues"][6]["state"] = "closed"
        self.write(st)
        self.assertEqual(self.file("07", "Widgets lose their colour")[0], m.SETUP_FAULT)

    def test_check_needs_green_required_checks_and_a_shared_cache_on_both(self):
        self.make("20")

        def set_runs(conclusion, caches):
            st = self.read()
            for arm in m.ARMS:
                r = st["repos"]["acme/widget-eval-20-%s" % arm]
                r["check_runs"] = {self.pinned: [{"name": n, "status": "completed", "conclusion": conclusion} for n in ("test", "lint")]}
                r["caches"] = caches[arm]
            self.write(st)

        check = ("check", "--product", PRODUCT, "--pair", "20", "--commit", self.pinned)
        set_runs("success", {"old": ["cargo-abc"], "yard": ["cargo-abc", "x"]})
        code, out, err = self.run_cmd(*check)
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out), {"required": ["lint", "test"], "cache_keys": ["cargo-abc"]})
        set_runs("success", {"old": ["cargo-abc"], "yard": ["cargo-def"]})
        self.assertIn("no build cache", self.run_cmd(*check)[2])
        set_runs("failure", {"old": ["k"], "yard": ["k"]})
        self.assertEqual(self.run_cmd(*check)[0], m.SETUP_FAULT)

    def test_archive_archives_both_and_nothing_deletes(self):
        self.make("20")
        code, _, err = self.run_cmd("archive", "--product", PRODUCT, "--pair", "20")
        self.assertEqual(code, 0, err)
        st = self.read()
        self.assertTrue(all(st["repos"]["acme/widget-eval-20-%s" % a]["archived"] for a in m.ARMS))
        self.assertFalse(any("delete" in a.lower() for call in st["calls"] for a in call))
        with self.assertRaises(ValueError):
            m.gh("repo", "delete", "acme/widget-eval-20-old", "--yes")
        with self.assertRaises(ValueError):
            m.gh("api", "-X", "DELETE", "repos/acme/widget-eval-20-old")

    def test_a_pair_outside_config_is_refused(self):
        with self.assertRaises(SystemExit):
            self.run_cmd("archive", "--product", PRODUCT, "--pair", "7")


if __name__ == "__main__":
    unittest.main()
