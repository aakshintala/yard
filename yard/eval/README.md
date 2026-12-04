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

Tests: `python3 -m unittest discover -s eval` from `yard/`.
