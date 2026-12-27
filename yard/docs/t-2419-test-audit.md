# t-2419: first-half coverage audit

Status: all 80 in-scope files reviewed, with completed targeted validation.
This record lists deletions, covering tests, retained layer-specific behavior,
scratch proofs and measured samples; it does not claim a parallel speedup.

## Scope and exclusions

Working assumption: sort the recursive `yard/tests/**/*.rs` file paths, including
module entry points and helpers, and take the first half, rounding up. The
current inventory has 159 files; the first 80 run from `binary_version.rs`
through `job_end/retries.rs`. This boundary needs to remain explicit when
continuing the audit; it is not a claim that helpers contain tests.

These are the 80 in-scope files, in path order (all relative to `yard/tests/`):

```text
binary_version.rs
build_script.rs
build_version.rs
card_zone.rs
check_direct_migration_script.rs
check_lane_script.rs
check_select_script.rs
check_tests_script.rs
commitment_time.rs
console_contract.rs
copy_role_conversations.rs
credential_socket.rs
descriptions.rs
end_to_end.rs
end_to_end/adoption_and_notes.rs
end_to_end/already_on_main.rs
end_to_end/branch_findings.rs
end_to_end/cache_suspect.rs
end_to_end/check_failures.rs
end_to_end/check_repeat.rs
end_to_end/ci_ended.rs
end_to_end/ci_fix.rs
end_to_end/ci_mac.rs
end_to_end/ci_merge_save.rs
end_to_end/ci_stall.rs
end_to_end/ci_verdict.rs
end_to_end/ci_wait.rs
end_to_end/close_and_reruns.rs
end_to_end/close_issue.rs
end_to_end/diagnose_hosts.rs
end_to_end/file_size_failures.rs
end_to_end/fix_again.rs
end_to_end/fix_cancel.rs
end_to_end/fix_ci.rs
end_to_end/fix_first.rs
end_to_end/flake_policy.rs
end_to_end/gave_up.rs
end_to_end/group.rs
end_to_end/group_checks.rs
end_to_end/hand_verdicts.rs
end_to_end/host_checks.rs
end_to_end/job_retries.rs
end_to_end/lost_hub_live.rs
end_to_end/merge_conflicts.rs
end_to_end/merge_follow_ups.rs
end_to_end/merge_generated.rs
end_to_end/merge_lock.rs
end_to_end/merge_overlap.rs
end_to_end/merge_repairs.rs
end_to_end/models_and_titles.rs
end_to_end/no_verdict_retries.rs
end_to_end/nodes_and_second_review.rs
end_to_end/placed_check.rs
end_to_end/placed_reviews.rs
end_to_end/prefer_different.rs
end_to_end/publish_first.rs
end_to_end/quarantine.rs
end_to_end/receipts.rs
end_to_end/red_main.rs
end_to_end/review_first.rs
end_to_end/review_notes.rs
end_to_end/rewritten.rs
end_to_end/ruled_parks.rs
end_to_end/saved_work.rs
end_to_end/second_review_carry.rs
end_to_end/slot_waits.rs
end_to_end/split.rs
end_to_end/split_receipts.rs
end_to_end/verify_and_close.rs
end_to_end/world.rs
file_size_report_script.rs
host_zone.rs
install_first_build.rs
job_cost.rs
job_end/build_end.rs
job_end/diagnosis.rs
job_end/fix_end.rs
job_end/fix_resume.rs
job_end/main.rs
job_end/retries.rs
```

Leave the ticket's named slow tests and every test under `restarts/` unchanged.
The local commits for t-2301 through t-2305 additionally identify these touched
integration files: `repo_checks_script.rs`, `position_fold.rs`,
`macos_install_users.rs`, and `yardd_memory.rs`. Do not consolidate their
protected tests. No protected test is changed by this increment.

## File-by-file progress

Counts below are test functions, not cases. Savings are single-thread test
execution time, excluding compilation and slot waits; unknown is not zero.

| File / behaviour | Tests deleted or consolidated | Covering test / reason retained | Seconds saved | Count before → after |
| --- | --- | --- | --- | --- |
| `binary_version.rs`: release binaries expose their stamp | None | `binaries_report_the_stamped_version`; retain real binary argument parsing/output wiring, distinct from computing a version | 0 | 1 → 1 |
| `build_script.rs`: a compiled build script reads a different checkout after its original checkout is deleted | None | `a_build_script_compiled_in_one_checkout_reads_the_checkout_it_runs_for`; retain actual compilation and execution across checkouts | 0 | 1 → 1 |
| `build_version.rs`: archive source stamp changes for the main crate and harness dependency | `a_build_with_no_git_names_a_change_to_the_harness_crate` folded into the existing archive-source test | `a_build_with_no_git_names_its_sources`; two table rows retain source-change and watch assertions; hash format and determinism now checked for both rows | 0.01 in the second scratch sample (0.13 → 0.12); first sample regressed 0.13 → 0.14, so no reliable saving | 4 → 3 (whole file) |
| `card_zone.rs`: configured process zone across daylight-saving change | None | `cards_write_their_times_in_the_configured_zone_across_a_daylight_saving_change`; retain child-process isolation for the process-global zone | 0 | 1 → 1 |
| `check_direct_migration_script.rs`: migration copy counts, diffs, backups and live-store refusal | None | Retain script entry point, actual migration process and filesystem locks; differing SQL rows already form a table, and saved-data refusals remain | 0 | 5 → 5 |
| `check_lane_script.rs`: isolation probes and hub/job readiness | None | Retain permission checks and process invocation; hub answers, refused harness settings and missing-home cases already use tables | 0 | 8 → 8 |
| `check_select_script.rs`: source-only literal-main scan selection | `a_source_change_also_chooses_the_literal_main_scan`, `a_path_outside_src_does_not_choose_the_literal_main_scan` | `a_module_maps_to_its_lib_tests_and_its_test_binary` checks source scan inclusion; `gated_parts_follow_their_paths` checks eval selects only eval | 0.030859 for the two removed script calls in one direct sample; not a suite wall-time claim | 15 → 13 |
| `check_tests_script.rs`: workspace routing, failed app tests and scan names | None | Retain actual Cargo invocation and script-to-workspace wiring; a broken app distinguishes yard-only from cross-workspace routing | 0 | 5 → 5 |
| `commitment_time.rs`: timed and repeating dispatch | None | Both tests explicitly protected; includes a dispatcher restart | 0 | 2 → 2 |
| `console_contract.rs`: contract field checks and change gating | None | Retain real git/script wiring; committed fixture, uncommitted docs, untracked fixture, missing merge base and malformed JSON are distinct input paths | 0 | 7 → 7 |
| `copy_role_conversations.rs`: Python tests and cross-language folder identity | None | Retain script-test entry point and Python/Rust interoperability; a Python-only test cannot catch a disagreement with the harness | 0 | 2 → 2 |
| `credential_socket.rs`: git credential helper selects daemon socket | None | Retain actual git/helper/socket wiring and token-free request; conflicting URLs already form a table | 0 | 1 → 1 |
| `descriptions.rs`: PR bodies, squash messages, subjects and redaction | None | Retain form/store/conductor/code-host wiring, edited-ticket refresh and redaction-port safety; template/subject unit tests do not connect these parts | 0 | 16 → 16 |
| `end_to_end/adoption_and_notes.rs`: unchanged build on an existing branch | `a_build_that_changes_nothing_on_a_branch_with_a_commit_parks` | `an_unchanged_build_on_an_existing_branch_parks`: identical B head, unchanged build, NothingBuilt park and absent build.done | See whole-file measurement below | 59 → 56 (whole file) |
| `end_to_end/adoption_and_notes.rs`: edit immediately before reset | `an_edit_made_before_the_reset_is_not_overwritten` | `a_failing_move_leaves_the_ticket_parked_and_a_second_adopt_succeeds`: same fault and refusal/head assertions, followed by retry checks | See whole-file measurement below | Included above |
| `end_to_end/adoption_and_notes.rs`: dirty worktree before reset | `a_refused_adoption_leaves_the_worktree_where_it_was_when_the_worktree_is_edited_after_the_first_check` | `a_worktree_edited_before_the_reset_is_not_moved`: same outside push, leave_unchanged_for(1), refusal and c1 head assertion (through adoption_refused_at_the_move) | See whole-file measurement below | Included above |

| `end_to_end.rs`: workflow holds, first-push merges, permission answers and close pass lock | None | Retain distinct conductor/store/git wiring for proactive workflow detection versus a refused push; plain versus ruled unpark; permission provenance, restart, retained refs and close-save races. Store park tests cannot establish the conductor emits or consumes the corresponding events. Authorization and real lock cases are retained as required. | 0 | 31 → 31 |
| `end_to_end/already_on_main.rs`: empty-diff close | None | Retain before-push, after-main-merge and pending-CI entry points plus absent-main-commit output; git's empty-diff computation alone cannot establish no push/merge occurs or the close note is posted | 0 | 4 → 4 |
| `end_to_end/branch_findings.rs`: branch-added elsewhere finding | `an_elsewhere_string_on_branch_code_becomes_an_open_finding` | `a_finding_on_code_the_branch_added_stays_on_the_ticket` already supplies the identical elsewhere citation and verifies it stays open as cause Branch while only main-code findings are filed; its body assertion is now included there | Not individually measured; included in the 1.96-second combined sample below | 4 → 3 |
| `end_to_end/cache_suspect.rs`: Linux test failure versus macOS or no named test | `a_failed_test_after_a_local_pass_is_recorded_as_a_suspect`, `a_mac_only_failure_is_not_a_suspect`, `a_failed_check_naming_no_test_is_not_a_suspect` consolidated | `only_a_failed_linux_test_after_a_local_pass_is_a_suspect`; retain all three input/expected-count pairs. Host mark, rerun identity, reruns-off and job-usage wiring remain separate. | Not individually measured; included in the combined sample below | 7 → 5 |
| `end_to_end/check_failures.rs`: transient check loss | `a_lost_check_runs_again_on_the_same_head_and_is_not_a_failure` folded into `a_check_that_exited_75_or_a_signal_killed_is_lost_and_runs_again_with_no_repair` | `a_lost_check_runs_again_with_no_repair`: identical event sequence and check/build job counts for lost, exit 75 and signal. Other cases retain CI-before-rerun merges, local-vs-base failures, flake filing, timeout repairs, token-loss recovery and receipt ordering across actual conductor calls. | Not individually measured; included in the combined sample below | 43 → 42 |
| `end_to_end/check_repeat.rs`: deciding repair versus another merge | None | Retain conductor job/merge ordering for repeated named/unnamed failures, drawings and incomplete main reports, format/lint, scans and fixes-main. Similar-looking negative drawing inputs and scan inputs already use tables; parsing a failure alone cannot establish this dispatch. | 0 | 15 → 15 |
| `end_to_end/ci_ended.rs`: CI commitments and unwaited heads | None | Retain add/check/dispatch/store notification wiring, exactly-once delivery, held/draft/closed/merged transitions and a push during the read. No lower store test covers the conductor's CI-commitment interface; stop-until rejection is its own public-interface case. | 0 | 17 → 17 |
| `end_to_end/ci_fix.rs`: CI repair dispatch and brakes | None | Retain fix brief/log-tail and failure-record wiring, cross-ticket age/ancestry filtering (shared-ancestor versus second-parent input), refused reruns, round/spend brakes and missing-log paths. The transaction-rollback test is explicitly protected. Graph inputs are not duplicates: first-parent-only traversal must fail the second-parent case. | 0 | 20 → 20 |
| `end_to_end/ci_mac.rs`: CI repair placement | None | Retain actual claim/placement/host-mark/job-brief wiring across two conductor hosts, disconnected Mac, mixed-platform/main-shared Linux failures, a concurrent hand mark, and ruled repair entry point. A store host-mark unit test cannot prove the fix runs on the selected host. | 0 | 6 → 6 |
| `end_to_end/ci_merge_save.rs`: CI merge survives relocation | None | Retain save-before-job ordering, save-failure rollback/retry and rollback to a prior failure; fake-git save tests alone cannot prove the event is recorded only after saving. | 0 | 3 → 3 |
| `end_to_end/ci_stall.rs`: conductor reads feed dispatcher stall watch | None | Retain shared-store producer/consumer wiring and clock boundaries: queued checks, running checks, pending self-verdict, CI alert expiry, stale read and last-running-read timestamp. The fold/watch parts alone cannot establish the conductor refreshes the observed time. | 0 | 6 → 6 |

| `end_to_end/ci_verdict.rs`: forgiven main failures in the PR body | `a_forgiven_failure_is_listed_in_full_in_the_pr_body` | `a_head_failing_only_what_main_fails_now_passes_and_merges`; identical fixture, with heading and full failure identity assertions moved into the covering test | 0.10, single-thread sample 18.24 → 18.14 | 25 → 24 |
| `end_to_end/ci_wait.rs`: default ready PR and missing CI state | `a_repo_without_pull_requests_opens_its_pr_ready_and_marks_nothing`, `a_pr_with_no_run_and_an_unknown_mergeable_state_parks_ci_missing_naming_it` | `a_ticket_runs_from_claim_to_after_merge_with_each_step_in_the_record_once` now checks all default-ready assertions; `a_pr_with_no_check_parks_as_ci_missing_once_the_window_has_run_out` already checks the exact UNKNOWN report and wait boundary | Included in whole-file sample below | 35 → 32, including next row |
| `end_to_end/ci_wait.rs`: case-sensitive environment hint selection | `a_park_whose_text_matches_an_environment_hint_records_the_hint_in_seen` | Faster `conductor::drive::tests::a_park_gets_the_matching_hints_in_config_order_once` checks match, no match, case sensitivity, order and deduplication. Retain `a_job_failed_park_whose_text_matches_an_environment_hint_records_the_hint` for conductor wiring and `a_second_park_with_the_same_text_carries_each_matching_hint_once` for repeated passes. | Whole file 26.70 → 24.61 seconds: 2.09 saved in one single-thread sample | Included above |
| `end_to_end/close_and_reruns.rs`: running checks and short outages do not alert the owner | `a_check_running_for_an_hour_is_not_a_queued_job_and_alerts_no_one`, `an_outage_that_clears_inside_the_window_never_reaches_the_owner` | `a_job_first_seen_queued_an_hour_after_the_push_alerts_once_it_has_stayed_queued` now checks no owner alert after its identical 90-minute running prefix; `an_outage_of_ten_minutes_posts_nothing` now includes both owner alert and clearing-note assertions, retaining an extra outage poll at minute five. Remaining tests cover restart recovery, close/job cleanup, queue clocks across heads/tickets, outage aggregation and repair/rerun dispatch. | 2.33 in single-thread whole-file sample, 24.82 → 22.49 | 36 → 34 |
| `end_to_end/close_issue.rs`: close-issue policy and pending close after park | None | Three tests already table the policy values and unpark states; retain conductor/code-host close and resolution-note wiring, no job/merge on pending close and exactly-once closure. A configuration parser test cannot prove these calls. | 0 | 3 → 3 |
| `end_to_end/diagnose_hosts.rs`: diagnosis host placement and proof | None | Retain twelve distinct conductor/placement/brief transitions: local versus remote diagnosis, absent/refused host, hand marks, unsaved-work refusal, OS brief, cleared mark, repaired mark and wrong-host check. Host-mark storage alone cannot establish dispatch or prevent a check on the wrong host. | 0 | 12 → 12 |
| `end_to_end/file_size_failures.rs`: retired size checks fail like ordinary checks | None | Retain both named-test and raw-log entry points into conductor repair, with no retired events or command jobs. Shared assertions already use one helper; the distinct input parsers can regress independently. | 0 | 2 → 2 |

| `end_to_end/fix_again.rs`: repeat-fix method in job briefs | None | Retain review/verify/handoff-to-job wiring across quoted and unquoted findings, a stuck-finding ruling, and subsequent CI repair without findings. Store finding state alone cannot establish which job receives the method flag or quoted body. | 0 | 2 → 2 |
| `end_to_end/fix_cancel.rs`: cancel/requeue CI for a red-main fix | None | Retain cross-ticket code-host/store wiring, cancelled-attempt identity, cancel refusal and before-call recording, held-victim commitments, parked fix release, legacy payload, moved head and dependency cancellation. Queue-without-check statuses already use a table. Fold-only tests cannot establish the external cancellation/rerun calls or notification timing. | 0 | 11 → 11 |

| `end_to_end/fix_ci.rs`: unreadable logs, flake reruns and CI-fix verification | `whitespace_only_log_waits_until_the_run_ends` tabled with `an_unreadable_log_on_a_finished_run_is_named_missing`; `a_flake_rerun_past_attempt_one_gets_a_new_attempt` and `a_ci_fixs_change_is_verified_before_it_is_pushed_again` deleted | The unreadable-log table retains empty and whitespace inputs and now checks the wait outcome for both. `a_suspected_flake_reruns_once_and_a_pass_records_flake_seen` covers the identical attempt-two rerun prefix, and `a_ci_fixs_verify_is_told_the_diff_the_checks_and_the_handoff_and_then_merges` checks the stricter fix/check/verify/push sequence. Retain distinct restart/replay, partial refusal, round-limit, flake ancestry, compilation-exclusion and verify-scope wiring. Scratch fault replacing trimmed-log emptiness with raw emptiness fails the whitespace row at the wait outcome. | 0.47 in single-thread whole-file sample, 32.18 → 31.71 | 41 → 38 |

| `end_to_end/fix_first.rs`: matched CI failures bypass merge/rerun | None | Retain synthetic-verdict log routing, moved versus unchanged main, roll-up check, long-log-tail identity, shared-failure and red-main overrides, unset-key/timeout negatives and incomplete-shard waits. Moved-main shard cases already use tables. Config regex validation cannot establish conductor dispatch or inclusion of every shard. | 0 | 15 → 15 |
| `end_to_end/flake_policy.rs`: independent failure and filing policy | None | Retain local repair versus CI park wiring, filing-off across local/CI sightings, second-sighting filing under fail policy, mixed failures, policy-sensitive receipt reuse and replay idempotency. Config defaults tests only deserialize the switches; none establishes these conductor/store/job effects. | 0 | 7 → 7 |
| `end_to_end/gave_up.rs`: model fallback after a build quits | None | Retain job/model-selection wiring, same-model effort with fresh session, prior commit versus new edit, dirty-at-entry versus dirtied-by-job saved-work refusal, second quit, exhausted/pinned lists, restart/quota replay, context reading limits and fix-not-build refusal. These inputs exercise different guards and saved-work/restart cases must remain. No lower drive/position test covers gave-up dispatch. | 0 | 12 → 12 |

| `end_to_end/group.rs`: grouped check/review execution | None | Lower `position::tests::group::every_member_runs_in_order_before_the_group_passes` and `the_fix_waits_for_the_last_review_whichever_found_something` prove the walk; these three integration tests additionally prove jobs receive both findings, actual reviewed/checked/pushed heads agree, only one push occurs, and placed reviews receive the ruling. Retain that wiring; placement inputs already share one test. | 0 | 3 → 3 |
| `end_to_end/group_checks.rs`: grouped failed-check repair | None | Lower group-walk tests prove step selection, not diagnostic-log transfer to a remote runner, grouped versus check-only job briefs, custom node recording, no-round accounting, stop/reset dispatch after unpark/round/pass but not merge, no-change recheck, main-failure exclusion, red-main ordering or hand/conflict entry points. Retain these distinct conductor/job/store effects; no-change and shared-format variants already use tables. | 0 | 22 → 22 |
| `end_to_end/hand_verdicts.rs`: statuses on unowned PRs | None | Retain public hand-PR entry point, status posting and unchanged-run caching, subtraction of main failures, fork artifact-read refusal, absent-run no-op and ticket-owned routing. Verdict arithmetic alone cannot prove selection, zero reads for a fork or status delivery. | 0 | 5 → 5 |
| `end_to_end/host_checks.rs`: remote host-check lifecycle | None | Retain command/scratch-checkout routing, CI-wait receipt consumption, repair despite blockers, lane retake, pushed-diff versus worktree selection, adoption and stop-before-clean, host-fit recheck, unavailable/refused/missing hosts, slot routing, saved-work isolation, base invalidation, relocation-before-read, remote and real-git cleanup, gated job stop/slot release, outage/re-registration/restart loss counting and interrupted completion writes. Lower receipt-key tests establish identity, not these remote calls and ordering. Existing policy/status/write-point variants use tables; restart, real-process and saved-data cases stay. | 0 | 38 → 38 |

| `end_to_end/job_retries.rs`: hand commit at merge and job retry lifecycle | `a_commit_by_hand_found_at_the_merge_step_is_checked_and_reviewed_before_merge`, `a_commit_by_hand_at_the_merge_step_is_not_hidden_under_a_merge_of_main` become one table | `a_commit_by_hand_at_the_merge_step_is_checked_and_reviewed_without_merging_main` calls the unchanged helper for both UpToDate and Merged outcomes, preserving every assertion. Retain distinct moving-head, abandoned-check, usage, refusal retry/replay, worker/node/model dispatch-stop routing, fresh settings, context-limit and restart cases. Lower refusal classifiers do not prove dispatch or recording. | No saving established: single-thread sample regressed 25.68 → 32.99 (7.31 slower), with both cases still executed | 31 → 30 |

| `end_to_end/lost_hub_live.rs`: hub disappears during a real supervised review | None | Retain the real socket, supervisor process, live result reader and conductor retry connection. Scripted no-verdict retries cannot prove a successful process exit with empty text is read as failure when the hub disappears. | 0 | 1 → 1 |
| `end_to_end/merge_conflicts.rs`: conflict repair, rulings and moved heads | `a_repair_with_a_commit_after_its_merge_is_pushed_and_waits_for_ci` | `merge_follow_ups::a_merge_and_a_format_fix_push_the_fix_and_record_the_merge_commit` supplies the same conflict/repair/follow-up sequence and checks the identical CI wait and pushed heads, plus merge/follow-up identity and line counts. Retain saved-work restoration, accepted newer/off-main commits, distinct ruled/plain unpark and prior-check states, retry/restart/gate recovery, conflict notices, outside-push refusal, direct-run no-write guarantees and deep-tier job wiring. Existing base-CI and reroot path variants already use tables. | 16.84 in one single-thread sample, 47.45 → 30.61; timing noise means this is not attributable solely to one removed call | 37 → 36 |
| `end_to_end/merge_follow_ups.rs`: follow-up commits and workflow merge parks | `a_workflow_editing_merge_parks_for_a_hand_merge_after_one_pass` | Both `an_unpark_after_a_hand_merge_of_a_workflow_change_closes_the_ticket` and `an_unpark_with_the_pr_still_open_parks_merge_workflow_again` call the exact `parked_on_a_workflow_merge` helper with every initial-park assertion. Retain follow-up measurement/review/PR-note wiring, clean versus conflicted merge identity, migration-renumber restoration/restart and real-git local-edit refusal. | 5.25 in one single-thread sample, 15.45 → 10.20; not an isolated per-test timing | 14 → 13 |

| `end_to_end/merge_generated.rs`: generated-file conflict repair | `a_failing_regenerate_command_is_a_failed_repair` | `a_ruling_on_a_failed_regenerate_starts_a_fix_job_with_the_ruling` repeats the identical failed-regeneration prefix and now includes its failure-text, absent-fix and absent-repaired assertions before unpark. Retain generated-only/mixed/unset routing, commit notes naming differing drawings, record-before-take ordering, multiple commands, real generator/git integration and ruled job routing. | No saving established: single-thread sample regressed 5.62 → 9.57 (3.95 slower) | 10 → 9 |

| `end_to_end/merge_lock.rs`: merge-check, lease and hold ordering | `with_the_base_still_the_merge_check_runs_once` | `a_merge_check_that_passes_on_the_merge_with_main_lets_the_pushed_head_merge` now supplies the same explicit stable-base inputs and already asserts completion and one merge check, plus command, checked heads, pushed head and review status. Retain trust-gate concurrency, move/saved-work recovery, lock renewal/loss/write failure/expiry, cross-repo isolation, slot waits, hold races and precedence, PR-write ordering, receipt invalidation, failure repair, migration and conflict routing. Store hold tests alone do not prove the conductor honors a refusal or stops the external merge call. | 2.19 in one single-thread whole-file sample, 25.28 → 23.09; not an isolated per-test timing | 33 → 32 |
| `end_to_end/merge_overlap.rs`: overlapping-ticket waits | None | Retain preflight versus CI-wait entry points, pushed-head path selection, generated-path exemption, review ordering and cycle refusal, merged/closed/parked/timeout exits, clean versus conflicting continuation, no renewed wait for another ticket, bounded repair count across three tickets, newly pushed merge reads and CI-missing precedence. The lower `the_ci_missing_window_runs_from_the_end_of_an_overlap_wait` checks timer arithmetic, not cross-ticket selection or absence of premature repair/park. The two-ticket and three-ticket cases check different continuation and aggregate bounds. | 0 | 15 → 15 |

| `end_to_end/merge_repairs.rs`: successful-build save and repair recovery | `a_successful_builds_save_is_the_commit_build_done_records` | `every_job_is_followed_by_a_wip_save_and_the_branch_is_pushed_once` uses the identical successful-ticket setup and now checks saved-build commit identity too. Retain distinct repair failure/retry modes, review thresholds and globs, undone-line briefing, repeated-conflict reporting and failed-report retry, blocked-kind routing, save-failure no-reset, atomic completion writes, revision races, PR-title retries, token mint/revocation and stopped/rerooted repair recovery. The original stopped-repair table retains four cases (three original functions became one); its earlier parallel 4.77 → 8.59 regression is not a claimed saving. | 21.57 in one single-thread sample for this increment, 53.87 → 32.30; shared-load noise means no isolated per-call saving established | 28 → 27 at this job's starting HEAD; 30 → 27 including original table consolidation |

| `end_to_end/models_and_titles.rs`: title fallback and model/filing wiring | `a_missing_empty_or_long_title_falls_back_within_the_limit` | Faster `conductor::drive::tests::a_filed_title_is_the_given_one_else_a_fallback_within_the_limit` covers missing/empty/whitespace/overlong titles, path fallback, truncation and exact character limits. Retain integration coverage for title-key mapping, fallback on a control character, warnings, filing bodies/transactions/main citations, imported-title notices, model/tier/family/quota/host-fit dispatch, saved-launch and mark races, settled findings, no-change fixes and replayed commits. Scratch fault allowing an overlong supplied title makes the retained lower test fail on its 81-character input; the product file is restored afterward. | 4.54 in one single-thread whole-file sample, 16.55 → 12.01; not an isolated per-test timing | 29 → 28 |

| `end_to_end/no_verdict_retries.rs`: lost-hub review retry | `a_review_that_loses_the_hub_with_empty_text_is_retried_once`, `the_retry_of_a_job_that_lost_the_hub_stops_the_lost_job_first` | `the_retry_stops_the_session_the_lost_job_named` uses the identical setup and now retains both removed tests' retry/probe/stopped-job assertions as well as session identity and cleared may-still-run receipt. Retain distinct no-verdict success/exhaustion, startup/cut shared budget, reviewer kinds and same-head constraint, build exclusion, silent/slow/bounded hub deadlines, double loss, refused/missing session stops, late-verdict refusal, usage accounting and interrupted-stop replay. | No saving established: single-thread sample regressed 11.25 → 16.73 (5.48 slower), despite two fewer full-ticket runs | 21 → 19 |

| `end_to_end/nodes_and_second_review.rs`: configured graph execution and independent review | None | Retain job-producer recording and recovery across node renames; command job/log/form/receipt/slot wiring and text versus binary dirty-content detection; graph-order review dispatch; ruling settlement; third-family selection and fix/verify independence; role/admin approval, dropped-role and author-family exclusions; merge-readback retry/deadline, lock release ordering and failed-park retention; configured models/session and ruled CI-merge check repair. Lower `position::tests::pipeline` tests select steps from events but do not execute configured commands, fill job specs or prove external merge/read and lock-write ordering. Existing receipt and no-conflict variants use tables. Permission, recovery and write-failure cases stay. | 0 | 35 → 35 |

| `end_to_end/placed_check.rs`: imported head placed at check | None | Retain the single conductor entry-point test proving imported worktree head reaches check and review, placement/claim/move ordering and absence of build/fix. Position selection alone cannot prove the imported head is passed to jobs. | 0 | 1 → 1 |
| `end_to_end/placed_reviews.rs`: review placement and concurrent merge safety | None | Retain code versus behaviour entry points, finding/fix/verify continuation, held-merge review execution, placement during merge-check versus refused placement during merge call, explicit second-review placement, stale review result rejection, preservation of open findings and before-reservation order rebuilding. Job and brief assertions distinguish actual reruns from fold-only step selection. Existing second-review and reservation variants use tables; authorization and race coverage stay. | 0 | 10 → 10 |

| `end_to_end/prefer_different.rs`: preferred rather than required independent family | None | Retain same-family reviewer session isolation, unused-family preference versus reuse, a fix leaving the second review standing, and required-check role approval remaining mandatory. These are deliberate opposite outcomes to the default-policy cases in `nodes_and_second_review.rs`, not duplicates. The family-list alternatives already use a table. | 0 | 4 → 4 |
| `end_to_end/publish_first.rs`: legacy pipeline fixture | None | Shared pipeline text only; no test functions. Keep the fixture for tests whose subject is merge repair, adoption or receipt behavior under the earlier order. | 0 | 0 → 0 |

| `end_to_end/quarantine.rs`: unavailable list and stale ticket variants | `a_line_whose_ticket_is_closed_quarantines_nothing` / `a_line_whose_ticket_is_not_found_quarantines_nothing`, and `when_main_cannot_be_read_the_branchs_own_list_quarantines` / `when_main_has_no_list_the_branchs_own_list_quarantines` become two tables | `a_line_whose_ticket_is_closed_or_not_found_quarantines_nothing` and `when_main_cannot_supply_a_list_the_branchs_own_list_quarantines` retain all four cases and original assertions. Retain current-main versus branch/commit and legacy-file reads, filing-off sightings, merge-gate new/self/closed/open ticket checks, main-only edits/deletions, read failure refusal and stale status storage. A list parser alone cannot prove the selected git revision or ticket filing/refusal effects. | 1.66 in one single-thread sample, 7.67 → 6.01; table consolidation retains all case executions | 16 → 14 |

| `end_to_end/receipts.rs`: check-repair failure and ruled retry | `a_check_that_fails_again_after_its_repair_parks` | `a_ruling_on_a_check_that_failed_after_its_repair_starts_a_job_with_the_ruling` executes the identical failure prefix; it now also checks the Check/JobFailed report, exact failed/repaired/parked event sequence, one failure record and two build jobs before continuing with the ruling. Retain distinct receipt invalidation by command/base/host/age, configuration reload, brief/findings wiring, merge grants, repair/adoption races, flake sightings and settlement cases. | 3.40 in one single-thread sample, 28.21 → 24.81; not an established parallel saving | 42 → 41 |

| `end_to_end/red_main.rs`: red-main waits, quota retries and review trust | None | Retain CI versus local-check red-main entry points, pending/new-history/main-check selection, condition-holder release and repair-round accounting; quota job dispatch, refusal versus limit retry, feed/node-list reset selection, bounded attempts, error-output reads and multi-ticket alert updates; trusted-worker authorization, stale-job recovery and post/merge epoch fencing. Lower `review_gate` tests prove shared/exclusive locking and timeout only, not conductor post/merge refusal or re-review effects. Existing actor/family alternatives are tabled; permission, recovery and concurrent store cases remain. | 0 | 34 → 34 |

| `end_to_end/review_first.rs`: reviews precede publishing merged heads | None | Retain clean-main merge keeping both reviews and conflicted-main repair receiving one resolution review before push. The exact recorded order, merge-review job spec, pushed head and final approval distinguish these from position-only tests and from repair completion under the legacy publish-first fixture. | 0 | 2 → 2 |
| `end_to_end/review_notes.rs`: nonblocking notes and deferred PR comments | None | Retain mixed blocking/note routing to fix and verify, repeated-note filtering with and without a new note, deferred posting before an unfinished CI wait and idempotent continuation, and failed-comment retry before `pr.opened`. These test conductor-to-store/comment wiring, not just note deduplication; pending publication and failed publication have different state transitions. | 0 | 5 → 5 |

| `end_to_end/rewritten.rs`: rewritten adoption and rebuilt pushes | None | Retain rewritten-flag refusal versus descendant adoption, remote reset versus local unpushed-work protection, repeated review on the adopted head, sibling versus unrelated remote heads, failed push rollback and recovery at each lost-event/branch-move boundary. These protect saved work and receipt identity across actual git-port/conductor interactions; event folding alone cannot prove reset/push ordering. | 0 | 12 → 12 |
| `end_to_end/ruled_parks.rs`: placed checks and repair rulings | `a_placed_check_tests_the_edits_left_by_a_blocked_repair`; standalone `a_placement_at_check_after_a_stopped_repair_checks_first` folded into table | `placed_checks_take_unsuccessful_repair_work_only_when_dirty` already executes the identical blocked/dirty case and checks the changed checked head; now also checks Check is first. `a_placement_at_check_checks_first_however_the_repair_ended` gains the original stopped/ruled case without losing assertions. Retain saved-work recovery boundaries, stopped-check edit exclusion, placement ordering, stale-job adoption and ruling/brief/evidence dispatch. | No saving: one single-thread module sample regressed 21.03, 26.04 → 47.07, including unchanged nested split tests | 21 → 19 direct tests; 30 → 28 including nested split |

| `end_to_end/saved_work.rs`: reroot saves and unused-save activity | None | Retain job-only restoration versus conductor-only steps, unused/no-save activity without a board post, read failure preserving the ref, and deletion-after-record recovery. These are saved-data/order and restart boundaries, not duplicate formatting checks. | 0 | 6 → 6 |
| `end_to_end/second_review_carry.rs`: carried approval and role alerts | None | Retain byte-identical main-merge carry versus changed diff and non-main commit refusal; normal path and gated workflow alerts; replacement before merge, legacy due-without-alert recovery, ungated replacement and approval settlement. Permission and alert lifecycle wiring remain distinct from diff comparison or store topic primitives. | 0 | 8 → 8 |
| `end_to_end/slot_waits.rs`: transient slot waits and recovery | `repeated_full_slot_timeouts_keep_waiting` / `spacing_slot_timeout_waits_instead_of_parking` become one table | `full_and_spacing_slot_timeouts_keep_waiting` preserves the three full and one spacing attempts and assertions. Retain verify settlement/cause races, mixed findings, step/job-specific timeout matching, recovery of session/worktree, effective-cap/registration/hold changes, count reset and time-bound behavior. Lower store slot operations do not prove conductor dispatch and refusal to park or retry a job. | 3.47-second regression, 24.76 → 28.23; no saving established | 36 → 35 |
| `end_to_end/split.rs`: question-driven and ruled manual splits | None | Retain questions-job estimate and brief wiring, inherited priority/tier/milestone and merge-hold variants, split dependency continuation, parent problem in child briefs, whole/manual-split permissions, moved-line counting and threshold boundary. This file is wired as `end_to_end::ruled_parks::split`, not a top-level split module; its nine tests passed in the ruled-parks comparison. | 0 | 9 → 9 |
| `end_to_end/split_receipts.rs`: split-check receipt wiring | None | Retain successful build+test receipt keyed by both commands and refusal to cache a failed test. Receipt lookup tests cannot prove the conductor writes only a successful combined check or includes both runner command components. | 0 | 2 → 2 |

| `end_to_end/verify_and_close.rs`: verification, lease loss and close recovery | None | Retain current-quote verification retry and brief wiring, build/review/verify lease-loss atomicity, unfinished-job and PR-open recovery, external PR close/merge detection, rate-limit and refused-merge continuations, stale behind-read handling, close-save/stop/delete failure boundaries and branch-identity races. Public issue/PR output must exclude decisions and board text; these secrecy cases remain even where normal close assertions overlap. Existing rate-limit, lost-handle and external-state alternatives already use tables. | 0 | 29 → 29 |
| `end_to_end/world.rs`: shared fake world | None | Harness and race hooks only, no tests. Keep shared helpers; deleting them would change other files' fixtures rather than remove duplicate behavior coverage. | 0 | 0 → 0 |
| `file_size_report_script.rs`: churn report command | None | Retain real git history and script execution for local-main versus origin-main selection and empty time-window ordering. Each has a different expected complete ordering; no faster Rust test executes the shell's git queries and exclusions. | 0 | 3 → 3 |
| `host_zone.rs`: default process zone | None | Retain isolated child-process proof that an inherited TZ is discarded. `card_zone.rs` exercises explicit configuration instead, and an in-process test cannot safely reset global zone state alongside other tests. | 0 | 1 → 1 |
| `install_first_build.rs`: printed first-install shell block | None | Retain successful selected-commit checkout/build/install and the existing failed-pick/checkout table. Commands are stubs, but the documented shell text itself is executed; parser tests cannot prove the fail-closed command ordering. | 0 | 2 → 2 |
| `job_cost.rs`: supervisor usage and picked-model storage | None | Retain real supervisor/process and socket wiring for both harnesses and review/verify job kinds, absent usage versus zero cost, mid-attempt lost usage, token-dependent form/status behavior, and picked-but-unstarted model storage. Harness stream parsers do not prove usage survives the supervisor/result/store path. The direct manually set model case and real-picker case exercise different public inputs, not the same setup. | 0 | 8 → 8 |

The adoption file retains the distinct claim-loss, old-job adoption, ancestry,
reset/fetch race, rollback, restart, imported-branch, note-routing and answer
replacement cases. These exercise the public conductor/adopt interfaces; a
store-only state or formatting test does not establish their ordering.

These retained rows identify layer-specific reasons; unchanged behavior needs
no new fault trial. All first-half inventory files have been reviewed.
The merge-repair row distinguishes the original consolidation's parallel
regression from the newer duplicate deletion's single-thread comparison.

## Checks and scratch trials

- `cargo test --test suite -- build_version:: check_select_script:: --test-threads=1`:
  all 16 tests passed (3 archive-version tests, 13 selector tests), 6.70 seconds.
- `cargo test --test suite end_to_end::adoption_and_notes:: -- --test-threads=1`:
  baseline scratch checkout at the fix job's starting HEAD passed 59 tests in
  25.78 seconds; changed worktree passed 56 in 36.05 seconds. This single pair
  regressed 10.27 seconds and establishes **no wall-time saving** under shared
  host load. No test was serialized by these three deletions.
- Archive scratch crate: unchanged build script and hermetic support, original
  four tests versus three table tests. Two samples: 0.13 → 0.14 seconds and
  0.13 → 0.12 seconds. Both versions passed. Compilation is excluded.
- Scratch fault: omit feeding file contents to `source_hash`; the remaining
  archive-source table fails on `archive`. Separate fault: omit `harness`
  from the source roots; the table fails on `archive-harness`. The inherited
  git-selector child test also fails in both trials. Each faulty run had one
  passing test and two failing tests; both faults stayed in scratch copies.
- Selector scratch faults run without compilation: omit the source scan and
  compare the exact output expected by `a_module_maps_to_its_lib_tests_and_its_test_binary`
  for `yard/src/conductor/drive/checks.rs`; the normal script prints both
  `lib base_branch::` and `lib conductor::`, the fault only the latter. Add
  the source scan to eval selection; the normal script prints only `eval`
  for `yard/eval/measure.py`, the fault also prints `lib base_branch::`,
  violating `gated_parts_follow_their_paths`. The source/test trees are
  read-only links in the scratch repository; only its script is changed.
- `cargo fmt --check` and `git diff --check`: passed after the test edits.
- Two slot attempts expired with exit 75 before selected tests started. A
  subsequent slot ran all of `branch_findings`, `cache_suspect` and
  `check_failures` in a baseline scratch checkout and the changed worktree:
  54 passed in 35.50 seconds before; 50 passed in 33.54 seconds after. The
  combined single-thread saving in this sample is 1.96 seconds; no per-file
  or parallel saving is established.
- Scratch fault: invert the cache-platform filter in `drive/checks.rs`;
  `only_a_failed_linux_test_after_a_local_pass_is_a_suspect` fails on its Linux
  row (zero sightings instead of one). The driver then stopped because its
  lost-check mutation incorrectly expected one matching branch, rather than
  two. The corrected lost-check trial subsequently ran successfully: disabling
  both lost-result retry guards made `a_lost_check_runs_again_with_no_repair`
  fail on its lost row, parking instead of completing. The fault was restored
  in the scratch copy afterward.
- `cargo test --test suite end_to_end::ci_verdict:: -- --test-threads=1`:
  baseline 25 passed in 18.24 seconds; changed 24 passed in 18.14 seconds.
  The duplicate `a_forgiven_failure_is_listed_in_full_in_the_pr_body` is now
  covered by `a_head_failing_only_what_main_fails_now_passes_and_merges`,
  including its full identity and body heading assertions. This sample saved
  0.10 seconds single-threaded, not an established parallel saving.
- Two consecutive CI-wait slot requests expired after 540 seconds each with
  exit 75 before any tests started. The third request succeeded:
  `cargo test --test suite end_to_end::ci_wait:: -- --test-threads=1` passed
  35 baseline tests in 26.70 seconds and 32 changed tests in 24.61 seconds.
- `cargo test --lib conductor::drive::tests::a_park_gets_the_matching_hints_in_config_order_once -- --exact`:
  one test passed. In the scratch checkout, making `environment_hints` match
  case-insensitively made that test fail with an unwanted hint in the returned
  report. The scratch product file was restored afterward. This proves the
  faster retained coverage detects the removed case-sensitive behavior.
  Final repository checks remain due.
- `cargo test --test suite end_to_end::close_and_reruns:: -- --test-threads=1`:
  baseline 36 passed in 24.82 seconds; changed 34 passed in 22.49 seconds.
  The 2.33-second single-thread sample excludes compilation and slot waits.
  One initial slot request expired before tests started.

## Final job-end files

| Behaviour / file | Tests deleted or grouped | Covering test / retention reason | Seconds saved (single-thread sample) | Counts before → after |
| --- | --- | --- | --- | --- |
| `job_end/build_end.rs`: recorded completion survives runner termination | `a_build_that_records_done_and_then_times_out_goes_on` and `a_build_that_records_done_and_is_then_killed_by_the_idle_watchdog_goes_on` grouped | `a_build_that_records_done_goes_on_after_a_timeout_or_idle_kill` preserves both helper inputs and all assertions. Retain actual watchdog/process and saved-work boundaries. | 1.98-second regression, 6.93 → 8.91 |
| `job_end/diagnosis.rs`: answered questions rerun rather than adopt completion | `an_answered_question_build_is_not_adopted_as_done` | `an_answer_runs_the_node_again_or_the_one_then_names` covers the same no-then answer and successful runner output; its table also covers explicit next nodes. Retain git/save permissions, patch/untracked work, blocked-form and brief routing boundaries. The protected question-role table is unchanged. | 31.32-second regression, 28.97 → 60.29 |
| `job_end/fix_end.rs`: verify-reason quotations in fix claims | `a_fix_is_sent_the_verify_s_why_and_an_answer_without_it_is_a_smell` and `a_one_line_claim_quoting_a_wrapped_why_is_no_smell` grouped | `a_fix_receives_the_verify_why_and_detects_missing_but_not_wrapped_quotes` preserves both helper inputs and expected smell decisions. Retain claim/evidence persistence, missing form and repair schema wiring. | 5.07-second regression, 5.73 → 10.80 |
| `job_end/fix_resume.rs`: resume and fresh-session routing | None | Retain nine distinct recorded-session paths: new information and saved work, model/size/harness/cache changes, authored checks and answered questions. Lower session-choice tests cannot prove the recorded lane state and brief supplied to the runner. | 0 | 9 → 9 |
| `job_end/main.rs`: module entry point | None | No tests; wires the job-end modules into the integration executable. | 0 | 0 → 0 |
| `job_end/retries.rs`: no-result versus failed-runner retry rules | `a_build_that_ends_with_status_done_and_no_result_gets_one_more_turn` duplicate; `a_failed_build_that_was_not_cut_is_not_retried` and `a_build_whose_harness_failed_follows_the_failure_rules_not_the_extra_turn` grouped | `a_clean_exit_with_no_form_is_no_result_even_with_status_done_in_its_text` covers the identical successful runner and STATUS DONE text, including retry count and no check dispatch. `a_failed_build_or_harness_without_a_cut_is_not_retried` keeps both failed-runner texts and union of assertions. Retain cut/no-result budget ordering, tool prompt, resume refusal and fresh-session cases. | 6.19-second regression, 14.95 → 21.14 |

## Completed scope and totals

All 80 listed files have a behavior/retention row. Counts are direct `#[test]`
functions in those files, including helper files with zero tests; nested modules
are counted in their own file, not twice. Against the fix job's starting HEAD:

| Scope | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| First-half files reviewed | 80 | 80 | none deferred |
| Test functions | 1,115 | 1,076 | 39 |
| Rust source lines in these files | 47,077 | 46,470 | 607 |

The half-lines aim is not met: most retained cases test conductor/store/job or
code-host wiring, saved-work ordering, recovery, sockets, actual processes or
permissions. The table explains these per file rather than claiming lower-layer
coverage proves those boundaries. No product code or protected tests changed.
Plain duplicates name both removed and covering tests; tables keep their cases.
Removed lower-layer behavior has the scratch-fault evidence above.

The final batched whole-module comparison passed baseline/changed respectively:
`end_to_end::slot_waits::` 36/35; `job_end::build_end::` 6/5;
`job_end::diagnosis::` 23/22; `job_end::fix_end::` 5/4;
`job_end::retries::` 15/13. Every command was
`cargo test --test suite <module> -- --test-threads=1` in one slot.
The protected question-role test passed unchanged as part of diagnosis.
Three slot requests expired before tests started; the next request completed.

Savings are noisy single-thread samples, not a promised overall wall-time
improvement. The last batch regressed despite fewer tests; those negative
samples are reported above, not discarded. The original stopped-repair table
preserves four cases but serializes them; its old parallel comparison (4.77 to
8.59 seconds) is not evidence of a speedup. The controlled single-thread
comparison reported by the prior job was 3.54 to 2.80 seconds for that group.
There is no remaining scope deferred under the 8,000-line partial-work rule.
Final formatting, diff and repository checks are recorded with the job result.
