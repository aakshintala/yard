# eval

The paired eval's measures (`docs/design/eval.md`, ticket E3). One script, `measure.py`, standard library only. Every path is an argument; the rules are in `config` (JSON), written before the run and not changed after. Fill `prices` (dollars per million tokens, by model) before the run: an unpriced model is named as unfilled.

| Command | Prints |
|---|---|
| `python3 -I eval/measure.py row --arm yard --ticket 07 --db <yard.db> --log <ruling log>` | The layer A row of section 7 as JSON; `unfilled` names each field it could not fill and why |
| `python3 -I eval/measure.py row --arm old --ticket 07 --run <run dir> --ledger <cost ledger> --eval-root <worktree root> --orchestrator <transcript> --scheduler <transcript> --log <ruling log>` | The same for `old`. Delegated jobs are joined by worktree path under `--eval-root`, never by time |
| `python3 -I eval/measure.py share --ticket 07 --journal <ticket journal> --scheduler <transcript> [--real-scheduler <transcript>]` | The measured and scaled shares of the scheduler's fixed work (section 7.1), each tick's live lanes and wrapper output size, and F without the wrapper's output where it is over a twentieth of a tick's tokens |
| `python3 -I eval/measure.py judge-input --issue <frozen issue> --repo-dir <clone> --commit <squashed commit> --out <dir> [--name <session name>]` | Writes `issue.md`, `diff.patch` with identifying strings removed, and `rubric.md` word for word |
| `python3 -I eval/measure.py ask --arm old --ticket 07 --log <ruling log> [--question <file>] [--name <session name>]` | Sends the question and the log, both stripped, to the ruling role `config` names; prints the answer and appends the ruling to the log |

`python3 -I eval/measure.py drop --ticket 07 --log <ruling log>` records a pair dropped for an eval setup fault: its rulings leave replay. Both `row` commands take `--quota-wait-seconds` (without it `wall_seconds` is unfilled), and take `--first-checks` and `--final-checks` (check runs as JSON, from the mirror) and `--repo-dir`, `--base`, `--head` to run the new tests at the base commit.

## Mirrors

`mirror.py` makes and archives a pair's two mirrors (section 3, ticket E2), through `gh`. It never deletes a mirror: its one `gh` call site refuses any argument naming a delete. A setup fault exits 3.

| Command | Does |
|---|---|
| `python3 -I eval/mirror.py make --product <owner/name> --pair 07 --dir eval/<run> --clone <clone>` | Makes `<name>-eval-07-old` and `-yard` as public repos, pushes the pair's pin as `main` and nothing else (through a staging branch with Actions off, so no secret workflow runs before it is disabled), copies the rulesets that cover the base branch, and files and closes 6 placeholders. Run again, it resumes; a mirror holding anything else is a setup fault |
| `python3 -I eval/mirror.py check --product <owner/name> --pair 07 --dir eval/<run> --clone <clone>` | Passes when both mirrors require the product's checks, their first checks at the pin are green and every first-push workflow has run, and both saved a build cache under one key |
| `python3 -I eval/mirror.py file --product <owner/name> --pair 07 --dir eval/<run>` | Files the frozen ticket `eval/<run>/07.md` (title on the first line) on both mirrors; a setup fault unless issue 7 is then open on both with that title |
| `python3 -I eval/mirror.py archive --product <owner/name> --pair 07` | Archives both mirrors |

A drawn pair's pin is its entry in `eval/<run>/draw.json`, so each pair has its own. A pair no draw holds (E2's smoke pair, a check pair of section 8.2) takes its pin from `pins` in `config`, where the triage role writes a full commit id of the base branch; `--dir` may then be left out.

The agents and reviewer Apps are installed on the `yard` mirror by hand: an App install has no API for a user account.

## The pool

`pool.py` builds the pool (section 4, ticket E7) from the product repo's issues closed as completed after a cutoff day, through `gh`, read-only. It keeps an issue only when exactly one merged pull request closes it, that pull request closes no other issue, its head branch is the issue's branch in the lanes file, it landed as one commit on the base branch (a squash merge, so the pin holds none of it; a merge commit or a rebase merge of several commits is left out), and no other merged pull request names the issue. An issue with more closing references or edits than one query returns is left out, not guessed at. It then leaves out each issue that a signal in `config`'s `pool.signals` catches (macOS paths, `blocked` or `needs-owner` when the lane started, reopened, reverted, named by a later issue, CI or gate paths, flake), each issue on the hand list, each issue with no lane record, and each whose title and body when its lane started cannot be read from the edit history.

| Input | Written by |
|---|---|
| The lanes file (`pool.lanes_file` in `config` by default): tab-separated `issue`, `branch`, `started` (UTC, ISO 8601), one line per issue, its earliest start | The role that runs the eval, from the old tools' journals (each `tkt-start` line) |
| The hand list (`pool.left_out_file`): tab-separated `issue`, `rule`, `why` | The triage role, for what no signal catches. It only removes issues |

| Command | Does |
|---|---|
| `python3 -I eval/pool.py build --product <owner/name> --cutoff 2026-11-15 --out eval/<run>/pool.json [--lanes <file>] [--left-out <file>]` | Writes the pool: each issue kept with its `pin` (the parent of its fix's squash commit), `size` (`needs-plan` when it carried `needs-plan` as its lane started; else `small` for at most 100 lines in at most 3 files, `medium` otherwise), `type` from its labels (`bug`, `test-only`, `enhancement`, or `other` for none or several), its title and body at work start, and `user_visible` unset; and `left_out`, each issue with every rule that left it out. Prints each one left out with its reasons |

The triage role then writes `user_visible` (true or false) for every bug in the pool file. The draw refuses a pool where a bug has it unset.

## The draw

`draw.py` draws the tickets (section 4, tickets E4 and E7) into `eval/<run>/draw.json`, from the pool `pool.py` wrote. The cutoff applies to each issue's closing day; an issue the pool left out is never drawn. A seed orders each stratum by sha256 of `seed:number`, so the draw is the same anywhere.

| Command | Does |
|---|---|
| `python3 -I eval/draw.py draw --pool eval/<run>/pool.json --seed 7 --dir eval/<run>` | Draws 4 small, 4 medium and 2 needs-plan; tries the seed plus one (up to `--tries`, default 100000) until the type check holds (2 bugs, 2 test-only, 2 enhancements, a bug a user sees; `other` counts toward none) and every reserve could stand in for any pair of its stratum without breaking it. Writes the pool, every seed tried (with the issues it skipped and why), pairs 01 to 10 by stratum then draw order, each with its pin, and each stratum's two reserves in order with each rule checked. A short pool exits 2 and writes nothing |
| `python3 -I eval/draw.py check --dir eval/<run> --repo-dir <clone> [--lanes <file>]` | Passes when the triage role has written every frozen text (`NN.md` for each pair and `reserve-<issue>.md` for each unused reserve, title on the first line) and none holds a string section 4 rejects: a ruling id (`frozen_check` in `config`), an issue or pull request number of the product (a link or `owner/name#N` naming another repository is let through), a commit of the clone that is not the text's pin or before it (any run of 7 to 40 hex digits, in either case, that resolves to one), or a branch of the lanes file. `--repo-dir` must be a full clone that holds every pin: a missing, shallow or wrong clone, or a failing `git`, is a setup fault, not a pass. Names each string it rejects, by file |
| `python3 -I eval/draw.py pass-over --dir eval/<run> --issue 123 --repo-dir <clone> [--lanes <file>]` | Before either arm starts, passes over drawn issue or reserve 123 whose frozen text fails the check: the next issue in the standing seed's order of its stratum that meets every rule takes its place (same pair number, or the same place among the reserves), the reserves are checked again, and `passed_over` in `draw.json` logs it with the strings that failed it. Its text is kept as `passed-over-123.md`; the triage role writes the new issue's text. Refused once `start` is recorded or a reserve is used. Interrupted, running it again finishes it |
| `python3 -I eval/draw.py start --dir eval/<run>` | Records the run-start boundary (`started` in `draw.json`). The role runs it after the check passes and before the first pair is claimed; `pass-over` is refused from then on |
| `python3 -I eval/draw.py use-reserve --dir eval/<run> --replaces 03` | The next reserve of pair 03's stratum takes the next pair, 11 to 16, in the order used, with its pin; its text becomes `NN.md`. A stratum with no reserve left logs the place as empty (`empty` in `draw.json`) and the run goes on one pair short: not a fault. A seventh reserve is a setup fault |

Nothing is held or marked on the product repo: the pool's issues are closed, so no real lane takes one.

### Steps for the role (surveyor, at the start of t-189, E5)

A lane cannot do these: it may not file on the mirrors or write the triage role's text. Surveyor runs them after this ticket's tools are merged and E2's mirrors can be made, in this order:

1. Write the lanes file from the old tools' journals, then: `python3 -I eval/pool.py build --product <owner/name> --cutoff <day> --out eval/<run>/pool.json`. The triage role reads what it left out, adds to the hand list what no signal caught (and runs it again), and writes `user_visible` for each bug.
2. `python3 -I eval/draw.py draw --pool eval/<run>/pool.json --seed <n> --dir eval/<run>` (exit 2 is a short pool: the eval waits).
3. The triage role writes `eval/<run>/NN.md` for each pair and `reserve-<issue>.md` for each reserve. Then `python3 -I eval/draw.py check --dir eval/<run> --repo-dir <clone>` must pass. For each issue whose text it cannot make pass: `python3 -I eval/draw.py pass-over --dir eval/<run> --issue <N> --repo-dir <clone>`, write the new issue's text, and check again.
4. When `check` passes and no more is to be passed over: `python3 -I eval/draw.py start --dir eval/<run>`. After it, a failing frozen text is no longer passed over.
5. For each pair 01 to 10: `python3 -I eval/mirror.py make ...` and `check ...` (Mirrors), then `python3 -I eval/mirror.py file --product <owner/name> --pair NN --dir eval/<run>`. It is done when issue NN is open on both mirrors.
6. For a pair dropped for a setup fault: `python3 -I eval/draw.py use-reserve --dir eval/<run> --replaces NN`, then make, check and file the new pair (11 to 16) as in step 4. If it logs an empty place, there is nothing to file: the run goes on one pair short.
7. If section 8 stops the whole run early: stop every ticket in flight and record it as stopped by the run with the step it had reached, and log the pairs not started as not owed (section 8, "The run stops early").

Tests: `python3 -m unittest discover -s eval` from `yard/`.

## The bench's draw

`pool_yard.py` and `draw.py bench` draw a bench `run` suite from yard's own tickets (`docs/design/bench.md`, section 4; D-567-1). `pool_yard.py` reads yard's store through `yard --json query` (tickets, events, decisions), a clone of the repo and the repo's merged PRs through `gh`; `bench_scan.py` is the suite files' private-string scan, with private names in the file `BENCH_PRIVATE_PATTERNS` names, outside the repo.

| Command | Does |
|---|---|
| `python3 -I eval/pool_yard.py build --repo <owner/name> --repo-dir <clone> --out <pool.json> [--branch main] [--yard <binary>] [--left-out <file>] [--prs-cache <file>] [--refetch]` | Writes the pool: each ticket claimed and squash-merged once by a PR no other ticket's merge and no other merged PR names (merged PRs and their commits read through `gh`, cached per repo under `~/.cache/yard-bench` unless `--prs-cache` names the file; `--refetch` reads them again), with its pin, kind, tier, title and body at its first `claim.done`, and the rulings posted before then; and `left_out`, each ticket with every rule that left it out (`pool.signals` and `bench.signals` in `config`, and the hand list) |
| `python3 -I eval/draw.py bench --suite bench/<suite> --pool <pool.json> --repo-dir <clone>` | Reads `kind` (`run` only), `tier` and `seed` from `suite.toml`, walks the seed's order once for 2 bugs, 2 tasks and 4 of any kind, passing over a ticket whose text fails the check or the scan, and writes `tasks/t-<n>.md` (the pin on the first line) and `draw.json`. The same seed writes the same files. A short pool exits 2, a scan match in a written file exits 4; neither writes anything |

## The bench's run

`bench_run.py` runs a drawn `run` suite under each of its configurations (`docs/design/bench.md`, section 5; D-568-1, D-568-2, D-568-3). `yard bench run <suite> --commit <sha>` runs it from `yard/`; every other setting comes from a flag, else `bench.run` in `config`, else the checkout (`resolve`). It builds the binary once from `--commit` with `second_yardd.py` and reads the `[models]` lists from it, makes or reuses one mirror per ticket per configuration with `mirror.py bench-make` (branch `bench/<run>` at the pin, as default), checks both Apps reach every mirror, waits for the coordinator to lower the real caps by one lane and one build per configuration, starts one second `yardd` per configuration, and runs each configuration's tickets one at a time until they end, one passes the stop rule in `bench.stop`, or `quota_cap` is reached. Questions the instances ask are answered through `measure.py ask`, one rulings log per ticket. Exit 0 when every ticket ran, 1 when it stopped early, 2 for bad input, a refused suite or run name, or a mirror an App cannot reach. SIGTERM runs the same end steps.

| Command | Does |
|---|---|
| `yard bench run bench/<suite> --commit <sha> [--run <name>] [--base-config <file>] [--repo-template <file>] [--product <owner/name>] [--clone <clone>] [--run-dir <dir>] [--agents-app <id>:<key>] [--reviewer-app <id>:<key>] [--quota-feed <url>] [--rulings-log <file>] [--from <role>]` | The run. Only `--commit` is required. `base_config` has no default: an instance's config without `[hosts]` or `[repos]`, with relative paths and `[service] host` the suite's host; name it in `bench.run` or give the flag. Writes `bench/<suite>/results/<run>/run.json` and `<ticket>.<configuration>.json` per ticket that ended, each through `bench_scan.py`. A run name that exists under `results/`, or has a `bench/<run>` branch in any mirror, is refused |
| `python3 -I eval/second_yardd.py build --dir <dir> --commit <sha> --clone <clone>` | eval.md section 8.2's binary: the commit checked out in `<dir>/src`, `yardd` and `yard` built into `<dir>/bin` |
| `python3 -I eval/second_yardd.py start --dir <dir> --config <dir>/yard.toml` / `stop --dir <dir>` | Starts that `yardd` and waits for `yard status`; stops it by the process id `start` wrote, and no other. `start` from the command line leaves it running for the caller to stop; `bench_run.py` starts it tied to its own process, so a watcher stops it when the run ends, even by SIGKILL |
| `python3 -I eval/mirror.py bench-make --product <owner/name> --suite <s> --ticket t-<n> --configuration <c> --commit <pin> --clone <clone>` / `bench-archive ...` | Makes `<name>-bench-<s>-t-<n>-<c>` holding the pin alone, as `make` does without placeholders, so the ticket is its issue 1; archives it |

`bench.subscriptions` in `config` lists the providers yard has a subscription on; a configuration on any other is refused.

## The bench's report

`bench_report.py` turns a run's measures into its report (`docs/design/bench.md`, section 7; D-570-1). It reads `run.json`, each `<ticket>.<configuration>.json` and, for a `run` suite, the judges' `judges/<ticket>.<configuration>.json`, and names one result per candidate against the first configuration: Not settled first, then Replace, Fallback and Keep.

| Command | Does |
|---|---|
| `python3 -I eval/bench_report.py bench/<suite>/results/<run>` | Writes `bench/<suite>/results/<run>.md`: the measures per ticket or diff and configuration, the figures each result used with the pairs or diffs named, every stop and its reason, a review suite's Unknown count, and the small-difference line. Exit 1, writing nothing, when a merged ticket has no judges file, an item split by 2 has no ruling, or a review measure is not scored; 2 for bad input; 4 when the text fails `bench_scan.py` |

## CI verdict measures

`python3 -I eval/verdict_measures.py --db <copy of yard.db> [--repo NAME] [--days 7] [--before-weeks 4]` prints measures 1, 2 and 4 of `docs/design/ci-throughput.md` section 7 for the last week and for the four weeks before it: failed heads while main was red or green, runner-hours and runs per merged ticket, forgiven and masked failures. `eval/test_verdict_measures.py` tests it.

## Help-page use

`python3 -I eval/help_use.py --db <copy of yard.db> [--since <UTC>] [--until <UTC>]` prints how many role sessions of the window opened a yard help page, the help calls, and help's share of all the text read. Sessions whose logs were pruned are counted apart, as `sessions_pruned`, so compare windows where that is 0. The yard role runs both figures once the change is live, on one copy of `yard.db`: before with `--until` the UTC time t-2098's first slice went live, after with `--since` the UTC time t-2199 went live. The figures are pending and will be posted on t-2199 (D-2199-2). For scale, one morning's sessions before t-2098's slices read: 156 of 187 opened a help page, about 8% of the text (counted by hand for that ticket, not by this script, so not the before figure). `eval/test_help_use.py` tests it.

## The daily harness canary

`canary.py` runs one small task through each driver of the harness crate and keeps a scored series (`docs/design/eval.md`, section 12): `python3 -I eval/canary.py run`, then `report --days 14`.
