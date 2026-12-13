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
    out = {"name": args[2], "isArchived": repo(args[2])["archived"]}
elif args[:2] == ["repo", "create"]:
    if args[2] in st["repos"]:
        fail("exists")
    st["repos"][args[2]] = {"issues": [], "rulesets": [], "archived": False, "disabled": [], "check_runs": {}, "runs": {}, "caches": []}
    bare = os.path.join(os.environ["FAKE_GH_GIT"], args[2] + ".git")
    subprocess.run(["git", "init", "-q", "--bare", bare], check=True)
    # Logs, at each push, the repo's Actions state and the workflows disabled so far.
    hook = bare + "/hooks/pre-receive"
    with open(hook, "w") as f:
        f.write("#!%s\nimport json, os, sys\nst = json.load(open(os.environ['FAKE_GH_STATE']))['repos'][%r]\nrefs = [l.split()[2] for l in sys.stdin]\nopen(os.environ['FAKE_GH_STATE'] + '.pushes', 'a').write(json.dumps({'refs': refs, 'actions': st.get('actions', {}).get('enabled'), 'disabled': st['disabled'], 'default': st.get('default_branch')}) + '\\n')\n" % (sys.executable, args[2]))
    os.chmod(hook, 0o755)
    print("https://github.com/" + args[2]); sys.exit(save() or 0)
elif args[:2] == ["repo", "unarchive"]:
    repo(args[2])["archived"] = False
    sys.exit(save() or 0)
elif args[:2] == ["repo", "archive"]:
    repo(args[2])["archived"] = True
    print("Archived repository " + args[2]); sys.exit(save() or 0)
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
    elif tail == ["git", "refs"] and method == "POST":
        subprocess.run(["git", "-C", os.path.join(os.environ["FAKE_GH_GIT"], name + ".git"), "update-ref", data["ref"], data["sha"]], check=True)
    elif tail == ["pulls"]:
        out = [[p for p in r.get("pulls", []) if p["state"] == "open"]]
    elif tail[:1] == ["pulls"] and method == "PATCH":
        next(p for p in r["pulls"] if p["number"] == int(tail[1])).update(data)
    elif tail[:1] == ["issues"] and tail[2:] == ["comments"] and method == "POST":
        r.setdefault("comments", []).append({"issue": int(tail[1]), "body": data["body"]})
    elif tail == ["actions", "permissions"]:
        r["actions"] = data
    elif tail[:2] == ["actions", "workflows"]:
        r["disabled"].append(tail[2])
    elif tail == ["actions", "caches"]:
        out = [{"actions_caches": [{"key": k} for k in r["caches"]]}]
    elif tail == ["actions", "runs"]:
        out = [{"workflow_runs": r["runs"].get(query.split("head_sha=")[1].split("&")[0], [])}]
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
        # The pairs these tests make outside a draw take their pin from config's pins.
        with open(os.path.join(HERE, "config")) as f:
            cfg = json.load(f)
        cfg["pins"] = {p: self.pinned for p in ("03", "07", "20")}
        self.cfg = os.path.join(t, "config")
        with open(self.cfg, "w") as f:
            json.dump(cfg, f)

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
            code = m.main(["--config", self.cfg, *argv])
        return code, out.getvalue(), err.getvalue()

    def make(self, pair):
        code, out, err = self.run_cmd(
            "make", "--product", PRODUCT, "--pair", pair, "--clone", self.clone, "--git-base", self.gitdir
        )
        self.assertEqual(code, 0, err)
        return json.loads(out)

    def file(self, pair, title):
        with open(os.path.join(self.tmp.name, "%s.md" % pair), "w") as f:
            f.write("# %s\n\nThe frozen text.\n" % title)
        return self.run_cmd("file", "--product", PRODUCT, "--pair", pair, "--dir", self.tmp.name)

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
            "make", "--product", PRODUCT, "--pair", "03", "--clone", self.clone, "--git-base", self.gitdir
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

    def check_state(self, conclusion="success", caches=None, runs=True, app=None):
        st = self.read()
        for arm in m.ARMS:
            r = st["repos"]["acme/widget-eval-20-%s" % arm]
            r["check_runs"] = {self.pinned: [{"name": n, "status": "completed", "conclusion": conclusion, **({"app": {"id": app}} if app else {})} for n in ("test", "lint")]}
            r["runs"] = {self.pinned: [{"path": ".github/workflows/ci.yml", "status": "completed", "conclusion": conclusion}] if runs else []}
            r["caches"] = (caches or {"old": ["k"], "yard": ["k"]})[arm]
        self.write(st)

    CHECK = ("check", "--product", PRODUCT, "--pair", "20", "--clone", "CLONE")

    def check(self):
        return self.run_cmd(*[self.clone if a == "CLONE" else a for a in self.CHECK])

    def test_check_needs_green_required_checks_and_a_shared_cache_on_both(self):
        self.make("20")
        self.check_state(caches={"old": ["cargo-abc"], "yard": ["cargo-abc", "x"]})
        code, out, err = self.check()
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out), {"required": ["lint", "test"], "cache_keys": ["cargo-abc"]})
        self.check_state(caches={"old": ["cargo-abc"], "yard": ["cargo-def"]})
        self.assertIn("no build cache", self.check()[2])
        self.check_state("failure")
        self.assertEqual(self.check()[0], m.SETUP_FAULT)

    def test_check_waits_for_a_first_push_workflow_that_has_not_appeared(self):
        # The required jobs are done, but ci.yml (which runs on push) has no run yet.
        self.make("20")
        self.check_state(runs=False)
        code, _, err = self.check()
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn(".github/workflows/ci.yml", err)
        # A run still going also holds the pair.
        self.check_state()
        st = self.read()
        st["repos"]["acme/widget-eval-20-yard"]["runs"][self.pinned][0]["status"] = "in_progress"
        self.write(st)
        self.assertIn("not finished", self.check()[2])

    def test_check_does_not_take_another_apps_check_for_one_pinned_to_an_app(self):
        pinned = json.loads(json.dumps(RULESET))
        pinned["rules"][1]["parameters"]["required_status_checks"][0]["integration_id"] = 15368
        st = self.read()
        st["repos"][PRODUCT]["rulesets"] = [pinned]
        self.write(st)
        self.make("20")
        self.check_state(app=999)
        code, _, err = self.check()
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("required and not green ['test']", err)
        self.check_state(app=15368)
        self.assertEqual(self.check()[0], 0)

    def test_actions_are_off_until_the_workflows_that_read_secrets_are_disabled(self):
        # Every push to a mirror happens before its first run can start a secret workflow:
        # Actions off for the staging push, release.yml disabled, Actions on for the base push.
        self.make("20")
        with open(self.state + ".pushes") as f:
            pushes = [json.loads(line) for line in f]
        base = [p for p in pushes if p["refs"] == ["refs/heads/main"]]
        stage = [p for p in pushes if p["refs"] == ["refs/heads/eval-20-stage"]]
        self.assertEqual(len(base), 2)
        self.assertEqual(len(stage), 4)  # two staging pushes, two removals
        self.assertEqual([p["actions"] for p in stage], [False, True, False, True])
        self.assertEqual([p["disabled"] for p in stage][::2], [[], []])
        self.assertTrue(all(p["actions"] is True and p["disabled"] == ["release.yml"] for p in base))
        # The staging branch is gone: each mirror ends with one ref.
        for arm in m.ARMS:
            bare = self.gitdir + "acme/widget-eval-20-%s.git" % arm
            self.assertEqual(sh(bare, "git", "for-each-ref", "--format=%(refname)"), "refs/heads/main")

    def test_a_ruleset_is_chosen_by_what_it_covers(self):
        c = m.covers
        rs = lambda inc, exc=(): {"target": "branch", "conditions": {"ref_name": {"include": list(inc), "exclude": list(exc)}}}
        self.assertTrue(c(rs(["refs/heads/*"]), "main"))
        self.assertTrue(c(rs(["refs/heads/ma*"]), "main"))
        self.assertTrue(c(rs(["~DEFAULT_BRANCH"]), "main"))
        self.assertFalse(c(rs(["refs/heads/*"]), "feature/x"))
        self.assertTrue(c(rs(["refs/heads/**"]), "feature/x"))
        self.assertFalse(c(rs(["~ALL"], ["refs/heads/main"]), "main"))
        self.assertFalse(c(rs(["~ALL"], ["~DEFAULT_BRANCH"]), "main"))
        self.assertFalse(c(rs(["refs/heads/release/*"]), "main"))
        self.assertTrue(c(rs(["~ALL"], ["refs/heads/other"]), "main"))
        self.assertFalse(c(dict(rs(["~ALL"]), target="tag"), "main"))

    def test_make_copies_a_wildcard_ruleset_and_skips_one_that_excludes_the_base(self):
        wild = json.loads(json.dumps(RULESET))
        wild["conditions"]["ref_name"]["include"] = ["refs/heads/*"]
        skipped = dict(json.loads(json.dumps(RULESET)), id=8, name="other")
        skipped["conditions"]["ref_name"] = {"include": ["~ALL"], "exclude": ["refs/heads/main"]}
        st = self.read()
        st["repos"][PRODUCT]["rulesets"] = [wild, skipped]
        self.write(st)
        self.make("20")
        (copied,) = self.read()["repos"]["acme/widget-eval-20-old"]["rulesets"]
        self.assertEqual(copied["name"], "main")

    def test_make_refuses_a_placeholder_with_a_body(self):
        self.make("03")
        st = self.read()
        st["repos"]["acme/widget-eval-03-old"]["issues"][0]["body"] = "text"
        self.write(st)
        code, _, err = self.run_cmd(
            "make", "--product", PRODUCT, "--pair", "03", "--clone", self.clone, "--git-base", self.gitdir
        )
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("empty body", err)

    def test_filing_is_a_setup_fault_when_one_mirrors_body_differs_from_the_frozen_text(self):
        self.make("07")
        self.assertEqual(self.file("07", "Widgets lose their colour")[0], 0)
        st = self.read()
        st["repos"]["acme/widget-eval-07-yard"]["issues"][6]["body"] = "Edited text."
        self.write(st)
        code, _, err = self.file("07", "Widgets lose their colour")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("widget-eval-07-yard: issue #7", err)

    def test_gh_drops_the_output_of_commands_that_print_no_json(self):
        # `gh repo create` prints the URL; parsing it as JSON would fail after the first mirror.
        self.assertIsNone(m.gh("repo", "create", "acme/widget-eval-99-old", "--public"))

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

    def test_drawn_pairs_take_their_own_pins_from_the_draw_and_an_undrawn_pair_its_pin_from_config(self):
        base = sh(self.clone, "git", "rev-parse", self.pinned + "^")
        run = os.path.join(self.tmp.name, "run1")
        os.mkdir(run)
        with open(os.path.join(run, "draw.json"), "w") as f:
            json.dump({"pairs": {"01": {"issue": 400, "pin": base}, "02": {"issue": 401, "pin": self.pinned}}}, f)
        for pair in ("01", "02", "20"):
            code, out, err = self.run_cmd("make", "--product", PRODUCT, "--pair", pair, "--dir", run, "--clone", self.clone, "--git-base", self.gitdir)
            self.assertEqual(code, 0, err)
        want = {"01": base, "02": self.pinned, "20": self.pinned}
        for pair, commit in want.items():
            for arm in m.ARMS:
                bare = self.gitdir + "acme/widget-eval-%s-%s.git" % (pair, arm)
                self.assertEqual(sh(bare, "git", "rev-parse", "refs/heads/main"), commit, (pair, arm))
        self.assertNotEqual(want["01"], want["02"])
        # A pair neither drawn nor pinned in config has no pin.
        with self.assertRaises(SystemExit) as e:
            self.run_cmd("make", "--product", PRODUCT, "--pair", "04", "--dir", run, "--clone", self.clone, "--git-base", self.gitdir)
        self.assertIn("pair 04 has no pin", str(e.exception))

    def test_a_pair_outside_config_is_refused(self):
        with self.assertRaises(SystemExit):
            self.run_cmd("archive", "--product", PRODUCT, "--pair", "7")

    def bench(self, *argv):
        return self.run_cmd(*argv, "--product", PRODUCT, "--suite", "s1", "--ticket", "t-5", "--configuration", "inc")

    REPO = "acme/widget-bench-s1-t-5-inc"

    def make_bench(self, run="r1"):
        return self.bench("bench-make", "--run", run, "--commit", self.pinned, "--clone", self.clone, "--git-base", self.gitdir)

    def branches(self):
        return sh(self.gitdir + self.REPO + ".git", "git", "for-each-ref", "--format=%(refname)").split("\n")

    def test_a_bench_mirror_is_named_by_suite_ticket_and_configuration_and_holds_the_pin_on_the_run_branch(self):
        code, out, err = self.make_bench()
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["repo"], self.REPO)
        bare = self.gitdir + self.REPO + ".git"
        self.assertEqual(sorted(self.branches()), ["refs/heads/bench/r1", "refs/heads/main"])
        self.assertEqual(sh(bare, "git", "rev-parse", "refs/heads/main"), self.pinned)
        self.assertEqual(sh(bare, "git", "rev-parse", "refs/heads/bench/r1"), self.pinned)
        st = self.read()["repos"][self.REPO]
        self.assertEqual(st["default_branch"], "bench/r1")
        self.assertEqual(st["issues"], [])  # no placeholders
        self.assertEqual([r["name"] for r in st["rulesets"]], ["main"])
        with self.assertRaises(SystemExit):
            m.bench_mirror(PRODUCT, "s 1", "t-5", "inc")

    def test_a_second_run_reuses_the_archived_mirror_and_leaves_the_first_runs_branch_and_pulls_alone(self):
        self.make_bench("r1")
        bare = self.gitdir + self.REPO + ".git"
        sh(bare, "git", "fetch", "-q", self.clone, self.later)
        sh(bare, "git", "update-ref", "refs/heads/bench/r1", self.later)  # the first run's merge landed
        st = self.read()
        st["repos"][self.REPO]["archived"] = True
        st["repos"][self.REPO]["pulls"] = [{"number": 3, "state": "open"}, {"number": 4, "state": "closed"}]
        self.write(st)
        code, out, err = self.make_bench("r2")
        self.assertEqual(code, 0, err)
        st = self.read()
        r = st["repos"][self.REPO]
        self.assertFalse(r["archived"])
        self.assertEqual(r["default_branch"], "bench/r2")
        self.assertEqual(sorted(self.branches()), ["refs/heads/bench/r1", "refs/heads/bench/r2", "refs/heads/main"])
        self.assertEqual(sh(bare, "git", "rev-parse", "refs/heads/bench/r1"), self.later)
        self.assertEqual(sh(bare, "git", "rev-parse", "refs/heads/bench/r2"), self.pinned)
        self.assertEqual([p["state"] for p in r["pulls"]], ["closed", "closed"])
        self.assertEqual([(c["issue"], "r2" in c["body"]) for c in r["comments"]], [(3, True)])
        self.assertEqual(len(r["rulesets"]), 1)
        self.assertEqual(json.loads(out)["closed_pulls"], [3])
        self.assertFalse(any("delete" in a.lower() or "--force" in a or a == "-f" for call in st["calls"] for a in call))

    def test_a_run_whose_branch_exists_is_refused_and_a_mirror_at_another_commit_is_a_setup_fault(self):
        self.make_bench("r1")
        self.assertTrue(m.branch_exists(self.REPO, "r1", self.gitdir))
        self.assertFalse(m.branch_exists(self.REPO, "r2", self.gitdir))
        self.assertFalse(m.branch_exists("acme/nothing", "r1", self.gitdir))
        code, _, err = self.make_bench("r1")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("already has the branch bench/r1", err)
        code, _, err = self.run_cmd("bench-make", "--run", "r3", "--commit", self.later, "--clone", self.clone, "--git-base", self.gitdir, "--product", PRODUCT, "--suite", "s1", "--ticket", "t-5", "--configuration", "inc")
        self.assertEqual(code, m.SETUP_FAULT)
        self.assertIn("not the suite's pin", err)

    def test_a_run_id_that_cannot_be_a_branch_name_is_refused(self):
        for bad in ("../x", "a/b", ".hidden", "a..b", ""):
            with self.assertRaises(SystemExit, msg=bad):
                m.run_branch(bad)

    def test_filing_a_bench_ticket_files_a_new_issue_each_run_and_once_within_a_run(self):
        self.make_bench("r1")
        first = m.file_bench(self.REPO, "Fix it", "body\n", "r1")
        self.assertEqual(m.file_bench(self.REPO, "Fix it", "body\n", "r1"), first)
        second = m.file_bench(self.REPO, "Fix it", "body\n", "r2")
        self.assertNotEqual(first, second)
        issues = self.read()["repos"][self.REPO]["issues"]
        self.assertEqual(len(issues), 2)
        self.assertIn("bench run: r1", issues[0]["body"])
        with self.assertRaises(m.SetupFault):
            m.file_bench(self.REPO, "Another title", "body\n", "r1")

    def test_bench_archive_archives_the_mirror(self):
        self.make_bench()
        code, _, err = self.bench("bench-archive")
        self.assertEqual(code, 0, err)
        self.assertTrue(self.read()["repos"][self.REPO]["archived"])


if __name__ == "__main__":
    unittest.main()
