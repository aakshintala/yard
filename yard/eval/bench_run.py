#!/usr/bin/env python3
"""The bench's run of a suite (docs/design/bench.md, section 5; D-568-1, D-568-2, D-568-3,
and for a `review` suite D-569-1 and D-569-2).

  bench_run.py <suite> --commit <sha>   run the suite's drawn tickets under each configuration

A review suite runs the same steps with these changes (bench_review.py): each mirror's
base branch is the diff's base, and before a ticket is filed its frozen head is pushed
as the branch `yard/t-<n>` the instance will give it, its ids moved past every ticket
branch an earlier run left in the mirror. The ticket's first job is stopped,
the park released with a ruling, and the ticket placed at code_review under it. Once its
first review.done is recorded its jobs are stopped and it has ended. Replayed rulings
do not apply. At the end the run writes blind/<diff>.json for the judges, key/<diff>.json
apart, and each diff and configuration's measures; `bench_review.py score` adds the
judges' verdicts.

Run from `yard/`, as `yard bench run` does. Every setting but the two arguments has a
default: a flag, else `eval/config`'s `bench.run`, else what the checkout and the base
config say (`resolve`). In order, and starting no ticket until each step holds:

 1. suite.toml loads and passes section 3's rules, draw.json names tickets, --run is a
    name that fits under results/ and names no earlier run, and the base config keeps
    every path and address inside its instance; any fault exits 2.
 2. The binary is built once from --commit (second_yardd.py), and the `[models]` lists
    and the model pool are read from it with the base config, not from the live yardd.
 3. One mirror per ticket per configuration is made or reused with mirror.py: unarchived,
    with the branch bench/<run> at the pin as its default branch (D-568-3). A run id that
    already has its branch in any mirror is refused first. The run checks both Apps reach
    every mirror and exits 2 listing what each lacks. It never changes which repos the
    Apps reach: that widens a permission, the owner's.
 4. The real yardd's caps on the suite's host are logged, one message asks the
    coordinator to lower them by one lane and one build per configuration, and the
    run waits, with no time limit, until they are. It never lowers them itself.
 5. The quota feed's start reading is logged; every suite provider must be in it.
 6. One second yardd per configuration starts, every one before any ticket runs.
    Each names only its own configuration's mirrors, runs one lane and one build, and
    has every `models.<step>.<tier>` set to one model: the configuration's for the
    suite's step and tier (added to the pool when the base does not list it), the live
    first entry for every other.
 7. Each instance runs its tickets one at a time. Each pass reads the quota first. When
    any provider's spend (the drop in its percent left since the start, the real
    yardd's spend included) reaches quota_cap, or a suite provider's reading is missing,
    every instance winds down: a ticket running is recorded as stopped at its step,
    counted for no configuration, and the rest as not run. A ticket over the stop rule
    (bench.stop in eval/config) is stopped alone. Questions the instances ask are
    answered through measure.py ask, so every configuration gets one answer.
 8. However the run ends, including SIGTERM, each step of the end is tried alone: the
    stopped tickets' jobs and each instance are stopped, the logged caps are set back,
    each ended ticket's measures are written through measure.py, the mirrors are
    archived, and the log is written.

Writes bench/<suite>/results/<run>/: run.json (the log: the commit, the caps before, the
quota readings at start and end, and each ticket's outcome) and one
<ticket>.<configuration>.json of measures per ticket that ended. Every file passes
bench_scan.py before it is written; a match fails the write.

Exit 0 when every ticket ran under every configuration; 1 when the run stopped early,
a ticket was stopped or an end step failed, with the tickets not run recorded; 2 for bad
input, a refused suite or a mirror an App cannot reach. Standard library only.
"""
import argparse
import importlib.util
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
RUN_STEPS = ("build", "fix", "questions", "diagnose")
STEPS = ("diagnose", "build", "review", "behaviour", "questions", "fix", "verify")
TIERS = ("small", "normal", "deep")
CONFIGURATIONS = (2, 3)
NAME = re.compile(r"[A-Za-z0-9_.-]+")
RUN_ID = re.compile(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*")
BAD_INPUT, STOPPED = 2, 1
STOP_KEYS = ("initial_cost_usd", "median_factor", "wait_hours", "wait_exempt")
STOP_WHY = "bench run ended or reached its quota cap"  # `yard job stop` refuses without a reason


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


bench_scan = _load("bench_scan")
bench_review = _load("bench_review")
mirror = _load("mirror")
second_yardd = _load("second_yardd")


class Refused(Exception):
    """Bad input: the run starts nothing and exits 2."""


class QuotaUnread(Exception):
    """A suite provider has no usable reading on the quota feed."""


class Interrupted(BaseException):
    """SIGTERM, raised where it arrived so the run's end steps still happen."""


# --- 1. the suite ------------------------------------------------------------

_KV = re.compile(r'([A-Za-z_][\w-]*)\s*=\s*(?:"([^"]*)"|(-?\d+)|\{([^}]*)\})\s*(?:#.*)?')


def parse_suite(text):
    """suite.toml, the part section 3 writes: top-level `key = "text"` and
    `key = number` lines, then `[[configurations]]` tables of `name = "text"` and
    `model = { model = "..", family = "..", provider = ".." }`. Python 3.9 has no
    TOML reader, so any other line is refused rather than guessed at."""
    out, confs = {}, []
    for n, line in enumerate(text.split("\n"), 1):
        s = line.strip()
        if not s or s.startswith("#"):
            continue
        if re.fullmatch(r"\[\[configurations\]\]\s*(?:#.*)?", s):
            confs.append({})
            continue
        m = _KV.fullmatch(s)
        if not m:
            raise Refused("suite.toml line %d is not read here: %s" % (n, s))
        key, text_v, num, table = m.groups()
        if table is not None:
            pairs = [p.strip() for p in table.split(",") if p.strip()]
            value = {}
            for p in pairs:
                pm = re.fullmatch(r'([A-Za-z_][\w-]*)\s*=\s*"([^"]*)"', p)
                if not pm:
                    raise Refused("suite.toml line %d: %r is not `key = \"text\"`" % (n, p))
                value[pm.group(1)] = pm.group(2)
        else:
            value = text_v if text_v is not None else int(num)
        target = confs[-1] if confs else out
        if key in target:
            raise Refused("suite.toml line %d: %s given twice" % (n, key))
        target[key] = value
    out["configurations"] = confs
    return out


def check_suite(s, subscriptions, live=None, pool=None):
    """Section 3's rules and section 5's subscription rule. `live`, when given, is
    {"first": the first entry for the suite's step and tier in the recorded commit's
    config, "review_family": the family of its first review entry at that tier, "build_family":
    the family of its first build entry at that tier; each None when it cannot be told}. `pool`, when given, is that config's `pool_entries`: a
    suite model it lists must carry the pool's own family and provider, as `yard set`
    takes them from the pool. Raises Refused with the first rule broken."""
    if s.get("kind") not in ("run", "review"):
        raise Refused("kind %r is not run or review" % s.get("kind"))
    steps = RUN_STEPS if s["kind"] == "run" else ("review",)
    if s.get("step") not in steps:
        raise Refused("step %r is not one of a %s suite's steps: %s" % (s.get("step"), s["kind"], ", ".join(steps)))
    if s.get("tier") not in TIERS:
        raise Refused("tier %r is not one of %s" % (s.get("tier"), ", ".join(TIERS)))
    if not isinstance(s.get("host"), str) or not NAME.fullmatch(s["host"]):
        raise Refused("host %r is not one host's name: a run uses one host for every configuration" % s.get("host"))
    if not isinstance(s.get("seed"), int):
        raise Refused("no whole-number seed")
    m = re.fullmatch(r"(\d+(?:\.\d+)?)%", str(s.get("quota_cap", "")))
    if not m or not 0 < float(m.group(1)) <= 100:
        raise Refused("quota_cap %r is not a percent from above 0 to 100, such as \"40%%\"" % s.get("quota_cap"))
    confs = s["configurations"]
    if len(confs) not in CONFIGURATIONS:
        raise Refused("%d configurations: a suite has two or three" % len(confs))
    names = set()
    for i, c in enumerate(confs, 1):
        name = c.get("name")
        if not isinstance(name, str) or not NAME.fullmatch(name):
            raise Refused("configuration %d's name %r is not letters, digits, `.`, `_` or `-`" % (i, name))
        if name in names:
            raise Refused("two configurations are named %s" % name)
        names.add(name)
        model = c.get("model")
        if set(c) - {"name", "model"}:
            raise Refused("configuration %s has %s: a configuration is a name and one model" % (name, ", ".join(sorted(set(c) - {"name", "model"}))))
        if not isinstance(model, dict) or any(not model.get(k) for k in ("model", "family", "provider")):
            raise Refused("configuration %s's model is not one { model, family, provider }" % name)
        if model["provider"] not in subscriptions:
            raise Refused("configuration %s is on provider %s, which has no subscription: a run uses subscription quota only" % (name, model["provider"]))
    if pool is not None:
        for c in confs:
            name = c["model"]["model"]
            have = pool.get(name)
            if have:
                # An entry with no provider draws on `model:<name>` (src/config.rs, Model::provider).
                have = {"family": have.get("family"), "provider": have.get("provider") or "model:" + name}
            for key in ("family", "provider"):
                if have and have.get(key) and have[key] != c["model"][key]:
                    raise Refused("configuration %s says %s is of %s %s, but the pool lists it as %s: `yard set` takes the pool's" % (c["name"], c["model"]["model"], key, c["model"][key], have[key]))
    if live is not None:
        if confs[0]["model"]["model"] != live["first"]:
            raise Refused("the first configuration is %s, not the first entry for %s at %s in the recorded commit's config (%s): it is the incumbent" % (confs[0]["model"]["model"], s["step"], s["tier"], live["first"]))
        if s["step"] == "review":
            if live.get("build_family") is None:
                raise Refused("the build model's family at %s cannot be told from the base config's [[models.pool]], so the review family rule cannot be checked" % s["tier"])
            for c in confs:
                if c["model"]["family"] == live["build_family"]:
                    raise Refused("configuration %s's review model is of family %s, the build model's: a review must be by another family" % (c["name"], c["model"]["family"]))
        if s["step"] == "build":
            if live.get("review_family") is None:
                raise Refused("the review model's family at %s cannot be told from the base config's [[models.pool]], so the review family rule cannot be checked" % s["tier"])
            for c in confs:
                if c["model"]["family"] == live["review_family"]:
                    raise Refused("configuration %s's build model is of family %s, the review model's: a review must be by another family" % (c["name"], c["model"]["family"]))
    s["cap"] = float(m.group(1))
    return s


def load_suite(d, subscriptions, lists=None, families=None, pool=None):
    """suite.toml, checked. With the `[models]` lists and the base config's families
    and pool, the incumbent, review family and pool rules are checked too."""
    try:
        with open(os.path.join(d, "suite.toml")) as f:
            text = f.read()
    except OSError as e:
        raise Refused("no suite.toml in %s: %s" % (d, e.strerror))
    s = parse_suite(text)
    live = None if lists is None else live_facts(lists, families or {}, s.get("step"), s.get("tier"))
    return check_suite(s, subscriptions, live, pool)


def read_tasks(d, kind="run"):
    """draw.json's picks with each task's pin, title and body (draw.py's frozen text:
    the pin on the first line, then `# title`, then the body). A run suite has tickets."""
    try:
        with open(os.path.join(d, "draw.json")) as f:
            picks = json.load(f)["picks"]
    except (OSError, ValueError, KeyError) as e:
        raise Refused("the suite has no draw: draw.json cannot be read (%s)" % e)
    if not isinstance(picks, list) or not picks:
        raise Refused("draw.json has no picks: a run suite draws its tickets (bench.md, section 4)")
    out = []
    for p in picks:
        with open(os.path.join(d, "tasks", "%s.md" % p["ticket"])) as f:
            pin, _, rest = f.read().partition("\n")
        title, _, body = rest.strip("\n").partition("\n")
        if pin.strip() != p["pin"] or not title.startswith("# "):
            raise Refused("tasks/%s.md does not start with its pin and a `# ` title" % p["ticket"])
        if (kind == "review" or "head" in p) and not re.fullmatch(r"[0-9a-f]{40}", str(p.get("head", ""))):
            raise Refused("draw.json gives %s no frozen head: a review pick has one" % p["ticket"])
        out.append(dict(p, title=title[2:].strip(), body=body.strip("\n") + "\n"))
    return out


# --- the config files: lists, pool, paths ------------------------------------

_HEADER = re.compile(r'\s*\[(\[)?\s*([A-Za-z_][\w.\-"/ ]*?)\s*\]\]?\s*(?:#.*)?')
_PAIR = re.compile(r"\s*([A-Za-z_][\w-]*)\s*=\s*(.*?)\s*")


def toml_tables(text):
    """[(name, is an array table, {key: value})], the top level first as name ''. A quoted
    string value comes without its quotes, any other as its text. Enough to read paths,
    ids and pool rows: it is not a TOML reader, and a key it cannot read is not seen."""
    out = [("", False, {})]
    for line in text.split("\n"):
        h = _HEADER.fullmatch(line)
        if h:
            out.append((h.group(2).replace(" ", ""), bool(h.group(1)), {}))
            continue
        k = _PAIR.fullmatch(line)
        if k:
            q = re.fullmatch(r'"([^"]*)"\s*(?:#.*)?', k.group(2))
            out[-1][2].setdefault(k.group(1), q.group(1) if q else k.group(2))
    return out


def model_lists(settings):
    """{(step, tier): [model names]} from `yard --json settings`' `models.<step>` rows,
    whose value is one list when every tier has the same, else `small = [..], ..`."""
    rows = settings.get("settings", settings) if isinstance(settings, dict) else settings
    out = {}
    for row in rows:
        m = re.fullmatch(r"models\.(\w+)", row.get("key", ""))
        if not m or m.group(1) not in STEPS:
            continue
        value = row.get("value", "")
        if value.lstrip().startswith("["):
            per = {t: value for t in TIERS}
        else:
            per = dict(re.findall(r"(small|normal|deep)\s*=\s*(\[[^\]]*\])", value))
        for t, lst in per.items():
            out[(m.group(1), t)] = re.findall(r'"([^"]*)"', lst)
    return out


def setting(settings, key):
    """One key's value from `yard --json settings`, or None."""
    rows = settings.get("settings", settings) if isinstance(settings, dict) else settings
    return next((r.get("value") for r in rows if r.get("key") == key), None)


def pool_entries(text):
    """{model: {"family", "provider"}} from a config's `[[models.pool]]` tables and, for
    the family and a provider when it has one, its inline `{ model = .., family = .. }`
    entries. A pool table wins over an inline entry of the same model."""
    out = {}
    for name, array, kv in toml_tables(text):
        if name == "models.pool" and array and kv.get("model"):
            out[kv["model"]] = {"family": kv.get("family"), "provider": kv.get("provider")}
    for t in re.findall(r"\{[^}]*\}", text):
        found = {k: re.search(r'\b%s\s*=\s*"([^"]+)"' % k, t) for k in ("model", "family", "provider")}
        if found["model"] and found["family"]:
            out.setdefault(found["model"].group(1), {"family": found["family"].group(1), "provider": found["provider"] and found["provider"].group(1)})
    return out


def pool_families(text):
    """{model: family} from a config's `[[models.pool]]` tables and inline entries."""
    return {m: e["family"] for m, e in pool_entries(text).items() if e["family"]}


def live_facts(lists, families, step, tier):
    first = (lists.get((step, tier)) or [None])[0]
    review = (lists.get(("review", tier)) or [None])[0]
    build = (lists.get(("build", tier)) or [None])[0]
    return {"first": first, "review_family": families.get(review), "build_family": families.get(build)}


def model_sets(lists, step, tier, model):
    """The `yard set` each instance takes: every step and tier to its one model."""
    out = []
    for st in STEPS:
        for t in TIERS:
            names = lists.get((st, t))
            if (st, t) == (step, tier):
                out.append(("models.%s.%s" % (st, t), model))
            elif names:
                out.append(("models.%s.%s" % (st, t), names[0]))
    return out


# Each is resolved against the instance's directory by yardd, so an absolute path or a
# `..` leaves it; the three addresses are fixed ones a second yardd would share with the
# real one or call it by.
PATH_KEYS = {"": ("database", "clones", "worktrees"), "jobs": ("state", "briefs", "check_tmp"), "service": ("socket", "backup_dir")}
ADDRESS_KEYS = {"console": ("listen",), "service": ("worker_listen",), "client": ("url",)}


def check_isolation(base):
    """Refuses a base config an instance could not keep to its own directory: a path of
    the instance that is absolute, `~` or climbs with `..`, a fixed listen address, or a
    `[client] url`, which would address the real yardd."""
    for name, _, kv in toml_tables(base):
        for key in PATH_KEYS.get(name, ()):
            v = kv.get(key)
            if v is not None and (os.path.isabs(v) or v.startswith("~") or ".." in v.split("/")):
                raise Refused("the base config's %s is %r: an instance's paths stay relative to its own directory (eval.md, section 8.2)" % ("%s.%s" % (name, key) if name else key, v))
        for key in ADDRESS_KEYS.get(name, ()):
            if key in kv:
                raise Refused("the base config sets [%s] %s: an instance has no fixed address, which would collide with or call the real yardd (eval.md, section 8.2)" % (name, key))


def database_of(base):
    v = toml_tables(base)[0][2].get("database")
    if not v or os.path.isabs(v):
        raise Refused("the base config's database is not a relative path: section 8.2 keeps it inside the instance")
    return v


def briefs_of(base):
    """The base config's `[jobs] briefs`, the directory an instance reads its briefs from."""
    return next((kv.get("briefs") for n, _, kv in toml_tables(base) if n == "jobs"), None)


def app_spec(base, base_dir, table):
    """`<app id>:<key file>` of the base config's [github.<table>], the key file made
    absolute against the config's directory."""
    kv = next((k for n, _, k in toml_tables(base) if n == "github." + table), {})
    if "key_credential" in kv:
        raise Refused("[github.%s] uses key_credential, which has no key file to sign with: give --%s-app" % (table, table))
    if not kv.get("app_id") or not kv.get("key_path"):
        raise Refused("the base config's [github.%s] has no app_id and key_path: give --%s-app" % (table, table))
    key = kv["key_path"]
    return "%s:%s" % (kv["app_id"], key if os.path.isabs(key) else os.path.join(base_dir, key))


def instance_config(base, host, repos, template, branch, extra_pool=()):
    """An instance's config: the base, which leaves out [hosts] and [repos], whose key files
    are made absolute against `base_dir` by the caller, then the suite's models the base's
    pool does not list, then its one host with one lane and one build, then each of its
    mirrors from the template, `{repo}` and `{branch}` filled."""
    if re.search(r"(?m)^\s*\[(?:hosts|repos)\b", base):
        raise Refused("the base config names [hosts] or [repos]: the run writes those")
    if "{repo}" not in template or "{branch}" not in template:
        raise Refused("the repo template has no {repo} or no {branch}: each mirror's base branch is the run's")
    out = base.rstrip("\n") + "\n"
    for m in extra_pool:
        out += "\n[[models.pool]]\nmodel = %s\nfamily = %s\nprovider = %s\n" % (json.dumps(m["model"]), json.dumps(m["family"]), json.dumps(m["provider"]))
    out += "\n[hosts.%s]\nlanes = 1\nbuilds = 1\n" % json.dumps(host)
    for r in repos:
        out += "\n" + template.replace("{repo}", r).replace("{branch}", branch).strip("\n") + "\n"
    return out


def absolute_keys(base, base_dir):
    """The base with each App's `key_path` made absolute: the instance's config is in its
    own directory, so a path relative to the base's would point at nothing there."""
    out, table = [], ""
    for line in base.split("\n"):
        h = _HEADER.fullmatch(line)
        if h:
            table = h.group(2).replace(" ", "")
        k = re.fullmatch(r'(\s*key_path\s*=\s*)"([^"]*)"(.*)', line)
        if k and table in ("github.agents", "github.reviewer") and not os.path.isabs(k.group(2)):
            line = '%s"%s"%s' % (k.group(1), os.path.join(base_dir, k.group(2)), k.group(3))
        out.append(line)
    return "\n".join(out)


# --- the settings that have defaults -------------------------------------------


def product_of(url):
    """owner/name from a GitHub remote url, ssh or https."""
    m = re.fullmatch(r"(?:https?://[^/]*/|ssh://[^/]*/|[^@/]+@[^:/]+:)([^/]+)/([^/]+?)(?:\.git)?/?", url.strip())
    if not m:
        raise Refused("the clone's origin %r is not a GitHub remote: give --product" % url)
    return "%s/%s" % m.groups()


def stop_rule(bcfg):
    rule = bcfg.get("stop")
    if not isinstance(rule, dict) or any(k not in rule for k in STOP_KEYS):
        raise Refused("eval/config has no bench.stop with %s: bench.md section 5's stopping rule" % ", ".join(STOP_KEYS))
    return rule


def resolve(world, args, rcfg):
    """Fills each setting the operator left out: the flag, else bench.run in eval/config,
    else what the checkout and base config say. Refuses what has no default."""
    for key in ("product", "owner", "clone", "branch", "run_dir", "base_config", "repo_template", "agents_app", "reviewer_app", "quota_feed", "rulings_log", "poll_secs", "coordinator"):
        if getattr(args, key, None) is None and rcfg.get(key) is not None:
            setattr(args, key, rcfg[key])
    if getattr(args, "from_name", None) is None:
        args.from_name = rcfg.get("from", "bench")
    args.branch = args.branch or "main"
    args.coordinator = args.coordinator or "coordinator"
    args.poll_secs = 60.0 if args.poll_secs is None else float(args.poll_secs)
    args.run_dir = os.path.abspath(os.path.expanduser(os.path.expandvars(args.run_dir or "$HOME/yard-bench")))
    args.repo_template = args.repo_template if args.repo_template and os.path.isabs(args.repo_template) else os.path.join(HERE, args.repo_template or "bench-repo.toml")
    args.clone = args.clone or world.toplevel()
    args.product = args.product or product_of(world.origin(args.clone))
    if not args.base_config:
        raise Refused("no base config: set bench.run.base_config in eval/config or give --base-config, an instance's config without [hosts] or [repos]")
    args.base_config = os.path.abspath(os.path.expanduser(args.base_config))
    if not args.quota_feed:
        feed = setting(world.real("settings"), "quota.feed")
        if not feed:
            raise Refused("no quota feed: `yard settings` has no quota.feed; give --quota-feed")
        args.quota_feed = feed.strip().strip('"')
    return args


# --- side effects, one place so tests can stand in for them -------------------


class World:
    """Everything the run does outside itself. Tests replace it with a fake."""

    def __init__(self, args):
        self.args = args

    def toplevel(self):
        return subprocess.run(["git", "-C", HERE, "rev-parse", "--show-toplevel"], capture_output=True, text=True, check=True).stdout.strip()

    def origin(self, clone):
        r = subprocess.run(["git", "-C", clone, "remote", "get-url", "origin"], capture_output=True, text=True)
        if r.returncode:
            raise Refused("%s has no origin remote: give --product" % clone)
        return r.stdout.strip()

    def real(self, *argv):
        """The real yardd, through the `yard` on PATH and its own config."""
        r = subprocess.run(["yard", "--json", *argv], capture_output=True, text=True)
        if r.returncode:
            raise RuntimeError("yard %s: %s" % (" ".join(argv[:2]), r.stderr.strip()))
        return json.loads(r.stdout) if r.stdout.strip() else None

    def inst(self, d, config, *argv, stdin=None):
        r = second_yardd.yard(d, config, "--json", *argv, input=stdin)
        if r.returncode:
            raise RuntimeError("instance yard %s: %s" % (" ".join(argv[:2]), r.stderr.strip()))
        return json.loads(r.stdout) if r.stdout.strip() else None

    def lists(self, build, base, host, template):
        """The `[models]` lists the base config gives the built binary: the recorded
        commit's own reading, with no yardd running. The base leaves out [hosts] and
        [repos], which a config needs to load, so the reading adds the run's host and a
        placeholder repo."""
        d = os.path.join(build, "lists")
        os.makedirs(d, exist_ok=True)
        config = os.path.join(d, "yard.toml")
        with open(config, "w") as f:
            f.write(instance_config(base, host, ["bench/lists"], template, "main"))
        r = second_yardd.yard(build, config, "--json", "settings", "--direct")
        if r.returncode:
            raise RuntimeError("yard settings --direct on the base config: %s" % r.stderr.strip())
        return model_lists(json.loads(r.stdout))

    def run_exists(self, repo, run):
        return mirror.branch_exists(repo, run)

    def make_mirror(self, repo, pin, run):
        a = self.args
        return mirror.make_bench(a.product, repo, a.clone, pin, run, a.branch)

    def reach(self, repo):
        """What each App lacks on repo: [] when both reach it."""
        lacks = []
        for app, spec in (("agents App", self.args.agents_app), ("reviewer App", self.args.reviewer_app)):
            if not app_reaches(spec, repo):
                lacks.append(app)
        return lacks

    def push(self, repo, commit, branch):
        bench_review.push(mirror.git, self.args.clone, repo, commit, branch)

    def next_ticket(self, db):
        return bench_review.next_ticket(db)

    def ticket_branches(self, repo):
        """The ticket ids whose branch `yard/t-<n>` the mirror already holds."""
        return bench_review.ticket_branch_ids(mirror.remote_refs("https://github.com/%s.git" % repo))

    def start_ids(self, db, after):
        bench_review.start_ids(db, after)

    def review_of(self, db, ticket_id):
        return bench_review.review_of(db, ticket_id)

    def build(self, d):
        second_yardd.build(self.args.commit, self.args.clone, d)

    def start(self, d, config):
        return second_yardd.start(d, config)

    def stop(self, d):
        second_yardd.stop(d)

    def file(self, repo, title, body, run):
        return mirror.file_bench(repo, title, body, run)

    def archive(self, repo):
        mirror.gh("repo", "archive", repo, "--yes")

    def quota(self):
        return read_feed(self.args.quota_feed)

    def questions(self, d, config, ticket):
        """The open questions the instance holds for one of its tickets: [{id, body}]."""
        out = self.inst(d, config, "read", "--for", "all", "--open-questions") or []
        rows = out.get("posts", out) if isinstance(out, dict) else out
        return [p for p in rows if re.sub(r"\D", "", str(p.get("ticket") or "")) == str(ticket)]

    def ask(self, question, ticket, log):
        """The shared answer: measure.py ask, which replays a like question's answer."""
        argv = [sys.executable, "-I", os.path.join(HERE, "measure.py"), "ask", "--arm", "yard", "--ticket", str(ticket), "--log", log, "--question", "-"]
        r = subprocess.run(argv, input=question, capture_output=True, text=True)
        if r.returncode:
            raise RuntimeError("measure.py ask: %s" % r.stderr.strip())
        return r.stdout.strip()

    def measure(self, db, repo, issue, log=None):
        argv = [sys.executable, "-I", os.path.join(HERE, "measure.py"), "row", "--arm", "yard", "--ticket", str(issue), "--db", db, "--repo", repo]
        if log:
            argv += ["--log", log]
        r = subprocess.run(argv, capture_output=True, text=True)
        if r.returncode:
            raise RuntimeError("measure.py row for %s: %s" % (repo, r.stderr.strip()))
        return json.loads(r.stdout)

    def step_of(self, db, ticket_id):
        return job_step(db, ticket_id)

    def now(self):
        return time.time()

    def sleep(self, secs):
        time.sleep(secs)

    def say(self, text):
        print(text, file=sys.stderr, flush=True)


def app_reaches(spec, repo, api="https://api.github.com"):
    """Whether the App `<app id>:<key file>` is installed on repo: GitHub's
    `GET /repos/<repo>/installation`, signed with the App's key by openssl."""
    import base64

    app_id, _, key = spec.partition(":")
    now = int(time.time())

    def b64(raw):
        return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()

    head = b64(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    body = b64(json.dumps({"iat": now - 60, "exp": now + 540, "iss": app_id}).encode())
    sig = subprocess.run(["openssl", "dgst", "-sha256", "-sign", key], input=("%s.%s" % (head, body)).encode(), capture_output=True, check=True).stdout
    req = urllib.request.Request("%s/repos/%s/installation" % (api, repo), headers={"Authorization": "Bearer %s.%s.%s" % (head, body, b64(sig)), "Accept": "application/vnd.github+json"})
    try:
        with urllib.request.urlopen(req, timeout=30):
            return True
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return False
        raise


def read_feed(url):
    """{provider: percent left} from the quota feed: each provider's tightest limit.
    A provider is `{"limits": [{"percent_left": n}, ..]}` or `{"percent_left": n}`. One
    with no number is left out, so `spend` reads it as unread, not as unspent."""
    with urllib.request.urlopen(url, timeout=60) as r:
        data = json.load(r)
    out = {}
    for provider, v in data.items():
        lefts = [x.get("percent_left") for x in v.get("limits", [v])] if isinstance(v, dict) else []
        lefts = [float(x) for x in lefts if isinstance(x, (int, float)) and not isinstance(x, bool)]
        if lefts:
            out[provider] = min(lefts)
    return out


def job_step(db, ticket_id):
    """The step of the ticket's last job in an instance's store: where it stopped."""
    import sqlite3

    try:
        con = sqlite3.connect("file:%s?mode=ro" % db, uri=True)
        row = con.execute("SELECT j.kind FROM jobs j JOIN runs r ON j.run_id = r.id WHERE r.ticket_id = ? ORDER BY j.id DESC LIMIT 1", (ticket_id,)).fetchone()
    except sqlite3.Error:
        return "unknown"
    return row[0] if row else "not started"


# --- the run -----------------------------------------------------------------


def spend(start, now, providers=None):
    """Each provider's drop in percent left since the start; a reset counts as none. A
    provider with no reading at the start or now raises QuotaUnread: no reading is not no
    spend, and the run cannot hold a cap it cannot see."""
    out = {}
    for p in sorted(providers if providers is not None else start):
        if p not in start or p not in now:
            raise QuotaUnread("the quota feed has no reading for %s" % p)
        out[p] = max(0.0, start[p] - now[p])
    return out


def write_scanned(path, value, patterns):
    """Writes JSON only if it passes the private-string scan; a match fails the write."""
    text = json.dumps(value, indent=2, sort_keys=True) + "\n"
    found = bench_scan.classes(text, patterns)
    if found:
        raise bench_scan.PatternsFault("%s would hold a private string: %s; nothing written" % (os.path.basename(path), ", ".join(found)))
    tmp = path + ".new"
    with open(tmp, "w") as f:
        f.write(text)
    os.replace(tmp, path)


def ticket_id(out):
    """The instance's ticket id from `yard --json ticket new`: its `id`, `t-<n>`."""
    found = re.fullmatch(r"t-(\d+)", str((out or {}).get("id", "")))
    if not found:
        raise RuntimeError("yard ticket new printed no ticket id: %s" % out)
    return int(found.group(1))


def wait_for_slots(world, host, n, log, poll_secs):
    """Logs the caps, asks the coordinator once, waits until the caps are lowered by
    `n` lanes and `n` builds. No time limit; the run never lowers them itself."""
    before = world.real("caps", "--host", host)["asked"]
    log["caps_before"] = before
    want = {"lanes": before["lanes"] - n, "builds": before["builds"] - n}
    text = "yard bench run asks for %d lanes and %d builds on %s: one lane and one build per configuration (bench.md, section 5). Please lower the real caps with `yard caps --host %s --lanes %d --builds %d`; the run sets back these caps when it ends." % (n, n, host, host, want["lanes"], want["builds"])
    world.real("post", "--from", world.args.from_name, "--to", world.args.coordinator, "--kind", "note", "--text", text)
    world.say("waiting for the coordinator to lower the caps on %s to lanes %d, builds %d" % (host, want["lanes"], want["builds"]))
    polls = 0
    while True:
        now = world.real("caps", "--host", host)["asked"]
        if now["lanes"] <= want["lanes"] and now["builds"] <= want["builds"]:
            return
        polls += 1
        if polls % 30 == 0:
            world.say("still waiting for the caps on %s: lanes %d, builds %d" % (host, now["lanes"], now["builds"]))
        world.sleep(poll_secs)


def cost_of(shown):
    """A ticket's cost so far in dollars: what its jobs reported and what was estimated."""
    spent = shown.get("spent") or {}
    return float(spent.get("cost_usd") or 0) + float(spent.get("estimated_usd") or 0)


def stop_limit(rule, ended):
    """Section 5's cost limit: a fixed one until three tickets have ended, then the factor
    times their median cost."""
    if len(ended) >= 3:
        limit = rule["median_factor"] * statistics.median(ended)
        if limit > 0:
            return limit
    return rule["initial_cost_usd"]


def stop_reason(rule, shown, ended, now):
    """Why the ticket must stop, or None: it cost more than the limit, or has waited
    wait_hours on a reason that is not one of the exempt (quota-like) ones."""
    cost, limit = cost_of(shown), stop_limit(rule, ended)
    if cost > limit:
        return "cost %.2f dollars is over the limit of %.2f" % (cost, limit)
    w = shown.get("waiting")
    if w and w.get("reason") not in rule["wait_exempt"] and isinstance(w.get("since"), (int, float)):
        hours = (now * 1000 - w["since"]) / 3600000.0
        if hours >= rule["wait_hours"]:
            return "waited %d hours on %s" % (rule["wait_hours"], w.get("reason"))
    return None


def record_stopped(world, instances, cur, log, why):
    """Records one running ticket as stopped at its step."""
    inst = instances[cur["configuration"]]
    try:
        cur["step"] = world.step_of(os.path.join(inst["dir"], inst["db"]), cur["id"])
    except Exception:
        cur["step"] = "unknown"
    cur["reason"] = why
    log["stopped"].append(cur)


def wind_down(world, instances, st, log, why):
    """Records every ticket running as stopped and every one queued as not run. Once."""
    for c, cur in list(st["current"].items()):
        record_stopped(world, instances, cur, log, why)
        del st["current"][c]
    for c, q in st["queue"].items():
        log["not_run"] += [{"ticket": t["ticket"], "configuration": c} for t in q]
        q.clear()


def account_for(log):
    """Every ticket under every configuration ends up in `ran`, `stopped` or `not_run`:
    a run that failed before it started them records them as not run."""
    seen = {(c["ticket"], c["configuration"]) for k in ("ran", "stopped", "not_run") for c in log[k]}
    for conf in log["configurations"]:
        for t in log["tickets"]:
            if (t, conf["name"]) not in seen:
                log["not_run"].append({"ticket": t, "configuration": conf["name"]})


def start_ticket(world, suite, inst, c, t, run_id, st):
    repo = inst["mirrors"][t["ticket"]]
    want = None
    if suite["kind"] == "review":
        # The ticket's branch must hold the frozen head before yardd claims the ticket, so
        # the head is pushed under the id the instance will give it (D-569-2). A reused
        # mirror keeps earlier runs' ticket branches, which may hold other heads, so the
        # instance's ids start past every one: no branch is forced, none collides.
        db = os.path.join(inst["dir"], inst["db"])
        held = world.ticket_branches(repo)
        if held and max(held) >= world.next_ticket(db):
            world.start_ids(db, max(held))
        want = world.next_ticket(db)
        world.push(repo, t["head"], "yard/t-%d" % want)
    issue = world.file(repo, t["title"], t["body"], run_id)
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
        f.write(t["body"])
    try:
        out = world.inst(inst["dir"], inst["config"], "ticket", "new", "--repo", repo, "--title", t["title"], "--summary", t["title"].encode()[:140].decode(errors="ignore"), "--body-file", f.name, "--as-is", "--kind", t["kind"], "--tier", suite["tier"], "--github-issue", str(issue))
    finally:
        os.remove(f.name)
    got = ticket_id(out)
    if want is not None and got != want:
        raise RuntimeError("the instance gave t-%d, not t-%d, whose branch holds the frozen head" % (got, want))
    st["current"][c] = {"ticket": t["ticket"], "configuration": c, "id": got, "issue": issue, "repo": repo, "started": world.now()}
    if want is not None:
        st["current"][c]["head"] = t["head"]


def answer_questions(world, instances, st, log_prefix):
    """Routes each new question of a running ticket through the shared replay, one log per
    suite ticket, and gives the instance the answer."""
    for c, cur in st["current"].items():
        inst = instances[c]
        for q in world.questions(inst["dir"], inst["config"], cur["id"]):
            key = (c, q["id"])
            if key in st["answered"]:
                continue
            answer = world.ask(q["body"], cur["issue"], "%s.%s.jsonl" % (log_prefix, cur["ticket"]))
            world.inst(inst["dir"], inst["config"], "answer", "t-%d" % cur["id"], "--text", answer)
            st["answered"].add(key)


def run_tickets(world, suite, instances, tasks, log, st, rule, args, run_id, save):
    """Each instance runs its tickets one at a time. Returns True when the quota stopped
    the run. A pass reads the quota before it starts or finishes anything: a ticket that
    closes as the cap is crossed still ends the run at the cap."""
    st["queue"].update({c: list(tasks) for c in instances})
    queue, current = st["queue"], st["current"]
    providers = {c["model"]["provider"] for c in suite["configurations"]}
    while True:
        shown = {}
        for c, cur in list(current.items()):
            inst = instances[c]
            shown[c] = world.inst(inst["dir"], inst["config"], "ticket", "show", "t-%d" % cur["id"]) or {}
            if shown[c].get("state") == "closed":
                cur["ended"] = world.now()
                cur["cost_usd"] = cost_of(shown[c])
                st["ended_costs"].append(cur["cost_usd"])
                log["ran"].append(cur)
                del current[c]
                save()
            elif suite["kind"] == "review" and bench_review.advance(world, inst, cur, shown[c]):
                # Its first review is recorded: nothing after it is measured (section 5).
                stop_jobs(world, inst, cur)
                cur["jobs_stopped"], cur["ended"] = True, world.now()
                cur["cost_usd"] = cur["review"]["cost_usd"]
                st["ended_costs"].append(cur["cost_usd"])
                if cur["review"]["commit"] != cur["head"]:
                    record_stopped(world, instances, cur, log, "head moved: the review saw another commit than the frozen head")
                else:
                    log["ran"].append(cur)
                del current[c]
                save()
        try:
            used = spend(log["quota_start"], world.quota(), providers)
        except Exception as e:
            log["quota_unread"] = e.args[0] if isinstance(e, QuotaUnread) else "the quota feed could not be read (%s)" % type(e).__name__
            world.say("%s: winding down every instance" % log["quota_unread"])
            wind_down(world, instances, st, log, "quota unread")
            return True
        over = sorted(p for p in providers if used[p] >= suite["cap"])
        if over:
            world.say("quota_cap %s%% reached for %s: winding down every instance" % (suite["cap"], ", ".join(over)))
            log["cap_reached"] = over
            wind_down(world, instances, st, log, "quota cap")
            return True
        if not current and not any(queue.values()):
            return False
        for c, inst in instances.items():
            if c not in current and queue[c]:
                start_ticket(world, suite, inst, c, queue[c].pop(0), run_id, st)
        for c, cur in list(current.items()):
            why = stop_reason(rule, shown.get(c, {}), st["ended_costs"], world.now())
            if why:
                inst = instances[c]
                record_stopped(world, instances, cur, log, why)
                stop_jobs(world, inst, cur)
                cur["jobs_stopped"] = True
                del current[c]
                save()
        if suite["kind"] == "run":  # a review run replays no rulings (D-569-1)
            answer_questions(world, instances, st, args.rulings_log)
        world.sleep(args.poll_secs)


def stop_jobs(world, inst, cur):
    """Stop the ticket's jobs in its instance: they run in sessions of their own and outlive
    yardd. A ticket with no job running has nothing to stop, which yard reports as an error."""
    try:
        world.inst(inst["dir"], inst["config"], "job", "stop", "--why", STOP_WHY, "t-%d" % cur["id"])
    except RuntimeError as e:
        if "no job running" not in str(e):
            raise


def archive_all(world, st, attempt):
    for i, repo in enumerate(st["made"], 1):
        attempt("archive mirror %d" % i, world.archive, repo)


def end_steps(world, args, suite, log, st, instances, results, patterns, save):
    """Every end step, each tried alone: one failing is recorded and the rest still run."""
    errors = log.setdefault("cleanup_errors", [])

    def attempt(what, fn, *a):
        try:
            return fn(*a)
        except Exception as e:  # the class alone: a message could hold text the scan refuses
            errors.append("%s: %s" % (what, type(e).__name__))

    for cur in log["stopped"]:
        if not cur.get("jobs_stopped") and cur["configuration"] in instances:
            inst = instances[cur["configuration"]]
            attempt("stop jobs of %s (%s)" % (cur["ticket"], cur["configuration"]), stop_jobs, world, inst, cur)
            cur["jobs_stopped"] = True
    for c, inst in instances.items():
        attempt("stop instance %s" % c, world.stop, inst["dir"])
    if "caps_before" in log and suite is not None:
        before = log["caps_before"]
        attempt("restore the caps", world.real, "caps", "--host", suite["host"], "--lanes", str(before["lanes"]), "--builds", str(before["builds"]), "--jobs", str(before["jobs"]))
        log["caps_restored"] = not any(e.startswith("restore the caps") for e in errors)
    if "quota_start" in log:
        try:
            log["quota_end"] = world.quota()
        except Exception as e:  # the end reading is reported; its absence is too
            log["quota_end"] = {"unread": type(e).__name__}
    if suite is not None and suite["kind"] == "review":
        attempt("write the review measures", bench_review.write_review_results, results, suite["seed"], st.get("tasks", {}),
                log["ran"] + [c for c in log["stopped"] if "review" in c],
                lambda path, value: write_scanned(path, value, patterns))
    for cur in log["ran"] if suite is None or suite["kind"] == "run" else []:
        inst = instances.get(cur["configuration"])
        if inst is None:
            continue
        what = "measures of %s (%s)" % (cur["ticket"], cur["configuration"])
        measures = attempt(what, world.measure, os.path.join(inst["dir"], inst["db"]), cur["repo"], cur["issue"], "%s.%s.jsonl" % (args.rulings_log, cur["ticket"]) if args.rulings_log else None)
        if measures is not None:
            attempt("write " + what, write_scanned, os.path.join(results, "%s.%s.json" % (cur["ticket"], cur["configuration"])), measures, patterns)
    archive_all(world, st, attempt)
    log["archived"] = not any(e.startswith("archive") for e in errors)
    attempt("write the log", save)
    return errors


def run(world, args):
    """The whole run; returns its exit code."""
    cfg = mirror.load_config(args.config)
    bcfg = cfg.get("bench", {})
    subs = bcfg.get("subscriptions", [])
    log = suite = None
    st = {"made": [], "instances": {}, "current": {}, "queue": {}, "answered": set(), "ended_costs": []}
    try:
        patterns = bench_scan.listed()
        rule = stop_rule(bcfg)
        resolve(world, args, bcfg.get("run") or {})
        with open(args.base_config) as f:
            base = f.read()
        with open(args.repo_template) as f:
            template = f.read()
        if not re.fullmatch(r"[0-9a-f]{40}", args.commit):
            raise Refused("--commit %r is not a full commit id" % args.commit)
        name = os.path.basename(os.path.normpath(args.suite))
        if not NAME.fullmatch(name):
            raise Refused("the suite's directory name %r cannot name a mirror" % name)
        run_id = args.run if args.run is not None else time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(world.now()))
        if not RUN_ID.fullmatch(run_id) or run_id.endswith(".lock"):
            raise Refused("--run %r is not a name of letters, digits, `.`, `_` and `-` that fits under results/ and in a branch name" % run_id)
        results = os.path.join(args.suite, "results", run_id)
        if os.path.exists(results):
            raise Refused("%s exists: a run's results are never written over; use another --run" % results)
        check_isolation(base)
        db = database_of(base)
        suite = load_suite(args.suite, subs)
        tasks = read_tasks(args.suite, suite["kind"])
        st["tasks"] = {t["ticket"]: t for t in tasks}
        confs = [c["name"] for c in suite["configurations"]]
        mirrors = {c: {t["ticket"]: mirror.bench_mirror(args.product, name, t["ticket"], c, args.owner) for t in tasks} for c in confs}
        taken = [r for c in confs for r in mirrors[c].values() if world.run_exists(r, run_id)]
        if taken:
            raise Refused("%s already has the branch bench/%s: use another --run" % (taken[0], run_id))
        base_dir = os.path.dirname(args.base_config)
        base = absolute_keys(base, base_dir)
        args.agents_app = args.agents_app or app_spec(base, base_dir, "agents")
        args.reviewer_app = args.reviewer_app or app_spec(base, base_dir, "reviewer")
    except (Refused, OSError, bench_scan.PatternsFault) as e:
        print("refused: %s" % e, file=sys.stderr)
        return BAD_INPUT

    os.makedirs(results)
    args.rulings_log = args.rulings_log or os.path.join(results, "rulings")
    errors = []
    log = {"suite": name, "run": run_id, "commit": args.commit, "configurations": suite["configurations"], "quota_cap": suite["quota_cap"],
           "tickets": [t["ticket"] for t in tasks], "ran": [], "stopped": [], "not_run": []}
    path = os.path.join(results, "run.json")

    def save():
        write_scanned(path, log, patterns)

    refused = early = False
    old = {}
    for sig in (signal.SIGTERM,):
        try:
            old[sig] = signal.signal(sig, _interrupted)
        except ValueError:  # not the main thread: the caller owns signals
            pass
    try:
        save()
        build = os.path.join(args.run_dir, "build")
        world.build(build)
        lists = world.lists(build, base, suite["host"], template)
        suite = load_suite(args.suite, subs, lists, pool_families(base), pool_entries(base))
        for c in confs:
            for t in tasks:
                repo = mirrors[c][t["ticket"]]
                st["made"].append(repo)
                world.make_mirror(repo, t["pin"], run_id)
        missing = [(r, world.reach(r)) for c in confs for r in mirrors[c].values()]
        missing = [(r, lacks) for r, lacks in missing if lacks]
        if missing:
            for r, lacks in missing:
                print("%s: %s cannot reach it" % (r, " and ".join(lacks)), file=sys.stderr)
            log["missing_access"] = [{"mirror": r, "lacks": lacks} for r, lacks in missing]
            raise Refused("install the Apps on the mirrors above (the owner's to do), then run again; no ticket started")
        wait_for_slots(world, suite["host"], len(confs), log, args.poll_secs)
        log["quota_start"] = world.quota()
        missing_q = sorted({c["model"]["provider"] for c in suite["configurations"]} - set(log["quota_start"]))
        if missing_q:
            raise Refused("the quota feed has no reading for %s" % ", ".join(missing_q))
        save()
        extra = [c["model"] for c in suite["configurations"] if c["model"]["model"] not in pool_entries(base)]
        for c in suite["configurations"]:
            d = os.path.join(args.run_dir, c["name"])
            os.makedirs(os.path.join(d, "bin"), exist_ok=True)
            for b in second_yardd.BINARIES:
                if os.path.exists(second_yardd.bin_path(build, b)):
                    shutil.copy2(second_yardd.bin_path(build, b), second_yardd.bin_path(d, b))
            src = os.path.join(build, "src", "yard", "briefs")  # the recorded commit's own briefs
            if briefs_of(base) and os.path.isdir(src):
                shutil.copytree(src, os.path.join(d, briefs_of(base)), dirs_exist_ok=True)
            config = os.path.join(d, "yard.toml")
            with open(config, "w") as f:
                f.write(instance_config(base, suite["host"], sorted(mirrors[c["name"]].values()), template, mirror.run_branch(run_id), extra))
            st["instances"][c["name"]] = {"dir": d, "config": config, "db": db, "mirrors": mirrors[c["name"]]}
            world.start(d, config)
            for key, model in model_sets(lists, suite["step"], suite["tier"], c["model"]["model"]):
                world.inst(d, config, "set", key, json.dumps([model]), "--why", "bench %s, configuration %s" % (name, c["name"]))
        early = run_tickets(world, suite, st["instances"], tasks, log, st, rule, args, run_id, save)
    except Refused as e:
        print("refused: %s" % e, file=sys.stderr)
        refused = True
    except (Interrupted, KeyboardInterrupt) as e:
        log["interrupted"] = e.args[0] if isinstance(e, Interrupted) else type(e).__name__
        world.say("interrupted: ending the run")
        early = True
    except BaseException as e:  # the run fails; the end steps still run, and the class is logged
        log["error"] = type(e).__name__
        world.say("the run failed (%s): ending it" % type(e).__name__)
        early = True
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN) if old else None
        try:
            wind_down(world, st["instances"], st, log, "interrupted" if "interrupted" in log else "the run ended")
            account_for(log)
            errors = end_steps(world, args, suite, log, st, st["instances"], results, patterns, save)
        finally:
            for sig, handler in old.items():
                signal.signal(sig, handler)
    if refused:
        return BAD_INPUT
    return STOPPED if (early or log["stopped"] or log["not_run"] or errors or "error" in log) else 0


def _interrupted(signum, frame):
    raise Interrupted(signal.Signals(signum).name)


def main(argv=None, world=None):
    p = argparse.ArgumentParser(prog="yard bench run", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("suite", help="the suite's directory, bench/<suite>, or its name")
    p.add_argument("--commit", required=True, help="the commit both binaries are built from, in full; written in the run's log")
    p.add_argument("--config", default=os.path.join(HERE, "config"))
    p.add_argument("--run", help="the run's name under results/ and its branch bench/<run>; the start time in UTC by default")
    for flag, what in (("product", "owner/name of yard's repo; the clone's origin by default"),
                       ("owner", "the mirrors' owner; the product's by default"),
                       ("clone", "a clone of yard's repo holding --commit and every pin; this checkout by default"),
                       ("branch", "the product's base branch the mirrors take; main by default"),
                       ("run-dir", "where the instances' directories go, outside the real yardd's and the repo; $HOME/yard-bench by default"),
                       ("base-config", "an instance's config without [hosts] or [repos], with relative paths; bench.run.base_config in eval/config by default"),
                       ("repo-template", "one [repos.\"{repo}\"] table with {repo} and {branch}; eval/bench-repo.toml by default"),
                       ("agents-app", "the agents App as <app id>:<key file>; the base config's [github.agents] by default"),
                       ("reviewer-app", "the reviewer App as <app id>:<key file>; the base config's [github.reviewer] by default"),
                       ("quota-feed", "the quota feed's URL; the real yardd's quota.feed by default"),
                       ("rulings-log", "eval.md section 6's ruling log, one file per suite ticket from this prefix, shared by every configuration; results/<run>/rulings by default"),
                       ("coordinator", "who the slot request goes to; coordinator by default"),
                       ("poll-secs", "seconds between passes; 60 by default")):
        p.add_argument("--" + flag, help=what)
    p.add_argument("--from", dest="from_name", help="the role running the bench, who posts the slot request; bench by default")
    args = p.parse_args(argv)
    if not os.path.isdir(args.suite) and NAME.fullmatch(args.suite):
        args.suite = os.path.join("bench", args.suite)
    return run(world or World(args), args)


if __name__ == "__main__":
    sys.exit(main())
