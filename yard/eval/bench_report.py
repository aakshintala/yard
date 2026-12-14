#!/usr/bin/env python3
"""A bench run's report (docs/design/bench.md, section 7; D-570-1).

  bench_report.py <results/run dir>   write bench/<suite>/results/<run>.md

Reads the run's log (run.json), its measures files (<ticket>.<configuration>.json) and,
for a `run` suite, the judges' files (judges/<ticket>.<configuration>.json). Names one
result per candidate against the first configuration, by section 7's rules, checking
Not settled first, then Replace, Fallback and Keep.

Exit 0 when the report is written; 1 when a merged ticket has no judges file, an item
split by 2 has no ruling, or a review measure is not yet scored (nothing is written);
2 for bad input; 4 when the report would hold a private string (nothing is written).
Standard library only.
"""
import argparse
import importlib.util
import json
import math
import os
import re
import statistics
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("bench_scan", os.path.join(HERE, "bench_scan.py"))
bench_scan = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bench_scan)
_spec = importlib.util.spec_from_file_location("bench_run", os.path.join(HERE, "bench_run.py"))
bench_run = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bench_run)

RUBRIC = ("spec fit", "docs", "tests", "code rules", "size")  # eval.md section 7's order
# A stop the run made for itself, not the ticket: it counts for no configuration (D-570-1 point 2).
NOT_ENDED = ("quota cap", "quota unread", "interrupted", "the run ended")
HEAD_MOVED = "head moved"
CAVEAT = {"run": "8 tickets show a large difference and hide a small one.",
          "review": "12 diffs show a large difference and hide a small one."}
MEASURES = re.compile(r"(t-\d+)\.([^/]+)\.json")


class Missing(Exception):
    """A judges file, a ruling or a score the result needs is not there yet."""


def load(results):
    """The run's log, its suite kind, and {(ticket, configuration): measures}."""
    with open(os.path.join(results, "run.json")) as f:
        log = json.load(f)
    suite_dir = os.path.dirname(os.path.dirname(os.path.abspath(results)))
    with open(os.path.join(suite_dir, "suite.toml")) as f:
        kind = bench_run.parse_suite(f.read()).get("kind")
    if kind not in ("run", "review"):
        raise ValueError("suite.toml's kind %r is not run or review" % kind)
    measures = {}
    for name in sorted(os.listdir(results)):
        m = MEASURES.fullmatch(name)
        if m:
            with open(os.path.join(results, name)) as f:
                measures[(m.group(1), m.group(2))] = json.load(f)
    return log, kind, measures


def ended_stop(reason):
    return not any((reason or "").startswith(r) for r in NOT_ENDED + (HEAD_MOVED,))


# --- a run suite ----------------------------------------------------------------


def item_score(a, b, ruling):
    """An item's score: the ruling when the judges differ by 2, else the mean."""
    if abs(a - b) >= 2:
        return ruling
    return (a + b) / 2.0


def layer_b(results, ticket, conf):
    """The ticket's Layer B total, 0 to 10. Raises Missing naming what is not there."""
    name = "%s.%s.json" % (ticket, conf)
    try:
        with open(os.path.join(results, "judges", name)) as f:
            j = json.load(f)
    except OSError:
        raise Missing("%s (%s) merged and has no judges/%s" % (ticket, conf, name))
    ruling = j.get("ruling") or {}
    total = 0.0
    for i, item in enumerate(RUBRIC, 1):
        s = item_score(j["a"][i - 1], j["b"][i - 1], ruling.get(str(i)))
        if s is None:
            raise Missing("%s (%s): the judges split by 2 on %s (item %d) and there is no ruling" % (ticket, conf, item, i))
        total += s
    return total


def cost(m):
    """(dollars, lower bound): measure.py row writes cost_usd_known when a part is missing."""
    f = m.get("fields", {})
    if f.get("cost_usd") is not None:
        return float(f["cost_usd"]), False
    if f.get("cost_usd_known") is not None:
        return float(f["cost_usd_known"]), True
    return None, True  # no cost at all: nothing is known but that it is not below zero


def run_rows(log, measures, results):
    """{(ticket, conf): row} for every ticket and configuration, and the names of what
    is missing for Layer B. A row: outcome, ended, merged, fix rounds, cost, layer_b."""
    rows, missing = {}, []
    stops = {(s["ticket"], s["configuration"]): s.get("reason", "") for s in log.get("stopped", [])}
    for conf in [c["name"] for c in log["configurations"]]:
        for t in log["tickets"]:
            m = measures.get((t, conf))
            row = {"ended": False, "merged": False, "outcome": "not run", "fix_rounds": None, "cost": None, "lower": False,
                   "layer_b": None, "fields": {}, "unfilled": {}, "measured": False}
            if m is not None:
                f = m.get("fields", {})
                row.update(ended=True, outcome=f.get("outcome", "unknown"), fix_rounds=f.get("fix_rounds"),
                           fields=f, unfilled=m.get("unfilled", {}), measured=True)
                row["merged"] = row["outcome"] == "merged"
                row["cost"], row["lower"] = cost(m)
                if row["merged"]:
                    try:
                        row["layer_b"] = layer_b(results, t, conf)
                    except Missing as e:
                        missing.append(str(e))
            elif (t, conf) in stops:
                reason = stops[(t, conf)]
                row.update(ended=ended_stop(reason), outcome="stopped: %s" % reason)
            rows[(t, conf)] = row
    return rows, missing


def run_result(log, rows, inc, cand):
    """(result, figures) for one candidate against the incumbent."""
    confs = [c["name"] for c in log["configurations"]]
    tickets = log["tickets"]
    ended_all = [t for t in tickets if all(rows[(t, c)]["ended"] for c in confs)]
    pairs = [t for t in tickets if rows[(t, inc)]["merged"] and rows[(t, cand)]["merged"]]
    merged = {c: sum(rows[(t, c)]["merged"] for t in tickets) for c in (inc, cand)}
    fig = {"ended_all": ended_all, "pairs": pairs, "merged": merged,
           "cap": log.get("cap_reached") or ([log["quota_unread"]] if log.get("quota_unread") else [])}
    why = []
    if len(ended_all) < 6:
        why.append("%d tickets ended in every configuration, fewer than 6" % len(ended_all))
    if fig["cap"]:
        why.append("the run stopped at its quota cap")
    if len(pairs) < 4:
        why.append("%d tickets merged in both %s and %s, fewer than 4" % (len(pairs), cand, inc))
    if why:
        return "Not settled", fig, why
    med = lambda c, k: statistics.median(rows[(t, c)][k] for t in pairs)
    fig["layer_b"] = {c: med(c, "layer_b") for c in (inc, cand)}
    # Cost (D-570-3): a cost that is only a lower bound is the incumbent's as it stands, and the
    # candidate's unbounded. The median shown is of the known figures, so it is a lower bound.
    known = lambda c: statistics.median(rows[(t, c)]["cost"] or 0.0 for t in pairs)
    fig["cost"] = {c: known(c) for c in (inc, cand)}
    fig["cost_lower"] = {c: any(rows[(t, c)]["lower"] for t in pairs) for c in (inc, cand)}
    fig["cost_bounded"] = statistics.median(math.inf if rows[(t, cand)]["lower"] else rows[(t, cand)]["cost"] for t in pairs)
    fig["cost_note"] = []
    b_ok = fig["layer_b"][cand] >= fig["layer_b"][inc] - 1
    cost_lower = fig["cost_bounded"] < fig["cost"][inc]
    if merged[cand] >= merged[inc] and b_ok and cost_lower:
        return "Replace", fig, []
    note = []
    if merged[cand] >= merged[inc] and b_ok and fig["cost"][cand] < fig["cost"][inc]:
        note.append("Replace needs a lower median cost, and the candidate's median over the known figures (%s) is below the incumbent's (%s) "
                    "but %d of its pair costs are incomplete, so its true median cost is not shown to be lower"
                    % (money(fig["cost"][cand], True), money(fig["cost"][inc], fig["cost_lower"][inc]),
                       sum(rows[(t, cand)]["lower"] for t in pairs)))
    fig["cost_note"] = note
    if merged[cand] >= merged[inc] - 1 and b_ok:
        return "Fallback", fig, []
    return "Keep", fig, []


# --- a review suite -------------------------------------------------------------


def review_set(log, measures):
    """The diffs that ran in every configuration with no head_moved in any. Raises
    Missing for a measure in the set that is not yet scored."""
    confs = [c["name"] for c in log["configurations"]]
    diffs = [t for t in log["tickets"] if all((t, c) in measures and not measures[(t, c)].get("head_moved") for c in confs)]
    missing = []
    for t in diffs:
        for c in confs:
            j = measures[(t, c)].get("judged")
            if not j:
                missing.append("%s (%s) is not scored: run bench_review.py score" % (t, c))
            elif "pending" in j:
                missing.append("%s (%s): a split waits on a ruling (%s)" % (t, c, ", ".join(j["pending"])))
    return diffs, missing


def review_totals(measures, diffs, conf):
    ms = [measures[(t, conf)] for t in diffs]
    return {"recall": sum(m["judged"]["recall"]["found"] for m in ms),
            "of": sum(m["judged"]["recall"]["of"] for m in ms),
            "false": sum(m["judged"]["false_findings"] for m in ms),
            "cost": sum(float(m.get("cost_usd") or 0) for m in ms)}


def review_result(measures, diffs, inc, cand):
    fig = {c: review_totals(measures, diffs, c) for c in (inc, cand)}
    if len(diffs) < 10:
        return "Not settled", fig, ["%d diffs ran in every configuration with the head unmoved, fewer than 10" % len(diffs)]
    i, c = fig[inc], fig[cand]
    if c["recall"] >= i["recall"] and c["false"] <= i["false"] and c["cost"] < i["cost"]:
        return "Replace", fig, []
    if c["recall"] >= i["recall"] - 1 and c["false"] <= i["false"]:
        return "Fallback", fig, []
    return "Keep", fig, []


# --- the report -----------------------------------------------------------------


def money(v, lower=False):
    if v is None:
        return "-"
    return (">= %.2f" if lower else "%.2f") % v


def num(v):
    if v is None:
        return "-"
    return ("%.1f" % v).rstrip("0").rstrip(".") if isinstance(v, float) else str(v)


def table(head, rows):
    out = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    out += ["| " + " | ".join(str(x) for x in r) + " |" for r in rows]
    return out


LAYER_A = (("Hands", "hands"), ("Rulings asked", "rulings_asked"), ("Role wakes", "role_wakes"),
           ("Wall seconds", "wall_seconds"), ("Mutants", "mutants"))
SHOWN = {"outcome", "fix_rounds", "cost_usd", "cost_usd_known"} | {k for _, k in LAYER_A}


def other_fields(fields):
    """The measures file's other fields, as `name=value`."""
    return "; ".join("%s=%s" % (k, fields[k]) for k in sorted(fields) if k not in SHOWN) or "-"


def unfilled(reasons):
    return "; ".join("%s: %s" % (k, reasons[k]) for k in sorted(reasons)) or "-"


def stops_section(log):
    out = ["## Stops", ""]
    stopped = log.get("stopped", [])
    not_run = log.get("not_run", [])
    if not stopped and not not_run:
        return out + ["No ticket was stopped and every ticket ran.", ""]
    if stopped:
        out += table(["Ticket", "Configuration", "Step", "Reason"],
                     [(s["ticket"], s["configuration"], s.get("step", "-"), s.get("reason", "-")) for s in stopped]) + [""]
    if not_run:
        out += ["Not run: " + ", ".join("%s (%s)" % (n["ticket"], n["configuration"]) for n in not_run) + ".", ""]
    if log.get("cap_reached"):
        out += ["The run stopped at its quota cap for %s." % ", ".join(log["cap_reached"]), ""]
    if log.get("quota_unread"):
        out += ["The run stopped because the quota feed could not be read: %s." % log["quota_unread"], ""]
    return out


def report(log, kind, measures, results):
    """The report's text. Raises Missing with every name a result needs and lacks."""
    confs = [c["name"] for c in log["configurations"]]
    inc, cands = confs[0], confs[1:]
    lines = ["# Bench report: %s, run %s" % (log.get("suite", "-"), log.get("run", "-")), "",
             "Suite kind `%s`, commit `%s`. Each candidate is compared with `%s`, the first configuration." % (kind, log.get("commit", "-"), inc), ""]
    results_named = []
    if kind == "run":
        rows, missing = run_rows(log, measures, results)
        if missing:
            raise Missing("\n".join(missing))
        lines += ["## Measures per ticket", ""]
        lines += table(["Ticket", "Configuration", "Outcome", "Fix rounds", "Cost (dollars)", "Layer B (0 to 10)"],
                       [(t, c, r["outcome"], num(r["fix_rounds"]), money(r["cost"], r["lower"]), num(r["layer_b"]))
                        for t in log["tickets"] for c in confs for r in [rows[(t, c)]]]) + [""]
        lines += ["## Layer A measures per ticket", "",
                  "A field the measures file leaves unfilled shows `-` and its reason is under Unfilled.", ""]
        lines += table(["Ticket", "Configuration"] + [h for h, _ in LAYER_A] + ["Other", "Unfilled"],
                       [(t, c) + tuple(num(r["fields"].get(k)) for _, k in LAYER_A) + (other_fields(r["fields"]), unfilled(r["unfilled"]))
                        for t in log["tickets"] for c in confs for r in [rows[(t, c)]] if r["measured"]]) + [""]
        lines += ["Incomplete costs (a lower bound only, shown with >=), over the tickets each configuration has measures for: " +
                  "; ".join("%s %d of %d" % (c, sum(rows[(t, c)]["lower"] for t in log["tickets"] if rows[(t, c)]["measured"]),
                                              sum(rows[(t, c)]["measured"] for t in log["tickets"])) for c in confs) + ".", ""]
        for cand in cands:
            res, fig, why = run_result(log, rows, inc, cand)
            results_named.append((cand, res))
            lines += ["## %s against %s: %s" % (cand, inc, res), ""]
            lines += ["- Merged, over every ticket: %s %d, %s %d." % (cand, fig["merged"][cand], inc, fig["merged"][inc]),
                      "- Ended in every configuration: %d (%s)." % (len(fig["ended_all"]), ", ".join(fig["ended_all"]) or "none"),
                      "- Pairs merged in both: %d (%s)." % (len(fig["pairs"]), ", ".join(fig["pairs"]) or "none")]
            if "layer_b" in fig:
                lines += ["- Median Layer B total over those pairs: %s %s, %s %s." % (cand, num(fig["layer_b"][cand]), inc, num(fig["layer_b"][inc])),
                          "- Median cost over those pairs: %s %s, %s %s dollars. A median shown with >= includes a cost that is only a lower bound; "
                          "for the candidate such a cost counts as above every known cost when judging whether its cost is lower."
                          % (cand, money(fig["cost"][cand], fig["cost_lower"][cand]), inc, money(fig["cost"][inc], fig["cost_lower"][inc]))]
                lines += ["- %s." % n for n in fig["cost_note"]]
            lines += ["- Not settled: %s." % w for w in why] + [""]
    else:
        diffs, missing = review_set(log, measures)
        if missing:
            raise Missing("\n".join(missing))
        lines += ["## Measures per diff", ""]
        rows = []
        for t in log["tickets"]:
            for c in confs:
                m = measures.get((t, c))
                if m is None:
                    rows.append((t, c, "-", "-", "-", "-", "-", "not run"))
                    continue
                j = m.get("judged") or {}
                rc = j.get("recall")
                rows.append((t, c, m.get("filed", "-"), "%d of %d" % (rc["found"], rc["of"]) if rc else "-",
                             j.get("false_findings", "-"), (", ".join(j["new_findings"]) or "none") if "new_findings" in j else "-", money(m.get("cost_usd")), "head moved" if m.get("head_moved") else "reviewed"))
        lines += table(["Diff", "Configuration", "Filed", "Recall", "False findings", "New findings (listed, not scored)", "Cost (dollars)", "Review"], rows) + [""]
        unknown = sum(int(measures[(t, inc)].get("unknown", 0)) for t in diffs)
        lines += ["Diff set (ran in every configuration, head unmoved): %d (%s)." % (len(diffs), ", ".join(diffs) or "none"),
                  "Unknown known findings in that set, counted in neither recall nor false findings: %d." % unknown, ""]
        for cand in cands:
            res, fig, why = review_result(measures, diffs, inc, cand)
            results_named.append((cand, res))
            lines += ["## %s against %s: %s" % (cand, inc, res), ""]
            lines += ["- Recall, total over the diff set: %s %d, %s %d, of %d Real findings." % (cand, fig[cand]["recall"], inc, fig[inc]["recall"], fig[inc]["of"]),
                      "- False findings, total: %s %d, %s %d." % (cand, fig[cand]["false"], inc, fig[inc]["false"]),
                      "- Cost, total: %s %s, %s %s dollars." % (cand, money(fig[cand]["cost"]), inc, money(fig[inc]["cost"]))]
            lines += ["- Not settled: %s." % w for w in why] + [""]
    replace = [c for c, r in results_named if r == "Replace"]
    if len(replace) > 1:
        lines += ["%s each say Replace. The `[models]` PR chooses one and says why." % " and ".join(replace), ""]
    lines += stops_section(log)
    lines += [CAVEAT[kind] + " This report gives no significance figure.", ""]
    return "\n".join(lines)


def main(argv=None):
    p = argparse.ArgumentParser(prog="bench_report.py", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("results", help="bench/<suite>/results/<run>")
    args = p.parse_args(argv)
    results = os.path.normpath(args.results)
    try:
        log, kind, measures = load(results)
        if len(log.get("configurations", [])) < 2:
            raise ValueError("run.json names fewer than two configurations")
        text = report(log, kind, measures, results)
        patterns = bench_scan.listed()
    except Missing as e:
        print("no report written; missing:\n%s" % e, file=sys.stderr)
        return 1
    except (OSError, ValueError, KeyError, bench_run.Refused, bench_scan.PatternsFault) as e:
        print("bench_report: %s" % e, file=sys.stderr)
        return 2
    found = bench_scan.classes(text, patterns)
    if found:
        print("the report would hold a private string: %s; nothing written" % ", ".join(found), file=sys.stderr)
        return 4
    out = results + ".md"
    with open(out + ".new", "w") as f:
        f.write(text)
    os.replace(out + ".new", out)
    print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
