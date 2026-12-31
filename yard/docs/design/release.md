# What a release must pass, and its guides

Status: design (t-1995).
The numbers, notes and check records of section 2, the short check of the six tools of section 3 (t-3229; no real run yet), the no-record-loss rule for an unconfirmed update, and the released-data-step checks of section 5 are built; the remaining release design is not built.
OPEN marks an undecided point.
UNVERIFIED marks a claim nobody has checked.

Planned again since 2026-12-30: this release design is for anyone to use, on Ubuntu first.
The rule that no record is lost when an unconfirmed update is undone is built (t-2411, t-2412, t-2413).

This page says how a release is numbered, what it must pass before it is published, how an update keeps a person's data, and which guides 1.0 comes with.
How the archives are made and fetched is setup.md section 1 and worker.md section 9a.
Section 7 lists the tickets.

Two kinds of install differ throughout:

| Install | Where it updates from |
|---|---|
| The team's own, which serves yard's own repo (`[service] own_repo`) | The newest passing build of main. It ignores release numbers, and the chief deploys without asking, as today |
| Every other | The newest published release, after the person's yes |

## 1. What is already covered

Open tickets and built work cover parts of this.
The right column is what this page adds.

| Subject | Open tickets | Left out by them |
|---|---|---|
| Making a release | The public release producer and Linux ARM artifacts are built (t-1912, t-1807) | Its installer. Its number, notes and record of what it passed are built (t-3141, section 2) |
| Updating from a release, and undoing it | t-1913; the no-record-loss rule for an unconfirmed update is built (t-2411, t-2412, t-2413) | Telling the person, asking them, service files and the helper itself (t-1934 too), and the remaining data guarantees (section 5) |
| Install and interview on clean Ubuntu | t-1919, t-1920 | Any tool but Claude Code, and ARM (section 4) |
| Install and interview on a clean Mac | t-1938, t-1939, t-1941 | Any tool but Claude Code (section 4) |
| One tool's role session | t-1820, t-1821 | All six together, a lane's job, and what the result does to a release (section 3) |
| Checks by hand | t-1862, t-1791, t-1792, t-1894, t-1789 | One list that says they are all done for one build (section 4) |
| Guides | t-1893 (rented machines), t-1937 (a Mac by hand) | Every other guide (section 6) |

Three groups of tickets are not filed yet, so this page names them as waits and does not list them: the build of t-1994's design (repo-policy.md section 5), the last two steps of the interview (setup.md section 4), and step 5 of the unattended run (setup.md section 7), which comes with those two.

## 2. Numbers, notes and gates

### Numbers

A release is `X.Y.Z`:

| Part | Goes up when |
|---|---|
| `Z` | Only faults are mended, and the store's form does not change |
| `Y` | Anything else |
| `X` | The person must do something by hand beyond saying yes and pasting one command |

- The number is in `yard/Cargo.toml`, changed by a pull request that also holds the notes.
  `yard --version` already prints `<number>+<commit>`, so it needs no change.
  Two hosts are still compared by commit alone (worker.md section 9).
- `yard/harness/Cargo.toml` and `app/Cargo.toml` take the same number in the same pull request, so a report from the app names a release.
- A build under test is a **candidate**, tagged `vX.Y.Z-rc.N` and published as a GitHub pre-release.
  An install never offers one.
  It is fetched only when named: `yard deploy start 1.0.0-rc.2`.
- The final tag goes on the commit of the last candidate, and its archives are that candidate's files, unchanged.
  What was tested is what is published.
- `release.sh` refuses a tag whose number, without `-rc.N`, is not the one in `yard/Cargo.toml`.

### Notes

`yard/deploy/releases/<number>.md`, in the same pull request, in plain words and in this order:

1. `## What changed for you`
2. `## What you must do`, or "Nothing".
3. `## Whether the store's form changes`.
   If it does, the release can't be rolled back once it is kept (section 5).
4. `## What does not work`

Each part is a heading written as above, in this order, with text under it, and there is no other `##` heading.

`release.sh` uses the file as the release's text and adds one table under it: each of the six tools, the version tested, and `passed`, `failed` or `not tested`, with the last release it passed in, read from earlier final releases' records.
A tool with no line yet shows as `not tested`.
Publishing writes the text again, so it holds the results recorded since the draft was made.

### What must pass

| Gate | Built by | On which releases |
|---|---|---|
| The full suite on main at that commit, the store's tests of section 5 included | t-1912 checks that the commit is green | All |
| The interview on clean Ubuntu | t-1920 | All |
| The interview on a clean Mac | t-1941 | All |
| An update from the release before, and its undo (section 5) | Row 6 | All. 1.0.0 goes from `rc.1` to the last candidate |
| The short check of the six tools (section 3) | Row 7 | All |
| The full round (section 4) | Row 9 | 1.0.0 only |

A release that mends one fault passes the same gates.
An urgent fix is when a broken update hurts most.

Each gate's command writes one line to `checks.jsonl`: the commit, the gate, the result, the date and the versions used.
It names no machine and no person, since it is attached to the public draft.
The format is setup.md section 1, "Check records".
`release.sh --publish` of a final release refuses, and names everything that is missing, when a gate has no line for that commit or one that holds the release; `tools` needs a line for each of the six.
`update-mac` and `round` are needed for 1.0.0 only.
A candidate needs `suite` alone, since the other checks fetch it to test it.

Publishing is the last step and is never automatic.
Who says yes to it is OPEN (section 9).

## 3. The short check of the six tools

One command: `python3 -I eval/release_tools.py <candidate>`.
It is built (t-3229), and no real run has been made yet.
`<candidate>` is a published candidate's tag, `vX.Y.Z-rc.N`.
It fetches that release's archive for this machine, checks its sums, and runs its `yard` and `yardd`, never a build of the checkout.
It adds a lane's job and a verdict for the release to what t-1820 builds.
A candidate whose `yard` has no `canary-run` is too old: the check stops with an error and writes no record.

- **Settings.**
  `~/.config/yard/release-tools.json`, or the file `--settings` names, gives a tool's `program` and its homes (`HOME`, `CLAUDE_CONFIG_DIR`, `FIBER_HOME`), as `{"Claude Code": {"env": {"HOME": "..."}}}`.
  A tool with no entry runs with the logins of the user who started the check, and with no settings file the check says so.
  It takes no key, and prints and copies no login.
- **Logs.**
  They stay on the machine, in a new folder under `$XDG_STATE_HOME/yard/release-tools` (else `~/.local/state`; `--logs` changes it) that only its user can read.
  They are searched for keys before the record is written; a key found stops the check with no record.
- **Record.**
  The six lines are added to `checks.jsonl` in the current folder, or the file `--checks` names, once every tool is done.
- **Exit.**
  0 when all six passed, 1 when the record holds any other result, 2 for an error of the check itself, which writes no record.

### Steps

For each tool, one at a time:

| # | Step | From | Result when it goes wrong |
|---|---|---|---|
| 1 | The program is there. Its version is written down | New | Not there: `not tested`. There, but the candidate's `yard canary-run --drivers` doesn't list it: `not tested`, "no driver" |
| 2 | It is logged in, by the tool's own check | setup.md section 3 | Not logged in: `not tested`, with the login command. A tool with no such check, as Pi has none known, goes on to step 3, where a refused login is `not tested` too |
| 3 | A role's session: the seven parts of the activation check | t-1820's command, `eval/canary.py role`, given the candidate's programs and the limits below | A required part fails: `failed`, naming the cap if one stopped it. An optional part: a note. Provider down or out of quota: `not tested`. The command says `cannot_run` (Fiber, Pi and Antigravity today): `not tested`, "yard can't run a role on it yet", but step 4 still runs |
| 4 | A lane's job: one small task written to a file and graded | `eval/canary.py run`, the day's task, with that tool's driver, run by the candidate's hidden `yard canary-run` (`harness/src/canary.rs`) | No case passes, or the run breaks: `failed`. Provider down or out of quota: `not tested`. The job can't be started, as when a canary holds the lock: an error of the check |
| 5 | The line for `checks.jsonl` | New | |

Steps 3 and 4 both run because a role and a lane start a tool in different ways, and either can break alone, so step 4 also runs after step 3 failed.
The check starts no `yardd` pipeline and touches no repo.
That is the full round's work.
Step 3 starts its own temporary `yardd`, from the candidate's programs, with its store in a temporary folder.

If step 3 or 4 fails, it is run once more and both logs are kept.
Two failures count as real, as in setup.md section 7: the tool is `failed`, also where step 3 could not run.

### Time and cost

| | One tool | Six tools |
|---|---|---|
| Longest, by the caps | 25 minutes: 15 for the lane's job (the canary's 900 s) and 10 for the role's session | 2.5 hours |
| Most tokens, by the caps | 400,000: 300,000 for the lane's job (the canary's cap) and 100,000 for the role's session | 2.4 million |

- Both double if every step has to be run again.
- Time stops a running session on every tool.
  The role's 10 minutes are one limit over all its activations.
- The role's token cap is input plus output, checked between its activations: at or over it no further one starts.
  So one activation can pass the 100,000, bounded only by the 10 minutes.
- The lane's job is stopped as soon as the tool reports tokens over its cap.
  Grok Build reports them only when a run ends, so there the 900 s and the canary's 10 turns are what stop it live.
- A cap that leaves a required part without a pass is a failure, "stopped at the time (or token) cap", after the one retry.
- The real figures should be far below the caps.
  That is UNVERIFIED for a full round: Codex has no driver yet, Grok Build and Antigravity have no measured run, and Pi's role check remains unmeasured.
  Pi 1.12.0's lane canary took 23 seconds and 8,192 total tokens (eval.md section 12); the full round's first run writes down each tool's time and tokens, and this table then gets them.
- The runs use the logins' subscriptions, so they use up quota and, for a subscription, add no bill.
  What they cost in dollars is UNVERIFIED.
  Grok Build, Codex and Antigravity report no cost, so the line says "cost not reported" and never 0.
- Each tool uses one cheap model, named in `eval/canary/config.json`.

### Who starts it

The chief, by hand, once a candidate is out.
No timer starts it, and no change to main does.

It runs on the host whose lanes hold the logins, under a user of its own or the lane's (OPEN, section 9).

### What the result does to the release

| Result | An ordinary release | 1.0.0 |
|---|---|---|
| All `passed` | Goes on | Goes on |
| A tool `failed` | Held until it is mended in a new candidate, or the owner says yes to shipping with that tool named under "What does not work" (`--owner-yes "<tool>=<post>"`, recorded with no name) | Held until it is mended |
| A tool `not tested` | Goes on. The notes say so, and name the last release it passed in | Held |
| Claude Code `failed` or `not tested` | Held, with no way round | Held |

- `not tested` is never shown or counted as `passed`.
  Without this rule, an expired login would turn a gate green.
- Claude Code is stricter because the interview's test and every default run on it.
- A failure does not say whose fault it is.
  If the last published release fails on the same version of the tool, the tool changed, not yard.
  The chief says which in the question to the owner.
  The release is still held, since a person's install would break too.
- After a release, a tool's new version is t-1821's to catch, not this check's.

## 4. The full round before 1.0

It runs once, on the last candidate, when everything else on the 1.0 list is merged.
The chief keeps the list in `yard/deploy/releases/1.0.0-round.md`: one row per step with the candidate, the date and the result.
It is public, so it names no machine, account or person.

### Before it

1. Every open 1.0 ticket is merged, or the owner has taken it out of 1.0.
2. The last squash of the store's steps is merged (section 5).
3. `v1.0.0-rc.1` is out.
   A second candidate follows, even with no fix to carry, so that there is an update to test.

### Steps

| # | Step | Where |
|---|---|---|
| 1 | The gates of section 2, with all six tools `passed` | As there |
| 2 | **Each tool hosts the chief.** The interview up to a passing `yard-setup status` with no repo, then a restart and a deleted session (setup.md section 7, steps 3 and 4) | Clean Ubuntu, once per tool |
| 3 | **Each tool does real work.** One role is activated on it and answers a post. One small ticket goes from claim to merge with that tool building it and a tool of another model family reviewing it | The same machine, on the test repo |
| 4 | The rest of the interview: the first repo, a second family, a merged one-line ticket (setup.md section 7, step 5) | Clean Ubuntu, x86-64 and ARM; a clean Mac |
| 5 | On a Mac home, each tool identities.md section 3 supports hosts the chief. Each it does not support is refused by name, and that refusal is the pass | A clean Mac |
| 6 | An update from `rc.1`, its undo, and a restore from a backup | Clean Ubuntu and a clean Mac |
| 7 | Sleep, and a restart with FileVault on (t-1939, setup.md section 7) | A real Mac |
| 8 | The apps by hand: web in Safari (t-1791) and in Chrome on Android (t-1792), Linux on a real desktop (t-1862), the Mac, the iPhone | Real devices, and Android's emulator |
| 9 | A rented machine takes a real ticket (t-1894) | boat.dev |
| 10 | Each guide of section 6 is followed from its first line by someone who did not write it: a user guide by a person or a chief on a clean machine, an extension guide by a job told to add a made-up adapter from the guide alone | As each guide says |

Steps already done by hand for an earlier build count only if nothing they cover has changed since.
The row then names that build.

### When a step fails

The fix goes to main and makes a new candidate.
The section 2 gates always run again on it.
The other steps run again only where the fix changed what they cover, and the chief writes why each other row still stands.

If a tool can't be made to pass, whether 1.0 ships without it is the owner's decision.
The design does not assume it: six tools were decided.

### What the owner has to do or pay for

None of these is settled here.
Each is a question for the owner, and the documents leave it open.

| Needed | For | The question |
|---|---|---|
| Logins for all six tools | Steps 1 to 5 | Are the lanes' own logins used, or separate ones made for tests, as setup.md section 7 proposes? |
| The monthly cost of test logins | The same | What is the most they may cost, and with which daily limit? |
| A test GitHub account with its App and a small repo | Steps 3 and 4 | Who holds the account? |
| An Apple-chip Mac to run clean Mac images | Steps 4 to 6, and t-1941 on every release | Which one, and may it be busy for that long? |
| An ARM Linux machine | Step 4 | Which owned machine is available? Rental is planned, but this test does not depend on it |
| A boat.dev account and plan | Step 9 | machines.md section 6 gives $20 a month and $0.036 an hour. Is it bought for the test? |
| A real Mac to sleep and restart; an iPhone | Steps 7 and 8 | The owner's time: about an hour is a guess, UNVERIFIED |

## 5. Data kept across updates

"An update never loses data" covers the store, the config, the files of posts, the keys and the logins.
It holds when an update works, when it fails and is undone, and when a person skips releases.

### Telling and asking

On an install that updates from releases:

1. Once a day `yardd` reads the number of the newest release from the public release page, with no login.
   It sends nothing about the install.
   `[service] release_check = false` turns it off.
   `yard deploy pick` still works then.
2. When there is a newer one, `yardd` tells the chief once per release.
   The chief reads the notes and tells the person, in its own words, what changed, what they must do, how long yard will be paused, and whether it can be rolled back later.
3. The chief runs `yard deploy start <number>`.
   That files a question with the number and changes nothing.
   The update goes on only at the person's recorded yes: from the app, the web version, or `yard-setup answer` in a terminal.
   This is the pattern of `yard host rent` (machines.md section 4).
4. A yes covers that release and no later one.
   After "Not now" the same release is not raised again unless the person asks.

`yardd` checks the yes, not the chief's charter.
A chief that misreads its charter still can't update by itself.

`yard deploy stop`, and the undo of an update that isn't kept yet, need no yes: they put back what the person had.
The team's own install asks nothing.

### Skipping releases

An install may go from 1.0 straight to 1.3.
Every step since 1.0 is still there, so the store runs the ones it lacks, in order.
No release needs another in between.

### Three ways an update could lose data today

**The undo of an update that isn't kept yet.**
Built (t-2411, t-2412, t-2413).
The helper puts the store's copy back when the new build fails (worker.md section 9a, step 3).
Until the deploy is kept, `yardd` refuses every write with `deploying`, before anything is recorded.
Store-only commands are no exception; the caller keeps the write and sends it again.
Every console write, uploads and sign-in included, gets HTTP 409 with the same refusal.

- `yard job end` waits and tries again until the deploy is over, so a job doesn't end without its form.
  Built (t-2411).
- The app keeps what was typed, says that Yard is updating, and sends it when `yardd` takes it.
  Built (t-2412).
  The console's post-and-answer page was deleted in t-1128; the break-glass pages show a refused press and leave it to the owner to press again (D-2412-1).
- `yard deploy status` and `stop` still work.
  So do reads, without their usual seen or delivered marks.
- The deploy's own records and posts to the chief may be written.
  The helper's result file already carries them over an undo.
  Worker `register` and `finished` keep the allowances in worker.md section 9a; no result is collected.

This replaces D-1353-1, point 1.
The rule that an update never loses data is built for this window, for the owner's install too.
The cost is a few minutes in which posts wait.

**Going back after the update was kept.**
With no change to the store's form, `yard deploy rollback` loses nothing, and stays as it is.
With one, it already refuses, and the only way back is to restore the copy, which loses everything since.
So the way on is forward: a new release with the fix.
Restoring a copy is not part of an update.
It needs its own yes, asked as a permanent deletion, that names the time from which records would be lost.

**The rest of the machine.**
These are never overwritten by an update: `yard.toml`, `worker.toml`, `repos.d`, `roles.d`, charters, journals, the chief's folder, keys and logins.
Two rules follow:

- From 1.0 on, a config that one release accepts is accepted by every later one of the same `X`.
  A key that is no longer used is read, ignored and named by `yard doctor`.
  Today an unknown key fails the load, so a removed key would stop `yardd` after an update.
- A new default is written into no one's file.

### Service files and the helper

The helper replaces the programs and the briefs.
Today it never replaces itself, its config, the service files or `yard-setup`, and `yard deploy start` refuses when one of them changed (UPDATE.md).
On the team's install a person copies them by hand.
On anyone else's, that would leave them stuck at the first release that changes one.

No open ticket changes this: t-1913 changes only where a build comes from, and t-1934 keeps a changed plist, helper or helper config a step by hand.
So each release carries these files, and `yard deploy start` compares them with the installed ones.
When they differ, the chief gives the person one command to paste, `sudo yard-setup update <number>`.
It fetches that release, checks its sums, keeps the old files, installs the new ones, and hands over to the helper for the rest.
An undo puts both back.
The chief still gets no admin rights.
Row 4 changes worker.md section 9a and UPDATE.md when it is built.

### Old data steps

A data step is a file in `src/store/migrations/`, with its Rust part in `src/store/migrate.rs` where it has one.
Until the tag, old ones may be squashed (contracts.md, Migrations).
At the tag the rule changes:

| | Until 1.0.0 is tagged | From the tag on |
|---|---|---|
| Squash | Allowed | Never. The last squash is just before the first candidate |
| Edit or delete a step | Allowed when no kept store needs it | Never, once a release has it |
| `replaced.txt` | Grows with each squash | Closed |
| A step that did the wrong thing | Mended by editing or adding | Mended by a new step |

More than 50 steps already follow the baseline, so the last squash is due anyway.
It makes the baseline of 1.0.0 the first step every person's store records.

**What stops a later change from dropping one.**
Three things, each catching what the others can't:

1. **A list (built, t-3144).**
   `src/store/migrations/released.txt` has one line per step in each release: the release, the file's name and its SHA-256, the baseline included.
   The test stores of item 2 and their rows are listed the same way.
   The pull request that sets a release's number adds the lines, by a script.
   `repo-checks.sh` fails when a listed file is missing, or when its sum differs from the newest line for its name.
   A sum that differs from the line before it for that name fails too, unless its line says which sum it replaces.
   It also compares the list with the one at the newest final tag, and fails if a line is gone or edited.
   So deleting a step and its line together fails too.
   In CI, not being able to read the tags is a failure.
   In a local check with no tags it says that part was skipped.
2. **A store from just before each step with a Rust part** (below).
   The list's sums don't cover the Rust part, and a store made by a release has already run that release's steps, so neither would see it go.
3. **The release itself.**
   `release.sh` refuses a commit whose list lacks a line of the last final release, or whose folder holds a step not on its list.

The list is empty except for its heading until the last squash before 1.0.
The number-setting PR runs `python3 yard/scripts/released-steps.py add X.Y.Z` from the repo root.
Paths in the list are relative to `yard/src/store`; a repair appends `replaces=<old sum>` and a reason.
The check compares with the newest final tag, not a candidate; with no final tag CI reports that there is nothing to compare.
A shallow CI checkout fails rather than treating unread tags as absent.

One exception, for a step that can't run at all on some person's store.
That store rolled the step back and never recorded it, so a new step after it would never be reached.
The step may then be mended in place.
The repair adds a line to `released.txt` with the file's name, its new sum, the sum it replaces and the reason.
The file on disk must match the newest line for its name, and every older line stays, unedited.
A new step does the same work for stores that had already passed the mended one.
Stores from every release must open to the same form both ways.

### The test for a step's Rust part

Built (t-3144).
Fixtures are named `<step>.db` and `<step>.txt`; the text is the store's sorted row dump immediately after that step, at clock time 1000.

A store made by a release never runs that release's steps again.
So each released step with a Rust part (`data_step` in `src/store/migrate.rs`) also has, in `src/store/testdata/releases/steps/`:

- a small store from just before that step, holding rows the step acts on;
- a text file with the exact rows expected after it.

The pull request that sets the release's number adds both, and their lines in `released.txt`.
The test, in the ordinary suite, opens a copy of each store with the current build, and compares the rows when that step has run, before any later one.
It fails when a released step named in `data_step` has no store.
So removing the step, its Rust part or its test store fails a check.

### The test that starts from a 1.0 store

`src/store/testdata/releases/` also holds one store per kept release, made by that release's own published program and never by today's code:

- A script unpacks the release's archive, starts its `yardd` on an empty folder with a config of made-up names (`eval/second_yardd.py` already does this), and runs a fixed list of `yard` commands: tickets with checklists, posts, replies and files, decisions, findings, parks, journals, commitments.
  Rows no command can make without a model or GitHub are then added straight to the store, so that every table has at least two.
- Beside each store is a text file with every row, and the `yard.toml` it ran with.
- 1.0.0's store is kept for good.
  So is one for each later release that changed the store's form.
  The size of each is about that of today's fixture, just under 1 MB.

The test, in the ordinary suite on every change to main, opens a copy of each one with today's code and checks:

1. It opens, and the copy before a migration was written first.
2. Its form is that of a new store: the same tables, columns, indexes and triggers.
3. SQLite's integrity and foreign-key checks are clean.
4. Every row and value in the text file is still there, or is on `DROPPED_COLUMNS` (`src/store/migration_checks.rs`) or a list like it for changed values, each with its reason.
   Words a person or role wrote may never be on either.
5. `yard`'s own reads give the same tickets, posts, decisions and journals as the release's did.
6. The `yard.toml` still loads.

A step dropped from the code fails number 1: a store that records a name the build doesn't know is refused.

The test can't exist before there is a release, so it is built against `rc.1`.
The store of 1.0.0 comes from the last candidate, whose files are the release's.

### The update on a real machine

The test above opens a store.
It doesn't show that the helper, the services and the question work.
So before each release, one command on a clean machine:

1. Installs the release before, and fills it with the same fixed commands.
2. Asks for the update, checks that nothing happens before the yes, then says yes.
3. Sends posts and a `yard job end` throughout.
   Each must be refused and sent again, or be there at the end.
4. Checks the store as above, and that the config, keys and roles are byte for byte the same.
5. Does it again with a candidate made to fail after its data steps have run.
   The old release must be back, with every record.
6. Does it once from 1.0.0 straight to the candidate, when that isn't the release before.

No model is needed: a stand-in tool plays the chief, as in t-1920.
It uses that ticket's virtual machine.

## 6. The guides

Guides are Markdown in the repo, in `yard/docs/guides/`, listed in its `README.md` and linked from the repo's.
The release's text links to them at its own tag, so a person on 1.0 reads 1.0's.
There is no website for 1.0.
`deploy/INSTALL.md` and `UPDATE.md` stay where they are, as the steps by hand, and the guides link to them.

Each guide's commands are checked by whatever test runs the same steps.
A guide says what it needs first, gives whole commands, and says how to see that each worked.

### For users

The reader runs yard and doesn't write its code.

| Guide | Covers | Can be written after |
|---|---|---|
| Start here | What yard is, what it costs to run, which machines, the one-line install on Ubuntu and a Mac, the interview, what to do if it stops | t-1917, t-1918, t-1940, the interview's last two steps |
| Agent tools | Each of the six: account, login, what it can do in yard, its limits, where it does not run | t-1822 to t-1831, t-1921 to t-1926, t-1942 |
| Repos and their rules | Adding a repo, its tests, review and who merges; the merge card; a free private repo; removing one | The tickets of repo-policy.md section 5, t-1788 |
| Every day | Asking for work, tickets, threads, answering a question, parks and holds in plain words, the apps and notifications | t-1783, t-1852 to t-1861, t-1907, t-1908, t-1976 to t-1978 |
| Updates, backups and when something breaks | What a release's question means, going back, restoring a copy, moving to a new machine; yard won't start, a full disk, a bad update | t-1913, t-1916, t-1920, rows 2 to 4 |
| Rented machines | | Is t-1893 |
| All of yard on one Mac, by hand | | Is t-1937 |

### For people who extend yard

The reader writes Rust and wants yard to work with one more host, tool or service.
Adapters are compiled in.
There are no plugins (code-hosts.md, machines.md), so each guide ends in a change to yard's own code.
All three share one page, "Sending a change": building yard, its checks, what a pull request must say, what must never be in a fixture.

| Guide | Covers | The test an adapter must pass | Can be written after |
|---|---|---|---|
| Adding a code host | The interface, what the host reports and what yard judges, what a host may lack, recording its replies, the config, trying it on a scratch repo. GitLab and Forgejo as worked examples on paper (code-hosts.md section 6) | One set of tests over the interface, run on the fake and on the GitHub adapter over recorded replies. A new adapter adds itself to the list and brings its replies | The last step of code-hosts.md section 7 (t-1834 to t-1847) |
| Adding an agent tool | The driver, reading its stream, resume, limits, the reviewer and hooks, what a role needs, logins and environment, the canary and the activation check | `harness/tests/contract.rs`, changed so that a driver that lacks one of the required recorded streams fails by name; today each test lists its drivers by hand | t-1817 to t-1820, and the first new driver of t-1822 to t-1831, as the worked example |
| Adding a machine provider | The two interfaces of machines.md, the questions its section 6 asks of a service, keys and what they may reach, cost, sleep and wake, deletion | One set of tests over the `Rental` interface, run on the fake and on the boat.dev adapter over recorded replies: a machine is never made twice, a spent limit stops it, deletion is seen to have worked | t-1881 to t-1892: the interfaces and the boat.dev adapter |

The fake runs the same tests as the real adapters.
Otherwise yard's own suite, which runs on the fakes, would prove nothing about them.

No test needs an account or a network.
The guide gives one check by hand against the real service, and says what it costs.

Whether yard takes changes from outside at all is OPEN (section 9).
Without that, "Sending a change" says how to keep a fork.

## 7. The tickets

Paths are under `yard/` unless they start with `app/` or `.github/`.
`+` marks a new path.
"Waits for" gives rows of this table by number.
A row is built only when its full behaviour is built.

| # | Ticket | Files | Waits for |
|---|---|---|---|
| 1 | Built (t-3141). A release has a number, notes and proof of its checks: candidates, the tag's rule, `checks.jsonl`, what `--publish` refuses | `deploy/release.sh`, `deploy/release.py`, `deploy/checks_record.py`, their tests, `deploy/releases/`+, `Cargo.toml`, `harness/Cargo.toml`, `app/Cargo.toml`, `docs/design/setup.md` section 1 | t-1912 |
| 2 | **Not built.** Tell the person a release is out, and update only at their yes | `src/service/deploy_pick.rs`, `src/service/deploy/start.rs`, `src/service/release_check.rs`+, `src/store/` with a migration, `src/service/authz.rs`, `src/config/load.rs`, `deploy/setup/yard-setup`, the starter charter, `docs/contracts.md`, `docs/design/worker.md` | 1, t-1913, t-1916, t-1917 |
| 3 | Built (t-2411, t-2412, t-2413). An undone update loses no record: every write is refused until the deploy is kept; `yard job end` and the app send again | `src/service/server.rs`, `src/service/server/`, `src/service/console/writes.rs`, `src/cli/job_end.rs`, `app/src/client/`, `docs/design/worker.md` section 9a | Nothing |
| 4 | **Not built.** An install that updates from releases gets the new release's service files, helper, helper config and `yard-setup` by one pasted command, and an undo puts the old ones back. t-1913 and t-1934 leave this out | `deploy/setup/yard-setup`, `deploy/yard-update.py`, `deploy/install-update-helper.sh`, their tests, `src/service/deploy/checks.rs`, `deploy/UPDATE.md`, `docs/design/worker.md` section 9a | t-1730, t-1911, t-1912, t-1913; t-1934 for a Mac |
| 5 | Part built (t-3144): released data-step list, checks and Rust-step fixtures. **Not built:** stores made by whole releases with their script and test, and retired config keys | `src/store/migrations/released.txt`, `src/store/released_steps.rs`, `src/store/testdata/releases/`, `src/store/release_stores.rs`+, `src/store/migration_checks.rs`, `src/config/load.rs`, `scripts/repo-checks.sh`, `eval/second_yardd.py`, `deploy/release.py`, `.github/workflows/yard.yml` (the tags), `docs/contracts.md` | 1 |
| 6 | **Not built.** Test an update and its undo on a clean machine, by one command before each release | `deploy/setup/test/`+ | 1 to 5, t-1920; t-1941 for a Mac |
| 7 | Built (t-3229), with the tools that have drivers. The short check of the six tools, by one command. Its first real run, and the figures of section 3, are the full round's | `eval/release_tools.py`, `eval/canary.py`, `eval/role_check.py`, their tests, `harness/src/canary.rs`, `src/main.rs`, `docs/design/eval.md` section 12 | 1, t-1820; t-1822 to t-1831 and t-1789 for the other tools |
| 8 | **Not built.** The interview's test takes any of the six tools, and runs on ARM | `deploy/setup/test/`+ | t-1920, t-1921 to t-1926; t-1941 and t-1942 for a Mac; step 5 of the unattended run, not filed yet |
| 9 | **Not built.** The last squash, then the full round and the tag of 1.0.0 | `src/store/migrations/`, `src/store/testdata/`, `src/store/baseline/tests.rs`, `docs/contracts.md`; then `deploy/releases/1.0.0.md`+, `deploy/releases/1.0.0-round.md`+ | Every other row, and every open 1.0 ticket. The owner's answers in section 9 |
| 10 | **Not built.** Guide: start here, with the guides' index and a new top for the repo's README, which today says yard is not a product | `docs/guides/README.md`+, `docs/guides/start.md`+, the repo's `README.md` | t-1917, t-1918, t-1940, the interview's last two steps |
| 11 | **Not built.** Guide: agent tools | `docs/guides/tools.md`+ | 10, t-1822 to t-1831, t-1921 to t-1926, t-1942 |
| 12 | **Not built.** Guide: repos and their rules | `docs/guides/repos.md`+ | 10, t-1788, the tickets of repo-policy.md section 5 |
| 13 | **Not built.** Guide: every day | `docs/guides/every-day.md`+ | 10, t-1783, t-1852 to t-1861, t-1907, t-1908, t-1976 to t-1978 |
| 14 | **Not built.** Guide: updates, backups and when something breaks | `docs/guides/updates.md`+, `deploy/UPDATE.md` | 2, 3, 4, 10, t-1916, t-1920 |
| 15 | **Not built.** Adding a code host: the shared tests, the guide, and "Sending a change"; build on today's GitHub names | `src/ports/github/`, `src/ports/github/live/tests/`, `docs/guides/add-code-host.md`+, `docs/guides/sending-a-change.md`+ | 10 |
| 16 | **Not built.** Adding an agent tool: required streams per driver, and the guide | `harness/tests/contract.rs`, `harness/tests/streams/`, `docs/guides/add-agent-tool.md`+ | 10, 15 for the shared page, t-1817 to t-1820, one of t-1822 to t-1831 |
| 17 | **Not built.** Adding a machine provider: the shared tests, and the guide | `src/ports/rental/contract_tests.rs`+, `src/ports/rental/`, `docs/guides/add-machine-provider.md`+ | 10, 15 for the shared page, t-1881 to t-1892 |

`+` marks a new file.
Row 9 is cut in two when it is filed: the squash merges before `rc.1`, and the round needs both candidates.
Rows 3 and 5 are the ones to start early: row 3 waits for nothing and protects the team's own store as well, and after the tag a missing row 5 can't be made up.

Checked against the open tickets as t-1995 lists them.
The nearest ones, and why none is repeated:

| Row | Nearest | Difference |
|---|---|---|
| 1 | t-1912 | It leaves out numbers and notes by its own words |
| 2 | t-1913 | It leaves out asking and telling |
| 4 | t-1913, t-1912, t-1730, t-1934 | t-1913 changes where a build comes from and installs no service file or helper. t-1912 only puts those files in the archive. t-1730 adds role runners to `services`. Under t-1934 a changed plist, helper or helper config stays a step by hand |
| 6 | t-1920 | It breaks an upgrade in the interview's machine. It doesn't start from an older release's data |
| 7 | t-1820, t-1821 | They check a role on one tool. Row 7 calls that, adds a lane's job, and decides about a release |
| 8 | t-1920, t-1921 to t-1926 | The first runs Claude Code only. The rest make a tool work as host, and don't add it to the test |
| 9 | t-1939, t-1862, t-1791, t-1792, t-1894, t-1789 | Row 9 collects their results for one build and doesn't redo them |
| 10 to 14 | t-1893, t-1937 | Those two guides are linked, not written again |
| 15 to 17 | t-1834 to t-1847, t-1817 to t-1831, t-1881 to t-1892 | They build the interfaces and adapters. None has shared tests or a guide in its summary |

## 8. Rejected

- **The number in the tag alone.**
  A program could not say which release it is without asking GitHub.
- **A final build made anew from the tagged commit.**
  It would be other files than the ones tested.
- **Testing the six tools on every change.**
  Decided against: it spends six quotas many times a day to find what is mostly the tools' own changes, which t-1821 catches.
- **Counting `not tested` as passed**, or leaving it out of the notes.
  A person would choose a tool nobody had tried.
- **Holding every release for a missing login.**
  One expired login would hold back a fix for everyone.
- **Automatic updates**, even for small fixes.
  Decided: the chief asks.
- **Asking by the chief's charter alone.**
  It would rest on a model's reading of a rule, where a check in `yardd` costs little.
- **Keeping the writes of the unconfirmed minutes in a file, and playing them again after an undo.**
  The old build may not know the new one's commands, and numbers given out in those minutes would be given twice.
- **Squashing after 1.0, with "first update to 1.4" in the notes.**
  It breaks the decision, and the person who skipped releases finds out when yard won't start.
- **A store made by today's code, with old names.**
  It shows only that today's code agrees with itself.
- **Checking the list of steps against main and not against the tag.**
  Two changes in a row could drop a step.
- **A website for the guides.**
  One more thing to publish and keep in step.
  The repo is public already.
- **Plugins** for hosts, tools and providers: rejected in code-hosts.md and machines.md.

## 9. Open

For the owner, beside the table at the end of section 4:

- OPEN: who says yes to publishing a release.
  Proposed: the owner for 1.0.0 and for any release held in section 3, the chief for the rest once every gate has passed.
- OPEN: whether the short check runs as a user of its own, with its own logins, or as a lane's.
  Its own keeps a test from using up a lane's quota, and costs more logins.
- OPEN: whether yard takes changes from people outside, and who reviews them.
- OPEN: how a person other than the owner gets the iPhone and Mac app.
  Today it is built and signed on one Mac for one person's devices (app.md).
  The web version is the answer unless the owner wants a store or TestFlight, which needs a paid Apple account and tickets this list doesn't have.

To be checked by the row named:

- UNVERIFIED: every time, token and cost figure in section 3 that isn't a cap (row 7).
- UNVERIFIED: that Grok Build, Codex, Pi and Antigravity can each be run with no person there, as the check needs.
  `agy -p` may hang (row 7).
- UNVERIFIED: that GitHub's answer for the newest release leaves out pre-releases in the way section 2 relies on, and allows one read a day with no login from many installs behind one address (row 2).
- UNVERIFIED: that an app one release older or newer than `yardd` works.
  The app is updated apart from it, so `rc.1`'s app is tried against `rc.2`'s `yardd` and the other way round in step 8 of the full round.

## Where this shows elsewhere

| Where | Change |
|---|---|
| `AGENTS.md`, "Owning docs" | A line for this document |
| contracts.md, Migrations | The squash rule ends at the 1.0 tag |
| setup.md sections 2, 6 and 7 | The chief asks before `yard deploy start`; what an upgrade leaves out; the full round |
| worker.md section 9a | Asking first remains unbuilt; writes refused until a deploy is kept is built (t-2413) |
| harness.md, "When a tool updates"; eval.md section 12 | The short check before a release |
| code-hosts.md, machines.md | The guide and the shared tests for a new adapter |
