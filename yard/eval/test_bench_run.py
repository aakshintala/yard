"""Tests of bench_run.py and second_yardd.py against a fake world: no yardd, gh or
quota feed runs, but for the feed and App readers, which run against a local server. Run:
python3 -m unittest eval/test_bench_run.py (from yard/)."""
import contextlib
import http.server
import importlib.util
import io
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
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

[github.agents]
app_id = 11
key_path = "keys/agents.pem"

[github.reviewer]
app_id = 22
key_path = "/abs/reviewer.pem"

[[models.pool]]
model = "m-inc"
family = "a"
provider = "claude"

[[models.pool]]
model = "m-rev"
family = "b"
provider = "claude"
"""

TEMPLATE = '[repos."{repo}"]\nbase_branch = "{branch}"\n'

SETTINGS = {"settings": [
    {"key": "models.build", "value": '["m-inc", "m-other"]', "file": "x", "set": None},
    {"key": "models.review", "value": '["m-rev"]', "file": "x", "set": None},
    {"key": "models.fix", "value": 'small = ["m-s"], normal = ["m-n"], deep = ["m-d"]', "file": "x", "set": None},
    {"key": "quota.feed", "value": '"http://x"', "file": "x", "set": None},
]}
LISTS = b.model_lists(SETTINGS)
POOL = b.pool_entries(BASE)


def suite(text=SUITE, lists=LISTS, families=None, pool=POOL):
    with tempfile.TemporaryDirectory() as d:
        with open(os.path.join(d, "suite.toml"), "w") as f:
            f.write(text)
        return b.load_suite(d, SUBS, lists, b.pool_families(BASE) if families is None else families, pool)


def read(path):
    with open(path) as f:
        return f.read()


def edit(old, new, text=SUITE):
    assert old in text, old
    return text.replace(old, new)


REVIEW_SUITE = edit('step = "build"', 'step = "review"', edit('kind = "run"', 'kind = "review"', SUITE.replace('model = "m-inc", family = "a"', 'model = "m-rev", family = "b"')))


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

    def test_a_review_suite_loads_with_the_review_step(self):
        s = suite(REVIEW_SUITE)
        self.assertEqual((s["kind"], s["step"]), ("review", "review"))

    def test_a_review_suite_of_another_step_is_refused(self):
        self.refused(edit('step = "review"', 'step = "build"', REVIEW_SUITE), "is not one of a review suite's steps")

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

    def test_an_incumbent_that_is_not_the_first_entry_is_refused(self):
        self.refused(edit('model = "m-inc"', 'model = "m-new"'), "is the incumbent")

    def test_a_build_configuration_of_the_review_models_family_is_refused(self):
        self.refused(edit('family = "c"', 'family = "b"'), "a review must be by another family")

    def test_a_build_suite_whose_review_family_cannot_be_told_is_refused(self):
        self.refused(SUITE, "cannot be told", families={})

    def test_a_review_configuration_of_the_build_models_family_is_refused(self):
        # bench.md section 3: a review suite's models differ from the build model's family
        # (the base config's first build model, m-inc, family a).
        self.refused(edit('family = "c"', 'family = "a"', REVIEW_SUITE), "a review must be by another family")

    def test_a_review_suite_whose_build_family_cannot_be_told_is_refused(self):
        self.refused(REVIEW_SUITE, "cannot be told", families={})

    def test_the_review_family_rule_is_for_build_alone(self):
        text = edit('step = "build"', 'step = "fix"', edit('model = "m-inc"', 'model = "m-n"'))
        self.assertEqual(suite(edit('family = "c"', 'family = "b"', text), pool={})["step"], "fix")

    def test_a_line_the_reader_does_not_take_is_refused_not_guessed(self):
        self.refused(SUITE + "[extra]\n", "is not read here")
        self.refused(SUITE.replace('seed = 7', 'seed = 7\nseed = 8'), "given twice")

    def test_a_model_the_pool_lists_as_another_family_or_provider_is_refused(self):
        # The instance's `yard set` takes family and provider from the pool: a suite that
        # says otherwise would pass the review-family or subscription rule on a false label.
        self.refused(edit('family = "a"', 'family = "z"'), "lists it as a")
        self.refused(edit('model = { model = "m-inc", family = "a", provider = "claude" }', 'model = { model = "m-inc", family = "a", provider = "codex" }'), "lists it as claude")

    def test_a_pool_entry_with_no_provider_draws_on_model_colon_name(self):
        # yard's pool takes `model:<name>` for an entry that names no provider: a suite that
        # labels that model with a subscribed provider is refused.
        pool = {"m-inc": {"family": "a", "provider": None}, "m-alt": {"family": "c", "provider": None}}
        with self.assertRaises(b.Refused) as e:
            b.check_suite(b.parse_suite(SUITE), ["claude", "codex"], pool=pool)
        self.assertIn("lists it as model:m-inc", str(e.exception))
        ok = {"m-inc": {"family": "a", "provider": "claude"}, "m-alt": {"family": "c", "provider": "codex"}}
        b.check_suite(b.parse_suite(SUITE), ["claude", "codex"], pool=ok)

    def test_a_model_the_pool_does_not_list_is_taken_as_the_suite_gives_it(self):
        self.assertEqual(suite()["configurations"][1]["model"]["model"], "m-alt")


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
        text = b.instance_config(BASE, "box", ["o/r-1", "o/r-2"], TEMPLATE, "bench/r1")
        self.assertTrue(text.startswith(BASE.rstrip("\n")))
        self.assertIn('[hosts."box"]\nlanes = 1\nbuilds = 1\n', text)
        self.assertEqual(re.findall(r'\[repos\."([^"]+)"\]', text), ["o/r-1", "o/r-2"])
        self.assertEqual(text.count('base_branch = "bench/r1"'), 2)
        with self.assertRaises(b.Refused):
            b.instance_config(BASE + '[hosts."x"]\n', "box", [], TEMPLATE, "bench/r1")
        with self.assertRaises(b.Refused):
            b.instance_config(BASE, "box", [], '[repos."{repo}"]\nbase_branch = "main"\n', "bench/r1")
        with self.assertRaises(b.Refused):
            b.database_of('database = "/abs/yard.db"\n')

    def test_a_suite_model_the_base_pool_lacks_is_added_to_the_instance_pool(self):
        extra = [c["model"] for c in suite()["configurations"] if c["model"]["model"] not in POOL]
        self.assertEqual([m["model"] for m in extra], ["m-alt"])
        text = b.instance_config(BASE, "box", [], TEMPLATE, "bench/r1", extra)
        self.assertIn('[[models.pool]]\nmodel = "m-alt"\nfamily = "c"\nprovider = "codex"\n', text)
        self.assertEqual(text.count('model = "m-inc"'), 1)  # one the pool lists is not added twice

    def test_app_keys_are_made_absolute_against_the_base_configs_directory(self):
        self.assertEqual(b.app_spec(BASE, "/etc/b", "agents"), "11:/etc/b/keys/agents.pem")
        self.assertEqual(b.app_spec(BASE, "/etc/b", "reviewer"), "22:/abs/reviewer.pem")
        text = b.absolute_keys(BASE, "/etc/b")
        self.assertIn('key_path = "/etc/b/keys/agents.pem"', text)
        self.assertIn('key_path = "/abs/reviewer.pem"', text)
        with self.assertRaises(b.Refused):
            b.app_spec('[github.agents]\napp_id = 1\nkey_credential = "k"\n', "/etc/b", "agents")

    def test_the_lists_are_read_by_the_commits_own_yard_on_the_base_config(self):
        seen = {}

        def yard(d, config, *args, **kw):
            seen.update(d=d, args=args, text=read(config))
            return types.SimpleNamespace(returncode=0, stdout=json.dumps(SETTINGS), stderr="")

        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.object(b.second_yardd, "yard", yard):
            self.assertEqual(b.World(None).lists(d, BASE, "box", TEMPLATE), LISTS)
        self.assertEqual(seen["d"], d)
        self.assertEqual(seen["args"], ("--json", "settings", "--direct"))
        self.assertTrue(seen["text"].startswith(BASE.rstrip("\n")))
        self.assertIn('[hosts."box"]', seen["text"])  # a config needs a host and a repo to load
        self.assertIn('[repos."bench/lists"]', seen["text"])

    def test_product_comes_from_the_clones_origin(self):
        for url in ("git@github.com:acme/yard.git", "https://github.com/acme/yard.git", "https://github.com/acme/yard", "ssh://git@github.com/acme/yard.git"):
            self.assertEqual(b.product_of(url), "acme/yard")
        with self.assertRaises(b.Refused):
            b.product_of("/local/path/yard")


class Isolation(unittest.TestCase):
    def refused(self, text, says):
        with self.assertRaises(b.Refused) as e:
            b.check_isolation(text)
        self.assertIn(says, str(e.exception))

    def test_a_base_that_keeps_every_path_inside_the_instance_passes(self):
        b.check_isolation(BASE + '[jobs]\nstate = "jobs"\n[service]\nsocket = "yardd.sock"\n')

    def test_an_absolute_or_climbing_path_is_refused(self):
        self.refused(BASE.replace('clones = "clones"', 'clones = "/srv/clones"'), "clones")
        self.refused(BASE.replace('worktrees = "worktrees"', 'worktrees = "../worktrees"'), "worktrees")
        self.refused(BASE + '[service]\nsocket = "/run/yardd.sock"\n', "service.socket")
        # A tilde path, split so NoHostNames in test_measure.py does not read it as a home path.
        self.refused(BASE + '[jobs]\nstate = "~' '/jobs"\n', "jobs.state")
        self.refused(BASE + '[service]\nbackup_dir = "/backups"\n', "service.backup_dir")

    def test_a_client_url_or_a_fixed_listen_address_is_refused(self):
        self.refused(BASE + '[client]\nurl = "http://127.0.0.1:7878"\n', "client")
        self.refused(BASE + '[console]\nlisten = "127.0.0.1:7879"\n', "console")
        self.refused(BASE + '[service]\nworker_listen = "0.0.0.0:9000"\n', "worker_listen")

    def test_a_path_set_under_another_table_is_not_taken_for_an_instance_path(self):
        b.check_isolation(BASE + '[other]\nsocket = "/abs"\n')


class Feed(unittest.TestCase):
    """read_feed and app_reaches against a local server: no network."""

    def serve(self, handler):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return "http://127.0.0.1:%d" % server.server_address[1]

    def test_the_feed_gives_each_providers_tightest_limit_and_drops_a_non_number(self):
        body = {"claude": {"limits": [{"percent_left": 70}, {"percent_left": 55.5}]}, "codex": {"percent_left": 90},
                "cursor": {"percent_left": "n/a"}, "x": {"percent_left": True}, "y": {"limits": []}, "z": 3}

        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                data = json.dumps(body).encode()
                self.send_response(200)
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *a):
                pass

        self.assertEqual(b.read_feed(self.serve(H) + "/feed"), {"claude": 55.5, "codex": 90.0})

    def test_a_feed_that_is_not_json_or_does_not_answer_raises(self):
        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"<html>")

            def log_message(self, *a):
                pass

        with self.assertRaises(ValueError):
            b.read_feed(self.serve(H))

    @unittest.skipUnless(shutil.which("openssl"), "needs openssl")
    def test_an_app_reaches_a_repo_when_github_answers_its_signed_token_with_200(self):
        import base64
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d)
        key, pub = os.path.join(d, "k.pem"), os.path.join(d, "p.pem")
        subprocess.run(["openssl", "genrsa", "-out", key, "2048"], check=True, capture_output=True)
        subprocess.run(["openssl", "rsa", "-in", key, "-pubout", "-out", pub], check=True, capture_output=True)
        seen = []

        class H(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append((self.path, self.headers.get("Authorization")))
                code = {"/repos/o/yes/installation": 200, "/repos/o/no/installation": 404}.get(self.path, 500)
                self.send_response(code)
                self.end_headers()

            def log_message(self, *a):
                pass

        api = self.serve(H)
        spec = "123:" + key
        self.assertTrue(b.app_reaches(spec, "o/yes", api))
        self.assertFalse(b.app_reaches(spec, "o/no", api))
        with self.assertRaises(b.urllib.error.HTTPError):
            b.app_reaches(spec, "o/boom", api)
        head, body, sig = seen[0][1].split("Bearer ")[1].split(".")
        pad = lambda s: s + "=" * (-len(s) % 4)
        self.assertEqual(json.loads(base64.urlsafe_b64decode(pad(body)))["iss"], "123")
        raw = os.path.join(d, "sig")
        with open(raw, "wb") as f:
            f.write(base64.urlsafe_b64decode(pad(sig)))
        ok = subprocess.run(["openssl", "dgst", "-sha256", "-verify", pub, "-signature", raw], input=("%s.%s" % (head, body)).encode(), capture_output=True)
        self.assertEqual(ok.returncode, 0, ok.stderr)


class Stop(unittest.TestCase):
    RULE = {"initial_cost_usd": 40, "median_factor": 3, "wait_hours": 24, "wait_exempt": ["own_limit", "spend", "backoff"]}

    def test_the_limit_is_the_fixed_one_until_three_tickets_have_ended_then_three_times_the_median(self):
        self.assertEqual(b.stop_limit(self.RULE, []), 40)
        self.assertEqual(b.stop_limit(self.RULE, [1.0, 2.0]), 40)
        self.assertEqual(b.stop_limit(self.RULE, [1.0, 2.0, 9.0]), 6.0)
        self.assertEqual(b.stop_limit(self.RULE, [0.0, 0.0, 0.0]), 40)

    def test_a_ticket_over_the_limit_stops_and_one_at_it_does_not(self):
        shown = lambda usd, est=0: {"spent": {"cost_usd": usd, "estimated_usd": est}}
        self.assertIsNone(b.stop_reason(self.RULE, shown(40), [], 0))
        self.assertIn("over the limit", b.stop_reason(self.RULE, shown(30, 10.5), [], 0))
        self.assertIn("over the limit of 3.00", b.stop_reason(self.RULE, shown(3.5), [1.0, 1.0, 1.0], 0))
        self.assertIsNone(b.stop_reason(self.RULE, {"spent": {"cost_usd": None}}, [], 0))

    def test_a_wait_of_a_day_on_anything_but_quota_stops_it(self):
        now = 1_000_000.0
        wait = lambda reason, hours: {"waiting": {"reason": reason, "since": (now - hours * 3600) * 1000}}
        self.assertIn("waited 24 hours on ci", b.stop_reason(self.RULE, wait("ci", 25), [], now))
        self.assertIsNone(b.stop_reason(self.RULE, wait("ci", 23), [], now))
        for exempt in ("own_limit", "spend", "backoff"):
            self.assertIsNone(b.stop_reason(self.RULE, wait(exempt, 72), [], now))
        self.assertIsNone(b.stop_reason(self.RULE, {"waiting": None}, [], now))

    def test_a_rule_missing_from_the_config_is_refused(self):
        with self.assertRaises(b.Refused):
            b.stop_rule({})
        with self.assertRaises(b.Refused):
            b.stop_rule({"stop": {"initial_cost_usd": 40}})


class Spend(unittest.TestCase):
    def test_spend_is_the_drop_and_a_reset_counts_as_none(self):
        self.assertEqual(b.spend({"claude": 80.0, "codex": 90.0}, {"claude": 45.0, "codex": 100.0}), {"claude": 35.0, "codex": 0.0})

    def test_a_provider_with_no_reading_is_not_no_spend(self):
        with self.assertRaises(b.QuotaUnread):
            b.spend({"claude": 80.0, "codex": 90.0}, {"claude": 80.0}, {"claude", "codex"})
        with self.assertRaises(b.QuotaUnread):
            b.spend({"claude": 80.0}, {"claude": 80.0, "codex": 90.0}, {"claude", "codex"})
        self.assertEqual(b.spend({"claude": 80.0, "codex": 90.0}, {"claude": 70.0}, {"claude"}), {"claude": 10.0})


class FakeWorld:
    """The real yardd's caps, the instances, the mirrors and the quota feed, in memory."""

    def __init__(self, args, lowered_after=2, quota=None, lacks=None, close_after=1, taken=(), questions=False, extra_show=None, fail=()):
        self.args = args
        self.caps = {"lanes": 4, "builds": 3, "jobs": 10}
        self.lowered_after = lowered_after
        self.quota_readings = list(quota or [{"claude": 80.0, "codex": 90.0}])
        self.lacks = lacks or {}
        self.close_after = close_after
        self.taken = set(taken)
        self.asking = questions
        self.extra_show = extra_show or (lambda n, shows: {})
        self.fail = set(fail)  # "stop:inc", "archive:<repo>", "measure:<repo>", "make:<repo>", "build"
        self.calls, self.posts, self.said = [], [], []
        self.tickets, self.files, self.answers = {}, [], []
        self.polls = 0
        self.after = 0  # the instance's ids start past this (start_ids)
        self.clock = 1000.0
        self.sleeps = 0
        self.on_sleep = None

    def boom(self, what):
        self.calls.append(("try", what))
        if what in self.fail:
            raise RuntimeError("private text of %s" % what)

    def toplevel(self):
        return "/checkout"

    def origin(self, clone):
        return "git@github.com:acme/yard.git"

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
            n = max([self.after, *self.tickets]) + 1
            self.tickets[n] = {"shows": 0, "repo": argv[3], "config": name, "issue": int(argv[argv.index("--github-issue") + 1])}
            return {"id": "t-%d" % n, "state": "open"}
        if argv[:2] == ("ticket", "show"):
            n = int(argv[2][2:])
            t = self.tickets[n]
            t["shows"] += 1
            out = {"id": argv[2], "state": "closed" if t["shows"] >= self.close_after else "open"}
            out.update(self.extra_show(n, t["shows"]))
            return out
        if argv[:2] == ("job", "stop"):
            return None
        if argv[0] == "answer":
            self.answers.append((name, argv[1], argv[argv.index("--text") + 1]))
            return None
        raise AssertionError(argv)

    def lists(self, build, base, host, template):
        self.calls.append(("lists", build, base, host, template))
        return LISTS

    def run_exists(self, repo, run):
        return repo in self.taken

    def make_mirror(self, repo, pin, run):
        self.calls.append(("make", repo, pin, run))
        self.boom("make:" + repo)

    def reach(self, repo):
        return self.lacks.get(repo, [])

    def build(self, d):
        self.calls.append(("build",))
        self.boom("build")

    def start(self, d, config):
        with open(config) as f:
            self.calls.append(("start", os.path.basename(d), f.read()))

    def stop(self, d):
        self.calls.append(("stop", os.path.basename(d)))
        self.boom("stop:" + os.path.basename(d))

    def file(self, repo, title, body, run):
        self.files.append(repo)
        self.calls.append(("file", repo, title, run))
        return 100 + len(self.files)

    def archive(self, repo):
        self.calls.append(("archive", repo))
        self.boom("archive:" + repo)

    def quota(self):
        self.calls.append(("quota",))
        return self.quota_readings.pop(0) if len(self.quota_readings) > 1 else self.quota_readings[0]

    def questions(self, d, config, ticket):
        if not self.asking:
            return []
        return [{"id": 900 + ticket, "body": "which way for t-%d?" % ticket}]

    def ask(self, question, ticket, log):
        self.calls.append(("ask", question, ticket, log))
        return "left"

    def measure(self, db, repo, issue, log=None):
        self.boom("measure:" + repo)
        return {"arm": "yard", "repo": repo, "cost": 1.5, "issue": issue, "ruling_log": log}

    def step_of(self, db, ticket_id):
        return "build"

    def now(self):
        self.clock += 1
        return self.clock

    def sleep(self, secs):
        self.sleeps += 1
        if self.on_sleep:
            self.on_sleep(self.sleeps)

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
        self.draw(5, 6)
        self.base = self.put(os.path.join(t, "base.toml"), BASE)
        self.template = self.put(os.path.join(t, "repo.toml"), TEMPLATE)
        with open(os.path.join(HERE, "config")) as f:
            self.cfgd = json.load(f)
        self.cfgd["bench"]["subscriptions"] = SUBS
        self.cfg = os.path.join(t, "config")
        self.write_cfg()
        self.patterns = self.put(os.path.join(t, "patterns"), "")
        os.environ[b.bench_scan.ENV] = self.patterns
        self.addCleanup(os.environ.pop, b.bench_scan.ENV, None)

    def put(self, path, text):
        with open(path, "w") as f:
            f.write(text)
        return path

    def write_cfg(self):
        self.put(self.cfg, json.dumps(self.cfgd))

    def draw(self, *numbers):
        picks = []
        for n in numbers:
            picks.append({"ticket": "t-%d" % n, "kind": "task", "pin": PIN})
            self.put(os.path.join(self.suite, "tasks", "t-%d.md" % n), "%s\n\n# Ticket %d\n\nDo the thing.\n" % (PIN, n))
        self.put(os.path.join(self.suite, "draw.json"), json.dumps({"picks": picks}))

    def argv(self, *extra, run="r1"):
        return [self.suite, "--commit", COMMIT, "--config", self.cfg, "--product", "acme/yard", "--clone", "clone",
                "--run-dir", os.path.join(self.tmp.name, "run"), "--base-config", self.base, "--repo-template", self.template,
                "--agents-app", "1:k", "--reviewer-app", "2:k", "--quota-feed", "http://feed", "--from", "bench",
                "--run", run, "--poll-secs", "0", *extra]

    def go(self, *extra, argv=None, **kw):
        holder = {}

        cls = kw.pop("world", FakeWorld)

        def world(args):
            holder["w"] = cls(args, **kw)
            return holder["w"]

        err = io.StringIO()
        with contextlib.redirect_stderr(err), unittest.mock.patch.object(b, "World", world):
            code = b.main(argv or self.argv(*extra))
        return code, holder.get("w"), err.getvalue()

    def results(self, name="run.json", run="r1"):
        with open(os.path.join(self.suite, "results", run, name)) as f:
            return json.load(f)

    MIRRORS = sorted("acme/yard-bench-s1-t-%d-%s" % (n, c) for n in (5, 6) for c in ("inc", "alt"))

    def test_a_full_run_starts_an_instance_per_configuration_with_its_mirrors_and_models(self):
        code, w, err = self.go()
        self.assertEqual(code, 0, err)
        self.assertEqual(sorted(c[1] for c in w.kinds("make")), self.MIRRORS)
        self.assertTrue(all(c[2] == PIN and c[3] == "r1" for c in w.kinds("make")))
        self.assertEqual(len(w.kinds("build")), 1)
        starts = {c[1]: c[2] for c in w.kinds("start")}
        self.assertEqual(sorted(starts), ["alt", "inc"])
        for conf, text in starts.items():
            self.assertIn('[hosts."box"]\nlanes = 1\nbuilds = 1', text)
            self.assertEqual(sorted(re.findall(r'\[repos\."([^"]+)"\]', text)), ["acme/yard-bench-s1-t-5-%s" % conf, "acme/yard-bench-s1-t-6-%s" % conf])
            self.assertEqual(text.count('base_branch = "bench/r1"'), 2)
            self.assertIn('key_path = "%s/keys/agents.pem"' % self.tmp.name, text)  # absolute: the config moved
        self.assertIn('model = "m-alt"\nfamily = "c"\nprovider = "codex"', starts["alt"])  # the suite's model joins the pool
        sets = {(c[1], c[3]): c[4] for c in w.kinds("inst") if c[2] == "set"}
        self.assertEqual(sets[("inc", "models.build.normal")], '["m-inc"]')
        self.assertEqual(sets[("alt", "models.build.normal")], '["m-alt"]')
        self.assertEqual(sets[("alt", "models.review.normal")], '["m-rev"]')
        # Every instance starts and takes its models before any ticket is filed.
        first_ticket = next(i for i, c in enumerate(w.calls) if c[0] == "file")
        last_set = max(i for i, c in enumerate(w.calls) if c[0] == "inst" and c[2] == "set")
        self.assertLess(last_set, first_ticket)
        # The lists are the recorded commit's, read with the base config, not the live yardd's.
        self.assertEqual([c[2] for c in w.kinds("lists")], [read(self.base).replace("keys/agents.pem", "%s/keys/agents.pem" % self.tmp.name)])
        self.assertFalse([c for c in w.calls if c[:2] == ("real", "settings")])
        # Each ticket is filed as a new issue of this run and targets its number.
        self.assertTrue(all(c[3] == "r1" for c in w.kinds("file")))
        # Historical ticket text is replayed unchanged even when its opening warns.
        filings = [c for c in w.kinds("inst") if c[2:4] == ("ticket", "new")]
        self.assertTrue(all("--as-is" in c for c in filings))
        issues = [c[c.index("--github-issue") + 1] for c in filings]
        self.assertEqual(sorted(issues), ["101", "102", "103", "104"])
        log = self.results()
        self.assertEqual(log["commit"], COMMIT)
        self.assertEqual(len(log["ran"]), 4)
        self.assertEqual(log["not_run"], [])
        self.assertEqual(log["quota_start"], {"claude": 80.0, "codex": 90.0})
        self.assertIn("quota_end", log)
        for n in (5, 6):
            for c in ("inc", "alt"):
                m = self.results("t-%d.%s.json" % (n, c))
                self.assertEqual(m["repo"], "acme/yard-bench-s1-t-%d-%s" % (n, c))
                self.assertTrue(m["ruling_log"].endswith("rulings.t-%d.jsonl" % n))
        self.assertEqual(sorted(c[1] for c in w.kinds("archive")), self.MIRRORS)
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
        # The start reading, one under the cap, then one where claude has dropped 45 points.
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 75.0, "codex": 88.0}, {"claude": 35.0, "codex": 88.0}]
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
        self.assertEqual(len([c for c in w.calls if c[2:4] == ("job", "stop") and "--why" in c]), 2)  # the jobs outlive yardd: stopped by ticket

    def test_the_quota_is_read_before_any_ticket_starts(self):
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 30.0, "codex": 90.0}]
        code, w, err = self.go(quota=quota)
        self.assertEqual(code, 1, err)
        self.assertEqual(w.kinds("file"), [])
        log = self.results()
        self.assertEqual(log["cap_reached"], ["claude"])
        self.assertEqual(len(log["not_run"]), 4)
        self.assertEqual(log["stopped"], [])

    def test_the_last_ticket_closing_at_the_cap_is_a_stop_not_a_success(self):
        # Pass 1 starts the first tickets, pass 2 their second, pass 3 sees all four closed.
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 75.0, "codex": 90.0}, {"claude": 70.0, "codex": 90.0}, {"claude": 40.0, "codex": 90.0}]
        code, w, err = self.go(quota=quota)
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertEqual(len(log["ran"]), 4)
        self.assertEqual(log["cap_reached"], ["claude"])
        self.assertEqual(log["not_run"], [])

    def test_a_provider_missing_from_a_later_reading_stops_the_run_not_counts_as_no_spend(self):
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 79.0}]
        code, w, err = self.go(quota=quota, close_after=3)
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertIn("codex", log["quota_unread"])
        self.assertEqual(w.kinds("file"), [])
        self.assertEqual(len(log["not_run"]), 4)

    def test_a_feed_that_fails_after_the_start_stops_the_run(self):
        w_quota = {"n": 0}

        def quota(self):
            w_quota["n"] += 1
            if w_quota["n"] > 2:
                raise OSError("feed down: private")
            return {"claude": 80.0, "codex": 90.0}

        with unittest.mock.patch.object(FakeWorld, "quota", quota):
            code, w, err = self.go(close_after=3)
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertIn("OSError", log["quota_unread"])
        self.assertNotIn("private", json.dumps(log))
        self.assertEqual(len(log["stopped"]), 2)
        self.assertEqual(log["quota_end"], {"unread": "OSError"})

    def test_a_provider_missing_at_the_start_refuses_the_run(self):
        code, w, err = self.go(quota=[{"claude": 80.0}])
        self.assertEqual(code, 2)
        self.assertIn("codex", err)
        self.assertEqual(w.kinds("file") + w.kinds("start"), [])
        self.assertEqual(len(w.kinds("archive")), 4)

    def test_spend_under_the_cap_does_not_stop(self):
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 45.0, "codex": 100.0}]
        code, _, err = self.go(quota=quota, close_after=2)
        self.assertEqual(code, 0, err)

    def test_a_mirror_an_app_cannot_reach_is_listed_and_no_ticket_starts(self):
        lacks = {"acme/yard-bench-s1-t-6-alt": ["reviewer App"]}
        code, w, err = self.go(lacks=lacks)
        self.assertEqual(code, 2)
        self.assertIn("acme/yard-bench-s1-t-6-alt: reviewer App cannot reach it", err)
        self.assertEqual(w.kinds("start") + w.kinds("file") + w.posts, [])
        self.assertEqual(self.results()["missing_access"], [{"mirror": "acme/yard-bench-s1-t-6-alt", "lacks": ["reviewer App"]}])
        # The mirrors made before the check are archived again.
        self.assertEqual(sorted(c[1] for c in w.kinds("archive")), self.MIRRORS)

    def test_a_mirror_made_before_a_setup_failure_is_archived(self):
        repo = "acme/yard-bench-s1-t-5-alt"
        code, w, err = self.go(fail=["make:" + repo])
        self.assertEqual(code, 1, err)
        made = [c[1] for c in w.kinds("make")]
        self.assertEqual(sorted(c[1] for c in w.kinds("archive")), sorted(made))  # including the one that failed part-way
        self.assertIn(repo, made)
        self.assertEqual(w.kinds("start") + w.kinds("file") + w.posts, [])
        log = self.results()
        self.assertEqual(log["error"], "RuntimeError")
        self.assertEqual(len(log["not_run"]), 4)

    def test_a_build_failure_ends_with_the_log_and_no_instances(self):
        code, w, err = self.go(fail=["build"])
        self.assertEqual(code, 1, err)
        self.assertEqual(w.kinds("make") + w.kinds("start") + w.kinds("archive"), [])
        self.assertEqual(self.results()["error"], "RuntimeError")

    def test_each_end_step_is_tried_when_another_fails_and_the_log_is_written(self):
        fail = ["stop:inc", "measure:acme/yard-bench-s1-t-5-alt", "archive:acme/yard-bench-s1-t-5-alt"]
        code, w, err = self.go(fail=fail)
        self.assertEqual(code, 1, err)
        self.assertEqual(sorted(c[1] for c in w.kinds("stop")), ["alt", "inc"])
        self.assertEqual(sorted(c[1] for c in w.kinds("archive")), self.MIRRORS)
        self.assertEqual(w.caps, {"lanes": 4, "builds": 3, "jobs": 10})
        log = self.results()
        self.assertEqual(len(log["cleanup_errors"]), 3)
        self.assertTrue(all(e.endswith("RuntimeError") for e in log["cleanup_errors"]))
        self.assertNotIn("private text", json.dumps(log))
        self.assertTrue(os.path.exists(os.path.join(self.suite, "results", "r1", "t-6.alt.json")))
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results", "r1", "t-5.alt.json")))
        self.assertFalse(log["archived"])

    def test_sigterm_ends_the_run_through_its_end_steps(self):
        before = signal.getsignal(signal.SIGTERM)

        holder = {}

        def kill_once_tickets_run(n):  # the first sleeps are the wait for the slots
            if holder["w"].kinds("file") and not holder.get("sent"):
                holder["sent"] = True
                os.kill(os.getpid(), signal.SIGTERM)

        def world(args):
            holder["w"] = FakeWorld(args, close_after=9)
            holder["w"].on_sleep = kill_once_tickets_run
            return holder["w"]

        with contextlib.redirect_stderr(io.StringIO()), unittest.mock.patch.object(b, "World", world):
            code = b.main(self.argv())
        w = holder["w"]
        self.assertEqual(code, 1)
        self.assertEqual(signal.getsignal(signal.SIGTERM), before)
        log = self.results()
        self.assertEqual(log["interrupted"], "SIGTERM")
        self.assertEqual(len(log["stopped"]), 2)
        self.assertEqual(len(log["not_run"]), 2)
        self.assertEqual(sorted(c[1] for c in w.kinds("stop")), ["alt", "inc"])
        self.assertEqual(len(w.kinds("archive")), 4)
        self.assertEqual(w.caps, {"lanes": 4, "builds": 3, "jobs": 10})

    def test_a_ticket_over_the_cost_limit_is_stopped_alone_and_its_configuration_goes_on(self):
        # Ticket 1 (inc's first) costs 30 and 12.5 estimated: over the 40 to start.
        def show(n, shows):
            return {"spent": {"cost_usd": 30, "estimated_usd": 12.5}} if n == 1 else {}

        code, w, err = self.go(close_after=3, extra_show=show)
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertEqual([(s["ticket"], s["configuration"]) for s in log["stopped"]], [("t-5", "inc")])
        self.assertIn("over the limit", log["stopped"][0]["reason"])
        self.assertEqual(log["stopped"][0]["step"], "build")
        self.assertEqual(len([c for c in w.calls if c[0] == "inst" and c[1] == "inc" and c[2:4] == ("job", "stop") and "--why" in c]), 1)
        self.assertEqual([c[1] for c in w.kinds("file")].count("acme/yard-bench-s1-t-6-inc"), 1)  # inc went on to its next ticket
        self.assertEqual(log["not_run"], [])
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results", "r1", "t-5.inc.json")))

    def test_a_ticket_that_waited_a_day_on_ci_is_stopped_and_one_on_a_limit_is_not(self):
        long_ago = lambda reason: {"waiting": {"reason": reason, "since": -100 * 3600 * 1000}}
        code, w, err = self.go(close_after=3, extra_show=lambda n, shows: long_ago("ci") if n == 1 else long_ago("own_limit") if n == 2 else {})
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertEqual([(s["ticket"], s["configuration"]) for s in log["stopped"]], [("t-5", "inc")])
        self.assertIn("waited 24 hours on ci", log["stopped"][0]["reason"])

    def test_a_question_an_instance_asks_goes_through_the_shared_replay_once(self):
        code, w, err = self.go(close_after=3, questions=True)
        asks = w.kinds("ask")
        self.assertTrue(asks)
        # One log per suite ticket, shared by the configurations; asked with the mirror's issue.
        by_log = {}
        for c in asks:
            by_log.setdefault(c[3], set()).add(c[2])
        self.assertTrue(all(re.search(r"results/r1/rulings\.t-[56]\.jsonl$", log) for log in by_log))
        self.assertTrue(all(a[2] == "left" for a in w.answers))
        self.assertEqual({a[0] for a in w.answers}, {"inc", "alt"})
        # Asked and answered once per question, not once per pass.
        self.assertEqual(len(asks), len(w.answers))
        self.assertEqual(len(w.answers), len({(a[0], a[1]) for a in w.answers}))

    def test_a_refused_suite_exits_2_before_anything_starts(self):
        self.put(os.path.join(self.suite, "suite.toml"), edit('kind = "run"', 'kind = "walk"'))
        code, w, err = self.go()
        self.assertEqual(code, 2)
        self.assertIn("is not run or review", err)
        self.assertEqual(w.kinds("make"), [])

    def test_a_suite_with_no_picks_is_refused_not_run_as_complete(self):
        self.put(os.path.join(self.suite, "draw.json"), json.dumps({"picks": []}))
        code, w, err = self.go()
        self.assertEqual(code, 2)
        self.assertIn("no picks", err)
        self.assertEqual(w.kinds("build") + w.kinds("start"), [])
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results")))

    def test_a_base_config_that_could_reach_the_real_yardd_is_refused_before_anything_starts(self):
        self.put(self.base, BASE + '[client]\nurl = "http://127.0.0.1:7878"\n')
        code, w, err = self.go()
        self.assertEqual(code, 2)
        self.assertIn("client", err)
        self.assertEqual(w.kinds("make") + w.kinds("build"), [])

    def test_a_run_name_that_leaves_results_or_names_an_earlier_run_is_refused(self):
        for name in ("../x", "/abs/x", "a/b", "..", ".hidden", "x.lock", ""):
            code, w, err = self.go(argv=self.argv(run=name))
            self.assertEqual(code, 2, name)
            self.assertEqual(w.kinds("build"), [], name)
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results")))
        code, w, err = self.go()
        self.assertEqual(code, 0, err)
        before = read(os.path.join(self.suite, "results", "r1", "run.json"))
        code, w, err = self.go()
        self.assertEqual(code, 2)
        self.assertIn("exists", err)
        self.assertEqual(w.kinds("build"), [])
        self.assertEqual(read(os.path.join(self.suite, "results", "r1", "run.json")), before)

    def test_a_run_id_with_a_branch_in_any_mirror_is_refused_before_anything_starts(self):
        code, w, err = self.go(taken=["acme/yard-bench-s1-t-6-alt"])
        self.assertEqual(code, 2)
        self.assertIn("bench/r1", err)
        self.assertEqual(w.kinds("build") + w.kinds("make") + w.kinds("archive"), [])
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results", "r1")))

    def test_commit_is_required_and_must_be_whole(self):
        argv = self.argv()
        del argv[1:3]
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as e:
            b.main(argv)
        self.assertEqual(e.exception.code, 2)
        code, _, err = self.go()  # sanity: the whole one runs
        self.assertEqual(code, 0, err)
        args = self.argv(run="r2")
        args[2] = "abc123"
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(b.main(args, world=FakeWorld(None)), 2)

    def test_a_private_string_in_the_measures_fails_the_write_and_the_rest_go_on(self):
        self.put(self.patterns, "secret-host\n")

        def leaky(db, repo, issue, log=None):
            return {"repo": repo, "note": "ran on secret-host"} if repo.endswith("t-5-inc") else {"repo": repo}

        holder = {}

        def world(args):
            holder["w"] = FakeWorld(args)
            holder["w"].measure = leaky
            return holder["w"]

        with contextlib.redirect_stderr(io.StringIO()), unittest.mock.patch.object(b, "World", world):
            code = b.main(self.argv())
        self.assertEqual(code, 1)
        self.assertFalse(os.path.exists(os.path.join(self.suite, "results", "r1", "t-5.inc.json")))
        self.assertTrue(os.path.exists(os.path.join(self.suite, "results", "r1", "t-6.inc.json")))
        self.assertEqual(len(holder["w"].kinds("stop")), 2)
        log = self.results()
        self.assertEqual(log["cleanup_errors"], ["write measures of t-5 (inc): PatternsFault"])
        self.assertNotIn("secret-host", json.dumps(log))


class Defaults(unittest.TestCase):
    """`yard bench run <suite> --commit <sha>` with nothing else on the line."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.run_case = Run("test_a_full_run_starts_an_instance_per_configuration_with_its_mirrors_and_models")
        self.run_case.setUp()
        self.addCleanup(self.run_case.doCleanups)
        self.r = self.run_case

    def test_every_other_setting_comes_from_the_config_or_the_checkout(self):
        r = self.r
        r.cfgd["bench"]["run"] = {"base_config": r.base, "run_dir": os.path.join(r.tmp.name, "rd"), "repo_template": r.template}
        r.write_cfg()
        argv = [r.suite, "--commit", COMMIT, "--config", r.cfg, "--run", "r1", "--poll-secs", "0"]
        code, w, err = r.go(argv=argv)
        self.assertEqual(code, 0, err)
        a = w.args
        self.assertEqual((a.product, a.clone, a.quota_feed, a.from_name, a.coordinator), ("acme/yard", "/checkout", "http://x", "bench", "coordinator"))
        self.assertEqual(a.agents_app, "11:%s/keys/agents.pem" % r.tmp.name)
        self.assertEqual(a.reviewer_app, "22:/abs/reviewer.pem")
        self.assertEqual(a.run_dir, os.path.join(r.tmp.name, "rd"))
        self.assertEqual(a.repo_template, r.template)

    def test_a_flag_wins_over_the_config(self):
        r = self.r
        r.cfgd["bench"]["run"] = {"base_config": r.base, "product": "other/yard", "quota_feed": "http://cfg"}
        r.write_cfg()
        code, w, err = r.go()
        self.assertEqual(code, 0, err)
        self.assertEqual((w.args.product, w.args.quota_feed), ("acme/yard", "http://feed"))

    def test_the_code_defaults_hold_when_the_config_names_none(self):
        r = self.r
        r.cfgd["bench"]["run"] = {"base_config": r.base}
        r.write_cfg()
        w = FakeWorld(None)
        args = b.main.__globals__["argparse"].Namespace(**{k: None for k in ("product", "owner", "clone", "branch", "run_dir", "base_config", "repo_template", "agents_app", "reviewer_app", "quota_feed", "rulings_log", "poll_secs", "coordinator", "from_name")})
        b.resolve(w, args, r.cfgd["bench"]["run"])
        self.assertEqual((args.branch, args.poll_secs, args.coordinator, args.from_name), ("main", 60.0, "coordinator", "bench"))
        self.assertEqual(args.run_dir, os.path.expandvars("$HOME/yard-bench"))
        self.assertEqual(args.repo_template, os.path.join(HERE, "bench-repo.toml"))
        self.assertTrue(os.path.exists(args.repo_template))
        with open(args.repo_template) as f:
            t = f.read()
        self.assertIn("{repo}", t)
        self.assertIn("{branch}", t)

    def test_with_no_base_config_the_run_names_where_to_set_it(self):
        r = self.r
        argv = [r.suite, "--commit", COMMIT, "--config", r.cfg, "--run", "r1", "--poll-secs", "0"]
        code, w, err = r.go(argv=argv)
        self.assertEqual(code, 2)
        self.assertIn("bench.run.base_config", err)
        self.assertEqual(w.kinds("build"), [])


DEBUG = os.path.join(HERE, "..", "target", "debug")


def example_base():
    """yard.example.toml as a bench base: no [repos] or [hosts], no worker listener, the
    service's host `box`, a GitHub that refuses at once, and a pool row for each model
    the file names (an entry the lists give two ways needs a row)."""
    out, skip = [], False
    with open(os.path.join(HERE, "..", "yard.example.toml")) as f:
        for line in f.read().split("\n"):
            if line.startswith("["):
                skip = bool(re.match(r"\[(repos|hosts)\.", line))
            if skip or re.match(r"(worker_listen|worker_token)\s*=", line):
                continue
            out.append(line.replace("https://api.github.com", "http://127.0.0.1:9").replace('host = "lane-host"', 'host = "box"'))
    rows = (("model-a", "family-a"), ("model-a-small", "family-a"), ("model-a-large", "family-a"), ("model-b", "family-b"), ("model-b-small", "family-b"), ("model-b-large", "family-b"))
    return "\n".join(out) + "".join('\n[[models.pool]]\nmodel = "%s"\nfamily = "%s"\nprovider = "claude"\n' % r for r in rows)


class StopJobs(unittest.TestCase):
    """`yard job stop` needs a reason and errors on a ticket with no job: that is nothing to stop."""

    class World:
        def __init__(self, err):
            self.err, self.argv = err, None

        def inst(self, d, config, *argv):
            self.argv = argv
            if self.err:
                raise RuntimeError(self.err)

    def test_it_gives_the_reason_the_command_requires(self):
        w = self.World(None)
        b.stop_jobs(w, {"dir": "d", "config": "c"}, {"id": 7})
        self.assertEqual(w.argv, ("job", "stop", "--why", b.STOP_WHY, "t-7"))

    def test_a_ticket_with_no_job_running_is_not_an_error(self):
        b.stop_jobs(self.World('instance yard job stop: {"error":"t-7 has no job running"}'), {"dir": "d", "config": "c"}, {"id": 7})

    def test_any_other_refusal_is_raised(self):
        with self.assertRaises(RuntimeError):
            b.stop_jobs(self.World("instance yard job stop: unauthorized"), {"dir": "d", "config": "c"}, {"id": 7})


REAL_START, REAL_STOP = b.World.start, b.World.stop  # the test patches `b.World` while the run is going


class Scratch(FakeWorld):
    """The run's own yardd, CLI and store, built from this checkout's debug binaries;
    only GitHub, the quota feed and measure.py are fakes."""
    lists = b.World.lists
    inst = b.World.inst
    questions = b.World.questions
    step_of = b.World.step_of

    def build(self, d):
        self.calls.append(("build",))
        os.makedirs(os.path.join(d, "bin"))
        for name in sy.BINARIES:  # a script that runs the checkout's binary: no 100 MB copies
            path = sy.bin_path(d, name)
            with open(path, "w") as f:
                f.write('#!/bin/sh\nexec "%s/%s" "$@"\n' % (os.path.abspath(DEBUG), name))
            os.chmod(path, 0o755)
        os.makedirs(os.path.join(d, "src", "yard"))
        os.symlink(os.path.abspath(os.path.join(HERE, "..", "briefs")), os.path.join(d, "src", "yard", "briefs"))

    def start(self, d, config):
        pid = REAL_START(self, d, config)
        self.pids = getattr(self, "pids", []) + [pid]  # t-748: each must be gone when the run ends
        if os.path.basename(d) in getattr(self, "fail_after_start", ()):
            raise RuntimeError("the run fails partway, after %s is up" % os.path.basename(d))
        return pid

    def stop(self, d):
        if not hasattr(self, "models"):
            self.models = {}
        config = os.path.join(d, "yard.toml")
        try:
            rows = self.inst(d, config, "settings")["settings"]
            self.models[os.path.basename(d)] = {r["key"]: r["value"] for r in rows if r["key"].startswith("models.build.")}
        finally:  # a failed read still stops the instance
            REAL_STOP(self, d)


@unittest.skipUnless(os.access(os.path.join(DEBUG, "yardd"), os.X_OK) and os.access(os.path.join(DEBUG, "yard"), os.X_OK), "needs `cargo build` of yardd and yard")
class RealPair(unittest.TestCase):
    """F-3267: a scratch pair of real yardds. Everything the run does to an instance goes
    through the real binaries: the lists read with `--direct`, `yard set`, `ticket new`
    and `show`, the job stop, the stop of the process; the fakes are the services outside."""

    def test_two_real_instances_take_their_models_run_a_ticket_each_and_stop_at_the_cap(self):
        case = Run("test_a_full_run_starts_an_instance_per_configuration_with_its_mirrors_and_models")
        case.setUp()
        self.addCleanup(case.doCleanups)
        for name in ("inc", "alt"):  # t-748: a run that fails partway still leaves no yardd (runs before the tmpdir goes)
            self.addCleanup(sy.stop, os.path.join(case.tmp.name, "run", name))
        text = SUITE.replace('model = { model = "m-inc", family = "a", provider = "claude" }', 'model = { model = "model-a", family = "family-a", provider = "claude" }')
        text = text.replace('model = { model = "m-alt", family = "c", provider = "codex" }', 'model = { model = "claude-alt", family = "family-c", provider = "codex" }')
        case.put(os.path.join(case.suite, "suite.toml"), text)
        os.makedirs(os.path.join(case.tmp.name, "keys"))
        for k in ("agents", "reviewer"):
            case.put(os.path.join(case.tmp.name, "keys", k + ".pem"), "not a key\n")
        case.put(case.base, example_base())
        case.put(case.template, '[repos."{repo}"]\nbase_branch = "{branch}"\ncheck = "true"\n')
        quota = [{"claude": 80.0, "codex": 90.0}, {"claude": 75.0, "codex": 90.0}, {"claude": 30.0, "codex": 90.0}]
        holder = {}

        def world(args):
            holder["w"] = Scratch(args, quota=quota, close_after=99)
            return holder["w"]

        with contextlib.redirect_stderr(io.StringIO()) as err, unittest.mock.patch.object(b, "World", world):
            code = b.main(case.argv(run="real1"))
        w = holder["w"]
        self.assertEqual(len(getattr(w, "pids", [])), 2, err.getvalue())
        self.assertFalse([p for p in w.pids if sy.alive(p)], "a yardd the run started is still running")
        self.assertEqual(code, 1, err.getvalue())
        log = case.results(run="real1")
        self.assertEqual(log["cap_reached"], ["claude"])
        self.assertEqual(sorted((s["ticket"], s["configuration"]) for s in log["stopped"]), [("t-5", "alt"), ("t-5", "inc")])
        self.assertEqual(sorted((n["ticket"], n["configuration"]) for n in log["not_run"]), [("t-6", "alt"), ("t-6", "inc")])
        # The step comes from each instance's real store: no GitHub and no worker, so no job began.
        self.assertEqual({s["step"] for s in log["stopped"]}, {"not started"})
        self.assertEqual(log["cleanup_errors"], [])
        # Each instance took its configuration's model for the step, and `claude-alt`, which the base's
        # pool does not list, was added: a base without the row would make `yard set` refuse it.
        self.assertEqual(w.models["inc"]["models.build.normal"], '["model-a"]')
        self.assertEqual(w.models["alt"]["models.build.normal"], '["claude-alt"]')
        for name in ("inc", "alt"):
            self.assertFalse(os.path.exists(os.path.join(case.tmp.name, "run", name, sy.PIDFILE)))  # both yardds stopped
        self.assertEqual(w.caps, {"lanes": 4, "builds": 3, "jobs": 10})


    def test_a_run_that_fails_partway_leaves_no_yardd_it_started(self):
        """t-748: the second yardd is up when the run fails; every yardd the run started is gone after."""
        case = Run("test_a_full_run_starts_an_instance_per_configuration_with_its_mirrors_and_models")
        case.setUp()
        self.addCleanup(case.doCleanups)
        for name in ("inc", "alt"):  # should the run's own end steps fail too
            self.addCleanup(sy.stop, os.path.join(case.tmp.name, "run", name))
        text = SUITE.replace('model = { model = "m-inc", family = "a", provider = "claude" }', 'model = { model = "model-a", family = "family-a", provider = "claude" }')
        text = text.replace('model = { model = "m-alt", family = "c", provider = "codex" }', 'model = { model = "claude-alt", family = "family-c", provider = "codex" }')
        case.put(os.path.join(case.suite, "suite.toml"), text)
        os.makedirs(os.path.join(case.tmp.name, "keys"))
        for k in ("agents", "reviewer"):
            case.put(os.path.join(case.tmp.name, "keys", k + ".pem"), "not a key\n")
        case.put(case.base, example_base())
        case.put(case.template, '[repos."{repo}"]\nbase_branch = "{branch}"\ncheck = "true"\n')
        holder = {}

        def world(args):
            holder["w"] = Scratch(args, quota=[{"claude": 80.0, "codex": 90.0}], close_after=99)
            holder["w"].fail_after_start = {"alt"}
            return holder["w"]

        with contextlib.redirect_stderr(io.StringIO()) as err, unittest.mock.patch.object(b, "World", world):
            code = b.main(case.argv(run="real2"))
        w = holder["w"]
        self.assertEqual(len(getattr(w, "pids", [])), 2, err.getvalue())
        self.assertEqual(case.results(run="real2")["error"], "RuntimeError")
        self.assertNotEqual(code, 0)
        self.assertFalse([p for p in w.pids if sy.alive(p)], "a yardd the run started is still running")


class Procs:
    """A table of fake processes: each ends on the signal it is given as the value, never on None."""

    def __init__(self, ends, args=None):
        self.ends = ends
        self.up = set(ends)
        self.args = args or {}
        self.sent = []

    def kill(self, pid, sig):
        if pid not in self.up:
            raise ProcessLookupError(pid)
        if sig == 0:
            return
        self.sent.append((pid, sig))
        if self.ends[pid] == sig:
            self.up.discard(pid)

    def ps(self, *a, **k):
        return types.SimpleNamespace(stdout="".join("%d %s\n" % (pid, self.args.get(pid, "x")) for pid in sorted(self.up)))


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
            sy.start(d, config, popen=popen, run=lambda *a, **k: types.SimpleNamespace(returncode=next(statuses)), sleep=lambda s: None, tie=False)
            self.assertEqual(started[0][0], [sy.bin_path(d, "yardd"), "--config", config])
            self.assertNotIn("YARD_URL", started[0][1]["env"])
            procs = Procs({4242: signal.SIGTERM})
            self.assertTrue(sy.stop(d, kill=procs.kill, sleep=lambda s: None, run=procs.ps))
            self.assertEqual({pid for pid, _ in procs.sent}, {4242})
            self.assertFalse(os.path.exists(os.path.join(d, sy.PIDFILE)))
            self.assertFalse(sy.stop(d, kill=procs.kill))

    def instance(self, d):
        with open(os.path.join(d, sy.PIDFILE), "w") as f:
            f.write("4242\n")

    def test_stop_kills_a_yardd_that_ignores_sigterm_and_checks_it_went(self):
        with tempfile.TemporaryDirectory() as d:
            self.instance(d)
            procs = Procs({4242: signal.SIGKILL})
            sy.stop(d, wait_secs=3, kill=procs.kill, sleep=lambda s: None, run=procs.ps)
            self.assertEqual(procs.sent[:2], [(4242, signal.SIGTERM), (4242, signal.SIGKILL)])
            self.assertFalse(procs.up)

    def test_stop_raises_and_keeps_the_pidfile_while_the_process_survives_sigkill(self):
        with tempfile.TemporaryDirectory() as d:
            self.instance(d)
            procs = Procs({4242: None})
            with self.assertRaises(RuntimeError):
                sy.stop(d, wait_secs=2, kill=procs.kill, sleep=lambda s: None, run=procs.ps)
            self.assertTrue(os.path.exists(os.path.join(d, sy.PIDFILE)))

    def test_stop_ends_the_jobs_that_outlive_yardd_and_only_those_of_the_instance(self):
        with tempfile.TemporaryDirectory() as d:
            self.instance(d)
            procs = Procs({4242: signal.SIGTERM, 7001: signal.SIGKILL, 7003: signal.SIGTERM},
                          args={4242: os.path.join(d, "bin", "yardd"), 7001: "claude -p --cwd %s/worktrees/t-1" % os.path.abspath(d), 7003: "claude --cwd /elsewhere/real"})
            sy.stop(d, wait_secs=3, kill=procs.kill, sleep=lambda s: None, run=procs.ps)
            self.assertNotIn(7001, procs.up)
            self.assertIn(7003, procs.up)
            self.assertNotIn(7003, {pid for pid, _ in procs.sent})

    def test_start_refuses_a_config_outside_its_dir(self):
        with tempfile.TemporaryDirectory() as d, tempfile.NamedTemporaryFile() as f:
            with self.assertRaises(SystemExit):
                sy.start(d, f.name, popen=None, run=None, sleep=None)

    def test_the_instance_env_drops_the_real_yardds_address_and_config(self):
        env = sy.instance_env({"YARD_URL": "http://x", "YARD_CONFIG": "/c", "YARD_TOKEN": "t", "YARD_JOB": "j", "PATH": "/bin"})
        self.assertEqual(env, {"PATH": "/bin"})

    def fake_instance(self):
        """A directory whose yardd only waits (a Python script, so its command line holds the
        directory) and whose `yard status` answers. Everything started in it is stopped, and the
        directory removed, when the test ends, whatever happens in it."""
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d, ignore_errors=True)
        self.addCleanup(lambda: sy.stop(d, wait_secs=5))
        os.makedirs(os.path.join(d, "bin"))
        for name, body in (("yardd", "import time\ntime.sleep(300)"), ("yard", "")):
            path = sy.bin_path(d, name)
            with open(path, "w") as f:
                f.write("#!%s\n%s\n" % (sys.executable, body))
            os.chmod(path, 0o755)
        config = os.path.join(d, "yard.toml")
        open(config, "w").close()
        return d, config

    def starter(self, d, prelude):
        """A process that runs `second_yardd.start` on `d` after `prelude`, prints `ready` when it
        returns and then waits; killed when the test ends."""
        code = "import builtins, sys, time\nsys.path.insert(0, %r)\nimport second_yardd as s\n%s\ns.start(%r, %r)\nprint('ready', flush=True)\ntime.sleep(300)" % (HERE, prelude, d, os.path.join(d, "yard.toml"))
        p = subprocess.Popen([sys.executable, "-I", "-c", code], stdout=subprocess.PIPE, text=True)
        self.addCleanup(p.stdout.close)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        return p

    def pids_of(self, d, but):
        return [p for p in sy.leftovers(d) if p != but]

    def assert_all_gone(self, pids, what):
        for _ in range(100):
            if not any(sy.alive(p) for p in pids):
                return
            time.sleep(0.1)
        self.fail("%s outlived the run that started it: %s" % (what, [p for p in pids if sy.alive(p)]))

    def test_a_yardd_does_not_outlive_a_starter_that_is_killed(self):
        """t-748: `start` puts yardd in a session of its own, so a run killed with SIGKILL (a lane's
        timeout, a crash) leaves it running under launchd: only the run's own end steps stop it."""
        d, config = self.fake_instance()
        starter = self.starter(d, "")
        self.assertEqual(starter.stdout.readline().strip(), "ready")  # start() returned: yardd and its watcher are up
        with open(os.path.join(d, sy.PIDFILE)) as f:
            pid = int(f.read())
        self.assertTrue(sy.alive(pid))
        starter.kill()
        starter.wait()
        self.assert_all_gone([pid], "yardd %d" % pid)

    def test_a_zombie_counts_as_gone_whoever_reaps_it(self):
        """t-1196: a check's supervisor adopts the killed yardd and reaps it when it likes; until
        then `kill(pid, 0)` still finds it, so `/proc/<pid>/stat` says it has ended."""
        stat = lambda state: (lambda path: "42 (odd) name) %s 1 42 42" % state)
        self.assertTrue(sy.zombie(42, stat("Z")))
        self.assertFalse(sy.zombie(42, stat("S")))

        def missing(path):
            raise FileNotFoundError(path)
        self.assertFalse(sy.zombie(42, missing))
        if not sys.platform.startswith("linux"):
            return
        p = subprocess.Popen(["true"])
        self.addCleanup(p.wait)
        for _ in range(100):
            if sy.zombie(p.pid):
                break
            time.sleep(0.05)
        self.assertTrue(sy.zombie(p.pid), "an ended child not yet reaped reads as a zombie")
        os.kill(p.pid, 0)  # still found by pid, as by the old test

    def test_alive_treats_a_zombie_it_cannot_reap_as_gone(self):
        """t-1196: through alive(), a zombie owned by another parent is gone; a running one is not."""
        def no_child(pid, flags):
            raise ChildProcessError
        real = sy.zombie
        mock = unittest.mock.patch
        for state, expect in (("Z", False), ("S", True)):
            read = lambda path, state=state: "42 (x) %s 1" % state
            with mock.object(os, "waitpid", no_child), \
                    mock.object(sy, "zombie", lambda pid, read=read: real(pid, read)):
                self.assertEqual(sy.alive(os.getpid(), kill=lambda pid, sig: None), expect)

    def test_a_yardd_does_not_outlive_a_starter_killed_before_it_wrote_the_pidfile(self):
        """The window between spawning yardd and writing its pidfile: the watcher is already
        there, and ends the instance by its command line."""
        d, config = self.fake_instance()
        hang = ("real = builtins.open\n"
                "def op(path, *a, **k):\n"
                "    if str(path).endswith(s.PIDFILE):\n"
                "        print('spawned', flush=True)\n"
                "        time.sleep(300)\n"
                "    return real(path, *a, **k)\n"
                "builtins.open = op")
        starter = self.starter(d, hang)
        self.assertEqual(starter.stdout.readline().strip(), "spawned")  # yardd is spawned, the pidfile is not written
        self.assertFalse(os.path.exists(os.path.join(d, sy.PIDFILE)))
        pids = self.pids_of(d, starter.pid)
        self.assertTrue(pids)
        starter.kill()
        starter.wait()
        self.assert_all_gone(pids, "yardd %s" % pids)

    def test_a_watcher_that_cannot_start_leaves_no_yardd(self):
        d, config = self.fake_instance()
        spawned = []

        def popen(argv, **kw):
            spawned.append(argv)
            raise OSError("no watcher")

        with self.assertRaises(OSError):
            sy.start(d, config, popen=popen, run=None, sleep=None)
        self.assertEqual(len(spawned), 1)  # the watcher came first and nothing else started
        self.assertFalse(os.path.exists(os.path.join(d, sy.PIDFILE)))

    def test_a_pidfile_that_cannot_be_written_kills_the_yardd_it_follows(self):
        d, config = self.fake_instance()
        killed = []
        proc = types.SimpleNamespace(pid=4242, kill=lambda: killed.append(4242))
        os.mkdir(os.path.join(d, sy.PIDFILE))  # a directory: opening it for writing fails
        with self.assertRaises(OSError):
            sy.start(d, config, popen=lambda *a, **k: proc, run=None, sleep=None, tie=False)
        self.assertEqual(killed, [4242])
        os.rmdir(os.path.join(d, sy.PIDFILE))


HEAD = "c" * 40


class ReviewWorld(FakeWorld):
    """An instance that claims a filed ticket, parks it when its job is stopped, and
    records a first review once the ticket is placed at code_review. Its scheduler runs
    after every command, as yardd's passes run between them: a ticket that is unparked, not
    marked run and not yet placed starts a build job (t["built"]), which a review run must
    never allow (D-569-2: the ticket ends at the frozen head's review). The mirrors'
    branches, `remote`, outlast one run, as a reused mirror's do; each test starts it empty."""

    remote = {}

    def __init__(self, args, seen=None, **kw):
        super().__init__(args, close_after=10 ** 6, **kw)
        self.seen = seen or (lambda n: HEAD)

    def next_ticket(self, db):
        return max([self.after, *self.tickets]) + 1

    def ticket_branches(self, repo):
        return {int(b[len("yard/t-"):]) for (r, b) in self.remote if r == repo and b.startswith("yard/t-")}

    def start_ids(self, db, after):
        self.calls.append(("start_ids", after))
        self.after = max(self.after, after)

    def push(self, repo, commit, branch):
        self.calls.append(("push", repo, commit, branch))
        self.remote[(repo, branch)] = commit

    def schedule(self):
        for t in self.tickets.values():
            if t.get("parked") is False and not t.get("marked") and not t.get("placed"):
                t["built"] = True  # unparked and dispatchable before its placement

    def inst(self, d, config, *argv, stdin=None):
        try:
            return self.command(d, config, *argv, stdin=stdin)
        finally:
            self.schedule()

    def command(self, d, config, *argv, stdin=None):
        if argv[:2] == ("lane", "stop"):
            t = self.tickets[int(argv[2][2:])]
            if t["shows"] < 2:  # not claimed yet
                self.calls.append(("inst", os.path.basename(d)) + argv + ("refused",))
                raise RuntimeError("no live claim")
            self.calls.append(("inst", os.path.basename(d)) + argv)
            t["stopped"] = t["parked"] = True
            return None
        if argv[:2] == ("ticket", "mark"):
            self.calls.append(("inst", os.path.basename(d)) + argv)
            self.tickets[int(argv[2][2:])]["marked"] = "--clear" not in argv
            return None
        if argv[0] == "unpark":
            self.calls.append(("inst", os.path.basename(d)) + argv)
            self.tickets[int(argv[1][2:])]["parked"] = False
            return {"ticket": argv[1], "n": 2, "kind": "role", "text": argv[-1]}
        if argv[:2] == ("ticket", "place"):
            self.calls.append(("inst", os.path.basename(d)) + argv)
            self.tickets[int(argv[2][2:])]["placed"] = True
            return None
        out = super().inst(d, config, *argv, stdin=stdin)
        if argv[:2] == ("ticket", "show"):
            t = self.tickets[int(argv[2][2:])]
            if t.get("parked") and not t.get("placed"):
                out["waiting"] = {"reason": "stopped", "since": 0}
        return out

    def review_of(self, db, n):
        if not self.tickets[n].get("placed"):
            return None
        return {"commit": self.seen(n), "findings": [{"id": 10 * n + 1, "body": "a missing bounds check"}, {"id": 10 * n + 2, "body": "a typo"}], "cost_usd": 0.5}


class ReviewRun(unittest.TestCase):
    # Run's helpers, not its tests.
    put, write_cfg, draw, argv, go, results = Run.put, Run.write_cfg, Run.draw, Run.argv, Run.go, Run.results

    def setUp(self):
        Run.setUp(self)
        ReviewWorld.remote = {}
        self.put(os.path.join(self.suite, "suite.toml"), REVIEW_SUITE)
        picks = []
        for n in (5, 6):
            known = [{"id": 1, "label": "Real", "body": "bounds"}, {"id": 2, "label": "Unknown", "body": "style"}]
            picks.append({"ticket": "t-%d" % n, "kind": "task", "pin": PIN, "head": HEAD, "findings": known})
        self.put(os.path.join(self.suite, "draw.json"), json.dumps({"picks": picks}))

    def test_a_review_run_places_each_ticket_at_its_review_on_the_frozen_head(self):
        code, w, err = self.go(world=ReviewWorld)
        self.assertEqual(code, 0, err)
        self.assertTrue(all(c[2] == PIN for c in w.kinds("make")))  # the mirror's base branch is the diff's base
        for n, t in w.tickets.items():
            name = "t-%d" % n
            mine = [c for c in w.calls if (c[0] == "push" and c[3] == "yard/" + name)
                    or (c[0] == "inst" and c[2:4] == ("ticket", "new") and t["repo"] in c)
                    or (c[0] == "inst" and c[1] == t["config"] and name in c and c[2:4] != ("ticket", "show"))]
            steps = [c[0] if c[0] == "push" else " ".join(c[2:4]) + (" refused" if c[-1] == "refused" else "") for c in mine]
            self.assertEqual(steps[:2], ["push", "ticket new"])  # the head is on the branch before the claim
            self.assertEqual(steps[2:], ["lane stop refused", "lane stop", "ticket mark", "unpark " + name, "ticket place", "ticket mark", "job stop"])
            marks = [c for c in mine if c[2:4] == ("ticket", "mark")]
            self.assertEqual([m[5:] for m in marks], [("run",), ("run", "--clear")])
            self.assertNotIn("built", t)  # no build job could start between the unpark and the placement
            self.assertEqual([c for c in mine if c[0] == "push"][0][2], HEAD)
            place = [c for c in mine if c[2:4] == ("ticket", "place")][0]
            self.assertEqual(place[5:], ("code_review", "--decision", "D-%d-2" % n))
        self.assertEqual(w.answers, [])
        out = os.path.join(self.suite, "results", "r1")
        for t in ("t-5", "t-6"):
            strip = read(os.path.join(out, "blind", t + ".json"))
            self.assertNotIn("inc", strip)
            self.assertNotIn("alt", strip)
            self.assertNotIn("Real", strip)  # the known findings go without their labels
            self.assertEqual(len(json.loads(strip)["findings"]), 4)
            key = json.loads(read(os.path.join(out, "key", t + ".json")))
            self.assertEqual(sorted(k["configuration"] for k in key.values()), ["alt", "alt", "inc", "inc"])
            for conf in ("inc", "alt"):
                m = self.results("%s.%s.json" % (t, conf))
                self.assertEqual((m["filed"], m["cost_usd"], m["unknown"], m["head_moved"]), (2, 0.5, 1, False))
        self.assertEqual(len(self.results()["ran"]), 4)

    def test_a_review_of_another_commit_is_recorded_as_stopped(self):
        code, w, err = self.go(world=ReviewWorld, seen=lambda n: HEAD if n != 1 else "d" * 40)
        self.assertEqual(code, 1, err)
        log = self.results()
        self.assertEqual([c["reason"][:10] for c in log["stopped"]], ["head moved"])
        self.assertEqual(len(log["ran"]), 3)
        # The review was done, so its measure is written, marked head_moved and left out of the strip.
        out = os.path.join(self.suite, "results", "r1")
        moved = [c for c in log["stopped"] if "review" in c][0]
        m = self.results("%s.%s.json" % (moved["ticket"], moved["configuration"]))
        self.assertEqual((m["head_moved"], m["filed"], m["reviewed"]), (True, 2, "d" * 40))
        key = json.loads(read(os.path.join(out, "key", moved["ticket"] + ".json")))
        self.assertEqual([k["configuration"] for k in key.values()], [c for c in ("inc", "alt") if c != moved["configuration"]] * 2)

    def test_a_second_run_on_a_reused_mirror_does_not_collide_with_the_first_runs_ticket_branch(self):
        remote = {}

        class Remote(ReviewWorld):
            def push(self, repo, commit, branch):
                # A non-force push: a branch that exists at another commit is refused.
                if remote.setdefault((repo, branch), commit) != commit:
                    raise RuntimeError("non-fast-forward: %s %s" % (repo, branch))
                super().push(repo, commit, branch)

        code, w, err = self.go(world=Remote)
        self.assertEqual(code, 0, err)
        picks = json.loads(read(os.path.join(self.suite, "draw.json")))
        for p in picks["picks"]:
            p["head"] = "e" * 40  # the next draw froze these diffs at other heads
        self.put(os.path.join(self.suite, "draw.json"), json.dumps(picks))
        code, w, err = self.go(world=lambda a, **kw: Remote(a, seen=lambda n: "e" * 40, **kw), argv=self.argv(run="r2"))
        self.assertEqual(code, 0, err + json.dumps(self.results(run="r2"))[:400])

    def test_a_second_run_files_its_tickets_past_every_ticket_branch_the_mirrors_hold(self):
        code, w, err = self.go(world=ReviewWorld)
        self.assertEqual(code, 0, err)
        first = dict(ReviewWorld.remote)
        self.assertEqual(w.kinds("start_ids"), [])  # empty mirrors: the ids start at 1
        code, w, err = self.go(world=ReviewWorld, argv=self.argv(run="r2"))
        self.assertEqual(code, 0, err)
        for (repo, branch), head in first.items():
            self.assertEqual(ReviewWorld.remote[(repo, branch)], head)  # an earlier run's branch stays
        pushed = [(c[1], c[3]) for c in w.kinds("push")]
        self.assertEqual(len(pushed), len(first))
        self.assertFalse(set(pushed) & set(first))  # and no ticket of this run lands on one
        for repo, branch in pushed:
            n = int(branch[len("yard/t-"):])
            self.assertGreater(n, max(int(b[len("yard/t-"):]) for (r, b) in first if r == repo))

    def test_a_review_pick_with_no_frozen_head_is_refused_before_anything_starts(self):
        picks = json.loads(read(os.path.join(self.suite, "draw.json")))
        del picks["picks"][1]["head"]
        self.put(os.path.join(self.suite, "draw.json"), json.dumps(picks))
        code, w, err = self.go(world=ReviewWorld)
        self.assertEqual(code, 2, err)
        self.assertIn("no frozen head", err)
        self.assertEqual(w.kinds("make") if w else [], [])


if __name__ == "__main__":
    unittest.main()
