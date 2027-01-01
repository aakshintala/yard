## What `yardd` posts

`yardd` posts only what someone must act on: a stop's notice to its taker, an alert, and a question to the owner.
A notice that asks nothing of its reader (a report, a merge, a repair started, a pause) is an entry in the ticket's Activity or a line on System, never a post.
Roles' posts are not limited this way: a role opens a thread about a ticket, or anything else, whenever it needs to talk.

### One rule for every card to the owner

One rule holds for every post `yardd` addresses to `owner`, and for a park whose taker is the owner.

| Part | Rule |
|---|---|
| The first line | What happened, as a sentence a person outside the factory can read. A host and a repo are named by name. This line is the headline and the row in Recent. It names a ticket by its id, never its title. Where it would pass the template headline's 70 characters, the parts filled in from data (a check's name, a repo, a host, what a role was doing) are cut, the longest first, each at a character and ending with "…", until it fits; the template's own words and a ticket's id are never cut, and no template's fixed words with an id pass 70 characters |
| What it means | One sentence on what is stopped or at risk: "<n> tickets on it wait", "Yard will not merge it", "Its work waits until tomorrow" |
| What you can do | Each way out as a control on the card with one line on its effect: a line that starts "Ask <role>: " is drawn as that button. Controls are kept in the detail, first, never in the body. A card with no control says "Nothing is needed from you" and who has it. Where that is always so, it is not a post: it is an Activity entry or a line on System. A card that names a role carries "Ask <role>", which starts a thread to that role with the card's first line quoted. Every alert card carries "Dismiss" last, with the line "Takes it out of Needs you. Yard still resolves it when its cause ends." (Needs you, Dismiss). Dismiss is not a way out: a card whose only control is Dismiss still says "Nothing is needed from you" |
| The evidence | The facts the first lines rest on, set out: check names, paths, counts. A time is the owner's local time (the zone of `[console] time_zone`, by default the host's) and how long ago; a duration is in minutes, hours or days. Never a count of seconds or milliseconds, never a full commit id (seven characters, linked when the commit is on GitHub) |
| The detail | A park's `seen` text, a command, a job's log names, a working directory and JSON go under "Show the detail", closed. Nothing above it depends on reading it. The post carries its detail apart from its text |
| Commands | A `yard` command is never the owner's way out. Where only a command does it, the card names the role that runs it, and the owner's reply reaches that role ("A reply to `yardd`" below) |
| Links | The ticket opens the ticket page. A pull request and a failed check link to GitHub when they exist there |
| When it ends | A card whose cause ends is resolved with one line saying so |

The rule is on the words `yardd` composes: text it quotes, a workflow's diff or the words of a recorded answer, is outside it.

The cards, by that rule:

| Card | First line | What it means, and what you can do |
|---|---|---|
| A park whose taker is the owner | The stop's headline ("A stop's notice" below) | Who handed it over and why, when it was moved. Controls: "Let it continue" and "Hand to a role", the two console writes parks.md gives the owner, each with its effect. The fields `reason`, `step`, `seen`, `logs` and the count are the detail |
| The `permissions:` question | "<id> edits a workflow that may do more than read code" when no job's access changes and there are no reasons for asking; otherwise "<id>: <first risk>" | "The `permissions:` question" below |
| A merge that waits for the owner (not built) | "<id> is ready to merge into <repo>" | What changed, whether tests and review passed, a link to the changes, and one button, Merge. Its content, what each press or close does, and the 409s of `POST /api/questions/{id}/answer` for it are in repo-policy.md section 4 |
| A host is down | "<Host> has been unreachable since <time>" | "<n> tickets on it wait." It stays an alert: only the owner may know the machine is gone for good. Nothing is needed while it may return; the card names the role that forgets a host (the first `[alerts] host` names, or its stand-in when that one is not set up; Alerts a role acts on), with "Ask <role>", and says what forgetting does: its tickets stop and go to roles, and work on it that was not pushed is lost. With no role set up it names none and has no Ask button; `yard host forget <host>` stays in the detail |
| GitHub does not answer for a repo; a check has been queued too long | "GitHub has not answered for <repo> for <duration>", "<id>: CI has been queued for <duration>" | How many tickets wait. "Nothing is needed from you: Yard carries on when it answers." |
| A taker has left a park unanswered (parks.md, the stale alert) | "<id> stopped for <duration>; <taker> has not acted" | "The ticket is stopped until someone takes it." Why it stopped, by the reason's headline. Control: "Hand to a role", with its effect |
| Main is red | "Main is red on <repo>: <check> failed" | "Merges are held until it is green." The check, linked, and the commit that turned it red. "Nothing is needed from you: <role> has it." It is resolved with "Main is green again; <n> merges were held" |
| A role asks to merge past a failing check | None of `yardd`'s: the role's question is the card. A `ci_failed` park goes to the role that takes it and to nobody else: the owner gets no card, no Needs you entry and no notification for it, and the park shows on the ticket and in System as any park does. Only a role that judges a merge past the check warranted asks the owner, with an ordinary question (`yard post --from <role> --to owner --kind question --ticket <id>`) | The role's reasons and the checks, linked: why the failure is not the change's fault, why waiting for a fix is worse, and the pull request. Under any question to the owner whose ticket's last record is a `ci_failed` park, the console adds "Yard will not merge it. Merging past it is yours alone, on GitHub", with the pull request's link (`GET /api/topics/{id}` gives `ci_failed`: `{pr, pr_url}` while that is so, else null; the words are the console's). The owner answers by replying in the thread; there is no merge control, since yard never merges past red CI |
| A role reached its day's token cap | "<Role> has used its tokens for today" | Used and cap in words ("12.4 of 12 million"). "Its work waits until <local time>." The evidence names the cap as the link `[max_tokens_per_day](#settings)`. "Ask <role>" is carried for the capped role |
| An activation ended badly twice | "<Role> failed twice on <what it was doing> on <machine>, not restarted", such as "Coordinator failed twice on t-924 on execution-host, not restarted" | How it ended, in words. "Yard will not start it again by itself." No control: restarting a role acts only on one that is running, and this one is not. The card names the role `console.yardd_replies_to` gives, else `unknown_filer`, which looks at why, with "Ask <role>". When that one is not set up, its stand-in (Alerts a role acts on) is never the role that failed; with no other role set up, the card has no "looks at why" and no Ask button, and says "Yard will not start it again by itself." in their place |

The host, GitHub, queued-check, token-cap and failed-activation cards go first to a role ("Alerts a role acts on" below); this table is what the owner reads when one reaches the owner.

### The `permissions:` question

A held push asks the owner only for the newly dangerous changes or uncertainty listed in identities.md section 5.
Read-only changes still park for the workflow grant holder, without an owner question or answer wait.
The card lets the owner answer when a question is needed.

| Part | Rule |
|---|---|
| Title | "<id> edits a workflow that may do more than read code" when both sides of every changed file can be read, no job's access differs and there are no reasons for asking; otherwise the ticket id and first applicable risk: contents write or write-all, "a job could write to the repo"; another write, "a job could write to <scope>"; id-token, "a job could sign in to outside services"; a secret, "a job could use a secret"; an environment, "a job could use an environment"; a trigger, "a workflow could run on <trigger>"; repository default, "a job could get the repository's default access"; otherwise "Yard can't tell what a workflow could do". The ticket title appears in the context, not the headline |
| What is compared | What each job may do, before and after. "Before" is the side identities.md section 5 measures against: the file at the remote branch's head when it is there, otherwise at the base branch's commit. Every part of the card, the diff included, uses that one pair. A job with its own `permissions:` has exactly that block; a job without one has the workflow's block; where neither is set the job has the repository's default, which the card calls "the repository's default". `yardd` does not know what it allows, so a job with the default on either side is never shown as narrowed. A job that is new had no access before, and one that is removed has none after: a new job with no block of its own or its workflow's is a job that ends on the repository's default, and is reported as one that falls back to it. A side that cannot be read as YAML, or whose `permissions:` or jobs are not in a form GitHub documents, gives no comparison: the card says "Yard cannot read <path> <before or after> the change", shows no lines in words, says "Cannot tell" for what it widens, recommends nothing and still carries the diff. Inside a block a scope not listed is none. `read-all`, `write-all` and `{}` are read as GitHub reads them |
| What changed | For each changed workflow file, its path, then the `permissions:` it had and the `permissions:` it will have, as two short blocks: the workflow's own and each job's that has one. "New file" or "File removed" stands in for the side that is absent. "None set" stands for a workflow with no `permissions:` key, with the line "Jobs without their own block then get the repository's default"; a job with no key is not listed, because it takes the workflow's |
| In words | One line per job and scope whose access differs: "<scope> is added with read", "<scope> is added with write", "<scope> goes from read to write", "<scope> goes from write to read", "<scope> is removed". When every job changes alike the job's name is left off. A job that moves to the repository's default reads "<job> falls back to the repository's default, which may allow writes"; one that moves off it reads "<job> moves from the repository's default to <block>" |
| Why it asks | One line per reason naming the workflow file and applicable job, scope, secret, environment or trigger; the approve option repeats them against. When both sides of every file can be read, no job's access differs and there are no reasons for asking, show "No permission changes." and option B says "The workflow stays as it is now." Otherwise option B says "The workflow change is not pushed." When there are no reasons, show the widening comparison instead. |
| A recommendation | When both sides of every file can be read, no job's access changes and there are no reasons for asking, "Approve: no permission changes." Otherwise the card recommends nothing. Neither option is marked recommended. |
| The whole change | After those lines, under "The whole change", each changed workflow file's diff, before to after, with three lines of context around edits, as a code block; comparison work and memory are bounded for unrelated long files, where replacing all lines is acceptable. It is cut at `console.workflow_diff_max_lines` lines a file with "<n> more lines" after it, which opens the rest in place: `yardd` records the whole diff with the question, and the setting bounds only what is drawn first. `yardd` holds both sides from the compare that parked the push. The card carries no link to GitHub: the commit is not pushed while the question is open, and may be on the lane's host only |

| Left out | The ticket's body, the job's output and the park's `seen` text |

### A reply to `yardd`

| Item | Rule |
|---|---|
| Who reads it | `yardd` tags a role on the owner's reply in a thread whose root is from `yardd`, only when the reply tags no role, quotes no role's post and no earlier post points at a role (Who gets a post, rule 4), in this order: the role that handed the card on, when one did; else the taker of the ticket's open park, when the thread is about a parked ticket and the taker is a role; else, on a merge card, the ticket's repo's role (repo-policy.md section 4; not built); else the role named by `console.yardd_replies_to`. In the thread of an app's report it is the role the report was sent to (The app's reports) |
| The setting | `console.yardd_replies_to`, an operating setting (settings.md): a role's name. Where it is not set, the role `unknown_filer` names, which every file has and which must be a role |
| What the role does | It answers in the thread. It cannot answer the question for the owner: the owner's own answer on the card is still what unparks |
| The question stays open | A reply in words does not answer a question. The card stays in Recent's Needs you until the owner answers it or the park ends another way |

### The app's reports

The app reports a launch that ended badly (app.md, "How the app last ended").
Nobody wrote those words, so the report is `yardd`'s post and not the owner's (t-1488, D-1488-1).
It asks for work from the role that looks after the app, so it is a post, unlike a notice that asks nothing.

| Item | Rule |
|---|---|
| Route | `POST /api/app-reports` with `{"id", "text"}`, a session write. The request names no sender and no role |
| Role | `[console] app_reports = "<role>"`, a configured role; another name is a config error. Unset, the route answers 409 naming the setting, and the app keeps the report until it is set |
| The post | A `post` from `yardd` to that role, with no ticket, that opens a thread. Its headline is "Automatic report from the app" and the report's text is below it, so it is not held to the budget of `yardd`'s templates |
| Once | An `id` already taken answers with its thread again and writes nothing, so the app sends again whenever it got no answer |
| The role | It is woken as by any post to it, so one with `activations` on and no `max_tokens_per_day` is not started, and System says so (Who gets a post). Its brief shows `yardd` as the sender, with no owner mark |
| The owner | No push and nothing in Needs you. The owner can read and reply to the thread; the reply goes to the same role. Nothing in the report is the owner's message, answer or approval: a report reading "yes" answers no question |
| Older posts | Reports sent before this stay the owner's posts |

### Alerts a role acts on

A separate low-allowance warning goes through `alert_once` to every name of `[alerts] github` (default the chief), not through outage wait conditions or the six fault cards below.
A dispatcher tick sends it strictly below a fifth of an App's current installation `core` limit in one GitHub account, as GitHub gives each account its own.
It names the App, the account, remaining of limit, reset date and time in the owner's zone and that account's three largest method/routes in the last hour.
Its persistent key of App, account and window is included in its body, so restarts and further low responses do not repeat it.
Nearby resets (within ten minutes) use the account's earliest logged matching installation `core` row's reset as the window, rather than rounding across a boundary.
Each App, account and next hourly window alert independently; expired figures, other resources, App-signed answers, legacy nulls and rows with no account raise none.
This warning holds no ticket and changes no request scheduling.

Six cards describe faults a role repairs.
They go to that role, and reach the owner only when the role cannot or does not take them.
The sixth, a stale park, differs as A stale park (below) says.

A card to the owner names only a role that is set up: one with a table in `[roles]` or `roles.d`.
A built-in name with no table is not.
When the role a card would name is not set up, the card names the first set-up role in name order instead, and with none it names no role; a role that is set up is named as written here.
The opening line about a role that is not set up says no role is set up for it (the "not there" row below).
Who gets the alert does not change (t-1765, D-1765-1).

| Card | Goes to | Setting, with its default |
|---|---|---|
| A host is down | The role that runs the machines, the chief of staff (roles.md section 1, Areas) | `[alerts] host = "<chief of staff>"` |
| GitHub does not answer for a repo | The same | `[alerts] github_repo = "<chief of staff>"` |
| A check has been queued too long | The same | `[alerts] ci_queued = "<chief of staff>"` |
| A role reached its day's token cap | The role that paces quota across repos, the chief of staff | `[alerts] token_cap = "<chief of staff>"` |
| An activation ended badly twice | The role that runs the machines | `[alerts] activation_failed = "<chief of staff>"` |
| A park went stale (parks.md section 4) | The backup of the park's taker | No key of its own |

An activation ends badly when it ends `unsettled`, `timeout`, `failed` or `compacted` (roles.md, How an activation ends).
Its text is never read for a status: a non-zero exit or a harness-reported error is `failed`, and one that exits 0 ends by the store, `waiting` after posting to another role or adding a commitment, which counts toward no `activation_failed` alert, and `unsettled` with no write (D-1071-1, t-1074).
An `unsettled` end is resumed once into its session; the alert comes from a second bad end in a row.
An activation that declared its end with `yard activation end` ends as it declared on a clean exit (roles.md, How an activation ends).

A role's own failed-twice alert never goes to that role (t-1156, D-1156-1).
When the first role `activation_failed` names is the failing role, the alert goes to that role's ratifier (`[roles.<name>] ratifier`, or its default) when it has one other than itself, else to the next role of the list that is not it, and the failing role gets no copy; the rest of the list still gets copies.
With neither, the owner has it at once, as below.
When the role it goes to cannot be reached, the owner has it as "not there".

Each role key takes a role's name or a list of names: the first takes the alert and the rest get a copy.
A name that is not a configured role, or an empty list, fails config load.
A role listed twice counts once.
Yard records each copy when it writes it, so the alert's end closes every copy, whatever the list says by then.
A copy written before yard recorded them is found by its text, whoever it went to.
A role's close of its copy ends an alert a role may close (an activation that ended badly twice), as its close of the first role's post does, and a long writes list continues in the topic of each copy.
A dispatch stop's alert goes to each role `[alerts] host` lists as a plain post, with no copy to close.

The same table routes the condition alerts of parks.md section 1, which are not among the six and get no owner card:

| Condition | Key, with its default |
|---|---|
| `main:<repo>` | `main`, unset: the repo's role (`[repos.<name>] role`) |
| `release:<repo>` | `release`, unset: the repo's role (`[repos.<name>] role`) |
| `workflow:<repo>:<workflow>:<run>.<attempt>` (order.md, A failed listed workflow starts the repo's role) | `workflow_failed`, unset: the repo's role (`[repos.<name>] role`) |
| `quota:<step>` | `quota = "<chief of staff>"` |
| `ci:<repo>` | `ci`, unset: the repo's role (`[repos.<name>] role`) |
| `fit:<step>` | `fit`, unset: the role `host` names |
| `session-log:<role>` (parks.md section 1: sessions ended over 15 minutes ago within 24 hours, including empty logs, not yet stored whole; one alert names the role and count, resolved when none remain) | `yardd`, unset: the role `host` names |
| `yardd:memory`, `yardd:cpu` | `yardd`, unset: the role `host` names |
| `github` | `github = ["<chief of staff>"]`, and every repo's role gets a copy |
| `stall:<ticket>`, `churn:<ticket>` (pipeline.md section 8, the watch) | `stall`, `churn`, each unset: the role of the ticket's repo (`[repos.<name>] role`) |
| `merge-stall:<repo>` (the watch) | no key: the repo's role (`[repos.<name>] role`) |
| `idle:<host>` (the watch) | `idle = "<chief of staff>"` |
| A failed check outside the repo's main checks (dispatcher) | `check_outside_main`, unset: the repo's role (`[repos.<name>] role`) |

The post to the role is the owner's card less the lines written to the owner ("Nothing is needed from you"): the same first line, what it means, and the detail.
It is an `alert`, posted once.

One alert stands for a dead host: worker.md's, raised after `host_alert_secs`.
A second, `role-lost:<host>`, is raised only when role threads are stuck there and a person must move them ([role-machines.md](../role-machines.md), section 5).
parks.md section 1's `host:<name>` condition still holds the tickets that need the host and counts in the rounds report, but it raises no alert of its own.
The host's other conditions, `host:<name>:disk`, `:memory` and `:harness`, keep their alerts after `[waits] alert_after_minutes`, and those go to the role `[alerts] host` names.
They are not among the six alerts, so they get no owner card, hand-on or time limit.
Amended: owner 2026-12-19, one role per repo.
The machines' alerts and quota go to the chief of staff; a repo's own conditions go to its role.

An alert from `yardd` to a role is the root of a thread, with `yardd` and the role subscribed, so its notes stay with the alert.
It waits for the fixed-clock `alerts` activation described in roles.md, Alert sweeps, or for the shared sweep when it is on, except for the immediate ones named there: second-review alerts and reminders, `release:<repo>` and `workflow:` alerts.

An alert is resolved when its cause ends, shown on the thread with the clearing line; resolving does not close the thread.
Where `yardd` sees the cause end (a wait condition, a host that is down, a token cap, which ends when the day turns), only `yardd` resolves it, and the clearing line is the resolving post in the alert's own thread, never a new root (t-1194).
An alert with no end `yardd` can see (a failed activation, worker.md's `tools_failed`) is resolved explicitly by its role with `yard resolve`, ending the owner's time limit.
`yardd` also resolves a failed-activation alert when an activation of the failing role next ends well (A role that keeps failing, below).
Only the role's reply naming the alert post with `--reply-to` marks delivery; a reply does not resolve it.
However a role's alert is resolved, an owner's card made from it is resolved with it, with the same line.

The owner gets one of these as an `alert`, built by the card table above, whose "what it means" opens with why it came.
Three ways:

| Way | Rule | The opening line |
|---|---|---|
| The role hands it on | `yard alert hand <post> --why <text>`, by the alert's role or any role. `yardd` posts the owner's card and subscribes the role that ran it to that card's thread, so the owner's reply reaches it. Refused on a post that is not one of these six alerts, on one whose cause has ended, and on one the owner already has | "<Role>: <its words>" |
| The role is not there | When the alert is due, the role it would go to is the role the card is about (for a failed-twice alert, only when that role has no ratifier and the list no other role), or cannot be reached: it has not been present for `[alerts] present_minutes` (default 20) and no activation can start for it, whatever the cause: it has none configured, it has no token cap and so may not be started, it is past its cap, or it was not restarted after failing twice. The alert goes to `owner` at once and not to the role | "<Role> would have had this and is not running." When the role is the card's subject: "This is about <role>, which would have had it." When the role is not set up (Alerts a role acts on), either way: "No role is set up for this." |
| The role goes quiet | The cause is still open and `[alerts] owner_after_minutes` (default 60) have passed since the alert or the role's last reply on it, whichever is later. A reply of any kind counts and starts the time again | "<Role> has had this for <duration> and last answered <duration> ago." (or "has not answered") |

- The owner gets a card at most once per alert, whichever way comes first.
- A role is present while it has a connected `yard wait` (parks.md section 4), and for `[alerts] present_minutes` after its last `yard wait` ended or its last write (a post, or a record on a ticket: an unpark, answer, move, ruling or note), whichever is later.
  A role between two waits is present.
  Writes are read from the store, so a restart does not forget them.
- When `yardd` starts, every role counts as present for `present_minutes` from the start, since waiters reconnect after a restart.
  No alert reaches the owner as "not there" inside that window; one still due after it is judged then.
- When more than three owner cards come due in one pass, `yardd` posts one card instead: "<n> things wait on you", a line per alert with its opening line and a link to its thread, where its controls are.
  Each alert still counts as sent, so none is sent again.
- Nothing else `yardd` writes is addressed to the owner: the cards in this table, the 24-hour card of a park, the red-main and failing-check cards, and a park or question whose taker is the owner.
- A waiter on the host that is down does not count.
  For a host's alert, a `yard wait` whose connection comes from that host is not a connected waiter, since a dead machine's connection can stay half open.
  A role whose only waiter is there, and for which no activation can start, is not there, and the owner gets the card at once.
  An activation that can start still reaches the role: activations run beside `yardd`, which is up if it is writing the alert.
  It can start while the local activation host is not held and the role has not failed twice and been left unrestarted.
  With no worker of the failed host connected since `yardd` started, its address is not known, and a waiter from any address does not count.
- A host that is down: the role decides whether the machine may return.
  Forgetting a host loses work that was not pushed, and hardware is the owner's, so the role hands the card on when the machine needs hands or is gone for good.
- The token cap: the role decides whether the work can wait for the reset, and hands the card on when it cannot, since the number is the owner's (roles.md).
- The red-main and failing-check cards go to the owner as before, and so does a park or question whose taker is the owner.
- A recorded answer that counts at once, a keep-list one for its recorder only included (t-1452), writes the owner no post, thread or push (t-1451).
  It is in Settings, "Answers recorded for you", and is the event line in the thread it is about.
  A `pending` one is its confirm card in Needs you.

#### A stale park

A stale park's alert (parks.md section 4, which holds its rules; t-1370, D-1370-1) differs from the other alerts a role acts on in this:

| What | Difference |
|---|---|
| Who gets it | The backup of the park's taker: its ratifier when it has one other than itself, else the first role of `[alerts] activation_failed` that is not it. No role gets a copy |
| The role goes quiet | The owner gets it 60 minutes after it was sent, whatever `owner_after_minutes` says, and a reply does not start the time again |
| Ending | An unpark, answer, move or ruling on the ticket by the backup or the taker ends it, as does the park moving or ending |
| `yard resolve` | Refused without `--text`: closing it needs a reason |
| A day parked | A second card, to the owner and no role, for a park that has stood 24 hours. Nothing a role does here prevents it |

#### A role that keeps failing

One fault gives one alert, not one per piece of work (t-1369).
While a failed-twice alert about a role is open:

| Rule | Detail |
|---|---|
| Gathering | A further failed-twice of that role writes no new alert, card, push or badge. Each thread of the open one (the role's, the owner's card and the copies) gets a line naming the work, with the writes of a compacted activation under it in full, and the card says how many pieces of work are affected. Each ticket or thread counts once, however it got in. A card made later from the alert carries the lines too. What the role itself is told does not change: its next activation on that work gets the compacted run and its final text in its brief, and its activations on other work get the writes as headlines (roles.md, sections 3 and 10) |
| Parks | A park whose taker is that role raises no stale alert (parks.md section 4). When it would have gone stale, the alert counts it and gets a line for it |
| Who and how | Who gets the first alert, and how it reaches the owner, are as above. Another role's failures have their own alert |
| When it ends | An activation of that role ends `settled` or `waiting`, or the alert is closed as above. A start ends nothing: a fault that lets a job start and then fail would raise the alert again at each retry. A failure after it has ended raises a new one |
| The reminder | Once, when the alert has been open 60 minutes, with the count then. When the owner has the card, it gets the line "Still failing after 60 minutes: 14 pieces of work", which sends one push. When a role holds the alert, the owner's card is made then, in the usual way, with that as its opening line: it is the reminder, and the role gets no second one. |
| Alerts from before this rule | A role with several failed-twice alerts open when this rule was deployed keeps the oldest. The next pass adds the others' work to it, one line each naming the old alert, and ends the others, with no new card or push. The one kept gets its reminder like any other |

All of it is in the store, so a restart of `yardd` loses none of it.

### A stop's notice

A park opens no thread.
It is an entry in the ticket page's Activity and a notice addressed to its taker in no thread, which wakes the taker as any post to it does; a park the owner takes is in Recent's Needs you.
`yard unpark --why <text>` records why on the Activity entry; the hand push of a held workflow commit (identities.md section 5) records its sha there.
`yardd`'s other notices about one ticket (reports, conflict notes) go to its Activity.

| Part | Rule |
|---|---|
| Headline | `<id> stopped in <step>: <cause>`, such as `t-596 stopped in diagnose: the box was overloaded`. `<step>` is the park's step as recorded; a park at merge reads `stopped before merge`, one with no step `stopped`. Cut to 70 characters in the cause only: 69 and "…" |
| Cause | The `summary` of the job's form when the job that stopped wrote one; otherwise the per-reason cause below, which names the thing yard holds; otherwise the reason's headline in the Headlines table |
| Body, first paragraph | What happened, in at most three sentences: the job's `details` (or `question`, cut to 400 bytes at a sentence end), or for a park no job wrote, the facts the per-reason cause is built from |
| Body, next step | One line starting `Next:` with what ends the stop for this reason, such as `Next: unpark when yardd's host is quieter.` Fixed per reason, in the per-reason table. To a role the line keeps its command, `(yard unpark t-596)`; to the owner the body drops it and the detail holds the whole line, command included |
| Title | `Ticket: <full title>`, never cut, opens the detail: the body names the ticket by its id only |
| To the owner | The same headline and body, and when the owner is the taker, the two controls of the park card, kept in the detail |
| Detail | As for every card: under "Show the detail" |

The notice goes to the taker only, so it carries no line naming whom it waits on.
It names the id in the headline: it is the one handle a reader types into a command, and the title opens the detail.

The form of `yard job end` (pipeline.md, section 2) takes `summary` on the `blocked` and `question` outcomes: one line of at most 80 bytes saying what stopped the job, in words a reader with no context follows, such as "the box was overloaded", "the test needs a GitHub state the fake can't give", "two findings still open in drive.rs".
Required on both.
A form whose `summary` is blank, over 80 bytes or holds a newline is refused with the rule, and the job corrects it in the same session, as with any refused form.

Each brief that lists the `blocked` and `question` outcomes (`build.md`, `fix.md`, `merge.md`, `diagnose.md`, `questions.md`, `questions-task.md`) carries, word for word:

> Add `summary`: one line of at most 80 bytes saying what stopped you, for a reader who has not seen the ticket. Say the thing, not the category: "the box was overloaded", not "an environment problem".

Parks no job wrote:

| Reason | Cause | Next |
|---|---|---|
| `merge_conflict` | `conflicts with main in <first file> and <n> more files` | `Next: repair the conflict, or unpark to let a fix job try (yard unpark <id>).` |
| `ci_failed` | `<check name> failed after a fix`; for a shared failure (`seen` `shared failure: ...`), `<tests> also fail on <tickets>` | `Next: read the failing check, then unpark with a ruling (yard unpark <id> --ruling <text>).` |
| `ci_missing` | `no check started on <short sha>`, with `: the PR conflicts with main` when GitHub reports it | `Next: unpark once checks can run (yard unpark <id>).` |
| `merge_refused` | `GitHub refused the merge: <GitHub's message, first line>` | `Next: fix what GitHub names, then unpark (yard unpark <id>).` |
| `head_moved` | `someone else pushed to <branch>` | `Next: decide whose commits stay, then unpark (yard unpark <id>).` |
| `finding_stuck` | `still open after two fixes: <the finding's first line>` | `Next: settle the finding (yard settle <id>) or unpark with a ruling (yard unpark <id> --ruling <text>).` |
| `round_limit`, `no_progress` | `<n> rounds without progress` | `Next: rule on what is left, then unpark (yard unpark <id> --ruling <text>).` |
| `spend.stopped` | `reached its spending limit of <limit>` | `Next: unpark if the rest is worth it (yard unpark <id>).` |
| `workflow_edit` | `it edits <workflow path>` | `Next: the workflows grant holder follows the park's instructions, then unparks (yard unpark <id>).` |
| `pr_closed` | `its pull request was closed without merging` | `Next: reopen it and unpark, or close the ticket.` |
| `merge_workflow` | The reason's headline in the Headlines table: `Merge this PR by hand: it changes a workflow file` | `Next: merge the PR by hand with --match-head-commit, as the detail says, then unpark (yard unpark <id>).` |
| `nothing_built` | `the builder made no change` | `Next: rule on what to build, then unpark (yard unpark <id> --ruling <text>).` |
| `stopped` | `stopped by <actor>: <first line of --why>` | `Next: unpark when it should run again (yard unpark <id>).` |
| `pass_failed` | `yard failed three times on this: <last error, first line>` | `Next: fix yard, then unpark (yard unpark <id>).` |
| `host_lost` | `lost <host> at <clock time>: <the worker's last error or "no word from it">` | `Next: unpark once <host> reconnects, or it runs on another host when one fits (yard unpark <id>).` |
| `too_big` | `the change is <n> lines: split it or rule it whole` | `Next: split it into tickets and close it, or rule that it stays whole (yard unpark <id> --ruling <text>).` |
| `host_fit`, `ready_failed`, `imported`, any other | The reason's headline in the Headlines table | `Next: read the detail, then unpark or close (yard unpark <id>).` |

A job-written park (`questions`, `question`, `spec_gap`, `environment`, `denied`, `main_red`, `job_failed`) uses the job's `summary` and these next steps: questions and question `Next: answer it (yard answer <id> --text <text>).`; spec_gap `Next: decide it (yard unpark <id> --ruling <text>).`; environment `Next: unpark when the host is fixed or quieter (yard unpark <id>).`; denied `Next: rule on the command (parks.md, denied).`; job_failed `Next: read the log, then unpark or close (yard unpark <id>).`

The same rules hold for `yardd`'s `alert` posts to a role: the news first, with the ticket id where there is one; no line telling the addressee what it already is; a ticket's title, when given, in the detail in full and never in the headline.

A model does not write these headlines: they come from templates.

### One template for every post `yardd` writes

Every post `yardd` writes itself (an alert, a park, a due, a stop's notice), to the owner or to a role, is held to one budget (t-1157, D-1157-1).
It replaces the 140-byte cut for `yardd`'s templates; roles' own posts are stored as written, and their headline is the 140-byte fit above.

| Part | Budget |
|---|---|
| Headline | At most 70 characters: what happened and the ticket's id, never its title. A longer one is cut to 69 characters and "…". It is redacted before it is cut, so a cut never leaves part of a host name |
| Body | At most 3 lines below the headline, each at most 100 characters, the whole text at most 300 bytes: why, and what happens next. Nothing that repeats the headline |
| Detail | Controls and what they do, "Ask <role>" lines, commands, paths, `Ticket: <title>`, evidence lists and a park's fields. The CLI prints it; the console keeps it under "Show the detail" |

One fitter enforces the budget where a post is stored (`fit_text`, `src/store/posts.rs`), for every `alert`, `park` and `due` from `yardd` in no thread: what passes the budget is moved, whole, to the front of the detail, with a cut headline kept whole there first.
A body line past 100 characters is shown cut and kept whole in the detail.
A lookup that finds an earlier post by its text (an alert raised once, a red main to resolve, a quick_check report already made) matches the detail too, since a long name may now sit there.

The templates, each fixed by a test to the budget:

| Template | Headline |
|---|---|
| A host is down | "<Host> has been unreachable since <time>"; the review worker's "The review worker has been unreachable since <time>" |
| GitHub does not answer | "GitHub has not answered for <repo> for <duration>" |
| CI queued too long | "<id>: CI has been queued for <duration>" |
| Main is red | "Main is red on <repo>: <check> failed" |
| Token cap | "<Role> has used its tokens for today" |
| Activation failed twice | "<Role> failed twice on <id or what it was doing>, not restarted" |
| Activation compacted | "<Role> was compacted on <id or what it was doing>, started again fresh" |
| Stale park | "<id> stopped for <duration>; <taker> has not acted" |
| A park, a stop's notice | "<id> stopped in <step>: <cause>" ("A stop's notice") |
| A condition (wait) fired | "Wait <name>: <short>" |
| The `permissions:` question | "<id> edits a workflow that may do more than read code" when no job's access changes and there are no reasons for asking; otherwise "<id>: <first risk>" |
| A job moved to tools | "<actor> moved job <job> to tools <tools>" |
| quick_check | "The store failed quick_check at <time>; it passes now", "yardd cannot read the quick_check marker" |
| The skills pack is not read (skills.md) | "The skills pack could not be read for an hour" |
| A due | Its commitment's headline; the trigger and what matched go in the detail |
