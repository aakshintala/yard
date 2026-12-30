# Slow-test duplicate review: t-2416

## Scope and timing source

The ticket supplies the complete scope: ranks 1–50 of `yard-junit-linux` from green main run **52014833556**, head **750bda11befc**, with the tests and groups assigned to t-2301 through t-2305 already excluded.
Ten tests remain.
The ranks below are the original ranks, not a new top ten.
No artifact lookup or timing extrapolation is needed.

Times are the supplied CI observations, not local benchmarks.
Only the listed tests were considered for removal.
A covering test must catch the same fault, not just exercise the same function.
Permission, credential, data-loss and migration tests require an exact duplicate to be removed.

## Decisions

Names are relative to the `yard` library binary except rank 41, which is in the `service` integration-test binary.
Each retained test is its own coverage for the distinguishing fault; the coverage column names related coverage and explains why it is not a replacement.

| Rank | Test | Seconds | Decision | Fault caught; covering test or nearest related coverage | Seconds saved |
|---|---|---:|---|---|---:|
| 13 | `service::console::tests::readers::the_owner_and_a_role_read_everything_and_a_job_only_its_session_log` | 35.2 | Kept | A reader gate rejects owner cookies/bearers or role tokens, or admits job/worker tokens beyond their scope. The no-credential sweep does not exercise these identities; no exact duplicate. | 0 |
| 18 | `service::console::tests::readers::every_read_route_with_no_credential_is_401_sign_in` | 27.5 | Kept | Missing, stale-cookie and unknown-token credentials must return 401, including HEAD and both configured host forms. `every_api_path_shape_with_no_credential_is_401_sign_in` covers only credential-free loopback GETs, so is not an exact duplicate. | 0 |
| 22 | `cli::tests::basics::the_overflowing_network_api_tests_pass_at_half_the_parser_stack` | 20.5 | Kept | Real command flows overflow the reserved parser stack or ignore its test override. `the_command_tree_builds_in_a_quarter_of_the_parser_stack` checks parser construction/one parse, not these flows or the deliberately failing 256 KiB control. Running the three child tests normally does not check their 16 MiB margin. | 0 |
| 24 | `dispatcher::tests::lanes_in_use_never_counts_a_finished_ticket_and_the_one_that_replaced_it` | 17.8 | Deleted | A split snapshot of claims and running marks counts both sides of a handover. Covered by `dispatcher::tests::harness_waits::a_lane_count_holds_the_state_lock_across_all_its_reads` plus `a_lane_count_at_each_step_of_a_handover_to_a_resumed_waiter_counts_one_lane`: the former deterministically forbids an intervening handover, the latter checks the counts before/after each state transition. | 17.8 |
| 29 | `service::console::tests::files::an_html_file_runs_in_the_viewer_and_reaches_nothing` | 14.7 | Kept | A real browser executes uploaded HTML but escapes sandbox/network isolation or reads credentials/console data. `the_viewer_frames_a_text_kind_and_sends_a_pdf_to_its_download` and `each_kind_is_served_with_its_headers_and_a_text_kind_only_framed` inspect responses, not browser enforcement. No exact duplicate. | 0 |
| 37 | `store::failure_groups::tests::grouping_reads_the_window_no_more_often_for_more_failing_tests` | 11.4 | Kept | Quiet grouping ticks rescan a large event window once per failing test. `thirteen_tests_on_two_tickets_share_an_alert` checks grouping results, not SQL work growth; no covering cost assertion. | 0 |
| 41 | `socket_refusals::the_socket_refuses_a_resolve_by_owner_or_admin_and_the_topic_stays_open` | 11.1 | Kept | Socket callers impersonate owner/admin and resolve a topic, under any enforcement mode or peer UID. `the_socket_refuses_a_resolve_by_yardd_and_the_park_stays_listed` guards a different identity and refusal. No exact duplicate. | 0 |
| 44 | `service::console::tests::command::the_network_api_answers_each_command_as_the_socket_does` | 10.4 | Kept | Transport/identity handling diverges in output or persistent state, or a forbidden command writes. Individual command tests do not duplicate the whole lane/worker/role parity matrix and store comparison. The parser-stack parent reruns this body but adds a different stack constraint; neither is an exact replacement for the permission matrix. | 0 |
| 46 | `dispatcher::tests::backup_files::starting_a_push_does_not_wait_for_the_file_sync` | 10.1 | Kept | Starting a push synchronously blocks the dispatcher on file sync. `a_push_started_after_a_skipped_sync_takes_the_files_too` checks eventual file contents, not whether `start_push` returns before a blocked reader is released. | 0 |
| 47 | `store::tests::openers_that_race_to_upgrade_leave_a_copy_from_before_the_upgrade` | 9.5 | Kept | Concurrent upgrade openers take multiple backups or back up already-upgraded data. `a_pending_migration_is_preceded_by_a_copy_that_the_old_list_opens` has one opener; it is not an exact duplicate of the migration race. | 0 |

**Total observed test time removed: 17.8 seconds per run.**
This is summed test duration, not a prediction of parallel CI wall-clock savings.
No product code, fixtures or shared helpers are changed.
The removed test's setup is entirely local; there are no newly unused helpers.

## Deletion proof

The stress test samples 2,000 handovers, hoping a lane-count read lands between two independently locked snapshots.
The retained lock test calls `host_lanes_between` and probes the state lock after each of its three reads.
It fails deterministically if the lock becomes available between claims and running marks.
The retained step test checks the one-lane handover's exact sequence, including the empty interval.

The scratch mutation drops `state` after collecting claims, calls the existing `between()` hook with the lock free, then reacquires `state` before collecting running tickets.
This is the split-snapshot regression the removed stress test guards.
The scratch copy is outside the repository; the shipping implementation is unchanged.
Running `cargo test --lib dispatcher::tests::harness_waits::a_lane_count_holds_the_state_lock_across_all_its_reads -- --exact` in the mutated scratch copy **failed**, with one test run and the assertion `the state lock was free at read 1` at `harness_waits.rs:345`.
This is a product-code mutation, not a weakened assertion or a simulated failure.

## Passing validation and retained-test timings

All builds and tests below ran through `yard slot run`.
In the shipping worktree, `cargo test -p yard --lib dispatcher::tests::` passed **373 tests** in **20.93 s**, including every remaining test in the edited file and its child modules.
No tests were ignored.
`cargo fmt --check` and `git diff --check` also pass.

Separate exact runs of the two covering tests passed:

| Test under `dispatcher::tests::harness_waits::` | Test duration | Command elapsed, including Cargo startup |
|---|---:|---:|
| `a_lane_count_holds_the_state_lock_across_all_its_reads` | 0.06 s | 0.710 s |
| `a_lane_count_at_each_step_of_a_handover_to_a_resumed_waiter_counts_one_lane` | 0.04 s | 0.490 s |

Each used `cargo test -p yard --lib <full test name> -- --exact`.
These local observations confirm the retained coverage is fast, but are not same-host CI benchmarks against the supplied 17.8 s artifact timing.
Both covering tests already existed and ran in CI; no replacement test cost is added.
Slot-queue time and compilation time are not test duration.
