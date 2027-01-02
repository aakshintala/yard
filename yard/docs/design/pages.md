# Pages: charts, tables and screens a role describes

Status: step 1 in build, step 3 built, step 4 built; of step 2, a role can post a page, the Mac, iPhone and iPad apps draw it, and other readers get its plain form.
Of step 3, roles keep named pages, `yardd` fills the ones being read, and the app shows them under Pages ("Pages in the app").

A **page** is one JSON file of parts and figures.
It holds no code and no formulas; the one sum it may ask for is over shared rows.
The app draws it with Rune's own parts, and the app does the searching, sorting, filtering, summing of shared rows, folding and layout.
A page can sit in a message, or have its own place in the app and show live figures.
The first live page is the spend dashboard.

What no part can show goes in an HTML file, opened in the browser.

## What the owner gets

| Where | What |
|---|---|
| In a message | A chart, table, diagram, diff or timeline under the text. A press opens it full screen. Its figures are the ones it was posted with |
| Under Pages | Screens with a name and live figures. The owner asks a role for one, or for a change to one, in chat. No app build |
| In the browser | An HTML file on a message, for the rare thing no part can draw, with live figures too |

Every page shows which role made it and the time of its figures; a live page also has Reload, and one on a post does not, since its figures never change.
The app draws that line, not the page.

## Buttons

A page cannot approve, answer, send or change anything.
Presses do what the app has built in: search, sort, filter, fold, and open a thread or a ticket.
A press on a bar, a donut slice or a table row may filter the parts that share its rows ("Pressing a bar, a slice or a row to filter"); it changes only what this reader sees.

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
| Bar chart, line chart | The app draws labelled upright single bars and stacked bars; Rune draws flat bars, dense upright bars and lines |
| Donut chart | App-drawn ring and legend |
| Table, with search, filters, sort, groups and totals | Rune's table. A group's name spans its row |
| Diff | Rune, as is |
| Big numbers, optionally with a small trend line | New, small |
| Timeline of events | New, small. Rune's `Timeline` is a media editor |
| Diagram of boxes and labelled links | Rune's Mermaid part, fed by the app |

A new kind of part needs an app build.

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
| Limits per page | 10 queries, 500 rows each (the limit of `yard query` today) or 2,000 for one that parts share, 1 second each, 512 KB in all |
| When they run | Only while a page is open, at most once a minute for all devices together. `yardd` is over its CPU target today, so an unopened page must cost nothing |
| Which rights | Those of the role that made the page, never more |
| Formats | The part names one: money, number, percent, duration or time. No formulas: sums and shares are done in the query, and table totals by the app. The one exception is the sum over shared rows |
| A failed query | The part keeps its last figures, with their time and the failure; shared rows stay as they last were |
| New figures while reading | Search, filters, scroll position and held values still in the rows stay as they are |
| Money | Labelled as list price, with the number of runs that recorded no cost |

In a blind trial on 2026-12-30, Opus 5.6 low, Sonnet 5.6 low and Haiku 5.5 each wrote one page with written figures and one with queries, six pages in all.
All three written pages passed first try; one of three query pages did, and the other two failed only on `WITH`.
Every figure compared matched a separate `yard query`.
The pages were not drawn.

### Shared rows

Parts can draw from one set of rows, so the app knows that they show the same figures and can make them filter each other with no new query.
`yardd` checks, fills and prints such parts, and the app filters them ("Pressing a bar, a slice or a row to filter").

```json
{"v":1,"title":"Spend",
 "queries":{"runs":"SELECT day, model, usd FROM ..."},
 "parts":[
  {"type":"bar_chart","id":"days","of":"runs","by":"day","sum":"usd","format":"money"},
  {"type":"table","id":"models","of":"runs","by":"model","columns":[{"id":"model","title":"Model"},{"id":"usd","title":"Spend","kind":"number","format":"money"}]}]}
```

`of` names a query, or an entry of the page's optional `data`, which an author may write by hand: `{"runs":{"columns":["day","usd"],"rows":[["Thu 24",12.5]]}}`.
It replaces the part's own figures and `from`.

| Part | Keys beside `of` | What it shows |
|---|---|---|
| `bar_chart` | `by`, `sum`, optional `split` | A bar for each `by` value; with `split`, stacked by that column |
| `line_chart` | `by`, `sum`, optional `split` | A point for each `by` value; with `split`, a line for each of its values |
| `donut_chart` | `by`, `sum` | A slice for each `by` value |
| `table` | optional `by` | With `by`, a row for each value: the `by` column and number columns, each summed. Without it, the rows themselves |
| A stat's `value` | `sum` | `{"of":"runs","sum":"usd"}`, the sum of every row |

- The only arithmetic is a sum.
  To count, select `1 AS n` and sum it.
  Averages and ratios stay in SQL, in a part with its own query.
- `by` and `split` columns hold text, and a row with NULL there is left out of that part only.
  So a day with no spend keeps its bar through a row with the day, NULL for the other texts and 0; a chart with `split` leaves that row out.
- Summed columns hold numbers, and NULL adds nothing.
  Any other type, or a missing column, is an error in the parts that use it.
- Shared rows hold text, finite numbers and NULL.
  Filling puts `true` where a query gave a BLOB or an infinity, so every part that uses that column shows an error, also a table that only lists it.
- Bars, lines and their points come in the order their value first appears in the rows.
  A pair of `by` and `split` values with no row is 0.
- Donuts, and tables with `by`, come largest first by their first summed column, ties by name.
- `"filter": false` keeps a part out: it is never filtered, and its marks cannot be pressed.
  It is allowed only with `of`, and `true` is refused, because filtering needs nothing written.

## Filling a checked page

`yard page fill <file> [--out <path>]` checks first, then evaluates named queries with the caller's query rights and views.
It returns filled JSON without storing the page (a post stores one: "A page on a post"), with `filled_at` in epoch milliseconds and an `errors` map for failed queries.
Each part fed by a failed query, missing column, missing stat row, wrong type or excessive figure count carries an error instead of its figures; other parts still fill.
Empty charts, tables and timelines are valid, and NULL is an empty table cell but an error in a chart.
The command succeeds even when individual parts fail.
A query has one second and 500 rows; exceeding 500 rows fails it.
A query that some part reads with `of` has 2,000 rows and 16 columns instead.
Its columns and rows go into the page's `data` once, however many parts read them, and the query itself is dropped.
The parts that read them stay as written, with an `error` beside that when the query failed or the rows cannot be grouped.
`data` holds only rows that some part reads, so a page with no `of` has no `data` key: installed apps refuse a key they do not know.
All results together are limited to 512 KiB.
The short `briefs/pages.md` guide ships with yard but is not added to role briefs.
It points to `briefs/spend-page.md`, which holds the whole spend dashboard ready to publish.

## A page on a post

`yard post --page <file>` sends a page with a configured role's message or question.
`yardd` checks it, fills it with the rights of the role the post is from, and keeps the result with the post.

- The filled page (JSON v1, with `filled_at`) and its plain form are one row of `post_pages`, not columns of `posts`, so a list of threads or posts never reads page data.
  The row is written in the post's transaction and never changed: later figures, and an edit of the post's text, leave it as it was.
  Every string in it passes the redactor first, as a post's text does.
- Filling comes before that transaction and holds no write lock, so a slow query delays only its own post.
- The post is refused, naming the reason, with nothing written, when the check fails, when any query or part fails to fill, when the filled page is over 512 KiB as JSON, when the writer is a lane or not a configured role, or when the post is neither a message nor a question.
  `yard page fill` still returns a page whose parts failed, each with its error, so a role can see what to mend.
- `yard read` shows the plain form after the post's text, under `Page:`, and as `page_text` in its JSON.
  A notification has it after the post's words, inside the same size limit.
  The thread read puts it in the message's text or the question's context, so an app that draws no pages needs no change (console-api.md, "A post's page").
- `service.pages` (settings.md; default true) turns the pages on all posts off at once; named pages have their own switch, `[console] pages`.
  Off, the app is not offered the page itself; the post's text and the plain form stay everywhere, and a page posted meanwhile is checked, filled and kept as usual, so it shows once pages are back on.

`yard query` does not read `post_pages`.

The app draws the page under the message's text, or in the question's card above its options, in place of the plain form, on the Mac, iPhone and iPad.

- It reads each page once, after its thread, and draws the figures it was posted with.
  Until the page is read, and when it cannot be read or is of a version the app does not know, the plain form stays.
- A line over the page says the role and "Figures from" with the time they were read (`filled_at`).
- "Full screen" opens it over the whole window; Close or Escape goes back to the thread.
- "Ask about this" adds a line naming the part and the page to the reply's draft and puts the cursor there.
  It sends nothing.
- A link shows its full address in a dialog, and only Open there opens it, in the browser.
  Only an `http` or `https` address has Open.
- When `service.pages` is turned off, the next read of the thread puts the plain form back and closes a page, diagram or link dialog that is open over the window.
- The card's options, note and send button are the same with a page or without one.

## Named pages

Built (t-3345): a role keeps the definition of a live page under a name.

| Command | What it does | Who may |
|---|---|---|
| `yard page put <name> <file>` | Checks the page, then adds it, or replaces the role's own page of that name | A configured role |
| `yard page remove <name>` | Removes the page | The role that owns it, or admin for any page |
| `yard page list` | Lists each page's name, role, revision and times | Whoever may run `yard page check` |

A name belongs to one role in the whole store, so two roles cannot keep pages with the same name.
It is lowercase letters, digits and `-`, starts with a letter, and has at most 64 characters.
Another role's name, a lane and an invalid page are refused, and the page kept before stays as it was.
Keeping a page runs none of its queries and stores no figures.
Replacing a page keeps the time it was added and adds one to its revision.
A page whose role is no longer configured stays until admin removes it.

## Filling an open page

Built (t-3346): `yardd` answers a named page with its figures at `GET /api/pages/{name}` (`console-api/read-pages.md`).

A page is open while something reads it: the app reads it again while it is on a screen, and stops when it is closed.
`yardd` keeps no list of open pages and no timer, so a page nobody reads costs nothing.

- A read is answered at once with the figures held.
  When the last fill started a minute ago or more, or there was none, the read also starts a fill behind the answer, and a later read gets the new figures.
- Every device reads the same figures, so all of them together cause at most one fill a minute.
- The queries run with the rights of the role that owns the page, whoever reads it.
- Figures are kept in memory only, at most 512 KiB for a page and 8 MiB in all.
  Over 8 MiB, the figures of the page opened longest ago are dropped.
  A dropped page still waits out its minute, so pages that do not fit together cannot make each other fill at every read.
  After a restart the first read fills again.
- A part whose query fails keeps its last figures; the failure and the time of those figures are given beside the page.
  A part that never had figures shows the failure alone.
- A failed query that parts share keeps its last `data` entry, and each part that reads it has the failure and the time of those rows under its own place.
  When the query worked but a part cannot group the new rows, that part shows its error, since its older rows are gone.
- A page that fills to more than 512 KiB keeps the figures it had, with the failure.
- Replacing a page, or removing it and adding it again, drops its figures, so new parts are never shown with old ones.
- When the page's role is no longer configured, the answer says so, holds no figures and runs nothing.
- `[console] pages = false` turns pages off: none is listed or answered, no query runs, a fill under way stops at its next query, and all figures are dropped.
  It is read again on a reload.
- The reload that removes the role or turns pages off drops the figures itself, so giving either back finds none, whether or not anyone read the page in between.
- A fill has its own thread and its own read-only connections and holds no lock over a query, so it delays no post and no job start.
  At most two pages fill at once; another waits for a later read.

## HTML with live figures

`yardd` shows a role's HTML in a sealed frame that can fetch nothing except code, styles and fonts from a few listed hosts.
That stays for HTML without live figures.
For live figures the page around the frame, which is `yardd`'s own, fetches the results of the named queries and hands them in.

It is an ordinary HTML file on a post, `yard post --file page.html`, so it needs no table and no command of its own.
It names its queries in one block:

```html
<script type="application/json" id="yard-queries">{"open":"SELECT count(*) AS n FROM tickets WHERE state != 'closed'"}</script>
```

The results come as a `message` event whose `data` is `{type: "yard-figures", filled_at, queries}`, with `{columns, rows, figures_at, error?}` for each query by name.
It comes when the file has loaded and again after every read, so the file draws from the last one it got.

- An HTML page with live figures may load from no other host at all, because the address of a request can carry figures out.
  Its script and style must be in the file.
- The frame can still not sign in, press anything in Yard or open another site.
  Nor can it become another file here, which might load from a listed host.
- The queries run with the rights of the role that added the file, whoever reads it, under the limits, the refresh and the memory limits of "Filling an open page".
  At most 10 queries, each one SELECT.
  `[console] pages = false` stops them, and the page says so.
- Figures are handed in only in a browser shown to keep the file sealed; in any other the file shows without them, and the page says why.
- A failed query keeps its last figures and their time, with the error beside them.
  `yardd`'s page tells the role, the time of the figures and each failure above the frame, so a file cannot pass old figures for new.
- A declaration that cannot be read runs nothing, says why, and leaves the file sealed all the same.
- It is read again only while the page is in view.

The exact headers, and how the browser is tried first, are in `console-api.md` (Files on a post, With live figures).
A browser test, `a_page_given_figures_can_send_them_nowhere`, hands a file a figure and has it try requests, images, forms, windows, links, navigation, prerendering and WebRTC.
It also opens a file in a Chrome told to ignore the header, where no figure may be handed in.

## Who may make one

A configured role.
A lane may not: it reads text from repositories, and what it wants shown goes through its role.

## Checks

`yard page check <file>` and the post run the same check, in `yardd`, with no drawing needed.
The app checks again before it draws.

- Unknown parts and properties, missing values and anything over a limit are refused with the place and the reason.
- Limits: 512 KB a file, 256 parts, 8 levels of nesting, 2,000 rows in a table or in shared rows, 16 columns, 64 points on a chart.
- Shared rows written in the page are grouped by the check, so a wrong type or too many groups is refused; rows from a query are grouped when it is filled.
- A page where two or more charts or tables each use their own `from` passes, and `page check` and `page put` add one line naming those parts and saying they will not filter each other.
  Written figures do not count, and a page with at most one such part gets no line.
- A web link shows its full address and asks before it opens.
- Each page has a plain-text form, made by `yardd`, for notifications, `yard read` and older apps.
- A part that cannot be drawn shows an error in its own place, and the rest of the page stays.
- One setting, `[console] pages`, turns all pages off and leaves the text.

A role gets a short guide, `briefs/pages.md`, with worked examples.
It teaches shared rows first, so that a new page filters by default, and keeps `from` for figures that share no rows with anything else.
It asks the same of the charts in an HTML file, with crossfilter2 put inside the file, since the file may load nothing from outside.

## Pages in the app

Built (t-3347, t-3466): the Mac, iPhone and iPad app has a Pages place, reached from a Pages row under "Yard" in the left column and on Home, between Tickets and System.

- The place lists the named pages, each with its name and role, and opens one in the same card.
- An open page shows its own title once in the bar, with the role that owns it, the age of its figures and Reload; before the page is read it uses the name.
  The owner and age move below the title if they do not fit beside it.
  A role no longer configured is named in place of the figures.
- A part whose query failed keeps its last figures, with their time and the reason under it.
- The app reads an open page every 2 seconds while `yardd` is filling it, then when the next fill may start, at most once a minute.
  A failed read is tried again after 10 seconds and leaves the figures shown.
  Leaving the page stops its reads, so `yardd` stops filling it.
- Reload reads at once; it cannot make `yardd` fill more than once a minute.
- New figures keep the search text, filters, sort, open folds and scroll position, and each held value still in the rows.
- With `[console] pages = false`, `GET /api/nav` says `pages` is false: the row is not drawn and nothing is read.
- On iPhone and iPad the app offers and reads Pages as on the Mac.
- Every chart and table has a separate panel in Pages and in full-screen pages, but not in a post, whose border already encloses the page.
  Panels use `layer_01`, a one-point `border_muted` border, ten-point corners and 16-point padding, with 16 points between panels.
  A chart label is its panel title; a section containing just a table or one unlabelled chart gives its heading to that panel, retaining its heading role.
  Other headings and big numbers stay outside panels.

### The spend dashboard

`briefs/spend-page.md` holds it; a role publishes it with `yard page put spend <file>` and may change it with no change to yard.
It shows:

- today's spend, the average of the last 7 days, cost per merged pull request, and how many merged;
- a bar for each day;
- spend and runs with no recorded cost, by model and by kind of work, over the 8 days the bars show;
- what is left of each subscription.

The bars and those two tables read one query, `runs`, with `of`, so pressing a day, a model or a kind of work filters the other two.
Its rows are one per day, model and kind of work, and a day with no spend has one row with neither, so its bar stays.
The big numbers, the trend and the quota have their own queries and never change with a press.
An app without shared rows refuses the page, so it is published only once the owner's apps draw them.

The last 7 days end yesterday, so a day in progress does not lower the average; the bars and the two tables also count today.
Cost per merged pull request is everything spent in those 7 days, on any work, over the tickets merged in them.
Its note says the money is US dollars at list price and explains the runs with no recorded cost.
Its queries read the views `spend`, `merges` and `quota` (`../contracts.md`, "Query views for figures"), which count as Reports and System do.

What it costs `yardd` while open: one fill took 138 ms of CPU, the mean of 20, and there is at most one a minute, so about 0.23% of one core.
That was measured on 2026-12-31, before the page shared its rows, on the box, in a test build with SQLite optimised, on a made-up store of 235 MB holding 50,000 job runs, 300,000 events and 3,000 merges, with no role runs in it.
Closed, it costs nothing.
The live store was not measured.
Its views need no migration; the migration for named pages took 2.3 ms on a 458 MB copy of a test store (t-3345).

## Pressing a bar, a slice or a row to filter

Built for bars (t-3522): single, stacked, flat and dense ones, and a stacked chart's legend.
Built for donuts and tables (t-3523): a donut's slices and the lines of its legend, and the rows of a table with `by`.

- A press holds the `by` column of the bar, slice or row, or for a legend entry the `split` column, to that value for every part with the same `of`.
  Parts on other rows, and parts with `"filter": false`, never change, and the marks of such a part cannot be pressed.
- A part that groups by the held column keeps all its marks: the held one keeps its colour and the others dim.
  Every other part is summed again from the matching rows.
- One value is held for each column, and holds on different columns combine.
  A press on another mark moves the hold; a press on the held one lets go.
- A line above the first part that can filter shows each hold as a chip, pressed to let go of it, and "Show all".
  With nothing held it reads "Press a bar or a row to filter", at the same height.
  A page with nothing to press has no such line.
- A panel that leaves rows out names the holds beside its title, or under it when there is no room.
  A heading names those of the charts and tables under it that have no title of their own, on a post as well.
- Bars stay in place at 0 when no row matches, and the scale follows the filtered figures.
  A table with `by` drops values with no matching row, and says "No rows" when none is left; stats show 0.
- Line charts are filtered but cannot be pressed.
- The press area is a bar's whole slot at full plot height, or its whole row when flat.
  A pointer presses the donut slice under it, and nothing in the ring's hole or its corners; a slice too thin to press is pressed in the legend.
  Rows, legend entries and chips are at least 28 points high on the Mac and 44 on iPhone and iPad.
- To a screen reader each bar, slice, legend entry and grouped table row is a button with its name and figures, and says whether it is pressed.
  Tab reaches it, and Space and Enter press it.
- A table's own search, filters, sort and totals work on the rows it shows, filter no other part, and are kept through a press.
- Columns of panels, table widths and the room for a stacked chart's readout go by the unfiltered page, so a press does not move a panel to another column.
- New figures keep a hold while its value is still in the rows and drop it otherwise.
- Holds are the app's own state: they are not sent or saved, `yardd` is asked for nothing, and they go when the page closes.
  They work the same in the Pages place, in full screen and on a post.

Measured on 2027-01-01 on the box, in a release build drawn headless, with 2,000 shared rows and 12 panels: a press took a median of 13 to 16 ms to new figures, by how busy the box was, against an aim of under 16 ms.
Grouping the rows took 1.2 ms of it and drawing the rest.
The first press took 17 to 20 ms, over the aim, as the page goes from unfiltered to filtered for the first time.
Test `a_press_on_the_largest_rows_reports_its_time` prints these.

## What the app checks and draws so far

The app checks a filled page by the rules under "Version 1 format and validation", repeated in `app/src/client/page.rs` because the app shares no crate with `yardd`.
It groups shared rows itself, by the rules under "Shared rows", in `app/src/client/page/shared.rs`; the tests of both hold the same example rows and figures.
Unlike `yard page check`, it takes what filling adds: `filled_at`, `errors`, a part's `error` in place of its figures, and empty charts and timelines.
A part that reads shared rows keeps its `of` beside its `error`.
On a filled page, shared rows that a part cannot group, or that are missing, show as an error in that part's place and the other parts still draw; on a page never filled they refuse the page, as `yard page check` does.
A page that was never filled is taken too, and each part that waits for a query says so.
A filled page that still holds a query or `from` where a figure belongs is refused.

Heading, text, note, Markdown, code, fold, diff, big numbers, timeline and charts draw in the app's theme.
A donut shows each slice's name, formatted figure and percent in a legend and in the chart's accessibility label; an empty or zero-total donut says "No figures".
A zero-total donut whose slices can be pressed keeps its legend under those words, so a name can still be held.
Rune's charts hold figures as 32-bit numbers, too coarse for a time, so a kit chart writes each figure from the page's own number; one whose figures read differently but are the same in 32 bits shows an error instead.
The app's own labelled upright bars draw their figures directly from the page's numbers.
Bars lie flat under 500 points wide, numbers wrap onto more rows and a diff wraps its lines.
Upright single bars show values above positive and zero bars or below negative bars when every value fits its slot with four points to spare; they use a zero line without a value axis or grid.
Otherwise the value axis remains and hovering gives the bar's name and value above the plot while the other bars dim.
The app draws every bar that can be pressed itself, upright or flat, with the same look and readout; the kit still draws the others.
Bars occupy 70% of their slots up to 72 points; upright charts are 200 points tall from 600 points wide, otherwise 160.
Stacked bars name every series under the pointer and line charts use the kit's hover readout; figures remain in accessibility labels.
The Mac, iPhone and iPad app draws pages on posts ("A page on a post") and named pages in the Pages place ("Pages in the app").
A link in a named page opens nothing until the Pages place can show its address and ask, as a page on a post does.

A page fills its space up to 1,200 points, aligned left, inside a wrapper up to 1,232 points; text, notes and Markdown are at most 720 points wide.
The Pages place puts the title in its bar; a page on a post retains the title on the page.
Its title, headings, body and labels use distinct theme styles; big numbers are larger than the headings and their labels.
Before a heading is 32 points and after it 8; ordinary parts have 20 points before them, and chart labels clear their top axis figure.
Folds and timeline entries use the same part spacing.
At 940 points or more, consecutive sections each containing exactly one table use two equal columns when every table fits after its first text column narrows; otherwise they stack.
Panels are 16 points apart in both directions.
A boxed long table in the shorter column grows to meet the other column or until all its rows fit; if there are several, the last grows.
Sections are assigned in file order to the shorter estimated column, left on a tie, from their initial row counts; later figures and interactions do not change the assignment, and accessibility order stays file order.
Big numbers use equal columns of at least 160 points, balancing rows to avoid an orphan when possible, with the trend beside the number when it fits.
Consecutive bar, line, stacked bar and donut charts pair in file order when the available width allows each at least 340 points plus a 16-point gap; otherwise they stack.
In a run of three, the first two pair and the third takes the full row.
Errors and empty charts pair in the same way.
Full-screen diagrams still use the whole window.

An explicitly built `page-viewer` copy can show one checked file, a scrolling folder of JSON pages, or bundled samples (`report.json` and `spending.json`, including on an iPhone simulator).
Each file is checked before drawing; a refused or unreadable file shows its error without hiding the other pages.
The inspection window opens only when its launch flag is given.
It paints the app's page colour across the whole window in light and dark, following the device.
The ordinary build has no viewer entry point or bundled samples; no flag leaves the ordinary app unchanged.
The flags are specified in `app.md`, The toolkit.

A table of at most 20 original rows draws whole, without an inner vertical scroll; a longer table has a roughly 420-point vertical box ending partway through a row.
Tables still scroll sideways when narrow.
Columns are measured in their real fonts against their headings and all rows before searching or filtering; the page's `width` remains accepted but does not set their widths.
Spare space is shared equally between column gaps, not assigned to the first text column.
When space is short, the first text column narrows and wraps first, down to its longest word or 160 points, whichever is less, but never below 80 points; the table then scrolls sideways.
Panel text and row rules align 16 points from its edge.
Headers and cells share an inset, with rules under the header and between rows and tabular digits where available.
Plain counts and money have thousands commas.
Money uses whole dollars throughout a table column including its total, a chart including its axis, or one big number when any of its figures has magnitude at least 100; otherwise it uses cents.
A nonzero amount that rounds to zero in whole dollars reads `<$1` or `-<$1`; accessibility uses the same text.
Search matches any cell as shown, without case, and also without commas.
Each filter is a fold under the search field that holds its column to one value.
A header press sorts, with empty cells last.
Groups come in the order of their first row, and totals sum the rows that pass the search and filters.

A diagram is Mermaid text the app builds, drawn with `rune-mermaid`.
An error takes its place if the boxes or links drawn differ in number from the page's.
A press opens it over the whole window, in a layer the screen showing the page adds, where it zooms.

New figures for an open page keep search text, filters, sort, open folds and scroll position, and each held value still in the rows.

## What the tests showed

The test viewer's Mac measurement runner is `app/measure-viewer-mac.sh <report-file>`, run from a logged-in screen.
It builds release with `page-viewer` (through a slot only when `YARD_JOB` is set), opens both bundled samples separately, then zero and ten pages, and records device, OS, frame logs and RSS after 15 seconds for each process.
It writes only the report and build output, uses no sign-in or ordinary app preferences, and stops only its own windows.

With `YARD_PAGE_MEASURE=1`, first draw starts immediately before loading the source and ends at Rune's first `on_frame_drawn` callback on the Mac, or `on_ready` on iOS after its first drawn frame.
It includes file reading, checking, constructing the view, layout and rendering/submission, but excludes process launch and GPU prewarm.
For ten pages the viewer scrolls top to bottom, 40 points per drawn frame, requesting frames at 60 Hz.
On the Mac it logs every interval between successive drawn callbacks with its ending offset.
On iOS the `ui_frame_poll` signal instead times from frame to frame on the UI thread: a poll at the requested offset completes a step, while an unchanged offset requests it again without counting a step.
These polls do not measure what reached the screen.
The first interval is reported apart and left out of the slowest, median, count and budget comparison.
An offset that matches neither the last requested target nor the previous offset, within 0.5 points, marks the run disturbed by other scrolling; a disturbed run is repeated and is not scored as a hit or a miss.
These intervals include timer/vsync scheduling and UI-thread work, not verified on-screen scanout.
The pinned toolkit is Rune; its iOS driver does not call the frame-drawn callback, so the phone uses ready and poll signals instead.
The after-presented signal did not fire in the earlier simulator run.

The runner reads the structured `yard-page-measure` lines and reports hits or misses against 100 ms, 16.667 ms (a 60 Hz frame budget) and 30 MB (decimal) of process RSS growth.
A frame-budget hit is not proof of zero physical dropped frames.
Missing, invalid or duplicate timing lines are unmeasured, never replaced by process launch time.
In a measurement run on an Apple device the inspection viewer also logs its own resident memory in bytes at 15 seconds after process start, in a `memory` event; a null, invalid, missing or duplicate figure is unmeasured.
RSS without completed draw/scroll callbacks does not establish the memory target.

### Real iPhone inspection run

On a Mac with Xcode and a paired, trusted and unlocked iPhone, install the inspection copy with `python3 app/install.py iphone --page-viewer`.
It uses the normal identifier, profile and entitlements and installs over the existing app without uninstalling it; reinstall the ordinary copy with `python3 app/install.py iphone` afterwards.
The measured viewer uses Rune's keep-awake while it runs; the ordinary app and unmeasured viewer do not.
Do not touch the phone while measuring; each case replaces the running instance of this bundle.
Find its devicectl device identifier with `xcrun devicectl list devices` and use the configured iPhone bundle identifier.
Run `python3 app/measure_viewer_phone.py DEVICE BUNDLE --with-pages-bytes N --without-pages-bytes N --size-method 'describe both builds and exports' > report.txt` from the repo root.
The runner launches each bundled sample alone, then zero and ten pages; it captures the console for 25 seconds per case, and records the frame logs, the app's own 15-second RSS, and the same targets as the Mac report.
An exit, launch error, locked device, missing callback, incomplete scroll, invalid or duplicate memory event is named or marked unmeasured, not scored as a figure.
A disturbed scroll is repeated, not scored; a frame budget hit is not proof of scanout or zero physical dropped frames.
The runner does not install, uninstall or access the normal app's data, but it does terminate an existing process with the same identifier before each launch.

On 2026-12-31, test copy `f32afcbc9334` recorded three rounds of RSS in decimal MB: report page 62.9, 62.4, 62.7; spending page 70.7, 70.6, 70.5; no pages 52.0, 51.5, 51.4; ten pages 75.5, 74.8, 75.2; ten minus none 23.5, 23.3, 23.8.
Scrolling did not complete, so those memory differences do not score the target.

The size inputs are actual comparable per-device download-size estimates in bytes from the same distribution/export method, not the installed bundle size, the inspection binary size, or a zip made by this runner.
To make the comparison without adding a shipped setting, build the ordinary release at the measured revision and a temporary source-only variant of that same revision without page drawing, using the same toolchain, signing, version, device thinning and distribution export for both.
In the temporary variant replace `app/src/ui/thread/pages.rs` with a stub providing an empty default `Pages`, a no-op `landed`, `show` and `layer`, `take` returning `None`, and `split` returning the post's unchanged text and `None`; leave the rest of the app unchanged and do not enable `page-viewer` in either size build.
This disconnects the page renderer and its page-specific dependencies from the normal app; check the resulting linked binary and export report to confirm they were eliminated, since runtime suppression alone does not remove their code.
Use Xcode's distribution thinning report or the same App Store Connect per-device download-size estimate for both exports, record which in `--size-method`, and retain the temporary patch and both export reports with the figures.
This comparison includes the posted-page integration as well as the renderer, and compiler/linker sharing may affect the delta; do not call it an exact accounting of individual dependencies.
If those two comparable estimates or a verified no-page build are unavailable, leave download size unmeasured instead of substituting installed sizes.

### Apple runtime figures for the inspection slice

A release `page-viewer` copy was measured on a real iPhone on 2026-12-31, in three rounds timed inside the app, not at the screen.

| Measure | Round 1 | Round 2 | Round 3 |
|---|---:|---:|---:|
| First draw, report, ms (target under 100) | 66.2 | 63.3 | 65.9 |
| First draw, spending, ms (target under 100) | 105.7 | 107.4 | 63.3 |
| Frames over 16.667 ms of 300, ten pages (target none) | 14 | 15 | 18 |
| Slowest frame, ms | 24.9 | 24.1 | 27.1 |
| Median frame, ms | 8.361 | 8.360 | 8.353 |
| Ten pages minus none, decimal MB (target under 30) | 26.9 | 27.2 | 27.0 |

The iPhone simulator's first-draw and scrolling figures, the actual Mac installed bundle size, and actual App Store download sizes remain unmeasured.
Simulator RSS without draw/scroll callback logs does not establish the memory target.

A later release page-viewer copy measured on 2026-12-31 with the t-3464 meter missed 15, 19 and 16 of 300 counted scroll intervals in three rounds; the worst was 23.5 ms against the unchanged 16.667 ms budget.
Across the rounds, late offsets recurred every 80 points from about 200 to 900, with intervals of 18 to 20 ms and main-thread CPU of 2 to 5 ms, rising to 7 to 13 ms near 720 to 920 points.
They then recurred every 160 points from 1,320 to about 2,120, with intervals of 17 to 23.5 ms and CPU of 4 to 7 ms.
Median CPU per step was 5.7 ms; at most five of 301 steps exceeded 8.3 ms, and the first step took 15 to 16 ms in two rounds.
These CPU and interval figures do not name the wait or prove a frame reached the screen.

A subsequent ten-page run recorded 14 late intervals of 338.
Its system trace found the main thread waiting in `-[CAMetalLayer nextDrawable]` (`semaphore_timedwait`) for an average 11.5 ms of those intervals, against 5.2 ms of app work; at 760 and 840 points each took 8 ms, and at 880 points the app took 14 ms against 4 ms waiting.
Ten late intervals between 160 and 840 points coincided with 60 Hz screen frames averaging 16.68 ms, arriving 14 then 19 ms apart, while UIKit repeatedly dropped and remade its frame-rate request; from 960 points this rarely happened.
The other four were isolated 21 to 23 ms misses at 120 Hz, of unknown cause.
A phone run of build 39577c49a, with no trace taken, held one steady 120 Hz display-link request from the first scroll step through the ten-page case in both rounds; the screen still dropped to 60 Hz for a stretch early on.
Round 1 recorded 12 late frames of 338, round 2 recorded 17; the 160 to 840 point averages were 15.47 and 15.75 ms, against 16.68 ms in the recorded run.
The slowest frames were 27.9 ms at 800 points and 24.1 ms at 1,000, against 23.7 ms at 880 in the recorded run.
The 14 and 19 ms stretch ran from 280 to 800 points in round 1 and from 240 to 1,000 in round 2, against 160 to 920 in the recorded run: its start moved 2 or 3 frames later, and the frames inside it still alternated between 14 and 19 ms.
The lower average is therefore not a gain.
Counted apart from the 338, the first interval was 31.8 ms in round 1 and 10.4 ms in round 2; later single misses were 5 in round 1 and 7 in round 2, mostly 21 to 23 ms.
The steady request did not stop the early late frames, so the app remaking its request is ruled out as the cause of the 60 Hz stretch.
What holds the screen at 60 Hz there is unknown, and the cause of the later single misses is unknown too.

The iOS inspection meter records a `trace_scroll` event after a completed scroll, with each reached offset's elapsed milliseconds from source loading and its phone wall-clock Unix time in milliseconds, including the initial offset; repeated polls at the same offset are not anchors.
A missing wall-clock reading is null, not zero, and the event carries the scroll's disturbance flag.
To investigate a late interval, capture an Instruments System Trace of the phone while running the ten-page inspection case, retain the raw meter output and trace, align their absolute times after checking phone and trace clock agreement, and inspect the main thread's state and call stacks between the two anchors around the late offset.
Check successive wall-clock differences against elapsed-time differences and allow for clock skew and timestamp uncertainty; if the clocks cannot be aligned closely enough, or a timestamp is missing or the scroll disturbed, that interval is unmeasured rather than a finding.
The trace may distinguish a blocked call, runnable delay and active work, but neither the anchors nor a scheduler gap alone identify a resource; name a cause only when the trace supplies evidence for it.
The meter remains inspection-only and recording or tracing overhead may alter timing, so compare the instrumented run with the ordinary inspection runs.

Before the first release, on the owner's Mac and iPhone: first draw under 100 ms, no dropped frames while scrolling a thread with ten pages, under 30 MB for those ten, and the size added to the download is measured.
The iPhone missed two targets on 2026-12-31; pages are on there by decision, and t-3464 works on the misses.

A scroll miss is measured twice more on the same build.
A late frame (a counted interval over 16.667 ms) at the same offset in two of the three runs, or more than one late frame in any run, gets a ticket to find the cause.
Any other miss is recorded as a miss and is not tuned for.
The test viewer's miss blocks nothing; the release targets are measured again on a real thread with ten pages.

## Order of work

1. The format, the check and the guide, with queries filling parts, tried blind by our own models.
   Drawing on the Mac and iPhone, measured.
2. Pages in messages, and the four card properties.
   Built: storing a page with a post, its plain form for every reader, and drawing it in threads on the Mac, iPhone and iPad.
   Not built: the card properties.
3. Live pages, starting with spend: today against the last 7 days, cost per merged pull request, spend by model and by kind of work, and what is left of each subscription.
4. HTML with live figures.
   Built.

Storing pages changes the store, so a second role agrees to that step before it is built; for named pages the chief agreed.

## Rejected

| Instead | Why not |
|---|---|
| HTML with live figures kept by name, as `yard page put` keeps a page | The store holds a named page as checked JSON, and the app draws it. A file on a post already has an owner, a viewer and a seal |
| Pages as scripts: JSX, Blood, MoonBit, QuickJS or Luau | Each needs an engine in the app and limits to contain it. A slow built-in froze the JSX prototype and got past QuickJS's time limit. Parts cover nearly everything we want to show |
| Role-written HTML inside the app | A browser in the app, with its own look, memory and security. In the owner's browser it costs nothing |
| Roles writing Mermaid text | It drops what it cannot read without saying so, and the check could not count what was meant |
| Pages that approve, answer or run Yard | Pages are for understanding. A specific action can be added later, each with its own confirmation |

## Version 1 format and validation

The format uses the part properties in the tested page guide, except that cards are not page parts.
An `empty` part has a required `title` and optional `text`, takes no query, and is drawn centered in the app theme with an accessible label containing both lines.
Charts, tables and timelines keep their own empty text.
The title and text each share the 16 KiB string limit, and the part counts toward the page's part and nesting limits.
A page has version `v: 1`, a title, an optional note, optional named queries, optional `data`, and parts.
Each query is one statement beginning with SELECT or WITH after any leading SQL comments; filling still runs it through the read-only query path.
SQL line and block comments do not introduce quotes or statement separators; a trailing comment after the SELECT's semicolon is allowed.
Stats values may be strings, numbers or query-and-column references.
Each stat may also have `trend`, either an array of finite numbers oldest first or a query-and-column reference taking all rows in order.
A trend has at most 64 points; fewer than two shows no line and is not an error.
NULL, a missing column or a failed trend query errors the whole stats part, leaving other parts intact.
The line has no axes or hover, fits a phone and has an accessibility label stating its figures; plain text gives its first and last values (or names its query before filling).
Bar charts, donut charts, line charts, tables and timelines may instead name a query and its result columns in `from`; figures and `from` cannot appear together.
Bar charts, donut charts, line charts, tables and stat values may instead read shared rows with `of` ("Shared rows"); `of` cannot appear with figures or `from`.
Each `data` entry has `columns`, which are unique names, and `rows`, each an array with one cell for each column; its name cannot also be a query's.
`by`, `sum`, `split` and `filter` are refused without `of`.
In a table with `by`, that column is one of `columns` and every other one is `kind: number`.
In one stats part, `of` values may stand beside written or queried ones.
Formats are money (US dollars), number, percent (0–100), duration (milliseconds), and time (epoch milliseconds).
No formulas are supported, except the sum over shared rows.
Unknown keys are refused.

Bar charts accept either single `bars`, or stacked `labels` and `series`, or a `from` source: single bars use `query`, `name`, and `value`, while stacked bars use `query`, `label`, and `series` with named columns as for line charts.
The forms cannot be mixed.
Stacked values must be nonnegative; each series has one value per label.
Stacked bars show a legend and an accessible description of their figures.
The existing single-bar form is unchanged.

Limits: 512 KiB per file, 256 parts, eight levels of parts, ten queries, 2,000 table rows, 16 table columns, 2,000 shared rows with 16 columns, 64 chart points or bars, 64 points per stat trend, eight chart series, eight donut slices, eight stats, 40 timeline items, 12 graph nodes, 18 graph edges, and 16 KiB per string.
Numbers must be finite; donut slice values must also be nonnegative.
A donut has `id`, optional `label` and `format`, and either `slices` (objects with `name` and `value`) or `from` with `query`, `name` and `value` columns.
Empty slices are allowed.
Graph edge endpoints must name nodes, and positions are forbidden.
The limits on bars, points, series and slices hold for the unfiltered groups of shared rows.
A query reference must name a declared query, and `of` a query or a `data` entry.
Validation does not run queries.
`yard page check <file>` sends the file to yardd for this validation and returns its plain-text form, naming each query that feeds a part rather than evaluating it.
Invalid input is refused with locations and reasons.
Configured roles, the owner and admin may check; a lane may not.
These limits supersede the earlier prototype guide's limits.
