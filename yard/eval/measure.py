#!/usr/bin/env python3
"""The paired eval's measures (docs/design/eval.md, ticket E3).

  measure.py row         one ticket's layer A row for one arm (section 7)
  measure.py share       one `old` ticket's share of the scheduler's fixed work (section 7.1)
  measure.py judge-input the judge's input for a merged ticket, with identifying strings removed
  measure.py ask         a question to the ruling role, logged with its match and answer (section 6)
  measure.py drop        keep a dropped pair's rulings out of replay (section 8)

Every path comes from an argument; rules come from `eval/config` (JSON). Standard library only.
"""
import argparse
import fcntl
import glob
import json
import os
import re
import shlex
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
from datetime import datetime, timezone

HERE = os.path.dirname(os.path.abspath(__file__))
COUNTS = ("input", "output", "cache_read", "cache_write")


def load_config(path):
    with open(path) as f:
        return json.load(f)


# --- prices ---------------------------------------------------------------


def price(cfg, model, usage):
    """Dollars for `usage` (a dict of COUNTS) at the config's list price, or None
    when the model has no price or a count is missing. Returns (input side, output side)."""
    prices = cfg.get("prices", {})
    p = None
    if model:
        for key in (model, model.split(":")[0], model.split("/")[-1].split(":")[0]):
            if key in prices:
                p = prices[key]
                break
    if p is None or any(usage.get(k) is None for k in COUNTS):
        return None
    per = 1_000_000
    side_in = (
        usage["input"] * p["input"] + usage["cache_read"] * p["cache_read"] + usage["cache_write"] * p["cache_write"]
    ) / per
    return side_in, usage["output"] * p["output"] / per


class Cost:
    """A cost with the estimated part kept apart."""

    def __init__(self):
        self.total = 0.0
        self.estimated = 0.0
        self.split = 0.0
        self.unpriced = []
        self.gaps = []

    def add(self, amount, estimated=False, split=False):
        self.total += amount
        if estimated or split:
            self.estimated += amount
        if split:
            self.split += amount


# --- ticket names ---------------------------------------------------------


def ticket_re(cfg, pair):
    pat = cfg["ticket_pattern"].format(pair="%02d" % int(pair), n=int(pair))
    return re.compile(pat)


def named(cfg, text):
    """The pairs a text names."""
    return {p for p in cfg["pairs"] if ticket_re(cfg, p).search(text)}


# --- session transcripts --------------------------------------------------


def _ts(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp()


def _text(content):
    if isinstance(content, str):
        return content
    return "\n".join(
        b.get("text", "") if b.get("type") == "text" else _text(b.get("content") or "")
        for b in content
        if isinstance(b, dict)
    )


def _is_prompt(entry):
    if entry.get("type") != "user" or entry.get("isMeta"):
        return False
    content = entry["message"].get("content")
    if isinstance(content, str):
        return True
    return not any(isinstance(b, dict) and b.get("type") == "tool_result" for b in content)


def _usage(u):
    return {
        "input": u.get("input_tokens"),
        "output": u.get("output_tokens"),
        "cache_read": u.get("cache_read_input_tokens", 0),
        "cache_write": u.get("cache_creation_input_tokens", 0),
    }


def _entries(path):
    with open(path) as f:
        for line in f:
            if line.strip():
                yield json.loads(line)


def read_session(path):
    """A session transcript as a list of turns. A turn starts at a prompt that is not a
    tool result; it holds each message's model and usage once (a message's blocks repeat
    its usage), its tool calls' inputs and their results. In-session subagents' transcripts
    under `<session>/subagents/` are added to the turn that was running when they ran."""
    turns = []
    calls = {}
    for e in _entries(path):
        if _is_prompt(e):
            turns.append(
                {"at": _ts(e["timestamp"]), "prompt": _text(e["message"]["content"]), "messages": {}, "calls": [], "results": {}}
            )
            continue
        if not turns:
            continue
        _absorb(turns[-1], e, calls)
    sub = os.path.join(os.path.splitext(path)[0], "subagents")
    for subpath in sorted(glob.glob(os.path.join(sub, "*.jsonl"))):
        for e in _entries(subpath):
            if "timestamp" not in e:
                continue
            at = _ts(e["timestamp"])
            owner = None
            for t in turns:
                if t["at"] <= at:
                    owner = t
            if owner is not None:
                _absorb(owner, e, calls)
    return turns


def _absorb(turn, e, calls):
    m = e.get("message") or {}
    content = m.get("content")
    if e.get("type") == "assistant":
        if m.get("usage") and m.get("id"):
            turn["messages"][m["id"]] = (m.get("model"), _usage(m["usage"]))
        for b in content or []:
            if isinstance(b, dict) and b.get("type") == "tool_use":
                text = json.dumps(b.get("input"), sort_keys=True)
                turn["calls"].append(text)
                calls[b.get("id")] = (turn, text)
    elif e.get("type") == "user" and isinstance(content, list):
        for b in content:
            if isinstance(b, dict) and b.get("type") == "tool_result":
                owner, call = calls.get(b.get("tool_use_id"), (turn, ""))
                owner["results"][call] = owner["results"].get(call, "") + _text(b.get("content") or "")


def turn_cost(cfg, turn):
    """(input side, output side, unpriced models, tokens) of one turn."""
    side_in = side_out = 0.0
    unpriced = []
    tokens = 0
    for model, usage in turn["messages"].values():
        tokens += sum(usage.get(k) or 0 for k in COUNTS)
        p = price(cfg, model, usage)
        if p is None:
            unpriced.append(model)
            continue
        side_in += p[0]
        side_out += p[1]
    return side_in, side_out, unpriced, tokens


def split_shared(side_in, side_out, served, call_counts):
    """Section 7.1: a turn that served several tickets splits its input side evenly and its
    output side by the count of tool calls that name each ticket (evenly when none does)."""
    k = len(served)
    calls = sum(call_counts.get(t, 0) for t in served)
    return {
        t: side_in / k + side_out * (call_counts.get(t, 0) / calls if calls else 1 / k) for t in served
    }


def call_counts(cfg, turn):
    counts = {}
    for call in turn["calls"]:
        for t in named(cfg, call):
            counts[t] = counts.get(t, 0) + 1
    return counts


def acted(cfg, turn):
    """Whether any tool call of the turn names a ticket at all, an eval pair or not."""
    return any(re.search(cfg["scheduler"]["any_ticket"], c) for c in turn["calls"]) or bool(call_counts(cfg, turn))


def is_tick(cfg, turn):
    return re.search(cfg["scheduler"]["tick_prompt"], turn["prompt"]) is not None


# --- the scheduler's fixed work -------------------------------------------


def tick_facts(cfg, turn, wrapper_re, live_re):
    side_in, side_out, unpriced, tokens = turn_cost(cfg, turn)
    wrapper = "".join(out for call, out in turn["results"].items() if re.search(wrapper_re, call))
    live_lines = [line for line in wrapper.splitlines() if re.search(live_re, line)]
    live = set()
    for line in live_lines:
        live |= named(cfg, line)
    field = cfg["scheduler"]["pair_field"]
    for line in live_lines:
        live |= {p for p in cfg["pairs"] if re.match(field.format(pair=p), line)}
    wrapper_tokens = len(wrapper) / cfg["scheduler"]["chars_per_token"]
    # An estimate: characters over a fixed ratio, priced as one cache write at the tick's first model.
    model = next((m for m, _ in turn["messages"].values()), None)
    p = cfg.get("prices", {}).get(model or "", {})
    return {
        "at": turn["at"],
        "cost": side_in + side_out,
        "side_in": side_in,
        "side_out": side_out,
        "unpriced": unpriced,
        "tokens": tokens,
        "named": call_counts(cfg, turn),
        "acted": acted(cfg, turn),
        "live": live,
        "live_count": len(live_lines),
        "wrapper_tokens": wrapper_tokens,
        # The wrapper's output enters the context once, as new cached input.
        "wrapper_cost": wrapper_tokens * p.get("cache_write", 0) / 1_000_000,
    }


def ticks(cfg, turns, wrapper_re):
    live_re = cfg["scheduler"]["live_line"]
    return [tick_facts(cfg, t, wrapper_re, live_re) for t in turns if is_tick(cfg, t)]


def fixed_cost(eval_ticks):
    noop = [t["cost"] for t in eval_ticks if not t["acted"]]
    return statistics.median(noop) if noop else None


def _unpriced(eval_ticks):
    return sorted({str(m) for t in eval_ticks for m in t["unpriced"]})


def share(cfg, pair, eval_ticks, life, real_ticks=None):
    """Section 7.1's measured and scaled shares of one ticket. `life` is (start, end) in
    epoch seconds. Returns a dict; a figure that cannot be computed is None with a reason."""
    pair = "%02d" % int(pair)
    f = fixed_cost(eval_ticks)
    out = {"ticks": 0, "F": f, "measured": None, "excess": 0.0, "scaled": None, "per_tick": [], "unfilled": {},
           "wrapper_estimate": "estimates: wrapper_tokens are characters over chars_per_token, and wrapper_cost prices them as one cache write"}
    if f is None:
        out["unfilled"]["F"] = "the session has no no-op tick"
        return out
    bad = _unpriced([t for t in eval_ticks if not t["acted"]])
    if bad:
        out["F"] = None
        out["unfilled"]["F"] = "no price or usage for a no-op tick's model: %s" % ", ".join(bad)
        return out
    measured = 0.0
    excess_share = 0.0
    in_life = [t for t in eval_ticks if life[0] <= t["at"] <= life[1]]
    bad = _unpriced(in_life)
    if bad:
        out["unfilled"]["measured"] = "no price or usage for a tick's model: %s" % ", ".join(bad)
        return out
    for t in in_life:
        lanes = max(1, t["live_count"])
        fixed = min(f, t["cost"])
        measured += fixed / lanes
        excess = t["cost"] - fixed
        mine = 0.0
        if excess > 0 and t["named"]:
            weights = split_shared(t["side_in"], t["side_out"], set(t["named"]), t["named"])
            mine = excess * weights.get(pair, 0.0) / t["cost"]
        elif excess > 0 and not t["acted"] and pair in t["live"]:
            mine = excess / lanes
        excess_share += mine
        out["per_tick"].append(
            {"at": t["at"], "cost": t["cost"], "live_lanes": t["live_count"], "wrapper_tokens": t["wrapper_tokens"],
             "tokens": t["tokens"], "fixed_share": fixed / lanes, "excess_share": mine}
        )
    out["ticks"] = len(in_life)
    out["measured"] = measured
    out["excess"] = excess_share
    if any(t["wrapper_tokens"] > t["tokens"] / 20 for t in eval_ticks):
        noop = [t["cost"] - t["wrapper_cost"] for t in eval_ticks if not t["acted"]]
        out["F_without_wrapper"] = statistics.median(noop)
    if real_ticks is None:
        out["unfilled"]["scaled"] = "no transcript of the real scheduler given"
        return out
    days = {datetime.fromtimestamp(t["at"], timezone.utc).date() for t in eval_ticks}
    same_days = [t for t in real_ticks if datetime.fromtimestamp(t["at"], timezone.utc).date() in days]
    bad = _unpriced(same_days)
    if bad:
        out["unfilled"]["scaled"] = "no price or usage for a real tick's model: %s" % ", ".join(bad)
        return out
    real_f = fixed_cost(same_days)
    lanes = [t["live_count"] for t in same_days]
    if real_f is None or not lanes or statistics.median(lanes) == 0:
        out["unfilled"]["scaled"] = "the real scheduler has no no-op tick or no live lane on the eval's days"
        return out
    out["real_F"] = real_f
    out["real_median_live_lanes"] = statistics.median(lanes)
    out["scaled"] = len(in_life) * real_f / statistics.median(lanes)
    return out


# --- the ruling log -------------------------------------------------------


def read_log(path):
    return list(_entries(path)) if path and os.path.exists(path) else []


def dropped_pairs(path):
    """The pairs dropped for an eval setup fault (section 8), one per line of `<log>.dropped`."""
    if not os.path.exists(path + ".dropped"):
        return set()
    with open(path + ".dropped") as f:
        return {line.strip() for line in f if line.strip()}


def ruling_facts(log, arm, pair):
    """Rulings this arm asked on this ticket, the cost charged for them (a replay is charged
    the fresh answer's cost) and the seconds spent waiting for them."""
    by_id = {e["id"]: e for e in log}
    mine = [e for e in log if e["arm"] == arm and e["ticket"] == "%02d" % int(pair)]
    cost = 0.0
    unknown = 0
    for e in mine:
        fresh = by_id.get(e["match"]) if e.get("match") is not None else e
        if fresh is None or fresh.get("cost_usd") is None:
            unknown += 1
        else:
            cost += fresh["cost_usd"]
    wait = sum(_ts(e["answered_at"]) - _ts(e["asked_at"]) for e in mine)
    return len(mine), cost, unknown, wait


# --- the new test and the checks -------------------------------------------


def git(repo, *args, check=True):
    return subprocess.run(["git", "-C", repo, *args], capture_output=True, text=True, check=check).stdout


def new_tests(cfg, repo, base, head):
    """Section 7: run each test the diff adds at the base commit with the diff's test files
    applied (and no other file of the diff). A test is identified by its file and name, so
    two files may add the same name. Returns ({"file::name": "fails" | "passes" | "not
    selected"}, reason the field is unfilled or None); the results are kept when only some
    tests could not be run."""
    rules = cfg["new_test"]
    changed = git(repo, "diff", "--name-only", "--diff-filter=AM", base, head).split()
    added = []
    for f in changed:
        before = set(re.findall(rules["test_name"], git(repo, "show", "%s:%s" % (base, f), check=False)))
        after = re.findall(rules["test_name"], git(repo, "show", "%s:%s" % (head, f)))
        added += [(f, t) for t in dict.fromkeys(after) if t not in before]
    if not added:
        return {}, "the diff adds no test"
    if "{test}" not in rules["command"]:
        return {}, "the test command cannot select one test"
    files = sorted({f for f, _ in added if re.search(rules["test_files"], f)})
    work = tempfile.mkdtemp(prefix="eval-newtest-")
    tree = os.path.join(work, "tree")
    results = {}
    try:
        git(repo, "worktree", "add", "--detach", tree, base)
        if files:
            git(tree, "checkout", head, "--", *files)
        for f, t in added:
            key = "%s::%s" % (f, t)
            if f not in files:
                results[key] = "not selected"
                continue
            argv = [
                a.replace("{test}", t).replace("{file}", f).replace("{stem}", os.path.splitext(os.path.basename(f))[0])
                for a in shlex.split(rules["command"])
            ]
            run = subprocess.run(argv, cwd=tree, capture_output=True, text=True)
            if re.search(rules["ran"], run.stdout + run.stderr):
                results[key] = "passes" if run.returncode == 0 else "fails"
            elif run.returncode != 0:
                # Nothing ran and the command failed: the build broke at the base, which is a failure.
                results[key] = "fails"
            else:
                results[key] = "not selected"
    finally:
        git(repo, "worktree", "remove", "--force", tree, check=False)
        shutil.rmtree(work, ignore_errors=True)
    left = sorted(k for k, v in results.items() if v == "not selected")
    if left:
        return results, "could not select, or the file is not a test file: %s" % ", ".join(left)
    return results, None


def read_checks(path):
    with open(path) as f:
        data = json.load(f)
    return data["check_runs"] if isinstance(data, dict) else data


# --- the layer A row ------------------------------------------------------


class Row:
    def __init__(self, arm, pair):
        self.out = {"arm": arm, "ticket": "%02d" % int(pair), "fields": {}, "unfilled": {}}

    def set(self, field, value):
        self.out["fields"][field] = value

    def miss(self, field, reason):
        self.out["unfilled"][field] = reason


def _when(at_ms):
    return at_ms / 1000.0


def yard_records(cfg, row, args):
    db = sqlite3.connect("file:%s?mode=ro" % args.db, uri=True)
    q = "SELECT id FROM tickets WHERE github_issue = ?"
    params = [int(args.ticket)]
    if args.repo:
        q += " AND repo = ?"
        params.append(args.repo)
    ids = [r[0] for r in db.execute(q, params)]
    if len(ids) != 1:
        sys.exit("measure: %d yard tickets for issue %s; name the mirror with --repo" % (len(ids), args.ticket))
    tid = ids[0]

    def events(*names):
        marks = ",".join("?" * len(names))
        return db.execute(
            "SELECT name, payload, at FROM events WHERE ticket_id = ? AND name IN (%s) ORDER BY seq" % marks,
            [tid, *names],
        ).fetchall()

    merged = events("merge.done")
    stopped = events("parked", "spend.stopped")
    if merged:
        row.set("outcome", "merged")
    elif stopped:
        name, payload, _ = stopped[-1]
        row.set("outcome", "stopped: %s" % (json.loads(payload).get("reason") or name))
    else:
        row.set("outcome", "not merged: %s" % db.execute("SELECT state FROM tickets WHERE id = ?", [tid]).fetchone()[0])
    row.set("fix_rounds", len(events("fix.done")))

    cost = Cost()
    for model, i, o, cr, cw, usd, est in db.execute(
        "SELECT j.model, j.input_tokens, j.output_tokens, j.cache_read_tokens, j.cache_write_tokens, j.cost_usd,"
        " j.cost_estimated FROM jobs j JOIN runs r ON r.id = j.run_id WHERE r.ticket_id = ?",
        [tid],
    ):
        p = price(cfg, model, {"input": i, "output": o, "cache_read": cr, "cache_write": cw})
        if p is not None:
            cost.add(sum(p))
        elif usd is not None:
            cost.add(usd, estimated=True)
        else:
            cost.unpriced.append(model)
    tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type = 'table'")}
    if "activations" in tables:
        acts = db.execute(
            "SELECT model, tokens_in, tokens_out, cache_read, cache_write FROM activations WHERE ticket = ?", [tid]
        ).fetchall()
        row.set("role_wakes", len(acts))
        role = 0.0
        for model, i, o, cr, cw in acts:
            p = price(cfg, model, {"input": i, "output": o, "cache_read": cr, "cache_write": cw})
            if p is None:
                cost.unpriced.append(model)
            else:
                cost.add(sum(p))
                role += sum(p)
        if any(price(cfg, a[0], dict(zip(COUNTS, (a[1], a[2], a[3], a[4])))) is None for a in acts):
            row.miss("role_cost_usd", "an activation has no price or usage")
        else:
            row.set("role_cost_usd", round(role, 4))
    else:
        row.miss("role_wakes", "this yard records no activations")
        row.miss("role_cost_usd", "this yard records no activations")
        cost.gaps.append("this yard records no activations, so their usage is not in cost_usd")

    notes = db.execute(
        "SELECT count(*) FROM posts WHERE kind = 'note' AND ticket = ? AND sender <> 'yardd'", [tid]
    ).fetchone()[0]
    row.set("hands", notes + len(events("unparked", "park.moved")))

    start = db.execute("SELECT min(started_at) FROM runs WHERE ticket_id = ?", [tid]).fetchone()[0]
    end = merged[-1][2] if merged else None
    return cost, (_when(start) if start else None, _when(end) if end else None)


def old_records(cfg, row, args):
    states = glob.glob(os.path.join(args.run, "*-%d.state" % int(args.ticket)))
    if len(states) != 1:
        sys.exit("measure: %d state files for ticket %s in the run directory" % (len(states), args.ticket))
    state = {}
    state_lines = []
    with open(states[0]) as f:
        for line in f:
            if "=" in line:
                state_lines.append(line.rstrip("\n"))
                k, v = line.rstrip("\n").split("=", 1)
                state[k] = v
    journal = []
    jpath = states[0][: -len(".state")] + ".journal"
    if os.path.exists(jpath):
        with open(jpath) as f:
            journal = [line.rstrip("\n") for line in f if line.strip()]
    merged = [line for line in journal if re.search(r"\btkt-ship MERGED\b", line)]
    if merged:
        row.set("outcome", "merged")
    elif journal:
        row.set("outcome", "not merged: %s" % journal[-1].split(" ", 1)[1])
    else:
        row.miss("outcome", "the ticket has no journal")
    row.set("fix_rounds", len({k.split(".")[1] for k in state if re.match(r"fix_round\.\d+\.start$", k)}))
    row.set("files_outside_plan", "not applicable")

    cost = Cost()
    # Delegated jobs, joined by worktree path under the eval's root, never by time.
    root = os.path.realpath(args.eval_root)
    tree = os.path.realpath(state.get("worktree", ""))
    if not tree.startswith(root + os.sep):
        sys.exit("measure: the ticket's worktree is not under the eval's root")
    with open(args.ledger) as f:
        for line in f:
            if not line.strip():
                continue
            job = json.loads(line)
            cwd = os.path.realpath(job.get("cwd") or "")
            if cwd != tree and not cwd.startswith(tree + os.sep):
                continue
            u = job.get("usage") or {}
            p = price(cfg, job.get("model"), {
                "input": u.get("inputTokens"), "output": u.get("outputTokens"),
                "cache_read": u.get("cacheReadTokens"), "cache_write": u.get("cacheWriteTokens"),
            })
            if p is not None:
                cost.add(sum(p))
            elif job.get("costUsd") is not None:
                cost.add(job["costUsd"], estimated=True)
            else:
                cost.unpriced.append(job.get("model"))

    pair = "%02d" % int(args.ticket)
    life = _life(journal)
    actions = Actions(cfg["old_hands"])
    for line in journal:
        actions.add("journal", line, _jts(line))
    for line in state_lines:
        actions.add("state", line, _first_ts(line.split("=", 1)[1]))
    wakes = 0
    for path in args.orchestrator or []:
        for turn in read_session(path):
            wakes += 1
            side_in, side_out, unpriced, _ = turn_cost(cfg, turn)
            cost.add(side_in + side_out)
            cost.unpriced += unpriced
            for c in turn["calls"]:
                actions.add("calls", c, turn["at"])
    if not args.orchestrator:
        row.miss("role_wakes", "no orchestrator transcript given")
        row.miss("hands", "no orchestrator transcript given, so its actions are not counted")
        cost.gaps.append("no orchestrator transcript given, so its turns are not in cost_usd")
    if args.scheduler:
        turns = read_session(args.scheduler)
        for turn in turns:
            for c in turn["calls"]:
                if pair in named(cfg, c):
                    actions.add("calls", c, turn["at"])
            if is_tick(cfg, turn):
                continue
            side_in, side_out, unpriced, _ = turn_cost(cfg, turn)
            cost.unpriced += unpriced
            caused = named(cfg, turn["prompt"])
            counts = call_counts(cfg, turn)
            served = caused | set(counts)
            if pair in served:
                wakes += 1
            if caused == {pair}:
                cost.add(side_in + side_out)
            elif pair in served and len(served) == 1:
                cost.add(side_in + side_out)
            elif pair in served:
                cost.add(split_shared(side_in, side_out, served, counts)[pair], split=True)
        s = share(cfg, pair, ticks(cfg, turns, cfg["scheduler"]["wrapper_command"]), life)
        if s["measured"] is None:
            why = "; ".join(s["unfilled"].values())
            row.miss("fixed_share_measured_usd", why)
            cost.gaps.append("the scheduler's fixed work is not in cost_usd: %s" % why)
        else:
            row.set("fixed_share_measured_usd", round(s["measured"], 4))
            cost.add(s["measured"])
            cost.add(s["excess"], split=True)
    else:
        row.miss("fixed_share_measured_usd", "no scheduler transcript given")
        row.miss("scheduler_cost", "no scheduler transcript given, so its turns are not in cost_usd")
        cost.gaps.append("no scheduler transcript given, so its turns are not in cost_usd")
    if args.orchestrator:
        row.set("role_wakes", wakes)
        row.set("hands", actions.count())
    else:
        row.set("hands_known", actions.count())
        row.set("role_wakes_known", wakes)
    end = _jts(merged[-1]) if merged else None
    return cost, (life[0], end)


class Actions:
    """Section 7's hands for `old`: one action recorded in the journal, the state file and a
    transcript counts once. A later record matches an earlier unmatched one of the same kind
    when their times are within `match_seconds`, or when either has no time."""

    def __init__(self, rules):
        self.kinds = rules["kinds"]
        self.within = rules["match_seconds"]
        self.found = []

    def add(self, source, text, at):
        for kind, pats in self.kinds.items():
            if source not in pats or not re.search(pats[source], text):
                continue
            for f in self.found:
                if f["kind"] == kind and source not in f["sources"] and (
                    f["at"] is None or at is None or abs(f["at"] - at) <= self.within
                ):
                    f["sources"].add(source)
                    if f["at"] is None:
                        f["at"] = at
                    break
            else:
                self.found.append({"kind": kind, "at": at, "sources": {source}})

    def count(self):
        return len(self.found)


def _first_ts(text):
    m = re.match(r"\s*(\d{4}-\d\d-\d\dT[\d:.]+Z?)", text)
    return _ts(m.group(1)) if m else None


def _jts(line):
    return _ts(line.split(" ", 1)[0])


def _life(journal):
    if not journal:
        return (0.0, 0.0)
    return (_jts(journal[0]), _jts(journal[-1]))


def cmd_row(args):
    cfg = load_config(args.config)
    row = Row(args.arm, args.ticket)
    if args.arm == "yard":
        if not args.db:
            sys.exit("measure: --db is required for the yard arm")
        cost, (start, end) = yard_records(cfg, row, args)
        if not args.plan_files:
            row.miss("files_outside_plan", "no plan's file list given")
    else:
        for need in ("run", "ledger", "eval_root"):
            if not getattr(args, need):
                sys.exit("measure: --%s is required for the old arm" % need.replace("_", "-"))
        cost, (start, end) = old_records(cfg, row, args)

    wait = 0.0
    if args.log and os.path.exists(args.log):
        asked, ruling_cost, unknown, wait = ruling_facts(read_log(args.log), args.arm, args.ticket)
        row.set("rulings_asked", asked)
        cost.add(ruling_cost)
        if unknown:
            row.miss("ruling_cost_usd", "%d rulings have no recorded cost" % unknown)
            cost.gaps.append("%d rulings have no recorded cost" % unknown)
        else:
            row.set("ruling_cost_usd", round(ruling_cost, 4))
    else:
        why = "no ruling log given" if not args.log else "the ruling log does not exist"
        row.miss("rulings_asked", why)
        row.miss("ruling_cost_usd", why)
        cost.gaps.append("%s, so the ruling charge is not in cost_usd" % why)
    if cost.unpriced:
        cost.gaps.append("no price or usage for: %s" % ", ".join(sorted({str(m) for m in cost.unpriced})))
    # A total with a named gap is a lower bound, not a cost.
    key = "cost_usd_known" if cost.gaps else "cost_usd"
    row.set(key, round(cost.total, 4))
    row.set("cost_estimated_usd", round(cost.estimated, 4))
    if args.arm == "old":
        row.set("cost_split_share", round(cost.split / cost.total, 4) if cost.total else 0.0)
    if cost.gaps:
        row.miss("cost_usd", "; ".join(cost.gaps))

    if start and end:
        if args.quota_wait_seconds is None:
            row.set("wall_seconds_with_quota_waits", round(end - start - wait))
            row.miss("wall_seconds", "no record of quota waits given (--quota-wait-seconds); section 7 leaves them out")
        else:
            row.set("wall_seconds", round(end - start - wait - args.quota_wait_seconds))
    else:
        row.miss("wall_seconds", "the ticket has no merge or no start")

    if args.first_checks:
        runs = read_checks(args.first_checks)
        if runs:
            row.set("ci_green_first_push", all(r.get("conclusion") in ("success", "skipped", "neutral") for r in runs))
        else:
            row.miss("ci_green_first_push", "the first push has no check runs")
    else:
        row.miss("ci_green_first_push", "no check runs of the first push given")
    if args.final_checks:
        found = [r for r in read_checks(args.final_checks) if r.get("name") == cfg["mutants_check"]]
        if found:
            row.set("mutants", found[0].get("conclusion"))
        else:
            row.miss("mutants", "the check runs have no %s" % cfg["mutants_check"])
    else:
        row.miss("mutants", "no check runs of the merged head given")

    if args.repo_dir and args.base and args.head:
        results, reason = new_tests(cfg, args.repo_dir, args.base, args.head)
        if reason:
            row.miss("new_test_fails_at_base", reason)
            if results:
                row.set("new_test_results_known", results)
        else:
            row.set("new_test_fails_at_base", results)
        if args.arm == "yard" and args.plan_files:
            with open(args.plan_files) as f:
                plan = {line.strip() for line in f if line.strip()}
            changed = git(args.repo_dir, "diff", "--name-only", args.base, args.head).split()
            row.set("files_outside_plan", sorted(set(changed) - plan))
    else:
        row.miss("new_test_fails_at_base", "no checkout, base and head given")
        if args.arm == "yard" and args.plan_files:
            row.miss("files_outside_plan", "no checkout, base and head given")
    print(json.dumps(row.out, indent=2, sort_keys=True))


def cmd_share(args):
    cfg = load_config(args.config)
    with open(args.journal) as f:
        journal = [line.rstrip("\n") for line in f if line.strip()]
    eval_ticks = ticks(cfg, read_session(args.scheduler), cfg["scheduler"]["wrapper_command"])
    real = None
    if args.real_scheduler:
        real = ticks(cfg, read_session(args.real_scheduler), cfg["scheduler"]["real_wrapper_command"])
    print(json.dumps(share(cfg, args.ticket, eval_ticks, _life(journal), real), indent=2, sort_keys=True))


# --- the blind strip ------------------------------------------------------


def strip(cfg, text, names=()):
    """Removes every string that tells which arm wrote a text: names, branch and session
    names, trailers, harness markers and PR numbers. Each becomes `[removed]`."""
    s = cfg["strip"]
    for name in sorted(names, key=len, reverse=True):
        if name:
            text = re.sub(re.escape(name), "[removed]", text)
    for pattern in s["patterns"]:
        text = re.sub(pattern, "[removed]", text, flags=re.IGNORECASE | re.MULTILINE)
    for word in s["names"]:
        text = re.sub(r"\b%s\b" % re.escape(word), "[removed]", text, flags=re.IGNORECASE)
    return text


def cmd_judge_input(args):
    cfg = load_config(args.config)
    with open(args.issue) as f:
        issue = f.read()
    diff = git(args.repo_dir, "diff", "--no-color", "--no-ext-diff", "%s^1" % args.commit, args.commit)
    os.makedirs(args.out, exist_ok=True)
    with open(os.path.join(args.out, "issue.md"), "w") as f:
        f.write(strip(cfg, issue, args.name or ()))
    with open(os.path.join(args.out, "diff.patch"), "w") as f:
        f.write(strip(cfg, diff, args.name or ()))
    shutil.copyfile(os.path.join(HERE, "rubric.md"), os.path.join(args.out, "rubric.md"))
    print(args.out)


# --- rulings --------------------------------------------------------------

ASK_PROMPT = """You are the eval's ruling role. Below is a question from a lane, and the log of rulings so far.
Decide whether the question is materially the same as a logged one. A logged ruling marked "dropped" came
from a ticket that was dropped from the eval: never match it. When your fresh answer is to a question like a
dropped one, name that id in "also_asked_dropped". Reply with JSON only:
{"match": <the logged id, or null>, "answer": "<your answer when match is null, else empty>", "also_asked_dropped": <a dropped id, or null>}
"""


def _now():
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _reply(stdout):
    """The role's reply: {match, answer, cost_usd}. A harness that wraps the reply as
    {"result": "<json>", "total_cost_usd": n} is unwrapped."""
    data = json.loads(stdout)
    if isinstance(data.get("result"), str):
        inner = re.sub(r"^```(?:json)?\s*|\s*```$", "", data["result"].strip())
        reply = json.loads(inner)
        reply.setdefault("cost_usd", data.get("total_cost_usd"))
        return reply
    return data


def cmd_ask(args):
    cfg = load_config(args.config)
    if args.question == "-":
        question = sys.stdin.read()
    else:
        with open(args.question) as f:
            question = f.read()
    names = args.name or ()
    question = strip(cfg, question, names)
    # One ask at a time per log: the read, the role's decision and the append are one step, so
    # the second of two like questions sees the first's answer even when it was asked before it.
    with open(args.log + ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        print(_ask(cfg, args, question, names))


def _ask(cfg, args, question, names):
    log = read_log(args.log)
    dropped = dropped_pairs(args.log)
    # The role sees questions and answers only: never an arm, a ticket or a time, and no name
    # an answer may carry. A ruling from a dropped pair is marked so.
    shown = []
    for e in log:
        if e.get("match") is None:
            item = {"id": e["id"], "question": strip(cfg, e["question"], names), "answer": strip(cfg, e["answer"], names)}
            if e["ticket"] in dropped:
                item["dropped"] = True
            shown.append(item)
    payload = ASK_PROMPT + json.dumps({"question": question, "log": shown}, indent=2)
    asked_at = _now()
    argv = [a.replace("{role}", cfg["ruling"]["role"]) for a in cfg["ruling"]["command"]]
    run = subprocess.run(argv, input=payload, capture_output=True, text=True)
    if run.returncode != 0:
        sys.exit("measure: the ruling command failed: %s" % run.stderr.strip())
    reply = _reply(run.stdout)
    by_id = {e["id"]: e for e in log}
    entry = {"id": len(log) + 1, "asked_at": asked_at, "answered_at": _now(), "arm": args.arm,
             "ticket": "%02d" % int(args.ticket), "question": question}
    if reply.get("match") is not None:
        if reply["match"] not in by_id:
            sys.exit("measure: the role matched id %s, which is not in the log" % reply["match"])
        fresh = by_id[reply["match"]]
        fresh = by_id.get(fresh.get("match"), fresh)
        if fresh["ticket"] in dropped:
            sys.exit("measure: the role matched id %s, a ruling of a dropped pair" % reply["match"])
        entry.update({"match": fresh["id"], "answer": fresh["answer"], "cost_usd": reply.get("cost_usd")})
    else:
        entry.update({"match": None, "answer": reply["answer"], "cost_usd": reply.get("cost_usd")})
        also = reply.get("also_asked_dropped")
        if also is not None:
            if by_id.get(also, {}).get("ticket") not in dropped:
                sys.exit("measure: the role named id %s as dropped, which is not a ruling of a dropped pair" % also)
            entry["also_asked_dropped"] = also
    with open(args.log, "a") as f:
        f.write(json.dumps(entry, sort_keys=True) + "\n")
    return entry["answer"]


def cmd_drop(args):
    """Records a pair dropped for an eval setup fault (section 8): its rulings leave replay."""
    pair = "%02d" % int(args.ticket)
    with open(args.log + ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if pair not in dropped_pairs(args.log):
            with open(args.log + ".dropped", "a") as f:
                f.write(pair + "\n")
    print(pair)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--config", default=os.path.join(HERE, "config"))
    sub = ap.add_subparsers(dest="cmd", required=True)

    r = sub.add_parser("row", help="one ticket's layer A row for one arm")
    r.add_argument("--arm", choices=("old", "yard"), required=True)
    r.add_argument("--ticket", required=True, help="the pair number, which is the ticket's issue number")
    r.add_argument("--log", help="the ruling log")
    r.add_argument("--db", help="yard: the mirror's yard.db")
    r.add_argument("--repo", help="yard: the mirror's OWNER/NAME, when the db holds several")
    r.add_argument("--plan-files", help="yard: the plan's list of files, one per line")
    r.add_argument("--run", help="old: the mirror's run directory")
    r.add_argument("--ledger", help="old: the delegated jobs' cost ledger")
    r.add_argument("--eval-root", help="old: the eval's worktree root")
    r.add_argument("--orchestrator", action="append", help="old: the ticket's orchestrator transcript")
    r.add_argument("--scheduler", help="old: the eval scheduler's transcript")
    r.add_argument("--first-checks", help="check runs of the first push, as JSON")
    r.add_argument("--quota-wait-seconds", type=float, help="seconds the ticket waited for quota, which section 7 leaves out")
    r.add_argument("--final-checks", help="check runs of the merged head, as JSON")
    r.add_argument("--repo-dir", help="a clone of the arm's mirror")
    r.add_argument("--base", help="the pinned commit")
    r.add_argument("--head", help="the squashed commit")
    r.set_defaults(func=cmd_row)

    s = sub.add_parser("share", help="an old ticket's share of the scheduler's fixed work")
    s.add_argument("--ticket", required=True)
    s.add_argument("--journal", required=True, help="the ticket's journal, which bounds its life")
    s.add_argument("--scheduler", required=True, help="the eval scheduler's transcript")
    s.add_argument("--real-scheduler", help="the real repo scheduler's transcript")
    s.set_defaults(func=cmd_share)

    j = sub.add_parser("judge-input", help="the judge's input for a merged ticket")
    j.add_argument("--issue", required=True, help="the frozen issue text")
    j.add_argument("--repo-dir", required=True)
    j.add_argument("--commit", required=True, help="the squashed commit")
    j.add_argument("--out", required=True)
    j.add_argument("--name", action="append", help="one more string to remove, such as a session name")
    j.set_defaults(func=cmd_judge_input)

    a = sub.add_parser("ask", help="ask the ruling role and log the ruling")
    a.add_argument("--arm", choices=("old", "yard"), required=True)
    a.add_argument("--ticket", required=True)
    a.add_argument("--log", required=True)
    a.add_argument("--question", default="-", help="a file, or - for stdin")
    a.add_argument("--name", action="append", help="one more string to remove, such as a session name")
    a.set_defaults(func=cmd_ask)

    d = sub.add_parser("drop", help="keep a dropped pair's rulings out of replay")
    d.add_argument("--ticket", required=True)
    d.add_argument("--log", required=True)
    d.set_defaults(func=cmd_drop)

    args = ap.parse_args(argv)
    args.func(args)


if __name__ == "__main__":
    main()
