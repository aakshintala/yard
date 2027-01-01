# Pages

A page is a JSON file. `yard page check page.json` checks it without queries; `yard page fill page.json --out filled.json` also fills it with your query rights, storing nothing. Failed queries or parts carry errors; the rest fill.

To send a page, give `--page` the unfilled file, beside the post's usual flags:

    yard post --from <role> --to owner --kind post --page page.json --text-file message.md

The page is checked and filled once with your role's rights; its figures never change. An invalid page, a failed query or part, or over 512 KiB filled refuses the post: run `yard page fill` to see why. Say the point in the post's text too: the app draws the page under it (above a question's options), while `yard read` and notifications show plain text after it. A lane cannot post a page.

Money is US dollars and must be labelled **list price**, not invoice spend; the note may label the whole page. Count runs with no recorded cost separately.

To keep a page, run `yard page put <name> page.json`: it is checked and kept, no queries run. Put the same name to replace it; `yard page remove <name>` removes it and `yard page list` shows roles and revisions. A name is lowercase letters, digits and `-`, a letter first. You can change only your own pages. The owner opens a kept page under Pages in the Mac app; its queries run with your rights only while open, at most once a minute. The spend dashboard is in `spend-page.md` beside this file.

## Charts and tables share rows

Select the rows once, as one query; each chart, table or sum names it with `of` and says how to group it. Then a press on a bar, slice or row filters every other part on those rows. Do this unless figures share no rows with others.

```json
{"v":1,"title":"Spend by model","note":"List price in US dollars. No cost: runs with no price recorded.","queries":{"runs":"WITH RECURSIVE d(day) AS (SELECT date('now','localtime','-6 days') UNION ALL SELECT date(day,'+1 day') FROM d WHERE day < date('now','localtime')), s AS (SELECT day, COALESCE(model,'Unknown') AS model, TOTAL(cost_usd) AS usd, COUNT(*) AS runs, TOTAL(no_cost) AS missing FROM spend WHERE day >= date('now','localtime','-6 days') GROUP BY 1,2) SELECT d.day, s.model, COALESCE(s.usd,0) AS usd, COALESCE(s.runs,0) AS runs, COALESCE(s.missing,0) AS missing FROM d LEFT JOIN s ON s.day = d.day ORDER BY d.day"},"parts":[{"type":"stats","items":[{"label":"Spend, 7 days","value":{"of":"runs","sum":"usd"},"format":"money"}]},{"type":"bar_chart","id":"days","label":"Spend each day","of":"runs","by":"day","sum":"usd","format":"money"},{"type":"table","id":"models","of":"runs","by":"model","columns":[{"id":"model","title":"Model"},{"id":"usd","title":"Spend","kind":"number","format":"money"},{"id":"runs","title":"Runs","kind":"number"},{"id":"missing","title":"No cost","kind":"number"}]}]}
```

- `bar_chart`, `line_chart`: `by`, `sum`, optional `split` (a second text column: stacked bars, or a line each). `donut_chart`: `by`, `sum`. `table`: with `by`, a row per value, its `columns` being the `by` column and number columns, each summed; without, the rows themselves. A stat's `value`: `{"of":"runs","sum":"usd"}`.
- The only arithmetic is a sum. To count, select `1 AS n` and sum it. Averages and ratios need their own query.
- `by` and `split` hold text; a row with NULL there is left out of that part only, so a day with no spend keeps its bar, as above. Summed columns hold numbers; NULL adds nothing.
- Bars and lines keep the order of the rows; donuts and tables with `by` come largest first.
- `"filter": false` keeps a part out of filtering.
- `of` may also name rows written by hand in the top-level `data`, as in the last example.

`yard page check` and `put` name charts and tables that each use their own `from`: those will not filter each other.

For spend, read `spend`, not `jobs`: it has one row per ended job or role run, as Reports counts it. `merges` has one row per merged ticket; `quota` has subscription balances. Their `day` is the owner's local day.

## The format

The top level has `v: 1`, `title`, `parts`, and optional `note`, `queries` (names to single SELECT or WITH queries) and `data`. Unknown properties are refused. Charts and tables take `of`, written figures or `from`, never two of them. Parts:

- `empty`: `title` and optional `text`, for when there is nothing to show.
- `heading`, `text`, `note`, `markdown`: `text`; `code`: `text` and optional `lang`.
- `fold`: `id`, `title`, optional `open`, and nested `parts`.
- `stats`: `items` with `label`, `value`, optional `hint`, `format`, and `trend`. A value is text, a number, or `{"query":"name","column":"column"}` (first row). A trend is up to 64 finite numbers oldest first, or the same query-and-column form (all rows in order). NULL is an error.
- `bar_chart`: `id`, optional `label`, `horizontal`, `format`. Written: `bars` (`name`, `value`), or stacked `labels` and `series` (`name`, `values`), not negative. `from`: `query`, `name`, `value` columns, or stacked `query`, `label`, `series` (`name`, `column`).
- `line_chart`: `id`, optional `label`, `format`; `labels` and `series`, or `from`, as for stacked bars. A series name there is fixed text.
- `donut_chart`: `id`, optional `label`, `format`; `slices` (`name`, `value`, not negative) or `from` with `query`, `name`, `value`.
- `table`: `id`, `columns` (`id`, `title`, optional `kind` (`text` or `number`), `width`, `format`); `rows` (objects by column id, or arrays) or `from: {"query":"name"}`. Column ids are the query's columns. Optional `search` and `sort` (true: a header press sorts), `filters` and `totals` (lists of column ids; totals need number columns), `group` (one column id).
- `timeline`: `items` (objects with text `when`, `title`, optional nested `parts`) or `from` with `query`, `when`, `title` column names.
- `diff`: `id`, optional `path`, `old`, `new`. `graph`: `id`, `nodes` (each `id`, `title`, optional `subtitle`) and `edges` (each `from`, `to`, optional `label`); endpoints must name nodes. No positions.

In Pages, each chart and table has a panel, titled by its label or the heading over it. Columns fit without a `width`.

`format` is `money`, `number`, `percent` (0–100), `duration` (milliseconds), or `time` (epoch milliseconds). NULL is an empty table cell and an error in a chart. Query columns must exist even for an empty result.

Limits: 512 KiB file, 16 KiB per string, 256 parts, 8 levels, 10 queries; one second and 500 rows per query, or 2,000 rows and 16 columns when read with `of`; 512 KiB of query results per page. A query over its rows fails. Tables: 2,000 rows, 16 columns; charts: 64 points, 8 series, 8 slices; stats: 8 items and 64 trend points; timelines: 40 items; graphs: 12 nodes and 18 edges. Numbers must be finite.

## HTML with live figures

For what no part can draw: post it with `--file page.html`; every script, style and image goes inside.

```html
<p id="n"></p><script type="application/json" id="yard-queries">{"q":"SELECT COUNT(*) FROM tickets"}</script>
<script>onmessage = e => { if (e.data.type === "yard-figures") n.textContent = e.data.queries.q.rows?.[0][0] }</script>
```

Charts in the file filter each other too, by default: query the rows once, paste the whole of crossfilter2 (`crossfilter.min.js`) into a `<script>`, as the file may load nothing from outside, give each column a dimension, and let a press filter its dimension and redraw every chart. Keep the held values when new figures come.

Your rights and the query limits (500 rows) apply. A message comes each minute; a query has `columns`, `rows`, `figures_at` and, if it failed, `error` beside its last figures.

## Written figures

```json
{"v":1,"title":"Runs","data":{"runs":{"columns":["day","kind","n"],"rows":[["Mon","Build",2],["Mon","Review",1],["Tue","Build",3]]}},"parts":[{"type":"heading","text":"Today"},{"type":"stats","items":[{"label":"Runs","value":3,"trend":[1,2,3]}]},{"type":"bar_chart","id":"by-day","of":"runs","by":"day","split":"kind","sum":"n"},{"type":"donut_chart","id":"kinds","of":"runs","by":"kind","sum":"n"},{"type":"empty","title":"No pending runs","text":"New pending runs will appear here."}]}
```
