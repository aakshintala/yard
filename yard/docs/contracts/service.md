## Service

- `yard repo look <owner/name> [--file <path>]` runs in `yardd`, reads GitHub with the two Apps and writes nothing but its rows in `github_calls`.
  `--json` gives the fields of `docs/design/repo-add.md` section 4; who may run it is in `docs/design/identities.md`, under every `enforce` value.
- Each host in `yard status` JSON and `GET /api/status` has `lane_cap_waiting`, the number of open `lane_cap` waits assigned to it, also shown as `waiting for a lane` in text.
  This agrees with System's host lane-wait count and is distinct from `lanes.waiting`, which counts held lanes with no running job (worker.md sections 6a and 6b).
  It also has `machine_waiting`, the tickets its rented machine keeps waiting, each `{ticket, reason, cause}` (worker.md section 6b).

- `yard status`, its JSON and `GET /api/status` include `github`, one entry per App (`agents`, `reviewer`) and owner account: `{app, account, allowance, routes}`.
  `account` is the part before `/` of the repo a call was for.
  An App has an entry for each account with a call in the last hour or a current allowance; an App with neither has one entry, with `account` null.
  `allowance` is `{remaining, limit, reset}` (reset in Unix seconds), from the account's newest complete installation-token `core` answer, or null once its reset has passed or before any such answer.
  `routes` lists that account's `{app, account, method, route, count, caller}` for the last hour, counted in SQL, largest first (ties by app, account, method, route, caller); retries count, `gh-token` handouts do not.
  Text names each App and account's current allowance and reset, or says no current allowance, followed by its route counts.
  `github_unrecorded` lists `{app, account, reset, unrecorded}`, one per App, account and reset window (order.md, "Steady GitHub request budget").
- Each dispatcher tick alerts every name of `[alerts] github` (default the chief) when an account's current installation `core` allowance has `remaining * 5 < limit`.
  This warning holds no tickets and changes no request cadence.
  `alert_once` persists one alert per App, account and window, and recipient, across restarts.
  The window uses the earliest logged row by id for that App and account with installation `core` authentication and a reset within 600 seconds of the current reset, not a rounded reset.
  The key holds the App, the account and that reset's date and time; the body holds the key, remaining and limit, the reset in the owner's zone and that account's three largest routes of the last hour.
  Other resources, App-signed calls, old null-header rows and rows with no account affect neither the allowance nor its warning.

- The lane cap counts a ticket from the time this host holds its claim, whether it is running or waiting (#20), but for one waiting at its merge on a merge hold or an overlapping ticket and one waiting on GitHub's checks without a lane.
  The first is a ticket with no job running and its work saved whose wait is `merge` with cause `merge_hold` or `overlap`: it gives its lane up whatever `ci_released` says and is otherwise counted as the second is; when the hold clears or the overlap ends, its row's cause becomes `hold_over` and it needs a free lane, ahead of the tickets not yet started (`docs/design/worker.md`, section 6a).
  That is a ticket with no job running whose wait is `ci` or `ci_queued`, while fewer than `[hosts.<name>] ci_released` other tickets of the host wait so (default half the lane cap in effect, rounded down; 0 lets none): it keeps its claim, worktree and host, `admit` does not count it for a lane, its repo's `lanes` or its repo's hold, and a pass of it that only reads GitHub counts for none in the lanes in use, though while it runs `admit` counts it against the lane cap and other repos' holds for new work, since it may yet go on.
  Its open `ticket_waits` row, with `holds_lane` false, is the only record of it, so a restart counts the same.
  Before the pass does anything else (a step, a fresh worktree, a host check), the conductor's `retake` hook ends the row under the admission lock, and the ticket counts again at once, over the caps and other repos' holds if need be; the hook never refuses.
  It counts for a sweep's repo throughout (`docs/design/worker.md` section 6a, "A ticket waiting on GitHub's checks").
  A held ticket stopped by a `parked` or `spend.stopped` record with no release after it takes no lane: it keeps its claim, so an unpark resumes it on the same host, but `admit` does not count it when it judges another ticket, for the lane cap or for a sweep's repo.
  A held ticket that was unparked needs a free lane and no sweep sharing its repo (or, for a sweep, no other lane there), as a ticket this host does not hold does, until a run of it starts, whatever else is recorded after the unpark; until then it is not counted either, so waiting tickets do not block one another.
  A ticket that has a placement and is not parked is tried before any ticket not yet placed, within its effective priority, whether its claim is live or lapsed, so it takes the next lane that frees; among such tickets the one that has waited longest goes first, by the time of its last unpark, or of its placement when it was never parked.
  Within one effective priority a red main's `fixes_main` ticket goes first, then placed tickets, then the unplaced; an unplaced urgent ticket still goes ahead of a placed normal one (`docs/design/worker.md` section 6a).
  A second cap, the job cap, counts model jobs running at once on the host; a check takes a build slot and no job slot, and a role's activation takes neither.
  It is set by `[hosts.<name>] jobs`, the worker's `capacity.jobs` and `yard caps --host <h> --jobs <n>`: the cap in effect is the lower of the role's (the one `yard caps` set, else `jobs`, else the lane cap in effect) and the host's ceiling (`capacity.jobs`, else `capacity.lanes`; in process, `jobs`, else `lanes`).
  The review worker counts its jobs under its own `capacity.jobs`, and with none has no job cap.
  A job that finds the cap full ends its pass as `Wait::Held` on `yardd` and keeps its lane; a free job slot goes by effective priority, then the earlier claim.
  While main is red one `fixes_main` ticket per repo may start a job over a role's cap, under the ceiling.
  After a restart the running and pending jobs a host reports hold their slots before any is admitted.
  `yard status` counts every park on a line `parked: <n>` (`parked: none` when there are none), lists the parked tickets this host holds on a line `parked, claim kept here: <ids>`, left out when there are none, and lists those in its JSON as `parked`.
  It prints the lanes in use, as the lane cap counts them, on a line `lanes: <n> of <cap>`, the tickets waiting on GitHub's checks without a lane on a line `on checks without a lane: <n>`, the lanes held with no job running (on CI, between steps, or for a job slot) on a line `waiting: <n>`, and the job slots in use on a line `jobs: <n> of <cap>` (`jobs: <n>` with no cap), and in its JSON as `lanes: {in_use, cap, waiting, released}` and `job_slots: {in_use, cap}` (`cap` null with no cap).
  Each entry of `hosts` carries the same `lanes` and `job_slots`, and its text line reads `lanes <n> of <cap>; waiting <n>; jobs <n> of <cap>`, with `on checks without a lane <n>` further along; a connected review worker is listed as host `worker:review` with `job_slots` only.
  `yard caps` prints the lanes, builds and jobs asked for and, when they differ, the ones in effect, and its JSON carries `jobs` in `asked` and `effective`.
  Its JSON key `parks` lists every parked ticket, on any host, as `{ticket, reason, taker, since}` (one per open `park` topic, `since` the park's time in ms), and its text one line per park, `park: <ticket>\t<reason>\t<taker>\t<age>`.
  Its JSON key `jobs_without_cost` maps each step that has ended jobs with no recorded cost (ended model jobs except those explicitly marked not started, including an unknown start, with or without a handle or a harness) to their runners, the `[harness.<name>]` on the job's row (`unknown` when it has none), and each runner to `{count, before_source}`: every such job, old and new, and how many of them ended before `cost_source` was kept; its text has one line per step and runner, `jobs_without_cost: <step>\t<runner>\t<n> without cost (<m> before cost_source)`.
  Every job's end records `cost_source` on its row: `reported`, `estimated` or `none`; a job whose supervisor died before writing `record.json` takes its counts from its session log's usage lines, priced at its model, and every model job's row names the harness its order picked: recorded with its model at the pick, so a job ended before its runner reported (never started, stopped or lost) keeps it, and `unknown` when the runner named none.
  Its JSON key `jobs_at_zero` maps each step to the count of started jobs with no recorded cost, ended or running, that the spend brake counts as $0 because their repo has no costed job of that step, and its text has one line per step, `jobs_at_zero: <step>\t<n>`; a job counted at a median is in `jobs_without_cost` only (`docs/design/models.md`, section 3).
  Its JSON key `conditions` lists every open wait condition as `{name, role, since, tickets, alerted, detail}`, and its text one line per condition, `wait: <name>\t<role>\t<n> tickets\t<age>`, then a tab and the detail when there is one.
  A ticket whose conflict waits for an overlapping ticket ahead (cause `overlap`; conductor-holes.md section 4) keeps its claim and takes no lane while it waits, as a `no_model` wait; `yard status` lists those waits in its JSON as `overlap` (`{ticket, detail, since}`) and in its text one line each, `merge waits on an overlapping ticket ahead: <ticket>: <detail>`.
  An event row that does not parse is never skipped silently: a brake or a stop (the spend brake's note, whether a ready ticket is out of quota, the dispatch stop a fit reads, `would_park`) returns an error for that ticket: the tick logs `<ticket> not launched`, counts the error in the ticket's error streak as a failed pass does (the ticket waits `[service] wait_secs`, and the `limits.pass_errors`th in a row parks it `pass_failed`) and goes on to the next ticket; a fit is unread, before the tick's shared fit cache is read; `would_park` logs the ticket and goes on, so one bad ticket does not stop `yardd` starting, and that ticket's own pass fails on the row; any other read (tiers, notes, summaries) logs the row's ticket, seq and name and leaves it out.
  `yard status` counts those dropped rows since `yardd` started, in its JSON as `dropped_events` and, only when non-zero, in its text as `dropped unparseable events since start: <n> (latest: <ticket> seq <seq> <name>)`; the log has the full list.
  `GET /api/status` returns the whole payload to the owner's session or a role's token, 403 `forbidden` to a job's token, and 401 `sign_in` with no credential (`docs/design/console-api.md`, "Every read wants a reader").
- `yard status` JSON and `GET /api/status` give `review_trust`, true once `yard review trust-on` has run in this store and false before, whether or not the review worker is connected.
  `yard-setup` reads it.
- Outage (`docs/design/identities.md`, section 3, "Sleep and restarts").
  `yard status` gives `outage` in its JSON as `{from, to, text}` (times in ms) or null, and in its text one line, `text`, after the other lines when there is one.
  `text` is "Nothing ran from <time> to <time>.", each time in the zone of `[console] time_zone` as above.
  The last gap of more than an hour, from a wake or a start, is shown for 24 hours after yard came back; a clock set back makes no gap.
  The gap is one row of `yardd_outage` (`id` always 1, `from_ms`, `to_ms`), written in the transaction that writes `yardd_runs.last_seen_at` (worker.md, section 6b).

- Wait conditions (`docs/design/parks.md` section 1) are rows of `conditions`, one per condition, with the tickets waiting as holders.
  A pass holds `github` and `github:<repo>` while GitHub rate-limits it; a pass of a holder that gets past the limit closes both for every holder, and so does the dispatcher's answered workflow-run read, whoever opened them.
  A pass holds `ci:<repo>` once it has waited `[waits] ci_minutes` on one head's checks, counted from the step that began the wait (the ticket's last push, review, rerun or unpark, not an edit, a note or a queue sighting), and `ci-queued:<repo>` once a required check has been queued that long; each closes when its last holder lets go.
  `ci:<repo>` is stored under its own key beside an old outage row, so the two coexist.
  A pass held by a red main (`HoldMerges` holding a merge, or a wait `main_red`) holds `main:<repo>`; a start never does, and the ticket marked `fixes_main` is let through and never holds it.
  A merge held by a red release run holds `release:<repo>`, which the dispatcher opens when the run reads red, whether or not a ticket waits, and closes only when a later counting run passes; a holder letting go never closes it.
  Its alert goes to the `[alerts] release` role, unset the repo's, at once, with the headline "The nightly release is red on <repo>, so merges are held", naming the run, linked, and its failed jobs; it closes with "A release run passed on <repo>.
  Merges go on."
  `yard status` prints, under the repo, `release: red since <time>, run <id>, <n> merges held` (`not read yet` before the first read).
  `host:<name>:harness`, whose detail is one `<ticket> at <job kind>` per holder, is no longer taken: such a pass parks `host_fit` (models.md (A host that cannot run a ticket's steps)).
  Every pass of a holder lets go of it, and each tick lets go of a holder no longer marked for that host or whose step the host now reads with a harness entry it can run, whether or not a pass follows.
  A holder takes no lane while it waits, and its admission checks the lane cap again when it lets go.
  A ticket in flight that holds it reads "waits for a harness on <name>" in the console.
  The dispatcher keeps `host:<name>` while a host's worker is not connected, holding each open ticket placed on it (by `placed`, or the service host once it has a worktree) that is not parked, with or without a live claim.
  Each tick it also lets go of every holder that is closed or parked, so a stop by hand, which no pass follows, still lets a condition close.
  One `alert` from `yardd` goes to the condition's role once it has been open `[waits] alert_after_minutes` (`ci:`, `ci-queued:` and `fit:` alert when they open): by `[alerts]` (its keys' defaults are under Config): `ci` for `ci:`, `main`, `release` (at once) and `quota` for theirs, `github` for `github`, `[alerts] github_repo` for `github:`, `[alerts] ci_queued` for `ci-queued:`, `[alerts] host` for `host:<name>:disk`, `:memory` and `:harness`, and `[alerts] fit`, else `host`, for `fit:<step>`, which alerts on the tick after it opens and says the cure is an entry on a harness a host runs, or that harness on a host.
  The `fit:` alert and its clearing note are the one post kept from the post redactor's host mask (descriptions.md section 4): its subject is the configured hosts, so it names each as configured; every secret is still removed from it.
  `host:<name>` raises no alert of its own: worker.md's host alert is the one.
  The dispatcher keeps `host:<name>:serves_none`, holding no ticket, for a worker's host connected with its `capacity` heard and a free lane that has served none of the repos with ready tickets (whatever host each is marked for) for 10 minutes, `SERVES_NONE_AFTER_MS`, a constant counted from the first tick that reads so, kept in `host_serves_none_since` so a restart of `yardd` does not restart it, and cleared when the host serves a ready repo, has no free lane or disconnects: its detail is "Serves none of <repo> (<why>)", repos joined with ", ", `no clone` for a repo its `capacity` leaves out and `only_marked` for one barred by the marks.
  `Store::serves_none_open` opens it and, on the opening alone, in one transaction, posts an `alert` from `yardd` to each role `[alerts] host` names (unset, the chief or unknown filer), naming the host, the repos and why, kept from the host mask; the wait sweep passes it over, and it closes with nothing posted.
  `yard status` gives each worker's host `serves` (`{repos, only_marked}`, null before a `capacity`) and `serves_none`, and its line `; serves <repos or none>; only_marked <bool>`, then the detail while open; `GET /api/system` gives `hosts[].serves_none`.
  The `github:` and `ci-queued:` alerts are role alerts (below).
  An alert for `ci:<repo>` names each check still to finish with its Actions run and platform, and one for `main:<repo>` each failed check the same way (`GitHub::pending_runs` and `base_failed` read them, one call each, only when an alert is due; the platform is the job's runner labels).
  A condition that closes after its alert has `yardd` resolve the alert with an `event` carrying the clearing line (console-api.md, Alerts a role acts on); the thread stays open.
  One that closes before its alert writes nothing.
  A row from before roles were stored has no `role`, and its `ci:<repo>` is read as `github:<repo>`; no migration rewrites it.
  Part 8 of an activation's brief lists each open condition, and a red main's line names its failed checks.
  `GET /api/system` lists them as `conditions[]`.
- A red main holds merges into that repo and nothing else (`docs/design/order.md`, section 4): tickets start, build, review and fix as on a green main, and `HoldMerges` answers `merge` with `RateLimited`, which the conductor turns into a wait.
  `HoldMerges` lets through the merge of a ticket marked `fixes_main` while no other open ticket of the repo was marked earlier, appending `main.hold_passed` first; its checks and reviews are required as for any ticket, a pause holds it, and a ticket blocking it is held as any other.
  A repo with `[repos."<owner>/<name>"] red_main_holds_merges = false` (default `true`; order.md (Whether a red main holds merges)) has no merge hold on a red main: `HoldMerges` lets every merge through, a marked ticket's with no `main.hold_passed`, and `yard status` lists the repo under `red_merges_not_held` and prints `main: red, merges not held` under it.
  Main is still red by `main_checks`, and the `main:<repo>` alert, the `main_red` wait, the fix's brief and the fix's place first in the ready order are unchanged; a red release run still holds.
  The key is read from the config in force at each merge, so `yard config reload` changes it.
  One `fixes_main` ticket per repo may start on a host whose lanes are at the cap a role set, while the host is under its worker's `capacity` (an in-process host's `[hosts.<name>] lanes`); at `capacity` it waits for a lane.
  While main is red, a pushed head whose failed checks all, by name, fail on main's newest commit, counting only the repo's `main_checks` (default its `required_checks`; all checks when both are empty), gets no rerun, fix round or `ci_failed` park: it waits `main_red`.
  Once main is green the conductor merges main into the branch (`wait_ci.merged_main_before_rerun`) and waits on the checks again.
  A head with any other failed check goes on as on a green main, and so does the ticket marked `fixes_main`.
  A check repair started while main is red names main's red commit and failing checks in its brief; a build or fix that ends `blocked` with kind `main_red` appends `check.main_red`, counts no round, and the ticket waits `main_red`; once main is green, main is merged in and the local check runs again.
  Pause and red state are in memory: after a restart the dispatcher waits for each repo's first main read before launching or merging; a failed read keeps the state it had and lets the tick proceed.
  Later main reads run beside the tick, which uses the last colour until it takes a finished answer (order.md, Which run decides main).
  Main is red only when every check on the newest commit of the base branch has finished and one failed.
  While a check is queued or running, or none has reported, or a push workflow run on that commit is queued, waiting or running (its checks may not exist yet), that commit is pending: the dispatcher keeps the state it had, green on first sight, and records nothing (#164).
  Each change of a main between red and green, as the dispatcher reads it, is appended to the `main_states` table, append-only like events; the console's activity reads it, nothing schedules on it (#94).
- A pause for one repo (`docs/design/settings.md`, A pause for one repo).
  `yard pause --repo <owner/name> [--reason <text>]` and `yard resume --repo <owner/name>` pause and resume launching for one configured repo; any other name is refused with an error naming the configured repos.
  It holds what the global pause holds, for that repo only: new job launches for its tickets (build, fix, review, verify, check) and its issue import; running jobs finish and role activations are not held.
  It is independent of the global pause: `yard resume` with no `--repo` lifts only the global one, and `yard resume --repo` lifts the repo's whether or not the global one holds.
  A second pause of a paused repo replaces its reason and actor and keeps its since.
  It is stored in `repo_pauses` (`repo`, `paused_by`, `reason`, `since`) and read at start.
  A held ticket's wait row is `paused`.
  `yard status` gives `paused_repos[]` (`repo`, `by`, `since`, `reason`) in its JSON and prints `launching for <repo>: paused by <who> <age> ago: <reason>` per repo.
- A red main's fix goes first for lanes and CI runners (ci-throughput.md section 6; order.md sections 3 and 4).
  The dispatcher parks a ticket `evicted` (taker the repo's role) to free a lane for a fix that cannot start, and unparks it when a lane frees on its host or the fix merges or closes.
  The fix's pass, once a required check has been queued past `fix_cancel_after_secs`, lists the repo's runs in progress (`GitHub::active_runs`: each run with its branch, start and its workflow's median, from the workflow's last 20 successful runs) and cancels runs of other tickets' branches with `GitHub::cancel_run`; the victim's pass asks for each again with `GitHub::rerun_run` (`POST /actions/runs/<id>/rerun`) when the fix's queued checks have started.
  A run on a branch that is no open ticket's is never cancelled.
  A definite 4xx cancel refusal is distinguished by `cancel_refused`; any other error leaves the cancel debt owed.
  Before rerunning, the victim reads the current head's runs: a newer attempt or the owed attempt completed successfully settles the debt without a request.
- A repo with `[repos.<name>] ci_verdict` reads a PR head's CI from yardd's verdict (`docs/design/ci-throughput.md`, section 1): each pass that reads an open, mergeable PR decides it from every Actions run on the head, their jobs and each test job's artifact (named in `ci_test_jobs`), against main's failing tests at its newest decided head, and posts it as the `yard/ci` commit status through the reviewer App, recording `verdict.posted`.
  A success passes the head's failed Actions jobs; a failure keeps them failed and goes to the rerun path; a verdict not yet reached, or any input that cannot be read, is pending and waits (it fails closed).
  The merge step's read decides again against main's list then, so a forgiven failure main no longer has merges main in (`wait_ci.merged_main_before_rerun`) and runs CI again.
  The `main_red` wait does not apply to such a repo.
  Its held paths gain `.config/nextest.toml` and the quarantine directory `yard/scripts/quarantine/` (a prefix, so any entry file in it): they join the second review's `check_paths`, so a head that changes either waits for the second review's role.
  The load refuses `ci_verdict` without `ci_test_jobs` or without a `second_review` section.
- A red release run holds a repo's merges until a later counting run passes (order.md (A red release run holds merges)).
  For each repo with a `release_hold`, the dispatcher lists the workflow's runs on the base branch every 5 minutes (`GitHub::workflow_runs`, at most 20, newest created first, each at its newest attempt) and reads a completed run's jobs once per attempt (`GitHub::run_jobs`); it reads no logs.
  Of the runs listed, going back from the newest created and at most 20, the first that counts decides: completed, on the base branch, of one of `events`, with each of `jobs` present and not skipped, and ended `success` (green) or `failure`, `timed_out` or `startup_failure` (red).
  A run in progress, and one ended `cancelled`, `skipped`, `neutral` or `action_required`, is passed over; with none counting nothing is held.
  Runs are ordered by creation, never by completion, so an older run completing later changes nothing.
  While red, `HoldMerges` answers an unmarked merge with `RateLimited` (`HeldBy::ReleaseRed`): the ticket waits with reason `merge` and cause `release_red` and holds `release:<repo>`.
  It holds merges and nothing else: tickets start, build, are reviewed and run their checks, and a head that fails its own checks gets its fix round as on any day.
  A ticket marked `fixes_main` merges through it as through a red main (its checks pass, it is `urgent` and may start over a lane cap while the hold is on, marked tickets merge in the order marked), appending `main.hold_passed` with `cause` `release`; a fix's merge does not end the hold.
  With main red too, the ticket waits `main_red` first, and merges only once both have cleared.
  The state is in memory, rebuilt from GitHub: after a start, a repo with the setting merges no unmarked ticket until the first read succeeds, and a read that fails keeps the last state.
  A repo with neither `release_hold` nor `alert_workflows` makes neither read.
- A repo's `alert_workflows` (order.md (A failed listed workflow starts the repo's role)) are read on the same 5-minute read, each decided as above except that `jobs` are asked of a green run only.
  A red deciding run is recorded in `workflow_alerts` (one row per repo, workflow, run and attempt) and, when new, opens the holderless condition `workflow:<repo>:<workflow>:<run>.<attempt>` and alerts it at once, in one transaction, so it alerts once across restarts.
  A green one closes that workflow's open conditions for runs created no later; a workflow no longer listed has them closed.
  `release:` and `workflow:` alerts are not batched: each queues its own `post` activation as it is written.
- Harness marks (`docs/design/move.md`, section 9).
  `yard ticket mark <ticket> not-harness:<name>` (a role or admin; it needs `yardd`) adds the mark, refused, writing nothing, when no entry of any step's list at any tier resolves to that serving harness by model name or prefix; `--clear` removes it; `yard ticket mark --clear not-harness:<name> --all <repo>` removes it from every ticket of the repo that carries it, open or closed, and names them.
  Tickets carry `not_harness`, a sorted list.
  Every job of a marked ticket, reviews and verifies included, skips each list entry served by a marked harness, the skip recorded in `job.model_picked`'s `skipped` as "the ticket is marked not-harness:<name>"; with no entry left an unplaced ticket waits at `fit:<step>`, while a placed ticket parks `host_fit` (models.md section 4), naming why.
- Host marks (`docs/design/identities.md`, section 3).
  `yard ticket new --host <name>` sets the mark at filing, in the transaction that files the ticket, with the same refusals and filing nothing when refused (a role or admin; it needs `yardd`); `yard ticket mark <ticket> host:<name>` (a role or admin, under every `enforce` value; it needs `yardd`) gives a ticket its one `host:` mark, replacing any it had, and `yard ticket mark <ticket> host --clear` removes it; tickets carry `host_mark`, and `yard ticket show` prints `marked: host:<name>`.
  The mark is refused, writing nothing, for a host not in `[hosts]`, a ticket placed on another host, and, once the host's worker has sent its `capacity` (an in-process host at once), a host that does not list the ticket's repo and an `outside` ticket for a host that takes only marked tickets.
  A worker whose `worker.toml` sets `only_marked = true` says so in its `capacity`; a worker connected with no `capacity` heard, or not connected, is taken to set it, and an in-process host never does.
  A host that takes only marked tickets is offered only tickets marked for it whose `outside` is false, and a marked ticket is offered to no other host.
  The rule binds `dispatcher::admit`, so the dispatcher's passes, `yard run` and `yard run --host` alike, and it binds the claim itself: `Store::claim` reads the ticket's mark inside its own transaction, so a mark set, changed or cleared after admission is seen when the claim is written.
  A claim as `run@<host>` is judged as a pass on that host (`only_marked` per the workers' `capacity` that `yardd` heard; a host in this process never takes only marked tickets), and a marked ticket is claimed only as its host's holder, by the conductor, `yard claim` and `yard --direct` alike.
  A claim that closes a ticket is not held to the marks.
  The conductor's renewals of a claim for work, between steps and while a job runs, read them in their own transaction too (`Store::renew_claim_for_work`), so a mark set, changed or cleared while a job runs ends the pass at the next renewal.
  A host that turns `only_marked` drains: a held unmarked ticket keeps its claim and its passes there until it ends, unless a mark was set or cleared after its last `claim.done` (`Store::drains`); a new unmarked claim is refused.
  A refusal names the rule and writes nothing.
  A close request runs where the ticket is placed, and a ticket `yard host forget` took from its host runs on the box's clone, but a mark still binds it: marked for the host it was taken from, it runs on no other until the mark is cleared.
  A marked ticket its host cannot take, ready or holding a claim (parked, or unparked and waiting for a lane), shows in `yard status`'s `unplaced` and in `yard ticket show` as `held for host <name>: <why>`: `down`, the repo not listed, the rule (the ticket became `outside` after its mark), or the admission's refusal (its lanes are taken).
  `--direct` hears no worker, so for a host that runs through one `yard --direct run` and `yard --direct claim` apply the rule as if it set `only_marked`; use `yardd` to run an unmarked ticket there.
- A sweep holds its whole repo: it does not start beside another lane there, and nothing starts there while it is in flight (#20).
- The spend brake needs at least 3 merged tickets in the ticket's own repo and uses the upper median of their cost: it stops a ticket whose cost is more than eight times that median (`measure` `cost`, see `spend.stopped`).
  The median is taken over the repo's merged tickets of the ticket's effective tier (the tier a role set, or the conductor's raise when higher), so the brake catches a ticket costing far more than its peers, not a large one; with fewer than 3 of those, over all the repo's merged tickets (superseding an earlier grouping by model).
  A ticket that escalated to a dearer model may now trip the brake; that is an outlier worth a look.
  A ticket that keeps looping still parks through `round_limit` and `no_progress`.
  A started model job with no cost counts at the upper median cost of the repo's jobs of its step and the tier recorded on its row, else of its step across tiers, else $0.
  It is checked at launch and before each job starts, and does not stop a ticket again once `spend.stopped` is in its record (#20).
- A repo's `[repos.<name>] lanes` and `builds` are its most lanes and builds on any one host, under the host's caps (`docs/design/repos.md`, section 5): `admit` refuses a start, and placement scores a host, by the lower of the host's free lanes and the repo's; a close passes both ceilings, as it passes the host's cap, and the ticket marked `fixes_main` passes the host's cap only (`docs/design/order.md`, section 4), never the repo's.
  A host is past a guard when a guarded disk is under its `min_free_gb`, available memory is under `min_avail_mem_pct` of the host's memory, or memory pressure is over `max_mem_pressure`, by the host's latest reading: its worker's `heartbeat`, sent as soon as the worker connects, or yardd's own each tick for a host that runs in process.
  Until a worker's first reading arrives, the host is offered no ticket and starts no build, with no wait condition.
  A host past a guard is offered no ticket, `admit` starts no new ticket there (a close goes on) and the build slots start no build; running work goes on.
  The dispatcher keeps `host:<name>:disk` and `host:<name>:memory`: open once a ready ticket would have been placed on the host, or a placed ticket's start or build was held, holding the tickets placed on the host that were held; closed when the host is back within the limit.
  A build of a repo with `build_mem_gb` starts only while the reading's available memory, less every running build's `build_mem_gb`, is at least its own plus the floor; with `build_free_gb`, the same on the lanes disk over its `min_free_gb`.
  The test and the promise are one lock on the host's build slots; the promise is held until the build's slot is freed, and a build found again after a restart holds its slot with the repo and promise its ticket's repo config gives it.
  A build held by memory or disk waits as for a slot.
  `yard status` and `GET /api/system` show each host's reading and the guards it is- Check jobs take a build slot, and so does each `yard slot run`; build, fix, diagnose, review, verify and questions jobs do not.
  A check is given the lowest free slot number, from 1, and runs in that slot's checkout (`docs/design/repos.md`, section 3): before it, the runner resets, cleans and checks out the commit detached there and verifies the head, and any failure fails the pass with no check run; its base run uses the same slot's checkout.
  `yard slot run [--job <key>] -- <command>` takes a slot on the lane's host with the lane's token (`YARD_JOB` names the job, which must be one of the lane's running jobs), waits while every slot is held, sets the repo's `check_env` filled for the slot under `job_build_dir = "slot"` (under `worktree`, only the entries with no placeholder; under `slot_copy`, filled, with `GIT_OPTIONAL_LOCKS=0`, the command run in `{slot_dir}/src`, the slot's copy of the job's worktree, and what it changed there copied back unless the job is a review, behaviour review or verify), and frees the slot when the command exits; at the repo's check timeout (exit 124) or when the caller dies (exit 137) it first kills the command's process group and waits until no process of it is left.
  `yard cache clear --repo <r> [--host <h>]` (a role or admin) removes the repo's `{cache}` on a host, through the worker's runner for a host that runs through a worker, refused while a build of the repo holds a slot there and with no build of it taking one while it runs.
  `yard status` adds, per host, the guarded disks' free space and each slot directory's size (`slot_dirs: [{repo, dir, slot_dir_gb}]`), asked of a connected worker's runner for a worker host.
  Each held slot, a check's and a slot run's, is kept in the `slot_holds` table as it is taken and dropped as it is freed, before the build starts, so a restart gives each its number and promises again: a check keeps its checkout, and a slot run's slot stays held while its guard may still run the command, until its check timeout plus 10 minutes have passed from its take, its deadline, whatever restarts come between.
  One whose guard and command's process group (which the guard records at its claim once the command runs) are gone is freed at the next tick, on a worker host once its guard is not named and the hold is not past its deadline, which is the gate's; the gate's sweep also asks a worker host's runner (`cache` call `guards`) about each claimed hold, so a hold claimed just before a restart is freed at the next sweep once the worker does not list its guard.
  A guard that is copying back holds the slot's lock (`slot-<n>.lock` beside `slot-<n>`), which the slot's next build waits for.
  An expiry does not: the guard names itself in the lock file, and at the deadline the expiry kills that guard's process group, once its start time matches, sets the directory aside and frees the slot, and the job ends failed; a holder that did not name itself is waited for briefly, then the expiry sets the directory aside without the lock and frees the slot, and a guard that cannot name itself does not copy back.
  A hold past its end that recorded its command's group is expired on its host at a restart, or on a worker host kept for the gate's sweep, never dropped unasked.
  A slot set aside moves its next build to `slot-<n>.g<k>`, counted in `<worktrees>/.slot-state/<owner>/<name>/slot-<n>.gen`, which `yard cache clear` does not remove.
  A hold whose leader identity was never recorded is set aside, never signalled, and the hold stays until the worker confirms it.
  At the deadline the hold is dropped on elapsed time alone, the one case where a hold is: the group is killed on its host (a worker's runner, by the `cache` call `expire`) and, if a process of it survives, the slot's directory set aside for a fresh one and removed once the group is gone; `slot.expired` is recorded and, with survivors, or none known, an alert raised to the coordinator.
  A slot taken for a slot run is the caller's guard's to claim (`yard slot claim`) within 60 seconds, or it is given back; a take whose caller left takes none.
  The guard frees its slot with the lane's token whether or not an owner's stop has revoked it, only for the lane's own job's slots; a detached freer retries transient errors for at most 24 hours, stops on permanent missing config or local yardd directory and unknown or freed keys, and records its key and last error to the job's log and `~/.yard/slot-freer.log` if it gives up.
  At that bound the gate's liveness and deadline cleanup above takes over, keeping a worker hold until a disconnected worker confirms any needed set-aside.
  A start that finds every slot taken waits at most half the lease, then ends the pass as a wait.
  A job found again by key after a restart holds a slot only when the runner still has it (#20), and its ticket is not stopped: a stopped ticket's unfinished job is stopped and ended `failed` instead.
  When `yardd` itself stops a ticket (a `pass_failed` park, or a spend stop at launch) it stops and ends the ticket's unfinished jobs on its host, freeing their slots, since no pass waits on them; a stop that fails, there or at a restart, is logged and does not end `yardd`'s startup (#157).
  A job whose stop failed keeps its build slot and is stopped again on every tick until it stops, whatever its ticket's state; no pass over its ticket starts meanwhile.
  A stop that fails before the ticket's jobs can be listed is retried the same way, for all of them.
  A job a `job.stopped` already names was stopped by `yard job stop`: when its stop fails now (its job dir or `exit` gone on its host), it ends lost in the store at once and is not retried.
  The job runner counts a job dir that is gone as stopped: the stop records nothing in it and does not fail.
  `yard status` prints one `stopping:` line per job still being retried, with its job id, ticket, host, how long its stop has failed and the last error (text only, not in the JSON).
- `[hosts.<name>] reserve = { "<owner/repo>" = <n> }` holds n of the host's lanes for a configured repo; the holds on a host sum to at most its `lanes`, else config load fails (`docs/design/repos.md`, section 5, "Lanes held for a repo").
  Each tick the dispatcher notes the repos with a ticket waiting for a lane that could start, and the host it waits for, if any.
  Only a hold whose repo has one holds: what of it the repo's tickets on the host do not take.
  `admit` refuses another repo's start with `lane_cap` when the lanes in use plus those held for the others reach the host's cap, and placement counts them as taken; a close, and the ticket marked `fixes_main` that may pass the host's cap, pass a hold too.
  Nothing running is stopped for a hold.
  `yard caps --host <h> --reserve <owner/repo>=<n>` (a role or admin) sets one hold live, kept in the `lane_reserves` table and taking the config's place for that repo; 0 holds none; a hold, or a `--lanes`, that would put the holds past the host's lanes is refused.
  `yard caps` prints and returns the holds in effect (`reserve`), and `yard status` gives each host `reserve: [{repo, held, used}]`.
- A pass that ends in an error is retried after the wait; the third error in a row parks the ticket with `pass_failed`.
  A `PassRunning` error, and a lost claim (`ClaimLost`, from the store or from the build gate, as a close request causes), neither counts nor resets the count (#157).
  The count survives a restart: it is the larger of `yardd`'s own count and the ticket's latest runs stored with outcome `error`, counted back to its latest run with another outcome and only those started after its latest `unparked` (a run records the ticket's latest event `seq` as it starts; a run from before that column counts only when the ticket has no `unparked`); a run with no outcome, with `claim_lost` (the conductor's outcome for a lost claim), or with `needs_yardd` (a `--direct` run that stopped before a job only `yardd` can read), neither counts nor breaks the count.
  An `unparked` since the last error starts `yardd`'s own count again.
  `yardd` appends the park without the claim (#32, #99).
- Tools (docs/design/worker.md, section 9).
  `[tools] repo` names the tools' repo.
  A `merge.done` of a ticket in it adds a row to `tools_wanted` (`n`, `repo`, `sha`, `ticket`, `pr`, `by`, `at`) in the event's transaction; `yard tools deploy <sha>` adds one for a commit on the repo's base branch and refuses any other.
  yardd's deployer sends the newest row to each connected worker that keeps tools and is behind, at its start and at each `register`; reads `tools_ok` and `tools_failed` (an `alert` to `[tools] notify`); and, once every worker host answered or 5 minutes after it first saw the row, writes the deploy's `note` to `[tools] notify` and a `tools_deployed` row (`n`, `unanswered`, `at`) in one transaction.
  A job's version and the harnesses whose skills it does not pin are in `job_tools`, recorded with its handle.
  With `[tools]` set, a launch on a host that keeps tools and holds no version is `PortError::NoTools` and the pass ends as `Wait::NoTools`, naming `yard tools deploy`.
  A resume whose version is gone and could not be installed again parks `job_failed` with `seen` naming the version; it does not fall back to a fresh start.
- A deploy of yard itself (docs/design/worker.md, section 9a).
  `deploys` (`id`, `commit_sha`, `step`, `request`, `caps`, `started_at`, `confirmed_at`, `ended_at`, `outcome`, `told_at`) has one row per deploy, at most one with `ended_at` null.
  `step` is `fetch`, `drain`, `yardd`, `workers` or `caps`, written before the step starts; `caps` is the JSON of each host's caps from before the drain.
  The deploy's name is `deploy-<id>`, and each request to the updater on yardd's host has the id `deploy-<id>-<n>`, with `n` counted up in `request` before it is sent.
  A lane host's worker gets its requests as one order (`UpdateOrder` in `src/update_helper.rs`), by an `update` call or with the refusal of its build; after a deploy rolled back, that order's id is the deploy's next `n`, which the store does not count.
  `deploy_hosts_told` (`request`, `host`, `outcome`, `told_at`) has one row for each way an order ended on a host that stays out, written with the chief's post on it, so that post is made once.
  A deploy at `yardd` or `workers` with `confirmed_at` null is unconfirmed, and yardd then only answers: the dispatcher's tick does nothing but read `/var/lib/yard-update/result.json`, admission refuses every pass, no tool is deployed, and a used replacement token does not yet revoke the token it replaces.
  Every write is refused until the deploy is kept, store-only writes and `yard job end` included.
  Reads answer without marking seen, picked up or delivered; the deploy’s own records and posts to the chief and the existing worker allowances remain available.
  A `register` is answered with an empty `stop` and settles no job, nothing is sent to a running job, and the jobs on yardd's own host are left as they are; once the deploy ends yardd closes the links registered in it, so that each worker registers again and is settled as at a start.
  The exhaustive accepted list in `src/service/server/deploy_gate.rs` requires a choice for each new command or subcommand.
  Everything else is refused before anything is recorded, with code `deploying` (exit 30).
  Every console write, sign-in and uploads included, receives the existing HTTP 409 deploy refusal.
  An `installed` outcome whose id is of this deploy, with `n` at least `request`, sets `confirmed_at`, finishes the token rotations held, and the same tick goes on.
  `restored` for any request of this deploy ends it with `outcome` `rolled back`, and `refused` for its own `install` or `previous`, with this yardd's build still running, ends it as `failed`; each end puts the caps back, finishes the held rotations and posts one alert to the chief in one transaction, and the same tick goes on.
  Any other outcome, another id, or a file that is missing, half written or without one of the result's fields leaves the deploy unconfirmed; `told_at` is when yardd told the chief that it cannot end the deploy by itself, once a deploy (worker.md, section 9a, says when).
  `yard deploy start` writes the row and `stop` ends it.
  The row also holds what the run needs: `without` (JSON, the hosts left out), `step_at` (when the current step began), `drained_at`, and `ending` (`keep` or `undo`, written before the last order is given).
  It holds `rollback` (1 when the row goes back to the build before) and `schema_before` (which migrations the store had when the deploy started, null in older rows): `yard deploy rollback` is refused when that of the newest kept deploy is not the store's now.
  `own_repo` is yard's own repo as the deploy started, which its fetches use to its end; null in older rows and in a rollback that started with none known, which use the config's.
  A rollback makes no fetch request, so its first request is the `previous`.
  After a deploy that was kept, a host in `without` that connects on another build is given it, under the id after `request`.
  `[service] deploy_drain_minutes` (default 45) is the longest the drain waits.
- A call to a host whose worker is not connected, or whose connection drops under the call, fails with `PortError::HostDown`, and the pass ends as `Wait::HostDown`, not as an error, so it does not count toward `pass_failed`.
  No pass starts on a worker host with no live connection (#175).
  `yard host forget <host>` gives up a worker host that will not return, refused while its worker is connected and until `[service] worker_lease_secs` plus 60 s after the last heartbeat `yardd` answered (or after `yardd` started, with none since); it parks each open ticket placed there with `host_lost` (docs/design/worker.md section 5).
- Each request resolves an actor: a peer on yardd's own uid is `admin`; otherwise a live token's identity, its `bind_uid` matching the peer; otherwise `uid:<n>`.
  `yard token issue`, `list` and `revoke` are admin only and `rotate` acts on the token presented, under every `enforce` value; a rotate stores the new token with `replaces` set and leaves the old one live until the new one's first use revokes it, in the transaction that records that use, and a second rotate before that use revokes the unused new token (#98); a bad token is `unauthorized` for `yard token` and logged for every other command, which runs as before, except that a role session's token bound to an account is `unauthorized` for every command from any other uid.
  Claims carry `gen`, from a store-wide counter, never reused.
- `authz::authorize(actor, command, facts)` is the one place that says what an identity may do: the table in section 1 of `docs/design/identities.md`.
  Under `enforce = "on"` yardd applies its refusals, refuses a request from another uid with no valid token, and refuses a `--by`, a `post --from` or a `status --role` that is not the actor's name; except that admin may write a `post --from <role>` and upload its `--file` with `file begin|chunk|end --by <role>`, so `yard post --from <role> --file` works with the CLI's admin token; under `off` and `warn` it logs them and the command runs, except `yard token`, whose row always holds.
  Where `--by` is absent yardd fills `by` from the actor, under every value.
  `on` fails to load while `[service] host` has no `worker_token`: yardd would run jobs and checks as its own children, which are admin.
  The rows that read the ticket's record or claim (a lane's `unpark`, a worker's `ticket close`) are checked again in the transaction that writes, so a record that changed after the first check refuses the write.
  `claim --holder` and `run --holder` are admin only: a worker's `claim` names none and is held as `run@<host>`.
  A worker's `ticket new` is refused: flake and host tickets are filed by the conductor's pass in `yardd`.
  A `--direct` write carries `by: "direct:<uid>"`, whatever `--by` says.
  `yard ticket new` records the caller as the ticket's `filed_by`: under every `enforce` value yardd replaces a `--by` typed by anyone but admin with the caller's name, admin keeps the role it names, and `--by yardd` is refused from every peer, `unknown` when none is given; a ticket the conductor files (flake, host) has `yardd`; tickets filed before this was recorded have `unknown`.
  `yard ticket show` prints it as `filed by:`.
  `yard ticket priority <ticket> <level> [--why <line>]` and `yard ticket new --priority <level> [--why <line>]` are open to every role, admin and the owner; a lane is refused under every `enforce` value, whatever `--by` it types, and `--by owner` is refused on the socket.
  So are `yard ticket fixes-main <ticket> [--clear] [--why <line>]` and `yard ticket new --fixes-main --why <line>`, with the same refusals; `--why` is required when setting the mark.
  `yard ticket show` prints `priority:` and `yard ticket ready` a last column: the level in effect, the ticket's own when it differs, the ticket it inherits from when an inherited level or time is the one in effect, and who set its own level and why; their JSON carries `priority_effective` and `priority_from`.
  `yard park move` is open to a role, the owner and admin.
  `yard park bundle <ticket> --out <file>` passes the table for a role, the owner and admin, and then only for the taker of the ticket's open `workflow_edit` park (`park.bundled`); `--direct` refuses it.
  `yard note <ticket> --text <line> [--replaces <post>]` is open to a role and admin: it posts a `ticket` decision to the park's taker when the ticket is parked, else to the caller, and a note it replaces is left out of later briefs.
  `[parks] stale_hours` (default 4) and `[parks] absent_minutes` (default 30), each at least 1 or config load fails, are read by the stale-park alert: at each tick `yardd` posts one `alert` to the taker's backup, or to `owner` when there is none there, for a park whose taker (not `owner`) has not acted on it for `stale_hours`, or for `absent_minutes` while the taker has no running activation and no connected `yard wait`, once per park topic, and one to `owner` for a park that has stood 24 hours (parks.md section 4; the record that it was sent is a `role_alerts` row of kind `park_day`, and no migration).
  A role's `[roles.<name>] parks` lists park reasons it takes; config load fails when two roles list one reason, naming both.
  `[roles.<name>] may` lists extra grants; `switchyard` holds `workflows` with none.
- The socket mode is 0660.
  `yardd` binds it in a private 0700 directory and links it into place once its mode is set, failing if another socket appeared there; a directory it creates for the socket is 0750.
  A request is one line of at most 1 MiB, sent within 5 seconds of connecting; a longer or later one gets an error answer.
  An error answer is its text, a plain string, or `{"text", "code"}` for a refusal a caller must tell from the rest: the one code is `deploying`, for a command refused because a deploy is not confirmed, and `yard` then exits 30.
  At most 128 connections are open at once, a `wait` or `run` in progress among them; one over the cap gets an error answer and is closed (#116).
  The server refuses any request that names a path; a body file goes over the socket as stdin.
  `yard run` through `yardd` goes through the dispatcher's admission and runs as `run@<host>` (#20).
  Backups are `VACUUM INTO` every `backup_secs`, keeping the newest `backup_keep` and always the one just written (#20, #160).
  Each new copy is opened read-only and must pass `PRAGMA quick_check`; one that fails is removed and the backup counts as failed.
  A failed backup is tried again `backup_retry_secs` after it ended (default 300, at least 1; 0 fails the load), not every tick, however long it ran, and prunes nothing; it also alerts the owner, once a UTC day; once one is written the next waits `backup_secs` again.
  The backup runs on its own thread with its own store handle: the tick only starts it, takes its result at the first tick after it ends, and starts no other while one runs, so the copy never holds the tick.
  Each tick removes, under `[jobs] state`, the directory of every ended job of a closed ticket whose session log is stored whole (`docs/design/harness.md`, section 3).
  The job directories on a worker host are not removed here.
- While the dispatcher ticks, the store keeps each ticket history it reads, up to about `memory::PASS_HISTORY_LIMIT_BYTES` of decoded memory for all of them (`Store::keep_histories`).
  A later read in the tick asks only for the events after the last one kept, so it sees every event committed meanwhile; nothing read inside a write transaction is kept.
  A history over what is left of the limit is read whole again each time, and a pass in which one did not fit writes one line to yardd's log with the limit and how many tickets' histories did not fit; a pass within the limit writes none.
- The worker listener (`[service] worker_listen`): before `register` proves a token, `yardd` reads at most 64 KiB of the first line (a longer `register` is read on only once those 64 KiB, which hold everything before its `jobs`, prove the token, up to 16 MiB in all), the whole line must arrive within 5 seconds, at most 16 such connections are open at once (one over is closed unanswered), and every refusal says only `refused`, the detail going to `yardd`'s log.
  A refusal after the token is proven names its reason.
  A worker token file whose trimmed content is under 32 bytes accepts no token, and `yardd` will not start with one.
  A registered worker's lines are at most 16 MiB, and one silent for 45 seconds is dropped (#116).
- The worker's token (identities.md (A worker's token on its link)).
  `register` is resolved in the tokens table as `worker:<host>`; the file `[hosts.<name>] worker_token` names is compared only while the store holds no row for that identity, live or not, and need not exist: `yardd` starts without it, and with no file and no row every `register` is refused.
  A link held on the file is closed at the first heartbeat after a row appears.
  A link held on an issued token takes no line and sends no order once that token is not live, and a revoke or rotate through `yardd` closes it at once.
  `registered` and `heartbeat_ack` carry `token_expires_at` (Unix ms) for a link on an issued token.
  `yard status` gives each worker host's entry `; worker token not issued: its pushes are refused`, `; worker token expires in <n> days` (under 7 whole days left) or `; worker token expired: issue a new one with ...`, and its JSON `worker_token`, as the console's `hosts[].worker_token`.
  `yard doctor` gives each worker host a `worker token (host <name>)` line from the store, failing for not issued and expired; with the host's worker config (`--worker-config`, `YARD_WORKER_CONFIG`, else `/etc/yard/worker.toml` when it exists) it fails `worker and runner users` when the token file and the runner's socket have one owner ("jobs on this host can read the worker's token") and `worker token directory <dir>` when the token file's owner cannot write and search the directory by its mode ("cannot rotate: <dir> is not the worker's to write").
  A token's days left, and expired, are those of the token the worker holds: an unused replacement does not count.
  `yardd` at start reads the `worker_token` file of a host only while that host has no `worker:<host>` row.
- Sustained build-slot blockage (parks.md section 1, repos.md section 3): the watch alerts the chief once when the same holders fill a host's positive build cap for two hours, naming the host, holders and holding times.
  It resolves the alert when the set changes or the host is no longer full, and observes a new set for two hours before another alert.
  This condition holds no ticket, creates no role session, and does not change slot-wait retries.
  Without a configured chief the first `[alerts] idle` role receives it; observation restarts with the dispatcher.
- A job blocked by transient build-slot holds waits (parks.md section 1, repos.md section 3).
  `slot_waits` has one row per ticket (`ticket` primary key, `job`, `cause`, `count`, nullable `since_ms`).
  At its cap, `yard slot run` sends the own-job-authorized slot command `waited` with its job and final held cause (its guard sends `prepare` when the slot's directory was not ready in time); recording failure is printed and exit remains 75.
  A later claimed job slot or an unpark deletes the row.
  A blocked environment end, a verify leaving only environment findings open, or a check ending exit 75, with a matching job and cause `full`, `spacing`, `queued`, `repo_full`, `main_fix`, `marked` or `prepare` increments the count and starts `Wait::BuildSlot(host)`; `restoring` starts the same wait without changing the count.
  A verify waits without recording its verdict and runs again on the same head; any other open finding follows the usual path.
  A check with this evidence is not counted as lost.
  The job end, saved work and wait row commit under the ticket's claim together; the row makes the ticket take no lane and excludes it from automatic lane-wait moves while `since_ms` is set.
  On later passes the same step runs again only when a build slot on the recorded host is free and the slot order gives it to the ticket: `JobRunner::keep_slot` asks that host's slots, which then keep it for the ticket (worker.md section 6), and answers `None` where the runner has no slot order for the host, when fewer stored holds than the cap is enough.
  A hold that only changed hands is no reason.
  Once the job has started, only `since_ms` is cleared.
  The step runs in the lane's session and worktree when resumable, otherwise fresh from saved work.
  For `restoring` the worker must first register; until then no slot counts as free.
  No `job.retried`, `pass_failed` or unfinished-job retry is spent.
  Repeated or long waits do not park, post, alert or wake a role, even when the cap is zero or unknown or the worker is disconnected.
  An unknown cap resumes when there are no holds.
  Other held causes, including disk, memory and guards, and environment failures with no matching record park immediately.
  The waiting ticket holds no slot until one is kept for it, in memory only, and keeps its place in the slot order (worker.md section 6, Slot order): each host's slots keep in memory the time of the ticket's first unserved ask, its next job or check ranks by it, and a claimed slot ends it.
  So does a park, unpark, close or reopen, which the slots learn at the ticket's next ask from `HoldLedger::stops`, a number that changes with each (`Store::last_stop_change` in `yardd`).
- Why a ticket waited (`docs/design/worker.md`, section 6b).
  `ticket_waits` (`id`, `ticket`, `reason`, `host`, `cause`, `detail`, `holds_lane`, `started_at`, `ended_at`) has one row per stretch a ticket spent waiting, with the one limit that held it, and at most one open row (`ended_at` null) per ticket.
  The reasons, as `Reason` in `src/store/waits.rs` has them: `lane_cap`, `outranked`, `repo_lanes`, `job_cap`, `build_slot`, `memory`, `disk`, `cpu`, `host`, `no_tools`, `paused`, `sweep`, `spend`, `backoff`, `ci`, `ci_queued`, `github`, `main_red`, `merge`, `merge_lock`, `own_limit`, `no_model`, `dispatch_stopped`, `pass`, `tick`.
  The dispatcher writes them: each admission or placement refusal and each `Wait` a pass ends in maps to one reason by a match with no catch-all arm; a tick that finds the same reason, host, cause and lane writes nothing, and a change of any of those ends the row and opens the next at the same time.
  `outranked` names the ticket given the lane or job slot (a slot given earlier in the same tick counts, though none is free by the time the other asks) and the first key it went ahead on in `cause` (`t-12 main_fix`; the keys are `main_fix`, `priority`, `urgent_time`, `placed`, `started`, `waited_longer`, `claimed_earlier`, `marked`, `milestone`, `id`); `lane_cap` and `job_cap` carry `placed` or `unplaced`, and `job_cap` and its `outranked` name the host whose slots refused (`worker:review` for a review sent there); `merge` carries `release_red` for a merge held by a red release run (order.md (A red release run holds merges)), `merge_hold` for a ticket's merge hold, `blocker` for open blocker tickets, and `second_review` for a head waiting on a second review or `role`'s approval (`docs/design/move.md`, A second review for named paths), with what it waits for in `detail`, and `host_check` for a head waiting on a build slot of the host a repo's `host_checks` entry names (`docs/design/repos.md`, section 2), with the host in `host` and the check and why in `detail`; `build_slot` carries what held the build (`full`, `repo_full`, `guard_disk`, `guard_memory`, `guard_cpu`, `spacing`, `unread`, `clearing`, `unkept`, `memory`, `disk`, `main_fix`, `marked`, `restoring`), a new row only when that word changes.
  `merge_lock` names the ticket holding the repo's merge lock in `cause` (`t-12`) and the repo in `detail`.
  A ready ticket let in with nothing holding it waits on `tick` until its job starts, which ends the row, as does a job found running after a restart; a ticket holding a lane whose last pass ended in a wait has that row end when it is let in, and the pass opens its own if it waits again.
  A build slot's row ends when the slot is taken.
  A pass that ends in a wait does not open a row for a ticket held or parked meanwhile, or blocked without a pushed head, and a pause or a placement failure leaves a row alone for a ticket with a pass or a model job running, and until the retry time of a pass's wait.
  `ci_queued` is a checks wait after a `ci.queued_seen` for the pass's head in this visit to the step and before its `ci.queued_gone`.
  A park, hold, block of a ticket without a pushed head, or close ends the open row; a stopped ticket has none.
  `holds_lane` says whether the ticket's claim held a lane.
  `yardd_runs` (`started_at`, `first_tick_at`, `last_seen_at`, `version`, the running binary's version, null on a run recorded before it was kept) records each run: no row is written before a run's first tick, and at start the open rows end at the last run's `last_seen_at`, in the transaction that adds the run.
  `[store] wait_days` (1 to 90, default 90) keeps closed rows that long; the daily delete moves `ticket_waits_cut` forward only.
  `GET /api/rounds` gives `held[]` (`reason`, `host`, `tickets`, `total_secs`, `median_secs`, `p90_secs`, `peak_tickets`, `lane_secs`; each stretch clipped to the window, an open one to now; largest total first), `unseen_secs` (the window's time no run recorded, from its first tick to its last sight) and `held_from` (the latest of the window's start, the first run's start and the cut).
  `yard ticket show` prints the open row as `waiting: <reason> on <host> since <time>`, a `merge` row followed by `, cause <cause>: <detail>`, and it and `GET /api/tickets/<id>` give `waiting: {reason, host, cause, detail, since}` or null.
  An open `paused` row is shown as `tick`, with no cause or detail and the row's own `since`, there and in the `why` of `GET /api/system`'s `waiting`, once neither the global pause nor the repo's own holds: from the resume on, before any tick has changed the row.
  `yard waits [--days <n>] [--json]` (default 7, 1 to 90; any identity) prints `held[]` with "since <date>" when `held_from` is later than the window's start, and the time not recorded.
- The last outage (`docs/design/identities.md`, section 3, "Sleep and restarts").
  `yardd_outage` (`id`, `from_ms`, `to_ms`) has at most one row (`id` 1, a check), the last gap of more than an hour between two times `yardd` recorded; a later, shorter gap does not replace it, and `GET /api/status` and `yard status` show it until 24 hours after `to_ms`.
  Written in the transaction that writes `last_seen_at`, in `src/store/waits.rs`.
- Blocked time, by the ticket that blocks (`docs/design/parks.md`, section 5a).
  `ticket_blocks` (`id`, `ticket`, `blocked_by`, `started_at`, `ended_at`) has at most one open row per edge, and one for each edge whose two tickets are both open.
  A row opens in the transaction that adds the edge (`yard ticket new`, `yard ticket block`), and none when either ticket is closed or the edge already has an open row; it ends in the transaction of `yard ticket unblock`, or of either ticket's close.
  A ticket reopened by a quiet close's reopen opens a row again for each of its edges whose other ticket is open.
  Each edge with both tickets open when the table was made got a row opened then, and `ticket_blocks_from` holds that time.
  `[store] wait_days` keeps ended rows that long; the daily delete moves `ticket_blocks_from` forward only.
  `GET /api/rounds` gives `blocked[]` (`ticket`, `title`, `state`, `tickets`, `total_secs`, `sole_secs`; rows cut to the window and to `blocked_from`, an open one to now; longest `sole_secs` first) and `blocked_from` (the later of the window's start and `ticket_blocks_from`).
  `yard waits` prints `blocked[]` as a second table, with "since <date>" when `blocked_from` is later than the window's start, its `sole_secs` column headed "Only blocker (upper bound)"; `--json` carries `blocked` and `blocked_from`.
- Completed console-request threads are counted in memory by bounded request kind from service start, with user-plus-system thread CPU milliseconds and the largest single request's CPU milliseconds; an unreadable clock leaves time null, not the count.
  These totals reset at restart and exclude open requests, Unix socket commands and dispatcher threads; the daily speed figures below also count socket commands.
  `yard status --history` appends the start and totals in descending CPU order, and JSON adds `requests: {since, kinds: [{kind, count, cpu_ms, max_cpu_ms}]}` without changing `samples`; plain status is unchanged.
  Updates take one short lock after the connection's answer is written and outside store and state locks.
- `yard status --history` also reports in-memory thread CPU for completed work outside console requests, from the same service start, with fixed kinds that never include a ticket, path, id or argument.
  The kinds are the dispatcher tick and its steps, ticket passes, Unix socket commands, and one for each other long-lived thread of `yardd` (a run is one turn of its loop, one message or one accepted connection) and each background read or job it starts.
  Each kind has a count, total CPU milliseconds and maximum CPU milliseconds for one run; a thread clock that cannot be read leaves the time null but still counts the run.
  JSON adds only `work_cpu: {since, kinds: [{kind, count, cpu_ms, max_cpu_ms}], remainder_cpu_ms}`; plain status, request totals, samples, work rows, speed figures and alerts are unchanged.
  The remainder is the process's own CPU less the completed counted work and console requests; it is null when the process's clock, or a thread's at any counted run, cannot be read.
  Work opened inside other counted work or a request on the same thread shows under its own kind too, and leaves the remainder once.
  The totals are read before the process's CPU, so work that ends in between stays in the remainder.
  Threads with no kind also stay there: those that only copy a pipe, wait for a process to end or measure one, and a socket connection before its command is known.
  Running work is not counted until it ends and remains in the remainder, as the text says; child processes are excluded.
  All these totals reset at restart and require no store write.
- `yardd`'s own memory and CPU.
  Every 5 minutes, from the first tick of a run, the dispatcher keeps one row of `yardd_samples` (`id`, `at`, `run_started`, `now_bytes`, `peak_bytes`, `cpu_percent`, `allocator`) for 28 days.
  Only `yardd`'s own process is counted, not its systemd unit's role sessions or file cache.
  Memory is `crate::memory::own()`; CPU time is user plus system (`/proc/self/stat` on Linux, `getrusage` on the Mac).
  `cpu_percent` is percent of one core, averaged over the time between two samples of one run, and can pass 100; a run's first sample has none.
  A figure that could not be read is NULL.
  `yard status --json` gives the newest sample's `cpu_percent` beside `memory`, null when it has none.
  `yard status --history` prints the last 24 hours of samples, oldest first, one line each; with `--json`, `samples[]` of `{at, now_bytes, peak_bytes, cpu_percent, allocator}`.
  `allocator` is nullable JSON accounting (`in_use_bytes`, `free_bytes`, nullable `arenas`) from glibc's `mallinfo2` and `malloc_info`, not resident memory; old rows and other allocators have none (console-api.md, Allocator diagnosis).
  The samples open and close `yardd:memory` and `yardd:cpu` (`docs/design/parks.md`, section 1).
- What `yardd` was doing (migration `202612311200_yardd_work`).
  `yardd` reads its own memory, as for the samples, as each piece of work starts and ends, and keeps in `yardd_work` (`at`, `run_started`, `kinds`; one row per five-minute window and run, for 28 days) the names that ran in that window.
  The names are `dispatcher tick`, `dispatcher pass` (a ticket's pass, without the ticket), `tick: <step>` (listed only when memory or its peak rose 1 MiB or more over the step), and for requests the same fixed kinds as request CPU, `command <words>` over the Unix socket too.
  `kinds` is JSON by name: `runs`, the largest `rise_bytes` (at the end over at the start) and `peak_rise_bytes` of one run, and `high_bytes`, the highest reading at a start or end; a figure that could not be read is null.
  Work is listed in every window it overlaps, with its figures from its start to the latest reading, so a window's rise may have come partly in the next one.
  Each tick writes what was noted, the work still under way included, so a run that dies keeps the names it had written; work begun after the last tick's write of a run that dies is lost, and so is a request whose kind was not yet settled then: no tick writes one while it runs, so a kept row never names it `other` or `command refused` before it has its kind.
  Work running at once reads the same memory, so each shows the rise: the rows say what overlapped, not what holds the bytes.
  `yard status --history` prints the last 24 hours, one line per window and run, largest rise first; `--json` adds `work[]` of `{at, run_started, kinds: [{kind, runs, rise_bytes, peak_rise_bytes, high_bytes}]}`.
- Daily speed figures.
  `yardd` counts each finished console request and each Unix socket command (`command <words>`, so `yard status` over the socket too; the kinds are the fixed set above) with its thread CPU time and its time to answer, and every 5 minutes, with its own sample, adds them to the day's row in `request_days`, so a restart loses at most 5 minutes of them.
  A request counts in the day it completed.
  At the first such step after a day ends in the owner's time zone, which after a missed night is the next start, `yardd` saves every whole day since the last one saved (the first time, since the oldest day it still holds a sample, request or job of), in `speed_figures`: one row per `day`, `source` (`service`; another, such as the app, may add its own), `device` (a device kind, empty for the service) and `name`, with `value`, `samples` and `few`.
  Rows are kept 400 days.
  The names are a fixed set and hold no path, id, query or argument:
  - `service.cpu_percent.{median,p90,max}` and `service.memory_bytes.{median,p90,max}`, from `yardd_samples`;
  - `request.<kind>.{count,cpu_ms,ms_median,ms_p90,ms_max}`: the requests, their total CPU, and the time to answer (median and 90th percentile at most 5% over, the slowest exact);
  - `job.<kind>.{count,secs_median,secs_p90}`: the jobs that ended that day by `jobs.kind`, checks included, and their lengths from start to end.

  App summaries are source `app` and have metadata in `app_speed_days` (day, device kind, app version and system version), kept 400 days.
  An app figure is `few` below five samples, except total CPU time, peak memory and the hitch ratio, which are whole from one of Apple's reports.
  A request or job kind with none that day has no row.
  A figure that could not be read is null.
  A service day is marked `few` below 144 samples, 20 requests of a kind or 5 jobs of a kind, and is never compared.

  In the same transaction as the save, once 17 days have any reading for a source and device, `yardd` compares each figure's median over the last 3 days (at least 2 usable) with its median over the 14 before (at least 7 usable).
  Only the service's `cpu_ms` is compared per request.
  Counts, an app's total CPU time and its hitch ratio are not compared; the times to answer of commands that wait by design are compared like any other.
  A figure is worse when the recent median is over 25% above the earlier one and also over its floor: 5% of one core, 100 MiB, 50 ms to answer, 10 ms of CPU per request, 60 s of job; app `_ms` figures have a 50 ms floor and its peak memory 100 MiB.
  One alert names every worse figure and goes to the role that takes `yardd:cpu` (`[alerts] yardd`, else `[alerts] host`), so at most one post a day; when that resolves to the owner, none is written.

  `yard stats speed` prints each figure's last 14 days, `?`
  after a day marked `few`; `--json` gives `figures[]` of `{source, device, name, days: [{day, value, samples, few}]}`.
  `yard status --history` is unchanged.
