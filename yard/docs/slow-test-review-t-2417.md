# Slow-test duplicate review: t-2417

The scope is the list the ticket gives: ranks 51-100 of `yard-junit-linux`
from main run 52014833556 (head 750bda11befc), without the tests t-2301
through t-2305 change. Seconds are those CI timings. The rules are those of
`slow-test-review-t-2416.md`: a covering test must catch the same fault, and
permission, credential, data-loss, merge-rule and migration tests go only for
an exact duplicate. A kept row rests on reading the test and searching for
related ones, not on a mutation.

| Rank | Test | Seconds | Decision | Fault caught; covering test or why none | Seconds saved |
|---|---|---:|---|---|---:|
| 52 | `sends::tests::a_deliverer_pass_costs_the_same_in_a_larger_store` | 8.6 | Kept | A delivery pass grows with old posts, decisions or jobs; only test of the whole pass. | 0 |
| 53 | `store::sends::tests::listing_the_running_jobs_reads_no_job_that_ended` | 8.5 | Kept | The listing scans ended jobs or returns a job with no session. Rank 52 catches the scan, but has no job without a session. | 0 |
| 54 | `store::parks::tests::a_store_opens_clean_at_the_same_cost_when_it_is_larger` | 8.5 | Kept | Opening a store grows with old parks or records; covers rank 56 too. | 0 |
| 56 | `store::decision_life::tests::asking_for_old_records_reads_no_record_that_has_a_life` | 8.4 | Deleted | The old-record check scans records that have a life. Covered by rank 54. | 8.4 |
| 57 | `settings::repo::tests::approval::every_draft_approval_refusal_writes_nothing_and_a_valid_post_applies` | 8.3 | Kept | A draft setting changes without a valid approval (permission). No exact duplicate. | 0 |
| 61 | `end_to_end ci_fix::a_park_that_cannot_be_written_rolls_back_fix_done_and_the_retry_parks_with_the_report` | 8.1 | Kept | A failed park leaves `fix.done` behind and the report is lost. No other injected failure of this write found. | 0 |
| 63 | `commitment_time an_every_commitment_fires_each_hour_and_once_after_a_restart_across_a_tick` | 8.0 | Kept | The tick fires no timed commitment, one-shot or repeating, or a restart fires one again. Now the only proof of the tick's firing; it also holds a one-shot `in:2h`. | 0 |
| 68 | `commitment_time a_time_trigger_fires_once_on_the_first_tick_at_or_after_its_time` | 7.5 | Deleted | A time trigger fires early, late or twice: covered by `store::commitments::tests::operations::a_time_trigger_fires_once_when_its_time_has_come`. The tick not firing a one-shot: covered by the `in:2h` commitment added to rank 63. | 7.5 |
| 71 | `settings::repo::tests::approval::new_alone_keys_set_and_clear_at_next_use_without_touching_the_file` | 7.1 | Kept | Who may set keys that need no decision (permission). No exact duplicate. | 0 |
| 74 | `service job_cap::the_job_cap_falls_back_for_each_unset_source` | 6.7 | Kept | The wrong job cap when a source is unset; no other test of the fallback table. | 0 |
| 76 | `worker::tests::deploys::a_deploy_fetches_from_the_own_repo_it_began_with_after_a_reload_and_a_restart` | 6.4 | Kept | A deploy changes repo after a reload and restart; no other test of it. | 0 |
| 78 | `service socket_refusals::the_socket_refuses_a_ticket_filed_by_yardd_and_yardd_still_files_its_own` | 6.3 | Kept | A caller files a ticket as yardd (permission). No exact duplicate. | 0 |
| 79 | `brief::tests::a_park_with_a_long_repo_keeps_its_newest_event_and_a_whole_exact_left_out_line` | 6.1 | Kept | A brief over budget with long or multibyte text. The smallest-budget test is one fixed case without a long repo. | 0 |
| 80 | `service closed_peer::a_connection_over_the_cap_gets_an_error_and_an_idle_one_is_closed` | 6.0 | Kept | No connection cap or idle timeout; no other test of the CLI socket's cap. | 0 |
| 81 | `worker::tests::edit_jobs::remote_finish_records_failed_timed_out_and_missing_worktree_gates` | 5.8 | Kept | A remote edit's gate passes when it failed, timed out or had no worktree. The activation edit tests run in process. | 0 |
| 85 | `service tokens::a_busy_database_does_not_stop_an_existing_command_with_a_valid_token` | 5.6 | Kept | A token check needs the write lock (credentials). No exact duplicate. | 0 |
| 86 | `yardd_push yardd_started_with_config_pushes_a_branch_with_the_apps_token` | 5.6 | Kept | A push sends the wrong credential. No exact duplicate. | 0 |
| 87 | `service cli_socket::a_peer_that_never_reads_its_answer_is_closed_after_the_timeout` | 5.5 | Kept | A peer that never reads holds a connection; no other test of the response timeout on this socket. | 0 |
| 88 | `service socket_refusals::the_socket_refuses_a_ticket_close_by_owner` | 5.5 | Kept | `ticket close` written as the owner (permission); its own command. | 0 |
| 89 | `service socket_refusals::the_socket_refuses_an_adopt_by_owner` | 5.4 | Kept | `adopt` written as the owner (permission); its own command. | 0 |
| 90 | `service::reload::lock_tests::a_reload_under_write_load_next_to_a_read_write_closer_keeps_the_store_whole` | 5.3 | Kept | A reload loses writes (data loss). No exact duplicate. | 0 |
| 92 | `job_end diagnosis::a_question_parks_for_the_role_its_kind_names` | 5.3 | Kept | A job's question parks for the wrong role. The store routing test does not run the job's end. | 0 |
| 93 | `store::migration_checks::no_migration_loses_a_column_or_a_row_but_the_listed_ones` | 5.2 | Kept | A migration loses data. No exact duplicate. | 0 |
| 94 | `worker::tests::park_bundle::overlapping_transfers_of_one_ticket_both_succeed` | 5.2 | Kept | Concurrent transfers damage each other's bundle (data loss). No exact duplicate. | 0 |
| 95 | `service socket_refusals::the_socket_refuses_a_status_for_owner` | 5.2 | Kept | `status` written as the owner (permission); its own command. | 0 |
| 96 | `dispatcher::tests::tick_timing::a_tick_reads_a_large_ticket_history_at_most_once` | 5.1 | Kept | A tick rereads a ticket's history; no other test of a whole tick's reads of it. | 0 |
| 97 | `service socket_refusals::the_socket_refuses_an_answer_by_owner` | 5.1 | Kept | `answer` written as the owner (permission); its own command. | 0 |
| 98 | `store::wal::tests::a_store_held_past_the_wait_is_still_refused` | 5.0 | Kept | Opening a held store gives up early or never. The other test there is the success case. | 0 |
| 99 | `store::search::tests::a_query_past_five_seconds_is_stopped` | 5.0 | Kept | A query inside one built-in call outlives the limit on the production clock. | 0 |
| 100 | `service socket_refusals::the_socket_refuses_a_settle_by_owner` | 5.0 | Kept | `settle` written as the owner (permission); its own command. | 0 |

Two tests deleted, saving 15.9 seconds of CI test time per run.

## Proofs

Each was run on a copy of the tree with the product code broken.

- `OLD_RECORDS_PENDING` reading `decisions NOT INDEXED`: rank 54 fails with
  `(0, 0) grew to (0, 10)` thousand steps.
- `fire_due` comparing `fire_at < now` for `<=`: the store's time-trigger test
  fails, `left: 0, right: 1`.
- The tick not calling `fire_due`: rank 63 fails, `left: 0, right: 3`.
- The tick firing repeating commitments but no one-shot: rank 63 fails on the
  one-shot's count, `left: 0, right: 1`.
