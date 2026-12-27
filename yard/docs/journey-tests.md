# Which tests cover each line of the journey list

The list, its numbers and its grades are `journeys.md`. This file says what covered each line when it was written (ticket t-2480). It was made by reading; no test was run.

## How to read it

- A **start-to-finish** test starts the real `yardd`, its store, and the command line or app, with stand-ins only for GitHub and the models. Only those count in the second column. Each one named there was read, and fails when the line's harm happens in the part it names.
- **In process** means the code is called, or the server is run, inside the test with stand-ins. Those tests are in the third column.
- The odd cases in the third column were found by test name, with a few bodies read. "Not covered" means a search of the test names, and of the code where said, found no test of it. It does not prove that no assertion anywhere touches it.
- Short names: `live` is `app/src/live_tests.rs` (real `yardd`, the app's client or a headless app screen; the sign-in is seeded by `yard/examples/app_store.rs`, so no sign-in happens). `restarts/`, `service/`, `end_to_end/` are under `yard/tests/`. `console/` is `yard/src/service/console/tests/`. `app ui/` is `app/src/ui/`, which runs the app against stand-in answers.
- **Small only** means no start-to-finish test.
- The owner's lines are tested through the app, the rest through the command line or the service.
- Where a row's last column names no odd case, none was found whose harm nothing would catch.

## The owner, in the app

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 1 Sign in (Thorough) | Small only | In process. Wrong, expired, reused and concurrent enrol codes, session expiry, logout, no session on any read or write: `console/passkey.rs`, `readers.rs`, `writes.rs`. Kept token sent only to its own console, keychain refusing, console unreachable: `app ui/signin.rs`, `app/src/client/auth.rs` | No start-to-finish test: nothing joins the app's enrol and sign-in to a real `yardd` |
| 2 Needs, unread, counts (Thorough) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd`, `the_phone_s_home_a_channel_a_thread_and_a_card_draw_what_yardd_holds`, `the_mac_s_left_column_draws_what_yardd_holds` (client and screens) | Unread and seen marks: `console/unread_marks.rs`, `seen.rs`, `inbox.rs`. A failed read is not shown as empty or all read, marks put back on failure: `app ui/needs_tests.rs`, `ui_tests/reads.rs`, `ui/channel_unread_tests.rs` | Nothing found |
| 3 Answer or approve (Thorough) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd` (a role's question and a keep-list question, signed writes off) | Stale page, two submissions at once, session alone refused for keep-list and buttons, typed "yes" approves nothing: `console/writes.rs`, `typed_answer.rs`, `close.rs`. Only the card's send answers, lost replies, signing: `app ui/cards/tests.rs` | No start-to-finish test of a ticket parked on a question that waits, is answered with a signed answer and goes on |
| 4 Recorded decisions (Thorough) | Small only | Confirm once only, confirmation is one-use, retract and end refused where they do not hold: `console/writes.rs`. Retracted answer leaves the next brief: `end_to_end/adoption_and_notes.rs`. Lost reply and unsent confirm or retract: `app ui/answers_tests.rs` | No start-to-finish test |
| 5 Read a thread (Thorough) | `live`: the three tests of line 2 (a new reply appears after the store changes) | Paging older posts, polling, a late read after the thread closed: `app ui/thread/tests/read.rs`, `ui/channel/tests.rs`, `console/threads.rs` | Nothing found |
| 6 Write and attach (Thorough) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd` (start a thread, reply) | Refused or lost reply keeps the draft, is read back and not sent twice, drafts across relaunch, edit of a changed post, failed upload: `app ui/thread/tests/` (`send.rs`, `draft.rs`, `edit.rs`, `files.rs`, `saves.rs`), `ui/channel/tests.rs`, `console/files.rs` | No start-to-finish test of edit or attach |
| 7 Open a file (Thorough) | Small only | A real browser shows an HTML file reaching nothing, and each kind has its headers and needs a session: `console/files.rs` (`an_html_file_runs_in_the_viewer_and_reaches_nothing`, skipped without a browser unless `YARD_REQUIRE_BROWSERS=1`; `each_kind_is_served_with_its_headers_and_a_text_kind_only_framed`). Raw HTML in Markdown drawn as text: `app ui/text_file/tests.rs` | No start-to-finish test from the app; the harm itself is held by the in-process browser test |
| 8 Follow a ticket (Thorough) | Small only | Group and phase from claim and record, blocked is not ready, spend stop, polling: `console/tickets.rs`, `phases.rs`, `ticket_tabs.rs`, `app ui/ticket_tests.rs`, `ui/tickets_tests.rs` | No start-to-finish test: no read of a ticket a real `yardd` moved to merge |
| 9 Spend, quota, reports (Thorough) | Small only | Week of merges and spend, one repo narrowing every figure, jobs without a cost: `console/reports.rs`, `fuel.rs`, `cost.rs`, `ticket_tabs.rs`, `service/spend.rs`; `yard/tests/job_cost.rs` (real `yard supervise`, up to the stored cost). Stale or failed report read: `app ui/system_tests.rs`, `ui/report/` | No start-to-finish test from a job's cost to the figure shown |
| 10 Yard is down (Thorough) | Small only | Failed and timed-out reads show down and recover, last values kept: `app ui/home/tests.rs`, `ui/system_tests.rs`, `ui/bar.rs` | No start-to-finish test with `yardd` stopped. Not covered: `yardd` answering while its dispatcher has stopped ticking |
| 11 Pause, stop, restart (Thorough) | Small only | Pause holds across restart, failed commit changes nothing, stop-lane stops jobs: `service/lanes.rs`, `console/writes.rs`, `pause.rs`, `system.rs`, `yard/tests/job_stop.rs`. Nothing sent before confirm, unsent pause said so: `app ui/settings.rs`, `ui/system_tests.rs` | No start-to-finish test that a running job really stops and nothing more starts |
| 12 Remove a device or key (Thorough) | Small only | A revoked passkey signs nothing and its sessions end; the last one stays: `console/passkey.rs`, `settings.rs`. Revoked tokens refused: `service/tokens.rs`, `yard/src/store/tokens.rs` | No start-to-finish test. Not covered: push subscriptions are not tied to a passkey (`yard/src/store/push.rs`), and no test says a removed device stops getting notifications |
| 13 Notification (One) | Small only | `console/push.rs`, `yard/src/push/tests.rs`, `app ui/notify.rs` | No start-to-finish test |
| 14 Search (One) | Small only | `console/search.rs`, `app ui/search.rs` | No start-to-finish test |
| 15 Tidy up (One) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd` (hide and show a channel) | `console/dismiss.rs`, `hidden.rs`, `seen.rs`, `threads.rs` | Nothing found (one test is enough for this grade) |
| 16 Change a setting (One) | Small only | `console/settings.rs`, `app ui/settings.rs` | No start-to-finish test that a changed setting takes effect |
| 17 New device (One) | Small only | `app ui/enrol/tests.rs`, `app/src/client/auth.rs`, `app/tests/install.rs` | No start-to-finish test (the test for gap 2 can serve) |

## Roles and jobs, on the command line

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 18 Read board, ticket, records (Thorough) | `restarts/deploy.rs` `a_yardd_started_in_a_deploy_only_answers_until_the_result_says_installed` (`yard ticket list` answers; its content is not checked) | Unread, subscribers, newer posts, decisions shown once and in order, reading from a backup copy: `yard/src/cli/tests/board.rs`, `decisions.rs`, `tickets.rs`, `yard/src/cli/backup/tests.rs` | No start-to-finish test that checks what a read says |
| 19 Post, reply, ask (Thorough) | The same `deploy.rs` test (a post asking a role starts its activation once the deploy ends) | Stale `--seen` refused, unread root refused, nobody to read, wrong sender over the socket, ask routing: `cli/tests/board.rs`, `asks.rs`, `service/socket_refusals.rs`, `cli_socket.rs` | No start-to-finish test of a reply or a question to the owner |
| 20 Decisions and notes (Thorough) | Small only | Guarded against another's newer decision, keep-list terms, retraction, only a role records an owner answer: `cli/tests/decisions.rs`, `yard/src/service/authz/tests.rs` | No start-to-finish test that a recorded decision reaches the next job |
| 21 Refused (Thorough) | Small only | Secrets out of a job's reach: `yard/tests/lane_uid.rs` `the_lane_uid_cannot_reach_the_store_the_keys_the_worker_token_or_its_environment` (real users and processes, no `yardd`; skipped without `YARD_TEST_LANE_USER`). Each command by actor, lane tokens on their own ticket only, owner-only and admin-only writes, GitHub token scopes: `service/authz/tests.rs`, `service/socket_refusals.rs`, `service/tokens.rs`, `console/command.rs` | No start-to-finish test that a running job's token is refused a merge, a spend or another ticket |
| 22 Hand over a result (Thorough) | `restarts/passes.rs` `a_ticket_runs_from_pick_to_merge_against_the_fake_github` (stand-in model ends each job with `yard job end`); `yard/tests/yardd_fiber_end.rs` `a_fiber_job_under_a_running_yardd_records_its_handoff_through_the_api`; `restarts/pass_ends.rs` `a_build_done_with_its_files_while_yardd_is_down_is_collected_once` | Refused forms, timeout or kill after `done`, lost jobs, saved work: `yard/tests/job_end/`, `service/lost_jobs.rs`, `end_to_end/job_retries.rs`, `saved_work.rs` | Nothing found |
| 23 File, edit, hold, restart, rule (One each) | Small only | `cli/tests/tickets.rs`, `parks.rs`, `service/lanes.rs`, `main_hold.rs` | No start-to-finish test of any of the five |
| 24 Reminder, wait, wake (Thorough) | `restarts/deploy.rs` as line 19 (woken by a message, after a deploy) | Wait across a lost or down server, deadlines: `yard/tests/wait_reconnect.rs` (real `yard`, stand-in server), `cli/tests/board.rs`. Fired, repeated, failed and restarted reminders: `yard/src/activations/tests/reminders.rs`, `triggers.rs`, `owner_messages.rs` | No start-to-finish test of a reminder or a `yard wait` |
| 25 Shared slot (Thorough) | `yard/tests/restarts.rs` `a_build_that_ends_while_yardd_is_down_frees_its_slot_after_the_restart`, `a_build_past_its_timeout_while_yardd_is_down_frees_its_slot_after_the_restart`, `t848_a_build_killed_while_yardd_is_down_frees_its_slot_after_the_restart` | Caps, waits, dead callers, holds restored after restart: `service/slots.rs`, `slot_wait.rs`, `yard/src/service/slot.rs`, `yard/tests/slot_restart_window.rs` | Nothing found |

## Running yard itself

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 26 Set up and check (One) | `yard/tests/yardd_start.rs` `yardd_starts_and_answers_with_no_github_and_no_repo` (with `yard doctor`) | `yard/src/cli/doctor/tests.rs`, `yardd_start.rs` | Nothing found |
| 27 Add a repo (One) | Small only | `yard/src/import.rs`, `yard/src/sync/tests.rs` | No start-to-finish test |
| 28 Deploy and roll back (Thorough) | `restarts/deploy.rs` as line 18; `restarts/deploy_ends.rs` `a_build_that_ends_in_a_deploy_is_collected_once_when_it_is_kept`, `a_build_that_ends_in_a_deploy_is_collected_once_when_the_store_is_restored` (the updater is a result file the test writes, and the test restores the store itself) | Refused, unanswered and half-done deploys, hosts that do not come back, rollback refused after a migration: `yard/src/service/deploy/tests.rs`, `server/deploy_start_tests.rs` and `deploy_start_tests/`, `worker/tests/deploys.rs`, `update_helper/tests.rs` | No start-to-finish test of a rollback: nothing puts the old build back and runs it |

## Yard, with nobody watching

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 29 Filing to merge (Thorough) | `restarts/passes.rs` `a_ticket_runs_from_pick_to_merge_against_the_fake_github`, `a_fix_running_when_yardd_dies_outlives_the_restart` (review finding, fix, verify); `restarts/deploy.rs` `a_ticket_closed_in_a_deploy_has_its_issue_closed_only_once_it_is_kept` (issue, on a close) | Issue sync and closing, PR text, merge locks, overlaps, closes: `end_to_end/` (`close_issue.rs`, `merge_lock.rs`, `merge_overlap.rs`, `verify_and_close.rs`), `yard/tests/descriptions.rs`, `yard/src/sync/tests.rs` | No start-to-finish test that a merge leaves the GitHub issue closed |
| 30 May it merge (Thorough) | Small only for refusal; line 29 shows only that a good one merges | Red and pending CI, red main, holds, workflow and permission changes, moved heads, hand-pushed and hand-opened PRs: `end_to_end.rs`, `end_to_end/ci_verdict.rs`, `red_main.rs`, `hand_verdicts.rs`, `rewritten.rs`, `service/main_hold.rs` | No start-to-finish test that a failing or hand-pushed head is kept from merging |
| 31 Restart mid job (Thorough) | `restarts/passes.rs` (`a_check_running_when_yardd_and_its_worker_die_outlives_them_or_reruns`, `a_ticket_between_pass_steps_when_yardd_dies_moves_on_from_where_it_was`, `a_park_yardd_dies_writing_is_written_once_after_the_restart`), `restarts/worker_cases.rs` (`yardd_and_its_worker_killed_together_keep_the_job`), `restarts/pass_ends.rs` (`a_build_lost_while_its_worker_is_down_ends_lost_and_runs_again`) | Stopped, lost and finished jobs while down: the same suite, `yard/src/worker/tests/restarts.rs` | Nothing found |
| 32 Upgrade the database (Thorough) | Small only | Folding old stores keeps every row, refusals of unknown stores, a copy before a migration: `yard/src/store/baseline/tests.rs`, `*_migration_tests.rs` under `yard/src/store/`, `yard/tests/check_direct_migration_script.rs` | No start-to-finish test of a new `yardd` starting on an old store |
| 33 Lost connection (Thorough) | `restarts/worker_cases.rs` `a_worker_and_its_runner_killed_mid_job_leave_the_job_and_register_again` (process death, not a lost network) | A connection dropped longer than a wait keeps the claim; reboot, forget, late reconnect: `yard/src/worker/tests/restarts.rs`, `lost_jobs.rs`, `service/hosts.rs` | No start-to-finish test with both ends alive and the network cut; the in-process test holds the case over real sockets |
| 34 Back up and restore (Thorough) | Small only | Schedule, pruning, damaged copies, pushes, reading a copy: `service/backup.rs`, `yard/src/store/backup_copy.rs`, `service/backup_push/tests.rs`, `cli/backup/tests.rs` | No start-to-finish test. Not covered: a restore. No test starts `yardd` on a restored copy and its files |
| 35 Retries and spend limit (Thorough) | Small only | GitHub rate limits and 5xx, model refusals, limits and full context, repeated instant failures, the spend brake: `yard/src/ports/github/live/tests/limits.rs`, `end_to_end/job_retries.rs`, `verify_and_close.rs`, `service/spend.rs` | No start-to-finish test |

## Gaps, worst harm first

Each is one test to write. All start the real `yardd`. "Clock" marks the ones that need the movable clock (t-2470).

1. **Back up, then restore onto an empty home and start** (34). Harm left open: everything is lost, and the first restore is the first try.
2. **Enrol the app, sign in, remove the device, and be refused** (1, 12, 17). Harm: the owner is locked out, or a lost device still gets in.
3. **A running job's token is refused a merge and another ticket's write** (21). Harm: a job merges or spends what it should not.
4. **A failing head, then one pushed by hand, is not merged; the good one merges and closes its issue** (30, 29). Harm: broken code merges.
5. **A new `yardd` starts on the previous release's store and reads its history** (32). Harm: history is lost, or yard cannot start.
6. **Park on a question; nothing goes on until the signed answer; a withdrawn decision is absent from the next job** (3, 4, 20). Harm: work goes ahead on words nobody gave.
7. **Pause and stop a ticket's running job; its process ends and nothing more starts** (11). Harm: something wrong keeps running and spending.
8. **Deploy, then roll back, and finish a ticket on the old build** (28). Harm: all work stops with no way back.
9. **A role's reminder fires and its `yard wait` returns on a post** (24). Clock. Harm: work quietly stops.
10. **A ticket rides out GitHub and model failures, then stops at its spend limit** (35). Clock, for the retry waits. Harm: work quietly stops, or money is wasted.
11. **Cut a worker's network mid job and restore it; the job runs once** (33). Clock, for the lease. Harm: work is lost or runs twice.
12. **Stop `yardd` under the open app; it says down, then recovers** (10). Harm: old information looks current.
13. **Follow one ticket to merge and read its state and cost in the app** (8, 9). Harm: a wrong state or number.
14. **A role reads, replies and asks the owner, and the answer comes back** (18, 19). Harm: a message is lost, or a role acts on something untrue.
15. **Edit a post and attach a file from the app, then open the file** (6, 7). Harm: words shown as sent when they were not.
16. **File, edit, hold, restart and rule on a ticket from the command line** (23; one test per verb). Harm: work stalls or starts wrongly.
17. **Add a repo and bring in its issues** (27). Harm: that repo cannot use yard.
18. **Change a setting and see it take effect** (16).
19. **Search from the app and open an old thread** (14).
20. **A post raises a notification whose link opens its thread** (13).

t-2027, which the ticket named for app flows that hands-on testing broke, is in yard's store a ticket of another repo about that repo's command-line journeys. It covers none of these gaps.
