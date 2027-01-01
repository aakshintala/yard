### GET /api/system

Fixture: `fixtures/system*.json`: `system.json` a busy day, with a host whose tickets wait for a lane, `system-quiet.json` nothing wrong, `system-paused.json` paused, `system-trouble.json` every trouble System names, a host not connected and a silent role among them, and `system-quota.json` a subscription that runs out before its reset (Fuel).

| Field | Type | Meaning | Source |
|---|---|---|---|
| `hosts[].rental` | object or null | Optional rented-machine details `{state, spent_usd, limit_usd, disk_kept_until}`. `state` is `down` when disconnected and the machine pass records it down, else `asleep` while wanted asleep, `up` while wanted up and connected, and `waking` while wanted up but not connected. `spent_usd` is this UTC month's higher count, including yard's own when the service figure cannot be read; null when no cost can be counted. `limit_usd` is the lower of the agreed and configured limits. `disk_kept_until` is the UTC date through which a stopped disk is kept, or null when not known. Null or absent for other hosts. These fields are additive: old clients ignore them, and new clients treat their absence as the old response | rented machines, their watch and cost records; configuration |
| `hosts[].role_hold` | object | Per-machine `{failures, held, remedy}`, remedy null unless held and naming that host's resume command | activation_hosts |
| `hosts[].role_members` | object | `{roles, helpers}` alongside lanes; each member distinguishes selected and actual route and current state | role placement reads |
| `hosts[].role_readiness` | string | Explicitly local with tool checks still required, or remote placement disabled; not proof of a passed harness check | configuration |
| `hosts[].last_seen` | ms or null | Latest runtime worker acknowledgement, null when unavailable | worker connection |
| `hosts[].name` | string | Lane host: its key, which `conditions[]` names | slots.host |
| `hosts[].display_name` | string | What the app calls the host: `[hosts.<name>] display_name`, else the key. Every other field that only shows a host (`host`, `on`, `why.host`, `repo_hosts[].host`, `held[].host` of `GET /api/rounds`, the host in a `waits[].condition` there, and text `yardd` words) already carries it (contracts.md, Config) | configuration |
| `hosts[].lanes` | integer | Lane cap | slots.lane_cap |
| `hosts[].lanes_busy` | integer | Lanes in use | the lane cap's own count (contracts.md Service): running tickets and held ones neither parked nor unparked and waiting for a run |
| `hosts[].lanes_held_parked` | integer | Held tickets that take no lane | live claims on that host stopped by `parked` or `spend.stopped`, or unparked with no run started since |
| `hosts[].lanes_released` | integer | Tickets waiting on GitHub's checks without a lane; one waiting at its merge without a lane is not counted here | the claims `lanes_busy` leaves out for it (worker.md section 6a) |
| `hosts[].lanes_at_merge` | integer | Tickets waiting to merge without a lane: on a merge hold or an overlapping ticket, or for a free lane since that wait ended | the other claims `lanes_busy` leaves out for such a wait (worker.md section 6a, "A ticket held at its merge") |
| `hosts[].builds` | integer | Build slot cap | slots.build_cap |
| `hosts[].builds_busy` | integer | Build slots in use | memory: the build cap's count |
| `hosts[].gauges` | object or null | The host's latest reading of its guarded disks (`disks[]`: `path`, `free_gb`, `min_free_gb`, `lanes`, `unreadable`), its memory (`memory`: `total_mb`, `avail_mb`), `mem_pressure`, `cpu_pressure`, and its floors (`min_avail_mem_pct`, `max_mem_pressure`, `max_cpu_pressure`); `null` before its first reading | memory: the worker's heartbeat, or yardd's own reading for a host that runs in process (repos.md section 5) |
| `hosts[].past` | string[] | The guards the host is past by that reading, `disk`, `memory` and `cpu`: it takes no new ticket and starts no build | memory: the reading against its floors |
| `hosts[].cpu_pressure` | object or null | The host's CPU pressure over the last 7 days, sampled at most once a minute: `{median, p90, samples}`; `null` with no sample, as on macOS (repos.md section 5) | cpu_readings |
| `hosts[].connected` | bool | The host can take calls: a host inside `yardd` always, a worker's while it is connected | memory: the worker's connection |
| `hosts[].since` | ms or null | Read with `connected`: when it connected, or when it went away. A host inside `yardd` is connected since this run started (`up_since`); a worker that has not connected in this run of `yardd` has none | memory |
| `hosts[].jobs` | integer or null | The host's job slots: its job cap in effect (worker.md section 6a); `null` for no cap | memory: the job slots' cap |
| `hosts[].jobs_busy` | integer | Job slots in use | memory: the job slots' count |
| `hosts[].waiting.lanes`, `hosts[].waiting.builds`, `hosts[].waiting.jobs` | integer, integer, integer | Tickets whose open row of `ticket_waits` names this host with reason `lane_cap`, `build_slot` or `job_cap`. A row with no host counts on no host | ticket_waits |
| `hosts[].worker` | object or null | `{version, build, refused, threads}`: the worker's version, the `build` its `register` named (worker.md section 2), why `yardd` refused that register (null if it did not), and the `test_threads` its latest `capacity` gave (`threads` null until one does). For a host not connected, the last it sent; `null` if it never sent one in this run, and after a restart of `yardd` only `version` and `threads` are kept. A host inside `yardd` gives `yardd`'s version and build and its own `test_threads` | memory: the worker's `register` and `capacity`; configuration |
| `hosts[].worker_token` | object or null | The host's worker token, when it needs saying: `state` is `not_issued`, `expires_soon` or `expired`, and `days`, the whole days left, comes with `expires_soon` only. `null` when a token is issued with more than 7 days left, and for a host that runs in process. The System page's host row shows one line: "Worker token not issued", "Worker token expires in <n> days" or "Worker token expired", the last in the warning colour | tokens: the `worker:<host>` rows (identities.md (A worker's token on its link)) |
| `hosts[].serves_none` | string or null | What the host's open `host:<name>:serves_none` condition names (parks.md section 1, D-820-1), as "Serves none of <repo> (no clone)" or "(only_marked)", repos joined with ", ": the host is connected with a free lane and has served none of the repos with ready tickets for 10 minutes. `null` while that condition is not open. The System page's host row shows it, "<Host>, takes nothing", in the warning colour | conditions: `host:<name>:serves_none` |
| `repo_hosts[].repo`, `repo_hosts[].host` | string, string | One entry per repo (`<owner>/<name>`) and host with a build that held a slot in the last 7 days: a conductor check or a `yard slot run` command (repos.md section 6), or with a `cache_suspect` or `worktree_build_gb` of its own. Ordered by repo, then host; none gives `[]` | builds |
| `repo_hosts[].checks_per_ticket` | object or null | `{mean, p90}`: the checks each ticket merged in the 7 days ran on this host; `null` when none merged | builds; events `merge.done` |
| `repo_hosts[].check_minutes` | object or null | `{median, p90, base_median, base_p90}`, minutes: a check's own run, and its base run; a pair nothing measured is `null`, and the object is `null` when neither was | builds |
| `repo_hosts[].slot_busy_pct` | number or null | The slot time this repo's builds held over the host's slot time available in the 7 days, percent. Available is the builds cap in effect times how long it was in effect, summed over the 7 days (repos.md section 6); held time counts only up to the cap of its stretch, so it never passes 100; `null` for a host with no cap known | builds |
| `repo_hosts[].slot_wait_minutes` | object or null | `{median, p90}`, minutes: how long a check waited for its slot; `null` with no check | builds |
| `repo_hosts[].build_peak_mem_gb` | object or null | `{median, max}`, GB: the peak of a build's process group's summed resident memory, sampled every second. A failed check's rerun and base run are builds of their own. A build that ended before its first sample is left out; `null` when none was sampled | builds |
| `repo_hosts[].slot_dir_gb` | object[] | `{dir, gb}`: each of the repo's slot directories on the host, as last read; `[]` when not read | memory: the slot directory sizes (repos.md section 3) |
| `repo_hosts[].job_builds.count`, `repo_hosts[].job_builds.slot_minutes` | integer, number | Builds jobs ran through `yard slot run` that their guard claimed, and the slot minutes they held in the 7 days | builds |
| `repo_hosts[].cache_suspect` | integer | Commits a local check on this host passed whose CI then failed a test with no flake record, in the 7 days (repos.md section 6) | events `cache.suspect`, `flake.seen` |
| `repo_hosts[].worktree_build_gb` | object or null | `{median, max}`, GB: the build output a lane worktree held when a job ended, for a repo whose builds belong in a slot (repos.md section 6); `null` when none was measured | jobs |
| `repo_hosts[].test_peak_mem_gb`, `repo_hosts[].test_disk_gb` | object or null | `{median, max}`, GB: the peak memory of a split check's test job, and the size of its test slot's checkout when its result was read, in the 7 days (ci-throughput.md section 7, measure 7); `null` when no split check ran | builds |
| `launching.on` | bool | Launching is on | memory (pause state) |
| `launching.paused_by` | string or null | Who paused: `owner`, a role, `admin` or `red-main`. The console's button is `owner`; `yard pause` is the actor the socket resolves: until tokens are enforced, the `--by` it was given, and `admin` with none | memory |
| `launching.reason` | string or null | The reason the pause was given (`{"reason"}` on the button, `yard pause --reason`): one line, at most 200 bytes. Cleared by a resume. Outlives a restart, as the pause does (settings.md) | memory, restored from the store at start |
| `launching.since` | ms or null | When launching was paused; `null` while it is on. A second pause while paused keeps it. Outlives a restart, as the pause does | memory, restored from the store at start |
| `paused_repos[]` | object[] | `{repo, by, since, reason}`, one per repo whose launching is paused on its own (settings.md (A pause for one repo)), by repo name; `[]` when none. Read only: no button sets or lifts it, and `launching` and `system.state` stay the global pause's | store `repo_pauses` |
| `stalled` | object or null | `{since, step}` when no tick of the dispatcher has finished within the limit: 5 minutes, or twice `[service] tick_secs` when that is longer (D-2603-2). With a tick running, it is set once that tick has run 5 minutes. `null` otherwise, and while paused | memory: the dispatcher's progress |
| `stalled.since` | ms | When the last tick ended, or `yardd`'s start before the first | memory |
| `stalled.step` | string or null | The running tick's step in plain words, as `long_tick.step`; `null` when no tick is running | memory |
| `merging.now` | integer | Tickets at the merge step | the events: in-flight tickets whose position, with no PR read, runs or waits at `merge` |
| `merging.waiting` | integer | Tickets whose reviews all approve and that wait on CI before the merge step | the events: in-flight tickets at the CI wait whose position would be `merge` were CI green on their head |
| `stuck` | integer | Running jobs that started longer ago than `console.stuck_minutes` in force (60 with no value) | jobs: no `state` yet, `started_at` more than `console.stuck_minutes` before now |
| `phases[]` | array | The started, unmerged tickets of every repo that are not stopped, by phase ([Phases](system.md#phases)): always the six, in the order `lane`, `writing`, `review`, `checks`, `github`, `merge` | open tickets' events and open `ticket_waits` rows |
| `phases[].phase` | string | The phase | |
| `phases[].tickets` | integer | Tickets in it now | |
| `phases[].waiting` | integer | Those of them with an open `ticket_waits` row | |
| `phases[].median_ms`, `phases[].longest_ms` | integer or null | How long the waiting ones have waited, from their open row's start to now: the middle one (the upper of two) and the longest; null with none waiting | |
| `stopped` | integer | Started, unmerged tickets that are parked or stopped by the spend brake | the events: the last record |
| `waiting[].ticket` | string | A ticket that waits on someone: parked, or open with a blocker that is not closed; or a ready ticket with no lane. A ticket parked and blocked appears once, as parked | parks, deps, the ready list |
| `waiting[].title` | string | Its title | tickets.title |
| `waiting[].kind` | `owner`, `role`, `blocker`, `ready` | `owner` when the park's taker is `owner`, `role` when it is a role, `blocker` for a ticket that is not parked and has an open blocker, `ready` for a ready ticket (open, no open blocker, no live claim, no hold) not parked. Ordered `owner` first, then `role`, then `blocker`, then `ready`, oldest first in each; the page counts the kinds itself | parks, deps |
| `waiting[].on` | string or null | The taker's name, or the open blockers' ids joined with ", "; for `ready`, the host its open wait names, null with none | the park's taker, deps, ticket_waits.host |
| `waiting[].since` | ms | When the park was written, or when the ticket was filed for a blocker; for `ready`, when its open wait opened, else when it was filed | the park's run of stops, tickets.created_at, ticket_waits.started_at |
| `waiting[].why` | object or null | Why it has not started: its open row of `ticket_waits`, `{reason, host, cause, detail, since}` as the ticket read's `waiting` gives it; null with none, as for a ready ticket before its first tick ("Not looked at yet"). A `paused` row whose pauses are all lifted reads `tick` (contracts.md) | ticket_waits |
| `waiting[].park` | object or null | For `owner` and `role` rows, `{reason, cause}`: `reason` is the park's reason in words, as the ticket read's `park.reason` gives it; `cause` is the park alert's Cause ("A stop's notice": the `summary` of the stopping job's form, else the per-reason cause, else the reason's headline), so the Parked row and the alert's headline name the same cause. `null` for `blocker` and `ready` rows | the park's last stop event |
| `mains[].repo` | string | Configured repo | configuration |
| `mains[].state` | `green`, `red`, `running` | Main's CI | memory (red-main state) |
| `mains[].note` | string or null | "main is red, so merges are held" while main is red, or "main is red; merges are not held" where the repo sets `red_main_holds_merges = false`; "the release run is red, so merges are held" while the repo's release run is red (order.md (A red release run holds merges)); "main is red and the release run is red, so merges are held" while both are; `null` while neither is | memory (red-main and release state) |
| `conditions[].name` | string | An open wait condition (parks.md section 1): `github`, `github:<repo>`, `host:<name>`, `host:<name>:disk`, `host:<name>:memory`, `main:<repo>`, `ci:<repo>` or `ci-queued:<repo>` | conditions |
| `conditions[].role` | string | The role its alert goes to | conditions.role |
| `conditions[].since` | ms | When it opened | conditions.opened_at |
| `conditions[].tickets` | string[] | The tickets waiting on it | condition_holders |
| `conditions[].alerted` | bool | Its alert is written | conditions.alert |
| `conditions[].detail` | string or null | What the alert names: a red main's failed checks, the runs a CI wait is stuck on | conditions.detail |
| `quota[].name` | string | The limit's raw name, the provider's id and the quota's key. It is shown only by a client reading a server without `service` and `limit` | `quota_readings` (Fuel) |
| `quota[].service` | string | The service the limit belongs to, for a reader: the feed's provider `name`, else made from the id (models.md section 2) | `quota_readings.service` (Fuel) |
| `quota[].limit` | string | The limit, for a reader: the feed's quota `label`, else made from the key | `quota_readings.label` (Fuel) |
| `quota[].left` | integer | Percent left; session limits with more than 10% left are omitted | `quota_readings` (Fuel) |
| `quota[].reset` | string | When it resets, in words | `quota_readings` (Fuel) |
| `quota[].resets_at` | ms or null | When it resets; null when the source gives no reset | `quota_readings.resets_at` |
| `quota[].rate_per_day` | number or null | The burn rate, in percentage points a day ("Fuel", The burn rate); null with too few readings | `quota_history` (Fuel) |
| `quota[].at_reset` | number or null | Projected percent left at reset, rounded to a whole number, below zero when it runs out; null with too few readings or no reset | `quota_history` (Fuel) |
| `quota[].runs_out_at` | ms or null | When it runs out, `now` plus `left` divided by the rate in days; null when it lasts, with too few readings or no reset | `quota_history` (Fuel) |
| `backup.last_at` | ms or null | Newest `VACUUM INTO` copy | the backup directory's newest file |
| `backup.target` | string | Where copies go, in words (no path) | configuration |
| `backup.nightly_at` | ms or null | Last nightly push that worked at every destination: the oldest of each destination's last push that worked, null while one has none; null when `backup_push` is empty | `backup_pushed` events |
| `backup.nightly_ok` | bool or null | Whether the latest push worked at every destination; null when `backup_push` is empty | `backup_pushed` events |
| `passkeys[].id` | integer | The passkey's row id, as `POST /api/passkeys/{id}` takes it; no key material | owner_credentials.id |
| `passkeys[].label` | string | The passkey's label | owner_credentials.label; live passkeys only, newest first |
| `passkeys[].kind` | `built_in`, `separate`, `unknown` | Built into the device it was made on, or a separate key or another device | the transports stored in owner_credentials.passkey at enrolment: `built_in` when they include `internal`, `separate` for any others (a phone used through the hybrid flow included), `unknown` when it holds none |
| `passkeys[].created_at` | ms | When it was registered | owner_credentials.created_at |
| `passkeys[].last_used_at` | ms or null | When it last signed | owner_credentials.last_used_at |
| `recorded_answers[].decision` | string | The answer's decision, by its name, as the retract endpoint takes it (`D-<ticket>-<n>` or `D-P<topic>-<n>`). The list holds every answer a role recorded in the owner's name that is `pending` or holds, whatever its age, and the others recorded in the last 30 days by `recorded_at`, retracted ones included; newest recorded first, with no cap (identities.md section 4a) | decisions |
| `recorded_answers[].text` | string | The owner's words, quoted | decisions.text |
| `recorded_answers[].role` | string | The role that recorded it | decisions.recorded_by |
| `recorded_answers[].said_at` | ms | When the owner said it | decisions.said_at |
| `recorded_answers[].recorded_at` | ms | When the role recorded it | decisions.at |
| `recorded_answers[].topic` | integer or null | The topic it answers, as its root post | decisions.topic |
| `recorded_answers[].retracted` | bool | The owner retracted it | decisions.retracted_at |
| `recorded_answers[].holds` | bool | `state` is `holds`: it is live (not `pending`, `used`, `expired`, `ended` or retracted) and no later owner answer is on its subject, console or in session, by when the owner said it. The same rule `yard read --decisions` marks by (identities.md section 4a) | decisions, decision_events, posts |
| `recorded_answers[].asked` | string or null | What the owner was asked, in the words used (`--asked`, or filled from the question); null on a record written before records had lives | decisions.asked |
| `recorded_answers[].covers` | string or null | The action, its target and any bound the answer covers; null on a record written before records had lives | decisions.covers |
| `recorded_answers[].life` | string | `once`, `until` or `standing` | decisions.life |
| `recorded_answers[].until` | ms or null | The time an `until` record holds to; null for any other life | decisions.until_at |
| `recorded_answers[].ends_when` | string or null | The event that ends a `standing` record, in the owner's words | decisions.ends_when |
| `recorded_answers[].keep_list` | string or null | The keep-list item it approves: once confirmed, or at once and for its recorder only when no other role is to act on it (identities.md section 4a) | decisions.keep_list |
| `recorded_answers[].state` | string | `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`, read now. A `pending` one counts in `GET /api/nav`'s `needs_you` and shows "Confirm" and "Not what I said"; one that holds shows "Not what I said" and "End"; any other shows no button | decisions, decision_events |
| `recorded_answers[].for` | array of strings | The roles that must act on it (`--for`), each alerted | decisions.for_roles |
| `trouble[].kind` | `unstarted`, `untriaged`, `push`, `backup_push`, `backup_push_stale` | `unstarted`: a role's posts started nothing. `untriaged`: a thread the owner started with no `to` is still unplaced and no role is tagged in it an hour after it opened. `push`: a device's notifications are failing. `backup_push`: the last nightly push to a destination failed. `backup_push_stale`: no nightly push has worked at any destination for 25 hours | configuration, posts, triage_notes, push devices, backup pushes |
| `trouble[].role` | string or null | `unstarted`: a role with `activations` on and no `max_tokens_per_day` that has posts to it which started nothing; a role with none is left out. `untriaged`: the triage role. Every other kind: `null` | configuration, posts |
| `trouble[].count` | integer | `unstarted`: posts to it from anyone but the owner that started no activation and still count: a post stops counting once the role writes any later post in that post's topic. `untriaged`: 1. `push`: the devices failing. `backup_push`: the destinations whose last push failed. `backup_push_stale`: 1 | posts, push devices, backup pushes |
| `trouble[].since` | ms | `unstarted`: when the first of them was written. `untriaged`: when the thread opened. `push`: when the longest-failing device began to fail. `backup_push`: the earliest, over the failing destinations, of the first failure since the last push that worked. `backup_push_stale`: the last push that worked, or the first push when none has | posts.at, push devices, backup pushes |
| `trouble[].topic` | integer or null | `untriaged`: the thread, as its root post. Every other kind: `null` | posts |
| `running[].ticket` | string | A ticket with a job running or a lane held and not parked: each ticket taking a lane, on every host, and each waiting on GitHub's checks without one; not one waiting at its merge without a lane | the lane cap's own count, as `hosts[].lanes_busy`, with `hosts[].lanes_released` |
| `running[].title` | string | Its title | tickets.title |
| `running[].group` | string | Its group (System, "A group"): the words of its title before its number when the title reads `<words> <n>: <rest>`, else its repo's name | tickets.title, tickets.repo |
| `running[].step` | string | Where it is, in a few words, as `tickets[].position` says it for a ticket in flight; every running member of a group (Running members) | `position()` |
| `running[].host` | string | The host it runs on | slots.host |
| `running[].since` | ms | When its newest job still running started; else its newest run; else its last record | jobs.started_at, runs.started_at, events.at |
| `running[].stuck` | bool | A job of the ticket that has not ended started longer ago than `console.stuck_minutes` in force: the ticket `stuck` counts. The page names it in Needs attention and opens it | jobs: no `state` yet, `started_at` more than `console.stuck_minutes` before now |
| `roles_running[].role` | string | A role with an activation running: one entry per running activation, oldest first | activations |
| `roles_running[].topic` | integer or null | The thread it works in, as its root post: its subject's topic or the topic of its subject post; `null` for an activation no thread started | activations.subject |
| `roles_running[].title` | string or null | That thread's title; `null` with no thread | posts |
| `roles_running[].machines` | object | Immutable actual route and selected snapshot, delivery and blocking state, as specified above | role placement reads |
| `roles_running[].machines.selected_host`, `roles_running[].machines.actual_host` | string or null | Actual requires recorded start and a route; legacy rows with no route stay null | activation_placements, role_routes |
| `roles_running[].since` | ms | When it started | activations.started_at |
| `version` | string | The version of `yardd` | the build |
| `up_since` | ms or null | When this run of `yardd` started; null before any run is recorded | yardd_runs.started_at |
| `deployed` | object or null | `{at}`: when the running version was deployed, the `started_at` of the earliest run with that version; null as `up_since` | yardd_runs.version, yardd_runs.started_at |
| `draining` | object or null | `{jobs}` while a deploy of yard is at its drain step (worker.md section 9a): no new job or build starts, and `jobs` is how many started jobs it waits for. Each job counts once, on every host and review worker; a check, which runs on through the deploy, a queued job and a role's helper job do not count. Null at every other step and with no deploy | store `deploys`, jobs |
| `db_bytes` | integer | The database's size in bytes | the store's pages |
| `silent[].role` | string | A silent role (System, "A silent role"): a post it was sent has waited longer than `[console] silent_minutes` with no later post from it in any thread and no later use of its token (a command over the socket) (t-832). An owner's reply does not count against a role it did not go to (t-3019). Oldest first | posts, subscriptions |
| `silent[].since` | ms | When the oldest such post was written | posts.at |
| `role_machines[].role` | string | One entry per role yard knows, in the order of `GET /api/roles` | config |
| `role_machines[].default_host` | string or null | The machine its new work goes to; null for a role with a `hosts` list, whose entry also has that list as `hosts`, string[], first choice first | role_defaults, config |
| `start_command` | string or null | `[console] start_command`, the command that starts `yardd`; null with none set, and the page then names no command | configuration |

With no subscription visible in the quota read, `quota` is `[]` and the app shows "Not known".
Session limits with more than 10% left are omitted; at 10% or less they are served.
Other limits are always served.
Readings, history and model picks still use session limits.
`quota[]` is ordered by `service`, ignoring case (names that differ only in case stay apart, so each one's limits are together), and within a service by the limit's length: session, daily, weekly, monthly, then any other by `limit`.
The length is read from the key's part after the last ":", in any case.
The order does not move with use.
System lists each open condition with its age, its role and how many tickets wait on it, and says "None" when there is none.

System states each `unstarted` entry at the top as "<Role> has no daily budget: <count> posts to it since <time> started nothing."
It leaves the list when its count reaches zero or the role gets a `max_tokens_per_day`.
System states each `untriaged` entry at the top as "<Role> has not placed a thread you started at <time> or brought anyone in.", linking to the thread.
It leaves the list once the thread is placed (its `work` is set or a placement `event` exists, so `--general` counts) or a role is tagged in it (a reply from the triage role alone does not clear it, and a duplicate, which is not placed, stays); it opens no thread and does not repeat.
`system.state` does not change for either.

System shows each passkey with its kind in words: "Built into this kind of device", "Separate key or another device" or "Not recorded".
Whenever one is live it offers "Add another passkey", which opens `/enrol`.
An enrolment code comes from `yard owner enroll` on the host or, once built, from a signed-in device (Passkey, A code for another device): there it is issued only after a fresh passkey assertion for that request, even with `signed_writes` off, and never to a session alone, so a stolen session cookie cannot become a passkey.

### GET /api/rounds

Fix rounds and their causes over the tickets whose `merge.done` is in the last `days` days (review-rounds.md, section 1e).
Fixture: `fixtures/rounds.json`.
`?days=<n>`, a whole number from 1 to 90, default 7; any other `days` answers 400.
System reads it only for its "Rounds and waits" fold ([Rounds and waits](system.md#rounds-and-waits)), and the paragraphs below on what System shows of it are what that fold holds.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `tickets` | integer | Tickets counted | `merge.done` in the window |
| `per_ticket[].rounds` | `0`, `1`, `2`, `3`, `4+` | Fix-round bucket, as a string | |
| `per_ticket[].tickets` | integer | Tickets with that many fix rounds | `fix.done` per ticket |
| `fix_ci_rounds` | integer | Rounds at the `fix_ci` node of the tickets counted: each `fix.done` of node `fix_ci`, each `fix_ci.flake` and each `fix_ci.blocked` is one (ci-throughput.md, section 7, measure 3). Over `tickets` it is the rounds per merged ticket | `fix.done`.node, `fix_ci.flake`, `fix_ci.blocked` |
| `by_cause[].cause` | string | A finding cause | findings.cause, NULL read as `implementation` |
| `by_cause[].rounds` | number | Fix rounds given to the cause, one decimal place: a round sent `n` findings gives 1/`n` to each one's cause. Most rounds first | `fix.done`.findings |
| `by_cause[].share` | integer | The cause's share of every fix round in the window, in whole percent. A round sent no findings (a CI fix) counts in the whole and in no cause, so the shares may sum to less than 100 | as above |
| `description_notes[]` | `{filer, notes}` | Missing-part notes sent in the window, per filer, most first (descriptions.md, section 3); by note time, not by merge | posts |
| `park_moves[]` | `{reason, from, to, moves}` | `yard park move` per reason and pair of roles in the window, most first (parks.md, section 5) | `park.moved` |
| `parks[].reason` | string | A park reason. Most parks first (parks.md, section 5). A `spend.stopped` is no park here | `parked`.reason |
| `parks[].count` | integer | Parks with the reason that began in the window, on a merged ticket or not; by park time, as `description_notes`. A second `parked` record while the ticket is parked is the same park | as above |
| `parks[].median_secs` | integer | Median length, whole seconds, nearest rank: from the `parked` record to its `unparked`, `close.requested` or `after_merge.done`; an open park runs to now | `unparked`, `close.requested`, `after_merge.done` |
| `parks[].p90_secs` | integer | 90th percentile length, as above | as above |
| `parks[].repeat_share` | integer | Repeats over `count`, whole percent as `by_cause[].share`: a repeat is a park whose ticket had an earlier, ended park with the same reason, at any time | events |
| `parks[].total_secs` | integer | The lengths summed, whole seconds, as `median_secs` measures each: the ticket-hours parked with the reason (`ci_failed`'s is measure 3 of ci-throughput.md, section 7) | as above |
| `waits[].condition` | string | A wait condition (parks.md, section 1). Longest open first | condition_spans.condition |
| `waits[].opened` | integer | Times it opened in the window; a span counts whole in the window it opened in, one that opened before the window is not counted (parks.md, section 5) | condition_spans.opened_at |
| `waits[].open_secs` | integer | Whole seconds the spans that opened in the window were open, each to its close or, if open, to now, even past the window's end; nothing is clipped | condition_spans |
| `waits[].peak_tickets` | integer | The most tickets it held at once, over the spans that opened in the window, each its own peak; never a peak from before the window | condition_spans.peak_tickets |
| `waits_from` | ms | Where the wait record starts for this window: the latest of the window's start, the time `condition_spans` was added and the time the daily delete last cut at. No wait time before it is counted | migrations.applied_at, condition_spans_cut |
| `held[].reason` | string | Why tickets waited, a reason of `ticket_waits` (worker.md, section 6b). Largest `total_secs` first | ticket_waits.reason |
| `held[].host` | string or null | The host in question; null when the reason names none | ticket_waits.host |
| `held[].tickets` | integer | Distinct tickets that waited for it in the window | ticket_waits.ticket |
| `held[].total_secs` | integer | Whole seconds waited, each stretch clipped to the window and an open one counted to now | ticket_waits.started_at, ended_at |
| `held[].median_secs` | integer | Median clipped stretch, nearest rank | as above |
| `held[].p90_secs` | integer | 90th percentile clipped stretch, nearest rank | as above |
| `held[].peak_tickets` | integer | The most tickets waiting for it at once in the window | as above |
| `held[].lane_secs` | integer | The part of `total_secs` spent by tickets whose claim held a lane | ticket_waits.holds_lane |
| `unseen_secs` | integer | Whole seconds from `held_from` to now that no run of `yardd` recorded (from its first tick to the last time it was seen) | yardd_runs |
| `blocked[].ticket` | string | A ticket that blocked others in the window (parks.md, section 5a). Longest `sole_secs` first | ticket_blocks.blocked_by |
| `blocked[].title` | string | Its title | tickets.title |
| `blocked[].state` | string | Its state now | tickets.state |
| `blocked[].tickets` | integer | Distinct tickets it blocked in the window | ticket_blocks.ticket |
| `blocked[].total_secs` | integer | Whole seconds of its rows, each cut to the window and to `blocked_from`, an open one counted to now | ticket_blocks.started_at, ended_at |
| `blocked[].sole_secs` | integer | The part of `total_secs` in which it was the blocked ticket's only open blocker: an upper bound on what a new cut would win back | as above |
| `blocked_from` | ms | Where the record of `blocked[]` starts for this window: the latest of the window's start and one mark, set by the migration and moved forward only by the daily delete | ticket_blocks_from |
| `held_from` | ms | Where the record of `held[]` starts for this window: the latest of the window's start, the first run's start and the time the daily delete last cut at | yardd_runs, ticket_waits_cut |
| `unassisted.count` | integer | Tickets merged in the window with no park and no hand between claim and merge (parks.md, section 5 lists the records that count as a hand, a role's decision post among them) | events and decision posts between the first `claim.done` and `merge.done` |
| `unassisted.total` | integer | Tickets merged in the window, as `tickets` | `merge.done` in the window |

System shows `by_cause` over the last 7 days as one table, "Fix rounds by cause, last 7 days": cause, rounds, share; with no fix round in the window (every `per_ticket` bucket but `0` empty) it says "No fix rounds in the last 7 days."; with rounds but an empty `by_cause` (each was a CI fix sent no finding) it says how many tickets needed fix rounds and that none has a cause.

System puts "Merged with no help, last 7 days: <count> of <total>" beside that table (parks.md, section 5), then "Parks, last 7 days" (reason, parks, median, 90th percentile, repeated) and "Wait conditions, last 7 days" (condition, opened, time open, most tickets), each "None."
when empty.
Durations print as minutes or hours.
When `waits_from` is later than the window's start, the waits table says "since <date>".

Before it, System shows "Where waiting went, last 7 days" from `held[]`: reason (with "on <host>" when it names one), tickets, total, median, 90th percentile, most at once and holding a lane, largest total first, then a last line "Not recorded" with `unseen_secs`.
With `held[]` empty it says "No ticket waited in this window."
and the time not recorded.
When `held_from` is later than the window's start, the heading says "since <date>".
A note under it links to the parks report, since parked, held and blocked tickets are not in the table.

Under it, System shows "Blocked on a ticket, last 7 days" from `blocked[]`: blocking ticket (its id, linking to it, and title), state, tickets, total and "Only blocker (upper bound)", "None."
when empty.
It shows ten rows; when `blocked[]` has more, a "Show all <n>" button under the table opens the rest in place from the rows already read, and "Show fewer" puts it back.
The open state is the page's alone and is not kept.
When `blocked_from` is later than the window's start, the heading says "since <date>".
