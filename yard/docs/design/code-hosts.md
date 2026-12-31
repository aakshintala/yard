# Design: what yard needs from a code host

Status: design.
Section 1's "An answer that never comes" is built on today's `GitHub` trait (t-1847), as is the shared-field and fake rename in section 7 step 1 (t-1834).
Written against `cae4c95de964`; every count below was taken there.

A repo with no CI (section 4) can merge on yard's own check and reviews.
The code host rename beyond what is built comes later and is not being built yet; what is built stays true.
Section 1's “An answer that never comes” (t-1847) is built.

A **code host** is the service that keeps a repo, its pull requests and its CI: GitHub today.
This document says what yard asks of one, in words that do not assume GitHub, and in what order the code moves to that interface.

What is settled:

- 1.0 cleans up the interface and publishes it.
  GitHub stays the only code host yard ships.
- A code host is compiled into yard's own code.
  Nothing is loaded at run time.
- Every change goes through a pull request, or what the host calls one.
  Yard never merges without one.
- A repo without CI is allowed, and its settings say so (section 4, "A repo with no CI").
- The interface has one identity: yard's account on the host.
  Whether that is one GitHub App or two is a matter inside the GitHub adapter: two today, one or two once identities.md section 5, "One App in place of two", is built.
  With one App the adapter posts a verdict (`post_verdict`) with a token of its own that no `host_token` call can give.

Words used here:

| Word | Means |
|---|---|
| PR | The host's request to merge a branch: a pull request on GitHub and Forgejo, a merge request on GitLab. `PrNumber`, the `pr` columns and the `pr.*` events keep their names |
| Check | One named result on a commit: passed, failed or pending |
| Run | One execution of a CI pipeline on a commit: a workflow run on GitHub, a pipeline on GitLab, an action run on Forgejo |
| Job | One part of a run, with its own log |
| Base | The branch PRs merge into, `main` for most repos |
| Adapter | The code that implements the interface for one host |

One rule decides most of what follows: **the host reports facts, and yard judges them.**
Whether main is red, whether a head is green, whether a failed test is flaky and whether an empty check list is enough are yard's rules, written once.
No adapter answers any of them.

## 1. The two weak points

### GitHub Actions check reads

For a pending Actions check on a PR, the GitHub adapter takes the run ID from its canonical details URL when it names that repo and job; a missing or malformed URL falls back to reading the job.
It still reads the run to judge a pending job of a finished run.
If the run turns it failed, the adapter then reads the job for its attempt and platform; an unfinished or passing run needs no job read.
Failed checks and pending checks requested with run details still read the job for its attempt and platform (t-3296, D-3296-1).

### The merge

Yard's guarantee has three parts, and none needs GitHub's words: **only the head yard judged can merge, yard sends no merge once it has lost its claim, and yard adds no work to a branch while a merge it sent may still land.**
It does not promise that a merge sent while the claim held also finishes while it holds ("An answer that never comes", below).
It takes two things the host must do and four things yard does.

The host must:

1. **Merge only the named head.**
   The merge request carries the commit yard judged.
   The host compares it with the PR's head as part of the merge itself, and refuses when they differ.
   A read followed by a merge is not enough: a push can land between them.
2. **Never put a merge off.**
   The host answers once it has merged or refused.
   A host that accepts a merge and does it later, from a queue or once checks pass, leaves it standing long after the claim is lost and the rules it was judged under have changed.
   An adapter never sends such a request, and a repo set up so that every merge is queued is refused, as auto-merge is today (section 4, "Merges that are not yard's").

Yard:

1. Holds the ticket's claim, and passes its watch (`LockWatch`) with the merge.
   The adapter asks the watch before each send, a retry included, whether the lease outlasts the request's time limit, and sends nothing when it does not.
   That limit is a fixed number of seconds the adapter enforces, so yard has stopped waiting before the lease ends.
   It bounds yard's wait and not the host's work.
2. Reads the PR, its checks and main again just before the call, and applies the review, red-main and hold rules.
   None of these involves the host.
3. Reads the PR back when the answer is lost: merged gives the commit, closed is a person's act, and open means it has not merged when read.
   The read takes a time bound.
   An outcome still unknown after 10 minutes parks the ticket, as today.
4. Moves the PR's head before it starts work on a branch whose merge was sent and never answered (below).

A refused merge answers one of these, in place of today's status codes and matched text:

| Answer | Means | Yard then |
|---|---|---|
| `HeadMoved` | The PR's head is not the commit named | Treats it as a moved head, as today |
| `NotMergeable` | The host will not merge it now: a conflict, a missing check, a rule | Waits and reads again |
| `NeedsPerson { how }` | Yard's account may not merge this one, whatever its state. GitHub: a change to its workflow files. `how` is the command a person runs | Parks `merge_workflow` with `how` |
| `ClaimLost` | The watch refused; nothing was sent | Stops, as today |
| `Unknown` | The request was sent and no answer came | Reads back |

GitLab and Forgejo both take the expected head with the merge and refuse a different one (section 6), so yard can ask the same of all three.

#### An answer that never comes

A host that has received a merge request may still carry it out after yard stopped waiting, and after the claim ran out.
No time limit on yard's side can stop that, and the merge operations of the three hosts (section 6) take no deadline and nothing that cancels a sent request.
Reading the PR as open does not prove the request is dead.

So a sent merge with no answer stays **unresolved** until the PR reads merged or closed, or its head is no longer the one the request named.
An open PR at that head does not resolve it, and neither does the answer to a later request.
Yard records each merge before it sends it (`merge.sent { pr, head }`), so whoever holds the ticket next knows one is out, after a restart too.
An adapter never sends a merge again after a send that got no answer: it answers `Unknown`.

The harm is in work begun meanwhile.
A new holder reads the PR open and starts a fix, and the old request merges the unchanged head before the fix is pushed.
Reading does not stop that, and the head check cannot see work that is not pushed.
So while a merge is unresolved, yard starts nothing that can add commits to the branch (a build, a fix, a repair, a merge of main) until it has **moved the head**: it pushes an empty commit to the branch, then reads the PR.

| The read shows | Yard then |
|---|---|
| Merged | The old request won. Records the merge and starts nothing |
| Open at the new head | The old request names a head the PR no longer has, so the host refuses it. The work starts from the new head, and checks and reviews run on it as on any new head |
| No answer, or still the old head, or the push failed | Starts nothing, and tries again |

Sending the same merge again needs no move, since it adds nothing to the branch.

**Built** (t-1847) on today's trait, with `PortError::Unknown` for the answer.
`merge.sent` is recorded before each merge call.
The call's own answer settles that request and no other: `merge.done`, or `merge.answered` when it was refused or never sent.
The read-back under the merge lock (`merge_readback.rs`) still comes first; a PR it reads open is a wait, and the request stays unresolved.
When work that can add commits is due, `conductor/drive/move_head.rs` records `merge.head_moving`, pushes the empty commit with `Git::push_empty`, reads the PR, and records `merge.head_moved` once it is open at the new head.
A pass that stops anywhere between is taken up by the next one, whichever lane runs it; pushing again finds the commit already there.
A remote branch at some other commit, or gone, parks the ticket unless the PR reads merged or closed.
The merge check, at the merge step, merges no main while a merge is unresolved: unless the head already holds main's head as read before the check, it moves the head first.
A failed merge check that would start a repair moves the head first too, and runs again on the new head.
A ticket whose merge was sent before this was built has no `merge.sent` and goes on without a move.

With that rule, this is all a late merge can do:

- Merge the head yard judged, under rules that passed while the claim was held.
  No commit pushed since goes with it, and no work has begun that it could leave behind.
- Land unseen.
  Every pass reads the PR before any step, so it is found and recorded.
  A second merge request for a merged PR is refused.
- Land despite a hold, a blocker or a red main that appeared after the request was sent.
  This is so for any request already on its way.

The base is not compared by any of the three hosts.
Yard reads it before the call, and main's own CI catches what slips through, as today.

### The checks

One flat "check run" does not cover what yard reads.
Two levels do:

- **Checks**, per commit: a name, a state, and the run it came from when there is one.
  The CI wait, the merge step and `required_checks` read only these.
  An outside service that posts a status has a check and no run.
- **Runs with their jobs**: an id, an attempt, what triggered it, its outcome and times; and each job's name, outcome and seconds.
  The rerun step, the flake handling, `ci_verdict`, the release hold and the cancelling of runs for a red main's fix read these.

The flake handling needs one thing a flat check cannot give: the same job **before and after** a rerun.
So a run carries an attempt, a number for the state its jobs are in, with this contract:

- A run of which nothing has run again is at attempt 1.
- The attempt goes up whenever any job of the run runs again, by one or by more.
  A run's id and attempt therefore name one state of its jobs.
- Yard reads two states only: the newest, and each job's first try.
  No host owes the states in between.
- An adapter never answers jobs under an attempt they did not come from.
  When the run has moved on and the host cannot read the attempt asked for, the read fails, and yard reads the runs again.
- A first try's log reads the same after a rerun.
  Its result may be unknown (section 4).

GitHub gives the attempt directly.
Forgejo numbers tries per job, so its adapter answers one plus every job's tries after its first: with jobs A and B, rerunning A gives attempt 2 and then rerunning B gives 3.
The highest of the jobs' numbers would stay at 2.
GitLab numbers nothing, and its adapter answers one plus the jobs a retry replaced (section 6).

## 2. The operations

The `GitHub` trait has 58 methods.
28 stay, 8 of them optional; 29 merge into those or into yard's own rules; 1 moves inside the adapter.

The new trait is `CodeHost`, in `yard/src/ports/code_host/mod.rs`.
Four rules shape it:

- **A method whose arguments or answer change gets a new name.**
  Old and new stand side by side in the trait while the batches run (section 7), so one name cannot mean both.
- **No method has a default body**, once the move is over.
  Yard wraps the trait twice, to hold merges (`service/hold.rs`) and to redact tokens.
  A default would let a wrapper forget a method and quietly answer "not supported" for a host that supports it.
- **An optional method the host lacks answers `PortError::Unsupported`.**
  Yard asks `offers()` first (section 4), so that answer is a bug in yard and not an ordinary path.
- **The GitHub adapter makes no more requests than today** for the same work.
  Where one old method made one request, its replacement does too.

### What stays

**Pull requests**

| Method | Does |
|---|---|
| `open_pr(request)` | Opens the branch's PR, or finds the open one and sets its title and body |
| `find_pr(repo, branch, created_since)` | The branch's open PR, else its latest |
| `pr(repo, pr, within)` | The PR now: head, state, checks, whether it can merge, merge commit, commits behind, draft. `within` bounds the whole read |
| `open_prs(repo, base)` | Every open PR into a base, with its head, branch and whether it is from a fork |
| `edit_pr(repo, pr, edit)` | Sets the title, the body or both |
| `mark_ready(repo, pr)` | Takes the PR out of draft |
| `merge_pr(repo, pr, head, squash, watch)` | Section 1 |
| `close_pr(repo, pr, marker, body)` | Leaves one comment and closes the PR unmerged |
| `merged_pr(repo, commit, pr)` | The title and body of the PR that put a commit on base |

**The base branch**

| Method | Does |
|---|---|
| `base_head(repo)` | The base's newest commit |
| `commits_on_base(repo, range)` | The newest `n`, or those after a commit; `None` when that commit is not on base |
| `merges_itself(repo)` | Whether the host can merge later without yard: `No`, `OnItsOwn { through }` or `ArmedByAPerson { who }` (section 4) |

**Checks and runs**

| Method | Does |
|---|---|
| `checks(repo, reference)` | Every check on a commit or branch. An empty list is an ordinary answer |
| `post_verdict(repo, commit, verdict, state, description)` | Posts yard's own check: `yard/review` or `yard/ci` |
| `runs(repo, filter)` | The runs of a commit; of a named pipeline on a branch; unfinished; or finished on base since a time |
| `jobs(repo, run, which)` | A run's jobs: the newest try of each at the attempt named, or the first try of each |
| `rerun(repo, run, what)` | *Optional.* Runs the failed jobs, or the whole run, again. Answers the run that will carry it, or `NotYet` or `Refused { why }`. The attempt it answers is above the one asked of, and no higher than the run shows once the host has taken the rerun |
| `cancel(repo, run)` | *Optional.* Stops a run. Answers `Cancelled` with the attempt it stopped, or `Unconfirmed` |
| `job_log(repo, run, job)` | *Optional.* The log of the try `jobs` answered, as text; `None` once the host has dropped it |
| `job_artifact(repo, run, job, name)` | *Optional.* The files a job uploaded under a name; `None` when there are none |

**Comments and issues**

| Method | Does |
|---|---|
| `comments(repo, threads)` | The comments of one or more threads. A thread says whether it is a PR's or an issue's. The adapter picks the cheapest way to read them |
| `write_comment(repo, thread, marker, body, mode)` | Writes the one comment carrying `marker`: `Once` never touches one that exists, `Keep` edits it to match |
| `issues(repo, filter)` | *Optional.* Open issues, closed ones, or those changed since a cursor |
| `issue(repo, issue)` | *Optional.* One issue, or `Gone` |
| `set_milestones_closed(repo, closed)` | *Optional.* Closes or opens the named milestones that are not so already; makes none |
| `create_issue(issue)` | *Optional.* Opens an issue |
| `edit_issue(repo, issue, edit)` | *Optional.* Sets any of title, body, milestone, state with a reason, and labels to add and remove |

**Identity**

| Method | Does |
|---|---|
| `own_login(repo)` | The name yard's own writes carry, so its own changes are not read back as a person's |
| `set_ticket(ticket)` | Says which ticket the next calls are for, for the record of requests. Sends nothing |

Three more come from code that stands beside the trait today:

| New | Does | Today |
|---|---|---|
| `host_token(repo, access)` | A token for one repo with `Read`, `Write` or `WriteCi` access, for git and for a lane's own commands. Its expiry is optional | `LiveGitHub::scoped_token` |
| `offers()` | What the host has and lacks (section 4). Local, no request | None |
| `addresses()` | How the host writes its links and clone addresses (section 5). Local, no request | Fixed `github.com` strings |

`yard repo look` (repo-add.md section 4) asks about a repo yard may not serve.
Its questions are built as a trait of their own, `RepoInspect` in `yard/src/ports/github/inspect.rs`, not counted in the methods below: `app_install`, `repo_facts`, `repo_files`, `check_names` and `file_text`.
The wrappers that hold merges and redact tokens have no part in them.

### Every method and its fate

"Yard's rule" means a plain function in `yard/src/ports/code_host/judge.rs`, over the facts the methods above return.
An adapter cannot implement or override it.

| Method today | Fate | Becomes |
|---|---|---|
| `open_pr` | Keep | `open_pr` |
| `find_pr` | Keep | `find_pr` |
| `fetch_pr` | Keep | `pr`, no time bound |
| `fetch_pr_within` | Merge | `pr`, with a time bound |
| `read_pr` | Merge | `pr`, then yard's rule `PrRead::judge` |
| `post_status` | Keep | `post_verdict`, `yard/review` |
| `set_pr_body` | Keep | `edit_pr` |
| `set_pr_title` | Merge | `edit_pr` |
| `mark_ready` | Keep | `mark_ready` |
| `merge` | Keep | `merge_pr` |
| `merge_unless_lost` | Merge | `merge_pr`, which always takes the watch |
| `post_resolution` | Merge | `write_comment`, mode `Once` |
| `close_issue` | Merge | `edit_issue`, state closed with its reason |
| `close_pr` | Keep | `close_pr` |
| `rerun_failed` | Merge | Yard's rule over `runs`, `jobs` and `job_log`, then `rerun` |
| `past_reruns` | Merge | Yard's rule over `runs`, `jobs` and `job_log` |
| `failed_runs` | Merge | Yard's rule over `runs` |
| `rerun_failed_jobs` | Merge | `rerun`, failed jobs |
| `failed_logs` | Optional | `job_log`; yard's rule picks the failed jobs to read |
| `base_ci` | Merge | Yard's rule over `checks` and `runs` of base's head |
| `open_issues` | Optional | `issues`, open |
| `closed_issues` | Merge | `issues`, closed |
| `issue_comments` | Keep | `comments`, one thread |
| `repo_comments` | Merge | `comments`, many threads |
| `issue_state` | Merge | `issue` |
| `issue_labels` | Merge | `issue` |
| `reopen_issue` | Merge | `edit_issue`, state open |
| `base_runs_since` | Merge | `runs`, finished on base since a time; yard counts the commits |
| `issues_since` | Merge | `issues`, since a cursor |
| `own_login` | Keep | `own_login` |
| `polled_issue` | Optional | `issue` |
| `create_issue` | Optional | `create_issue` |
| `write_issue` | Optional | `edit_issue` |
| `set_milestones_closed` | Optional | `set_milestones_closed` |
| `upsert_comment` | Keep | `write_comment`, mode `Keep` |
| `add_label` | Merge | `edit_issue` |
| `remove_label` | Merge | `edit_issue` |
| `base_failed` | Merge | Yard's rule, as `base_ci` |
| `merged_pr` | Keep | `merged_pr` |
| `base_head` | Keep | `base_head` |
| `allows_auto_merge` | Keep | `merges_itself`, which answers for any host |
| `pending_runs` | Keep | `checks`; yard keeps the pending ones |
| `workflow_runs` | Merge | `runs`, a named pipeline on a branch |
| `active_runs` | Merge | `runs`, unfinished; yard works out each pipeline's median time |
| `cancel_run` | Optional | `cancel`, whose answer replaces a matched error text |
| `rerun_run` | Optional | `rerun`, the whole run |
| `base_commits` | Keep | `commits_on_base`, the newest `n` |
| `base_commits_from` | Merge | `commits_on_base`, after a commit |
| `commit_ci` | Merge | Yard's rule over `runs` of a named pipeline. The pipeline's name, `yard` in the adapter today, comes from the caller |
| `commit_main_state` | Merge | Yard's rule over `checks` and `runs` |
| `commit_passed` | Merge | Yard's rule over `checks` and `runs` |
| `commit_failed` | Merge | Yard's rule over `checks` and `runs` |
| `commit_runs` | Keep | `runs`, of a commit |
| `open_prs` | Keep | `open_prs` |
| `run_artifact` | Optional | `job_artifact`, which names the job too |
| `post_ci_status` | Merge | `post_verdict`, `yard/ci` |
| `run_jobs` | Keep | `jobs` |
| `set_ticket` | Keep | `set_ticket` |
| `held_tokens` | Inside | The adapter hands its live tokens to the redactor as a `HeldSecrets` source when it is built |

Reading main keeps its rule: main is red only once every push run on that commit has finished, and a head with no push run is neither green nor red (order.md section 4).
`runs` must therefore show a run from the moment it is queued.
A repo whose main is checked only by an outside service has checks and no runs, so main never reads red there.
That is so today too, and this design does not change it.

## 3. The types

| Today | Becomes | What callers read from it |
|---|---|---|
| `RunAttempt { run, attempt }` | `RunRef`, the same two fields | It is a key. Events, `ci_verdict`'s record and the release cache store it, so its JSON does not change |
| `WorkflowRun` | `Run` | The release hold sorts by `created_at` and id, matches `branch` and what triggered it, asks whether it finished and how, and links to `url` |
| `CommitRun` | `Run` | `ci_verdict` matches the pipeline's name, takes only push runs, and asks whether each finished and how |
| `ActiveRun` | `Run`, and yard's own median | Cancelling reads the run, its `branch`, when it started, and its pipeline's median time |
| `RunJob` | `Job { id, name, try_no, outcome, seconds }` | The name, matched whole or by prefix; the outcome; the seconds, for runner time. `try_no` is the host's number for this try: yard passes it back to `job_log` and reads nothing from it |
| `Check` | Unchanged but for `outcome` | Name, state, the run it came from, whether it is still queued, its platform |
| `FailedLog` | Unchanged; built by yard | Run, pipeline, job and text |

```rust
pub struct Run {
    pub at: RunRef,                      // id and attempt
    pub pipeline: String,                // the workflow's name, or the pipeline's
    pub trigger: Trigger,                // Push, PullRequest, Schedule, Person, Other
    pub trigger_word: String,            // the host's own word for it
    pub branch: String,
    pub commit: CommitSha,
    pub outcome: Option<Outcome>,        // None: not finished
    pub created_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
    pub url: String,
}

pub enum Outcome {
    Passed, Failed, TimedOut, DidNotStart, Cancelled, Skipped,
    Unknown,                             // a first try whose result the host does not keep
    Other(String),                       // the host's own word
}
```

`outcome` replaces a status and a conclusion read as strings.
How yard reads each value is its own rule and stays as it is:

| Reader | Red | Passed over |
|---|---|---|
| The release hold | `Failed`, `TimedOut`, `DidNotStart` | `Cancelled`, `Skipped`, `Other` |
| `ci_verdict` | All but `Passed` and `Skipped` | `Cancelled`: undecided |

Both readers take newest tries only, so neither meets `Unknown`.

`trigger_word` is there because `release_hold.events` holds the host's own words in a repo's settings.
Those settings keep working unchanged.

Other types keep their names: `OpenPr`, `PrSnapshot`, `PrState`, `CheckState`, `PrWait`, `PrRead`, `MergeMethod`, `Squash`, `Issue`, `IssueComment`, `NewIssue`.
`BaseCi`, `CommitCi`, `Rerun`, `Reruns` and `FailedRuns` become answers of yard's rules and move to `judge.rs`.

Three rules:

- **Draft is a flag, never part of a title.**
  GitLab and Forgejo mark a draft with a prefix on the title.
  The adapter adds and removes it, and yard never sees it.
- **A close reason and who closed an issue are optional facts.**
  Where a host does not give one, yard records nothing for it.
- **The merge's answer is the commit on base that carries the change.**
  On a host that adds a merge commit on top of a squash, it is that merge commit.

Reading test names out of a log (`failed_tests`, `TestPatterns` and the rest) has nothing to do with a code host.
It leaves the port for `yard/src/failed_tests.rs`.
The one GitHub part, stripping the timestamp each line starts with, moves into the adapter's `job_log`.

## 4. What a host may lack

`offers()` answers this without a request.
Yard reads it when the config loads, for `yard doctor`, and before an optional call.

| Lacking | What yard does |
|---|---|
| Issues | The issue sync does not run for the repo, `yard import` and `yard export` refuse it, and a ticket has no issue link. Tickets live in yard's store, so nothing else changes. A PR's comments are not issues: they are required |
| A merge block: a rule on the host that stops others from merging without `yard/review` | Yard's own merges are as safe as before, since its guard is its merge step. What is lost is the fence against a person or another tool merging by hand. `yard doctor` warns, and that host's install guide says so. What the person is told on GitHub: repo-add.md section 6 |
| A rerun of only the failed jobs | Yard reruns the whole run. It costs more runner time and decides the same way |
| The result of a job's earlier try | For a job that ran again, yard reads its first try's log and takes only the tests the log names. It does not name the job itself (`job:<workflow>/<job>`), since that try may have passed, so a log that names none sights no flake. A rerun yard asks of a run of which nothing has run again loses nothing: yard reads the failed jobs before it asks, while their first try is the newest |
| Any rerun | Yard goes straight to its CI fix round, as with `rerun_failed_checks = false`. A flaky test is then found only by the local check |
| Cancelling a run | A red main's fix waits for a runner like any other. `fix_cancel_after_secs` has no effect |
| Log download | The failure is known by its job's name only. The CI fix round's brief names the failed jobs and links to them, and no flake is recorded from CI |
| Files a job uploads | `ci_verdict` needs them, so a repo that sets it is refused at config load |
| Short-lived tokens for one repo | The adapter takes configured tokens, one of them read-only. Without a read-only one the config is refused: a review lane must not hold a token that can push |
| CI | That is a fact about a repo and not the host: below |

### Merges that are not yard's

Two things keep a merge yard did not make off base, and they are answered apart.
The merge block above stops another account from merging at all, and lacking one only warns.
`merges_itself` asks about merges put off until later:

| Answer | When | Yard then |
|---|---|---|
| `OnItsOwn { through }` | A setting of the repo lets the host merge or queue a merge later: GitHub's auto-merge is allowed, or GitLab's merge trains are on | Refuses: `yard doctor` fails and `yard review trust-on` is refused, as for auto-merge today. The repo can turn the setting off and keep people's merges |
| `ArmedByAPerson { who }` | No such setting is on, but an account besides yard's may merge into base, and the host always lets such an account set its merge to run once checks pass (GitLab, Forgejo) | `yard doctor` warns, and nothing is refused. It is a person's merge, as a merge by hand is (identities.md, "The fence around `trust-on`"). Letting only yard's account merge into base ends the warning |
| `No` | Neither. GitHub with auto-merge off answers this, whoever may merge by hand | Nothing |

### A repo with no CI

A repo says it has no CI with one key (D-1778-1).
The CI wait, merge and config refusals are built; bug proof is separate and not built.

| Key, under `[repos."<owner>/<name>"]` | Default | Meaning |
|---|---|---|
| `no_ci` | `false` | `true`: this repo has no CI, and an empty check list is enough |

- **Unset, nothing changes.**
  An empty list past `ci_start_minutes` parks `ci_missing`, and green needs at least one check (repos.md section 4).
  Yard never works out from an empty list that a repo has no CI: an outage, a path filter and a conflicting PR all look the same (parks.md section 2).
- **Set, an empty list at the pushed head passes** the CI wait and the merge step at once.
  Yard's own check, the reviews, and the head and claim guards of section 1 all still apply.
- **Checks that do appear are judged as usual.**
  A failed one is a failure and a pending one is waited for.
- **It is refused at config load** together with a `required_checks` or `added_checks` that is not empty, or with `ci_verdict`: each says the repo has CI.
- **It is refused at config load on the repo `[service] own_repo` names** (D-1994-1): "`no_ci` on <repo>: yard deploys itself from it, and picks a commit by its finished CI run".
  `yard deploy pick` takes only a commit whose push run passed (worker.md section 9a), and there is no second meaning of green.
  With `own_repo` unset the load does not refuse, even when the one repo served stands in for it: `deploy pick` then finds no green commit and refuses, as today.
- **It is allowed on the `[tools]` repo.**
  The tools follow each merge there and no pipeline is read (worker.md section 9).
- **On main**, an empty list is neither green nor red, as today, so it holds no merge.
- **A conflicting PR** also has an empty list.
  The host still refuses to merge it, and yard takes it to the merge of main, as today.

The host's part is only to report the checks it sees.
"None" is an ordinary answer and not an error, and no adapter decides whether none is enough.

`no_ci` is not the park reason `no_ci_job`, which is about a bug no CI job would catch.
The planned proof for a bug in a repo with `no_ci` is a run by yard itself; that proof is not built (review-rounds.md section 2c, "In a repo with `no_ci`").

Turning it on or off needs the owner's yes, in either direction (repo-policy.md section 3).

## 5. Outside the trait

### Addresses and links

`HostAddresses` is a plain value: no network and no trait object, so the console, the git port and a worker can hold one.
It is built from the config, and with today's config it is GitHub's.
It gives:

- the page of a repo, a PR, an issue and a run, and the reverse: which repo and number a pasted link names;
- the clone address, the user name git sends with a token, and the address `yard credential` answers for;
- the paths that hold CI definitions: `.github/workflows` on GitHub;
- the host's name, used in conditions and errors: `github`.

| Where the address is fixed today | Becomes |
|---|---|
| `ports/git/live.rs`, `live/bundle.rs`, `live/plumbing.rs`, `live/port.rs` | `LiveGit` takes a `HostAddresses`; GitHub's when none is given |
| `ports/job_runner/live/runner.rs`, `worker/config.rs`, `worker/runner.rs`, `cli/credentials.rs` | The credential helper and the clone address come from it. A `worker.toml` with no `remote` still clones from GitHub |
| `service/console/{refs,tickets}.rs`, `service/console/topics/show.rs` | Links are built and recognised through it |
| `sync.rs`, `import.rs`, `conductor/describe.rs` | The same, in issue and PR text |
| `config/repo.rs`, `store/overrides.rs`, `conductor/workflow_edit.rs`, `conductor/drive/filing.rs`, `ports/git/live/{plumbing,port}.rs` | `.github/workflows` comes from it |
| `app/src/ui/links.rs`, `app/src/ui/ticket.rs` | `GET /api/nav` gives each repo's link shapes, and the app builds links from them. An app that finds none uses GitHub's, so app and service can update in either order |

The app's `Cargo.toml` and its Rune scripts name the address of a dependency, which is not the code host and stays.

### Credentials for git

`yard credential` already has a neutral name and answers git for one address.
That address comes from `HostAddresses`.
The token comes from `host_token`: `Read` for a review lane, `Write` for a push, `WriteCi` for a push that changes CI definitions, which today only a grant gives.
identities.md section 5 owns who may ask for which; none of them can write a commit status or a check result.

### Config

| Key | Fate |
|---|---|
| `[github]`, with its App ids, keys, `api` and `issue_poll_secs` | Stays, as the GitHub adapter's own section. A second host adds a section of its own beside it |
| A repo's `code_host` key | Comes with a second host, and absent means GitHub. Not built in 1.0: with one host it could hold one value |
| `limits.github_timeout_secs` | Stays. It is meant as the GitHub adapter's time limit for one request (not read yet: a constant of 30 s is in force), and stored overrides name it |
| The alert conditions `github` and `github:<repo>` | Stay. A condition is named after the adapter, so a second host raises its own |
| `release_hold.events` | Stays, in the host's own words |

No config file needs an edit, and none is rewritten.

### Command line

| Word | Fate |
|---|---|
| `yard gh-token` | Becomes `yard host-token`. The old word stays for good: installed scripts and older lanes use it |
| `--github-issue` | Becomes `--issue`. The old word stays |
| `yard import github`, `yard export github` | Stay. They name the host to read from or write to |
| `yard credential` | Stays |
| `yard doctor`'s section on App permissions | Stays, as the GitHub adapter's own check |

### The store

Nothing in the store is renamed, and there is no migration.
A rename would change old rows or leave two names to read, and would buy only a nicer word.

| Stored name | Fate |
|---|---|
| `tickets.github_issue`, its index and its JSON key | Stay. They hold the issue's number on the ticket's host |
| `github_calls` and `[store] github_call_days` | Stay, as the GitHub adapter's record of its requests |
| Events: `pr.*`, `merge.*`, `ci.*`, `issue.reopened`, `main.hold_passed`, `after_merge.issue_closed` | Stay. They are already neutral, and their `{ run, attempt }` is `RunRef` |
| Park reasons `merge_workflow`, `workflow_edit`, `ci_missing`; the outcome `github_error` | Stay |
| An imported author, `github:<login>` | Stays. The prefix is the adapter's name |

## 6. Paper check

Each kept operation against the public API documentation of GitLab and Forgejo.
This was read and not run: no call was made to either.
Forgejo links open its API reference at that operation.

| Operation | GitLab | Forgejo |
|---|---|---|
| `open_pr` | [create](https://docs.gitlab.com/api/merge_requests/#create-a-merge-request); the title and body of an open one by [update](https://docs.gitlab.com/api/merge_requests/#update-a-merge-request) | [create](https://codeberg.org/api/swagger#/repository/repoCreatePullRequest), refused when one is open; then [edit](https://codeberg.org/api/swagger#/repository/repoEditPullRequest) |
| `find_pr` | [list](https://docs.gitlab.com/api/merge_requests/#list-project-merge-requests) by `source_branch` | [list](https://codeberg.org/api/swagger#/repository/repoListPullRequests), matched on the head branch |
| `pr` | [retrieve](https://docs.gitlab.com/api/merge_requests/#retrieve-a-merge-request) for the head, state, `detailed_merge_status` and commits behind; checks as below | [get](https://codeberg.org/api/swagger#/repository/repoGetPullRequest) for the head, state, draft and `mergeable`; commits behind by [compare](https://codeberg.org/api/swagger#/repository/repoCompareDiff) |
| `open_prs` | [list](https://docs.gitlab.com/api/merge_requests/#list-project-merge-requests) by state and target branch | [list](https://codeberg.org/api/swagger#/repository/repoListPullRequests) by state and base |
| `edit_pr` | [update](https://docs.gitlab.com/api/merge_requests/#update-a-merge-request) | [edit](https://codeberg.org/api/swagger#/repository/repoEditPullRequest) |
| `mark_ready` | [update](https://docs.gitlab.com/api/merge_requests/#update-a-merge-request) the title without its [`Draft:`](https://docs.gitlab.com/user/project/merge_requests/drafts/) prefix | [edit](https://codeberg.org/api/swagger#/repository/repoEditPullRequest) the title without its [`WIP:`](https://forgejo.org/docs/latest/admin/config-cheat-sheet/) prefix |
| `merge_pr` | [merge](https://docs.gitlab.com/api/merge_requests/#merge-a-merge-request) with `sha`: 409 when the head differs. `auto_merge` is never sent | [merge](https://codeberg.org/api/swagger#/repository/repoMergePullRequest) with `head_commit_id`. `merge_when_checks_succeed` and `force_merge` are never sent |
| `close_pr` | [note](https://docs.gitlab.com/api/notes/#create-a-merge-request-note), then [update](https://docs.gitlab.com/api/merge_requests/#update-a-merge-request) with `state_event` | [comment](https://codeberg.org/api/swagger#/issue/issueCreateComment), then [edit](https://codeberg.org/api/swagger#/repository/repoEditPullRequest) the state |
| `merged_pr` | [merge requests of a commit](https://docs.gitlab.com/api/commits/#list-merge-requests-associated-with-a-commit) | [pull request of a commit](https://codeberg.org/api/swagger#/repository/repoGetCommitPullRequest) |
| `base_head` | [branch](https://docs.gitlab.com/api/branches/#retrieve-a-repository-branch) | [branch](https://codeberg.org/api/swagger#/repository/repoGetBranch) |
| `commits_on_base` | [list](https://docs.gitlab.com/api/commits/#list-repository-commits); after a commit, [compare](https://docs.gitlab.com/api/repositories/#compare-branches-tags-or-commits) | [list](https://codeberg.org/api/swagger#/repository/repoGetAllCommits); after a commit, [compare](https://codeberg.org/api/swagger#/repository/repoCompareDiff) |
| `merges_itself` | `OnItsOwn` from [the project](https://docs.gitlab.com/api/projects/#retrieve-a-project) (`merge_trains_enabled`). A switch against a person's auto-merge: no equivalent, so `ArmedByAPerson` from [protected branches](https://docs.gitlab.com/api/protected_branches/#list-protected-branches) (who may merge) | A switch against a person's scheduled merge: no equivalent, so `ArmedByAPerson` from [branch protection](https://codeberg.org/api/swagger#/repository/repoListBranchProtection) (who may merge), and never `OnItsOwn` |
| `checks` | [statuses of a commit](https://docs.gitlab.com/api/commits/#list-commit-statuses) | [combined status](https://codeberg.org/api/swagger#/repository/repoGetCombinedStatusByRef); runs waiting to start by [list runs](https://codeberg.org/api/swagger#/repository/ListActionRuns) |
| `post_verdict` | [set a status](https://docs.gitlab.com/api/commits/#set-commit-pipeline-status) | [create a status](https://codeberg.org/api/swagger#/repository/repoCreateStatus) |
| `runs` | [list pipelines](https://docs.gitlab.com/api/pipelines/#list-project-pipelines) by commit, ref, name, status or time | [list runs](https://codeberg.org/api/swagger#/repository/ListActionRuns) by commit, ref, workflow or status; by time, yard's adapter filters |
| `jobs` | [jobs of a pipeline](https://docs.gitlab.com/api/jobs/#list-all-jobs-by-pipeline); `include_retried` gives the earlier tries and their results. The attempt number: no equivalent, counted from the replaced jobs | [jobs of a run](https://codeberg.org/api/swagger#/repository/ListActionRunJobs), each with its own try number. A run's attempt number: no equivalent, counted from those. The result of an earlier try: no equivalent |
| `rerun` | [retry failed jobs](https://docs.gitlab.com/api/pipelines/#retry-jobs-in-a-pipeline); the whole of a finished run is [a new pipeline](https://docs.gitlab.com/api/pipelines/#create-a-new-pipeline) | [whole run](https://codeberg.org/api/swagger#/repository/RerunActionRun). Failed jobs in one call: no equivalent, so the whole run is rerun. A call [for each job](https://codeberg.org/api/swagger#/repository/repoRerunActionJob) could stop half way, leaving a run past its recorded attempt with failed jobs never rerun |
| `cancel` | [cancel](https://docs.gitlab.com/api/pipelines/#cancel-all-jobs-for-a-pipeline), which answers yes whatever the state | [cancel](https://codeberg.org/api/swagger#/repository/CancelActionRun), which answers yes whatever the state |
| `job_log` | [log](https://docs.gitlab.com/api/jobs/#retrieve-a-log-file-for-a-job) | [logs](https://codeberg.org/api/swagger#/repository/repoGetActionJobLogs), by attempt |
| `job_artifact` | [files of a job](https://docs.gitlab.com/api/job_artifacts/#download-job-artifacts-by-job-id). By name: no equivalent | [list by name](https://codeberg.org/api/swagger#/repository/ListActionRunArtifacts), then [download](https://codeberg.org/api/swagger#/repository/DownloadActionArtifact) |
| `comments` | [on a merge request](https://docs.gitlab.com/api/notes/#list-all-merge-request-notes) or [an issue](https://docs.gitlab.com/api/notes/#list-all-issue-notes). A whole repo's: no equivalent, so one thread at a time | [of a thread](https://codeberg.org/api/swagger#/issue/issueGetComments) or [of the repo](https://codeberg.org/api/swagger#/issue/issueGetRepoComments) |
| `write_comment` | Create or update, on [a merge request](https://docs.gitlab.com/api/notes/#create-a-merge-request-note) or [an issue](https://docs.gitlab.com/api/notes/#create-an-issue-note) | [create](https://codeberg.org/api/swagger#/issue/issueCreateComment) or [edit](https://codeberg.org/api/swagger#/issue/issueEditComment) |
| `issues` | [list](https://docs.gitlab.com/api/issues/#list-all-project-issues) by state and `updated_after` | [list](https://codeberg.org/api/swagger#/issue/issueListIssues) by state and `since` |
| `issue` | [retrieve](https://docs.gitlab.com/api/issues/#retrieve-a-project-issue) | [get](https://codeberg.org/api/swagger#/issue/issueGetIssue). Who closed it: no equivalent |
| `create_issue` | [create](https://docs.gitlab.com/api/issues/#create-an-issue) | [create](https://codeberg.org/api/swagger#/issue/issueCreateIssue) |
| `edit_issue` | [update](https://docs.gitlab.com/api/issues/#update-an-issue), labels included. A close reason: no equivalent | [edit](https://codeberg.org/api/swagger#/issue/issueEditIssue), [add labels](https://codeberg.org/api/swagger#/issue/issueAddLabel), [remove one](https://codeberg.org/api/swagger#/issue/issueRemoveLabel). A close reason: no equivalent |
| `set_milestones_closed` | [update](https://docs.gitlab.com/api/milestones/) with `state_event` | [edit](https://codeberg.org/api/swagger#/issue/issueEditMilestone) with `state` |
| `own_login` | [current user](https://docs.gitlab.com/api/users/#retrieve-the-current-user) | [current user](https://codeberg.org/api/swagger#/user/userGetCurrent) |
| `set_ticket` | No equivalent, and none needed: nothing is sent | No equivalent, and none needed: nothing is sent |
| `host_token` | [project access token](https://docs.gitlab.com/api/project_access_tokens/#create-a-project-access-token): one repo, expires by the day | [access token](https://codeberg.org/api/swagger#/user/userCreateToken): limited to repos, no expiry, made with the user's own sign-in |
| `offers` | No equivalent, and none needed: the adapter knows | No equivalent, and none needed: the adapter knows |
| `addresses` | No equivalent, and none needed: built from the config | No equivalent, and none needed: built from the config |

The merge block that section 4 calls optional: GitLab has [protected branches](https://docs.gitlab.com/api/protected_branches/#list-protected-branches), and Forgejo has [branch protection](https://codeberg.org/api/swagger#/repository/repoListBranchProtection) with required status names.

### What it changed

| Row | Only fitted GitHub | Now |
|---|---|---|
| `merge_pr` | A host merges at once | Stated as a requirement. With merge trains on, GitLab puts the merge in a queue, so such a repo is refused through `merges_itself` |
| `merges_itself` | One switch on the repo forbids merging later | Three answers (section 4). GitLab and Forgejo cannot forbid a person's scheduled merge, so that warns and only a setting that can be turned off is refused |
| `jobs`, `job_log` | A run has an attempt number, and every earlier attempt reads back whole | A contract on the attempt (section 1), which the adapter may work out. Only the first and newest tries are read, and a first try's result may be unknown |
| `rerun` | One call reruns the failed jobs of a run, in place | It answers the run that will carry the rerun. GitLab reruns a whole finished pipeline as a new one; Forgejo has no one call for the failed jobs, so it reruns the whole run |
| `cancel` | An answer means it stopped | `Unconfirmed` is an answer. Both hosts say yes whatever the run's state |
| `job_artifact` | An artifact belongs to a run | It names the job as well: GitLab keeps files by job. `ci_test_jobs` already gives both names |
| `comments`, `write_comment` | A PR and an issue share one number | A thread says which it is. On GitLab, PR 7 and issue 7 are different things |
| `edit_issue`, `issue` | An issue closes with a reason, by someone | Optional facts |
| `mark_ready` | Draft is a flag on the host | The adapter owns the title's prefix |
| `host_token` | A token for an hour, for one repo | Expiry is optional, and configured tokens will do (section 4) |

## 7. The order of the work

Rename, move the neutral text code out, expand, migrate in batches, contract.
The tree is green after each step and each batch.
Step 1 is built; the rename beyond it comes later.
Steps 2, 3 and 5 run alone, in this order; the batches of step 4 run at the same time.

| Step | What | Files |
|---|---|---|
| 1. Rename | **Built.** The widest names: the field `github` on the structs many files share becomes `code_host`, and `FakeGitHub` becomes `FakeCodeHost`. Nothing else. It cannot be split, because files of most batches use each field | 113 |
| 2. Text code | **Not built.** Test-name parsing moves to `src/failed_tests.rs`, and the text redactor (`Redactor`, `Known`) to `src/redact.rs`. The old paths re-export them | 10 |
| 3. Expand (t-1779) | **Not built.** `ports/code_host/` is added, with the trait, the types, yard's rules, `HostAddresses`, the fake and the redacting wrapper. The GitHub adapter implements the new methods beside the old. No caller changes | 18 |
| 4. Migrate | **Not built.** Ten batches. Each moves every use in its files | 202 |
| 5. Contract | **Not built.** The old methods, names and re-exports are deleted | 16 |

Step 1 landed as t-1834.
The remaining steps are deferred.

### What holds between the steps

- **One trait, not two.**
  During step 4 `CodeHost` holds the new methods and the old ones, and `ports/github/mod.rs` re-exports it as `GitHub`.
  A batch can then pass its `&dyn GitHub` to a file another batch has already moved.
- **One type under two names.**
  The old names of shared types are aliases or re-exports of the new ones, such as `pub use RunRef as RunAttempt`.
  Types whose shape changes, `Run` and `Job`, are new, and only new methods return them.
- **A batch may not change a signature that another batch's file uses.**
  Where one must change, step 3 has already supplied the conversion or a second function.
  For example, the store takes `impl Into<HeldSecrets>`, and step 3 supplies that conversion from today's token cache.
  Test helpers such as `tests/end_to_end/world.rs` count as shared.
- **The old methods keep their own bodies until step 5.**
  A file no batch has reached yet behaves exactly as before.
- **No test's expectation changes** in steps 1 to 3.
  In a batch, a test changes only in what it calls.
- `service/hold.rs` is in no batch.
  It implements the trait, so it changes in steps 1, 3 and 5 only.
  It is the one of the 95 files that use the port today without a batch.

A batch is done when none of its files names `ports::github`, `dyn GitHub` or a fixed `github.com`, but for the tests that check GitHub's own addresses and the one place that builds the GitHub adapter.
Step 5 starts when all ten have merged.
It begins by running `git grep -lE 'ports::github|dyn GitHub' origin/main -- yard/src` again, and moves any file added since this was written.

Docs move with the code: the `console` batch changes console-api.md for `/api/nav`, the `cli` batch changes `deploy/INSTALL.md`, identities.md and the briefs that name `yard gh-token`, and step 5 changes contracts.md.
No other batch edits those files.

### The batches

| Batch | Moves | Files |
|---|---|---|
| `pull-requests` | The steps from opening a PR to its merge, and their tests | 43 |
| `checks` | The CI wait, reruns, `ci_verdict`, cancelled runs and the CI fix, and their tests | 42 |
| `dispatcher-service` | The dispatcher, reads of main, deploys, `yardd` itself, and their tests | 44 |
| `issues` | The issue sync, import and export | 7 |
| `store-config` | Config checks and the store | 11 |
| `cli` | The command line, `yard doctor`, the one place that builds the adapter | 14 |
| `git-workers` | Git, the job runner and `yard worker`: tokens and clone addresses | 15 |
| `console` | The console's links and `/api/nav` | 11 |
| `adapter-tests` | The GitHub adapter's own tests, moved to the new methods | 10 |
| `app` | The app's links | 5 |

No file is in two batches.
Every other caller that step 1 touches uses only the renamed field or fake, and needs no batch.

## 8. The files

Paths are under `yard/`, except the `app` batch's, which are from the repo's root.
The lists were taken at `cae4c95de964`.
Code merged since may add a file: put it in the batch that holds its neighbours, and never in two.

### Step 1, rename: 113 files

`FakeCodeHost` stays in `ports/github/fake.rs` until step 3.

- `src/`: `cli.rs`, `import.rs`
- `src/cli/doctor/`: `tests.rs`
- `src/cli/`: `live.rs`, `tests.rs`, `tickets.rs`
- `src/cli/tests/`: `board.rs`, `commands.rs`, `commitment_waits.rs`, `decisions.rs`, `parks.rs`, `red_main_verify.rs`, `tickets.rs`
- `src/conductor/`: `drive.rs`
- `src/conductor/drive/`: `checks.rs`, `ci_excepted.rs`, `ci_fix.rs`, `ci_repeat.rs`, `ci_verdict.rs`, `close.rs`, `conditions.rs`, `dispatch.rs`, `fix_cancel.rs`, `fix_ci.rs`, `host_checks.rs`, `merge_readback.rs`, `merging.rs`, `notes.rs`, `pr.rs`, `repair.rs`, `steps.rs`, `wait_ci.rs`
- `src/dispatcher/tests/`: `main_fix.rs`, `main_read.rs`, `main_waits.rs`, `open_prs.rs`
- `src/export/`: `tests.rs`
- `src/ports/github/`: `fake.rs`, `mod.rs`, `redact.rs`
- `src/service/console/tests/`: `writes.rs`
- `src/service/`: `daemon.rs`, `hold.rs`, `live_lanes.rs`, `pass.rs`, `reload.rs`
- `src/service/deploy_pick/`: `tests.rs`
- `src/service/server/`: `commands.rs`, `deploy_start_tests.rs`, `own_stop_tests.rs`, `tests.rs`
- `src/sync/`: `close_issue_tests.rs`, `tests.rs`
- `src/sync/tests/`: `after_import.rs`
- `src/worker/`: `tests.rs`
- `src/worker/tests/`: `drops.rs`, `lane_runs.rs`, `restarts.rs`
- `tests/`: `descriptions.rs`, `end_to_end.rs`, `job_lease.rs`, `job_stop.rs`, `service.rs`, `tools_gone.rs`
- `tests/end_to_end/`: `adoption_and_notes.rs`, `already_on_main.rs`, `cache_suspect.rs`, `check_failures.rs`, `ci_ended.rs`, `ci_fix.rs`, `ci_mac.rs`, `ci_merge_save.rs`, `ci_verdict.rs`, `ci_wait.rs`, `close_and_reruns.rs`, `close_issue.rs`, `fix_cancel.rs`, `fix_ci.rs`, `flake_policy.rs`, `hand_verdicts.rs`, `host_checks.rs`, `job_retries.rs`, `merge_conflicts.rs`, `merge_follow_ups.rs`, `merge_lock.rs`, `merge_overlap.rs`, `merge_repairs.rs`, `models_and_titles.rs`, `nodes_and_second_review.rs`, `receipts.rs`, `red_main.rs`, `review_first.rs`, `review_notes.rs`, `rewritten.rs`, `ruled_parks.rs`, `saved_work.rs`, `verify_and_close.rs`, `world.rs`
- `tests/job_end/`: `build_end.rs`, `diagnosis.rs`, `fix_end.rs`, `reviewers.rs`, `session_refusals.rs`, `world.rs`
- `tests/restarts/`: `deploy.rs`, `pass.rs`, `passes.rs`
- `tests/service/`: `lane_tokens.rs`, `main_hold.rs`, `merge_method.rs`, `release_hold.rs`, `review_files.rs`, `unplaced.rs`

### Step 2, text code: 10 files

`src/failed_tests.rs` and `src/redact.rs` are new.

- `src/`: `failed_tests.rs`, `lib.rs`, `redact.rs`
- `src/ports/github/`: `fake.rs`, `mod.rs`, `redact.rs`
- `src/ports/github/live/`: `reads.rs`, `tests.rs`
- `src/ports/github/live/tests/`: `reruns.rs`, `tokens.rs`

### Step 3, expand: 18 files

The five under `ports/code_host/` are new.
The fake and the redacting wrapper move there, and their old paths re-export them.

- `src/ports/code_host/`: `addresses.rs`, `fake.rs`, `judge.rs`, `mod.rs`, `redact.rs`
- `src/ports/github/`: `fake.rs`, `live.rs`, `mod.rs`, `redact.rs`
- `src/ports/github/live/`: `artifact.rs`, `fix_runs.rs`, `main_read.rs`, `port.rs`, `reads.rs`, `request.rs`, `wire.rs`
- `src/ports/`: `mod.rs`
- `src/service/`: `hold.rs`

### Step 4, batch `pull-requests`: 43 files

- `src/conductor/`: `adopt.rs`, `describe.rs`, `drive.rs`, `settings.rs`, `settings_tests.rs`, `step.rs`, `workflow_edit.rs`
- `src/conductor/drive/`: `close.rs`, `conditions.rs`, `dispatch.rs`, `filing.rs`, `forms.rs`, `merge_readback.rs`, `merging.rs`, `notes.rs`, `pr.rs`
- `tests/`: `commitment_time.rs`, `descriptions.rs`, `end_to_end.rs`, `job_lease.rs`, `job_stop.rs`, `tools_gone.rs`
- `tests/end_to_end/`: `adoption_and_notes.rs`, `already_on_main.rs`, `close_and_reruns.rs`, `job_retries.rs`, `merge_conflicts.rs`, `merge_follow_ups.rs`, `merge_lock.rs`, `merge_overlap.rs`, `merge_repairs.rs`, `models_and_titles.rs`, `receipts.rs`, `review_first.rs`, `review_notes.rs`, `rewritten.rs`, `saved_work.rs`, `verify_and_close.rs`, `world.rs`
- `tests/job_end/`: `fix_end.rs`, `reviewers.rs`, `session_refusals.rs`, `world.rs`

### Step 4, batch `checks`: 42 files

- `src/conductor/drive/`: `checks.rs`, `ci_ended.rs`, `ci_excepted.rs`, `ci_fix.rs`, `ci_repeat.rs`, `ci_verdict.rs`, `fix_cancel.rs`, `fix_ci.rs`, `main_green.rs`, `repair.rs`, `steps.rs`, `wait_ci.rs`
- `src/conductor/`: `event.rs`, `hand_verdict.rs`, `position.rs`, `verdict.rs`
- `src/conductor/position/`: `facts.rs`, `tests.rs`
- `src/conductor/position/tests/`: `ci_merge.rs`, `diagnose.rs`, `empty_surveyor.rs`, `fix_cancel.rs`, `fix_ci.rs`, `pipeline.rs`, `placed_fix.rs`, `rounds.rs`, `surveyor.rs`
- `tests/end_to_end/`: `cache_suspect.rs`, `check_failures.rs`, `ci_ended.rs`, `ci_fix.rs`, `ci_mac.rs`, `ci_merge_save.rs`, `ci_verdict.rs`, `ci_wait.rs`, `fix_cancel.rs`, `fix_ci.rs`, `flake_policy.rs`, `hand_verdicts.rs`, `host_checks.rs`, `red_main.rs`
- `tests/`: `position_fold.rs`

### Step 4, batch `dispatcher-service`: 44 files

- `src/`: `dispatcher.rs`, `sends.rs`
- `src/dispatcher/`: `main_fix.rs`, `main_read.rs`, `main_waits.rs`, `release.rs`, `watch.rs`
- `src/dispatcher/tests/`: `main_fix.rs`, `main_read.rs`, `main_red.rs`, `main_waits.rs`, `open_prs.rs`, `watch.rs`
- `src/dispatcher/waits/`: `tests.rs`
- `src/service/`: `daemon.rs`, `deploy_pick.rs`, `live_lanes.rs`, `mod.rs`, `pass.rs`, `reload.rs`, `server.rs`, `tools.rs`, `workers.rs`
- `src/service/deploy/`: `helpers.rs`
- `src/service/deploy_pick/`: `tests.rs`
- `src/service/server/`: `commands.rs`, `deploy_start_tests.rs`, `deploy_tests.rs`, `output_tests.rs`, `own_stop_tests.rs`, `post_edit_tests.rs`, `reserve_tests.rs`, `slot_host_tests.rs`, `status.rs`, `tests.rs`
- `tests/restarts/`: `deploy.rs`, `pass.rs`, `passes.rs`
- `tests/`: `service.rs`
- `tests/service/`: `lane_tokens.rs`, `main_hold.rs`, `merge_method.rs`, `release_hold.rs`, `remote_lane.rs`

### Step 4, batch `issues`: 7 files

- `src/`: `export.rs`, `import.rs`, `sync.rs`
- `src/export/`: `tests.rs`
- `src/sync/`: `close_issue_tests.rs`, `tests.rs`
- `src/sync/tests/`: `after_import.rs`

### Step 4, batch `store-config`: 11 files

- `src/config/`: `load.rs`, `repo.rs`, `tests.rs`
- `src/store/`: `conditions.rs`, `failure_groups.rs`, `handoffs.rs`, `mod.rs`, `overrides.rs`, `posts.rs`
- `src/store/posts/`: `rows.rs`, `tests.rs`

### Step 4, batch `cli`: 14 files

- `src/`: `base_branch.rs`, `cli.rs`
- `src/cli/`: `doctor.rs`, `live.rs`, `tests.rs`, `ticket_args.rs`, `tickets.rs`, `variant_args.rs`
- `src/cli/doctor/`: `tests.rs`
- `src/cli/tests/`: `commands.rs`, `commitment_waits.rs`, `parks.rs`, `red_main_verify.rs`, `tickets.rs`

### Step 4, batch `git-workers`: 15 files

- `src/cli/`: `credentials.rs`
- `src/ports/git/`: `live.rs`
- `src/ports/git/live/`: `bundle.rs`, `plumbing.rs`, `port.rs`
- `src/ports/git/live/tests/`: `credentials.rs`
- `src/ports/job_runner/`: `live.rs`
- `src/ports/job_runner/live/`: `runner.rs`
- `src/ports/job_runner/live/tests/`: `tokens.rs`
- `src/worker/`: `config.rs`, `runner.rs`, `tests.rs`
- `src/worker/tests/`: `connect.rs`, `drops.rs`, `review.rs`

### Step 4, batch `console`: 11 files

- `src/service/`: `console.rs`
- `src/service/console/`: `refs.rs`, `tests.rs`, `tickets.rs`
- `src/service/console/tests/`: `command.rs`, `refs.rs`, `tickets.rs`, `writes.rs`
- `src/service/console/topics/`: `nav.rs`, `show.rs`, `tests.rs`

### Step 4, batch `adapter-tests`: 10 files

- `src/ports/github/live/`: `tests.rs`
- `src/ports/github/live/tests/`: `import_comments.rs`, `issues.rs`, `limits.rs`, `main_read.rs`, `merges.rs`, `prs.rs`, `replay.rs`, `reruns.rs`, `tokens.rs`

### Step 4, batch `app`: 5 files

- `app/src/client/`: `nav.rs`
- `app/src/ui/`: `links.rs`, `ticket.rs`, `ticket_tests.rs`
- `app/src/ui/thread/`: `post_link_tests.rs`

### Step 5, contract: 16 files

`ports/github/fake.rs` and `ports/github/redact.rs`, by then only re-exports, are deleted.
`cli/live.rs` passes `HostAddresses` to the git port and the job runner.

- `src/cli/`: `live.rs`
- `src/ports/code_host/`: `fake.rs`, `judge.rs`, `mod.rs`, `redact.rs`
- `src/ports/github/`: `fake.rs`, `live.rs`, `mod.rs`, `redact.rs`
- `src/ports/github/live/`: `artifact.rs`, `fix_runs.rs`, `main_read.rs`, `port.rs`, `reads.rs`
- `src/ports/`: `mod.rs`
- `src/service/`: `hold.rs`

## 9. Open

The decided `no_ci` rules are in [section 4](#a-repo-with-no-ci) and [review-rounds.md section 2c](review-rounds.md#2c-a-bug-that-reproduces-only-where-the-local-check-does-not-run).

- UNVERIFIED: that a GitLab status posted by yard (`post_verdict`) shows as a pipeline of its own.
  If it does, that adapter must leave such pipelines out of `runs`, or yard would wait on itself.
- UNVERIFIED: that each of the three hosts compares the expected head when it performs the merge, not only when it takes the request.
  A late merge is harmless, and moving the head stops one, only if so (section 1).
- UNVERIFIED: that GitLab's count of replaced jobs gives a steady attempt number when two retries overlap.
- UNVERIFIED: that Forgejo raises a job's try number as soon as it takes a rerun, not only when a runner picks the job up, and that a rerun adds and removes no jobs.
  Its adapter's attempt number needs both.

## Where this shows elsewhere

| Where | Change |
|---|---|
| repos.md sections 2 and 4 | `no_ci` |
| contracts.md, the GitHub port | Becomes the code host port at step 5 |
| console-api.md, `/api/nav` | Each repo's link shapes, in the `console` batch |
| identities.md section 5 | `yard host-token` beside `yard gh-token`, in the `cli` batch |
| repo-policy.md, repo-add.md (t-1994) | Who may set `no_ci`; what a person with no merge block is told |
| release.md section 6 | The guide to adding a host, and the tests every adapter must pass |
| review-rounds.md section 2c; worker.md section 9a | A bug's proof with `no_ci`; `no_ci` refused on `own_repo` |
