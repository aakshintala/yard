"""Tests of bench_run.py and second_yardd.py against a fake world: no yardd, gh or
quota feed runs. Run: python3 -m unittest eval/test_bench_run.py (from yard/)."""
import contextlib
import importlib.util
import io
import json
import os
import re
import tempfile
import types
import unittest
import unittest.mock

HERE = os.path.dirname(os.path.abspath(__file__))


def load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


b = load("bench_run")
sy = load("second_yardd")

SUBS = ["claude", "codex"]
COMMIT = "a" * 40
PIN = "b" * 40

SUITE = """kind = "run"
step = "build"
tier = "normal"
host = "box"
seed = 7
quota_cap = "40%"   # of each provider's quota

[[configurations]]
name = "inc"
model = { model = "m-inc", family = "a", provider = "claude" }

[[configurations]]
name = "alt"
model = { model = "m-alt", family = "c", provider = "codex" }
"""

BASE = """database = "yard.db"
clones = "clones"
worktrees = "worktrees"

[[models.pool]]
model = "m-inc"
family = "a"
provider = "claude"

[[models.pool]]
model = "m-rev"
family = "b"
provider = "claude"
"""

TEMPLATE = '[repos."{repo}"]\nbase_branch = "main"\n'

SETTINGS = {"settings": [
    {"key": "models.build", "value": '["m-inc", "m-other"]', "file": "x", "set": None},
    {"key": "models.review", "value": '["m-rev"]', "file": "x", "set": None},
    {"key": "models.fix", "value": 'small = ["m-s"], normal = ["m-n"], deep = ["m-d"]', "file": "x", "set": None},
    {"key": "quota.feed", "value": '"http://x"', "file": "x", "set": None},
]}
LISTS = b.model_lists(SETTINGS)


def suite(text=SUITE, lists=LISTS, families=None):
    with tempfile.TemporaryDirectory() as d:
        with open(os.path.join(d, "suite.toml"), "w") as f:
            f.write(text)
        return b.load_suite(d, SUBS, lists, b.pool_families(BASE) if families is None else families)


def edit(old, new, text=SUITE):
    assert old in text, old
    return text.replace(old, new)


class Suite(unittest.TestCase):
    def refused(self, text, says, **kw):
        with self.assertRaises(b.Refused) as e:
            suite(text, **kw)
        self.assertIn(says, str(e.exception))

    def test_a_suite_that_keeps_section_3s_rules_loads(self):
        s = suite()
        self.assertEqual([c["name"] for c in s["configurations"]], ["inc", "alt"])
        self.assertEqual(s["configurations"][1]["model"], {"model": "m-alt", "family": "c", "provider": "codex"})
        self.assertEqual(s["cap"], 40.0)

    def test_a_review_suite_is_refused_at_load(self):
        self.refused(edit('kind = "run"', 'kind = "review"'), "a review suite is not run")

    def test_another_kind_is_refused(self):
        self.refused(edit('kind = "run"', 'kind = "walk"'), "is not run")

    def test_a_step_a_run_suite_does_not_take_is_refused(self):
        self.refused(edit('step = "build"', 'step = "review"'), "is not one of a run suite's steps")

    def test_a_tier_that_is_not_one_is_refused(self):
        self.refused(edit('tier = "normal"', 'tier = "huge"'), "tier 'huge'")

    def test_a_missing_or_bad_host_is_refused(self):
        self.refused(edit('host = "box"\n', ""), "is not one host's name")
        self.refused(edit('host = "box"', 'host = "a b"'), "is not one host's name")

    def test_a_seed_that_is_not_a_whole_number_is_refused(self):
        self.refused(edit("seed = 7", 'seed = "7"'), "seed")

    def test_a_quota_cap_that_is_not_a_percent_is_refused(self):
        for cap in ('"40"', '"0%"', '"140%"', "40"):
            self.refused(edit('quota_cap = "40%"', "quota_cap = %s" % cap), "quota_cap")

    def test_one_or_four_configurations_are_refused(self):
        one = SUITE.split("[[configurations]]")
        self.refused("[[configurations]]".join(one[:2]), "1 configurations")
        third = '\n[[configurations]]\nname = "c%d"\nmodel = { model = "m%d", family = "d", provider = "claude" }\n'
        self.refused(SUITE + third % (3, 3) + third % (4, 4), "4 configurations")

    def test_two_configurations_of_one_name_or_a_bad_name_are_refused(self):
        self.refused(edit('name = "alt"', 'name = "inc"'), "two configurations are named inc")
        self.refused(edit('name = "alt"', 'name = "a/b"'), "is not letters")

    def test_a_configuration_without_one_whole_model_is_refused(self):
        self.refused(edit(', provider = "codex" }', " }"), "is not one { model, family, provider }")
        self.refused(edit('name = "alt"', 'name = "alt"\neffort = "high"'), "a configuration is a name and one model")

    def test_a_configuration_on_a_provider_with_no_subscription_is_refused(self):
        self.refused(edit('provider = "codex"', 'provider = "metered"'), "has no subscription")

    def test_an_incumbent_that_is_not_the_live_first_entry_is_refused(self):
        self.refused(edit('model = "m-inc"', 'model = "m-new"'), "not the live first entry")

    def test_a_build_configuration_of_the_review_models_family_is_refused(self):
        self.refused(edit('family = "c"', 'family = "b"'), "a review must be by another family")

    def test_a_build_suite_whose_review_family_cannot_be_told_is_refused(self):
        self.refused(SUITE, "cannot be told", families={})

    def test_the_review_family_rule_is_for_build_alone(self):
        text = edit('step = "build"', 'step = "fix"', edit('model = "m-inc"', 'model = "m-n"'))
        self.assertEqual(suite(edit('family = "c"', 'family = "b"', text))["step"], "fix")

    def test_a_line_the_reader_does_not_take_is_refused_not_guessed(self):
        self.refused(SUITE + "[extra]\n", "is not read here")
        self.refused(SUITE.replace('seed = 7', 'seed = 7\nseed = 8'), "given twice")


class Models(unittest.TestCase):
    def test_live_lists_are_read_per_step_and_tier(self):
        self.assertEqual(LISTS[("build", "deep")], ["m-inc", "m-other"])
        self.assertEqual(LISTS[("fix", "small")], ["m-s"])
        self.assertEqual(LISTS[("fix", "deep")], ["m-d"])
        self.assertNotIn(("feed", "small"), LISTS)

    def test_each_instance_gets_one_model_per_step_and_tier(self):
        sets = dict(b.model_sets(LISTS, "build", "normal", "m-alt"))
        self.assertEqual(sets["models.build.normal"], "m-alt")
        self.assertEqual(sets["models.build.small"], "m-inc")
        self.assertEqual(sets["models.review.normal"], "m-rev")
        self.assertEqual(sets["models.fix.deep"], "m-d")
        self.assertEqual(len(sets), 9)

    def test_an_instance_config_is_the_base_with_one_lane_one_build_and_its_own_mirrors(self):
        text = b.instance_config(BASE, "box", ["o/r-1", "o/r-2"], TEMPLATE)
        self.assertTrue(text.startswith(BASE.rstrip("\n")))
        self.assertIn('[hosts."box"]\nlanes = 1\nbuilds = 1\n', text)
        self.assertEqual(re.findall(r'\[repos\."([^"]+)"\]', text), ["o/r-1", "o/r-2"])
        with self.assertRaises(b.Refused):
            b.instance_config(BASE + '[hosts."x"]\n', "box", [], TEMPLATE)
        with self.assertRaises(b.Refused):
            b.database_of('database = "/abs/yard.db"\n')


class FakeWorld:
    """The real yardd's caps, the instances, the mirrors and the quota feed, in memory."""

    def __init__(self, args, lowered_after=2, quota=None, lacks=None, close_after=1):
        self.args = args
        self.caps = {"lanes": 4, "builds": 3, "jobs": 10}
        self.lowered_after = lowered_after
        self.quota_readings = list(quota or [{"claude": 80.0, "codex": 90.0}])
        self.lacks = lacks or {}
        self.close_after = close_after
        self.calls, self.posts, self.said = [], [], []
        self.tickets = {}
        self.polls = 0
        self.clock = 1000.0

    def real(self, *argv):
        self.calls.append(("real",) + argv)
        if argv[0] == "settings":
            return SETTINGS
        if argv[0] == "post":
            self.posts.append(argv)
            return None
        if argv[0] == "caps":
            if "--lanes" in argv:
                self.caps = {"lanes": int(argv[argv.index("--lanes") + 1]), "builds": int(argv[argv.index("--builds") + 1]), "jobs": int(argv[argv.index("--jobs") + 1])}
            elif self.posts:
                self.polls += 1
                if self.polls > self.lowered_after:  # the coordinator, not the run, lowers them
                    self.caps = {"lanes": 2, "builds": 1, "jobs": 10}
            return {"host": "box", "asked": dict(self.caps), "effective": dict(self.caps)}
        raise AssertionError(argv)

    def inst(self, d, config, *argv, stdin=None):
        name = os.path.basename(d)
        self.calls.append(("inst", name) + argv)
        if argv[0] == "set":
            return None
        if argv[:2] == ("ticket", "new"):
            n = len(self.tickets) + 1
            self.tickets[n] = {"shows": 0, "repo": argv[3]}
            return {"id": "t-%d" % n, "state": "open"}
        if argv[:2] == ("ticket", "show"):
            t = self.tickets[int(argv[2][2:])]
            t["shows"] += 1
            return {"id": argv[2], "state": "closed" if t["shows"] >= self.close_after else "open"}
        raise AssertionError(argv)

    def make_mirror(self, repo, pin):
        self.calls.append(("make", repo, pin))

    def reach(self, repo):
        return self.lacks.get(repo, [])

    def build(self, d):
        self.calls.append(("build",))

    def start(self, d, config):
        with open(config) as f:
            self.calls.append(("start", os.path.basename(d), f.read()))

    def stop(self, d):
        self.calls.append(("stop", os.path.basename(d)))

    def file(self, repo, title, body):
        self.calls.append(("file", repo, title))
        return 1

    def archive(self, repo):
        self.calls.append(("archive", repo))

    def quota(self):
        return self.quota_readings.pop(0) if len(self.quota_readings) > 1 else self.quota_readings[0]

    def measure(self, db, repo):
        return {"arm": "yard", "repo": repo, "cost": 1.5}

    def step_of(self, db, ticket_id):
        return "build"

    def now(self):
        self.clock += 1
        return self.clock

    def sleep(self, secs):
        pass

    def say(self, text):
        self.said.append(text)

    def kinds(self, kind):
        return [c for c in self.calls if c[0] == kind]


class Run(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        t = self.tmp.name
        self.suite = os.path.join(t, "bench", "s1")
        os.makedirs(os.path.join(self.suite, "tasks"))
        self.put(os.path.join(self.suite, "suite.toml"), SUITE)
        picks = []
        for n in (5, 6):
            picks.append({"ticket": "t-%d" % n, "kind": "task", "pin": PIN})
            self.put(os.path.join(self.suite, "tasks", "t-%d.md" % n), "%s\n\n# Ticket %d\n\nDo the thing.\n" % (PIN, n))
        self.put(os.path.join(self.suite, "draw.json"), json.dumps({"picks": picks}))
        self.base = self.put(os.path.join(t, "base.toml"), BASE)
        self.template = self.put(os.path.join(t, "repo.toml"), TEMPLATE)
        with open(os.path.join(HERE, "config")) as f:
            cfg = json.load(f)
        cfg["bench"]["subscriptions"] = SUBS
        self.cfg = self.put(os.path.join(t, "config"), json.dumps(cfg))
        self.patterns = self.put(os.path.join(t, "patterns"), "")
        os.environ[b.bench_scan.ENV] = self.patterns
        self.addCleanup(os.environ.pop, b.bench_scan.ENV, None)

    def put(self, path, text):
        with open(path, "w") as f:
            f.write(text)
        return path

    def argv(self, *extra):
        return [self.suite, "--commit", COMMIT, "--config", self.cfg, "--product", "acme/yard", "--clone", "clone",
                "--run-dir", os.path.join(self.tmp.name, "run"), "--base-config", self.base, "--repo-template", self.template,
                "--agents-app", "1:k", "--reviewer-app", "2:k", "--quota-feed", "http://feed", "--from", "bench",
                "--run", "r1", "--poll-secs", "0", *extra]

    def go(self, *extra, **kw):
        holder = {}

        def world(args):
            holder["w"] = FakeWorld(args, **kw)
            return holder["w"]

        err = io.StringIO()
        with contextlib.redirect_stderr(err), unittest.mock.patch.object(b, "World", world):
            code = b.main(self.argv(*extra))
        return code, holder.get("w"), err.getvalue()

    def results(self, name="run.json"):
        with open(os.path.join(self.suite, "results", "r1", name)) as f:
            return json.load(f)

    def test_a_full_run_starts_an_instance_per_configuration_with_its_mirrors_and_models(self):
        code, w, err = self.go()
        self.assertEqual(code, 0, err)
        mirrors = sorted(c[1] for c in w.kinds("make"))
        self.assertEqual(mirrors, sorted("acme/yard-bench-s1-t-%d-%s" % (n, c) for n in (5, 6) for c in ("inc", "alt")))
        self.assertTrue(all(c[2] == PIN for c in w.kinds("make")))
        self.assertEqual(len(w.kinds("build")), 1)
        starts = {c[1]: c[2] for c in w.kinds("start")}
        self.assertEqual(sorted(starts), ["alt", "inc"])
        for conf, text in starts.items():
            self.assertIn('[hosts."box"]\nlanes = 1\nbuilds = 1', text)
            self.assertEqual(sorted(re.findall(r'\[repos\."([^"]+)"\]', text)), ["acme/yard-bench-s1-t-5-%s" % conf, "acme/yard-bench-s1-t-6-%s" % conf])
        sets = {(c[1], c[3]): c[4] for c in w.kinds("inst") if c[2] == "set"}
        self.assertEqual(sets[("inc", "models.build.normal")], '["m-inc"]')
        self.assertEqual(sets[("alt", "models.build.normal")], '["m-alt"]')
        self.assertEqual(sets[("alt", "models.review.normal")], '["m-rev"]')
        # Every instance starts and takes its models before any ticket is filed.
        first_ticket = next(i for i, c in enumerate(w.calls) if c[0] == "file")
        last_set = max(i for i, c in enumerate(w.calls) if c[0] == "inst" and c[2] == "set")
        self.assertLess(last_set, first_ticket)
        log = self.results()
        self.assertEqual(log["commit"], COMMIT)
        self.assertEqual(len(log["ran"]), 4)
        self.assertEqual(log["not_run"], [])
        self.assertEqual(log["quota_start"], {"claude": 80.0, "codex": 90.0})
        self.assertIn("quota_end", log)
        for n in (5, 6):
            for c in ("inc", "alt"):
                self.assertEqual(self.results("t-%d.%s.json" % (n, c))["repo"], "acme/yard-bench-s1-t-%d-%s" % (n, c))
        self.assertEqual(sorted(c[1] for c in w.kinds("archive")), mirrors)
        self.assertEqual(sorted(c[1] for c in w.kinds("stop")), ["alt", "inc"])

    def test_the_run_asks_once_waits_for_the_caps_and_sets_back_those_it_logged(self):
        code, w, err = self.go(lowered_after=5)
        self.assertEqual(code, 0, err)
        self.assertEqual(len(w.posts), 1)
        post = w.posts[0]
        self.assertEqual(post[post.index("--to") + 1], "coordinator")
        self.assertIn("2 lanes and 2 builds", post[post.index("--text") + 1])
        self.assertTrue(any("waiting" in s for s in w.said))
        sets_caps = [c for c in w.calls if c[:2] == ("real", "caps") and "--lanes" in c]
        self.assertEqual(len(sets_caps), 1)  # the set-back at the end, never a lowering
        self.assertEqual(w.caps, {"lanes": 4, "builds": 3, "jobs": 10})
        self.assertEqual(self.results()["caps_before"], {"lanes": 4, "builds": 3, "jobs": 10})
        first_start = next(i for i, c in enumerate(w.calls) if c[0] == "start")
        lowered = max(i for i, c in enumerate(w.calls) if c[:2] == ("real", "caps") and "--lanes" not in c)
        self.assertLess(lowered, first_start)

    def test_the_run_stops_at_quota_cap_recording_tickets_stopped_and_not_run(self):
        # The start reading, then one reading where claude dropped 45 points.
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 35.0, "codex": 88.0}]
        code, w, err = self.go(quota=quota, close_after=3)
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertEqual(log["cap_reached"], ["claude"])
        self.assertEqual(log["ran"], [])
        self.assertEqual(sorted((s["ticket"], s["configuration"], s["step"]) for s in log["stopped"]), [("t-5", "alt", "build"), ("t-5", "inc", "build")])
        self.assertEqual(sorted((n["ticket"], n["configuration"]) for n in log["not_run"]), [("t-6", "alt"), ("t-6", "inc")])
        self.assertEqual(log["quota_end"], {"claude": 35.0, "codex": 88.0})
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results", "r1", "t-5.inc.json")))
        self.assertEqual(w.caps, {"lanes": 4, "builds": 3, "jobs": 10})
        self.assertEqual(len(w.kinds("stop")), 2)
        self.assertEqual(len(w.kinds("archive")), 4)

    def test_spend_under_the_cap_does_not_stop_and_a_reset_counts_as_none(self):
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 45.0, "codex": 100.0}]
        code, _, err = self.go(quota=quota, close_after=2)
        self.assertEqual(code, 0, err)
        self.assertEqual(b.spend({"claude": 80.0, "codex": 90.0}, {"claude": 45.0, "codex": 100.0}), {"claude": 35.0, "codex": 0.0})

    def test_a_mirror_an_app_cannot_reach_is_listed_and_no_ticket_starts(self):
        lacks = {"acme/yard-bench-s1-t-6-alt": ["reviewer App"]}
        code, w, err = self.go(lacks=lacks)
        self.assertEqual(code, 2)
        self.assertIn("acme/yard-bench-s1-t-6-alt: reviewer App cannot reach it", err)
        self.assertEqual(w.kinds("build") + w.kinds("start") + w.kinds("file") + w.posts, [])
        self.assertEqual(self.results()["missing_access"], [{"mirror": "acme/yard-bench-s1-t-6-alt", "lacks": ["reviewer App"]}])

    def test_a_refused_suite_exits_2_before_anything_starts(self):
        self.put(os.path.join(self.suite, "suite.toml"), edit('kind = "run"', 'kind = "review"'))
        code, w, err = self.go()
        self.assertEqual(code, 2)
        self.assertIn("a review suite", err)
        self.assertEqual(w.kinds("make"), [])

    def test_commit_is_required_and_must_be_whole(self):
        argv = self.argv()
        del argv[1:3]
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as e:
            b.main(argv)
        self.assertEqual(e.exception.code, 2)
        code, _, err = self.go()  # sanity: the whole one runs
        self.assertEqual(code, 0, err)
        args = self.argv()
        args[2] = "abc123"
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(b.main(args, world=FakeWorld(None)), 2)

    def test_a_private_string_in_the_measures_fails_the_write(self):
        self.put(self.patterns, "secret-host\n")

        def leaky(db, repo):
            return {"repo": repo, "note": "ran on secret-host"}

        holder = {}

        def world(args):
            holder["w"] = FakeWorld(args)
            holder["w"].measure = leaky
            return holder["w"]

        with contextlib.redirect_stderr(io.StringIO()), unittest.mock.patch.object(b, "World", world), self.assertRaises(b.bench_scan.PatternsFault):
            b.main(self.argv())
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results", "r1", "t-5.inc.json")))
        self.assertEqual(len(holder["w"].kinds("stop")), 2)


class SecondYardd(unittest.TestCase):
    def test_start_runs_yardd_on_a_config_inside_its_dir_and_stop_ends_only_that_pid(self):
        with tempfile.TemporaryDirectory() as d:
            config = os.path.join(d, "yard.toml")
            open(config, "w").close()
            started = []

            def popen(argv, **kw):
                started.append((argv, kw))
                return types.SimpleNamespace(pid=4242, poll=lambda: None)

            statuses = iter([1, 0])
            sy.start(d, config, popen=popen, run=lambda *a, **k: types.SimpleNamespace(returncode=next(statuses)), sleep=lambda s: None)
            self.assertEqual(started[0][0], [sy.bin_path(d, "yardd"), "--config", config])
            self.assertNotIn("YARD_URL", started[0][1]["env"])
            killed = []
            alive = iter([None, ProcessLookupError()])

            def kill(pid, sig):
                killed.append((pid, sig))
                if sig == 0:
                    e = next(alive)
                    if e:
                        raise e

            self.assertTrue(sy.stop(d, kill=kill, sleep=lambda s: None))
            self.assertEqual(killed[0][0], 4242)
            self.assertTrue(all(pid == 4242 for pid, _ in killed))
            self.assertFalse(os.path.exists(os.path.join(d, sy.PIDFILE)))
            self.assertFalse(sy.stop(d, kill=kill))

    def test_start_refuses_a_config_outside_its_dir(self):
        with tempfile.TemporaryDirectory() as d, tempfile.NamedTemporaryFile() as f:
            with self.assertRaises(SystemExit):
                sy.start(d, f.name, popen=None, run=None, sleep=None)

    def test_the_instance_env_drops_the_real_yardds_address_and_config(self):
        env = sy.instance_env({"YARD_URL": "http://x", "YARD_CONFIG": "/c", "PATH": "/bin"})
        self.assertEqual(env, {"PATH": "/bin"})


if __name__ == "__main__":
    unittest.main()
