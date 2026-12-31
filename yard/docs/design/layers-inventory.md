# Inventory: the files and functions of each spread job

Companion to [layers.md](layers.md), section 4. A snapshot at `a911f22ff9c6`,
made by the script below; it is not kept up to date.

For each search, the script reads every non-test Rust file under `yard/src`,
skips lines that start with `//`, and names the last `fn` above each match.
Paths are relative to `yard/src`. Run it from the repo root as
`python3 -I inventory.py '<search>' ['<only paths matching>']`.

```python
import collections, os, re, sys
TEST = re.compile(r'(^|/)(tests?|testing|testdata|store_integration|fake|fixtures)(/|\.rs$)|_tests?\.rs$')
FN = re.compile(r'\s*(?:pub(?:\([^)]*\))? )?(?:const |async |unsafe )*fn (\w+)')
search, only = re.compile(sys.argv[1]), re.compile(sys.argv[2] if len(sys.argv) > 2 else '')
for folder, below, files in os.walk('yard/src'):
    below.sort()
    for path in (os.path.join(folder, f) for f in sorted(files)):
        if not path.endswith('.rs') or TEST.search(path) or not only.search(path):
            continue
        name, found = 'outside a function', collections.Counter()
        for line in open(path):
            if re.match(r'\s*mod \w*tests?\w* \{', line):
                break
            if line.lstrip().startswith('//'):
                continue
            if at := FN.match(line):
                name = at[1]
            found[name] += bool(search.search(line))
        if +found:
            print(path.removeprefix('yard/src/'), dict(+found))
```

What it can get wrong:

- It is a text search. A match outside any function, after one, is put under
  the function before it.
- A few names are tests kept in the same file as the code.
- A search for a function's name finds others of the same name. In B, `holds`
  in the gate, slots, tickets, templates and tool checks, `owned` and `caller`
  in `service/slot.rs`, `admit` in the dispatcher, and `refusal` in pages, the
  worker and the console's role hosts are not permission checks. In E,
  `choose` in the dispatcher and in the two `role_hosts` files picks a machine,
  not a model.
- In C, a key's readers are shown for three ordinary keys, not for all.
- In H, the table of implementations lists type names, not functions, and
  `OrdersChecks` is a test's.

## A. A command, from its words to its rows

**Code that branches on, or takes apart, a CLI command** (35 files).

```text
search: (?<!\w)Command::[A-Z]
```

| File | Function (matching lines when more than one) |
|---|---|
| `cli.rs` | `delegated_refuses_writes`, `reads_only` (34), `run_in`, `run_in_inner` (10), `run_remote` (7), `written` (3), `check_arguments`, `request_with_input` (20), `live_repo` (4), `awaited_trigger` (2), `share_read` (2) |
| `improve.rs` | `refusal` (13) |
| `main.rs` | `main` |
| `standup.rs` | `refusal` (16) |
| `status_note.rs` | `refusal` (4) |
| `cli/activation.rs` | `restored_after` (2) |
| `cli/backup.rs` | `over_a_copy` (4), `run` (5) |
| `cli/board.rs` | `post_command`, `read_command`, `answer_command`, `wait_retrying` (2) |
| `cli/brief_posts.rs` | `check` |
| `cli/credentials.rs` | `credential_helper` |
| `cli/doctor.rs` | `ask_auto_merge`, `yardd_status` |
| `cli/execute.rs` | `execute` (9), `move_out` (2), `execute_store_on` (106) |
| `cli/file.rs` | `upload`, `get` |
| `cli/find.rs` | `ask` |
| `cli/finding.rs` | `finding_command` |
| `cli/gh.rs` | `gh_command` (2) |
| `cli/job_log.rs` | `write_out` |
| `cli/park.rs` | `unpark_command`, `decision_record`, `settle_command`, `check_unpark_flags` |
| `cli/roles.rs` | `by_of` (35) |
| `cli/slot_run.rs` | `run_with_exe_state` (3) |
| `cli/stop.rs` | `settings_command` |
| `cli/park/model.rs` | `unpark_to_model` |
| `cli/slot_run/bound.rs` | `run` |
| `service/authz.rs` | `authorize` (103), `ends_a_job`, `reviewer_may`, `owner_token_may` (30), `edits_a_channel`, `sets_priority` (2), `marks_fixes_main` (2), `sets_host_mark`, `notes_the_lane`, `always_applied` (48) |
| `service/console.rs` | `command` |
| `service/reload.rs` | `command` |
| `service/server.rs` | `respond_as` (4), `release`, `release_token`, `caller`, `admit` (3), `execute` (52) |
| `service/server/checks.rs` | `refuse_reserved` (9), `names_a_path` (87), `adds_for_a_role` (2), `uploads_a_file`, `claimed_name` (42), `wakes_dispatcher` (9) |
| `service/server/client.rs` | `response_limit`, `output_file_responses_are_not_cut_by_the_ordinary_response_limit`, `answered`, `a_test_client_refuses_an_address_that_is_not_its_own` |
| `service/server/commands.rs` | `move_command` (2), `execute_on_store` (5), `run_command`, `pause_command`, `resume_command`, `caps_command`, `job_run` (3), `job_end`, `host_forget`, `restart_workers`, `ticket_show`, `wait_command`, `file_marked`, `waited_job` |
| `service/server/deploy_gate.rs` | `needs_confirmed` (76) |
| `service/server/relay.rs` | `answer_relay` |
| `worker/calls.rs` | `github_token` |
| `worker/link.rs` | `fetch_token_from` |
| `worker/serve.rs` | `ask_rotate` |

**The console's own list of writes** (4 files).

```text
search: \bTarget::[A-Z]
only paths matching: service/console
```

| File | Function (matching lines when more than one) |
|---|---|
| `service/console.rs` | `route` (15), `write` (2) |
| `service/console/get.rs` | `get` (6) |
| `service/console/passkey.rs` | `signed_tier` (44) |
| `service/console/writes.rs` | `of` (44), `run` (43) |

**The wire type** (8 files).

```text
search: \b(struct Request\b|enum Response\b|server::\{?[^;]*\bRequest\b)
```

| File | Function (matching lines when more than one) |
|---|---|
| `cli.rs` | outside a function |
| `update_helper.rs` | outside a function |
| `cli/doctor.rs` | `ask_auto_merge`, `yardd_status` |
| `service/console.rs` | `command` |
| `service/reload.rs` | `reloaded_text` |
| `service/server.rs` | `from_ip`, `fmt` |
| `service/console/http.rs` | outside a function |
| `worker/link.rs` | `ask_yardd` |

## B. Permission and role checks

**Named permission functions, where defined** (36 files).

```text
search: fn (authorize|admit|caller|always_applied|claim_holder|owner_token_may|reviewer_may|ends_a_job|edits_a_channel|sets_priority|marks_fixes_main|sets_host_mark|notes_the_lane|refuse_reserved|claimed_name|adds_for_a_role|uploads_a_file|authorized|holds|holds_settings|owned|one_way|set_decided|decision_needed|refuse_writes|delegated_refuses_writes|may_write_\w+|refuse_receipt|owns_all|lookup_reader|session_reader|journal_reader|signed_tier|passkey_write|refusal)\b
```

| File | Function (matching lines when more than one) |
|---|---|
| `cli.rs` | `delegated_refuses_writes` |
| `improve.rs` | `refusal` |
| `standup.rs` | `refusal` |
| `status_note.rs` | `refusal` |
| `templates.rs` | `holds` |
| `activations/tool_check.rs` | `holds` |
| `cli/backup.rs` | `refuse_writes`, `refusal` |
| `dispatcher/admits.rs` | `admit` |
| `pages/mod.rs` | `refusal` |
| `service/authz.rs` | `authorize`, `claim_holder`, `ends_a_job`, `reviewer_may`, `owner_token_may`, `edits_a_channel`, `sets_priority`, `marks_fixes_main`, `sets_host_mark`, `notes_the_lane`, `always_applied` |
| `service/daemon.rs` | `holds` |
| `service/gate.rs` | `holds` |
| `service/roles_d.rs` | `holds` |
| `service/server.rs` | `caller`, `admit` |
| `service/slot.rs` | `caller`, `owned` |
| `service/console/passkey.rs` | `signed_tier`, `admit` |
| `service/console/role_hosts.rs` | `refusal` |
| `service/console/sessions.rs` | `session_reader` |
| `service/console/settings.rs` | `passkey_write` |
| `service/console/topics/channel.rs` | `holds` |
| `service/gate/slots.rs` | `holds` |
| `service/server/checks.rs` | `refuse_reserved`, `adds_for_a_role`, `uploads_a_file`, `claimed_name` |
| `settings/approval.rs` | `set_decided`, `decision_needed` |
| `settings/limits.rs` | `one_way` |
| `settings/repo.rs` | `refusal`, `owned` |
| `store/entries.rs` | `may_write_entry` |
| `store/files.rs` | `owns_all` |
| `store/journal.rs` | `journal_reader` |
| `store/review_trust.rs` | `may_write_review_record`, `refuse_receipt` |
| `store/role_placements.rs` | `authorized` |
| `store/search.rs` | `lookup_reader` |
| `store/session_read.rs` | `session_reader` |
| `store/settings.rs` | `holds` |
| `store/search/ticket_ids.rs` | `holds` |
| `store/tickets/holds.rs` | `holds` |
| `worker/runner/role.rs` | `refusal` |

**Comparisons with `admin`, the owner or a caller kind** (67 files).

```text
search: [!=]= ?(crate::)?(store::)?(super::)?(OWNER\b|"admin"|"owner")|(OWNER|"admin"|"owner") ?[!=]=|starts_with\("(lane|helper|reviewer|owner)
```

| File | Function (matching lines when more than one) |
|---|---|
| `import.rs` | `settings`, `plan` (2) |
| `improve.rs` | `refusal` (2) |
| `push.rs` | `notice_by_id` (4) |
| `status_note.rs` | `refusal` (2) |
| `brief/owner.rs` | `by_owner` |
| `cli/board.rs` | `post_command` (2), `recipients` (3) |
| `cli/report.rs` | `report_command` |
| `cli/stop.rs` | `stop_jobs` |
| `service/actor.rs` | `of` (3) |
| `service/authz.rs` | `who` |
| `service/server.rs` | `admit` (13) |
| `service/console/activity.rs` | `list` |
| `service/console/refs.rs` | `of` |
| `service/console/topics.rs` | `activity_entries_with`, `place`, `tells_owner` |
| `service/console/tickets/changes.rs` | `hold` |
| `service/console/topics/nav.rs` | `nav` |
| `service/console/topics/nav_legacy.rs` | `legacy_nav` |
| `service/console/topics/needs_you.rs` | `owner_parks` |
| `service/console/topics/search.rs` | `parse` |
| `service/console/topics/show.rs` | `picked_up` |
| `service/console/topics/standup.rs` | `folded`, `line`, `json` |
| `service/server/checks.rs` | `refuse_reserved`, `resume_line` |
| `store/activations.rs` | `start_activation` |
| `store/alerts.rs` | `hand_alert`, `check_alert_close`, `alert_closed` |
| `store/close_note.rs` | `close_with_note`, `close_line` |
| `store/decisions.rs` | `mint_post_decision` |
| `store/entries.rs` | `may_write_entry` |
| `store/files.rs` | `owns_all` |
| `store/host_label.rs` | `host_ask` |
| `store/improve.rs` | `owner_thread_is_to` |
| `store/major.rs` | `check_major`, `record_verdict` |
| `store/merge_holds.rs` | `write_merge_hold` |
| `store/milestones.rs` | `rank_milestone` |
| `store/outside.rs` | `check_outside` (2), `outside_handoff` |
| `store/park_until.rs` | `read_until`, `settle_until` |
| `store/parks.rs` | `park_card` (2) |
| `store/passes.rs` | `pass_post` (2) |
| `store/pickups.rs` | `pick_up_for_wait` |
| `store/posts.rs` | `new`, `needs`, `subscribed_at_post`, `post_activations` |
| `store/reactions.rs` | `react`, `unreact` |
| `store/reloads.rs` | `removed_role` |
| `store/role_names.rs` | `worded_for` (2) |
| `store/sends.rs` | `sendable`, `send_and_activate_on_post` |
| `store/settings.rs` | `holds` |
| `store/stale_parks.rs` | `stale`, `owner_wait` |
| `store/standing.rs` | `direct_by_subscribers` (2), `direct_owed` |
| `store/standup.rs` | `for_owner` (3), `check_standup_close` |
| `store/status_notes.rs` | `status_facts` (2) |
| `store/thread_moves.rs` | `is_owner_ruling` |
| `store/tickets.rs` | `set_priority` (2), `set_fixes_main` |
| `store/typed_answer.rs` | `keep_list`, `by_a_role`, `carded`, `recorded`, `card_still_open` |
| `store/wake_models.rs` | `owners_own` |
| `store/work_edit.rs` | `edit_work` |
| `store/workflow_edits.rs` | `bundle_commit`, `park_commit` |
| `store/works.rs` | `open_work`, `set_hidden`, `place_topic` (2) |
| `store/activations/concerns.rs` | `owner_reply_goes_to`, `reply_pointed` (2) |
| `store/activations/end.rs` | `declare_activation_end` |
| `store/activations/wake.rs` | `activate_on_post_caused` (3) |
| `store/merge_holds/until.rs` | `settle_pending` |
| `store/posts/direct_migration.rs` | `after_the_move` |
| `store/posts/edits.rs` | `edit_post` (2) |
| `store/posts/rows.rs` | `insert_row` (2), `put_card` (2) |
| `store/posts/topics.rs` | `dismiss_waiting`, `check_subscriber`, `resolve_topic_waking`, `check_may_resolve`, `rename_topic` (2), `withdraw_questions`, `withdraw_question`, `question_waiting` |
| `store/posts/unstarted.rs` | `check_fyi`, `check_reaches_someone` (2) |
| `store/posts/write.rs` | `write_post_fyi` (6), `check_lane_note` (2), `answer_rules`, `check_tag` (2), `check_known` |
| `store/shelf/place.rs` | `thread_shelf` |
| `store/stale_parks/backup.rs` | `day_due` |

## C. A setting

**Functions that name one of three ordinary keys (`open_pr_limit`, `split_lines`, `overlap_wait`)** (17 files).

```text
search: open_pr_limit|split_lines|overlap_wait
```

| File | Function (matching lines when more than one) |
|---|---|
| `conductor/settings.rs` | `split_lines` (2), `overlap_wait` (2) |
| `conductor/drive/dispatch.rs` | `too_big` (2) |
| `conductor/drive/overlap.rs` | outside a function, `open_overlap`, `overlap_wait`, `overlap_gate` (2), `overlap_end` |
| `conductor/drive/pick.rs` | `docs` (2) |
| `config/repo.rs` | `matching` (6), `open_pr_limit` (2), `default_overlap_wait_minutes`, `default_split_lines`, `at_least_one_split_line` |
| `config/store_inputs.rs` | `with_forms` (2) |
| `dispatcher/hosts.rs` | `open_prs` |
| `dispatcher/merge_stall.rs` | outside a function |
| `dispatcher/passes.rs` | `merge_wait_stands` |
| `settings/keys.rs` | outside a function (6) |
| `settings/opening.rs` | `split_lines_of` (2), `split_lines` (3), `split_pending`, `end_job_with_form` (2) |
| `settings/view.rs` | `shown` (4) |
| `store/claims.rs` | `merge_waiting_on_overlap` (2) |
| `store/events.rs` | `last_merge_leave` |
| `store/mod.rs` | outside a function, `bare` |
| `store/parks.rs` | outside a function, `with_form_inputs` |
| `store/split.rs` | `split_faults` (4), `held_split_lines` (2), `split_limit` |

**The shared settings path** (16 files).

```text
search: fn (words|kind_words|bound|input|family_rule|console_key|set|dry_run|entry_of|entry_value|parse_value|written|shadowed|loads|asked|refusal|owned|template|toml_name|file_entries|workflows|view|operating|toml_text|shown|one_way|set_decided|decision_needed|merged|built|in_force\w*|read_in_force|of_read|file_limits|at_start\w*|table_of|ignore|set_setting\w*|try_setting|ignore_setting|use_setting|append_setting_event|setting_events|read_live|changes|lookup|naming|with_forms|changed_keys|fixed_changed|settings_write|settings_command)\b
only paths matching: /(config|settings|store/settings|service/console/settings|service/reload|cli/stop)
```

| File | Function (matching lines when more than one) |
|---|---|
| `settings.rs` | `parse_value`, `written`, `entry_of`, `entry_value`, `set`, `dry_run`, `asked`, `loads`, `shadowed` |
| `cli/stop.rs` | `settings_command` |
| `conductor/settings.rs` | `in_force` |
| `config/diff.rs` | `read_live`, `changes`, `lookup`, `naming` |
| `config/live.rs` | `changed_keys` |
| `config/load.rs` | `file_limits` |
| `config/store_inputs.rs` | `with_forms` |
| `service/reload.rs` | `fixed_changed` |
| `service/console/settings.rs` | `settings_write` |
| `settings/approval.rs` | `set_decided`, `decision_needed` |
| `settings/force.rs` | `merged`, `built`, `in_force`, `in_force_shared`, `read_in_force`, `in_force_of`, `of_read`, `file_limits`, `at_start_with_ignored`, `at_start`, `at_start_inner`, `table_of`, `ignore` |
| `settings/keys.rs` | `words`, `kind_words`, `bound`, `input`, `family_rule`, `console_key` |
| `settings/limits.rs` | `one_way` |
| `settings/repo.rs` | `refusal`, `owned`, `template`, `toml_name`, `file_entries`, `workflows` |
| `settings/view.rs` | `view`, `operating`, `toml_text`, `template`, `shown` |
| `store/settings.rs` | `set_setting`, `set_setting_with_chief`, `set_setting_approved`, `try_setting`, `ignore_setting`, `use_setting`, `setting_events`, `append_setting_event` |

## D. Whether yard acts on a repo

**Every reader of the switch** (44 files).

```text
search: access_only
```

| File | Function (matching lines when more than one) |
|---|---|
| `dispatcher.rs` | `sweep_check_batch`, `run_tick` |
| `cli/execute.rs` | `import_command` (2) |
| `cli/tickets.rs` | `ticket_command` (2) |
| `conductor/drive.rs` | `run`, `drive` (7) |
| `conductor/settings.rs` | `access_only` (2) |
| `conductor/drive/conditions.rs` | `track_conditions` |
| `config/repo.rs` | `matching`, `reads_runs` |
| `dispatcher/admits.rs` | `refused` |
| `dispatcher/builds.rs` | `idle_worktree` |
| `dispatcher/ci_ends.rs` | `end_unwaited_ci` |
| `dispatcher/fit.rs` | `end_fit_parks` |
| `dispatcher/fix_first.rs` | `end_evictions`, `fixes_needing_lanes`, `victim` |
| `dispatcher/gone_close.rs` | `close_without_repos` |
| `dispatcher/hand_ci.rs` | `read_hand_prs` |
| `dispatcher/host_label.rs` | `mark_asked` |
| `dispatcher/launch.rs` | `launch` (3) |
| `dispatcher/main_read.rs` | `read_main` (2) |
| `dispatcher/main_waits.rs` | `fire_main_waits` |
| `dispatcher/merge_stall.rs` | `open_histories` |
| `dispatcher/quarantine_read.rs` | `read_quarantine` |
| `dispatcher/release.rs` | `start_releases` (3) |
| `dispatcher/reserve.rs` | `lane_wanted` |
| `dispatcher/run_waits.rs` | `fire_run_waits` |
| `dispatcher/serving.rs` | `serves_none` |
| `dispatcher/shipped.rs` | `look_for_release` |
| `dispatcher/upkeep.rs` | `clear_access_only` (3), `group_failures`, `delete_old_saves`, `sync_issues` |
| `dispatcher/watch.rs` | `refresh_ticket_prs`, `second_review_late` |
| `dispatcher/workflow_alerts.rs` | `close_unlisted_workflows` |
| `service/live_lanes.rs` | `sync_issues` (6) |
| `service/mod.rs` | `pause_reason`, `launch_paused` |
| `service/pass.rs` | `run_pass_reaching` (4), `resume_routed` |
| `service/server.rs` | `peer_closed` |
| `service/console/system.rs` | `system_from_store` |
| `service/gate/gated.rs` | `launch_pause` (5) |
| `service/server/commands.rs` | `execute_on_store` (2) |
| `service/server/status.rs` | `open_pr_status`, `work_status` (2), `status` (6) |
| `settings/opening.rs` | `repo_access_only` (2) |
| `store/alerts.rs` | `raise_alert_on` |
| `store/factory.rs` | `factory` |
| `store/filings.rs` | `ask_triage` |
| `store/stale_parks.rs` | `resolve_why` (2), `stale` |
| `store/tickets.rs` | `red_main`, `red_mains` |
| `store/alerts/current.rs` | `park_alert_current`, `alert_current` (2) |
| `store/stale_parks/backup.rs` | `day_over` (2), `day_due` |

## E. When a role starts

**Callers that queue a start** (23 files).

```text
search: queue_activation\(|activate_on_\w+\(|activate_in_\w+\(|wake_on_post\w*\(|insert_activation\(|start_for_close_note\(
```

| File | Function (matching lines when more than one) |
|---|---|
| `store/activations.rs` | `start_activation` |
| `store/close_note.rs` | `start_for_close_note` (3) |
| `store/commitments.rs` | `fire_on_event`, `fire_on_post_waking`, `fire_and_wake_on_post` (2), `fire_waking` |
| `store/improve.rs` | `queue_due_improve` |
| `store/outside.rs` | `outside_finish` |
| `store/park_until.rs` | `settle_until` |
| `store/park_waits.rs` | `wake_ticket_waits` |
| `store/role_moves.rs` | `abandon_lost` |
| `store/role_sweeps.rs` | `sweep_shared`, `start_waiting_fires`, `start_stop`, `split_part`, `hand_over_part`, `hand_up_members` |
| `store/sends.rs` | `send_and_activate_on_post` (4), `rearm` |
| `store/standup.rs` | `queue_standup_turn` |
| `store/status_notes.rs` | `queue_status_note` |
| `store/tickets.rs` | `insert_ticket` |
| `store/wake_models.rs` | `hand_over_batch` |
| `store/activations/end.rs` | `end_activation` (3) |
| `store/activations/wake.rs` | `queue_activation`, `queue`, `insert_activation`, `activate_on_post` (2), `activate_on_post_caused` (7), `activate_in_standup` (2), `activate_in_park` (2), `wake_on_post` (2), `activate_on_event` (2), `activate_on_new_ticket` (2), `activate_on_fire` (2) |
| `store/alerts/batches.rs` | `immediate_alert`, `sweep_alerts` |
| `store/commitments/reminders.rs` | `sweep_reminders` |
| `store/commitments/shipped.rs` | `release_read_failed` |
| `store/merge_holds/until.rs` | `settle_pending` |
| `store/posts/write.rs` | `yardd_notice` |
| `store/role_sweeps/posts.rs` | `start_waiting_posts` |
| `store/status_notes/prep.rs` | `queue_prep_or_note` |

**Whether a queued start may run now** (8 files).

```text
search: fn (startable_activations_on|may_start|activations_held_on|can_start|holds|target_holds|retried|awaits_kept|runs_on|takes_activation\w*|start|tick|drive)\b
only paths matching: (store/(activations|activation_host|alerts|tool_checks)|/activations)
```

| File | Function (matching lines when more than one) |
|---|---|
| `activations.rs` | `tick` |
| `activations/moves.rs` | `drive` |
| `activations/start.rs` | `start` |
| `activations/tool_check.rs` | `holds`, `target_holds` |
| `store/activation_host.rs` | `activations_held_on` |
| `store/activations.rs` | `startable_activations_on`, `may_start` |
| `store/alerts.rs` | `can_start` |
| `store/activations/end.rs` | `retried`, `awaits_kept`, `runs_on`, `takes_activation` |

**Who a post starts** (1 files).

```text
search: fn (post_concerns|tagged_roles|owner_reply_goes_to|reply_goes_to|keep_gone_to|reply_lead|reply_pointed|waiting_on_owner|post_reach)\b
```

| File | Function (matching lines when more than one) |
|---|---|
| `store/activations/concerns.rs` | `owner_reply_goes_to`, `keep_gone_to`, `reply_goes_to`, `tagged_roles`, `reply_lead`, `reply_pointed`, `waiting_on_owner`, `post_concerns`, `post_reach` |

**Which model a start uses** (8 files).

```text
search: fn (choose|needs_normal|wake_key|thread_entry|run_picks|post_needs_normal_model|forces_normal|part_is_normal|wake_model_list)\b
```

| File | Function (matching lines when more than one) |
|---|---|
| `activations/wake_model.rs` | `choose`, `run_picks`, `needs_normal`, `thread_entry`, `wake_key` |
| `dispatcher/placement_pressure.rs` | `choose` |
| `service/role_hosts.rs` | `choose` |
| `service/console/role_hosts.rs` | `choose` |
| `store/experiment.rs` | `wake_model_list` |
| `store/role_sweeps.rs` | `wake_key`, `part_is_normal` |
| `store/thread_picks.rs` | `run_picks` |
| `store/wake_models.rs` | `post_needs_normal_model`, `forces_normal` |

## F. What a role is told

**Functions that build or fill the text** (9 files).

```text
search: fn (framed\w*|build|build_carrying|restore|park_event|fit|journal|factory|fill|preamble|with_role_names|activation_brief|start_brief|start_text|handed_over|stopped_prompt|unsettled_prompt|resume_prompt\w*|new_on_topic|new_on_park|queue_ticket_sends|deliver_job|step_words)\b
only paths matching: (/brief|/activations|/sends|status_note|standup|improve|store/(sends|brief_facts))
```

| File | Function (matching lines when more than one) |
|---|---|
| `brief.rs` | `framed`, `framed_fixed`, `framed_shared_fixed`, `build`, `build_carrying`, `restore`, `park_event`, `fit`, `journal`, `factory` |
| `briefs.rs` | `fill` (2), `preamble`, `with_role_names` |
| `improve.rs` | `build` |
| `sends.rs` | `queue_ticket_sends`, `deliver_job` |
| `status_note.rs` | `preamble`, `build` |
| `activations/brief.rs` | `activation_brief`, `restore`, `handed_over`, `start_brief`, `start_text` |
| `brief/prompts.rs` | `stopped_prompt`, `unsettled_prompt`, `resume_prompt_shown`, `new_on_topic`, `new_on_park` |
| `store/brief_facts.rs` | `step_words` |
| `store/status_notes/trim.rs` | `fit` |

**Callers of the brief builders** (17 files).

```text
search: \bbrief::\w+|\bbriefs::\w+\(
```

| File | Function (matching lines when more than one) |
|---|---|
| `briefs.rs` | outside a function, `activation_preamble` (2) |
| `improve.rs` | `report_item` |
| `sends.rs` | `as_sent` |
| `standup.rs` | `part`, `adopt_prompt` |
| `status_note.rs` | `build` |
| `activations/brief.rs` | outside a function, `brief_of` (7), `shared_layout` (3), `activation_brief`, `restore`, `handed_over`, `repicked`, `start_brief`, `start_text` |
| `activations/helpers.rs` | `failure` |
| `activations/start.rs` | outside a function, `keep_model_note`, `mark_started`, `note_cheaper`, `moved_thread`, `say_repicked`, `move_up_on_owner_words`, `leave_over_reminders`, `split_part`, `record_decision_revisions`, `start` (11) |
| `activations/wake_model.rs` | outside a function, `run_reason`, `wake_key`, `gives_new_owner_words` (2) |
| `activations/warm.rs` | `send` (4) |
| `cli/activation.rs` | `activation_command` (9) |
| `cli/board.rs` | `read_command` (5) |
| `cli/doctor.rs` | `brief_files` (2) |
| `cli/lessons.rs` | `matched` (2) |
| `cli/park.rs` | `new_decisions` |
| `config/load.rs` | `shared_charter_parts` |
| `ports/job_runner/builtin.rs` | `ending` |

## G. Text rendered for people

**Functions named as words, lines, labels, ages or rendering** (83 files).

```text
search: fn (\w*_words|\w*_line|\w*_label|age|render\w*|park_reason|duration_words)\(
```

| File | Function (matching lines when more than one) |
|---|---|
| `brief.rs` | `event_line` |
| `import.rs` | `render` |
| `improve.rs` | `rendered` |
| `subjects.rs` | `render`, `one_line` |
| `activations/start.rs` | `move_up_on_owner_words` |
| `activations/start_failure.rs` | `last_line` |
| `activations/wake_model.rs` | `gives_new_owner_words` |
| `brief/decisions.rs` | `role_decision_line` |
| `brief/headlines.rs` | `write_line` |
| `brief/owner.rs` | `below_line` |
| `cli/activation.rs` | `call1_line`, `warmup_line`, `cost_line`, `declared_line`, `activation_line` |
| `cli/board.rs` | `session_answer_line`, `post_line`, `open_topic_line` |
| `cli/brief_posts.rs` | `the_check_refuses_a_blank_body_a_long_question_title_and_retired_words` |
| `cli/entry.rs` | `list_line`, `history_line` |
| `cli/file.rs` | `file_line` |
| `cli/journal.rs` | `parse_line` |
| `cli/lessons.rs` | `run_line`, `event_line`, `lesson_line` |
| `cli/roles.rs` | `no_blank_label` |
| `cli/short_help.rs` | `render` |
| `cli/slot_run.rs` | `no_slot_line` |
| `cli/tickets.rs` | `commitment_line`, `hold_line`, `ticket_line`, `event_line` |
| `conductor/describe.rs` | `render` |
| `conductor/drive/checks.rs` | `refusal_line` |
| `conductor/drive/filing.rs` | `path_line` |
| `conductor/drive/forms.rs` | `first_line` |
| `conductor/drive/run_ended.rs` | `run_end_line`, `run_unreadable_line` |
| `config/load.rs` | `path_line` |
| `config/repo.rs` | `check_line` |
| `dispatcher/kinds.rs` | `held_line` |
| `dispatcher/main_fix.rs` | `run_line`, `range_line` |
| `dispatcher/progress.rs` | `timing_line` |
| `ports/git/mod.rs` | `has_line` |
| `ports/git/remote.rs` | `has_line` |
| `ports/git/live/port.rs` | `has_line` |
| `ports/github/for_ticket.rs` | `add_label`, `remove_label` |
| `ports/github/mod.rs` | `add_label`, `remove_label` |
| `ports/github/redact.rs` | `add_label`, `remove_label` |
| `ports/github/live/port.rs` | `add_label`, `remove_label` |
| `ports/job_runner/build_tree.rs` | `error_line` |
| `ports/job_runner/format.rs` | `one_line`, `last_line` |
| `ports/job_runner/mod.rs` | `check_log_line` |
| `push/text.rs` | `cut_words` |
| `service/drops.rs` | `write_line` |
| `service/hold.rs` | `add_label`, `remove_label` |
| `service/mod.rs` | `pause_line`, `repo_pause_line` |
| `service/pass.rs` | `stop_failure_line` |
| `service/console/tickets/words.rs` | `park_words` |
| `service/deploy/rollback.rs` | `age` |
| `service/gate/slots/holds.rs` | `hold_line` |
| `service/server/checks.rs` | `resume_line`, `command_words` |
| `service/server/status.rs` | `worker_line`, `stuck_stop_line`, `age`, `kept_line` |
| `service/workers/register.rs` | `drain_line` |
| `settings/approval.rs` | `new_line` |
| `settings/keys.rs` | `kind_words` |
| `store/activations.rs` | `subject_words` |
| `store/board_search.rs` | `board_words`, `match_line` |
| `store/brief_facts.rs` | `step_words` |
| `store/cards.rs` | `first_line`, `duration_words`, `clock_words`, `when_words`, `key_line`, `tokens_words`, `ended_words` |
| `store/close_note.rs` | `close_line` |
| `store/close_now.rs` | `withdrawn_line` |
| `store/decision_life.rs` | `asked_line`, `covers_line`, `life_line` |
| `store/event_read.rs` | `status_line` |
| `store/fuel.rs` | `reset_words` |
| `store/host_label.rs` | `record_host_label` |
| `store/improve.rs` | `one_line`, `normal_words` |
| `store/journal.rs` | `row_line`, `journal_line` |
| `store/lessons.rs` | `render_always` |
| `store/major.rs` | `verdict_line`, `read_at_line` |
| `store/overrides.rs` | `split_words` |
| `store/posts.rs` | `first_line` |
| `store/render.rs` | `met_line` |
| `store/role_reads.rs` | `activation_machine_words`, `session_machine_words` |
| `store/role_sheet.rs` | `job_words`, `ticket_words`, `post_words`, `sweep_words` |
| `store/standup.rs` | `figure_words`, `standup_line`, `due_line` |
| `store/status_notes.rs` | `status_line`, `one_line` |
| `store/stop_notice.rs` | `next_line` |
| `store/workflow_question.rs` | `reason_line`, `in_words` |
| `store/works.rs` | `check_line` |
| `store/alerts/failing.rs` | `say_line` |
| `store/commitments/time.rs` | `age_words` |
| `store/status_notes/cost.rs` | `render` |
| `store/status_notes/failures.rs` | `reason_line` |
| `store/status_notes/trim.rs` | `drop_line` |

**Reason strings matched by hand** (14 files).

```text
search: "(merge_conflict|ci_failed|pass_failed|host_lost|too_big|round_limit)"
```

| File | Function (matching lines when more than one) |
|---|---|
| `config.rs` | `grouped` |
| `conductor/drive/repair.rs` | `repairs_report` |
| `conductor/drive/steps.rs` | `recover_placed_merge` |
| `config/route_check.rs` | `before` (2) |
| `service/console/topics.rs` | `one` |
| `service/console/topics/nav_legacy.rs` | `a_job_on_an_old_park_is_working` |
| `service/console/topics/show.rs` | `ci_failed` |
| `store/cards.rs` | `stop` |
| `store/decisions.rs` | `unpark_with_ruling_rechecking` |
| `store/parks.rs` | `after_append`, `park_headline` (6) |
| `store/pipeline_stats.rs` | `pipeline_facts` |
| `store/split.rs` | `split_by_hand` |
| `store/stop_notice.rs` | `reason_cause`, `other_cause` (6), `next_line` (6) |
| `store/alerts/current.rs` | `record_park_alert` |

## H. Running a job through a runner

**Implementations of the runner trait** (7 files).

```text
search: impl(<[^>]*>)? (\w+::)*JobRunner for (\w+)
```

| File | Function (matching lines when more than one) |
|---|---|
| `ports/job_runner/placed.rs` | `PlacedRouter` |
| `ports/job_runner/remote.rs` | `ReviewRouter`, `RemoteJobRunner` |
| `ports/job_runner/role.rs` | `RoleJobRunner`, `RoleRouter` |
| `ports/job_runner/live/job_runner.rs` | `LiveJobRunner` |
| `service/pass.rs` | `FreshJobs` |
| `service/reload.rs` | `OrdersChecks` |
| `service/gate/gated.rs` | `Gated` |

**Functions that build a forwarding runner** (9 files).

```text
search: \b(PlacedRouter|RoleJobRunner|RoleRouter|ReviewRouter|RemoteJobRunner|FreshJobs|Gated)\s*(\{|::new)
```

| File | Function (matching lines when more than one) |
|---|---|
| `ports/job_runner/placed.rs` | outside a function (2), `by_key` |
| `ports/job_runner/remote.rs` | `no_lane_token`, `resume_routed`, `refused`, `goes_on` |
| `ports/job_runner/role.rs` | `finished_at`, `runner`, `at` (2) |
| `ports/job_runner/role/resume.rs` | outside a function |
| `service/live_lanes.rs` | `stop_jobs`, `activation_jobs` (2), `send`, `stop_job`, `pick_via`, `pass_on` (4), `review_policy` (2), `jobs` |
| `service/pass.rs` | `run_pass_reaching`, `on_host`, `new`, `waking` |
| `service/reload.rs` | `a_reload_is_seen_by_the_next_alert_and_the_next_check`, `a_job_started_after_a_reload_runs_on_the_new_file_and_never_the_old_one` (2), `a_review_launched_after_a_reload_is_on_the_new_files_review_runner` (2) |
| `service/stop_placed.rs` | `stop_where_placed` |
| `service/workers.rs` | `reserve` |

## I. A ticket's next step

**Callers of the selector, designed in t-3205
([#5056](https://github.com/aakshintala/yard/issues/5056))** (6 files).

```text
search: position::next_step|[^_a-z.]next_step\(
```

| File | Function (matching lines when more than one) |
|---|---|
| `conductor/drive.rs` | `drive` (3) |
| `conductor/drive/checks.rs` | `rerun_pass_parks` |
| `conductor/drive/ci_fix.rs` | `ci_fix_or_park` |
| `conductor/drive/repair.rs` | `repair_merge` |
| `conductor/drive/steps/check.rs` | `rerun_ci_step`, `merge_main_step` (2) |
| `dispatcher/watch.rs` | `next_step` |
