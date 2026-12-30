# Settings audit: what is in use, what might change, what can be fixed

Status: a historical audit of the keys accepted on 2026-12-27 (t-2358).
Since the audit, t-2560 removed the three group 3 keys: ticket titles are fixed at 80 characters, the wake floor at 2 seconds capped at `tick_secs`, and the verification brief at `verify`.
Those keys are now refused as unknown; the tables retain the audit-time counts and references.

436 keys.
Each row of the tables below is one line.

| Group | Meaning | Lines |
|---|---|---|
| 1 | In use: set in our live files (read 2026-12-26) or by `yard set` | 190 |
| 2 | Might change: someone could want another value | 239 |
| 3 | Can be fixed: nobody would choose another value | 3 |
| removing | Being removed elsewhere; not judged | 4 |

## Group 3, by lines removed

Only 3 keys qualify, so all are listed, not ten.
A key stays in group 2 whenever unsure.
The lines listed are those deleted, under `yard/src`; a line that only changes to use the constant is not counted.

| Key | Product lines | Which | Test lines | Which |
|---|---|---|---|---|
| `tickets.title_max` | 22 | `config/sections.rs:360-364`, `:371`, `:379-381`; `config/load.rs:1332-1339`; `conductor/settings.rs:256-260` | 28 | `config/tests/sections.rs:896-919`; `conductor/settings_tests.rs:48`, `:90`, `:155`, `:381` |
| `service.wake_floor_secs` | 7 | `config/console.rs:441-444`, `:560-562` | 4 | `config/tests.rs:509`; `dispatcher/tests/wakes.rs:74`, `:302`, `:479` |
| `pipeline.<name>.<node>.verify_brief` | 2 | `conductor/pipeline_load.rs:532`, `:541` | 0 | none |

## How to read the rows

- A table repeated per host, repo, step, node, role, provider or entry counts once; `<name>`, `<step>`, `<node>` and `[]` stand for any.
- A role's keys are the same in `[roles.<name>]` of `yard.toml` and in `roles.d/<name>.toml`, so they have one row.
  A row under "model entries" also covers the entries of a role's `model`, `wake_models` and `owner_threads`.
- The worker's file has its own rows, written `worker.<key>`.
- "Read by" is relative to `yard/src/` and names one reader.
  Line numbers are those of 2026-12-27.
- Keys the code refuses by name (`[owner] permission_wait_secs` and `permission_open`, a role's `effort`, `[jobs] delegate`) are not accepted and have no row.

## Top level

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `database` | required | cli/doctor.rs:135 | 1 | Set in our live files. |
| `lease_secs` | 7200 | config/load.rs:1345 | 1 | Set in our live files. |
| `merge_lock_lease_secs` | 60 (60 to 600) | conductor/drive/dispatch.rs:404 | 2 | A team whose merges or code host are slow raises it on a day merges outlast the lease; an operating setting. |
| `dispatch_stop_after` | 5 | conductor/drive/dispatch_stop.rs:128 | 2 | An operator on a day jobs keep failing to start; an operating setting. |
| `clones` | required | cli/doctor.rs:136 | 1 | Set in our live files. |
| `worktrees` | required | cli/doctor.rs:137 | 1 | Set in our live files. |

## [github]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `github.api` | GitHub's public API | cli/live.rs:111 | 1 | Set in our live files. |
| `github.agents` | none | cli/live.rs:112 | 2 | A person installing yard, who names the App their agents post as. |
| `github.reviewer` | none | cli/live.rs:113 | 2 | A person installing yard with a separate reviewer App; it strengthens who may approve. |
| `github.issue_poll_secs` | 300 | dispatcher/upkeep.rs:421 | 2 | A repo with a busy issue list or a tight rate limit; load and provider decide it. |
| `github.<app>.app_id` | required | cli/live.rs:106 | 1 | Set in our live files. |
| `github.<app>.key_credential` | none | service/daemon.rs:214 | 1 | Set in our live files. |
| `github.<app>.key_path` | none | ports/github/live/request.rs:81 | 2 | An install without systemd credentials (another operating system) keeps the key in a file. |

## [jobs]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `jobs.state` | required | activations.rs:1329 | 1 | Set in our live files. |
| `jobs.briefs` | required | activations.rs:338 | 1 | Set in our live files. |
| `jobs.check_tmp` | required | cli/live.rs:64 | 1 | Set in our live files. |
| `jobs.check_timeout_secs` | required | config/load.rs:1501 | 1 | Set in our live files. |
| `jobs.check_env` | empty | ports/job_runner/live.rs:868 | 1 | Set in our live files. |
| `jobs.path` | required (load fails when empty) | cli/live.rs:52 | 1 | Set in our live files. |
| `jobs.templates` | the shipped templates | config/load.rs:630 | 2 | A new project with its own ticket or PR templates. |
| `jobs.job_timeout_secs` | 14400 | config/load.rs:1532 | 2 | An operator with a slow model or a long build; a spend limit. |
| `jobs.session_keep_days` | 60 | cli/live.rs:74 | 2 | A host short of disk, or a team that keeps transcripts longer. |
| `jobs.output_max_files` | 40 | service/server/commands.rs:777 | 2 | A repo whose jobs hand back many screenshots; it bounds what a job may upload. |
| `jobs.output_max_mb` | 4 | service/server/commands.rs:778 | 2 | A repo with larger artifacts; an upload limit. |
| `jobs.output_total_mb` | 32 | service/server/commands.rs:779 | 2 | A repo with larger artifacts, or a host short of disk; an upload limit. |
| `jobs.output_keep_days` | 7 | dispatcher/upkeep.rs:290 | 2 | A host short of disk, or a team that reviews output later. |
| `jobs.resume_max_tokens` | 100000 | conductor/drive/pick.rs:377 | 2 | A team with another model or budget; it limits spend on a resumed session. |
| `jobs.role_resume_max_tokens` | 40000 | activations.rs:586 | 2 | A team with another model or budget; it limits spend on a resumed role session. |
| `jobs.idle_secs` | 300 | cli/live.rs:78 | 2 | A provider that is silent for longer while thinking. |
| `jobs.tool_idle_secs` | 1800 | cli/live.rs:79 | 2 | A repo with a build or test that prints nothing for longer. |

## [harness.<name>]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `harness.<name>.program` | required | cli/doctor.rs:495 | 1 | Set in our live files. |
| `harness.<name>.models` | empty | config/hosts.rs:355 | 1 | Set in our live files. |
| `harness.<name>.carries_env` | true | ports/job_runner/builtin.rs:208 | 1 | Set in our live files. |
| `harness.<name>.cache_ttl_minutes` | per harness: claude 60; fiber, muse, grok 30; antigravity and unknown 5 | config/hosts.rs:346 | 2 | A provider with another prompt-cache life, or a new harness. |
| `harness.muse` | - | config/hosts.rs:355 | removing | Being removed. |

## [models] and [roles.<name>] model entries

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `models.diagnose` | required | cli/live.rs:173 | 1 | Changed with `yard set`. |
| `models.build` | required | cli/live.rs:174 | 1 | Changed with `yard set`. |
| `models.fix` | required | cli/live.rs:176 | 1 | Changed with `yard set`. |
| `models.questions` | required | cli/live.rs:175 | 1 | Set in our live files. (`models.<step>`). |
| `models.review` | required | cli/live.rs:177 | 1 | Set in our live files. (`models.<step>`). |
| `models.behaviour` | required | cli/live.rs:178 | 1 | Set in our live files. (`models.<step>`). |
| `models.verify` | required | cli/live.rs:179 | 1 | Set in our live files. (`models.<step>`). |
| `models.<step>.small` | none: one list for all tiers | config/hosts.rs:579 | 2 | A team that spends less on small tickets; a spend control. |
| `models.<step>.normal` | none: one list for all tiers | config/hosts.rs:579 | 2 | A team that spends less on small tickets; a spend control. |
| `models.<step>.deep` | none: one list for all tiers | config/hosts.rs:579 | 2 | A team that spends less on small tickets; a spend control. |
| `models.<step>.[].model` | required | cli/live.rs:173 | 1 | Set in our live files. |
| `models.<step>.[].effort` | none | cli/live.rs:165 | 1 | Set in our live files. |
| `models.<step>.[].family` | none | cli/live.rs:166 | 1 | Set in our live files. |
| `models.<step>.[].provider` | none | cli/live.rs:167 | 1 | Set in our live files. |
| `models.<step>.[].quota_key` | none | cli/live.rs:168 | 2 | A provider that meters one model apart from the rest. |
| `models.<step>.[].display` | the model name | config/hosts.rs:421 | 2 | A new provider whose model id is unreadable on the console; only `review` and `behaviour` entries are read. |
| `models.<step>.[].harness` | chosen by model | cli/live.rs:169 | 2 | A team whose model runs in more than one harness. |
| `models.<step>.[].equal` | false | cli/live.rs:170 | 2 | A team splitting work between providers of the same strength. |
| `models.pool` | empty | settings.rs:610 | 2 | A team that wants `yard set` to reach a model no step lists yet. |
| `models.review_family` | different | conductor/drive/pr.rs:283 | 2 | A person with one provider sets `prefer_different`; it weakens a check. |
| `models.summarise` | - | config/hosts.rs:402 | removing | Being removed. |

## [service]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `service.socket` | required | cli.rs:1207 | 1 | Set in our live files. |
| `service.host` | required | activations.rs:51 | 1 | Set in our live files. |
| `service.own_repo` | none | service/deploy/checks.rs:91 | 1 | Set in our live files. |
| `service.backup_dir` | required | dispatcher/backup.rs:220 | 1 | Set in our live files. |
| `service.backup_push` | empty | dispatcher/backup.rs:110 | 1 | Set in our live files. |
| `service.worker_listen` | none | service/daemon.rs:712 | 1 | Set in our live files. |
| `service.deploy_drain_minutes` | 45 | service/deploy/run.rs:579 | 1 | Set in our live files. |
| `service.socket_group` | none | service/daemon.rs:613 | 1 | Set in our live files. |
| `service.tick_secs` | 30 | dispatcher.rs:470 | 2 | A small host, or a code host with a tight rate limit; load decides it. |
| `service.wake_floor_secs` | 2 | dispatcher.rs:471 | 3 | It only stops a burst of wakes from running ticks back to back; nobody tunes it. A bound that protects the service. About 7 product and 4 test lines go. |
| `service.wait_secs` | 60 | dispatcher/passes.rs:26 | 2 | An operator on a day of repeated pass errors or a slow code host. |
| `service.backup_secs` | 3600 | dispatcher/backup.rs:373 | 2 | A person whose tolerance for lost data, or disk, differs. |
| `service.backup_retry_secs` | 300 | dispatcher/backup.rs:374 | 2 | An operator on a day a backup has failed: a shorter retry to close the gap, or a longer one on a troubled host. |
| `service.backup_keep` | 6 | dispatcher/backup.rs:490 | 2 | A host with more or less disk. |
| `service.backup_push_days` | 7 | service/backup_push.rs:43 | 2 | A team with its own retention rule for copies off the host. |
| `service.backup_push_weeks` | 4 | service/backup_push.rs:44 | 2 | A team with its own retention rule for copies off the host. |
| `service.backup_push_secs` | 1800 | service/backup_push.rs:45 | 2 | A person with large files or a slow uplink. |
| `service.worker_lease_secs` | 7200 | service/workers.rs:313 | 2 | A team with workers on an unreliable network, or one that wants a lost job given up sooner. |
| `service.host_alert_secs` | 3600 | service/hosts.rs:300 | 2 | An operator who wants a silent host told sooner or later; an operating setting. |
| `service.lane_wait_move_secs` | 1800 | dispatcher/moves.rs:44 | 2 | A team with several hosts; 0 turns the move off. An operating setting. |

## [client] and [identity]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `client.token_file` | none | cli/credentials.rs:76 | 2 | A person who runs `yard` from a second machine. |
| `client.url` | none | cli.rs:1225 | 2 | A person who runs `yard` from a second machine. |
| `identity.enforce` | off | service/server.rs:546 | 2 | A team that turns token checks on; a permission. |
| `identity.role_token_days` | 90 | service/tokens.rs:168 | 2 | A team with a rotation rule; a permission. |
| `identity.worker_token_days` | 30 (at least 14) | service/tokens.rs:169 | 2 | A team with a rotation rule; a permission. |

## [console]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `console.listen` | required | service/daemon.rs:727 | 1 | Set in our live files. |
| `console.origin` | none | service/console/passkey.rs:60 | 1 | Set in our live files. |
| `console.rp_id` | none | service/console/passkey.rs:60 | 1 | Set in our live files. |
| `console.app_reports` | none | config/load.rs:318 | 1 | Set in our live files. |
| `console.time_zone` | the host's zone | service/daemon.rs:551 | 1 | Set in our live files. |
| `console.app_ids` | empty | service/console/passkey.rs:91 | 1 | Set in our live files. |
| `console.apns_key_file` | none | push/apns.rs:274 | 1 | Set in our live files. |
| `console.apns_key_id` | none | push/apns.rs:275 | 1 | Set in our live files. |
| `console.apns_team_id` | none | push/apns.rs:276 | 1 | Set in our live files. |
| `console.apns_topic` | none | push/apns.rs:277 | 1 | Set in our live files. |
| `console.stuck_minutes` | 60 (at least 5) | service/console/system.rs:31 | 1 | Changed with `yard set`. |
| `console.session_days` | 7 | service/console/passkey.rs:314 | 2 | A person who wants sign-ins to last longer or shorter; a permission. |
| `console.signed_writes` | false | service/console/passkey.rs:322 | 2 | A person who wants every write signed; strengthens a check. |
| `console.triage` | the config's triage role | config/load.rs:503 | 2 | A new project whose console filings go to another role. |
| `console.yardd_replies_to` | `tickets.unknown_filer` | config/load.rs:311 | 2 | A team with another role layout; an operating setting. |
| `console.workflow_diff_max_lines` | 200 (at least 20) | store/workflow_edits.rs:221 | 2 | A repo with long workflow files; it bounds what the owner reviews on a card. |
| `console.silent_minutes` | 120 (10 to 1440) | service/console/system.rs:201 | 2 | A team with slower models; an operating setting. |
| `console.start_command` | none | service/console/system.rs:397 | 2 | A person installing yard, whose start command differs by operating system. |
| `console.file_max_bytes` | 10000000 | config/load.rs:479 | 2 | A team that attaches videos, or a small disk; an upload limit. |
| `console.files_max_total_bytes` | 5000000000 | config/load.rs:480 | 2 | A host with more or less disk; an upload limit. |
| `console.file_kinds` | all kinds | config/load.rs:481 | 2 | A team that refuses some kinds of upload; a permission. |
| `console.file_script_hosts` | ["cdnjs.cloudflare.com"] | service/console/files.rs:218 | 2 | A team that allows another script host, or none; a permission. |
| `console.push_hosts` | the built-in push services | push.rs:961 | 2 | A person whose browser uses another push service; a permission. |
| `console.push_contact` | none | push.rs:958 | 2 | A person installing yard, who gives their own contact. |
| `console.summary_reserve_tokens` | - | config/console.rs:94 | removing | Being removed. |
| `console.max_summary_tokens_per_day` | - | config/console.rs:98 | removing | Being removed. |

## Small tables

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `tools.repo` | required when `[tools]` is present | service/tools.rs:366 | 2 | A team that keeps its tools in another repo. |
| `tools.notify` | every role | config/load.rs:1356 | 2 | A team that wants fewer roles told of tool changes. |
| `tools.forbid` | empty | service/tools.rs:144 | 2 | A team that bars some tools; a permission. |
| `waits.alert_after_minutes` | 30 | dispatcher/release.rs:248 | 2 | An operator with slower releases; an operating setting. |
| `waits.ci_minutes` | 60 | conductor/drive/conditions.rs:153 | 2 | A repo with slow CI; an operating setting. |
| `owner.once_days` | 7 | store/decision_life.rs:416 | 2 | An owner who answers less often; it sets how long a yes approves. |
| `session_log.keep_days` | 90 | dispatcher/upkeep.rs:213 | 2 | A host short of disk, or a privacy rule. |
| `session_log.remove` | empty | config/load.rs:1056 | 2 | A team with its own secrets to strip from logs; strengthens a check. |
| `session_log.tool_input_max_bytes` | 2000 | session_log.rs:369 | 2 | A team diagnosing commands longer than the limit, such as a here-document. |
| `session_log.tool_result_max_lines` | 20 | session_log.rs:372 | 2 | A team diagnosing a failure whose output is longer than the limit. |
| `store.wait_days` | 90 (1 to 90) | dispatcher/upkeep.rs:354 | 2 | A host short of disk; an operating setting. |
| `store.github_call_days` | 30 | dispatcher/upkeep.rs:362 | 2 | A host short of disk, or a team reading call history longer; an operating setting. |
| `limits.pass_errors` | 3 (1 to 20) | dispatcher/passes.rs:150 | 2 | An operator on a day of passing faults. |
| `limits.no_progress` | 3 (2 to 20) | conductor/position.rs:137 | 2 | An operator with a model that needs more tries; limits spend. |
| `limits.merge_refusals` | 5 (1 to 50) | conductor/position.rs:222 | 2 | A repo whose code host refuses merges for passing reasons. |
| `limits.spend_factor` | 8 (1 to 20) | dispatcher/admits.rs:262 | 2 | A team with another budget; a spend limit. |
| `limits.saved_work_days` | 30 (at least 1) | never read (see the last section) | 2 | A team that keeps unmerged work longer. The rule makes it a setting; the code does not use it yet. |
| `limits.git_timeout_secs` | 600 (30 to 7200) | never read (see the last section) | 2 | A repo large enough, or a link slow enough, that git outlasts ten minutes. The rule makes it a setting; the code does not use it yet. |
| `limits.github_timeout_secs` | 30 (5 to 300) | never read (see the last section) | 2 | A day GitHub is slow, or a distant GitHub server. The rule makes it a setting; the code does not use it yet. |
| `quota.limit_patterns` | empty | config/sections.rs:247 | 2 | A new provider with its own limit message. |
| `quota.backoff_minutes` | 30 | conductor/drive/run_job.rs:716 | 2 | A provider with another limit window. |
| `quota.feed` | none | dispatcher/quota_feed.rs:77 | 1 | Set in our live files. |
| `quota.refresh_secs` | 60 | dispatcher/quota_feed.rs:80 | 2 | A feed that limits how often it is read. |
| `quota.max_age_minutes` | 30 | store/quota.rs:281 | 2 | A feed that updates less often. |
| `quota.providers.<name>.limit_patterns` | empty | config/sections.rs:247 | 1 | Set in our live files. |
| `quota.providers.<name>.min_left` | none | store/quota.rs:267 | 1 | Set in our live files. |
| `parks.stale_hours` | 4 | dispatcher.rs:691 | 1 | Set in our live files. |
| `parks.absent_minutes` | 30 | dispatcher.rs:691 | 1 | Set in our live files. |
| `status.every_hours` | 4 | activations.rs:57 | 2 | A team that wants status less often; a spend control. |
| `tickets.unknown_filer` | required (load fails when empty) | store/activations/end.rs:744 | 1 | Set in our live files. |
| `tickets.title_max` | 80 (at least 2) | cli/tickets.rs:133 | 3 | It is the title length yard's own ticket format asks for (descriptions.md, section 7); a longer imported title is kept. About 22 product and 28 test lines go. |
| `questions.design` | the built-in routing | store/parks/routing.rs:184 | 2 | A new project with other roles to ask. |
| `questions.process` | the built-in routing | store/parks/routing.rs:184 | 2 | A new project with other roles to ask. |
| `questions.tools` | the built-in routing | store/parks/routing.rs:184 | 2 | A new project with other roles to ask. |

## [alerts]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `alerts.host` | none | service/hosts.rs:361 | 1 | Set in our live files. |
| `alerts.github_repo` | none | store/alerts.rs:73 | 1 | Set in our live files. |
| `alerts.ci_queued` | none | store/alerts.rs:74 | 1 | Set in our live files. |
| `alerts.token_cap` | none | store/alerts.rs:75 | 1 | Set in our live files. |
| `alerts.activation_failed` | none | store/alerts.rs:76 | 1 | Set in our live files. |
| `alerts.quota` | none | config/routes.rs:272 | 1 | Set in our live files. |
| `alerts.yardd` | none | config/routes.rs:262 | 1 | Set in our live files. |
| `alerts.github` | none | dispatcher.rs:574 | 1 | Set in our live files. |
| `alerts.idle` | none | store/conditions.rs:988 | 1 | Set in our live files. |
| `alerts.main` | none | config/routes.rs:264 | 2 | Set earlier this month and since removed; a team names the role told of it. |
| `alerts.release` | none | config/routes.rs:265 | 2 | Set earlier this month and since removed; a team names the role told of it. |
| `alerts.ci` | none | config/routes.rs:263 | 2 | Set earlier this month and since removed; a team names the role told of it. |
| `alerts.check_outside_main` | none | store/failure_groups.rs:271 | 2 | Set earlier this month and since removed; a team names the role told of it. |
| `alerts.stall` | none | dispatcher/watch.rs:693 | 2 | Set earlier this month and since removed; a team names the role told of it. |
| `alerts.churn` | none | dispatcher/watch.rs:652 | 2 | Set earlier this month and since removed; a team names the role told of it. |
| `alerts.workflow_failed` | none | dispatcher/workflow_alerts.rs:46 | 2 | A repo with scheduled workflows to watch. |
| `alerts.fit` | none | dispatcher/fit.rs:196 | 2 | A team that wants a role told when work fits no host. |
| `alerts.owner_after_minutes` | 60 | dispatcher.rs:684 | 2 | An owner who answers at another pace; an operating setting. |
| `alerts.present_minutes` | 20 | store/alerts/presence.rs:14 | 2 | An owner with other habits at the console; an operating setting. |

## [hosts.<name>]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `hosts.<name>.lanes` | required | dispatcher/admits.rs:172 | 1 | Set in our live files. |
| `hosts.<name>.builds` | required | dispatcher/hosts.rs:17 | 1 | Set in our live files. |
| `hosts.<name>.jobs` | the lane cap | dispatcher/hosts.rs:93 | 1 | Set in our live files. |
| `hosts.<name>.worker_token` | none | service/daemon.rs:749 | 1 | Set in our live files. |
| `hosts.<name>.ci_released` | half the lane cap | config/hosts.rs:106 | 1 | Set in our live files. |
| `hosts.<name>.reserve` | none | dispatcher/reserve.rs:20 | 2 | A team that holds lanes for one kind of work. |
| `hosts.<name>.disks` | none | cli/doctor.rs:255 | 2 | A host with a second disk to watch. |
| `hosts.<name>.disks.[].path` | required in an entry | gauges.rs:33 | 2 | A host with a second disk to watch. |
| `hosts.<name>.disks.[].min_free_gb` | required in an entry | gauges.rs:33 | 2 | A host with a second disk to watch. |
| `hosts.<name>.min_avail_mem_pct` | 10 | gauges.rs:195 | 2 | A host of another size, or a day it is overloaded. |
| `hosts.<name>.max_mem_pressure` | none | gauges.rs:203 | 2 | A host of another size, or a day it is overloaded. |
| `hosts.<name>.max_cpu_pressure` | none | gauges.rs:212 | 2 | A host of another size, or a day it is overloaded. |
| `hosts.<name>.build_threads` | the build's own choice | ports/job_runner/live.rs:1151 | 2 | A host with another core count. |
| `hosts.<name>.clear_below_gb` | 30 | gauges.rs:162 | 2 | A host with a smaller or larger disk. |
| `hosts.<name>.send_mid_run` | true | ports/job_runner/remote.rs:1526 | 2 | A host whose harness cannot take a message while it runs. |
| `hosts.<name>.test_threads` | 4 | cli/live.rs:93 | 2 | A host with another core count. |
| `hosts.<name>.test_slots` | 0 | dispatcher/hosts.rs:125 | 2 | A host where tests run beside builds. |
| `hosts.<name>.test_slot_threads` | none | dispatcher/hosts.rs:125 | 2 | A host where tests run beside builds. |

## [roles] (keys beside the role tables)

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `roles.standup_chair` | the only role, else required | store/standup.rs:455 | 1 | Set in our live files. |
| `roles.authority` | none (required while a role activates) | config/load.rs:1005 | 1 | Set in our live files. |
| `roles.auto_mode_rules` | none (required while a role activates) | config/auto_mode.rs:23 | 1 | Set in our live files. |
| `roles.authority_max_bytes` | 6000 | config/load.rs:1018 | 2 | A team with a longer authority file; a cost per brief. |
| `roles.standup_wait_minutes` | 30 | store/standup.rs:978 | 2 | A team whose roles answer more slowly. |
| `roles.sweep_minutes` | 0 (no shared sweep) | store/role_sweeps.rs:103 | 2 | A team that batches role wakes; a spend control. |
| `roles.sweep_max_members` | 10 | store/role_sweeps.rs:140 | 2 | A team with more roles; a spend control. |

## A role: [roles.<name>] in yard.toml and roles.d/<name>.toml

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `roles.<name>.activations` | true | activations/helpers.rs:58 | 1 | Set in our live files. |
| `roles.<name>.charter` | none | activations.rs:417 | 1 | Set in our live files. |
| `roles.<name>.chief` | false | dispatcher.rs:562 | 1 | Set in our live files. |
| `roles.<name>.max_tokens_per_day` | none | activations/helpers.rs:129 | 1 | Set in our live files. |
| `roles.<name>.may` | empty | config/load.rs:586 | 1 | Set in our live files. |
| `roles.<name>.model` | none | config/load.rs:368 | 1 | Set in our live files. |
| `roles.<name>.parks` | empty | config/load.rs:264 | 1 | Set in our live files. |
| `roles.<name>.prompt_cache` | unset (1h) | activations.rs:1141 | 1 | Set in our live files. |
| `roles.<name>.ratifier` | the chief | config/routes.rs:337 | 1 | Set in our live files. |
| `roles.<name>.tools` | the harness's own | activations.rs:1351 | 1 | Set in our live files. |
| `roles.<name>.wake_on` | empty | store/activations/wake.rs:491 | 1 | Set in our live files. |
| `roles.<name>.wake_models.alert` | `model` | activations/wake_model.rs:187 | 1 | Set in our live files. |
| `roles.<name>.wake_models.post` | `model` | activations/wake_model.rs:187 | 1 | Set in our live files. |
| `roles.<name>.wake_models.reminder` | `model` | activations/wake_model.rs:187 | 1 | Set in our live files. |
| `roles.<name>.wake_models.status` | `model` | activations/wake_model.rs:187 | 1 | Set in our live files. |
| `roles.<name>.may_not` | empty | config/load.rs:587 | 2 | A team that takes a shared grant from a role; a permission. |
| `roles.<name>.wake_models.wake_on` | `model` | activations/wake_model.rs:187 | 2 | A team that picks a stronger or cheaper model for that wake. |
| `roles.<name>.wake_models.park.<reason>` | `model` | activations/wake_model.rs:187 | 2 | A team that picks a stronger or cheaper model for that wake. |
| `roles.<name>.wake_cache.reminder` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.wake_cache.alert` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.wake_cache.status` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.wake_cache.post` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.wake_cache.topic` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.wake_cache.wake_on` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.wake_cache.park.<reason>` | `prompt_cache` | activations.rs:867 | 2 | A team tuning cache cost by how often that wake comes. |
| `roles.<name>.owner_threads.start` | none (`start` required in the table) | activations/wake_model.rs:156 | 2 | Reserved for owner threads; a team sets the model and cost when they ship. |
| `roles.<name>.owner_threads.haiku` | none (`start` required in the table) | activations/wake_model.rs:156 | 2 | Reserved for owner threads; a team sets the model and cost when they ship. |
| `roles.<name>.owner_threads.sonnet` | none (`start` required in the table) | activations/wake_model.rs:156 | 2 | Reserved for owner threads; a team sets the model and cost when they ship. |
| `roles.<name>.charter_max_bytes` | 12000 | brief.rs:549 | 2 | A role with a longer charter; a cost per brief. |
| `roles.<name>.commitments_cap` | 45 | cli/tickets.rs:28 | 2 | A role that carries more work, such as a chief on a new project. |
| `roles.<name>.lessons_always_max_bytes` | 8000 | brief/lessons.rs:23 | 2 | A team trading brief cost for more lessons. |
| `roles.<name>.lessons_matched_max_bytes` | 8000 | brief/lessons.rs:213 | 2 | A team trading brief cost for more lessons. |
| `roles.<name>.commitments_max_bytes` | 8000 | brief/lessons.rs:175 | 2 | A role with many commitments; a cost per brief. |
| `roles.<name>.subject_max_bytes` | 26000 | brief.rs:709 | 2 | A project with long tickets; a cost per brief. |
| `roles.<name>.decisions_max_bytes` | 6000 | brief/decisions.rs:396 | 2 | A project with many decisions; a cost per brief. |
| `roles.<name>.headlines_max_bytes` | 3000 | brief.rs:610 | 2 | A role with many sessions; a cost per brief. |
| `roles.<name>.journal_max_bytes` | 4000 | brief.rs:1442 | 2 | A team trading brief cost for memory. |
| `roles.<name>.journal_session_max_bytes` | 2000 | brief.rs:1461 | 2 | A team trading brief cost for memory. |
| `roles.<name>.factory_max_bytes` | 4000 | brief.rs:1518 | 2 | A team with more repos or hosts; a cost per brief. |
| `roles.<name>.brief_max_bytes` | 98304 | config/role.rs:528 | 2 | Whoever raises a part budget past the sum; a spend cap. |
| `roles.<name>.max_parallel` | 2 | store/activations.rs:609 | 2 | A team with another budget; a spend limit. |
| `roles.<name>.activation_max_minutes` | 30 | activations.rs:125 | 2 | A role with longer work, or a slow model; a spend limit. |
| `roles.<name>.improve_every_hours` | 24 | store/improve.rs:108 | 2 | A team that runs self-improvement less often or not at all. |
| `roles.<name>.improve_brief_max_bytes` | 147456 | config/role.rs:542 | 2 | Whoever raises an input budget past the sum; a spend cap. |
| `roles.<name>.compact_window_tokens` | 150000 (at least 100000) | activations.rs:1348 | 2 | A model with another context size; a cost. |
| `roles.<name>.command_output_max_chars` | unset | activations.rs:1349 | 2 | A role that reads long command output; a cost. |
| `roles.<name>.compaction_hooks` | true | activations.rs:1332 | 2 | A harness without compaction hooks. |
| `roles.<name>.restore_posts_max_bytes` | 12000 | brief.rs:754 | 2 | A team trading restore cost for context. |
| `roles.<name>.account` | none | activations.rs:1282 | 2 | An install that separates role accounts; a permission. |
| `roles.<name>.runner` | /run/<account>/runner.sock | config/role.rs:438 | 2 | Another operating system or layout. |
| `roles.<name>.attach_stale_secs` | 900 | store/activations/attach.rs:30 | 2 | An operator whose attached session can go silent for more than 15 minutes, to keep it from being detached. |

## [repos.<name>]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `repos.<name>.base_branch` | required | base_branch.rs:17 | 1 | Set in our live files. |
| `repos.<name>.alert_workflows.[].jobs` | empty | dispatcher/workflow_alerts.rs:28 | 1 | Set in our live files. |
| `repos.<name>.alert_workflows.[].workflow` | required in an entry | dispatcher/workflow_alerts.rs:24 | 1 | Set in our live files. |
| `repos.<name>.role` | required | cli/entry.rs:121 | 1 | Set in our live files. |
| `repos.<name>.briefs` | none | cli/live.rs:54 | 1 | Set in our live files. |
| `repos.<name>.cache_max_gb` | none | cli/live.rs:69 | 1 | Set in our live files. |
| `repos.<name>.check` | empty | cli/doctor.rs:328 | 1 | Set in our live files. |
| `repos.<name>.check_tests` | none | cli/live.rs:62 | 1 | Set in our live files. |
| `repos.<name>.check_timeout_secs` | `jobs.check_timeout_secs` | config/load.rs:1515 | 1 | Set in our live files. |
| `repos.<name>.ci_labels` | empty | import.rs:204 | 1 | Set in our live files. |
| `repos.<name>.ci_test_jobs.[].artifact` | required in an entry | conductor/drive/ci_excepted.rs:137 | 1 | Set in our live files. |
| `repos.<name>.ci_test_jobs.[].job` | required in an entry | conductor/drive/ci_excepted.rs:109 | 1 | Set in our live files. |
| `repos.<name>.ci_verdict` | none | conductor/drive/ci_ended.rs:248 | 1 | Set in our live files. |
| `repos.<name>.deep_paths` | empty | conductor/drive/pr.rs:386 | 1 | Set in our live files. |
| `repos.<name>.docs.always` | empty | conductor/drive/pick.rs:653 | 1 | Set in our live files. |
| `repos.<name>.docs.by_label` | empty | conductor/drive/pick.rs:653 | 1 | Set in our live files. |
| `repos.<name>.docs.by_path` | empty | conductor/drive/pick.rs:648 | 1 | Set in our live files. |
| `repos.<name>.docs.by_step.build` | empty | conductor/drive/pick.rs:653 | 1 | Set in our live files. |
| `repos.<name>.docs.by_step.fix` | empty | conductor/drive/pick.rs:653 | 1 | Set in our live files. |
| `repos.<name>.docs.by_step.review` | empty | conductor/drive/pick.rs:653 | 1 | Set in our live files. |
| `repos.<name>.docs.rule` | none | conductor/drive/pick.rs:665 | 1 | Set in our live files. |
| `repos.<name>.environment_hints.[].hint` | required in an entry | conductor/drive/conditions.rs:583 | 1 | Set in our live files. |
| `repos.<name>.environment_hints.[].pattern` | required in an entry | conductor/drive/conditions.rs:583 | 1 | Set in our live files. |
| `repos.<name>.export.state.blocked` | none | export.rs:217 | 1 | Set in our live files. |
| `repos.<name>.export.state.parked` | none | export.rs:217 | 1 | Set in our live files. |
| `repos.<name>.export.state.ready` | none | export.rs:217 | 1 | Set in our live files. |
| `repos.<name>.failed_test_pattern` | none | cli/live.rs:67 | 1 | Set in our live files. |
| `repos.<name>.fix_first_pattern` | none | conductor/drive/ci_repeat.rs:142 | 1 | Set in our live files. |
| `repos.<name>.flake` | pass_on_rerun | conductor/drive/checks.rs:247 | 1 | Set in our live files. |
| `repos.<name>.format` | none | cli/live.rs:63 | 1 | Set in our live files. |
| `repos.<name>.generated.[].paths` | required in an entry | conductor/drive/generated.rs:20 | 1 | Set in our live files. |
| `repos.<name>.generated.[].regenerate` | required in an entry | conductor/drive/generated.rs:20 | 1 | Set in our live files. |
| `repos.<name>.host_checks.[].after` | none; nonblank when set | conductor/drive/host_checks.rs | 1 | Wait for the named CI check at wait_ci; merge still requires the host check. |
| `repos.<name>.host_checks.[].command` | required in an entry | conductor/drive/host_checks.rs:88 | 1 | Set in our live files. |
| `repos.<name>.host_checks.[].host` | required in an entry | conductor/drive/host_checks.rs:88 | 1 | Set in our live files. |
| `repos.<name>.host_checks.[].name` | required in an entry | conductor/drive/host_checks.rs:88 | 1 | Set in our live files. |
| `repos.<name>.host_checks.[].paths` | required in an entry | conductor/drive/host_checks.rs:88 | 1 | Set in our live files. |
| `repos.<name>.host_for_label` | none | dispatcher/kinds.rs:98 | 1 | Set in our live files. |
| `repos.<name>.import.blockers.[].pattern` | required in an entry | import.rs:251 | 1 | Set in our live files. |
| `repos.<name>.import.blockers.[].then.hold` | none | import.rs:228 | 1 | Set in our live files. |
| `repos.<name>.import.blockers.[].then.park` | none | import.rs:228 | 1 | Set in our live files. |
| `repos.<name>.import.default_kind` | task | import.rs:455 | 1 | Set in our live files. |
| `repos.<name>.import.diagnose_first.[].title_prefix` | empty | import.rs:509 | 1 | Set in our live files. |
| `repos.<name>.import.fixes_main_labels` | empty | import.rs:582 | 1 | Set in our live files. |
| `repos.<name>.import.kind` | empty | import.rs:447 | 1 | Set in our live files. |
| `repos.<name>.import.plan_pattern` | none | import.rs:245 | 1 | Set in our live files. |
| `repos.<name>.import.ruling_pattern` | none | import.rs:244 | 1 | Set in our live files. |
| `repos.<name>.import.scheduler` | none | config/load.rs:528 | 1 | Set in our live files. |
| `repos.<name>.import.skip_labels` | empty | import.rs:679 | 1 | Set in our live files. |
| `repos.<name>.import.state` | empty | import.rs:743 | 1 | Set in our live files. |
| `repos.<name>.import.triage` | the repo's `role` | import.rs:213 | 1 | Set in our live files. |
| `repos.<name>.labels` | empty | import.rs:917 | 1 | Set in our live files. |
| `repos.<name>.mac_checks` | empty | conductor/drive/mac_only.rs:37 | 1 | Set in our live files. |
| `repos.<name>.main_checks` | empty | conductor/drive/main_green.rs:81 | 1 | Set in our live files. |
| `repos.<name>.merge_check` | none | conductor/drive/dispatch.rs:344 | 1 | Set in our live files. |
| `repos.<name>.migrations.dir` | required in the table | ports/git/live/port.rs:525 | 1 | Set in our live files. |
| `repos.<name>.migrations.version` | required in the table | ports/git/live/port.rs:549 | 1 | Set in our live files. |
| `repos.<name>.milestones` | none | cli/roles.rs:192 | 1 | Set in our live files. |
| `repos.<name>.only_label` | none | export.rs:674 | 1 | Set in our live files. |
| `repos.<name>.passed_test_pattern` | none | cli/live.rs:68 | 1 | Set in our live files. |
| `repos.<name>.pipeline` | `default`; one name or one per ticket kind | conductor/pipeline_load.rs:232 | 1 | Set in our live files. |
| `repos.<name>.pull_requests.draft` | false | conductor/drive/ci_ended.rs:135 | 1 | Set in our live files. |
| `repos.<name>.red_main_holds_merges` | true | service/pass.rs:103 | 1 | Set in our live files. |
| `repos.<name>.required_checks` | empty | conductor/drive/ci_ended.rs:30 | 1 | Set in our live files. |
| `repos.<name>.second_review.check_paths` | empty | conductor/drive/pr.rs:168 | 1 | Set in our live files. |
| `repos.<name>.second_review.paths` | empty | config/repo.rs:1423 | 1 | Set in our live files. |
| `repos.<name>.second_review.role` | required in the table | service/authz.rs:943 | 1 | Set in our live files. |
| `repos.<name>.team_logins` | empty | sync.rs:740 | 1 | Set in our live files. |
| `repos.<name>.test_report` | none | cli/live.rs:72 | 1 | Set in our live files. |
| `repos.<name>.share_milestones` | none | dispatcher/share.rs:122 | 1 | Changed with `yard set`. |
| `repos.<name>.share_percent` | 0 | dispatcher/share.rs:125 | 1 | Changed with `yard set`. |
| `repos.<name>.check_build` | none | config/repo.rs:1285 | 2 | A new project that splits its check into build and test. |
| `repos.<name>.check_test` | none | config/repo.rs:1286 | 2 | A new project that splits its check into build and test. |
| `repos.<name>.base_timeout_secs` | none | config/load.rs:1520 | 2 | A repo whose check on the base branch is slower. |
| `repos.<name>.check_env` | `jobs.check_env` | ports/job_runner/live.rs:868 | 2 | A repo in another language that needs other variables. |
| `repos.<name>.local_fix_first_pattern` | none | conductor/drive/checks.rs:36 | 2 | A repo whose local check prints its first failure another way. |
| `repos.<name>.merge_method` | squash | conductor/drive/pr.rs:565 | 2 | A repo that requires merge commits. |
| `repos.<name>.running_test_pattern` | none | cli/live.rs:71 | 2 | A repo with another test runner. |
| `repos.<name>.ci_start_minutes` | 15 | config/repo.rs:1338 | 2 | A repo whose CI queues longer; an operating setting. |
| `repos.<name>.merge_full_review_lines` | 30 | config/repo.rs:1432 | 2 | A repo that wants more or fewer full reviews after a merge; a check. |
| `repos.<name>.merge_uncounted` | empty | config/repo.rs:1433 | 2 | A repo with files a review need not count; weakens a check. |
| `repos.<name>.merge_always_full` | empty | config/repo.rs:1434 | 2 | A repo with paths that always need review; strengthens a check. |
| `repos.<name>.split_lines` | 800 | conductor/drive/dispatch.rs:618 | 2 | A repo with another file-size habit. |
| `repos.<name>.sighting_logins` | empty | sync.rs:298 | 2 | A repo where a bot reports repeat sightings. |
| `repos.<name>.quiet_close.days` | required in the table | sync.rs:237 | 2 | A project that closes quiet bugs. |
| `repos.<name>.quiet_close.base_runs` | 0 | sync.rs:230 | 2 | A project that wants green base runs before closing; a check. |
| `repos.<name>.import.low_labels` | empty | import.rs:581 | 2 | A new project whose issues mark low priority. |
| `repos.<name>.import.unmapped_blocker` | none | import.rs:215 | 2 | A new project whose blockers match no pattern. |
| `repos.<name>.import.blockers.[].then.gate` | none | import.rs:228 | 2 | A new project whose blocker is a gate. |
| `repos.<name>.import.blocked_marker` | `(?i)\bblock(s\|ed\|er\|ing)?\b` | import.rs:243 | 2 | A new project whose issues say blocked another way or in another language. |
| `repos.<name>.release_hold.workflow` | required in the table | dispatcher/release.rs:172 | 2 | A repo with a release workflow that holds merges. |
| `repos.<name>.release_hold.events` | ["schedule", "workflow_dispatch"] | dispatcher/release.rs:57 | 2 | A repo whose release starts another way. |
| `repos.<name>.release_hold.jobs` | empty | dispatcher/release.rs:58 | 2 | A repo that holds on some jobs only. |
| `repos.<name>.alert_workflows.[].events` | ["schedule", "workflow_dispatch"] | dispatcher/workflow_alerts.rs:27 | 2 | A repo whose watched workflow starts another way, such as on push. |
| `repos.<name>.report.owner` | required in the table | cli/report.rs:68 | 2 | A project with a standing report. |
| `repos.<name>.report.title` | required in the table | cli/report.rs:75 | 2 | A project with a standing report. |
| `repos.<name>.file_flake_tickets` | true | conductor/drive/checks.rs:192 | 2 | A repo that does not want flake tickets; weakens a check. |
| `repos.<name>.merge_skip_repeat` | false | conductor/drive/merging.rs | 2 | A repo whose repeat reviews after conflict repairs find nothing; loosens a check. |
| `repos.<name>.failure_group_hours` | 24 | dispatcher/upkeep.rs:28 | 2 | A repo whose failures recur at another pace; an operating setting. |
| `repos.<name>.ci_test_jobs.[].parts` | none | config/repo.rs:1344 | 2 | A repo that splits a test job into parts. |
| `repos.<name>.rerun_failed_checks` | true | conductor/drive/steps/check.rs:443 | 2 | A repo where reruns cost too much; a check. |
| `repos.<name>.pull_requests.labels` | empty | conductor/drive/dispatch.rs:266 | 2 | Set earlier this month and since removed; a repo labels its PRs. |
| `repos.<name>.pull_requests.draft_checks` | none | conductor/drive/ci_ended.rs:134 | 2 | Set earlier this month and since removed; a check. |
| `repos.<name>.close_issue` | always | conductor/drive/close.rs:116 | 2 | A new project that keeps issues open until a person closes them. |
| `repos.<name>.lanes` | none | dispatcher/admits.rs:212 | 2 | Set earlier this month and since removed; a team caps one repo. |
| `repos.<name>.builds` | none | service/gate.rs:213 | 2 | A repo whose builds are heavy. |
| `repos.<name>.build_mem_gb` | 0 | service/gate.rs:215 | 2 | A repo with heavy builds on a small host. |
| `repos.<name>.build_free_gb` | 0 | service/gate.rs:217 | 2 | A repo with large build output. |
| `repos.<name>.test_mem_gb` | 0 | service/gate.rs:219 | 2 | A repo with heavy tests. |
| `repos.<name>.test_free_gb` | 0 | service/gate.rs:221 | 2 | A repo with tests that write much. |
| `repos.<name>.receipt_days` | 3 | conductor/drive/checks.rs:425 | 2 | A repo that trusts an old check result longer or shorter; a check. |
| `repos.<name>.overlap_wait_minutes` | 240 | conductor/settings.rs:297 | 2 | A repo with many overlapping tickets; an operating setting. |
| `repos.<name>.ticket_template` | the shipped one | config/load.rs:635 | 2 | A new project with its own ticket form. |
| `repos.<name>.pr_template` | the shipped one | conductor/drive/pr.rs:527 | 2 | A new project with its own PR form. |
| `repos.<name>.pr_title` | yard's default | conductor/drive/dispatch.rs:263 | 2 | A repo with another title convention; an operating setting. |
| `repos.<name>.commit_message` | yard's default | conductor/drive/pr.rs:555 | 2 | A repo with another commit convention; an operating setting. |
| `repos.<name>.job_build_dir` | slot | cli/live.rs:70 | 2 | A repo whose build tool cannot move its output. |
| `repos.<name>.park_clean` | none | dispatcher/builds.rs:184 | 2 | A repo with its own cleanup command for idle worktrees. |
| `repos.<name>.park_clean_after` | 24h | dispatcher/builds.rs:186 | 2 | A host short of disk; it decides when files are deleted. |
| `repos.<name>.fix_cancel_after_secs` | 60 | config/repo.rs:441 | 2 | A repo whose CI is cheap or dear to cancel; an operating setting. |
| `repos.<name>.fix_cancel_max_fraction` | 0.5 | config/repo.rs:442 | 2 | A repo weighing CI spend against waiting. |

## [pipeline.<name>] and [forms.<name>]

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `pipeline.<name>.<node>.type` | `type` required | conductor/pipeline_load.rs:479 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.brief` | per node type | conductor/pipeline_load.rs:492 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.kind` | per node type | conductor/pipeline_load.rs:516 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.models` | per node type | conductor/pipeline_load.rs:560 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.form` | per node type | conductor/pipeline_load.rs:569 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.session` | per node type | conductor/pipeline_load.rs:570 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.when` | per node type | conductor/pipeline_load.rs:576 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.when.label` | per node type | conductor/pipeline_load.rs:586 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.limit.alert` | per node type | conductor/pipeline_load.rs:782 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.limit.park` | per node type | conductor/pipeline_load.rs:779 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.limit.reason` | per node type | conductor/pipeline_load.rs:798 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.limit.per_unpark` | per node type | conductor/pipeline_load.rs:787 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.limit.max_round` | per node type | conductor/pipeline_load.rs:790 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.reason` | per node type | conductor/pipeline_load.rs:603 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.approved` | per node type | conductor/pipeline_load.rs:817 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.done` | per node type | conductor/pipeline_load.rs:817 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.fail` | per node type | conductor/pipeline_load.rs:817 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.findings` | per node type | conductor/pipeline_load.rs:817 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.pass` | per node type | conductor/pipeline_load.rs:817 | 1 | Set in our live files. |
| `pipeline.<name>.<node>.released` | per node type | conductor/pipeline_load.rs:817 | 1 | Set in our live files. |
| `pipeline.<name>.rounds_node` | none | conductor/pipeline_load.rs:403 | 1 | Set in our live files. |
| `pipeline.<name>.unreviewed` | false | conductor/pipeline_load.rs:402 | 2 | A new project that merges without a review node; weakens a check. |
| `pipeline.<name>.<node>.members` | per node type | conductor/pipeline_load.rs:622 | 2 | A new project with its own command or group of checks. |
| `pipeline.<name>.<node>.run` | per node type | conductor/pipeline_load.rs:632 | 2 | A new project with its own command or group of checks. |
| `pipeline.<name>.<node>.timeout_secs` | per node type | conductor/pipeline_load.rs:634 | 2 | A new project with its own command or group of checks. |
| `pipeline.<name>.<node>.receipt` | per node type | conductor/pipeline_load.rs:644 | 2 | A new project with its own command or group of checks. |
| `pipeline.<name>.<node>.question` | park, or the after-merge work | conductor/pipeline_load.rs:817 | 2 | A new project whose pipeline routes this outcome itself. |
| `pipeline.<name>.<node>.blocked` | park, or the after-merge work | conductor/pipeline_load.rs:817 | 2 | A new project whose pipeline routes this outcome itself. |
| `pipeline.<name>.<node>.merged` | park, or the after-merge work | conductor/pipeline_load.rs:817 | 2 | A new project that adds work after a merge. |
| `pipeline.<name>.<node>.verify_brief` | `verify`, the only value taken | conductor/pipeline_load.rs:532 | 3 | Load refuses every other value, so there is no choice. 2 product lines go; no test names it. |
| `forms.<name>.<field>.required` | false | conductor/pipeline_load.rs:362 | 2 | A new project whose job ends with other fields. |
| `forms.<name>.<field>.max_lines` | none | conductor/pipeline_load.rs:362 | 2 | A new project whose job ends with other fields. |
| `forms.<name>.<field>.max_bytes` | none | conductor/pipeline_load.rs:362 | 2 | A new project whose job ends with other fields. |
| `forms.<name>.<field>.readers` | required, not empty | conductor/pipeline_load.rs:362 | 2 | A new project whose job ends with other fields. |

## The worker's file

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `worker.yardd` | required | worker/serve.rs:95 | 1 | Set in our live files. |
| `worker.host` | required | worker/serve.rs:268 | 1 | Set in our live files. |
| `worker.token_file` | required | worker/serve.rs:22 | 1 | Set in our live files. |
| `worker.yard` | required | worker/calls.rs:379 | 1 | Set in our live files. |
| `worker.state` | required | worker/runner.rs:450 | 1 | Set in our live files. |
| `worker.check_tmp` | required | worker/config.rs:332 | 1 | Set in our live files. |
| `worker.clones` | required | worker/mod.rs:476 | 1 | Set in our live files. |
| `worker.worktrees` | required | worker/mod.rs:476 | 1 | Set in our live files. |
| `worker.path` | required (load fails when empty) | worker/runner/cargo.rs:71 | 1 | Set in our live files. |
| `worker.runner` | /run/yard-runner/runner.sock | worker/runner.rs:223 | 1 | Set in our live files. |
| `worker.lease` | <state>/lease | worker/serve.rs:716 | 1 | Set in our live files. |
| `worker.build_threads` | the build's own choice | worker/serve.rs:800 | 1 | Set in our live files. |
| `worker.check_env` | empty | worker/runner.rs:544 | 1 | Set in our live files. |
| `worker.url` | none | worker/calls.rs:390 | 1 | Set in our live files. |
| `worker.bare` | none | worker/calls/edit.rs:38 | 1 | Set in our live files. |
| `worker.lanes` | none | worker/mod.rs:152 | 2 | A host that offers another number of lanes. |
| `worker.builds` | none | worker/mod.rs:153 | 2 | A host of another size. |
| `worker.jobs` | none | worker/mod.rs:154 | 2 | A host of another size. |
| `worker.only_marked` | false | worker/mod.rs:155 | 2 | A host, such as another operating system, that takes only work marked for it. |
| `worker.tools` | none | worker/calls.rs:410 | 2 | A host with tools in another place. |
| `worker.skills` | empty | worker/runner/tools.rs:64 | 2 | A host that gives jobs extra skills. |
| `worker.refuse_harness` | empty | worker/serve.rs:776 | 2 | A host where a harness must not run; a permission. |
| `worker.disks` | none | worker/config.rs:293 | 2 | A host with a second disk to watch. |
| `worker.disks.[].path` | required in an entry | gauges.rs:33 | 2 | A host with a second disk to watch. |
| `worker.disks.[].min_free_gb` | required in an entry | gauges.rs:33 | 2 | A host with a second disk to watch. |
| `worker.min_avail_mem_pct` | 10 | worker/config.rs:294 | 2 | A host of another size. |
| `worker.max_mem_pressure` | none | worker/config.rs:295 | 2 | A host of another size. |
| `worker.max_cpu_pressure` | none | worker/config.rs:296 | 2 | A host of another size. |
| `worker.clear_below_gb` | 30 | worker/config.rs:297 | 2 | A host with a smaller or larger disk. |
| `worker.test_threads` | 4 | worker/serve.rs:778 | 2 | A host with another core count. |
| `worker.review` | false | worker/calls.rs:479 | 2 | A host allowed to run reviews; a permission. |
| `worker.socket` | none | worker/link.rs:199 | 2 | A worker on the same machine as `yardd`. |
| `worker.remote` | https://github.com | worker/runner.rs:623 | 2 | A project on another code host. |
| `worker.role.user` | required in the table | worker/runner/role.rs:88 | 2 | A host that runs role sessions under their own account; a permission. |
| `worker.role.store` | required in the table | worker/runner/role.rs:53 | 2 | As `role.user`: what the role runner must not be able to read. |
| `worker.role.app_keys` | required in the table | worker/runner/role.rs:54 | 2 | As `role.store`. |
| `worker.role.worker_tokens` | required in the table | worker/runner/role.rs:55 | 2 | As `role.store`. |

## `[repos."<name>".docs]`, the other steps `by_step` accepts

| Key | Default | Read by | Group | Reason |
|---|---|---|---|---|
| `repos.<name>.docs.by_step.diagnose` | empty | conductor/drive/pick.rs:653 | 2 | A repo that names docs to this step's jobs. |
| `repos.<name>.docs.by_step.questions` | empty | conductor/drive/pick.rs:653 | 2 | A repo that names docs to this step's jobs. |
| `repos.<name>.docs.by_step.review-behaviour` | empty | conductor/drive/pick.rs:653 | 2 | A repo that names docs to this step's jobs. |
| `repos.<name>.docs.by_step.verify` | empty | conductor/drive/pick.rs:653 | 2 | A repo that names docs to this step's jobs. |
| `repos.<name>.docs.by_step.plan` | empty | conductor/drive/pick.rs:653 | 2 | A repo that names docs to this step's jobs. |
| `repos.<name>.docs.by_step.plan-verify` | empty | conductor/drive/pick.rs:653 | 2 | A repo that names docs to this step's jobs. |
| `repos.<name>.docs.by_step.check` | empty | never read (see the last section) | 2 | Accepted, but no such job is named repo docs. |
| `repos.<name>.docs.by_step.activation` | empty | never read (see the last section) | 2 | Accepted, but no such job is named repo docs. |
| `repos.<name>.docs.by_step.helper` | empty | never read (see the last section) | 2 | Accepted, but no such job is named repo docs. |
| `repos.<name>.docs.by_step.summarise` | empty | never read (see the last section) | 2 | Accepted, but no such job is named repo docs. |

## Keys and defaults that disagree

### Parsed and never read

No code uses these values, though `yardd` loads them.
It holds the `limits` keys to their bounds and shows them in `yard settings`.

| Key | What is in force instead |
|---|---|
| `limits.saved_work_days` | A constant of 30 days (`dispatcher.rs:185`, used at `dispatcher/upkeep.rs:375`) |
| `limits.git_timeout_secs` | A constant of 600 s (`ports/git/live/plumbing.rs:13`) |
| `limits.github_timeout_secs` | A constant of 30 s (`ports/github/live.rs:56`) |
| `repos.<name>.docs.by_step.check` | A check job takes no docs (`conductor/drive/model_pin.rs:33`) |
| `repos.<name>.docs.by_step.activation`, `.helper`, `.summarise` | Only a ticket's model jobs are named docs (`conductor/drive/model_pin.rs:34`) |

### Named in a document and not accepted

| Key | Where | Note |
|---|---|---|
| `[service] release_check` | release.md, "Telling and asking" | The design is marked not built; left as written |

The example files name no key the code does not accept.

### Defaults a document stated wrongly (corrected with this audit)

| Document | Said | The code |
|---|---|---|
| settings.md, the operating settings table | `limits.spend_factor` 3 | 8 (`config/limits.rs:48`) |
| yard.example.toml | `subject_max_bytes` 27000 | 26000 (`config/role.rs:674`) |
| pipeline.md, on the prompt cache | codex 30; any harness but claude and codex 5 | claude 60; fiber, muse and grok 30; antigravity and unknown 5 (`harness/src/lib.rs:340`) |
