## Shared values below storage

The standalone `yard-values` crate (`values/src/values/`) owns shared identities, clocks (including the fake), passive runner/git/GitHub records, port errors, reference names, role and permission vocabulary, job-key parsing, limits and shared protocol constants.
It also owns event and step payloads (`event`, `step`), passive evidence notes, merge-review reset reasons (`merge_measure::Full`), and shared ticket records (`ticket`, including `EventRow` and `ReviewKind`), plus pipeline schema/defaults, pure pipeline/form loading and validation, and round values/rules.
These modules depend only on each other and external libraries, including in tests; they do not import storage, config, adapters or orchestration.
Existing paths under `types`, `ports`, `config`, `worker`, `dispatcher` and the other former owners re-export the same definitions, not copies.
Stored and wire shapes, error text, reference names and clock behaviour do not change.
Configured pipeline selection from Config, model-family validation and store-backed checks stay upstairs; PipelineSetting and pure ticket-kind selection live with the lower loader.
Alerts, Questions, Standup and Sweep are lower routing inputs too, with their existing defaults and fallback rules; config retains parsing and role validation and re-exports the same types.
Storage takes FormInputs and per-repo environment hints without Config conversion.
Compatibility Store builders that accept Config live in `config::store_inputs`; opening a configured store and the settings in force are in `settings/opening.rs`, which calls the store's own open with plain values; routing refusals, role-default synchronization and backfills remain in store.
The pure history walk lives in `values/src/values/pipeline_history.rs` with facts, placement and group membership.
Release-time maximum-round checks still read the ticket's current configured pipeline, not a captured old limit.
Canonical failure identity/matching and pure workflow assessment live in the same crate.
Workflow permission questions and transactional held-push writes remain in store and conductor.
No dependency, including a dev-dependency, points back from yard-values to yard.
Configuration publishes explicit host display names into a passive lower map; error formatting uses that map, never config.
The build-specific VERSION stays in yard.
Application-owned extension traits assemble configured pipelines and redactors on the shared values; pure park-hint assembly lives in `values::step`, with matching and hint inputs in `values::environment_hint`.
The values crate contains no callback into application owners.

The admission/history rules are shared below scheduling too: runner values own reviewer/build-slot/job-slot classification; `values::admission` owns lane standing and wait classification, and `values::admission_history` owns ordered placement, saved-work, rerooting, resume-age and stop/release readers.
The store-backed admission reader supplies facts without changing query order or short circuits; dispatcher retains its former public reader paths as exports.
`store::event_read` owns strict StoreError conversion and lenient logging/drop accounting, re-exported through the conductor's old path.
Passive decisions and amendments and their pure conversion live in `values::decision`, with the old store and conductor paths retained.
SQL, transaction boundaries, refusal text, release-time checks and scheduling remain in their original layers.

Runner request assembly and port traits remain upstairs.
`ticket_state::step` keeps the compatibility re-export of pure park-hint assembly.
Configured hint inputs are assembled upstairs.
Merge measurement stays in `ticket_state::measure`; its passive records live below.
Existing `ticket_state` and conductor paths re-export the same payload definitions; event names, defaults, serialized histories and decode errors are unchanged.
The redaction core (`values::redact`) and shared secret remover/log rules (`values::secret_removal`) also live below storage and the adapter.
Their inputs are explicit values; config/key-file loading and GitHub write wrappers remain upstairs, with compatibility re-exports.
`values::tokens::TokenCache` owns shared live token holdings and an opaque adapter-state attachment; HTTP/workflow cache state stays in the adapter's specialization.
Storage keeps only `LiveTokens`, a shared view that sees tokens minted after the store was opened.
Every writer still redacts at the final store write boundary; token binding, refusal rules, expiry and masking behaviour do not change.
See [store-crate.md](../design/store-crate.md).

## Rental port

The check-machine `Rental` port, its fake and boat.dev adapter live in `src/ports/rental/` (machines.md, Check machines).
It exposes service facts and bounded operations; `src/service/check_machines.rs` decides what is sent.
A label lookup precedes each create; callers serialize creates for a label and must resolve multiple matches.
`NoAnswer` on a changing call does not imply failure.
Unknown machine and command states are never guessed.
Deadlines passed to the port are absolute Unix seconds.
`longest_deadline` is how far ahead this account may set one, which a free trial makes shorter than the service's own limit.
Rental keys are read for each request and must not appear in logs or errors.

The rental port also exposes confirmed deletion: a caller supplies the id twice and treats `Gone` as success.
The fake can lose changing-call answers, return `Busy`, lose a machine or stop it at a test-clock deadline.
The boat adapter sends the confirmed id in `X-Ascii-Confirm-Delete` and reports an accepted operation as deleting; callers read until gone.
Standard input is wrapped in a redacted byte type and sent only as input, not command text; the existing boat adapter refuses non-UTF-8 input.
Shared redaction is in `src/ports/redact.rs`.

The `PrivateNetwork` port, fake and Tailscale adapter in `src/ports/network/` issue redacted join keys, find devices and remove them.
Join keys represent single-use, ten-minute, preapproved, non-ephemeral keys carrying the configured tag.
The adapter checks that tag before removal, reads the two-line OAuth credential and obtains a fresh in-memory token per call.
Calls are bounded and a lost answer may mean the action happened.

Check-machine accounting lives in `src/store/check_machines.rs` and follows [check-machine spending](../design/machines.md#check-machine-spending).
`check_machine.reserved`, `check_machine.started` and `check_machine.usage` are per-ticket annotations, not check receipts.
A key's newest usage event is its bill.
A sent check's job handle is `check-machine:<job key>`, and `Git::saved_head` reads the head saved on the remote before one is sent.

## Check-machine fallback

`JobRunner::rerun_check` accepts the remote log and JUnit report for a named failure, after the normal local gate has granted a build slot and token.
Live and worker runners persist them with the check order and reuse the existing local rerun, base comparison and repair; a runner without this support runs a whole local check instead.
No remote failure grants a host mark or fails a ticket by itself.
The first wait and both logs survive the fallback; `check_machine.wait` and `check_machine.failure` are evidence events, never receipts.
Their payloads and the exact-head rule are owned by machines.md, Fallback evidence.
A worker exposes the combined remote and local output as its ordinary `stdout` or `rerun/stdout` job file, leaving the raw logs unchanged.

## Live build history

`Git::build_history` reads the complete local ancestry of a build only when the build is in the locally held main and the clone is not shallow; it fetches nothing and reports an error when the history cannot be trusted.
Before starting a yardd run, the service supplies the result to the store outside its transaction.
The run keeps the repo and commit set (or an unavailable marker) so startup firing and later add-time checks use the same fact across store connections; other repos retain their event-order rule.

## Page check

`yard page fill <file> [--out <path>]` follows [the page filling rules](../design/pages.md#filling-a-checked-page).
Only configured roles, the owner and admin may fill; lanes are refused.
Each named query runs once.
`--out` writes the result on the caller's machine.

`yard post --page <file>` makes the same check and fill with the sending role's rights, before the post's transaction and outside every write lock, then writes the filled JSON and its plain form as one `post_pages` row in the transaction that writes the post.
A page that fails the check, any failed query or part, a filled page over 512 KiB, a lane or unconfigured sender, and a kind other than a message or question refuse the post with nothing written.
A row never changes, no list of posts reads it, and `yard query` has no view of it (design/pages.md, "A page on a post").

`yard page check <file>` follows [the page validation rules](../design/pages.md#version-1-format-and-validation); callers other than configured roles, the owner and admin are refused under every authorization mode.
It stores no page.
Success exits 0.
A page where two or more charts or tables each use their own `from` passes, with one more line in the text naming them and saying they will not filter each other; `yard page put` adds the same line, in its text only.
`--json` returns the text in `text`.

- The activation check (harness.md, "When a tool updates").
  When the dispatcher starts a queued activation, after it picks the run's model, it reads the version of the tool serving that model: `--version` of the `[harness.<name>]` program, looked up on `[jobs] path`, killed after 10 seconds and then not asked for a minute.
  A version with no pass leaves the row `queued` with the reason in `activations.held` (`held` in the JSON of `yard activation list` and `show`, and ` held: <why>` on the line).
  `yardd` runs `[jobs] activation_check` with `<tool> --program <file>` added, one at a time per tool, its stdout and stderr in `<[jobs] state>/tool-check/<tool>.json` and `.log`.
  It reads the JSON report's `driver`, `version`, `result` and `steps` (`step`, `name`, `required`, `result`, `detail`; eval.md section 12) and keeps them per host and tool in `tool_checks` (migration `202612301002_tool_checks`): `passed` lets roles start; `failed` holds them; any other result, a report of another tool or version, no report, or a run over an hour keeps what that version had.
  A report's `version` matches when it is the whole `--version` line or its first word.
  A report of a version that is no longer installed is dropped.
  A step `failed`, required or not, raises one alert per tool and version to the chief, or to the owner when the report explicitly identifies an owner sign-in failure; ambiguous failures go to the chief.
  It names the roles using the tool and whether they are held or can continue, and is resolved when a later check of the tool passes.
  With the setting unset, the first version seen is kept as `unchecked` and goes on, any other is held, and each raises an alert to the chief naming those roles and explaining the hold on a later update; `[]` turns the hold off.
  A role placed on another host uses only its target's report: a pass is read from `tool_checks` with `<host>/<account>/<policy digest>` in the host column, for the version the target reports.
  That target's own runner makes the check (t-3255), by `JobRunner::target_check` ([roles.md](roles.md), "Provisioned target role runners"), with the same reading of the report, retry waits and time limit.
  Its alerts end in `:<host>/<account>`, so a pass on one machine ends no other machine's alert.
  `[]` drops the check and still requires the tool installed and logged in; unset lets no placed role through.

## Named pages

`yard page put <name> <file>` checks the page as `page check` does, then keeps the file as sent under the name, running no query.
A configured role adds a name nobody holds and replaces one it owns, which adds one to its `revision`; the owner, admin, lanes and every other caller are refused.
A name is `[a-z][a-z0-9-]*`, at most 64 bytes, and belongs to one role across the whole store, so another role's name is refused.
An invalid page is refused with locations and reasons, and the page kept before stays.
`yard page remove <name>` is for the role that owns the page, and for admin on any page.
`yard page list` gives each page's `name`, `role`, `revision`, `created_at` and `updated_at`, to whoever may check a page.
`--by` names only the caller, and these rules hold under every authorization mode.
The rows are in `live_pages` (migration `202612310750_live_pages`), written only by `store/src/store/live_pages.rs`.
`yard query` does not read that table.
A page whose role has left the config stays until admin removes it.

## Live pages

`src/service/console/pages.rs` owns the figures of the named pages and of the HTML files that name queries, in memory; nothing writes them to the store (`design/pages.md`, "Filling an open page" and "HTML with live figures").

- Only `GET /api/pages/{name}` and `GET /api/files/{id}/figures` start a fill, and only when `[console] pages` is on, the page's role is configured, and the page's last fill started 60 seconds ago or more by the monotonic clock.
- The read never waits for a fill.
  It answers with the figures held, `filling` while newer ones are being read, and `refresh_secs` until the next read that may start a fill.
- Queries run through `store::query_at` as the page's role, so they have the views and refusals of that role's `yard query`, one second and 500 rows each.
  They leave no lookup record.
- The setting and the role are checked again before each query and before the result is kept.
- `yard config reload` drops the held figures as it puts the config in force: all of them with pages off, else those of roles the config no longer names.
  A fill under way for a dropped page keeps nothing.
- Held figures belong to one name, role, revision and pair of times.
  A fill of a definition that was since replaced or removed is thrown away.
- Limits are on the JSON text held: 512 KiB a page, 8 MiB in all, the least recently opened dropped first.
  At most two fills run at once.
- A failed part keeps the last figures it filled with under the same definition; `failures` gives the reason and those figures' time by the part's place, such as `parts[1]` or `parts[0].items[2].parts[0]`.
- A file's figures follow every rule here: its role is the one that added the file, its definition is the queries it names, and it is held as `file:<id>`, which no page's name can be.
  The owner's own upload has no role and runs nothing.
  A failed query keeps the last `columns`, `rows` and `figures_at` it gave, with its `error` beside them.
- `pages::html::is_live` alone decides both that a file is given figures and that it is served sealed from every host; the two are never decided apart.
- A fill holds neither the dispatcher's lock nor a write to the store.

## Query views for figures

`yard query`, and so a page's query, also reads three views made for figures (t-3347).
They are temporary views on the caller's read-only connection, defined in `store/src/store/search/figures.rs`: they add no table, no migration and no write.
Every role reads the same rows.
A `day` is `YYYY-MM-DD` in the owner's local time, and every other time is epoch milliseconds.

| View | One row for | Columns |
|---|---|---|
| `spend` | Each run that ended, of a ticket's job or a role | `at`, `day`, `work` (`build`, `fix`, `review`, `prepare`, `roles` or `other`), `kind`, `model`, `cost_usd`, `no_cost` (1 when the run recorded no cost, whose `cost_usd` is then NULL) |
| `merges` | Each merged ticket, at its first merge | `at`, `day`, `ticket`, `repo` |
| `quota` | Each quota window last read from a subscription | `service`, `quota`, `percent_left`, `resets_at`, `read_at` |

Costs are at list price.
A column is added, never renamed or removed, because pages roles keep name them.
