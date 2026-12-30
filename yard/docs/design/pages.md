# Pages: charts, tables and screens a role describes

Status: approved 2026-12-26; step 1 in build.
Nothing here can be reached in the app.
It replaces the version of 25 December, in which pages were scripts.

A **page** is one JSON file of parts and figures.
It holds no code and no formulas.
The app draws it with Rune's own parts, and the app does the searching, sorting, filtering, folding and layout.
A page can sit in a message, or have its own place in the app and show live figures.
The first live page is the spend dashboard.

What no part can show goes in an HTML file, opened in the browser.

## What the owner gets

| Where | What |
|---|---|
| In a message | A chart, table, diagram, diff or timeline under the text. A press opens it full screen. Its figures are the ones it was posted with |
| Under Pages | Screens with a name and live figures. The owner asks a role for one, or for a change to one, in chat. No app build |
| In the browser | An HTML page for the rare thing no part can draw, with live figures too |

Every page shows which role made it, the time of its figures, and Reload.
The app draws that line, not the page.

## Buttons

A page cannot approve, answer, send or change anything.
Presses do what the app has built in: search, sort, filter, fold, and open a thread or a ticket.

One more is built in: **Ask about this**, on every part.
It puts the part's name in a message box for the owner to finish and send.
The app writes that draft, never the page.

A decision stays a question with a card, answered as today.
A question can carry page parts above its buttons, so the evidence sits beside the choice.

## Parts in version 1

| Part | Drawn with |
|---|---|
| Heading, text, note, Markdown, code, fold | Rune, as is |
| Empty state | Centered, quiet title and optional text, with no button or icon |
| Bar chart, line chart | Rune for single bars and lines; stacked bars use the app's themed drawing |
| Donut chart | App-drawn ring and legend |
| Table, with search, filters, sort, groups and totals | Rune's table. A group's name spans its row; the test cut it to "Hai..." |
| Diff | Rune, as is |
| Big numbers, optionally with a small trend line | New, small |
| Timeline of events | New, small. Rune's `Timeline` is a media editor |
| Diagram of boxes and labelled links | Rune's Mermaid part, fed by the app |

A new kind of part needs an app build.
In the tests a part took about 10 to 60 lines to draw, except the table (145).

Question cards gain four properties: `required`, `show_when`, `min_len` and `max_len`, with the error shown while typing.
`yardd` checks every answer again and never trusts the app.
A field hidden by `show_when` is left out of the answer.
`console-cards.md` changes in the same pull request.

### Diagrams

The page gives boxes and links and no positions.
The app turns them into Mermaid text; a role never writes Mermaid.

- At most 12 boxes and 18 links.
  A bigger picture becomes two diagrams.
- It always shrinks to fit the width, and never cuts off a side.
  At the limit, on a phone, the text is about 8 pt; at 8 boxes it is 10 pt.
  A press opens it full screen, where it can be enlarged.
- Top to bottom under 700 points wide.
  Wider, left to right if that fits at full size.
- Mermaid skips a line it cannot read.
  So the app counts the boxes and links drawn against the page's, and shows an error in that part if they differ.
- Tests cover titles with quotes, brackets, `-->`, `;`, `end`, a line break, non-English text, and a backslash before "n", which Mermaid dropped.

## Live figures

A page names its queries, and a part says which query and columns fill it.
A query is one read-only `yard query`, so a role can add a chart with no change to `yardd`.

| Rule | Value |
|---|---|
| Limits per page | 10 queries, 500 rows each (the limit of `yard query` today), 1 second each, 512 KB in all |
| When they run | Only while a page is open, at most once a minute for all devices together. `yardd` is over its CPU target today, so an unopened page must cost nothing |
| Which rights | Those of the role that made the page, never more |
| Formats | The part names one: money, number, percent, duration or time. No formulas: sums and shares are done in the query, and table totals by the app |
| A failed query | The part keeps its last figures, with their time and the failure |
| New figures while reading | Search, filters and scroll position stay as they are |
| Money | Labelled as list price, with the number of runs that recorded no cost |

The tests used figures written into the file.
Filling parts from queries has not been tried yet, so step 1 tries it first.

## Filling a checked page

`yard page fill <file> [--out <path>]` checks first, then evaluates named queries with the caller's query rights and views.
It returns filled JSON without storing the page, with `filled_at` in epoch milliseconds and an `errors` map for failed queries.
Each part fed by a failed query, missing column, missing stat row, wrong type or excessive figure count carries an error instead of its figures; other parts still fill.
Empty charts, tables and timelines are valid, and NULL is an empty table cell but an error in a chart.
The command succeeds even when individual parts fail.
A query has one second and 500 rows; exceeding 500 rows fails it.
All results together are limited to 512 KiB.
The short `briefs/pages.md` guide ships with yard but is not added to role briefs.

## HTML with live figures

Today `yardd` shows a role's HTML in a sealed frame that can fetch nothing except code, styles and fonts from a few listed hosts.
That stays.
For live figures the page around the frame, which is `yardd`'s own, fetches the named queries and hands the results in.

- An HTML page with live figures may load from no other host at all, because the address of a request can carry figures out.
  Its script and style must be in the file.
- The frame can still not sign in, press anything in Yard or open another site.
- The same limits on queries apply.

The viewer's rules in `console-api.md` change first, with a browser test that tries to send a figure out and fails.

## Who may make one

A configured role.
A lane may not: it reads text from repositories, and what it wants shown goes through its role.

## Checks

`yard page check <file>` and the post run the same check, in `yardd`, with no drawing needed.
The app checks again before it draws.

- Unknown parts and properties, missing values and anything over a limit are refused with the place and the reason.
- Limits: 512 KB a file, 256 parts, 8 levels of nesting, 2,000 rows in a table, 16 columns, 64 points on a chart.
- A web link shows its full address and asks before it opens.
- Each page has a plain-text form, made by `yardd`, for notifications, `yard read` and older apps.
- A part that cannot be drawn shows an error in its own place, and the rest of the page stays.
- One setting turns all pages off and leaves the text.

A role gets a short guide, `briefs/pages.md`, with worked examples.

## What the app checks and draws so far

The app checks a filled page by the rules under "Version 1 format and validation", repeated in `app/src/client/page.rs` because the app shares no crate with `yardd`.
Unlike `yard page check`, it takes what filling adds: `filled_at`, `errors`, a part's `error` in place of its figures, and empty charts and timelines.
A page that was never filled is taken too, and each part that waits for a query says so.
A filled page that still holds a query or `from` where a figure belongs is refused.

Heading, text, note, Markdown, code, fold, diff, big numbers, timeline and charts draw in the app's theme.
A donut shows each slice's name, formatted figure and percent in a legend and in the chart's accessibility label; an empty or zero-total donut says "No figures".
Rune's charts hold figures as 32-bit numbers, too coarse for a time, so a chart writes each figure from the page's own number; one whose figures read differently but are the same in 32 bits shows an error instead.
Bars lie flat under 500 points wide, numbers wrap onto more rows and a diff wraps its lines.
A link opens nothing until the app can show its address and ask.
No ordinary screen shows a page yet.

A page fills its space up to 760 points, aligned left.
Its title, headings, body and labels use distinct theme styles; big numbers are larger than the headings and their labels.
Before a heading is 24 points and after it 6; ordinary parts have 12 points before them, and chart labels sit 4 points from their charts.
Folds and timeline entries use the same part spacing.
Consecutive bar, line, stacked bar and donut charts pair in file order when the available width allows each at least 340 points plus a 16-point gap; otherwise they stack.
In a run of three, the first two pair and the third takes the full row.
Errors and empty charts pair in the same way.
Full-screen diagrams still use the whole window.

An explicitly built `page-viewer` copy can show one checked file, a scrolling folder of JSON pages, or bundled samples (`report.json` and `spending.json`, including on an iPhone simulator).
Each file is checked before drawing; a refused or unreadable file shows its error without hiding the other pages.
The inspection window opens only when its launch flag is given.
The ordinary build has no viewer entry point or bundled samples; no flag leaves the ordinary app unchanged.
The flags are specified in `app.md`, The toolkit.

A table draws only the rows in view, in a box of at most 420 points that scrolls both ways under its header.
Search matches any cell as it is shown, without case.
Each filter is a fold under the search field that holds its column to one value.
A header press sorts, with empty cells last.
Groups come in the order of their first row, and totals sum the rows that pass the search and filters.

A diagram is Mermaid text the app builds, drawn with `rune-mermaid`.
An error takes its place if the boxes or links drawn differ in number from the page's.
A press opens it over the whole window, in a layer the screen showing the page adds, where it zooms.
The web build leaves the renderer out and shows the boxes and links as lines of text.

New figures for an open page keep search text, filters, sort, open folds and scroll position.

## What the tests showed

The test viewer's Mac measurement runner is `app/measure-viewer-mac.sh <report-file>`, run from a logged-in screen.
It builds release with `page-viewer` (through a slot only when `YARD_JOB` is set), opens both bundled samples separately, then zero and ten pages, and records device, OS, frame logs and RSS after 15 seconds for each process.
It writes only the report and build output, uses no sign-in or ordinary app preferences, and stops only its own windows.

With `YARD_PAGE_MEASURE=1`, first draw starts immediately before loading the source and ends at Rune's first `on_frame_drawn` callback.
It includes file reading, checking, constructing the view, layout and rendering/submission, but excludes process launch and GPU prewarm.
For ten pages the viewer scrolls top to bottom, 40 points per drawn frame, requesting frames at 60 Hz.
It logs every interval between successive drawn callbacks with its ending offset.
The first interval is reported apart and left out of the slowest, median, count and budget comparison.
An offset that matches neither the last requested target nor the previous offset, within 0.5 points, marks the run disturbed by other scrolling; a disturbed run is repeated and is not scored as a hit or a miss.
These intervals include timer/vsync scheduling and draw/submission, not verified on-screen scanout.
The pinned toolkit is Rune, which offers this callback; no gpui API is used.
The after-presented signal did not fire in the earlier simulator run, so the submission-side signal is used rather than waiting for it.

The runner reads the structured `yard-page-measure` lines and reports hits or misses against 100 ms, 16.667 ms (a 60 Hz frame budget) and 30 MB (decimal) of process RSS growth.
A frame-budget hit is not proof of zero physical dropped frames.
Missing, invalid or duplicate timing lines are unmeasured, never replaced by process launch time.
RSS without completed draw/scroll callbacks does not establish the memory target.

### Apple runtime figures for the inspection slice

The Mac figures below come from a clean run with the current bundled samples.
The iPhone figures further down used the old `written.json` and `spending.json` samples, not the current bundled pages.

A Mac run on 2026-12-30 at `97ba5d6e9`, release build, not disturbed by other scrolling, with no lane build running and the current bundled samples (`app/measure-viewer-mac.sh`):

| Mac figure | Result | Target |
|---|---:|---|
| First draw, `report.json` | 80.9 ms | 100 ms: hit |
| First draw, `spending.json` | 65.3 ms | 100 ms: hit |
| Ten pages added to RSS | 23,184 KiB | 30 MB: hit |
| Slowest counted scroll interval, ten pages | 17.607 ms, ending at offset 80 | 16.667 ms: miss |
| Counted intervals over 16.667 ms | 1 of 231 | Miss rule below |
| Median counted interval | 8.319 ms | Not a target |
| First interval, not counted | 36.832 ms | Not a target |

The old run's memory figure (13,904 KiB) used other samples and scroll steps, so the two do not compare.

These are submission-side times, not on-screen times.
The meter and renderer were not tuned for this result.

The current `2feec625e` release also built, installed and launched on the iPhone 17 Pro simulator, iOS 26.5.
Separate runs opened each sample, no pages, and ten pages, with `SIMCTL_CHILD_YARD_PAGE_MEASURE=1` and no manual scrolling.
After 15 seconds per run, console capture contained the launch PID but no `frame_drawn` measurement lines:

| iPhone simulator figure | Result | Target |
|---|---:|---|
| First draw, `written.json` | Unmeasured | No callback log; not assessed |
| First draw, `spending.json` | Unmeasured | No callback log; not assessed |
| Slowest callback interval scrolling ten pages | Unmeasured | No callback log; automatic scrolling completion not observed |
| RSS with no pages | 226,864 KiB | Baseline at 15 seconds |
| RSS with ten pages | 239,760 KiB | 12,896 KiB added, but presented-page memory target unmeasured |

Simulator RSS is process memory, not GPU allocation, and without draw/scroll callback logs it does not establish the 30 MB target for drawn pages.
First-draw and scrolling figures remain explicitly unmeasured under the earlier rulings, not replaced with launch time.
No on-screen timing is claimed.
The Mac app was not opened by the ticket job.

Release size evidence for the inspection slice (before is `b80653b9f`, immediately before the renderer):

| Platform and method | Before | After |
|---|---:|---:|
| Mac built bundle, allocated KiB (`du -sk`) | 75,348 | 79,184 |
| Mac built bundle, file bytes | 77,146,973 | 81,076,653 |
| Mac download proxy, ZIP bytes | 32,016,541 | 33,506,841 |
| Mac actual installed bundle | Unmeasured | Unmeasured |
| iPhone simulator installed bundle, KiB (`du -sk`) | 71,912 | 75,444 |
| iPhone simulator bundle, file bytes | 73,621,989 | 77,242,008 |
| iPhone simulator download proxy, ZIP bytes | 33,101,830 | 34,498,268 |
| Actual App Store download, either platform | Unmeasured | Unmeasured |

The Mac figures were measured with the instrumented release viewer on Mac15,6, macOS 26.6.2.
All four ZIPs in this table use Python `zipfile`, DEFLATE level 9, sorted bundle files under `Yard.app`; these are matched download proxies, not App Store downloads.
The Mac after bundle reuses the earlier viewer's metadata and icon with the newly built executable and an ad-hoc signature.
It was not installed or opened, so actual Mac installed size remains unmeasured.
The iPhone 17 Pro simulator figures were remeasured by installing the saved before bundle, then building and installing `2feec625e` with `PROFILE=release PAGE_VIEWER=1 NO_GUI=1`.
Its baseline reused the earlier metadata with the baseline executable and icon.
The current installed bundle's file bytes match its built bundle.
These fresh simulator ZIP figures supersede the earlier, differently packaged proxies.
Growth is 3,836 KiB allocated and 1,490,300 ZIP bytes on the Mac; 3,532 KiB installed and 1,396,438 ZIP bytes on the simulator.
No production app installation or store download was performed.

The earlier results below were taken on a Linux server with no graphics chip, with other builds running, so they are not frame rates and do not measure Apple device presentation.

| | Result |
|---|---|
| Pages written from the guide alone, first try | 12 of 12 passed the check with the right content |
| Looks | Dashboard, card and ticket story good. The diagram was bad in Rune's node graph, and readable once drawn with Mermaid |
| First draw | 11 to 29 ms, slowest 65 |
| A key typed in search, 2,000 rows | 1.6 ms, slowest 3.9 |
| Memory, whole test program | 33 to 40 MB |
| Growth over 15,000 changes of figures | Under 2 MB |
| Added to the program | 7.6 MB. The app has some of these parts already |
| Bad input | Refused with a reason, no crash |

The 12 pages came from Grok 4.7 at high effort.
Our roles use other models, so step 1 repeats a few with those.

Before the first release, on the owner's Mac and iPhone: first draw under 100 ms, no dropped frames while scrolling a thread with ten pages, under 30 MB for those ten, and the size added to the download is measured.
If the iPhone misses these, pages ship on the Mac first and the owner is told.

A scroll miss is measured twice more on the same build.
A late frame (a counted interval over 16.667 ms) at the same offset in two of the three runs, or more than one late frame in any run, gets a ticket to find the cause.
Any other miss is recorded as a miss and is not tuned for.
The test viewer's miss blocks nothing; the release targets are measured again on a real thread with ten pages.

## Order of work

1. The format, the check and the guide, with queries filling parts, tried blind by our own models.
   Drawing on the Mac and iPhone, measured.
2. Pages in messages, and the four card properties.
3. Live pages, starting with spend: today against the last 7 days, cost per merged pull request, spend by model and by kind of work, and what is left of each subscription.
4. HTML with live figures.

Storing pages changes the store, so a second role agrees to that step before it is built.

## Rejected

| Instead | Why not |
|---|---|
| Pages as scripts: JSX, Blood, MoonBit, QuickJS or Luau | Each needs an engine in the app and limits to contain it. A slow built-in froze the JSX prototype and got past QuickJS's time limit. Parts cover nearly everything we want to show |
| Role-written HTML inside the app | A browser in the app, with its own look, memory and security. In the owner's browser it costs nothing |
| Roles writing Mermaid text | It drops what it cannot read without saying so, and the check could not count what was meant |
| Pages that approve, answer or run Yard | Pages are for understanding. A specific action can be added later, each with its own confirmation |

## Version 1 format and validation

The format uses the part properties in the tested page guide, except that cards are not page parts.
An `empty` part has a required `title` and optional `text`, takes no query, and is drawn centered in the app theme with an accessible label containing both lines.
Charts, tables and timelines keep their own empty text.
The title and text each share the 16 KiB string limit, and the part counts toward the page's part and nesting limits.
A page has version `v: 1`, a title, an optional note, optional named queries, and parts.
Each query is one SELECT.
SQL line and block comments do not introduce quotes or statement separators; a trailing comment after the SELECT's semicolon is allowed.
Stats values may be strings, numbers or query-and-column references.
Each stat may also have `trend`, either an array of finite numbers oldest first or a query-and-column reference taking all rows in order.
A trend has at most 64 points; fewer than two shows no line and is not an error.
NULL, a missing column or a failed trend query errors the whole stats part, leaving other parts intact.
The line has no axes or hover, fits a phone and has an accessibility label stating its figures; plain text gives its first and last values (or names its query before filling).
Bar charts, donut charts, line charts, tables and timelines may instead name a query and its result columns in `from`; figures and `from` cannot appear together.
Formats are money (US dollars), number, percent (0–100), duration (milliseconds), and time (epoch milliseconds).
No formulas are supported.
Unknown keys are refused.

Bar charts accept either single `bars`, or stacked `labels` and `series`, or a `from` source: single bars use `query`, `name`, and `value`, while stacked bars use `query`, `label`, and `series` with named columns as for line charts.
The forms cannot be mixed.
Stacked values must be nonnegative; each series has one value per label.
Stacked bars show a legend and an accessible description of their figures.
The existing single-bar form is unchanged.

Limits: 512 KiB per file, 256 parts, eight levels of parts, ten queries, 2,000 table rows, 16 table columns, 64 chart points or bars, 64 points per stat trend, eight chart series, eight donut slices, eight stats, 40 timeline items, 12 graph nodes, 18 graph edges, and 16 KiB per string.
Numbers must be finite; donut slice values must also be nonnegative.
A donut has `id`, optional `label` and `format`, and either `slices` (objects with `name` and `value`) or `from` with `query`, `name` and `value` columns.
Empty slices are allowed.
Graph edge endpoints must name nodes, and positions are forbidden.
A query reference must name a declared query.
Validation does not run queries.
`yard page check <file>` sends the file to yardd for this validation and returns its plain-text form, naming each query that feeds a part rather than evaluating it.
Invalid input is refused with locations and reasons.
Configured roles, the owner and admin may check; a lane may not.
These limits supersede the earlier prototype guide's limits.
