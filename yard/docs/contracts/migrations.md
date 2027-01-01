## Migrations

Rented lane-host storage (machines.md sections 1 and 4) uses `rented_machines` for machine identity, operational state and the yes snapshot; `machine_ops` for durable intents and answers, with at most one open intent per machine, and what the service charged for each start; `machine_watch` for what the pass over a machine has seen and tried, one JSON row for each machine; `machine_runs` for priced time spans; `machine_costs` for service figures and notification state by UTC month; and `machine_host_capacity` for the worker's last reported lanes, repos and system.
History remains after a machine is gone and its host name can be reused.
These tables contain no secret columns.
A machine with the literal host `[host]`, no service id and no make intent is marked gone by `202701010600_masked_machine`; a possible made or in-flight machine is left untouched.
The store does not call a service or calculate costs.

- A migration is one file in `store/src/store/migrations/`, named `<YYYYMMDDHHMM>_<slug>.sql`: the UTC date and time it was written, then lowercase letters, digits and `_`.
  The first is `0000_baseline.sql`, which sorts before every dated name.
- `store/build.rs` lists the directory in name order at compile time.
  There is no list to edit, so two branches that each add a migration do not conflict.
- The store records each applied migration by name in the `migrations` table (`name`, `applied_at`).
  At open it applies, in name order, every known migration not recorded, each in its own transaction with its record.
  A migration that merges after one that sorts later has been applied still runs.
- Open-app notification storage (t-3182, migration `202612302123_app_waiting_notifications`) keeps app devices by unique 32-byte lowercase hex token, independently of Apple and the push key.
  Re-registering a token keeps the device.
  `app_waiting_notifications` keeps one row per device with title, optional subtitle, body, optional thread and confirmation record, and creation time.
  Both ids are SQLite AUTOINCREMENT ids and never reused within the store.
  Reads without `after` return no rows and the newest device notification number, or zero when empty; reads after a number return up to 50 rows in ascending order and the last returned number, or the newest when no rows are returned.
  Reads delete nothing.
  Expiry deletes rows older than one hour; removing a device cascades to its queue.
  Existing push delivery is unchanged; routes and sending are not built here.
- A settled thread reopened by a question (t-3351, migration `202612312202_question_reopens`) is known by `yardd`'s event with detail `thread reopened`: a closing post counts only while no later one follows it.
  The migration changes no row: it adds the index `posts_reopened` and writes the views `topic_page_facts` and `console_live_candidates` again with that test.
- Two-hour park reminder receipts (`park_reminders`, migration `202612301959_park_reminders`) associate each park notice and uninterrupted waiting-role interval with its sent notice, so a restart does not send it again.
  Delivery and its receipt are written in one transaction; the interval is identified by the activation that changed its waiting role, or zero for the original taker (parks.md section 4).
- The ticket edit read's repo label choices are kept in `repo_ticket_labels`, counts of tickets using each `(repo, label)`, seeded from existing tickets and maintained by ticket insert, label or repo change, and deletion triggers (migration `202612292013_ticket_edit_reads`).
  Owner ticket edits and other owner ticket changes in Activity use partial event indexes (`202612292013_ticket_edit_reads` and `202612301201_owner_ticket_activity`); these reads do not scan unrelated ticket history.
- Alert event causes (t-1267, migration `202612210100_alert_records`) are stored as `(post, kind, record)`, where `kind` is `park`, `job` or `finding` and `record` is its stable id (a park's event seq).
  Activation start compares those ids with current records; it never parses a card's prose.
  Multiple findings keep the alert current while any is open; different cause kinds must all remain current.
  `ticket_note_sequences(post, after_seq)` orders a role's `yard note` against churn, including writes in the same millisecond.
- The start-to-finish upgrade test opens a historical-schema store with the new `yardd` and reads its ticket, post and decision through `yard`, so an upgrade must leave that history accessible.
- A recorded name this build does not know is refused at open: the binary is older than the store.
- Old migrations may be squashed while no kept store needs them; this ends at the 1.0.0 tag (`design/release.md` section 5).
  `0000_baseline.sql` holds the schema and seed rows a fresh store had when the migrations before it were squashed, and `store/src/store/migrations/replaced.txt` names those migrations, under one `## squash <date>` line per squash.
  A migration from a branch cut before a squash that merges after it still applies after the baseline, on a fresh store and on the live one (t-603).

| Until 1.0.0 is tagged | From the tag on |
|---|---|
| Old steps may be squashed; edit or delete only when no kept store needs them. `replaced.txt` grows with each squash. | Never squash, edit or delete a released step; fix it with a new step. `replaced.txt` is closed. A step unable to run on a store may exceptionally be repaired in place, with the old checksum and reason appended to `released.txt` and a new step for stores that already passed it. |

- `released.txt` and its check keep released step and test-fixture checksums, and the ordinary suite checks a store from before each released Rust data step.
  The release producer refuses incomplete lists (release.md section 5).
- At open, a store that records any replaced name is folded, with the copy below taken first: in one transaction its records of the replaced names are deleted and `0000_baseline` is recorded, at the time of its first migration; the time `condition_spans` was added is kept as `condition_spans_cut`, where the waits report starts.
  It must record every name the newest squash replaced and, unless it records `0000_baseline` already, every name an earlier squash replaced; a store that records some but not all is older than the baseline and is refused, unchanged, with an error saying to open it first with a build from before the squash.
  So is a store with tables and no `migrations` table: stores that counted their migrations in `user_version` are no longer adopted.
  A store that records a name no build knows (neither migration nor replaced) is refused as newer before anything is folded.
  The squash a store's baseline holds is kept in the file's `application_id` (the baseline's name is the same in every squash): a store that records `0000_baseline` with an older number is folded from the newest squash's names, or refused when it lacks one, and folding counts as a pending migration for the pre-migration copy.
- `scripts/repo-checks.sh`'s `merge-check` warns, without failing, when more than 50 SQL migrations follow `0000_baseline.sql`.
- To squash, when more than 50 migrations follow the baseline or on request: squash only migrations the running build already has; a newer migration stays a file after the baseline.
  The ticket names that build.
  Rewrite `0000_baseline.sql` as a fresh store's schema and seed rows (rows before triggers), delete the migrations it now holds, list them under a new `## squash` line in `replaced.txt`, and replace the fixtures `store/src/store/testdata/pre_squash.db` (a store the build before wrote), `pre_squash_schema.sql` and `pre_squash_rows.txt` (its schema and a fresh store's rows) with ones from the build before.
  `store/src/store/baseline/tests.rs` proves the squash against them.
  A data step the deleted migrations ran in Rust goes with them, unless a fresh store needs it, when it becomes the baseline's.
  The 2027-01-01 squash (t-3546) folded the prefix through `202612281302_github_call_caller`.
  The following squash (t-3547) folds the remaining migrations through `202701010900_role_hand_placements`, and retains the clock and ticket-state version data steps in the baseline.
  Before deployment, the role and chief verify that the running yardd holds every migration being folded.
- `yardd` and the CLI open the store with `Store::open_configured`: when a migration is pending, a fold included, it first writes a `VACUUM INTO` copy to `[service] backup_dir`, named `yard-before-<last applied migration>-<UTC time>.db.zst` (compressed, below), the time as `YYYYMMDDTHHMMSSZ`, and refuses to open if the copy fails.
  The config's role names are set on the store before a migration runs, so a data step that asks which names are roles sees the configured ones; the rest of the routing is set after.
  A copy is written under a `.partial` name and renamed once whole, and is never overwritten: its time is later than that of every copy already there, so the newest name is the newest copy.
  To go back, restore the newest copy.
  `yardd`'s start uses `Store::open_marking_migration`, the same open with the file `migrating` beside the store while a pending migration and its copy run (t-1357, `docs/design/worker.md`, section 9a).
  The dispatcher's pruning keeps the newest 3 of these files, apart from the hourly backups (#183, t-51, t-818).
- Rehearsing a start (t-3173).
  `yardd rehearse --config <file>` runs that build's start on a private copy of the newest hourly backup and prints one JSON object.
  Each `yard deploy start` runs it from the fetched build before the drain (`design/worker.md`, section 9a), and reads `passed`, `failure`, `total_ms`, `migration_ms` and `backup`, so those keep their names and types.
  It exits 0 when the start passed and 1 when it did not.
  A build without the command exits 2 with nothing on stdout and `error: unexpected argument 'rehearse' found` on stderr; exit code 2 with any other words is a failure.
  - The copy: the newest whole hourly copy in `backup_dir` (`yard-<ms>`, never `yard-before-*` or a `.partial`) is unpacked into `yard-rehearsal/` (mode 0700, the file 0600) beside the store, so on the store's disk.
    The live store is never opened and the backup never changed.
    Three times the unpacked size must be free first: the copy, its write-ahead log and the copy before a migration.
    A zstd copy names its unpacked size; a gzip one is read through once to learn it, since its trailer gives the size modulo 4 GiB.
    With no hourly copy the failure names `yard backup now`.
  - The start: `quick_check`, then `Store::open_marking_migration`, the open of a real start, with its fold, migrations, data steps and fill of the kept ticket state.
    Its pre-migration copy and its `migrating` marker are written in the rehearsal's directory.
    The start's refusals follow (review trust, pipeline parks unless `--accept-pipeline-parks`, the settings), then `integrity_check` and `foreign_key_check`, and the check of `yard state check` when the open filled the state.
    Last, a server on a private socket in that directory answers `ticket list`, one `ticket show`, `read` and `status`.
  - What it leaves out is never built, rather than checked at each call: the dispatcher, the deliverer, the pushes, the console and worker listeners, GitHub and the lanes.
    So it does not check the install's own files either (keys, worker tokens, the installed binary); a real start still may refuse on those.
  - The limit is five minutes without progress, for all of it: finding, measuring and unpacking the copy, the start, and the clean-up.
    Progress is a process of the rehearsal coming or going, or using the processor (`src/service/rehearse/progress.rs`), so a copy that is slow only because the host is busy is not failed while it moves.
    The command cuts itself off after 295 s without progress, to clean up and report in time; a deploy kills one that makes no progress for five minutes, with all it started.
    Either ends one that runs on past four times that on the clock, however it moves.
    What touches a disk runs beside the watch on the limit and on stop signals, so a disk that stalls holds back neither.
    The start is a process in a group of its own; at the limit, on a stop signal, or when the rehearsal itself dies, the group is killed.
    After that the rehearsal has ten seconds for the processes to end and ten to remove the directory; past them it answers all the same and says what is left.
  - The directory is removed however the rehearsal ends.
    One left by a killed rehearsal is removed by the next, and by `yardd` when it starts, before it opens the store.
    A lock on the store's directory, held for the whole rehearsal, keeps two rehearsals of one store apart and keeps a starting `yardd` from removing the directory of one that runs.
    A leftover that `yardd` cannot remove is logged and does not stop its start.
  - The answer: `passed`, `failure` (`reason` and `detail`), `total_ms`, `migration_ms` (the whole open: copy, migrations and fill), `steps` with each one's `ms`, and `backup` (`name`, `age_ms`).
    The reasons are `Reason` in `src/service/rehearse.rs`.
    `migration` names the migration that failed; `data-step` is a failure after the last one, such as the fill.
- Every copy in `backup_dir`, hourly or before a migration, is compressed with zstd (t-1568): `VACUUM INTO` writes the `.partial` file, `yardd` compresses it to `<name>.db.zst.partial` at level 9 with long-distance matching and a 128 MB window (`windowLog` 27, so plain `zstd -d` opens it), on at most two threads and at the priority of the backup itself.
  `yardd` compresses and reads back in a child process of its own (`yardd compress-copy`), which it waits for: zstd holds about 200 MB meanwhile, and in `yardd` itself that would break its 300 MB peak (`design/console-api.md`, Memory).
  The frame carries zstd's checksum.
  `yardd` reads the compressed file back whole, compares its size with the original's, renames it and deletes the uncompressed file.
  A copy that fails any of this counts as a failed backup and nothing is left.
  There is no setting for the format.
  To go back, unpack the newest copy (`zstd -d`) and restore it.
  Copies from before this change stay as they are, `.db.gz` or `.db`: every reader and prune knows `.db`, `.db.gz` and `.db.zst`, orders them by the time in the name and not the ending, and counts them together.
  A build from before zstd neither reads nor prunes `.db.zst`.
  The post files in `files/` stay one file each, uncompressed.
  The default `backup_keep` is 6, counting hourly copies only: `yardd` keeps the newest 3 pre-migration copies (`yard-before-*`) apart from them, so a deploy's copy outlives the hourly window.
- Off-host push.
  `[service] backup_push` lists where the copies go each night, in order.
  Each entry is a destination:
  - `<host>:<dir>`, copied with `rsync` over SSH as the user `yardd` runs as, with the keys that user already has;
  - `rclone:<remote>:<dir>`, copied with `rclone` to a remote the owner set up with `rclone config`.
    `yardd` holds no credential for it;
  - a path with no `:` before its first `/`, copied with `rsync` to that local directory as given (a mounted disk, and the tests' destination).

  Config load refuses a `<host>:<dir>` or local entry whose path starts with `~`, naming the entry: nothing expands it, so a local push would make a directory named `~` and an SSH push's `mkdir` and `rsync` would disagree.
  Over SSH a relative `<dir>` is from the login's home; a local path is absolute (t-1223).

  Absent or empty, nothing is pushed and the console shows no nightly row.
  Once per 24 hours after the last push that succeeded everywhere, at the next hourly backup, `yardd` pushes that new copy to every destination as `daily/<name>.db.zst`.
  On Sundays (UTC) it also pushes it as `weekly/<name>.db.zst`.
  Each destination's `files/` gets the post files that are not there yet first, then the copy goes to `daily/` (and on Sundays to `weekly/`), so the newest copy at a destination is never missing a file it names; a failed file copy publishes no new database, and the earlier copies stay.
  The post files are named by their hash and never change, so this only adds.
  A name is written under `.partial` and renamed once whole.
  `yardd` then deletes the oldest copies beyond `backup_push_days` (default 7) in `daily/` and beyond `backup_push_weeks` (default 4) in `weekly/`.
  It never deletes in `files/`.

  `[service] backup_push_hourly` lists destinations, each also in `backup_push` (config load refuses another), that get every hourly copy, so losing the machine loses about an hour, not a day.
  Each hourly backup pushes its copy to `hourly/<name>.db.zst` there, after the post files and under `.partial` first, and keeps the newest 6 in `hourly/`.
  It never goes to `daily/`, whose 7 copies it would push out.
  The daily and weekly copies, their pruning and the 24-hour rule are unchanged.
  Absent or empty, nothing changes.
  A failed hourly push is tried again at the next hourly backup.
  The destinations are pushed beside each other, and so are one destination's hourly and daily copies, so a stalled push neither delays nor uses up the time of another; each destination ends within `backup_push_secs`.
  While a push still runs, a later hourly backup starts none.

  Each destination's push records an event `backup_pushed` with the destination, the file, whether it worked and the error.
  `yard status` prints each configured destination's last successful push start time in the owner's time zone, or `never`, and says when its latest push failed without replacing the last good time.
  With no destinations it says no off-host push is configured.
  A destination that fails is tried again at the next hourly backup until it succeeds; the others are not pushed again.
  A failed push is a trouble sentence on Home from that failure until a push of the same kind (daily or hourly) to that destination works; so is having no daily push that worked at any destination in 25 hours.
  An hourly push's event carries `hourly: true`; due, the 25 hours and `nightly_at`/`nightly_ok` read the daily pushes only.
  `yard status` also prints each hourly destination's last successful hourly push.
  The push runs on its own and never delays a pass or the hourly backup.
  A push takes at most `backup_push_secs` (default 1800); past that it is stopped and counts as failed.

  As built (t-818): the events are rows of `backup_events`, append-only, and an event's `at` is when that destination's push started.
  Due is judged per hourly backup from the events of the configured destinations: a destination with no push yet, or whose last push failed, is due; each other is due once 24 hours have passed since its own latest push, so a destination that stays down never holds back another.
  `backup_push_secs` bounds each destination's push, not all of them together, since they run beside each other; a command that passes it is stopped with everything it started (its own process group).
  While a push runs, the hourly backup leaves `files/` unsynced, so the pushed copy's files stay as they were.
  The push runs on a thread with its own store handle; while one still runs, a later hourly backup starts none.
  `files/` takes `rsync -rt --ignore-existing` or `rclone copy --ignore-existing` from the post files' directory, which write each file under their own temporary name and rename it whole.
  Pruning also deletes `.partial` names left in `daily/` and `weekly/` by a push that was stopped.
  `GET /api/system`'s `backup.nightly_at` is the oldest of each destination's last push that worked (null while one has none), and `nightly_ok` whether every destination's last push worked; both are null with no destination or no push yet.
  The trouble kinds are `backup_push` (count of failing destinations, since the earliest such failure) and `backup_push_stale` (since the last push that worked, or the first push when none has).

  **`yard backup now` (t-1432).**
  Use it when a copy is wanted off the host before the next one is due, such as after a host move or before a risky step, instead of copying by hand, which can miss the attachments.
  Admin and the chief's role may run it.
  `yardd` makes a backup at once and pushes it to every destination, whether or not that destination's 24 hours are over.
  It also sends the copy to `hourly/` of each `backup_push_hourly` destination.
  It runs the hourly backup's own code: the same file names, attachments, pruning, and a `backup_events` row for each push, so a push that works counts as that destination's push for the day.
  The command waits, then prints the backup's name and one line for each destination: pushed, or failed with the reason.
  It exits non-zero when the backup or any push fails.
  When the attachments cannot be brought up to date beside the copy, nothing is sent, as the copy would lack some: each destination's push fails with that reason and is recorded so, in the nightly push too.
  A push that was sent but could not be recorded is told as failed, since it does not count for the day.
  With no destination set it makes the local backup and says nothing was pushed.
  While a backup or push is running, hourly ones included, it says so, starts no second one and exits non-zero; while it runs itself, a due hourly backup waits for a later tick.
  It runs off the dispatcher thread, and when the caller goes away the backup finishes and is recorded.
  A failure is told to the caller, and the owner is not alerted.
  **The copy's files (t-2139).**
  After `files/` is synced, by the hourly copy and again before a push, every file a row of the database copy uses (not removed) must be in `backup_dir/files/`.
  A purge may have run since the copy was taken, so when one is not there `yardd` takes the database copy again, once, syncs again and checks the new copy, whether or not the live store still uses the file.
  The new copy replaces the old under the same name; it is made in `backup_dir/.remake/`.
  A file still missing fails the backup, or each destination's push, and the copy stays on disk; no success is recorded.
  The exception: a file whose bytes the live store already lacked before the copy was taken does not fail either one, and `yard doctor` reports it as before.
  While a push runs, the hourly copy syncs and checks nothing; the push that sends a copy checks it.
- Reading a copy (t-1206, D-1206-1).
  `yard --backup <path> <read>` runs a read over a backup copy of the store, with no `yardd` and never the live store.
  The reads are `read` (with `read --decisions ...`, `read --decisions --owner [--all]` (t-1205) included), `ticket show`, `ticket list`, `journal list`, `journal show`, and `entry show`, `entry list` (with `--all`) and `entry history` (t-1232); any other command is refused before a file is opened or a token read, with an error that names `--backup`, and so is `--backup` with `--direct`.
  A read added later that should run over a copy is added in `src/cli/backup.rs`, with a test.
  `<path>` is a copy, or a directory whose newest copy is read: newest by the time in its name, hourly (`yard-<ms>`) and pre-migration (`yard-before-*`) copies alike, `.partial` and other names passed over.
  A file whose name carries no time is taken at its modification time.
  A `.db` copy is opened read-only where it is (`Store::open_read_only`: no migration, nothing written).
  A copy with no `ticket_stops` table (made before t-3081's migration) has each open stop read from the ticket's events.
  A `.db.zst` or `.db.gz` copy is unpacked into a fresh directory (mode 0700) under the system temporary directory as a file of mode 0600, and removed when the command ends, on an error too.
  The caller's token, found as for any command, is checked against the token hashes in the copy itself: it must be a live role token there, bound to the caller's uid when bound at all, whose role the config still names when `--config` is given.
  Any other token, or none, is refused: there is no unfiltered view of a copy.
  The role is the store's caller (own journal lines only), with no activation, so `read --decisions` moves no `seen_at` and a read records no pickup.
  The text output starts with `backup: <file read>, taken <YYYY-MM-DDTHH:MMZ>`; the JSON value is `{"backup": {"path", "taken_at"}, "value": <the read's value>}`.
  INSTALL.md, "Reading a backup", says how.
- Open stops (t-3081; design/ticket-state.md, section 3).
  `ticket_stops` holds one row for each ticket with an open stop, kept by insert triggers on `events` and filled by its migration.
  It is derived: the events stay the record.
  A change to which events stop or release a ticket needs a new migration for the triggers and rows.
- Marks for the issue sync (t-3478; design/move.md, section 5).
  `issue_marks` holds one row for each linked ticket whose issue may differ from what yard last wrote, set by triggers on `tickets`, `issue_published` and the `after_merge.done` event.
  Each change gives the ticket's mark a new `id`, never used before, and a sync takes away only the `id`s it read.
  A new thing to publish needs a new migration for the triggers.
- Shared Claude sign-ins (t-3458; design/role-machines.md, section 4).
  `machine_sign_ins` holds, for each machine, the newest day its role accounts reported for the sign-in they share, never the sign-in itself.
- Threads placed by hand (t-3460; design/role-machines.md, section 5).
  `role_hand_placements` holds the role and thread of each placement a person chose, and its migration adds every thread placed before it, whose chooser is not known.
- Check worktrees left (t-3478; design/repos.md, section 2).
  `check_worktrees_left` holds one row for each ticket and host where a host check may have left a worktree, until `after_merge.check_worktree_removed` names both.
  It is kept by triggers on `events`, `check_receipts` and `jobs`, and derived from them.
  `check_sweep_repos` holds the repos whose `host_checks` named a host at its last sweep; the sweep keeps it, and adds the old check jobs of a repo it did not hold.
  A change to what shows a check worktree made or removed needs a new migration for the triggers and rows.
- Kept ticket state (t-2973, D-2657-1; design/ticket-state.md, section 3).
  `ticket_state` holds one row per ticket, `ticket_state_members` one row per member of each growing collection, and `ticket_state_version` the version of the fold that wrote them (`VERSION` in `src/ticket_state/position/kept.rs`; raise it with any change to what the fold gives or to the kept shape).
  They are derived: the events stay the record.
  - `ticket_counted_state` and `ticket_counted_members` (t-3390) hold the same for the conductor's reading of a ticket, without the reviews and verifies that review trust leaves out.
    A ticket has rows there only while one is left out.
    They are written, filled, checked and marked with `ticket_state`; whatever changes which reviews count must refresh them in the same transaction (`store/src/store/ticket_state.rs`).
  - Every append updates the state once, in a savepoint inside the event's transaction, before anything reads it.
    If the update fails for that ticket, the event is still stored and the ticket is marked unreadable with the reason.
    A database error that fails the whole write (disk full, busy) fails it as before.
  - A read of an unreadable ticket's state gives `BadEvent`, naming the event.
    It can still be parked, unparked and closed, with the same authority checks.
    Other tickets, and `yardd`'s start, are unaffected.
  - When the kept version is not the build's, older or newer, `yardd` fills the state again at its start, in one transaction, under the `migrating` marker.
    A start at the same version replays nothing.
  - A direct command (`--direct`, `--backup`) never fills.
    One that does not read the state works at any version.
    One that appends an event stores it and marks that ticket for rebuild, and `yardd` rebuilds it before anything reads it.
    One that needs the state refuses, and says to start `yardd`.
  - `yard state check` compares the kept state of every open ticket with a full fold of its events, names each that differs and exits 1 when any does.
    It writes nothing.
    Malformed history is equal when both give the same `BadEvent`; a ticket marked unreadable whose history folds differs.
    Admin and any role may run it.
  - `yard state rebuild <t-N>` or `--all` fills one ticket's state, or every ticket's, again through the running `yardd`.
    It also clears an unreadable mark once the history folds.
    Admin and the chief's role may run it.
- A migration, once on `main`, is never edited.
  Fix it with a new migration.
  The one exception is a squash, which replaces the listed migrations wholesale by the procedure above.
- A migration that rebuilds a table (create a new table, copy, drop, rename) copies every column and row the table has on `main` at the time it merges, not only those its branch knew.
  A branch whose migration sorts before one already on `main` renames it to sort after it, to a version no other migration has.
  `store/src/store/migration_checks.rs` applies every migration to an empty store with a row in each table and fails on a lost column, row or value, unless listed there beside the migration with a reason, and on two migrations that share a version, unless listed there, a list that never grows (t-140).
  A squash empties both lists with the migrations they name; `store/src/store/baseline/tests.rs` checks that a store built from the baseline has the schema (tables, columns, types, indexes, views, triggers) and seed rows of the store the replaced migrations built, and that a store at the last replaced migration folds and loses no row.
