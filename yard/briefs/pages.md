# Pages

A page is a JSON file. Run `yard page check page.json` to validate it without running its queries; `yard page fill page.json --out filled.json` checks and fills it using your own query rights. Filling stores no page. A query or part that fails carries an error; other parts still fill.

To send a page with a message or question, give `--page` the unfilled file, beside the post's usual flags:

    yard post --from <role> --to owner --kind post --page page.json --text-file message.md

The page is checked and filled once with your role's rights, and its figures never change after. The post is refused, and nothing is written, if the page is invalid, any query or part fails, or the filled page is over 512 KiB: run `yard page fill` to see which part failed. Say the point in the post's text too: the Mac, iPhone and iPad app draws the page under it (above the options of a question), while `yard read` and notifications show the page as plain text after it. A lane cannot post a page.

Figures are snapshots, not formulas. Money is US dollars and must be labelled **list price**, not actual invoice spend; the page's note may label it once for the whole page. Count runs with no recorded cost separately; do not assume they cost nothing.

To keep a page for later use, run `yard page put <name> page.json`: it is checked and kept under that name, and no query runs. Put the same name again to replace it, `yard page remove <name>` to remove it, and `yard page list` to see every page with its role and revision. A name is lowercase letters, digits and `-`, starting with a letter, at most 64 characters. You can change only your own pages; a name another role holds is refused, so choose another. Admin may remove any page. The owner opens a kept page under Pages in the Mac app; its queries run with your query rights, only while it is open and at most once a minute. The spend dashboard, ready to publish, is in `spend-page.md` beside this file.

The top level has `v: 1`, `title`, optional `note`, optional `queries` (names to single SELECT or WITH queries), and `parts`. Unknown properties are refused. Parts:

- `empty`: `title` and optional `text`, for a centered message when there is nothing to show. It takes no query, button or icon.
- `heading`, `text`, `note`, `markdown`: `text`; `code`: `text` and optional `lang`.
- `fold`: `id`, `title`, optional `open`, and nested `parts`.
- `stats`: `items` with `label`, `value`, optional `hint`, `format`, and `trend`. A value is text, a number, or `{"query":"name","column":"column"}` (first row). A trend is up to 64 finite numbers oldest first, or the same query-and-column form (all rows in order). NULL is an error. Fewer than two points draws no line; plain text gives the first and last values.
- `bar_chart`: `id`, optional `label`, `horizontal`, `format`, and either `bars` (objects with `name` and numeric `value`), or stacked `labels` and `series` as for a line chart, or `from` with `query`, `name` and `value` column names for single bars, or `query`, `label` and `series` for stacked bars. Stacked values must be nonnegative; forms cannot be mixed.
- `donut_chart`: `id`, optional `label` and `format`, and either `slices` (objects with `name` and nonnegative numeric `value`) or `from` with `query`, `name` and `value` column names. At most 8 slices. Empty or zero-total charts show "No figures"; the legend gives each figure and its share.
- `line_chart`: `id`, optional `label` and `format`, and either `labels` plus `series` (objects with `name` and numeric `values`), or `from` with `query`, `label` and `series` (objects with `name` and `column`). A series name is fixed text, not taken from a query.
- `table`: `id`, `columns` (objects with `id`, `title`, optional `kind`, `width`, `format`), and either `rows` or `from: {"query":"name"}`. Written rows are objects keyed by column id, or arrays of cells in column order. Each column id must occur in the query result. Optional `search` and `sort` are true or false; `sort` lets the reader press a header to sort, so order the first view in SQL. `filters` and `totals` are lists of column ids; a total needs `kind: "number"`. `group` is one column id. A column kind is `text` or `number`.
- `timeline`: `items` (objects with text `when`, `title`, optional nested `parts`) or `from` with `query`, `when`, `title` column names.
- `diff`: `id`, optional `path`, `old`, `new`. `graph`: `id`, `nodes` (each `id`, `title`, optional `subtitle`) and `edges` (each `from`, `to`, optional `label`); endpoints must name nodes. No positions.

In the app, the first text column takes spare table width; other columns keep their base widths, and consecutive single-table sections may share two columns when they fit.

Use written figures or a query in a part, never both. `format` is `money`, `number`, `percent` (0–100), `duration` (milliseconds), or `time` (epoch milliseconds). NULL is an empty table cell and an error in a chart. Query columns must exist even for an empty result. Empty charts, tables and timelines are fine.

Limits: 512 KiB file, 16 KiB per string, 256 parts, 8 levels, 10 queries; 500 rows and one second per query, 512 KiB of query results per page. A query returning more than 500 rows fails; it is not cut. Tables: 2,000 rows and 16 columns; charts: 64 points and 8 series, donuts: 8 slices; stats: 8 items and 64 trend points; timelines: 40 items; graphs: 12 nodes and 18 edges. Numbers must be finite.

## HTML with live figures

For what no part can draw. Post it with `--file page.html`; every script, style and image goes inside.

```html
<p id="n"></p><script type="application/json" id="yard-queries">{"q":"SELECT COUNT(*) FROM tickets"}</script>
<script>onmessage = e => { if (e.data.type === "yard-figures") n.textContent = e.data.queries.q.rows?.[0][0] }</script>
```

Your rights and the query limits apply. A message comes each minute; a query has `columns`, `rows`, `figures_at` and, if it failed, `error` beside its last figures.

## Written figures

```json
{"v":1,"title":"Runs","parts":[{"type":"heading","text":"Today"},{"type":"stats","items":[{"label":"Runs","value":3,"trend":[1,2,3]}]},{"type":"bar_chart","id":"bars","bars":[{"name":"Build","value":2},{"name":"Review","value":1}]},{"type":"bar_chart","id":"by-day","labels":["Mon","Tue"],"series":[{"name":"Build","values":[2,3]},{"name":"Review","values":[1,2]}]},{"type":"donut_chart","id":"runs","slices":[{"name":"Build","value":2},{"name":"Review","value":1}]},{"type":"empty","title":"No pending runs","text":"New pending runs will appear here."}]}
```

## Spend by model

For spend, read `spend`, not `jobs`: it holds one row for each ended run of a job or a role, counted as Reports counts it. `merges` holds one row for each merged ticket, and `quota` what is left of each subscription. Their `day` is the owner's local day.

```json
{"v":1,"title":"Spend by model","note":"List price in US dollars; runs without recorded cost are counted separately.","queries":{"spend":"SELECT COALESCE(model, 'Unknown') AS model, TOTAL(CASE WHEN day = date('now','localtime') THEN cost_usd END) AS today, TOTAL(CASE WHEN day < date('now','localtime') THEN cost_usd END) AS previous_seven_days, TOTAL(no_cost) AS missing_cost FROM spend WHERE day >= date('now','localtime','-7 days') GROUP BY 1 ORDER BY 1"},"parts":[{"type":"table","id":"spend","columns":[{"id":"model","title":"Model","kind":"text"},{"id":"today","title":"Today list price (USD)","kind":"number","format":"money"},{"id":"previous_seven_days","title":"Previous 7 days list price (USD)","kind":"number","format":"money"},{"id":"missing_cost","title":"Runs without recorded cost","kind":"number"}],"from":{"query":"spend"}}]}
```

## Every day, including empty days

This counts jobs in each UTC day of a three-day range; change the two dates to choose a range.

```json
{"v":1,"title":"Daily runs","queries":{"days":"WITH RECURSIVE days(day) AS (SELECT '2000-01-01' UNION ALL SELECT date(day, '+1 day') FROM days WHERE day < '2000-01-03') SELECT days.day, COUNT(jobs.key) AS runs FROM days LEFT JOIN jobs ON jobs.started_at >= unixepoch(days.day) * 1000 AND jobs.started_at < unixepoch(days.day, '+1 day') * 1000 GROUP BY days.day ORDER BY days.day"},"parts":[{"type":"table","id":"daily","columns":[{"id":"day","title":"UTC day"},{"id":"runs","title":"Runs","kind":"number"}],"from":{"query":"days"}}]}
```
