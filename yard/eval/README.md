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
| `python3 -I eval/mirror.py make --product <owner/name> --pair 07 --commit <full id> --clone <clone>` | Makes `<name>-eval-07-old` and `-yard` as public repos, pushes the pinned commit as `main` and nothing else (through a staging branch with Actions off, so no secret workflow runs before it is disabled), copies the rulesets that cover the base branch, and files and closes 6 placeholders. Run again, it resumes; a mirror holding anything else is a setup fault |
| `python3 -I eval/mirror.py check --product <owner/name> --pair 07 --commit <full id> --clone <clone>` | Passes when both mirrors require the product's checks, their first checks at the commit are green and every first-push workflow has run, and both saved a build cache under one key |
| `python3 -I eval/mirror.py file --product <owner/name> --pair 07 --dir eval/<run>` | Files the frozen ticket `eval/<run>/07.md` (title on the first line) on both mirrors; a setup fault unless issue 7 is then open on both with that title |
| `python3 -I eval/mirror.py archive --product <owner/name> --pair 07` | Archives both mirrors |

The agents and reviewer Apps are installed on the `yard` mirror by hand: an App install has no API for a user account.

## The draw

`draw.py` draws the tickets (section 4, ticket E4) into `eval/<run>/draw.json`. The triage role first writes the pool as JSON: a `cutoff` date and every open issue filed after it, each with `number`, `title`, `filed`, `size` (`small`, `medium` or `needs-plan`), `type` (`bug`, `test` or `enhancement`), `user_visible`, `files` (its expected files) and the left-out flags `started`, `macos`, `blocked`, `ci` and `flake`. A seed orders each stratum by sha256 of `seed:number`, so the draw is the same anywhere.

| Command | Does |
|---|---|
| `python3 -I eval/draw.py draw --pool <pool> --seed 7 --dir eval/<run>` | Draws 4 small, 4 medium and 2 needs-plan, skipping an issue that breaks a left-out rule or shares an expected file with one already taken; tries the seed plus one (up to `--tries`, default 100000) until the type check holds and every reserve could stand in for any pair of its stratum without breaking it. Writes the pool, every seed tried (with the issues it skipped and why), pairs 01 to 10 by stratum then draw order, and each stratum's two reserves in order with each rule checked. A short pool exits 2 and writes nothing |
| `python3 -I eval/draw.py check --dir eval/<run>` | Passes when the triage role has written every frozen text: `NN.md` for each pair and `reserve-<issue>.md` for each unused reserve, title on the first line |
| `python3 -I eval/draw.py use-reserve --dir eval/<run> --replaces 03` | The next reserve of pair 03's stratum takes the next pair, 11 to 16, in the order used; its text becomes `NN.md`. A stratum with no reserve left logs the place as empty (`empty` in `draw.json`) and the run goes on one pair short: not a fault. A seventh reserve is a setup fault |
| `python3 -I eval/draw.py hold --dir eval/<run> --product <owner/name>` | Labels the 10 and every reserve `blocked` on the product repo, with one comment naming the eval, and records in `draw.json` whether each issue already carried the label. The label and the comment are checked apart, so running it again finishes a hold that was cut off |
| `python3 -I eval/draw.py release --dir eval/<run> --product <owner/name>` | Removes the eval's comment from each issue. Removes the label only when the eval added it and the issue names no open blocker now (a blocking sentence in its body or a comment whose `#N` is open). Otherwise the label stays and the issue is listed as `left blocked: blocked before the hold`, `left blocked: gained a blocker during the run` or `left blocked: the blocker check could not be made`; copy that list into the run's report. Running it again gives the same list |
| `python3 -I eval/draw.py release --dir eval/<run> --product <owner/name> --issue 123` | The urgent release (section 8) of that one issue, by the same rule: the eval's comment goes, the label goes only if the eval added it and no open blocker is named, and a label that stays is listed. The issue is recorded as released, and neither the end-of-run release nor a later `hold` touches it. A reserve released this way is struck from the list |

### Steps for the role (surveyor, at the start of t-189, E5)

A lane cannot do these: it may not mark issues on the product repo, file on the mirrors, or write the triage role's text. Surveyor runs them after this ticket's tools are merged and E2's mirrors can be made, in this order:

1. The triage role writes the pool, then: `python3 -I eval/draw.py draw --pool <pool> --seed <n> --dir eval/<run>` (exit 2 is a short pool: the eval waits).
2. The triage role writes `eval/<run>/NN.md` for each pair and `reserve-<issue>.md` for each reserve. Then `python3 -I eval/draw.py check --dir eval/<run>` must pass.
3. `python3 -I eval/draw.py hold --dir eval/<run> --product <owner/name>`, before anything starts on the 10 or the reserves.
4. For each pair 01 to 10: `python3 -I eval/mirror.py make ...` and `check ...` (Mirrors), then `python3 -I eval/mirror.py file --product <owner/name> --pair NN --dir eval/<run>`. It is done when issue NN is open on both mirrors.
5. For a pair dropped for a setup fault: `python3 -I eval/draw.py use-reserve --dir eval/<run> --replaces NN`, then make, check and file the new pair (11 to 16) as in step 4. If it logs an empty place, there is nothing to file: the run goes on one pair short.
5a. For a held issue that turns urgent: `python3 -I eval/draw.py release --dir eval/<run> --product <owner/name> --issue <N>`, log the cause with the time, and if it is one of the 10 run step 5 for its pair. If its output lists the issue as left blocked, do nothing more: a real lane takes it once its own blocker clears.
6. At the run's end: `python3 -I eval/draw.py release --dir eval/<run> --product <owner/name>`, and put its `left blocked` list in the report.
6a. If section 8 stops the whole run early: stop every ticket in flight and record it as stopped by the run with the step it had reached, log the pairs not started as not owed, and run step 6 at once (section 8, "The run stops early").

Tests: `python3 -m unittest discover -s eval` from `yard/`.
