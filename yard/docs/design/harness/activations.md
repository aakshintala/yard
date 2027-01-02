## An activation's launch

For call-1 measurement (roles.md section 6), Claude Code's assistant stream attaches usage to model responses, and Fiber reports usage by generation.
Their parsers emit the first response's attached fields, including nulls for missing fields.
Grok Build's `end` usage is a run total, so this driver leaves call-1 unknown rather than infer it.
The first response marker is kept even when all fields are unknown, preventing a retry or later response from replacing it.

Every activation of ours runs on Claude Code today, with a stripped launch (t-1164, D-1164-1).
Which tools a role may run on, and what each must offer, is "What a role needs from its tool" below.
The startup material is the same for every role, so every role gets it; the coordinator is only the sample it is measured on.
`harness::Startup` holds it, `claude::startup_args` and `claude::STARTUP_ENV` add it, and `builtin.rs` sets it for a job of kind `activation` on Claude.
No other job and no other harness gets it.

| Launch | Takes out |
|---|---|
| `--disable-slash-commands` | The skill listing |
| `--strict-mcp-config` | Every MCP server: none is named |
| `--tools <names>` | All tools not named by the role's optional `tools` list; unset keeps defaults |
| `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` | Claude Code's automatic memory block |
| `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1` | The owner's global CLAUDE.md and any other CLAUDE.md |
| `ENABLE_CLAUDEAI_MCP_SERVERS=false` | The claude.ai connectors and their deferred-tool lists |
| `--append-system-prompt-file <job dir>/system.md` | Nothing: it adds the brief's fixed part to the system prompt (roles.md section 6, "The cached block") |
| `--settings <job dir>/settings.json` | Nothing: it gives the auto-mode reviewer the owner's rules and the authority file (roles.md section 1, t-1207), and holds `cleanupPeriodDays` |

All of these are launch flags and environment of the one process.
None changes `~/.claude/settings.json`, a credential or a permission.
Rejected: `--bare`, which drops the OAuth sign-in; `--safe-mode`, which also turns off the compaction hooks (roles.md section 10, What the harness must do); `--setting-sources` without `user`, which drops the owner's permissions.
The Agent tool is unnecessary for roles: helper jobs run through `yard job run` (roles.md section 7).

One settings file.
Checked against the installed CLI (2.1.347): with two `--settings` flags only the last one is in force, the other's `autoMode` entries missing from `claude auto-mode config`; so an activation gets one file.
`yardd` sends the built `autoMode` as the order's `auto_mode_settings`, and the worker writes it with `cleanupPeriodDays` (from `[session_log] keep_days`) as `settings.json` and passes no other `--settings`.
A resume carries the same settings, since its reviewer needs them too.
Every other job keeps the `--settings` that holds `cleanupPeriodDays` alone.
With no user-scope `autoMode`, a `--settings` list replaces Claude Code's default list of that name rather than adding to it; the rules file's text, which is the owner's, decides what is kept.

Where the fixed part goes.
For a shared-charter activation the first fixed frame contains the common preamble, authority and shared charter, and the following fixed frame contains the member's role part and lessons in the first prompt.
The runner splits at the first frame; both frames are excluded from compaction summaries, and restore returns both pieces as fixed state.
Other layouts keep their existing split.
Claude Code marks a cache breakpoint at the end of the system prompt and at the last message only, so a prefix inside the first user message is never read from the cache by another session.
The live runner splits the brief at the fixed part's closing line (`split_fixed` in `launch.rs`), sends the fixed part as the order's `system`, and the subject as the prompt.
The worker writes `system` to `system.md` in the job directory and passes its absolute path.
A resume carries no `system`: the session keeps the system prompt it started with.
Checked against the real CLI: a session started with `--session-id` and `--append-system-prompt-file` naming a codeword, then resumed with `--resume` and no system flag, answered the codeword.
A harness with no system prompt file gets `system` first in its prompt.

The fresh activation cost target is $0.25.
UNVERIFIED: that call-1 cache writes average under 15k tokens; the coordinator will take a new 24-hour sample after the t-1297 migration deploy (D-1297-2).

The default cache lifetime is 1 hour (D-1164-1, 2c).
A role may choose 5 minutes with `prompt_cache = "5m"` (roles.md section 1), which sets `FORCE_PROMPT_CACHING_5M=1` on its Claude Code activations, fresh and resumed; unset or `"1h"` sets nothing.
Claude Code 2.1.356, on a subscription login, reports every write as `ephemeral_5m_input_tokens` with the variable set, and its cost figure uses the lower rate.
The 5-minute and 1-hour entries are kept apart: switching one session's lifetime rewrote all 29,860 tokens.
With the fixed part in the system prompt, it is one 1-hour entry the role's activations share, read at $0.20 a million.
A 5-minute activation would write that prefix again, about 25k tokens or $0.12 more, whenever no activation of the role ran in the last 5 minutes.
All it saves is on the subject, about 8k tokens at $3 a million less: $0.024 an activation, under the $0.03 D-1164-1 set.
Only ticketless commitment and wake firings are never resumed (roles.md section 10).

A role's cache warm-up (roles.md section 6, "Keeping the fixed part cached") is this launch with two more flags, `--max-turns 1 --no-session-persistence` (`Startup::one_shot`), and no `YARD_ACTIVATION` or `YARD_TOKEN`.

### A status activation's prompt: the facts pack

A `status` activation (roles.md section 3, "The status note"; t-1181) launches like any other, stripped, with the facts pack as the starting point for a read-only investigation.
Its fixed part, sent as `system.md`, is `briefs/status.md` (the rules and the template, 6,000 bytes at most), the authority file and the charter.
Its prompt is the repo's facts pack, which `yardd` assembles from the store when the brief is built (`Store::status_facts`): parks owed to the owner, merge holds, parked tickets with their park line, open milestone gates, tickets that parked or failed the same way twice or more in 7 days with their newest reasons, whether the repo's cost is news and, when it is, its figures, every ticket merged since the last settled note with its summary (`visible` ones first), every running ticket with its step, time in it and failed rounds with their reasons, what the role did since the last settled note with its journal lines about the repo's tickets, and one line of counts per milestone (roles.md section 3, "The status note").
The pack is at most 24,000 bytes; every list item is one line cut to a few hundred bytes, and when the whole would pass the limit entries are left out in the order roles.md gives, each with a count.
What the owner is owed is never cut, so the pack passes the limit when that alone does.
No lessons, commitments, headlines or factory lines are added, and of the journal only the role's lines about the repo's tickets: the role investigates with read-only commands and posts at most one note.

The repo's role writes one note per pack, so every pack is a fresh session (roles.md section 10, Sessions): a fixed part shared with the role's other activations is read from the cache, and the pack is the only part written.
The status activation cost target is under $0.50; notes averaged $0.04 from 30 December 2026 to 2 January 2027 on Sonnet 5.6 at low effort, before investigation was added.
It uses the role's normal `activation_max_minutes` (30 minutes by default) and tools; a restricted tools list must allow shell commands and reading the repo for this work.
