## Console

- `[console] listen` is a socket address such as `127.0.0.1:7878`.
  Absent, `yardd` opens no TCP port.
  Until the console has sign-in, an address that is not loopback fails to load (#61).
  `[console] origin`, optional, is a scheme (`http` or `https`), a host name or bracketed IPv6 address and an optional port, such as `https://box.example.ts.net`, for a proxy such as `tailscale serve`; anything else fails to load (#115).
  `[console] rp_id` is the WebAuthn relying party id of the owner's passkeys: the host of `origin` or a parent domain of it.
  It needs `origin`, which must then be `https`, or `http` on `localhost`, or `yardd` does not start.
  Without `rp_id` the console refuses every write (#88, `design/console-api.md`, Passkey).
  `[console] session_days` (default 7, at least 1) is how long a passkey sign-in lasts (#211).
  `[console] app_ids` (default none) lists the Yard app's identifiers: `GET /.well-known/apple-app-site-association` answers `{"webcredentials": {"apps": [...]}}` with them as `application/json`, and is 404 while the list is empty (`design/app.md`, Server).
  `GET` and `HEAD` of that path alone are also answered when `Host` is the `rp_id` host with no port or with port 443, so the owner can forward it from port 443 when `origin` names another port.
- `yardd` serves `yard/console/` compiled into the binary: `index.html` at `/`, `app.js` and `app.css` at their names, and the passkey enrol page at `/enrol` with `enrol.js`.
  The service worker, manifest, icon, typeface and vendored parser are deleted with the page (console-api.md, The page's end).
  The fixtures are not served.
  `GET /api/push` carries `key_fingerprint`, the form `yardd` logs and `yard push rotate` prints, and `key_made_at` in RFC 3339.
  `GET /api/system` returns the system table of `docs/design/console-api.md`, with `quota[]` from `Store::fuel` (`store/fuel.rs`): one row per subscription the feed last read, its burn rate from `quota_history` (migration `202612151500_quota_history`, written by the feed reader each read, at most every 15 minutes per subscription, kept 30 days) and its projection to its reset (console-api.md, "Fuel").
  It also returns `models`, the measures of `docs/design/models.md` section 5 over the last 7 days, which no page draws yet (t-184): `days` (7); `providers[]`, one per provider a job started on or failed a limit on, by name, each `{provider, picks: {started, fallbacks}, tokens, limit_failures}`: `started` counts the jobs whose latest `job.model_picked` is in the window, `fallbacks` those of them whose pick passed an entry over (its `skipped[]` is not empty), `tokens` their rows' input plus output tokens, and `limit_failures` the `job.retried` records with `rule` `quota` in the window, against the provider the job's row records; `model_moves` `{moves, tickets, merged_clean, share}`: the `unparked` records in the window that carry a `model`, the tickets they moved, how many of those merged after their last move with no `parked` between, and that as a whole percent of `tickets` (null with none), so zero until `yard unpark --model` exists (D-184-1); `waited_minutes[]` `{step, minutes}`: per step, the whole minutes the `quota:<step>` conditions were open within the window (a wait opened before it counts from its start), to their close or now, longest first.
  `GET /api/rounds` carries `round_models[]` `{ticket, round, model, provider, fallback}`: for each ticket merged in the window, each `build.done` (round 0) and `fix.done` (its `round`, else its place among the ticket's fixes) in record order, with the model and provider on the row of the job it names (null when it names none) and whether that job's latest `job.model_picked` was a fallback.
  Each `passkeys[]` entry carries `id`, the credential's row id and no key material, which `POST /api/passkeys/{id}` takes.
  `GET /api/settings` carries `operating[]`: `{key, value, default, bound, set_by, why, at, ignored, decision}` for each key `yard settings` lists (`value` and `default` as JSON, or `yard settings`' text where that is not one TOML value; `bound` in words); `kept[]`: `{key, value}` for exactly `console.file_script_hosts`, `console.push_hosts` and `service.backup_dir` (as `{host, directory}`, the host being the configured host that runs in `yardd`), never a key, a token or a path to either; and `files.used_bytes`, the bytes `files/` holds by the count the upload check uses.
  `POST /api/settings` (a session write) takes `{key, value, why}` or `{key, clear: true, why}` and is `yard set` by `owner`, refused 400 with its words.
  `POST /api/passkeys/{id}` (a session write) takes `{label}` (1 to 64 bytes) or `{remove: true}`; removing the last live passkey is refused 409, and a removed one's sessions end.
- `GET /api/tickets` and `GET /api/tickets/{id}` give each ticket's `milestone` (or null) and `labels`.
  `GET /api/tickets/{id}` gives `threads[]`, `{topic, title, place}`, one per thread holding a post whose text names the ticket as `t-<n>` (a word, so `t-45` does not name `t-451`) and one for its comment thread, by root, oldest first; `place` is `#<slug>` for a channel, the role's name for a Direct thread (no channel; a standing topic or its split regardless of subscribers, or otherwise the owner and one role), else `General` (console-api.md (Channels are not tied to tickets)).
  It also gives `comments`, `{topic, to, count}`, and `POST /api/tickets/{id}/comments` writes to that thread (console-api.md, Comments on a ticket; t-2130).
- `GET` and `HEAD` read.
  Any other method under `/api/` is a write: once its `Host` and `Origin` pass, it gets 401 before anything else about it is checked unless it has what its tier needs (#211, `design/identities.md` section 4).
  Every write needs a live session: the `yard_session` cookie that `POST /auth/login` sets (`HttpOnly`, `Secure`, `SameSite=Strict`, `Path=/`, for `session_days`), else 401 `{"error": "sign_in"}`.
  A `POST /auth/login` body with `"token": true` gets no cookie: its answer carries the session as `"token"` with `"expires_at"` (Unix ms), a new session made and kept as the cookie's is, ended the same three ways.
  A request with an `Authorization: Bearer` header is authenticated by it alone and its cookie is not read: a live console session's token makes it that session's, and anything else (a role's or a worker's token included) is 401 `sign_in`, whatever cookie came with it.
  `/v1/command` refuses a console session's token as an unknown token.
  A reply, a close, a note and an answer to a question whose `keep_list` is false need nothing more.
  Any other write (an answer to a keep-list question, the action buttons) is one-use: it needs a challenge `POST /auth/challenge` issued to that session for that request.
  With `[console] signed_writes` on it carries, in `X-Yard-Assertion`, a passkey assertion over that challenge, else 401 `{"error": "assertion_required"}`.
  With it off (the default) it carries the challenge's id in `X-Yard-Challenge` and no assertion, else 401 `{"error": "challenge_required"}`.
  Either way the challenge is consumed by a conditional delete in the write's own transaction, so a write that fails leaves it, and only one of two submissions runs.
  A refusal's reason is in `detail`.
  A session ends at `session_days`, at `POST /auth/logout`, or when `yard owner revoke` revokes its passkey.
  Each owner post a write makes is recorded in `owner_writes` with the passkey's label and `signed`.
  `POST /auth/enrol/options`, `/auth/enrol`, `/auth/login/options`, `/auth/login`, `/auth/logout`, `/auth/challenge`, `/auth/approve/start`, `/auth/approve/options`, `/auth/approve` and `/auth/collect` take JSON only (415).
  The last four let an app sign in by the owner's approval in a browser and need no session (`design/console-api.md`, Approve an app).
  Any other method elsewhere gets 405.
  A `..`
  in the path gets 400, a request line and headers over 8 KiB get 431, a body over 64 KiB gets 413, an unknown path 404.
  At most 128 connections at once, a thread each; one over the cap is closed unanswered.
  Once a request is read it counts against a cap of its kind: 64 for `/v1/command`, 16 for the large reads, 16 for everything else; one over its cap is answered 503 with `Retry-After: 1`, with an empty body for a command and `busy` for the others (`design/console-api.md`, Connections).
  A client gets 5 seconds to send its whole request, then 5 seconds to read the whole answer, however it spaces its bytes.
  `Host` must be the listen address, `localhost` on its port, or the host of `[console] origin` (without its scheme's default port, as a browser sends it), or the answer is 421; a request with no `Host` gets 421, one with two `Host` or two `Origin` headers 400.
  A method other than `GET` and `HEAD` also needs `Origin` to be `http://` and one of the first two, or `[console] origin`, or the answer is 403 (#115), unless it carries a live session as `Authorization: Bearer`: a page on another site cannot add that header without a preflight, and `yardd` answers no preflight with an `Access-Control-Allow-*` header.
  Every response has `Connection: close`, `X-Content-Type-Options: nosniff` and a CSP starting `default-src 'self'`; `/api/` responses, and every refusal written before the path is known (400, 413, 431), add `Cache-Control: no-store`, and the console's own pages and scripts (`/`, `/app.js`, `/app.css`, `/enrol`, `/enrol.js`) `Cache-Control: no-cache`, so a rebuilt `yardd`'s page and `app.js` reach an open browser (t-57); other responses set none; a refusal to a `HEAD` request has no body (#61).

## Printed times

- Briefs, the CLI's text output, and the text `yardd` writes into posts, alerts, refusals and reasons give an instant in the zone of `[console] time_zone` (absent: `yardd`'s host zone), as `2026-12-24 1:13 pm PST`; the zone's short name tells apart the hour that repeats.
  A stored `at:` trigger is shown as `at:2026-12-24 1:13 pm PST`, and a bare day the CLI takes from an instant (an entry's `ended`, "held from", "blocked from") is the day in the zone.
  The zone never comes from the caller's `TZ`: `yardd`, or the config a `--direct` or `--backup` command loads, sets it.
- UTC stays in `--json`, `yard query`, logs, stored triggers, keys, file names and text sent to GitHub, and in the `--since` time of a command yard writes out to be run (`yard read --by <role> --since <time>`).
  Columns of epoch milliseconds (`yard read`, `yard events`, `yard lesson list`) stay, and no tab-separated column is added, moved or removed.
  The owner's cards keep their own form.
  Text already stored is not rewritten.
- `at:<YYYY-MM-DDTHH:MM>` without `Z`, and the start time of `yard stats pipeline --since`, are read in the zone.
  A time skipped when the clocks go forward is refused; one that occurs twice means the first.
  The printed form `at:2026-12-24 1:13 pm PST` (t-3268) is read back as the instant it names: its zone must be the zone the owner's clocks show on that date, else the refusal names the accepted forms.
  It stores the same `at:…Z` as the machine form.
