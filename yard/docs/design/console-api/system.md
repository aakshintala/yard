## System

### The System panel

The "System at a glance" glyph beside Settings opens the System panel without changing the place, thread, scroll position or draft.
From 900 points it is a popover anchored to the glyph; under 900 it is a sheet sliding up.
Escape, a press outside, the glyph again or a downward swipe on the sheet closes it and returns focus to the glyph.
Opening it moves focus into the panel.

In order it holds "System" and the capitalised state word, green for Running, warning for Paused and danger for Stalled; Needs attention rows only when present; Fuel; Machines; and "Open full page", which closes the panel and opens System.
Fuel and Machines each have a full-width box with a one-point muted border, 10-point corners and 12-point side padding, even when empty.
Their headings and Needs attention use body-medium base ink; System is one step larger.
Needs attention shares the page's words, order and targets: a press closes the panel and opens its ticket, thread or tab, focusing what opened; a row without a target is plain text.

Fuel groups limits by service in the server's order, indenting each limit and its second line 12 points under the service heading.
Each limit shows its name, percentage left and short time to reset (such as "6d", "3h" or "40m"), empty when unknown.
The watch mark follows the name when it runs out before reset.
A second line shows the rate as "<r>% a day" in quiet ink and, when it runs out first, ", runs out <day and part>" in watch ink; with no rate there is no second line.
A screen reader hears the rate.
An older console without service and limit fields shows `name` without groups or indentation.
Machines lists each host by its display name, its mark and its lanes and builds in use and limit under "Lanes" and "Builds".
A connected host has a good mark, or a watch mark and the screen-reader words "needs watching" when past a guard or serving none.
A disconnected host has the bad mark and "Not connected" in place of figures.
A zero limit with none in use reads "Off".
The percent-left figure is green when it lasts, warning when it runs out above 10%, danger when it runs out at 10% or less or a known runway has 0% left, and base ink when unknown.

The panel shares the page's last successful `GET /api/system` read by origin, and draws it immediately on opening.
It reads on opening only if there is no kept read or it is at least 60 seconds old, and while open reads again when the kept read reaches that age; it does not poll while closed.
A read already out is allowed to finish after closing, and opening waits for it rather than starting another.
Answers for an address no longer in use and answers older than the kept read are discarded.
At 60 seconds old, or after a failed read, the figures say "as of <time>" beside the state word.
A failed read retains the figures and offers Retry; with no kept read it says "Could not read System" with Retry.
Loading appears only with no kept read and a read underway.
New figures replace old ones without moving focus or scroll.
"Open full page" is always there.
It scrolls inside itself when tall or at the largest text size, keeping "Open full page" reachable.
The keyboard reaches the glyph and every panel control, and a screen reader hears each line as one sentence, including the full service and limit name and the reset time in words.

### The full page

The look: `mocks/mac/mock-fuel.html`, with Fuel.

System answers three things in order: is anything wrong, what is it doing, what runs out first.
Every line of the page starts at one left edge.
From 900px it is a card beside the left column, at most 860px wide.
The Machines tab shows a rented host's state as asleep, waking or up, and its current month's cost against its limit; it gives the disk's retention date when known.
A rented host recorded down is shown as disconnected, not as waking.
An asleep host is not a fault and is excluded from connected and missing counts wherever they are shown.
A missing rental field from an older yardd leaves the existing host presentation unchanged.

| Part | Rule |
|---|---|
| The head | "System", the state in one word, and a ⋯ menu that holds "Pause Yard…", with the Pause sheet. The word and the status sentence come from the same read |
| The head, block and tabs | Under the head, on every tab: the status block (the status sentence with Resume while paused, the vitals, and while `yardd` is not answering the "Start it on" line), then five tabs, "Overview", "Work", "Machines", "Fuel" and "Reports", drawn as the ticket page's ([The ticket page](tickets.md#the-ticket-page)) and scrolling with the block as the ticket page's head does |
| The tabs | System opens on Overview when the app starts. The open tab is kept while the app runs: through leaving System and coming back. Work, Machines and Fuel show a count beside the name, the tickets, machines and subscriptions each lists; a zero is left off. Reports shows none. A row of tabs wider than the page scrolls sideways. A link to a section opens the tab that holds it |
| What each tab holds | Overview: Needs attention, then "At a glance" ([At a glance](#at-a-glance)), then "Version", the facts line (or "Version not known"). Work: Work, then "Phases" ([Phases](#phases)), then the "Rounds and waits" fold. Machines: Machines, then the "Check times by repo" fold. Fuel: Fuel. Reports: [Reports](settings-reports.md#reports) |
| A tab with nothing | It says so in one line: "Nothing is running.", "Nothing is parked." or "Nothing waits for a lane." in Work, "No machines." in Machines, "Not known" in Fuel |
| The Pause sheet | Title "Pause Yard". The line "Nothing new starts; running jobs finish." One single-line field labelled "Why (optional)", 200 bytes at most; over the limit the line under it reads "At most 200 bytes" and Pause is off. Buttons "Cancel" and "Pause". The reason is optional, as `POST /api/actions/pause` and Resume's rule treat it. The console's Pause sheet and the app's are this one (D-304-1) |
| The status sentence | One sentence led by its status mark. Running with no trouble: "Yard is running." With trouble: "Yard is running, with <n> things to watch", and with one, a colon and that one's sentence. Paused: "Yard is paused: <who> paused it <why>. Nothing new starts; running jobs finish.", with Resume beside it; with no reason, "Yard is paused: <who> paused it. Nothing new starts; running jobs finish." Stalled (`stalled` is not null), with the bad mark, in place of the running sentence: with no tick running, "Yard has stopped starting work. Its last check for work finished <time>."; with one running, "Yard's last full check for work finished <time>. The one running now is at: <step>." `yardd` not answering wins, then paused (D-2603-2) |
| The vitals | One line under it, each a status mark and a few words: how long `yardd` has been up; main, "main green" or "main red in <repo>"; the backup's age, watch past 2 hours and bad past 3 or failed; "<n> machines connected", or "<k> of <n> machines connected" as bad, with "machine" instead of "machines" when <n> is 1; and, only when there is one, "<role> silent <time>" as watch. An item and its mark never part at a wrap |
| A silent role | A role is silent while a post it was sent has waited longer than `[console] silent_minutes` (an operating setting, 10 to 1440, default 120, one limit for every role) and the role has written no post in any topic and run no command over the socket since it was sent. A later post or command clears every owed post older than it, whether or not it answers that post (t-832). Posts are ordered by id; a command is stamped to the millisecond only, so one in the same millisecond as an owed post does not clear it (D-832-2). A role sent nothing is idle and never silent. The time shown is the oldest such post's age |
| The facts line | Quiet: "<version>, deployed <time>, <size>": the version, when it was deployed, and the database's size. It names no one as the deployer |
| Trouble | A red main, by repo. A job running longer than `console.stuck_minutes`, by ticket. A host that is not connected. A host past its disk or memory guard. A backup that failed or is over 3 hours old. A nightly push that failed at a destination, until a push there works, or with no push that worked at any destination in 25 hours (`trouble[]` kinds `backup_push`, `{count, since}`, and `backup_push_stale`, `{since}`). Each `trouble[]` entry the read gives, and only `conditions[]` entries named `main:<repo>`, `host:<name>`, `host:<name>:disk` or `host:<name>:memory`; these join an existing row about the same trouble or make their own. Other conditions, including unknown names, are handled by roles and do not count here or in the status sentence. A trouble sentence links to its ticket or thread when it has one |
| Needs attention | A card of rows, worst first: each trouble and at most one row for why no new work starts. While `draining` is true that row is "Deploying: waiting for <n> jobs to finish" ("1 job"), <n> being `draining.jobs` and not the hosts' `jobs_busy`, which leaves out checks and a review worker's jobs, or "Deploying" alone with none, whatever the limits; it has no second line, and stays until the deploy leaves its drain step. Otherwise, when every connected machine's lane limit is 0, it is "No new work is starting: every machine's lane limit is 0", with "<n> lanes still finishing" ("1 lane") under it while any are in use on them; when only every connected machine's job limit is 0, it says "job limit" and "<n> jobs still finishing". A machine with no job cap has no job limit of 0. It opens the Machines tab. A row holds its mark, what is wrong, and, where there is one, a line of what is being done or what it holds up, and opens its ticket, thread or tab: a row about a machine opens Machines. Full lanes and subscriptions that run out early add no row; Fuel, its panel block and At a glance still show runway. Any place that names a limit outside its service's group names it in full, "<service> <limit>"; a server without `service` and `limit` gives `name`. With none: "Nothing needs attention." Nothing here reaches Inbox |
| Machines | One block per host, in one column: its name and whether it is connected, then a line each for Lanes, Builds, Jobs, Disk, Memory, Worker when it is drawn (D-1542-1), and Roles (app.md, Role machines). Lanes, Builds and Jobs are a filled dot for each one in use, above the limit too, then a ring for each free slot, with no figures: the dots are the count. A limit of 0 with nothing in use reads "Off". The line's accessible name and tooltip give them, "<u> lanes in use, limit <c>, <n> tickets waiting". While `hosts[].lanes_at_merge` is above 0, "<n> waiting to merge" stands under the Lanes dots, in the quiet colour; those tickets hold no dot. Filled dots are the good colour, full or not: full lanes are what a busy yard looks like. They turn the watch colour only while tickets wait for that resource, with "+<n> waiting" after them. Disk and Memory are a status mark and "<n> GB free": bad past the host's floor (`hosts[].past`), watch within twice it. The Worker line is drawn only when the worker's version differs from `yardd`'s or it has trouble: `hosts[].worker_token` is not null (identities.md (A worker's token on its link)), `hosts[].serves_none` is not null, or `worker.refused` is not null. It is then the worker's version and thread count, under them the token's line with the watch mark, or the bad mark once expired, and `serves_none`'s and `refused`'s words with the bad mark. With the line not drawn, neither the version nor the thread count is shown |
| Machines at every width | One column at every width. In a block the label sits in a fixed-width column on the left. The value sits to its right, and its dots wrap within it. "+<n> waiting" sits in a fixed-width column at the row's right, kept empty while nothing waits, so its coming and going moves nothing: no row wraps into another and no row changes height. Nothing scrolls sideways |
| Check times by repo | One fold under the blocks, "Check times by repo". It starts closed when the app starts, and is then kept as the open tab is. Open, it holds one row per entry of `repo_hosts[]`: "<repo> on <host>", then "check <median> / <p90> min" and "slot wait <median> / <p90> min", leaving out a pair that is null. A row opens to every field of its entry as a label and a value, one per line, at both widths: repo, machine, checks per ticket, check, base run, slots busy, slot wait, peak memory, slot directories, job builds, stale-cache passes, worktree builds, test memory and test disk. A pair reads "median / p90" (checks per ticket "mean / p90"; peak memory, worktree builds, test memory and test disk "median / most"), with its unit in the label (min, GB, %). A field with no data shows "–". With no entry the fold shows one line: "No checks in the last 7 days". Nothing scrolls sideways (D-1542-1) |
| A machine not connected | Its block holds one line: the bad mark, its name and "not connected since <time>". Under it, only the Worker line, when the rule above draws it, from the last the worker sent. The vitals count it, and Needs attention has a row for it saying what its lanes hold up |
| Work | A heading with "<n> running, <m> parked, <k> waiting" and a switch between the three lists, Running first. A row is two lines: the ticket's id, its title and a time (for Running the time so far, for Parked the park's age, for Waiting how long it has waited, where the read gives it), then on a second, quieter line, for Running the step and the host; for Parked the cause and the role; for Waiting why it has not started. Parked is newest first. Waiting is every ready ticket that has no lane. Above the lists, when `ready_any_lane` is positive, plain quiet text says "<n> ready and waiting for any lane.", once across all machines, never as Needs attention. A row opens the ticket |
| Fuel | A heading with "<k> of <n> run out before their reset". The rows of one service stand indented 12 points under its name as a heading, without moving the right edge. One row per limit, stacked the same at every width: the limit's name alone and "resets <day>"; under them the runway; under that "<n>% left", the rate "<r>% a day" when known, and the outcome. A row stops at the page's 860px column, so the bar is not stretched across a wide window (D-1542-1). Rows keep the server's order (`quota[]`). A screen reader hears each row under the limit's full name, "<service> <limit>", and its rate when known. A server without `service` and `limit` is drawn with no headings, each row named by `name`. No tooltip or screen reader words hold a raw id or key when the names are there |
| The runway | A bar of how much is left: "<n>% left" fills <n>% of it over the empty track, so 0% has no fill, 100% fills it and 1% still shows. The fill and percent-left figure are green when it lasts, warning when it runs out above 10%, and danger when it runs out at 10% or less or a known runway has 0% left. With an unknown runway the figure stays base ink and the fill stays faint. The outcome reads "lasts, <n>% to spare" when it lasts; when it runs out first it reads "runs out <day and part of day>, <n> days early" in watch ink after the watch mark, so colour is not the only sign. With too few readings the fill is in a neutral colour and the row has no outcome. The row's tooltip gives the burn rate |
| `yardd` not answering | When a read fails, the page keeps its last read without a warning until three consecutive reads fail, including a 503 busy or a pull to refresh. It retries after one second, then two, then on the page's schedule; any read that lands resets the count. Once `yardd` answers again, the page clears the down and last-known marks and draws the new read, including changes made while it was stopped. With no read landed yet, it shows Loading until the third failure, then "Could not read System". After the third failure the sentence is bad: "yardd is not answering since <time of the first failed read>. Nothing is running." The vitals become "Last known at <time>" and the last readings with the last-known mark, in the quiet colour, without the uptime or a silent role: the page does not claim what it cannot know. Under them: "Start it on <host> with `<command>`. The <n> running jobs pick up where they left off.", <n> the job slots in use across the last read's hosts (`hosts[].jobs_busy`), not its `running[]` rows, which are tickets; with none in use the sentence ends after the command; the command from `[console] start_command` (a kept setting; with none the line names no command). The block is drawn so on every tab. Needs attention is not drawn, and "At a glance", dimmed, and "Version" each say "as of <time>". Machines, Work and Fuel keep their last values, dimmed, each summary ending "as of <time>" |
| Not here | Passkeys, backups, recorded answers, settings, restart and stop. They are in Settings. A failed backup is still a trouble sentence |

### At a glance

Overview's one line each for Work, Machines and Fuel, saying how each stands (D-1498-1, D-1543-1).
A row is the tab's name over its line, and a press opens the tab.
It is drawn whatever Needs attention holds.

| Line | Rule |
|---|---|
| Work | "<n> running, <m> parked, <k> waiting", as Work's heading |
| Machines | The lanes in use, then one thing about the machines: "22 of 22 lanes in use" and "disks and memory fine". With no machine, "No machines." |
| Lanes | Both figures add up connected machines only, since a machine that isn't connected can take no work and its old readings are not used. With none connected the lanes part is left out. The Machines tab keeps its own figures |
| Not connected | Comes before any disk or memory trouble: "<machine> isn't connected", the first by name. Its old readings are not used |
| Disk and memory | Only a machine past a limit, or near one as its block marks it, counts: no other limit is made. The worst is said, "<machine>: <n> GB disk free" or "<machine>: <n> GB memory free": past before near; then disk before memory, since a full disk stops work; then the least left as a share of that limit; then the machine's name |
| More than one | ", and 1 more" or ", and <n> more" counts the other machines in trouble, not connected or past or near a limit. A machine is counted once |
| A missing reading | A connected machine missing either reading is never called fine. If the reading it has is past or near its limit, it is in trouble by that reading. Otherwise, with no trouble elsewhere, the line says "no reading from <machine>": the first by name, then ", and <n> more" for the others missing one |
| Colour | The one the machine's block uses for that state: the bad or watch mark for a disk or memory, the bad mark and the bad ink for not connected, the faint ink for no reading |
| Fuel | A subscription runs out when Fuel's heading counts it: "1 of 4 runs out before its reset" or "2 of 4 run out before their reset", with the watch mark and ink its rows use. One is unknown when it has no projection at reset (`at_reset` null: too few readings, or no reset), and "All" is never said over one. With none running out: "no estimate for 1 of 4" while any is unknown, else "All 4 last until they reset", or with one subscription "Lasts until it resets". With some running out, the unknown ones are not said: the tab shows them. With no subscription, "Not known" |

### Phases

A section of the Work tab headed "Phases", for all repos together: where tickets pile up (t-2911).
One line each for "Lane or next job", "Writing and fixing", "Review", "Checks", "GitHub tests" and "Waiting to merge": the tickets in it now and "<m> waiting", followed with any waiting by ", median <time>, longest <time>".
Under them "<n> stopped".
A server without `phases` draws no section.
It reads and shows; it limits nothing.

| Item | Rule |
|---|---|
| Which tickets | Every open ticket the claim step has taken and that has not merged. A ticket never claimed is in no count, and neither is a closed one |
| Stopped | One whose last record is a park or a spend stop. It is counted in `stopped` and in no phase |
| Lane or next job | Its open wait's reason keeps its next job from starting: `lane_cap`, `outranked`, `repo_lanes`, `open_prs`, `job_cap`, `memory`, `disk`, `cpu`, `host`, `host_waking`, `host_spend`, `no_tools`, `paused`, `sweep`, `spend`, `backoff`, `no_model` or `dispatch_stopped` (worker.md 6b) |
| Waiting on CI | A ticket whose open wait is `ci` or `ci_queued` is in GitHub tests, whatever its derived step: the events alone do not show that CI is still running |
| The other five | Any other ticket is where its step is, derived as the ticket list derives it, with no PR read. Writing and fixing: questions, diagnose, plan, plan verify, build, fix, merge main. Review: review, verify. Checks: check, command, so the build-slot queue of a check is here, and that of a build or fix under writing. GitHub tests: push, open PR, wait CI, rerun CI. Waiting to merge: merge, after merge. Where a pipeline runs checks beside reviews, the ticket is at the first of them with no result |
| Waiting | The ticket has an open `ticket_waits` row. A ticket with a model job running has none |
| The read | The same one pass over the open tickets' histories as `merging`, and the open waits read once for the host counts: no closed ticket's history, and nothing read twice for this |

### Rounds and waits

The rounds report ([GET /api/rounds](read-system.md#get-apirounds)) is folded under one row at the end of the Work tab, "Rounds and waits" (D-1498-1, D-1541-1).
It is drawn whatever Running, Parked or Waiting switch is on, also when that list is empty, and is not in the tab's count.

| Item | Rule |
|---|---|
| Opening | A press opens the report in place, as it is, with its period. The fold starts closed when the app starts, and is then kept as the open tab is. A link to the report opens Work with the fold open |
| Reading | The report is read when the fold is opened, and again with each refresh of the page while the fold is open and Work is the open tab. Closed, or with another tab open, it is not read. Opening it again shows the last report at once and reads anew |
| Loading and failing | With no report yet the fold says "Loading", and after a failed read "Could not read the rounds report" with "Try again". A failed re-read keeps the last report, each section saying "as of <time>" |

### Fuel

Quota is the fuel yard burns to do work; spend is what work cost, in dollars, and the two are reported apart.
Yard checks fuel before it starts work; the gauge informs and asks nothing, and nothing about fuel reaches Needs you.

| Item | Rule |
|---|---|
| Readings | `yardd` records a reading per subscription from the quota source (models.md section 2) at most every 15 minutes in `quota_history` (`provider`, `quota_key`, `at`, `percent_left`, `resets_at`), kept 30 days. It is a table of its own because `quota_readings` holds each provider's current reading, which picks read and each feed read replaces. A provider's own reading (its tightest limit) is not recorded: the limit it follows can change between reads |
| The burn rate | Over the readings of the last 24 hours, in order: the sum of each drop from one reading to the next, where a rise (a reset) counts as zero, divided by the hours the readings span and multiplied by 24. Projected at reset: `percent_left` minus the rate times the days to `resets_at`. Below zero, it runs out in `percent_left` divided by the rate, in days |
| Too few readings | With fewer than two readings in the window the row shows its bar and "<n>% left" alone: no rate, no outcome, and the row is not counted as running out |
| What the app derives | The heading's count is the rows whose `runs_out_at` is set. Fuel's warning bar and Overview use this same service projection, not a recalculation from the burn rate rounded for display. "lasts, <n>% to spare" is `at_reset`. "<n> days early" is `resets_at` minus `runs_out_at`, rounded down to whole days, and "less than a day early" below one. The panel and Fuel tab show `rate_per_day` to one decimal with a trailing ".0" dropped, as "<r>% a day"; the tooltip stays. `reset` stays for the frozen page; the app formats `resets_at` itself |

### The read

`GET /api/system` (fields under "Read endpoints") also gives:

| Field | Rule |
|---|---|
| `running[]` | `{ticket, title, group, step, host, since}`, one per ticket with a job running or a lane held and not parked |
| `roles_running[]` | `{role, topic, title, since, machines}` |
| `version` | The running version |
| `up_since` | This run's `started_at` |
| `deployed` | `{at}`, the `started_at` of the earliest run with the running version, which `yardd_runs` (worker.md 6b) records as `version` when a run starts |
| `db_bytes` | The database's size |
| `silent` | `[{role, since}]` |
| `role_machines` | `[{role, default_host, hosts}]`, where each role's new work goes, as "Role machine fields" says; `hosts` is left out for a role with no list |
| `start_command` | Null with none set |
| On each of `hosts[]` | `connected`, `since` (when it connected, or when it went away), `jobs` (its job slots), `jobs_busy`, `waiting: {lanes, builds, jobs}` (distinct tickets whose open `ticket_waits` row names the host with reason `lane_cap`, `build_slot` or `job_cap`; a row with no host counts on none) and `worker: {version, build, protocol, refused, threads}` (for a host not connected, the last it sent, null if never) |
| `ready_any_lane` | Additive integer: distinct unplaced tickets with an open capacity wait (`lane_cap`, `job_cap` or `outranked`) and no host, ready for any lane. A new unplaced capacity wait names a host only for a host-marked ticket or when exactly one configured host passes `serves()`, the repo's kind rule and `mark_bars()`; full lanes do not restrict eligibility. Placed waits are unchanged. Older servers omit it, read as zero. |
| On each of `waiting[]` | `why`: the ticket's open `ticket_waits` row, `{reason, host, cause, detail, since}`, which the page words from worker.md 6b's reasons, null before its first tick ("Not looked at yet") |

`waiting[]`, `passkeys[]`, `backup` and `recorded_answers[]` stay in the read.
There is no `merged_today` and no `quota_warn_pct`.

A ticket's group, as `running[].group` and the ticket read's `work_group` give it: the words of its title before its number, when the title reads `<words> <n>: <rest>`; otherwise its repo.
