#!/usr/bin/env python3
"""The bench's run of a `run` suite (docs/design/bench.md, section 5; D-568-1, D-568-2).

  bench_run.py <suite> --commit <sha> ...   run the suite's drawn tickets under each configuration

Run from `yard/`, as `yard bench run` does. In order, and starting no ticket until
each step holds:

 1. suite.toml loads and passes section 3's rules; a refused suite exits 2.
 2. One mirror per ticket per configuration is made with mirror.py; the run checks
    both Apps reach every mirror and exits 2 listing what each lacks. It never
    changes which repos the Apps reach: that widens a permission, the owner's.
 3. The binary is built once from --commit (second_yardd.py).
 4. The real yardd's caps on the suite's host are logged, one message asks the
    coordinator to lower them by one lane and one build per configuration, and the
    run waits, with no time limit, until they are. It never lowers them itself.
 5. The quota feed's start reading is logged.
 6. One second yardd per configuration starts, every one before any ticket runs.
    Each names only its own configuration's mirrors, runs one lane and one build,
    and has every `models.<step>.<tier>` set to one model: the configuration's for
    the suite's step and tier, the live first entry for every other.
 7. Each instance runs its tickets one at a time. When any provider's spend (the
    drop in its percent left since the start, the real yardd's spend included)
    reaches quota_cap, every instance winds down: a ticket running is recorded as
    stopped at its step, counted for no configuration, and the rest as not run.
 8. At the end the instances stop, the logged caps are set back, each ended
    ticket's measures are written through measure.py, and the mirrors are archived.

Writes bench/<suite>/results/<run>/: run.json (the log: the commit, the caps
before, the quota readings at start and end, and each ticket's outcome) and one
<ticket>.<configuration>.json of measures per ticket that ended. Every file passes
bench_scan.py before it is written; a match fails the write.

Exit 0 when every ticket ran under every configuration; 1 when the run stopped
early, with the tickets not run recorded; 2 for bad input, a refused suite or a
mirror an App cannot reach. Standard library only.
"""
import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
RUN_STEPS = ("build", "fix", "questions", "diagnose")
STEPS = ("diagnose", "build", "review", "behaviour", "questions", "fix", "verify")
TIERS = ("small", "normal", "deep")
CONFIGURATIONS = (2, 3)
NAME = re.compile(r"[A-Za-z0-9_.-]+")
BAD_INPUT, STOPPED = 2, 1


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


bench_scan = _load("bench_scan")
mirror = _load("mirror")
second_yardd = _load("second_yardd")


class Refused(Exception):
    """Bad input: the run starts nothing and exits 2."""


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


def check_suite(s, subscriptions, live=None):
    """Section 3's rules and section 5's subscription rule. `live`, when given, is
    {"first": the live first entry for the suite's step and tier, "review_family":
    the family of the live first review entry at that tier, or None when it cannot
    be told}. Raises Refused with the first rule broken."""
    if s.get("kind") == "review":
        raise Refused("a review suite is not run by yard bench run")
    if s.get("kind") != "run":
        raise Refused("kind %r is not run" % s.get("kind"))
    if s.get("step") not in RUN_STEPS:
        raise Refused("step %r is not one of a run suite's steps: %s" % (s.get("step"), ", ".join(RUN_STEPS)))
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
    if live is not None:
        if confs[0]["model"]["model"] != live["first"]:
            raise Refused("the first configuration is %s, not the live first entry for %s at %s (%s): it is the incumbent" % (confs[0]["model"]["model"], s["step"], s["tier"], live["first"]))
        if s["step"] == "build":
            if live.get("review_family") is None:
                raise Refused("the live review model's family at %s cannot be told from the base config's [[models.pool]], so the review family rule cannot be checked" % s["tier"])
            for c in confs:
                if c["model"]["family"] == live["review_family"]:
                    raise Refused("configuration %s's build model is of family %s, the live review model's: a review must be by another family" % (c["name"], c["model"]["family"]))
    s["cap"] = float(m.group(1))
    return s


def load_suite(d, subscriptions, lists=None, families=None):
    """suite.toml, checked. With the live `[models]` lists and the base config's
    families, the incumbent and review family rules are checked too."""
    try:
        with open(os.path.join(d, "suite.toml")) as f:
            text = f.read()
    except OSError as e:
        raise Refused("no suite.toml in %s: %s" % (d, e.strerror))
    s = parse_suite(text)
    live = None if lists is None else live_facts(lists, families or {}, s.get("step"), s.get("tier"))
    return check_suite(s, subscriptions, live)


def read_tasks(d):
    """draw.json's picks with each task's pin, title and body (draw.py's frozen text:
    the pin on the first line, then `# title`, then the body)."""
    try:
        with open(os.path.join(d, "draw.json")) as f:
            picks = json.load(f)["picks"]
    except (OSError, ValueError, KeyError) as e:
        raise Refused("the suite has no draw: draw.json cannot be read (%s)" % e)
    out = []
    for p in picks:
        with open(os.path.join(d, "tasks", "%s.md" % p["ticket"])) as f:
            pin, _, rest = f.read().partition("\n")
        title, _, body = rest.strip("\n").partition("\n")
        if pin.strip() != p["pin"] or not title.startswith("# "):
            raise Refused("tasks/%s.md does not start with its pin and a `# ` title" % p["ticket"])
        out.append(dict(p, title=title[2:].strip(), body=body.strip("\n") + "\n"))
    return out


# --- the live [models] -------------------------------------------------------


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


def pool_families(text):
    """{model: family} from a config's `[[models.pool]]` tables and inline entries."""
    out = {}
    blocks = re.split(r"(?m)^\s*\[", text)
    for b in blocks:
        if b.startswith("[models.pool]]"):
            mo = re.search(r'(?m)^\s*model\s*=\s*"([^"]+)"', b)
            fa = re.search(r'(?m)^\s*family\s*=\s*"([^"]+)"', b)
            if mo and fa:
                out[mo.group(1)] = fa.group(1)
    for t in re.findall(r"\{[^}]*\}", text):
        mo, fa = re.search(r'\bmodel\s*=\s*"([^"]+)"', t), re.search(r'\bfamily\s*=\s*"([^"]+)"', t)
        if mo and fa:
            out.setdefault(mo.group(1), fa.group(1))
    return out


def live_facts(lists, families, step, tier):
    first = (lists.get((step, tier)) or [None])[0]
    review = (lists.get(("review", tier)) or [None])[0]
    return {"first": first, "review_family": families.get(review)}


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


# --- side effects, one place so tests can stand in for them -------------------


class World:
    """Everything the run does outside itself. Tests replace it with a fake."""

    def __init__(self, args):
        self.args = args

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

    def make_mirror(self, repo, pin):
        a = self.args
        return mirror.make_bench(a.product, repo, a.clone, pin, a.branch)

    def reach(self, repo):
        """What each App lacks on repo: [] when both reach it."""
        lacks = []
        for app, spec in (("agents App", self.args.agents_app), ("reviewer App", self.args.reviewer_app)):
            if not app_reaches(spec, repo):
                lacks.append(app)
        return lacks

    def build(self, d):
        second_yardd.build(self.args.commit, self.args.clone, d)

    def start(self, d, config):
        return second_yardd.start(d, config)

    def stop(self, d):
        second_yardd.stop(d)

    def file(self, repo, title, body):
        return mirror.file_bench(repo, title, body)

    def archive(self, repo):
        mirror.gh("repo", "archive", repo, "--yes")

    def quota(self):
        return read_feed(self.args.quota_feed)

    def measure(self, db, repo):
        argv = [sys.executable, "-I", os.path.join(HERE, "measure.py"), "row", "--arm", "yard", "--ticket", "1", "--db", db, "--repo", repo]
        if self.args.rulings_log:
            argv += ["--log", self.args.rulings_log]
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


def app_reaches(spec, repo):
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
    req = urllib.request.Request("https://api.github.com/repos/%s/installation" % repo, headers={"Authorization": "Bearer %s.%s.%s" % (head, body, b64(sig)), "Accept": "application/vnd.github+json"})
    try:
        with urllib.request.urlopen(req, timeout=30):
            return True
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return False
        raise


def read_feed(url):
    """{provider: percent left} from the quota feed: each provider's tightest limit.
    A provider is `{"limits": [{"percent_left": n}, ..]}` or `{"percent_left": n}`."""
    with urllib.request.urlopen(url, timeout=60) as r:
        data = json.load(r)
    out = {}
    for provider, v in data.items():
        lefts = [x.get("percent_left") for x in v.get("limits", [v])] if isinstance(v, dict) else []
        lefts = [float(x) for x in lefts if isinstance(x, (int, float))]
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


def spend(start, now):
    """Each provider's drop in percent left since the start; a reset counts as none."""
    return {p: max(0.0, start[p] - now[p]) for p in start if p in now}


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


def instance_config(base, host, repos, template):
    """An instance's config: the base, which leaves out [hosts] and [repos], then its
    one host with one lane and one build, then each of its mirrors from the template."""
    if re.search(r"(?m)^\s*\[(?:hosts|repos)\b", base):
        raise Refused("the base config names [hosts] or [repos]: the run writes those")
    if "{repo}" not in template:
        raise Refused("the repo template has no {repo}")
    out = base.rstrip("\n") + "\n\n[hosts.%s]\nlanes = 1\nbuilds = 1\n" % json.dumps(host)
    for r in repos:
        out += "\n" + template.replace("{repo}", r).strip("\n") + "\n"
    return out


def database_of(base):
    m = re.search(r'(?m)^\s*database\s*=\s*"([^"]+)"', base)
    if not m or os.path.isabs(m.group(1)):
        raise Refused("the base config's database is not a relative path: section 8.2 keeps it inside the instance")
    return m.group(1)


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


def run_tickets(world, suite, instances, tasks, log, poll_secs):
    """Each instance runs its tickets one at a time. Returns True when the quota cap
    stopped the run. A ticket ends when its instance closes it."""
    queue = {c: list(tasks) for c in instances}
    current = {}
    providers = {c["model"]["provider"] for c in suite["configurations"]}
    while True:
        for c, inst in instances.items():
            if c not in current and queue[c]:
                t = queue[c].pop(0)
                repo = inst["mirrors"][t["ticket"]]
                issue = world.file(repo, t["title"], t["body"])
                with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
                    f.write(t["body"])
                try:
                    out = world.inst(inst["dir"], inst["config"], "ticket", "new", "--repo", repo, "--title", t["title"], "--body-file", f.name, "--kind", t["kind"], "--tier", suite["tier"], "--github-issue", str(issue))
                finally:
                    os.remove(f.name)
                current[c] = {"ticket": t["ticket"], "configuration": c, "id": ticket_id(out), "repo": repo, "started": world.now()}
        for c, cur in list(current.items()):
            inst = instances[c]
            shown = world.inst(inst["dir"], inst["config"], "ticket", "show", "t-%d" % cur["id"])
            if shown.get("state") == "closed":
                cur["ended"] = world.now()
                log["ran"].append(cur)
                del current[c]
        if not current and not any(queue.values()):
            return False
        used = spend(log["quota_start"], world.quota())
        over = sorted(p for p in providers if used.get(p, 0.0) >= suite["cap"])
        if over:
            world.say("quota_cap %s%% reached for %s: winding down every instance" % (suite["cap"], ", ".join(over)))
            log["cap_reached"] = over
            for c, cur in current.items():
                cur["step"] = world.step_of(os.path.join(instances[c]["dir"], instances[c]["db"]), cur["id"])
                log["stopped"].append(cur)
            for c, q in queue.items():
                log["not_run"] += [{"ticket": t["ticket"], "configuration": c} for t in q]
            return True
        world.sleep(poll_secs)


def run(world, args):
    """The whole run; returns its exit code."""
    cfg = mirror.load_config(args.config)
    subs = cfg.get("bench", {}).get("subscriptions", [])
    try:
        patterns = bench_scan.listed()
        with open(args.base_config) as f:
            base = f.read()
        with open(args.repo_template) as f:
            template = f.read()
        if not re.fullmatch(r"[0-9a-f]{40}", args.commit):
            raise Refused("--commit %r is not a full commit id" % args.commit)
        name = os.path.basename(os.path.normpath(args.suite))
        if not NAME.fullmatch(name):
            raise Refused("the suite's directory name %r cannot name a mirror" % name)
        lists = model_lists(world.real("settings"))
        suite = load_suite(args.suite, subs, lists, pool_families(base))
        tasks = read_tasks(args.suite)
        db = database_of(base)
    except (Refused, OSError, bench_scan.PatternsFault) as e:
        print("refused: %s" % e, file=sys.stderr)
        return BAD_INPUT
    confs = [c["name"] for c in suite["configurations"]]
    run_id = args.run or time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(world.now()))
    results = os.path.join(args.suite, "results", run_id)
    os.makedirs(results, exist_ok=True)
    log = {"suite": name, "run": run_id, "commit": args.commit, "configurations": suite["configurations"], "quota_cap": suite["quota_cap"],
           "tickets": [t["ticket"] for t in tasks], "ran": [], "stopped": [], "not_run": []}
    path = os.path.join(results, "run.json")
    write_scanned(path, log, patterns)

    owner = args.owner
    mirrors = {c: {t["ticket"]: mirror.bench_mirror(args.product, name, t["ticket"], c, owner) for t in tasks} for c in confs}
    try:
        for c in confs:
            for t in tasks:
                world.make_mirror(mirrors[c][t["ticket"]], t["pin"])
    except mirror.SetupFault as e:
        print("refused: %s; no ticket started" % e, file=sys.stderr)
        return BAD_INPUT
    missing = [(r, world.reach(r)) for c in confs for r in mirrors[c].values()]
    missing = [(r, lacks) for r, lacks in missing if lacks]
    if missing:
        for r, lacks in missing:
            print("%s: %s cannot reach it" % (r, " and ".join(lacks)), file=sys.stderr)
        print("refused: install the Apps on the mirrors above (the owner's to do), then run again; no ticket started", file=sys.stderr)
        log["missing_access"] = [{"mirror": r, "lacks": lacks} for r, lacks in missing]
        write_scanned(path, log, patterns)
        return BAD_INPUT

    build = os.path.join(args.run_dir, "build")
    world.build(build)
    instances, early = {}, True
    try:
        wait_for_slots(world, suite["host"], len(confs), log, args.poll_secs)
        log["quota_start"] = world.quota()
        missing_q = sorted({c["model"]["provider"] for c in suite["configurations"]} - set(log["quota_start"]))
        if missing_q:
            raise Refused("the quota feed has no reading for %s" % ", ".join(missing_q))
        write_scanned(path, log, patterns)
        for c in suite["configurations"]:
            d = os.path.join(args.run_dir, c["name"])
            os.makedirs(os.path.join(d, "bin"), exist_ok=True)
            for b in second_yardd.BINARIES:
                if os.path.exists(second_yardd.bin_path(build, b)):
                    shutil.copy2(second_yardd.bin_path(build, b), second_yardd.bin_path(d, b))
            config = os.path.join(d, "yard.toml")
            with open(config, "w") as f:
                f.write(instance_config(base, suite["host"], sorted(mirrors[c["name"]].values()), template))
            instances[c["name"]] = {"dir": d, "config": config, "db": db, "mirrors": mirrors[c["name"]]}
            world.start(d, config)
            for key, model in model_sets(lists, suite["step"], suite["tier"], c["model"]["model"]):
                world.inst(d, config, "set", key, json.dumps([model]), "--why", "bench %s, configuration %s" % (name, c["name"]))
        early = run_tickets(world, suite, instances, tasks, log, args.poll_secs)
    except Refused as e:
        print("refused: %s" % e, file=sys.stderr)
        early = None
    finally:
        for inst in instances.values():
            world.stop(inst["dir"])
        if "caps_before" in log:
            before = log["caps_before"]
            world.real("caps", "--host", suite["host"], "--lanes", str(before["lanes"]), "--builds", str(before["builds"]), "--jobs", str(before["jobs"]))
            log["caps_restored"] = True
        if "quota_start" in log:
            try:
                log["quota_end"] = world.quota()
            except Exception as e:  # the end reading is reported; its absence is too
                log["quota_end"] = {"unread": str(e)}
        for cur in log["ran"]:
            inst = instances[cur["configuration"]]
            measures = world.measure(os.path.join(inst["dir"], inst["db"]), cur["repo"])
            write_scanned(os.path.join(results, "%s.%s.json" % (cur["ticket"], cur["configuration"])), measures, patterns)
        for c in confs:
            for r in mirrors[c].values():
                world.archive(r)
        log["archived"] = True
        write_scanned(path, log, patterns)
    if early is None:
        return BAD_INPUT
    return STOPPED if early else 0


def main(argv=None, world=None):
    p = argparse.ArgumentParser(prog="yard bench run", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("suite", help="the suite's directory, bench/<suite>, or its name")
    p.add_argument("--commit", required=True, help="the commit both binaries are built from, in full; written in the run's log")
    p.add_argument("--config", default=os.path.join(HERE, "config"))
    p.add_argument("--product", required=True, help="owner/name of yard's repo")
    p.add_argument("--owner", help="the mirrors' owner; the product's by default")
    p.add_argument("--clone", required=True, help="a clone of yard's repo holding --commit and every pin")
    p.add_argument("--branch", default="main")
    p.add_argument("--run-dir", required=True, help="where the instances' directories go, outside the real yardd's and the repo")
    p.add_argument("--base-config", required=True, help="an instance's config without [hosts] or [repos], with relative paths")
    p.add_argument("--repo-template", required=True, help="one [repos.\"{repo}\"] table; {repo} is each mirror")
    p.add_argument("--agents-app", required=True, help="the agents App as <app id>:<key file>")
    p.add_argument("--reviewer-app", required=True, help="the reviewer App as <app id>:<key file>")
    p.add_argument("--quota-feed", required=True, help="the quota feed's URL")
    p.add_argument("--from", dest="from_name", required=True, help="the role running the bench, who posts the slot request")
    p.add_argument("--coordinator", default="coordinator", help="who the slot request goes to")
    p.add_argument("--rulings-log", help="eval.md section 6's ruling log, shared by every configuration")
    p.add_argument("--run", help="the run's name under results/; the start time in UTC by default")
    p.add_argument("--poll-secs", type=float, default=60.0)
    args = p.parse_args(argv)
    if not os.path.isdir(args.suite) and NAME.fullmatch(args.suite):
        args.suite = os.path.join("bench", args.suite)
    return run(world or World(args), args)


if __name__ == "__main__":
    sys.exit(main())
