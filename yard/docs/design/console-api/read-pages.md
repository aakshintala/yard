# Console API: live pages

Part of [console-api.md](../console-api.md).
What fills a page, and when, is in [pages.md](../pages.md), "Filling an open page".
The app reads both for its Pages place (pages.md, "Pages in the app"), and offers the place only when `GET /api/nav` says `pages` is true.

### GET /api/pages

Fixture: `fixtures/pages.json`.

Runs no page's queries.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `on` | boolean | Whether pages are on; `pages` is empty when they are not | `[console] pages` |
| `pages[].name` | string | The page's name | live_pages.name |
| `pages[].role` | string | The role that owns it | live_pages.role |
| `pages[].revision` | integer | 1 when added, one more at each replacement | live_pages.revision |
| `pages[].created_at`, `pages[].updated_at` | ms | When it was added and last replaced | live_pages |
| `pages[].role_configured` | boolean | False when the config has no such role any more; the page then never fills | the config in force |

### GET /api/pages/{name}

Fixture: `fixtures/pages/*.json`: `cost.json` a page whose second part's last query failed, `old-counts.json` one whose role is no longer configured.

404 when there is no such page, and for every name when pages are off.
Reading it is what keeps a page open: read it again about once a minute while it is on a screen, sooner while `filling` is true, and not at all once it is closed.

It has the fields of one `pages[]` row, and:

| Field | Type | Meaning | Source |
|---|---|---|---|
| `page` | object, or null | The page with its figures and `filled_at`, as `yard page fill` gives it. Null before the first fill ends, when its figures were dropped to make room, and when its role is not configured | memory |
| `filling` | boolean | Newer figures are being read, or wait for their turn | memory |
| `refresh_secs` | integer | Seconds until a read may start the next fill; 0 when one may now | memory |
| `failures` | object | By a failed part's place, such as `parts[1]`: `error`, and `figures_at` (ms), the time of the older figures the part still shows, null when it has none and carries its own `error`. A part that reads shared rows is listed the same way, and `page.data` holds the older rows | memory |
| `failure` | string, or null | Why the last fill gave no page at all; `page` is then the one before it | memory |
