# Which tests cover each line of the journey list

The list, its numbers and its grades are `journeys.md`.
This file says what covered each line when it was written (ticket t-2480).
It was made by reading; no test was run.

Separately, `yard/tests/yardd_memory.rs` exercises the real daemon under concurrent console reads and backup, checks the memory limits and reads each of 34 diagnostic routes once in CI.
Its ignored `console_read_timing_sweep` measures those routes at 200,000 and 400,000 events when run by hand.

## How to read it

- A **start-to-finish** test starts the real `yardd`, its store, and the command line or app, with stand-ins only for GitHub and the models.
  The deploy and rollback test `restarts/rollback.rs` also stands in for the host (`restarts/host.py`), around the real update helper: a service manager that starts and stops the real `yardd`, runner and worker; temporary folders owned by the test user where the helper checks root's ownership; and, for the second build, a copy of this build's `yard` and `yardd` with the stamped commit changed.
  It also writes the helper's `state.json` to say the running build was installed by it, without which there is no build to roll back to.
  Only those count in the second column.
  Each one named there was read, and fails when the line's harm happens in the part it names.
- **In process** means the code is called, or the server is run, inside the test with stand-ins.
  Those tests are in the third column.
- For a Thorough line, each test named in the third column had its assertions read, and counts only for what they check.
  Modules marked "not read" count for nothing.
  One-grade rows list modules found by name.
- "Nothing found" means none of the line's harm was seen to be open in the tests read.
  "Not covered" means a search of test names, and of the code where said, found no test.
  Neither proves that no assertion elsewhere touches it.
- Short names: `live` is `app/src/live_tests.rs` (real `yardd`, the app's client or a headless app screen; the sign-in is seeded by `yard/examples/app_store.rs`, so no sign-in happens).
  `restarts/`, `service/`, `end_to_end/` are under `yard/tests/`.
  `console/` is `yard/src/service/console/tests/`.
  `cli/` is `yard/src/cli/`.
  `app ui/` is `app/src/ui/`, which runs the app against stand-in answers.
- **Small only** means no start-to-finish test.
- The owner's lines are tested through the app, the rest through the command line or the service.

## The owner, in the app

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 1 Sign in (Thorough) | Start-to-finish and small | `live_tests/enrol_journey.rs`: the app enrols, signs in, reads, and is refused after removal. In process. `console/passkey.rs`: `a_code_enrols_once_and_not_when_wrong_or_expired`, `a_code_used_twice_at_once_enrols_one_credential`, `logout_ends_the_session_and_clears_the_cookie`, `a_session_past_session_days_is_refused`, `a_token_session_ends_at_logout_at_session_days_and_on_revoke`. No credential on a read: `console/readers.rs` `every_read_route_with_no_credential_is_401_sign_in`; on an answer: `console/writes.rs` `an_answer_without_a_session_gets_401_and_writes_nothing`. `app ui/signin.rs`: `the_kept_token_is_sent_after_a_restart_to_its_own_console_alone`, `a_session_the_keychain_refuses_is_a_sign_in_that_failed` | Covered by the app's enrolment journey |
| 2 Needs, unread, counts (Thorough) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd`, `the_phone_s_home_a_channel_a_thread_and_a_card_draw_what_yardd_holds`, `the_mac_s_left_column_draws_what_yardd_holds` (client and screens) | `console/inbox.rs` `the_inbox_route_answers_needs_and_unread`; `console/seen.rs` `a_channel_read_counts_every_unread_thread_and_mark_all_read_clears_them`. A failed read is not shown as empty or all read, and marks are put back: `app ui/ui_tests/reads.rs` `a_failed_needs_you_read_is_not_an_empty_inbox`, `a_needs_you_read_that_fails_later_keeps_the_last_list`; `ui/needs_tests.rs` `a_failed_first_inbox_read_is_not_all_read`; `ui/channel_unread_tests.rs` `a_failed_mark_all_read_puts_every_mark_back_and_says_why` | Nothing found in the tests read |
| 3 Answer or approve (Thorough) | `restarts/signed_answer.rs` `a_parked_question_waits_for_the_signed_answer_and_the_build_gets_its_words` (t-2594): a build's question parks the ticket, no job starts before the signed note from the console, and the next build's brief holds it | `live` `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd` shows an answer is recorded, not which one, and parks no ticket. In process, `console/writes.rs`: `a_session_alone_cannot_answer_a_keep_list_question_or_press_a_button`, `two_submissions_of_one_signed_answer_at_once_answer_once`, `with_signed_writes_off_an_answer_to_a_question_without_keep_list_approves_nothing`, `a_reply_with_a_stale_seen_gets_409_stale_and_a_bad_one_400`; `console/typed_answer.rs`: `a_typed_yes_to_a_question_without_keep_list_is_only_a_reply`, `with_signed_writes_on_a_typed_yes_is_only_a_reply`; `console/close.rs` `a_yes_as_the_note_approves_nothing`. Lost answer and signing: `app ui/cards/tests.rs` `an_answer_that_never_arrived_says_so_once_the_read_shows_it_still_waits`, `a_keep_list_answer_is_signed_for_its_body_before_it_is_taken` | No start-to-finish test of a role's record of the owner's answer that the owner then confirms: a test running as one OS user cannot act as a role |
| 4 Recorded decisions (Thorough) | Small only | `console/writes.rs`: `a_confirmation_is_a_one_use_write_that_makes_a_pending_record_approve`, `confirm_twice_confirms_once`, `end_is_a_session_write_refused_for_a_record_that_does_not_hold`, `a_retraction_is_a_session_write`. `end_to_end/adoption_and_notes.rs` `a_retracted_owner_answer_is_absent_from_the_next_brief`. `app ui/answers_tests.rs`: `a_confirm_that_never_arrived_says_not_sent_once_the_read_shows_it_still_pending`, `a_retraction_of_a_held_answer_that_never_arrived_says_not_sent_while_it_still_holds` | No start-to-finish test |
| 5 Read a thread (Thorough) | `live`: the three tests of line 2 (a new reply appears after the store changes) | `app ui/thread/tests/read.rs`: `older_posts_are_reached_when_the_newest_hundred_fit_the_view`, `an_open_thread_reads_every_five_seconds`, `a_read_that_lands_after_the_thread_was_closed_and_opened_again_changes_nothing`; `ui/channel/tests.rs` `an_older_page_goes_above_the_newest_by_root_id_whatever_its_at` | Nothing found in the tests read |
| 6 Write and attach (Thorough) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd` (start a thread, reply); `app/src/live_tests/message_journeys.rs` `edited_words_and_attachment_survive_and_a_refused_send_stays_unsent` (edit, attach, real sign-in refusal keeps the draft and writes no post) | `app ui/thread/tests/`: `send.rs` `a_reply_with_no_answer_that_never_arrived_keeps_the_draft_under_a_line_and_sends_again_on_a_press`, `a_reply_yardd_took_whose_answer_was_lost_is_not_posted_again_by_a_press_before_the_read_back_finds_it`; `draft.rs` `a_draft_is_kept_across_a_relaunch`, `a_refused_reply_says_why_and_keeps_the_draft`; `edit.rs` `a_post_changed_since_it_was_opened_shows_the_current_text_and_waits_for_a_second_save`, `a_refused_edit_keeps_the_typed_text_and_says_why`; `files.rs` `a_failed_upload_keeps_the_post_unsent_and_its_chip_offers_retry`. `ui/channel/tests.rs` `a_send_lost_after_yardd_stored_it_clears_the_draft_and_shows_one_post`. `console/files.rs` `an_upload_is_stored_by_hash_and_a_bad_one_is_refused`, `an_answer_with_a_refused_file_is_refused_whole_and_leaves_the_question_open` | Nothing found on the edit, attach and refused-send path |
| 7 Open a file (Thorough) | `app/src/live_tests/message_journeys.rs` `edited_words_and_attachment_survive_and_a_refused_send_stays_unsent` (open a text attachment in the app and compare its retrieved UTF-8 bytes with the upload) | `console/files.rs` `an_html_file_runs_in_the_viewer_and_reaches_nothing` (a real browser; skipped without one unless `YARD_REQUIRE_BROWSERS=1`). `app ui/text_file/tests.rs` `markdown_holding_raw_html_is_drawn_as_text` | Browser-file isolation remains covered by the in-process browser test |
| 8 Follow a ticket (Thorough) | `app/src/live_tests/journey.rs` `a_ticket_followed_to_its_merge_shows_its_state_and_the_stores_cost` (t-2645): the app reads a ticket at each step (question pass, build, check, both reviews, CI) and after a real `yardd` merges it, with its status and cost | `console/tickets.rs`: `the_live_claim_decides_the_group_not_the_last_record`, `a_spend_stop_parks_and_a_close_with_no_merge_is_done`. `app ui/ticket_tests.rs`: `a_blocked_unclaimed_ticket_reads_blocked_not_ready`, `an_open_ticket_page_reads_again_on_the_polling_schedule` | Nothing found on the path to a merge; a parked, blocked or closed ticket is read by no start-to-finish test |
| 9 Spend, quota, reports (Thorough) | `app/src/live_tests/journey.rs` `a_ticket_followed_to_its_merge_shows_its_state_and_the_stores_cost` (t-2645): one ticket's cost, from its jobs to the figure shown, against the store | `console/reports.rs`: `the_week_is_seven_days_of_merges_filings_parks_spend_and_findings`, `one_repo_narrows_every_figure_and_an_unknown_one_is_refused`. `yard/tests/job_cost.rs` `a_claude_jobs_reported_cost_is_stored` (real `yard supervise`, up to the stored cost). `app ui/report/tests.rs` `a_report_that_cannot_be_read_says_so`; `ui/system_tests.rs` `while_yardd_is_down_machines_work_and_fuel_stay_as_of_the_last_read` | No start-to-finish test of the quota or the reports |
| 10 Yard is down (Thorough) | `live` `an_open_system_says_down_and_recovers_with_the_changed_store` (real daemon stopped and restarted; retained readings marked old, then a changed pause shown) | `app ui/home/tests.rs`: `reads_that_keep_failing_show_down_then_clear_within_one_retry`, `reads_that_time_out_show_down_after_the_retries_and_recover`; `ui/system_tests.rs` `a_read_that_fails_keeps_the_last_and_draws_yardd_not_answering` | `yardd` answering while its dispatcher has stopped or stalled (D-2603-2): `dispatcher/tests/long_tick.rs`, `service/console/tests/system.rs` `a_stalled_dispatcher_shows_on_api_system_and_the_nav_until_a_tick_ends`, `app ui/system_tests/stalled.rs` |
| 11 Pause, stop, restart (Thorough) | Start-to-finish and small | `yard/tests/restarts/stopping.rs`: `stopping_a_lane_ends_its_job_and_child_and_fences_new_work`, `pause_holds_new_passes_until_resume_but_running_job_finishes`. `service/lanes.rs`: `pause_stops_launching_until_resume`, `a_pause_outlives_a_restart_until_resume`. `console/writes.rs` `stop_lane_parks_a_running_ticket_stopped_and_stops_its_jobs`; `console/pause.rs` `the_pages_writes_are_refused_without_a_session_or_from_another_origin`. `yard/tests/job_stop.rs` `a_stopped_build_parks_with_job_failed_naming_who_stopped_it`. `app ui/settings.rs` `the_stopping_controls_send_nothing_until_confirm`; `ui/system_tests.rs` `a_pause_that_never_arrived_says_so_once_the_read_shows_yard_still_running` | Restart paths retain their existing coverage |
| 12 Remove a device or key (Thorough) | Start-to-finish and small | `live_tests/enrol_journey.rs`: removing the enrolled device ends its session and prevents sign-in. A revoked passkey signs nothing and its sessions end: `console/passkey.rs` `a_revoked_passkey_signs_nothing_and_its_sessions_end`. Notifications stop for its device but continue for another: `push::tests::revoking_a_passkey_stops_sending_to_its_device`. The last one stays: `console/settings.rs` `a_passkey_is_renamed_and_removed_and_the_last_one_is_not_removed`. A revoked token is refused: `service/tokens.rs` `a_revoked_token_is_refused_on_the_next_request` | Nothing further found |
| 13 Notification (One) | `app/src/live_tests/message_journeys.rs` `a_posts_notification_opens_its_thread` (real sender, test-build Apple transport; the delivered payload's link opens its thread) | `console/push.rs`, `yard/src/push/tests.rs`, `app ui/notify.rs` | Nothing found (one test is enough for this grade) |
| 14 Search (One) | `app/src/live_tests/message_journeys.rs` `search_finds_and_opens_an_old_thread` (target behind 31 newer threads, absent from the first channel page) | `console/search.rs`, `app ui/search.rs` | Nothing found (one test is enough for this grade) |
| 15 Tidy up (One) | `live`: `each_write_of_home_a_channel_a_thread_and_a_card_reads_back_from_yardd` (hide and show a channel) | `console/dismiss.rs`, `hidden.rs`, `seen.rs`, `threads.rs` | Nothing found (one test is enough for this grade) |
| 16 Change a setting (One) | `yard/tests/restarts/journeys.rs` `setting_an_upload_limit_applies_now_and_after_a_restart` | `console/settings.rs`, `app ui/settings.rs` | Nothing found (one test is enough for this grade) |
| 17 New device (One) | Start-to-finish and small | `live_tests/enrol_journey.rs`; `app ui/enrol/tests.rs`, `app/src/client/auth.rs`, `app/tests/install.rs` | Covered by the app's enrolment journey |

## Roles and jobs, on the command line

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 18 Read board, ticket, records (Thorough) | `yard/tests/ticket_journeys.rs` `a_role_reads_replies_and_gets_the_owners_answer_in_the_thread` | `restarts/deploy.rs` `a_yardd_started_in_a_deploy_only_answers_until_the_result_says_installed` checks only that `yard ticket list` exits well, so it does not count. In process, `yard/src/cli/tests/board.rs` `a_reply_with_a_stale_seen_is_refused_with_the_newer_posts`, `an_activations_reply_to_an_unshown_root_is_refused`; `decisions.rs` `an_owner_answer_in_session_is_read_until_it_is_retracted`, `a_ratified_decision_is_never_listed_as_an_owners_answer`; `yard/src/cli/backup/tests.rs` `board_reads_with_posts_run_over_a_read_only_copy_without_recording_pickups` | Other read paths not covered start to finish |
| 19 Post, reply, ask (Thorough) | `yard/tests/ticket_journeys.rs` `a_role_reads_replies_and_gets_the_owners_answer_in_the_thread` | `cli/tests/asks.rs`: `ask_starts_the_role_and_a_root_with_fyi_alone_starts_nothing`, `a_reply_naming_nobody_is_refused_only_when_nobody_would_read_it`; `cli/tests/board.rs` as line 18 | Other post paths not covered start to finish |
| 20 Decisions and notes (Thorough) | `yard/tests/ticket_journeys.rs` `a_role_reads_replies_and_gets_the_owners_answer_in_the_thread`, `a_ruling_on_a_stopped_ticket_can_be_read_back` | `cli/tests/decisions.rs`: `an_answer_after_another_activations_decision_is_refused_until_the_read`, `a_record_needs_its_terms_and_is_used_and_ended`, `an_owner_answer_in_session_is_read_until_it_is_retracted`. `end_to_end/adoption_and_notes.rs` as line 4 | No start-to-finish test that a recorded decision reaches the next job |
| 21 Refused (Thorough) | `restarts/job_refused.rs` `a_jobs_token_cannot_approve_a_merge_but_can_write_its_own_ticket`, `a_jobs_token_cannot_write_another_ticket_but_can_write_its_own` | Secrets out of a job's reach: `yard/tests/lane_uid.rs` `the_lane_uid_cannot_reach_the_store_the_keys_the_worker_token_or_its_environment` (real users and processes, no `yardd`; skipped without `YARD_TEST_LANE_USER`). Commands by actor: `yard/src/service/authz/tests.rs` `every_row_of_the_table_for_every_column`, `the_owner_token_runs_its_jobs_and_reads_and_writes_nothing_else`. `service/tokens.rs` as line 12 | Nothing found in the tests read |
| 22 Hand over a result (Thorough) | `restarts/passes.rs` `a_ticket_runs_from_pick_to_merge_against_the_fake_github` (stand-in model ends each job with `yard job end`); `yard/tests/yardd_fiber_end.rs` `a_fiber_job_under_a_running_yardd_records_its_handoff_through_the_api`; `restarts/pass_ends.rs` `a_build_done_with_its_files_while_yardd_is_down_is_collected_once` | A `done` followed by a timeout or kill: `yard/tests/job_end/build_end.rs` `a_build_that_records_done_and_then_times_out_goes_on`. A killed supervisor: `yard/src/worker/tests/lost_jobs.rs` `a_job_whose_supervisor_is_killed_finishes_lost_once`. Also there, not read: the rest of `yard/tests/job_end/`, `end_to_end/saved_work.rs` | Nothing found in the tests read |
| 23 File, edit, hold, restart, rule (One each) | `yard/tests/ticket_journeys.rs`: `a_filed_ticket_can_be_read_back`, `an_edited_ticket_can_be_read_back`, `a_held_ticket_can_be_read_back`, `a_restarted_ticket_is_no_longer_stopped`, `a_ruling_on_a_stopped_ticket_can_be_read_back` | `cli/tests/tickets.rs`, `parks.rs`, `service/lanes.rs`, `main_hold.rs` | Nothing found for these five paths |
| 24 Reminder, wait, wake (Thorough) | `restarts/waits.rs` `a_reminder_fires_once_and_wait_returns_on_a_new_post` (t-2597); `restarts/deploy.rs` as line 19 (woken by a message, after a deploy) (it would fail if the queued activation never started) | `yard/tests/wait_reconnect.rs` `a_wait_started_while_yardd_is_down_asks_again_until_it_answers` (real `yard`, stand-in server); `cli/tests/board.rs` `a_wait_returns_at_once_with_posts_already_there_and_at_a_timeout_with_none`; `yard/src/activations/tests/reminders.rs` `a_reminder_left_open_returns_alone_after_a_failed_run_and_a_restart`, `an_every_fire_is_delivered_by_a_clean_run_and_returns_after_a_failed_one` | Reminder and wait covered start to finish |
| 25 Shared slot (Thorough) | `yard/tests/restarts.rs` `a_build_that_ends_while_yardd_is_down_frees_its_slot_after_the_restart`, `a_build_past_its_timeout_while_yardd_is_down_frees_its_slot_after_the_restart`, `t848_a_build_killed_while_yardd_is_down_frees_its_slot_after_the_restart` | `service/slots.rs`: `a_killed_slot_run_caller_frees_its_slot_to_the_next_build`, `a_restart_reserves_a_slot_for_each_unfinished_build_or_check_on_its_host_the_runner_has`; `service/slot_wait.rs` `a_slot_run_past_its_cap_with_the_slot_held_exits_75_and_says_run_it_again` | Nothing found in the tests read |

## Running yard itself

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 26 Set up and check (One) | `yard/tests/yardd_start.rs` `yardd_starts_and_answers_with_no_github_and_no_repo` (with `yard doctor`) | `yard/src/cli/doctor/tests.rs`, `yardd_start.rs` | Nothing found |
| 27 Add a repo (One) | `yard/tests/restarts/journeys.rs` `adding_a_repo_imports_each_issue_once_even_when_repeated` | `yard/src/import.rs`, `yard/src/sync/tests.rs` | Nothing found (one test is enough for this grade) |
| 28 Deploy and roll back (Thorough) | `restarts/rollback.rs` `a_rollback_after_a_deploy_leaves_an_open_ticket_to_finish_on_the_old_build` (Linux; `yard deploy start` and `yard deploy rollback` by the real helper on the stand-in host, and a ticket held at its check through both merges; the deploy rehearses on a real backup, the rollback does not); `restarts/deploy.rs` `a_yardd_started_in_a_deploy_only_answers_until_the_result_says_installed` (nothing starts during the deploy; merges go on after); `restarts/deploy_ends.rs` `a_build_that_ends_in_a_deploy_is_collected_once_when_it_is_kept`, `a_build_that_ends_in_a_deploy_is_collected_once_when_the_store_is_restored` (the updater is a result file the test writes, and the test restores the store itself) | `yard/src/service/deploy/tests.rs`: `a_refused_install_with_another_build_running_holds_and_tells_once`, `a_new_yardd_that_never_started_lost_nothing`. `yard/src/service/deploy/rehearsal_tests.rs`: how the rehearsal is read, stopped, repeated and killed. `yard/src/worker/tests/deploys.rs` `a_rehearsal_that_is_stopped_restarted_or_fails_changes_nothing`, `a_host_that_does_not_come_back_has_the_deploy_undone_on_every_host`. `yard/src/service/server/deploy_start_tests/rollback.rs`: `rollback_records_a_rollback_to_the_build_before`, `rollback_refuses_after_a_migration_and_names_the_stores_copy_and_its_age`. `service/server/deploy_gate_tests.rs` checks every command against the accepted list and compares the database and WAL bytes after every refusal. `service/server/deploy_tests.rs` checks reads without delivery, lookup, presence or token marks, and deploy status and stop. `console/deploy.rs` checks post, answer, reaction, upload and sign-in refusal, and writes after keep | Not covered start to finish: a rollback that fails (t-2162 is changing those) |

## Yard, with nobody watching

| # | Start-to-finish (all start the real `yardd`) | Odd cases: covered, where | Missing |
|---|---|---|---|
| 29 Filing to merge (Thorough) | `restarts/passes.rs` `a_ticket_runs_from_pick_to_merge_against_the_fake_github`, `a_fix_running_when_yardd_dies_outlives_the_restart` (review finding, fix, verify); `restarts/deploy.rs` `a_ticket_close_waits_for_the_deploy_to_be_kept_before_changing_store_or_issue` (close refused until kept, then retried) | `end_to_end/close_issue.rs` `each_value_closes_the_issue_on_a_merge_or_leaves_it_open`. Also there, not read: `end_to_end/merge_lock.rs`, `merge_overlap.rs`, `yard/tests/descriptions.rs`, `yard/src/sync/tests.rs` | Nothing found in the tests read |
| 30 May it merge (Thorough) | `restarts/passes.rs` `a_ticket_runs_from_pick_to_merge_against_the_fake_github` (a good one merges) | A failing head: `end_to_end/ci_verdict.rs` `a_head_failing_what_main_does_not_fail_gets_a_failure_and_no_merge`. Hand-pushed: `end_to_end/rewritten.rs` `a_remote_head_this_ticket_did_not_push_last_parks_head_moved_and_pushes_nothing`; hand-opened PR: `end_to_end/hand_verdicts.rs` `a_hand_pr_failing_a_test_main_does_not_gets_a_failure_naming_it`. Red main and holds: `service/main_hold.rs` `a_red_main_holds_merges_and_new_work_starts_builds_and_waits_at_its_merge`, `a_merge_held_ticket_reaches_its_merge_and_waits_until_the_hold_is_cleared`. A refused workflow merge: `end_to_end/merge_follow_ups.rs` `a_workflow_editing_merge_parks_for_a_hand_merge_after_one_pass`. Review trust turned on by another process: `end_to_end/red_main.rs` `trust_turned_on_past_the_gate_still_stops_the_post_and_the_merge` | Nothing found in the tests read |
| 31 Restart mid job (Thorough) | `restarts/passes.rs` (`a_check_running_when_yardd_and_its_worker_die_outlives_them_or_reruns`, `a_ticket_between_pass_steps_when_yardd_dies_moves_on_from_where_it_was`, `a_park_yardd_dies_writing_is_written_once_after_the_restart`), `restarts/worker_cases.rs` (`yardd_and_its_worker_killed_together_keep_the_job`), `restarts/pass_ends.rs` (`a_build_lost_while_its_worker_is_down_ends_lost_and_runs_again`) | `yard/src/worker/tests/lost_jobs.rs` `a_job_whose_supervisor_is_killed_finishes_lost_once`; `yard/tests/job_stop.rs` as line 11 | Nothing found in the tests read |
| 32 Upgrade the database (Thorough) | `previous_store::a_new_daemon_reads_history_from_the_previous_store`: a real daemon opens a historical-schema store and the command reads its ticket, post and decision; `rehearse.rs`: `yardd rehearse` starts the build on a private copy of an hourly backup, reaches nothing of the install, and names a failed migration, data step, database check, backup, space or limit, also when the disk stalls; a starting `yardd` removes what a killed rehearsal left | `yard/store/src/store/baseline/tests.rs`: `a_store_at_the_last_replaced_migration_folds_to_the_baseline_and_keeps_every_row`; `yard/src/store_integration/migration_opening.rs`: `open_refuses_a_store_one_migration_behind_and_leaves_it_unchanged` | Nothing found for this path |
| 33 Lost connection (Thorough) | `restarts/worker_cases.rs` `a_worker_and_its_runner_killed_mid_job_leave_the_job_and_register_again` (process death, not a lost network) | `yard/src/worker/tests/restarts.rs` `a_connection_dropped_for_longer_than_a_wait_slice_keeps_the_claim` (in process, over real sockets) | Nothing found in the tests read: the in-process test holds the cut network |
| 34 Back up and restore (Thorough) | `restarts/backup_restore.rs` `backup_restored_to_an_empty_home_keeps_ticket_posts_and_file` | `service/backup.rs` `backup_copies_files_with_the_database`; `yard/store/src/store/backup_copy.rs` `a_cut_off_or_corrupted_copy_is_refused`; `yard/src/service/backup_push/tests.rs` `a_pushed_copy_unpacks_to_the_store_and_leaves_no_partial`; `cli/backup/tests.rs` as line 18 | The real backup command and documented restore onto an empty home keep the ticket, posts and attachment |
| 35 Retries and spend limit (Thorough) | `restarts/waits.rs` `a_ticket_retries_a_github_outage_and_merges_once` (t-2597) | `yard/src/ports/github/live/tests/limits.rs`: `a_rate_limited_answer_is_retried_after_the_wait_it_gives`, `a_5xx_answer_is_a_wait_and_not_a_failure`. `end_to_end/job_retries.rs`: `a_refused_prompt_is_retried_once_and_the_ticket_goes_on_when_the_retry_passes`, `five_identical_instant_failures_stop_a_step_on_its_host_and_alert_once`. `service/spend.rs` `the_spend_brake_stops_a_ticket_past_spend_factor_times_the_median` | No start-to-finish test of model retries or spend limit |
| 36 Role on a second machine (Thorough), added by t-2838 | `two_machines.rs` `a_thread_starts_away_survives_a_disconnect_and_moves_home_fresh`: opt-in, on two real machines; skipped without them, so CI does not run it | In process: `yard/src/service/server/relay/tests/placed.rs` `a_placed_thread_survives_a_disconnect_stops_and_moves_fresh_with_its_record` (fake link); `yard/src/config/tests/models_and_roles.rs` `a_role_is_placed_on_another_machine_only_with_what_that_needs` (each refusal) | No start-to-finish run in CI |

## Gaps, worst harm first

Each is one test to write: a start-to-finish one on the real `yardd` for a whole path, or a small one, marked "Small", for an odd case.
"Clock" marks the ones that need the movable clock (t-2470).

1. **Back up, then restore onto an empty home and start** (34).
   Covered by `restarts/backup_restore.rs` `backup_restored_to_an_empty_home_keeps_ticket_posts_and_file`.
2. **Enrol the app, sign in, remove the device, and be refused** (1, 12, 17).
   Covered by `live_tests/enrol_journey.rs`.
   Harm: the owner is locked out, or a lost device still gets in.
3. **Small: removing a passkey ends that device's notifications** (12).
   Covered by `push::tests::revoking_a_passkey_stops_sending_to_its_device` (t-2602).
4. **A running job's own token is refused a merge and another ticket's write** (21).
   Harm: a job merges or spends what it should not.
   Written (t-2592): `restarts/job_refused.rs`.
5. **A new `yardd` starts on the previous release's store and reads its history** (32).
   Covered by `previous_store::a_new_daemon_reads_history_from_the_previous_store`.
   Harm: history is lost, or yard cannot start.
6. **A ticket parks on a question, waits, and goes on after the signed answer** (3).
   Harm: work goes ahead on words nobody gave.
   Written (t-2594): `restarts/signed_answer.rs`.
7. **Pause and stop a ticket's running job; its process ends and nothing more starts** (11).
   Written: `yard/tests/restarts/stopping.rs`.
   Harm: something wrong keeps running and spending.
8. **Deploy, then roll back, and finish a ticket on the old build** (28).
   Harm: all work stops with no way back.
   Written (t-2596): `restarts/rollback.rs`.
9. **A role's reminder fires and its `yard wait` returns on a post** (24).
   Covered by `restarts/waits.rs` (t-2597).
10. **A ticket rides out a GitHub outage and goes on to merge** (35).
    Covered by `restarts/waits.rs` (t-2597).
11. **Stop `yardd` under the open app; it says down, then recovers** (10).
    Covered by `live` `an_open_system_says_down_and_recovers_with_the_changed_store`.
    Harm: old information looks current.
12. **Small: the console and app say the dispatcher has stopped while `yardd` still answers** (10).
    Harm: old state looks current.
    Written (t-2603): `dispatcher/tests/long_tick.rs`, `service/console/tests/system.rs`, `app/src/ui/system_tests/stalled.rs`.
13. **Follow one ticket to merge and read its state and cost in the app** (8, 9).
    Harm: a wrong state or number.
    Written (t-2645): `app/src/live_tests/journey.rs`.
14. **A role reads, replies and asks the owner, and the answer comes back** (18, 19, 20).
    Harm: a message is lost, or a role acts on something untrue.
    Written (t-2600): `ticket_journeys.rs` `a_role_reads_replies_and_gets_the_owners_answer_in_the_thread`.
15. **Edit a post and attach a file from the app, then open the file** (6, 7).
    Harm: words shown as sent when they were not.
    Written (t-2646): `app/src/live_tests/message_journeys.rs` `edited_words_and_attachment_survive_and_a_refused_send_stays_unsent`, including a real refused send.
16. **File, edit, hold, restart and rule on a ticket from the command line** (23; one test per verb).
    Harm: work stalls or starts wrongly.
    Written (t-2600): `ticket_journeys.rs`, the five cases in line 23.
17. **Add a repo and bring in its issues** (27).
    Covered by `restarts/journeys.rs`: manual setup and two imports.
    Harm: that repo cannot use yard.
18. **Change a setting and see it take effect** (16).
    Covered by `restarts/journeys.rs`: the upload limit changes immediately and survives a restart.
    Harm: a change the owner made is not followed.
19. **Search from the app and open an old thread** (14).
    Harm: the owner cannot find what was said or decided.
    Written (t-2646): `app/src/live_tests/message_journeys.rs` `search_finds_and_opens_an_old_thread`.
20. **A post raises a notification whose link opens its thread** (13).
    Harm: the owner hears late or never that something needs them.
    Written (t-2646, including t-2647): `app/src/live_tests/message_journeys.rs` `a_posts_notification_opens_its_thread`.

t-2027, which the ticket named for app flows that hands-on testing broke, is in yard's store a ticket of another repo about that repo's command-line journeys.
It covers none of these gaps.
