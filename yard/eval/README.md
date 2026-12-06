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
| `python3 -I eval/mirror.py file --product <owner/name> --pair 07 --issue <frozen issue>` | Files the ticket (title on the first line) on both mirrors; a setup fault unless issue 7 is then open on both with that title |
| `python3 -I eval/mirror.py archive --product <owner/name> --pair 07` | Archives both mirrors |

The agents and reviewer Apps are installed on the `yard` mirror by hand: an App install has no API for a user account.

Tests: `python3 -m unittest discover -s eval` from `yard/`.
