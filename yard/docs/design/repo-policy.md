# Each repo's rules, and the owner's yes to a merge

Status: partly built, 2026-12-30 (t-3117). Added checks load and are enforced; review and approval changes and `no_ci` are not built. OPEN marks an undecided point. UNVERIFIED marks a claim nobody has checked.

Planned again since 2026-12-30: this repository policy design is for anyone to use, on Ubuntu first. What is built stays true.

Yard carries out the rules a repo has and assumes none. This page says where those rules live, who may change them, how the owner approves a merge from a card, and which tickets build it. How a repo is added is its own page: [repo-add.md](repo-add.md).

## 1. The three questions

The chief asks three things about each repo. Each can be changed later.

| Question | Keys, under `[repos."<owner>/<name>"]` | Values |
|---|---|---|
| Which tests must pass? | `check`, `required_checks`, `added_checks`, `no_ci` | `check` is yard's own check, as today. `required_checks` is the owner's list of GitHub checks, as today. `added_checks` is new: a role's additions (section 3). `no_ci = true` says the repo has no automatic tests on GitHub (code-hosts.md section 4) |
| Is there a review, and by a different model? | `review` | `"different"`: by another model family than the author's. `"prefer_different"`: another family when there is one, else a fresh session of the same. `"off"`: none. Unset: `[models] review_family`, which has the same first two values (models.md) |
| Who merges? | `merge_approval` | `"owner"`: yard waits for the owner's yes on each merge. `"none"`: yard merges by itself. Unset: `"none"` |

Any other value fails config load, naming the values allowed. Until built, load refuses any `review`, `merge_approval = "owner"`, and `on = false`, naming the repo and key and saying this version of yard cannot carry it out yet. `merge_approval = "none"` and `on = true` load.

The unset values are what every repo does today, so yard's own repo stays automatic with no change to its config. A new repo never relies on them: the add writes `review` and `merge_approval` out, with a review and the owner's approval on unless the person chose otherwise (repo-add.md section 3).

Yard opens a pull request for its own work whatever the rules say.

What `review = "off"` does:

- Every reviewer node (review, behaviour review, verify) counts as passed, and no reviewer job starts. The pipeline in the config is not swapped or edited, so the check that a pipeline has a review on each path to a merge (pipeline.md) stands as it is.
- `yardd` still posts `yard/review` on the head, as `success` with the text "This repo's rules ask for no review", so a merge block that requires that check keeps working. It is posted from the policy and not from a review record, and never counts as a review.
- A second review for named paths (move.md) is a rule of its own and still holds. So does the review of a plan, which reads no code.

What `no_ci = true` does is in code-hosts.md section 4, and how a bug there proves its fix in review-rounds.md section 2c.

## 2. Where the rules live

The rules are kept settings: they are in the config on `yardd`'s host. They are not in the store, where `yard set` would reach them, and not in the repo, where a lane could change them in the diff it asks to merge.

`/etc/yard/yard.toml` belongs to root and `yardd` cannot write it. So each repo gets a file beside it, as each role has one in `roles.d`:

| Item | Rule |
|---|---|
| Place | `repos.d/<owner>--<name>.toml`, beside the config file. The folder has the owner and mode of `roles.d`: `yard`, group `yard-clients`, 2750. Files are 0640 |
| Contents | `repo = "<owner>/<name>"`, then the keys of that repo's `[repos."<owner>/<name>"]` table, with no header. The name of the repo is read from `repo`; a file whose name does not match it fails load |
| Order | Config load, check and reload read the config file, then each `repos.d/*.toml` in name order. A missing directory is fine; subdirectories and dotfiles are not read |
| The same repo in both | The two are joined key by key. A key set in both fails load, naming the key and both files. So an existing repo can take `merge_approval` from `repos.d` while its other keys stay in `yard.toml` |
| Who writes it | `yardd`, after the owner's yes (section 3) or for a repo not yet turned on (repo-add.md). A person with root may edit it by hand and run `yard config reload` |
| Who reads it | Members of `yard-clients`, the chief among them. No lane can write it |
| A write | The new file is written under another name in the folder, the whole config is checked with it, it is renamed into place, and it is put in force as `yard config reload` does. On any failure the old file is put back and nothing has changed |
| The last good copy | The file it replaced is kept as `repos.d/previous/<owner>--<name>.toml` |

A reload by hand that changes a key of section 1 is allowed, since root on the machine is the owner's. `yardd` records it like any other change (section 3), with `admin` as who made it, and posts it to the repo's role.

## 3. Changing the rules

| Change | Who may ask | Who must say yes |
|---|---|---|
| `review`, `merge_approval` or `no_ci`, in either direction | The chief, or the repo's role | The owner |
| `check` and the other check commands | The chief, or the repo's role | The owner: they are commands yard runs, and a weaker one lets more merge |
| Adding to `required_checks` | The chief | The owner |
| Removing from `required_checks` | The chief, or the repo's role | The owner |
| Adding to `added_checks` | The repo's role | Nobody else, with a ratified decision, by t-1746's rules |
| Removing from `added_checks` | The repo's role | Nobody else, with a ratified decision; or the owner, asked as for any other key |

The checks that must pass are `required_checks` and `added_checks` together, everywhere repos.md section 4 says `required_checks`. They are two keys so that a role can never take off a name the owner put there, and nobody has to work out later whose a name was. An entry of `added_checks` is `{ name = "<check>", decision = "D-<ticket>-<n>" }`. The decision is required but is not looked up in the store. Load refuses a blank name, a repeated name, a name also in `required_checks`, or a nonempty list with `ci_verdict`; an empty list is allowed.

A role that wants one merge stopped does not change the rules. It uses `yard ticket hold <ticket> --merge-only` (move.md).

### The commands

**Not built.** All need `yardd`, hold under every `enforce` value, and are refused to a lane, a worker and a review worker.

| Command | Input | Answer | Refused, changing nothing |
|---|---|---|---|
| `yard repo rules <owner/name> [--json]` | | Each key of section 1: its value, where it is set (`yard.toml`, `repos.d` or unset), who changed it last and when; an open proposal | A repo not in the config |
| `yard repo rules <owner/name> --set <key>=<value>... --why <line>` | One or more keys of section 1, values as TOML. `added_checks` only to take names off. `--why` is one line of at most 200 bytes | The proposal's id and its card's id. Nothing is changed yet | A role that is neither the chief nor the repo's; a key set in `yard.toml` ("`required_checks` is set in `yard.toml`: move it to `repos.d` first", with both paths); values that change nothing; a config that would not load, with load's message; `merge_approval = "owner"` while no passkey is registered; another proposal open for this repo |
| `yard repo rules <owner/name> --withdraw --why <line>` | | The card is withdrawn | No open proposal; asked by a role that did not make it and is not the chief |
| `yard repo checks <owner/name> --add <name> --decision <id>`, `--remove <name> --decision <id>` | A check's name as GitHub shows it; a ratified decision | The list now in force | A role that is not the repo's; a decision that is not ratified; `--add` of a name already in either list; `--remove` of a name in `required_checks` ("The owner requires this check: propose it with `yard repo rules --set`"), else of a name not in `added_checks`; a repo with `no_ci` or `ci_verdict` |

`added_checks` that is not empty is refused at load together with `no_ci`, as `required_checks` is.

### The card

`yard repo rules --set` makes a question from `yardd` to the owner, on the keep list as `owner_rules`, so its answer is a signed write.

| Part | Text |
|---|---|
| Title | "Change the rules of <repo>?" |
| Fields | One `note` per key: what holds now and what would hold, in words. "Now: you approve each merge. After: yard merges by itself." Then who asks, and why. Then "<n> tickets are under way and follow the new rules at once." |
| What is lost | Shown when the change loosens a rule: one sentence per key, such as "Nobody but yard's checks and review will see a change before it is on main." |
| Buttons | "Change the rules" and "Leave them" |

The press makes `yardd` write `repos.d` and reload in one step. The proposal holds the values it was made against. When one of them has changed since, the press is refused with 409, the card is withdrawn, and the asker is told to propose again. So is a press whose write fails load.

Only a press answers this card. A typed yes does not (D-1418-1), and `yard answer --owner-said` and `yard decision record --owner-said` are refused for it, since a role would then be giving the yes to its own proposal. With no passkey, the person at the machine runs `sudo yard-setup repo rules <owner/name>` (repo-add.md section 5), which shows the same text and asks at the terminal.

Each change is recorded as `repo.rules_changed` {`repo`, `before`, `after`, `by`, `question` or `decision`, `why`} in the table that holds `config.reloaded`, with only the keys that changed.

### Tickets under way

The new rules hold at once, in both directions, for every ticket that has not merged. A step reads them when it starts, and the merge step reads them again in the transaction that records the merge call. No change of rules ever parks a ticket `pipeline_changed`: the pipeline is the same one.

| Change | A ticket under way |
|---|---|
| Approval turned on | A ticket that has not merged waits for the owner at its merge step |
| Approval turned off | Its waiting card is withdrawn with "This repo no longer needs your yes", and the ticket merges when the rest of its conditions hold |
| Review turned on, or made `"different"` | The merge guard reads the head: one with no review that meets the rule goes back to the first review node. A head reviewed by the same family is reviewed again |
| Review turned off | A reviewer job that runs is left to end and nobody waits for it. Findings still open stay on the ticket to read, and hold nothing |
| A required check added | The next read of the head's checks wants it. A check that never appears parks `ci_missing`, as today |
| A required check removed | It no longer has to be there. One that did run and failed is still a failure (repos.md section 4) |
| `no_ci` turned on | A ticket waiting for checks to appear goes on at its next pass |
| `no_ci` turned off | An empty list no longer passes: the ticket waits, then parks `ci_missing` |

A merge already sent to GitHub is not recalled. A change made while a merge call is under way holds from the next merge.

## 4. The owner's yes

With `merge_approval = "owner"`, a ticket's merge waits for one press by the owner.

### Where the pipeline waits

The wait is in the merge step. It is not a node, so no pipeline changes. The card is made when everything else about the ticket itself is settled on one head:

1. the checks have passed, or the repo has `no_ci`;
2. yard's own check has passed, where the repo has one;
3. the reviews have passed, or `review` is off; no finding that blocks a merge is open;
4. a second review, where the paths need one, is given;
5. there is no merge hold;
6. the pull request is marked ready.

States of the repo do not delay the question: a red main or a failing host check may clear while the owner decides. They still hold the merge after the yes.

| Item | Rule |
|---|---|
| The wait | Reason `merge`, cause `owner_approval`, in `ticket_waits` (worker.md section 6b). It is a wait and not a park: nobody has to change anything about the ticket |
| Lane | It holds none. It gives up its lane and claim as a parked ticket does and keeps its worktree and its pull request. An evening's worth of cards would otherwise fill every lane until morning |
| After the yes | The ticket's merge pass needs no free lane, as with a released `workflow_edit` ticket (order.md). A pass that turns out to need a model job is admitted like any other |
| Open pull requests | It counts toward the limit (order.md section 3). When cards alone hold a repo there, `yard status` says "Nothing new starts in <repo>: <n> merges wait for the owner" |
| Alarms | It is not a stall and holds no `ci:<repo>` condition. The card is the notice, and it does not expire |
| Main moves meanwhile | Nothing is merged into the branch while it waits. That would spend a run of the checks for each merge elsewhere |

### The card

`yardd` writes it, from its own records. It is a question on the ticket's thread, with a console card (console-cards.md) of one note and one button, and carries the mark `merge_approval` and the head it is about. The question's text holds the parts below, since a card draws no links; the note holds the author's words, since a note is drawn as plain text.

| Part | Content |
|---|---|
| First line | "<id> is ready to merge into <repo>" |
| What changed (the note) | The `changed` lines of the newest author handoff, as in the pull request's description |
| Tests | One of: "Tests passed: <names>"; "Tests on this machine passed. This repo has no automatic tests on GitHub"; "This repo has no tests" |
| Review | One of: "Reviewed by a different model: approved"; "Reviewed by the same model family, in a fresh session: approved"; "This repo asks for no review" |
| What was weakened (the note) | The handoff's `weakened`, when it is not "none" |
| Asked before | When an earlier card was withdrawn or turned down: why, in one line |
| The changes | A link: "See the changes on GitHub", to the pull request's list of files |
| Button | One: "Merge" (id `merge`), whose recorded sentence is "Merge <id> at <7-char sha>" |

**Built** (`src/store/merge_card.rs`, called by nothing yet): the builder of the question's text and the card. Its caller says what the repo's rules are (`no_ci`, yard's own check, the required check names, `review`), and it is refused when the records do not show what the card would claim: no pull request, yard's own check not passed on that head, a required check not recorded as passed on it (`wait_ci.done` names the checks that passed), a review not passed on that head as the merge guard reads it, or a review or author with no recorded model family. With no required check named, the line names every check recorded as passed, and with none recorded no card is made. "A different model" means no newest review of any kind ran in a family that wrote the change. The link is made from the repo and the pull request's number. **Not built**: posting the card, its `merge_approval` mark, and everything a press does.

There is no review screen: the changes are read on GitHub. There is no Reject and no Later. A question nobody answers waits, which is what Later would do.

`changed` is a lane's text. The note opens with "What the author says changed", so it cannot pass for yard's own words about tests or review.

### What each thing the owner can do does

| The owner | Yard |
|---|---|
| Presses Merge | Records the yes for that head. The ticket's merge pass starts, reads every condition again and merges. The card reads "Approved", then "Merged" when it has |
| Does nothing | The ticket waits |
| Closes the card with a note (`POST /api/questions/{id}/close`) | Nothing merges. The ticket's repo's role is started once, with the note, and acts on it (below) |
| Dismisses it | Nothing merges. `yardd` posts to the repo's role, which starts it: "The owner dismissed the merge card of <id>. It has no approval" |
| Writes in the thread | A reply goes to the repo's role. It approves nothing, "yes" included |
| Merges on GitHub by hand | As today for a merge that is not yard's. The card is withdrawn |

After a close or a dismissal no card is open and the ticket still waits, its cause now `owner_declined` with the role's name. The role does one of:

- **Change the work**: `yard ticket place <ticket> <node> --decision <id>`, the decision saying what to change. The new head goes through its checks and review, and the owner is asked again without anyone asking for it.
- **Close the ticket**: `yard ticket close`.
- **Ask again on the same head**: `yard ticket ask-merge <ticket> --why <line>` (**not built**). It makes a new card, with the line under "Asked before". It gives no approval. Refused: a ticket that does not wait at `owner_declined`; an actor that is not the repo's role, the chief or admin; a `--why` that is blank or over 200 bytes; a second time for one head without a post by the owner on the ticket since the last card ended. The last stops a role from asking until it gets a yes.

A ticket left at `owner_declined` for `alert_after_minutes` alerts the repo's role as an unanswered park does (parks.md), so it cannot be forgotten.

### When the head moves

A yes is for one head. It carries over by the rule a second review has (move.md, DECISION-1062-1): every commit after the approved head, first parent, is a merge of main onto the one before, and the pull request's diff is byte-identical to the approved head's. The checks must pass again on the new head.

| Case | What happens |
|---|---|
| Approved; the merge needs main brought in; the diff is the same | The checks run on the new head, the yes is carried, and it merges |
| Approved; a conflict was repaired, or anything else changed the diff | The yes no longer holds. When the new head is ready the owner is asked again, "The change was edited after your yes" |
| Not yet answered; the head moves only by such a merge of main | The card stands. A press on it is a yes to the head it names, and is carried |
| Not yet answered; any other change | The card is withdrawn, and a new one comes when the new head is ready |
| Approved; then a merge hold, a red main or a park | The yes stays with its head. It is used when the merge is possible, if the head still carries it |
| A commit the clone cannot read | Nothing carries |

### What is recorded

A table `merge_approvals`: `ticket`, `pr`, `question`, `head` (the one the yes holds for, which a carry moves), `asked_head` (the one the card names, which a press is for), `asked_at`, `state` (`open`, `approved`, `declined`, `withdrawn`), `ended_at`, `why`, and for a yes the label of the passkey or session that gave it. A ticket has at most one `open` row.

| Event | Fields |
|---|---|
| `approval.asked` | `question`, `head` |
| `approval.given` | `question`, `head`, `signed` |
| `approval.carried` | `question`, `from`, `to` |
| `approval.declined` | `question`, `head`, `how` (`closed` or `dismissed`), `note`: the post's id, or null |
| `approval.withdrawn` | `question`, `head`, `why`: `head_changed`, `rules_changed`, `closed`, `merged_elsewhere` |

**Built** (`src/store/merge_approval.rs`, called by nothing yet): the table, the five events, and the functions that ask, give, carry, decline and withdraw, each one transaction. A yes is stored only on an open card, for the head the card names; the caller of a carry or a withdrawal judges that it applies. Withdrawing also takes a waiting question out of Needs you. A card withdrawn before an answer because the head changed gives "The change was edited before you answered" as its reason.

**Not built**: the merge step's read. The merge step reads the rules, the yes and any carry in the transaction that records its merge call, beside the merge hold. No yes for the head, no call. GitHub is still sent the expected head, so a push after that read stops the merge there.

### The route

No new route. **Not built**: how `POST /api/questions/{id}/answer` treats a question marked `merge_approval`.

| | |
|---|---|
| Request | `{"source": "merge", "values": {}}`, a signed write (console-api.md, Each signed write) |
| Answer | `{"ok": true}` once the yes is stored. It does not wait for the merge |
| 400 | Another `source`, or any value |
| 401 | No live session, or the challenge or assertion is missing or wrong |
| 403 | Any identity but the owner on the console or app |
| 409 `head_moved` | The branch has changed since the card was made, beyond what a yes carries over |
| 409 `settled` | The question is answered, closed or withdrawn, or the ticket has merged or closed |
| 409 `not_needed` | The repo's rules no longer ask for a yes |

### Why only the owner can give it

| Way in | What stops it |
|---|---|
| A role, lane, worker or admin token on the route | 403: the route takes the owner's console session only |
| `yard answer`, `yard answer --owner-said`, `yard decision record --owner-said` | Refused for a question marked `merge_approval`: "Only the owner's press on the card approves a merge" |
| A typed "yes" or "merge it" in the thread | Never answers a card (D-1418-1) |
| `yard approve <ticket> --head <sha>` | It is a role's second review and writes no row here. The two are never read for one another |
| A role's own question that looks the same | The merge step reads `merge_approvals`, which only `yardd` writes, from its own card. An answer to any other question is not a yes |
| A lane that edits what the rules say | They are not in the repo (section 2) |
| A role that turns approval off | Needs the owner's signed yes (section 3) |
| GitHub merging by itself | Auto-merge must be off on the repo, as today (identities.md). The add checks it |

Two limits, said plainly:

- With `[console] signed_writes` off, its default, the press needs a signed-in session and a one-time challenge but no face or finger. Someone holding the owner's unlocked, signed-in device can press it.
- Until every role has an account of its own and `enforce` is on (identities.md section 3), a session that runs as `yard`'s user could write the store itself. This design does not close that.

The yes needs a console. `merge_approval = "owner"` is therefore refused by the commands while no passkey is registered, and `yard doctor` fails a repo that has it when the last passkey is gone. Its tickets then wait; nothing merges for want of a way to ask.

## 5. The tickets

Paths are under `yard/`. "Needs" names rows of this table unless it says otherwise. New files are marked `+`.

The code host rename (t-1846) is deferred. These rows build on today's GitHub names and paths rather than waiting for its batches; their functional dependencies remain in "Needs". A row is built only when its full behaviour is built.

| # | Ticket | Files | Needs |
|---|---|---|---|
| 1 | **Part built:** existing repo keys load from `repos.d`; `review`, `merge_approval`, `added_checks`, and `on` are not built | `src/config/repos_d.rs`, `src/config/repo_policy.rs`+, `src/config/load.rs`, `src/config/repo.rs`, `src/config.rs`, `yard.example.toml`, `docs/contracts.md` | |
| 2 | **Not built.** `no_ci`: the CI wait, merge and load refusals | `src/conductor/drive/checks.rs`, `src/conductor/drive/wait_ci.rs`, `src/conductor/drive/merging.rs`, `src/config/repo_policy.rs`+, `tests/end_to_end/` | 1 |
| 3 | **Not built.** A bug's proof with `no_ci`: refuse `ci_job`, and run the reproduction once where there is no check | `src/cli/job_end.rs`, `src/cli/park.rs`, `src/conductor/drive/proof.rs`+, `src/ticket_state/event.rs`, `src/conductor/drive/steps.rs`, `briefs/diagnose.md` | 1, 2 |
| 4 | **Not built.** `review` per repo: which models a review may take, and `off` | `src/conductor/review_gate.rs`, `src/ticket_state/pipeline.rs`, `src/ticket_state/position.rs`, `src/conductor/drive/pick.rs`, `src/config/repo_policy.rs`+; the call that posts `yard/review` | 1 |
| 5 | **Part built**: the table, its events and the card's content. **Not built**: press, close, dismiss, refusals, `yard ticket ask-merge` | `src/store/merge_approval.rs`+, `src/store/merge_card.rs`+, a migration, `src/store/close_note.rs`, `src/store/typed_answer.rs`, `src/store/owner_said.rs`, `src/store/question_card.rs`, `src/service/console/writes.rs`, `src/service/authz.rs`, `src/cli/merge_approval.rs`+, `src/cli.rs`, `src/service/server/commands.rs` | 1 |
| 6 | **Not built.** The wait: ask, hold no lane, carry or withdraw, merge | `src/conductor/drive/merging.rs`, `src/conductor/drive/pr.rs`, `src/conductor/drive/steps/check.rs`, `src/ticket_state/event.rs`, `src/ticket_state/position.rs`, `values/src/values/position/facts.rs`, `src/dispatcher.rs`, `src/dispatcher/waits.rs`, `src/dispatcher/watch.rs`, `src/store/waits.rs`, `src/service/server/status.rs`, `tests/end_to_end/` | 5 |
| 7 | **Not built.** The card on the page and in the app: one button, the link, the states after a press | `console/`, `console/fixtures/`, `app/src/ui/`, `app/src/client/` tests (app paths are relative to the repo root) | 5 |
| 8 | **Not built.** Change the rules: `yard repo rules`, `yard repo checks`, the proposal, its card, writing `repos.d`, the record | `src/cli/repo.rs`+, `src/service/repos_d.rs`+, `src/service/repo_rules.rs`+, `src/store/rule_proposals.rs`+, a migration, `src/service/authz.rs`, `src/service/console/writes.rs`, `src/cli.rs`, `src/service/server/commands.rs`, `deploy/INSTALL.md` | 1; t-1746 for `yard repo checks` |
| 9 | **Not built.** What yard asks GitHub about a repo: `yard repo look`, the merge block's state, and what `yard doctor` says | `src/ports/github/`, `src/cli/repo.rs`+, `src/service/repo_look.rs`+, `src/cli/doctor.rs` | |
| 10 | **Not built.** Yard makes its own clones: `yardd`'s, and each host's by its runner | `src/worker/protocol.rs`, `src/worker/runner.rs`, `src/ports/git/`, `src/service/workers.rs`, `docs/design/worker.md` | 1 |
| 11 | **Not built.** Add a repo: `yard repo add`, `try`, `status`, `on`, `remove`; a repo that is off starts nothing | `src/cli/repo.rs`+, `src/service/repo_add.rs`+, `src/store/repo_adds.rs`+, a migration, `src/service/authz.rs`, `src/dispatcher.rs` | 5, 8, 9, 10; 2, 4 and 6 before a repo may be turned on with those rules |
| 12 | **Not built.** The parts that need root: `yard-setup tool`, `role`, `repo` | `deploy/setup/yard-setup`, its tests | setup.md section 8, tickets 4 and 6; t-1727's tickets for a role's account; 11 |
| 13 | **Not built.** The interview's step 8 and the merge block's words | setup.md section 8, ticket 7, which has the files | 11, 12; t-1788 for which of the two texts is shown first |

The row 5 link is the stored pull request address plus `/files` until the host gives it. For row 7, that both clients draw a card with one button well is UNVERIFIED and is the ticket's first step.

If row 11 is ready before 2, 4 or 6, `yard repo on` refuses a repo whose rules yard cannot yet carry out, and names the rule. It never turns a repo on with a rule that does nothing.

## Rejected

- **The rules in a file in the repo.** A lane could loosen them in the change they judge.
- **The rules in the store, by `yard set`.** Any role may use it, and a restored store would bring back old rules.
- **`sudo yard-setup config` for each change of rules.** It works with no new code, but the person would leave the card for a terminal each time. It stays the way in when there is no passkey.
- **A pipeline without review nodes for `review = "off"`.** A ticket under way would park `pipeline_changed`, and each change of mind would edit a graph.
- **A pipeline node for the approval.** The same, and the yes has to be judged with the merge call anyway.
- **Reject and Later buttons.** The owner approved one button (P-12713). Closing with a note says why, which a Reject would not.
- **Keeping the lane while waiting,** as a merge hold does. Holds are rare; with approval on, every ticket waits.
- **Bringing main into waiting branches as it moves.** It costs a run of the checks per merge elsewhere, for a card nobody has answered.
- **One yes for a ticket, whatever its head.** The owner would approve text they never saw.

## Where this shows elsewhere

| Where | Change |
|---|---|
| repo-add.md | How a repo gets its first rules |
| repos.md section 2 | The keys `review`, `merge_approval`, `added_checks`, `on`; `no_ci`'s refusals |
| code-hosts.md sections 4 and 9 | `no_ci` and `own_repo`; what a person with no merge block is told |
| review-rounds.md section 2c | A bug's proof with `no_ci` |
| pipeline.md, The merge guard; Tickets under way | Review off and the approval are read from the rules, never parked `pipeline_changed` |
| parks.md section 1 | The waits `owner_approval` and `owner_declined` |
| worker.md section 6b, section 9a | The two causes under `merge`; `no_ci` refused on `own_repo` |
| order.md | A ticket with the owner's yes needs no lane |
| move.md, A second review | The carry rule is shared |
| models.md, The review family setting | `review` per repo |
| settings.md | The keys are kept, and changed through the owner's card |
| identities.md | The commands by identity; the signed tier; `yard/review` with review off |
| console-api.md, console-cards.md | The card, its route and who reads a reply |
| contracts.md, Config and CLI | The keys, `repos.d`, the commands |
| setup.md, step 8 | The defaults and what turning one off does |
