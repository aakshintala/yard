# Defensive access audit: callers, untrusted text and secrets

Audit, 2026-12-27. A snapshot: it is not kept up to date.

Inspected commit: `9bb21e3ea2037cad22a3d04eb0aa2e7268b018f5`.
All source citations and both permission matrices refer to that commit.
Scope is the owner's yard, including its existing workers and native app;
not other users, other code hosts or rented machines.

This is a source-only defensive snapshot, not a penetration test or an
assertion about the live deployment. **Shown** means the cited source path or
an existing test was read; **suspected** means the impact or effectiveness
still needs the evidence specified here. A suspected claim remains unresolved,
not implicitly safe. No build, lint, test, build slot, live-store read,
live-settings read or GitHub query was used. Only this document changes.

## Ten highest-priority findings, worst potential harm first

The order considers possible harm first, then breadth and confidence. It does
not turn deployment-dependent risks into confirmed live vulnerabilities.
Stable labels F1–F16 let the matrices keep referring to the same finding even
when its priority changes. Each explanation below follows the defensive
boundary, not a working attack. No finding of present outsider access was
established; source-level risk alone does not establish public reachability.

1. **F1 — Service-account isolation is the foundation of every permission.**
   **Shown boundary; suspected live exposure.** A process sharing the service
   uid is resolved as Admin before its token is considered
   (`yard/src/service/actor.rs:82`); direct mode also depends on OS access,
   not the command matrix (`yard/src/cli.rs:1594`). Consequently a job running
   under that account could affect the whole store rather than its ticket.
   Defensive trace: check launch account separation, then socket peer identity,
   then store/config/key file permissions. `identities.md:19` recognizes this
   boundary. Smallest fix: complete and verify the existing uid/file isolation,
   rather than adding a token check over an owner-readable database. Proof:
   trusted operator evidence from `yard check-perms`, `yard doctor` and launch
   account/mode inspection, with names and credentials removed, plus a temporary
   job-user/socket fixture that resolves the job as its own identity rather than
   Admin and refuses service credential/store files; no live probe was run here.
2. **F2 — Legacy permission refusals can still allow the operation.**
   **Shown mechanism; suspected live exposure.** Authorization can reject a
   legacy request, off/warn can log it, and dispatch can continue
   (`yard/src/service/server.rs:678`). The on-mode matrix therefore does not
   describe that deployment's effective powers. This is documented migration
   behavior (`identities.md:210`), not an undocumented bypass. Defensive trace:
   establish isolation prerequisites, read effective enforcement mode, then
   compare a refused legacy operation across modes. Smallest fix: complete the
   prerequisites and finish the enforcement transition. Proof: a service
   fixture for the same refused operation in off/warn/on, plus redacted operator
   evidence of the live mode. Do not change the live mode merely to audit it.
3. **F16 — An activation's role token is retained in its recorded environment.**
   **Shown persistence; suspected disclosure to another principal.** Activation
   preparation puts the role token in `order.env`
   (`yard/src/ports/job_runner/live/launch.rs:131`). Input persistence clears
   `order.token` and the review fetch token but serializes the remaining order,
   including that environment (`yard/src/ports/job_runner/live.rs:1221`). Thus
   the comment promising an environment-only token does not cover this path.
   A retained job order becomes sensitive credential material; account/directory
   separation and revocation determine its actual exposure and useful lifetime.
   Defensive trace: follow activation preparation, recorded inputs and launch
   reconstruction separately; do not assume clearing one token field clears all
   copies. Smallest fix: carry the activation credential separately in memory,
   apply it only at spawn and omit it from recorded environment values. Proof:
   a synthetic activation's order contains no token value, its intended child
   still authenticates, and a restart never revives a credential from disk.
4. **F11 — Clean session events do not mean clean job logs or later prompts.**
   **Shown storage and prompt paths; suspected actual secret disclosure.**
   Model errors are appended to raw stderr and final text goes to `record.json`
   (`yard/src/ports/job_runner/builtin.rs:556`, `:619`); the runner copies final
   text into its `text` log (`yard/src/ports/job_runner/live/job_runner.rs:472`).
   Check output is written directly to files
   (`yard/src/ports/job_runner/supervise.rs:491`). Repair briefs can read that
   output back (`yard/src/ports/job_runner/live/record.rs:215`). A credential
   printed by a child could therefore persist and reach a later model even
   though the structured session event is scrubbed. Defensive trace: distinguish
   raw files from events, follow the result reader, then the repair prompt.
   Smallest fix: scrub text at persistence and prompt ingress, preserving raw
   diagnostics only in an explicitly protected operator channel if needed.
   Proof: a synthetic secret printed by a fake harness/check is absent from
   stderr, result text and the next repair brief while useful diagnostics stay.
5. **F12 — Model processes can inherit more environment than their job needs.**
   **Shown inheritance; suspected live credential excess.** Model supervisor
   construction adds/removes selected variables rather than clearing all of them
   (`yard/src/ports/job_runner/live/runner.rs:333`); the Claude child similarly
   overlays its environment (`yard/harness/src/process.rs:54`), and spawn adds
   no further clearing (`yard/harness/src/lib.rs:658`). The new finder also
   inherits its caller's environment after removing selected session variables
   (`yard/src/cli/find.rs:410`). This is not proof that an unrelated secret is
   present, but such a secret would be available to the process and its tools.
   Defensive trace: enumerate required provider/job variables, inspect the
   launch boundary, then check a synthetic child's visible environment.
   Smallest fix: explicit per-kind allowlists that retain required provider
   authentication without copying unrelated operator credentials. Proof: an
   inert extra secret is absent from model/finder children, while their intended
   credential and token-file workflows continue to work.
   **Since t-2733, partly closed.** A model job's supervisor, the harness
   processes yard starts and the `yard find` child get only the lists in
   `yard/harness/src/env.rs` (`harness.md`, "A job's environment"). Fiber sessions stay open: a session still gets
   whatever its hub's environment holds, which yard neither limits nor tests.
6. **F13 — Posts and GitHub output do not have a universal password scrubber.**
   **Shown coverage limit; suspected actual disclosure.** The outbound redactor
   learns configured key/token values, held installation tokens and issued yard
   tokens. Posts and GitHub text now use the shared job-output secret remover,
   `session_log::Redactor::remove_output` (the counted variant for notices),
   for known values of at least 8 characters and built-in token shapes,
   including provider API keys, Bearer values, PEM and AWS keys. Removed
   values read `[secret removed]`; host/path masks remain separate. An
   unknown password or an encoded secret remains outside this protection.
   Already saved logs are not rewritten and the pass keeps no unredacted copy. A model may
   repeat such text into a post, brief or public PR. Defensive trace: identify
   the secret's source, determine which redactor knows it, then check the exact
   output surface; a redacted post is not proof of a redacted archive or file.
   Smallest fix: prohibit secrets in free text and propagate the necessary
   secret inventory to common output boundaries, with explicit structured
   secret fields excluded from content. Proof: fake password/provider-key
   values are removed from decoded posts, handoffs and GitHub fields without
   corrupting their structure. No real password should be used for that proof.
7. **F14 — Outside text is model context, not a safely isolated instruction tier.**
   **Shown data flow; suspected model-induced unauthorized action.** Imports
   record outside authorship (`yard/src/import.rs:906`); comments are attributed
   in triage notices (`yard/src/sync.rs:760`); ticket text is inserted into lane
   briefs (`yard/src/conductor/drive/forms.rs:76`). Markdown headings, fences,
   fixed-marker escaping and byte caps do not enforce an LLM trust boundary.
   Harm would arise if a model treated source material as permission to act;
   this audit does not demonstrate such an action. Defensive trace: preserve
   provenance at ingestion, retain it through prompt assembly, and rely on
   command/OS checks for authority rather than instructions in the text.
   Smallest fix: consistently mark outside excerpts as data and retain their
   origin through summaries; do not widen the receiving job's capabilities.
   Proof: inert hostile-looking prose remains an attributed data block in
   fresh/resumed/repair briefs, cannot forge structural markers, and never
   changes the caller's deterministic authorization result.
8. **F4 — GitHub containment also depends on live installation and main rules.**
   **Shown requested scope; suspected deployment gap.** Shared authorization
   selects the repo and permissions (`yard/src/service/authz.rs:931`, `:1003`);
   a token is then minted for that repository
   (`yard/src/ports/github/live/request.rs:191`). An overbroad installation or
   weak main protection could increase the harm of a privileged credential
   leak. Defensive trace: compare requested permissions, effective installation
   scope and protected-main requirements in identities section 5. Smallest fix:
   verify and narrow those existing controls. Proof: redacted owner-supplied
   effective App permissions/rulesets and synthetic narrow-credential tests,
   never a token dump or live push experiment.
9. **F5 — Review-worker bearer admission exceeds the documented transport.**
   **Shown transport mismatch; suspected live exposure.** The identity is
   documented socket-only (`identities.md:19`), issuance need not bind that
   worker to a uid (`yard/src/service/tokens.rs:49`), and the bearer resolver
   accepts live unbound Worker credentials (`yard/src/service/actor.rs:141`,
   `:279`). Narrow worker command/receipt checks still apply: this is not Admin.
   Defensive trace: compare issuance binding with transport resolution before
   considering command scope. Smallest fix: refuse this identity on bearer
   transport and enforce its intended issuance binding. Proof: a synthetic
   unbound review credential refuses bearer resolution while ordinary workers
   and valid socket review requests retain their different permissions. Actual
   token existence and network reachability need operator evidence.
10. **F3 — An owner-token status read can select a role-status write in off/warn.**
    **Shown conditional excess.** The owner allowlist tests absence of `note`,
    not absence of `role` (`yard/src/service/authz.rs:1109`); CLI dispatch treats
    a role target as a write (`yard/src/cli.rs:2017`). Claimed-name checking
    refuses it in on mode but off/warn may continue
    (`yard/src/service/server/checks.rs:444`,
    `yard/src/service/server.rs:678`). This contradicts the all-mode read-only
    promise (`identities.md:29`), without establishing passkey escalation.
    Defensive trace: separate plain status from role/note variants, check the
    owner allowlist, then compare all modes. Smallest fix: require both `role`
    and `note` absent for this read. Proof: the owner-token role-status write
    changes no row under any mode, while its plain status read still succeeds.

## Other findings retained from the permission review

These are below the top ten, not dropped or silently cleared. Their stable
labels are used by the matrices. They need the fixes and proving fixtures
specified below; no live state was used to settle them.

**F6 — The owner-token card allowlist includes a write variant.**
   **Shown admission; suspected reachable excess.** `Card(_)` is accepted as a
   whole (`yard/src/service/authz.rs:1110`), including withdraw. Withdrawal is a
   write, but the store requires the caller to be the sender of a waiting root
   question addressed to the owner (`yard/src/store/posts/topics.rs:966`). It is
   not established that an owner token can reach such a qualifying question.
   Smallest fix: enumerate Card Check alone in the read allowlist. Proof:
   owner-token withdrawal is refused before store mutation in every mode, while
   ordinary role withdrawal retains its sender guard. Establish reachability
   with a fixture, not a live-store experiment.
**F7 — A slot helper gets fewer reads than the general helper wording suggests.**
   **Shown narrow policy; suspected documentation mismatch.** A helper passes
   `reads_only`, then still meets the ordinary command table: board, files,
   journal, SQL and session reads are refused. The existing test expressly
   expects these refusals (`yard/src/service/authz/tests.rs:1681`). The phrase
   “it permits reads” (`identities.md:261`) can instead suggest all reads.
   The result is a helper unable to obtain some context, not demonstrated excess
   authority. Smallest remedy: specify the narrow read set; do not widen it
   silently. Proof: preserve the existing helper read/write admission test and
   add service coverage only for any deliberately changed boundary.
**F8 — The owner token lacks some reads granted to roles.**
   **Shown missing admission relative to the broad read promise.** Entry reads,
   topic list, deploy pick/status and job show have role read paths but no
   owner-token allowlist entry (`yard/src/service/authz.rs:1089`,
   `yard/src/service/authz.rs:578`, `yard/src/service/authz.rs:672`,
   `yard/src/service/authz.rs:751`). The owner cannot obtain them with that
   credential despite `identities.md:29` promising “the reads a role token has.”
   Smallest fix: reconcile each read explicitly; never allow an entire mixed
   read/write enum. Proof: request each agreed read using the owner token and
   retain refusal tests for its sibling writes.
**F9 — A worker cannot use the documented held-ticket slot permission.**
   **Shown missing permission.** The identities table gives workers `slot run`
   for held work (`identities.md:84`), but authorization admits only lane,
   reviewer and helper, and slot caller construction has no worker holder
   (`yard/src/service/authz.rs:555`, `yard/src/service/slot.rs:282`). A worker
   cannot exercise that CLI capability even with a live held claim. Smallest
   remedy: reconcile worker-mediated versus job-token slot ownership before
   adding any permission. Proof: a held-worker request follows the agreed
   contract and an unrelated worker never takes another job's slot.
**F10 — Restart-role permission does not implement a restart.**
    **Shown missing capability, not a security bypass.** Admin or a role passes
    admission; a configured role reaches a handler that always reports nothing
    running (`yard/src/service/server.rs:1084`). This falls short of the restart
    row in `identities.md:107`. Smallest fix: connect the operation to activation
    cancellation/restart, respecting that row, or explicitly retire the promise.
    Proof: restarting a running fixture changes its observable run, while an
    unknown or idle role keeps its documented refusal. The console also admits
    the owner's one-use restart request but always returns 409 after checking
    the role name (**shown**, `yard/src/service/console/actions.rs:316`); its
    fix and proof must cover both transports, not just the CLI.


**F15 — Activation HTTP reads and log-reader privacy differ.**
**Shown admission difference; suspected unintended disclosure.** The console comparison below preserves the distinction between ordinary role-readable activation views (`yard/src/service/console.rs:935`, `yard/src/service/console.rs:848`, `yard/src/service/console/files.rs:136`) and caller-scoped session/journal reads (`yard/src/store/session_read.rs:76`, `yard/src/store/journal.rs:237`). A metadata route must not be assumed to inherit the log reader. Smallest fix: explicitly decide which fields share the reader policy, then apply that policy at the common response boundary. Proof: a two-role synthetic activation fixture checks metadata, brief, journal and session results separately; no live private history is needed.

## Scope and evidence notation

All command source citations below are repo-relative at the inspected commit above.
Within the
matrices, `authz:N` abbreviates **`yard/src/service/authz.rs:N`**. The citation in
a row applies to every cell, together with the shared gates below. A row's
`shown` claim is about the authorization branch read, not a successful live run.
Where completion has not been traced, it is explicitly **suspected** and needs
the downstream check or fixture named in the scope ledger.

- **A**: allowed by shared authorization, subject to normal validation and the
  downstream scope ledger. Not a promise that any supplied object is valid.
- **R**: refused. **T**: own ticket; **H**: worker's held claim (after merge for
  close); **S**: own job/slot; **M**: own role's memory or identity;
  **J**: session reader's permitted history; **P**: park's taker;
  **C**: chief only; **X**: activation/chief/owner helper-caller restrictions;
  **E**: entry's scope rule; **Q**: store reader's guarded lookup;
  **B**: board ownership/protection rule; **W**: channel/placement rule;
  **F**: file ownership rule; **D**: decision rule; **L**: stand-up chair;
  **G**: configured repo/credential grant; **V**: own activation.
- **N** in the console-owner column: no CLI credential for that actor, not a
  refusal of the corresponding HTTP operation. See the separate console matrix.
- **!**: admission exceeds what has been shown reachable; see finding F6.

The matrix is for **enforce on**, valid live credentials and ordinary configured
roles. This is an audit assumption, not an assertion about the live deployment.
Off/warn is a separate overlay, not an implicit claim that every R holds
in those modes. A role's activation token is a Role with activation scope, not a
seventh token kind; subject overlays can reduce its permissions further.

## Caller resolution and transports

| Caller column | Source identity and proof | Transport / boundary | Evidence |
|---|---|---|---|
| O: passkey Owner | `Actor::Owner`; not the token named owner | Console only; N throughout CLI matrix | shown: `yard/src/service/actor.rs:19`, `yard/docs/design/identities.md:13` |
| A: Admin | Socket peer uid equals service uid, even with a valid role/job token | Unix socket only; OS-equivalent database authority | shown: `yard/src/service/actor.rs:82` |
| R: Role | Configured `role:<name>`; legacy name normalized; live token with matching bound uid | Socket; activation token is the explicit bearer exception | shown: `yard/src/service/actor.rs:82`, `yard/src/service/actor.rs:145` |
| L: Lane | `lane:t-<id>`, live token and current claim generation | Socket or bearer; ticket scope | shown: `yard/src/service/actor.rs:176`, `yard/src/service/actor.rs:253` |
| W: Worker | `worker:<host>` | Socket or bearer; held means its own host's live claim | shown: `yard/src/service/actor.rs:145`, authz:198 |
| RW: Review worker | Worker identity `worker:review` | Socket by design; code also accepts an unbound token over bearer, finding F5 | shown: authz:120, `yard/src/service/actor.rs:141` |
| RJ: Reviewer job | `reviewer:...`, scope names a running job and current claim | Socket/bearer; only own end and slot under every mode | shown: `yard/src/service/actor.rs:176`, authz:173 |
| HJ: Slot helper | `helper:<key>`, scope names running job; activation metadata | Socket/bearer; hard read filter AND ordinary table, own slot | shown: `yard/src/service/actor.rs:176`, authz:176 |
| OT: Owner token | Unbound identity `owner`, not passkey Owner | Socket/bearer; explicit allowlist in every mode | shown: `yard/src/service/tokens.rs:34`, authz:1089 |
| U: Unauthenticated uid | No accepted credential and peer is not service uid | Refused in on mode; migration exceptions below | shown: `yard/src/service/actor.rs:202`, authz:158 |

Token metadata contains identity, binding, expiry, scope and activation id;
ordinary token-list rows do not contain the stored hash
(**shown**, `yard/src/store/tokens.rs:20`). Expiry/revocation and role existence
are checked at resolution. Reviewer/helper running-job and lane claim checks
are not interchangeable (**shown**, `yard/src/service/actor.rs:176`).

### Shared request checks

1. **Shown:** socket peer credentials are kernel-derived, not command arguments
   (`yard/src/service/actor.rs:328`). Bearer resolution accepts unbound job,
   worker or owner credentials and the activation exception, not an arbitrary
   role token (`yard/src/service/actor.rs:145`). No network Admin is synthesized.
2. **Shown:** reserved sender claims are refused before default names are filled
   (`yard/src/service/server/checks.rs:19`). Caller names replace/fill command
   attribution; an explicit claimed identity is compared against the actor,
   with enumerated Admin exceptions (`yard/src/service/server.rs:378`,
   `yard/src/service/server.rs:636`, `yard/src/service/server/checks.rs:334`).
   `--by`, `--from`, `--holder` are not interchangeable credentials.
3. **Shown:** retired credentials are refused; bad credentials and old commands
   are affected by enforcement mode (`yard/src/service/server.rs:491`,
   `yard/src/service/server.rs:545`). Reviewer/owner allowlists, helper refusals,
   lane priority/fixes-main/host/post restrictions and new-command checks are
   hard (`yard/src/service/server.rs:590`, authz:1219).
4. **Shown:** improve and stand-up subject fences apply in on mode; status-note
   activation restrictions apply independently of mode
   (`yard/src/service/server.rs:557`). Activation metadata is passed into the
   caller-aware store (`yard/src/service/server/commands.rs:62`).
5. **Shown:** file paths named for daemon-side opening are refused before
   execution; clients transfer text/bytes instead
   (`yard/src/service/server/checks.rs:65`, `yard/src/service/server.rs:690`).
   CLI-local paths remain subject to the caller's OS authority.
6. **Shown:** confirmed-deploy fencing blocks listed external-effect commands
   (`yard/src/service/server/checks.rs:486`). It is another gate, not a grant.
7. **Shown:** transaction-time authorization guard is supplied in on mode
   (`yard/src/service/server/commands.rs:95`). Fact lookup failures refuse the
   scoped grant (authz:199), rather than treating missing facts as ownership.
8. **Shown:** a special pre-admission release accepts a known expired/revoked
   token only to free its own slot, matching identity/scope
   (`yard/src/service/server.rs:439`, `yard/src/service/slot.rs:395`). This is a
   cleanup exception, not general continued access after revocation.
9. **Shown:** request limits are 1 MiB, 128 connections and bounded request/
   response times (`yard/src/service/server.rs:70`). These are transport limits,
   not evidence that all sensitive output is redacted.

## Command matrix

The inventory is the public command enum (`yard/src/cli.rs:252`) and its
subcommand enums (`yard/src/cli/args.rs:160`,
`yard/src/cli/ticket_args.rs:11`, plus the named CLI modules below).
Each leaf writing or revealing service data has a row; mixed read/write flags
have separate rows. Local-only commands and OS-level entry points follow it.
Aliases do not create a new authority boundary.

### Tickets and conductor controls — shown admission

| Command | O | A | R | L | W | RW | RJ | HJ | OT | U | Check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| ticket new, no privileged filing flags | N | A | A | A | R | R | R | R | R | R | authz:213 |
| ticket new --priority/--fixes-main/--host | N | A | A | R | R | R | R | R | R | R | authz:213; hard lane gates above |
| ticket show | N | A | A | A | A | A | R | A | A | R | authz:205 |
| ticket template | N | A | A | A | A | A | R | A | A | R | authz:205 |
| ticket list | N | A | A | A | A | A | R | A | A | R | authz:205 |
| ticket ready | N | A | A | A | A | A | R | A | A | R | authz:205 |
| ticket close | N | A | A | R | H | R | R | R | R | R | authz:230 |
| ticket reopen | N | A | A | R | R | R | R | R | R | R | authz:245 |
| ticket tier | N | A | A | R | R | R | R | R | R | R | authz:250 |
| ticket edit | N | A | A | R | R | R | R | R | R | R | authz:257 |
| ticket priority | N | A | A | R | R | R | R | R | R | R | authz:264 |
| ticket fixes-main | N | A | A | R | R | R | R | R | R | R | authz:271 |
| ticket mark | N | A | A | R | R | R | R | R | R | R | authz:278 |
| ticket block | N | A | A | R | R | R | R | R | R | R | authz:283 |
| ticket unblock | N | A | A | R | R | R | R | R | R | R | authz:283 |
| ticket label | N | A | A | R | R | R | R | R | R | R | authz:289 |
| ticket milestone | N | A | A | R | R | R | R | R | R | R | authz:289 |
| ticket capture | N | A | A | R | R | R | R | R | R | R | authz:297 |
| ticket place | N | A | D | R | R | R | R | R | R | R | authz:303 |
| ticket hold | N | A | A | R | R | R | R | R | R | R | authz:310 |
| ticket return | N | A | A | R | R | R | R | R | R | R | authz:225 |
| claim | N | A | R | R | H | R | R | R | R | R | authz:344; --holder Admin only |
| run | N | A | A | T | H | R | R | R | R | R | authz:351; --holder Admin only |
| events | N | A | A | A | A | A | R | A | A | R | authz:335 |
| ack | N | A | A | R | R | R | R | R | R | R | authz:360 |
| approve | N | A | G | R | R | R | R | R | R | R | authz:367; scope ledger |
| check forget | N | A | A | R | R | R | R | R | R | R | authz:373 |
| unpark, bare | N | A | A | T | R | R | R | R | R | R | authz:417; six permitted lane reasons |
| unpark --ruling/--body/--ci-job/--waive-proof/--overrides | N | A | D | R | R | R | R | R | R | R | authz:380 |
| unpark --model/--recheck | N | A | A | R | R | R | R | R | R | R | authz:405 |
| adopt | N | A | A | T | R | R | R | R | R | R | authz:417; same park check |
| note | N | A | A | R | R | R | R | R | R | R | authz:471 |
| park move | N | A | A | R | R | R | R | R | R | R | authz:465 |
| park bundle | N | P | P | R | R | R | R | R | R | R | authz:458; scope ledger |
| diagnose again | N | A | A | R | R | R | R | R | R | R | authz:451 |
| answer, role decision | N | A | D | R | R | R | R | R | R | R | authz:491 |
| answer --owner-said | N | R | D | R | R | R | R | R | R | R | authz:480 |
| decision record | N | R | D | R | R | R | R | R | R | R | authz:480 |
| decision use | N | R | D | R | R | R | R | R | R | R | authz:480 |
| decision end | N | R | D | R | R | R | R | R | R | R | authz:480 |
| milestone rank | N | A | A | R | R | R | R | R | R | R | authz:498 |
| milestone list | N | A | A | A | A | A | R | A | A | R | authz:505 |
| settle | N | A | D | R | R | R | R | R | R | R | authz:508 |
| finding cause | N | A | D | R | R | R | R | R | R | R | authz:513 |
| import github | N | A | A | R | R | R | R | R | R | R | authz:432 |
| export github | N | A | A | R | R | R | R | R | R | R | authz:445 |
| export --topic | N | A | B | B | R | R | R | R | B | R | authz:439 |
| archive search | N | A | A | R | R | R | R | R | A | R | authz:842 |
| archive show | N | A | A | R | R | R | R | R | A | R | authz:842 |

### Jobs, slots and operations — shown admission

| Command | O | A | R | L | W | RW | RJ | HJ | OT | U | Check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| job stop (cancel alias) | N | A | A | R | R | R | R | R | R | R | authz:548 |
| job retool | N | A | A | R | R | R | R | R | R | R | authz:548 |
| job show | N | A | A | R | R | R | R | R | R | R | authz:548 |
| job end | N | R | R | S | R | R | S | R | R | R | authz:521; scope ledger |
| job run | N | R | X | R | R | R | R | R | X | R | authz:531; Admin refused before handler |
| job wait | N | A | X | R | R | R | R | R | X | R | authz:539 |
| job output | N | A | X | R | R | R | R | R | X | R | authz:539 |
| job kill | N | A | X | R | R | R | R | R | X | R | authz:539 |
| slot run | N | R | R | S | R | R | S | S | R | R | authz:555; local wrapper plus slot protocol |
| slot take | N | R | R | S | R | R | S | S | R | R | authz:555 |
| slot waited | N | R | R | S | R | R | S | S | R | R | authz:555 |
| slot claim | N | R | R | S | R | R | S | S | R | R | authz:555 |
| slot free | N | R | R | S | R | R | S | S | R | R | authz:555; revoked cleanup exception above |
| cache clear | N | A | A | R | R | R | R | R | R | R | authz:559 |
| backup now | N | A | C | R | R | R | R | R | R | R | authz:565 |
| state check | N | A | A | R | R | R | R | R | R | R | authz:580 |
| state rebuild | N | A | C | R | R | R | R | R | R | R | authz:587 |
| tools deploy | N | A | A | R | R | R | R | R | R | R | authz:571 |
| deploy pick | N | A | A | R | R | R | R | R | R | R | authz:578 |
| deploy status | N | A | A | R | R | R | R | R | R | R | authz:578 |
| deploy start | N | A | C | R | R | R | R | R | R | R | authz:586 |
| deploy stop | N | A | C | R | R | R | R | R | R | R | authz:586 |
| deploy rollback | N | A | C | R | R | R | R | R | R | R | authz:586 |
| host forget | N | A | A | R | R | R | R | R | R | R | authz:597 |
| host resume | N | A | A | R | R | R | R | R | R | R | authz:597 |
| alert hand | N | A | A | R | R | R | R | R | R | R | authz:604 |
| review trust-on | N | A | R | R | R | R | R | R | R | R | authz:610; config/store trust fence |
| review auto-merge | N | A | R | R | R | R | R | R | R | R | authz:610 |
| config reload | N | A | R | R | R | R | R | R | R | R | authz:615 |
| restart role | N | A | A | R | R | R | R | R | R | R | authz:620; finding F10 |
| restart workers | N | A | A | R | R | R | R | R | R | R | authz:620 |
| lane stop | N | A | A | R | R | R | R | R | R | R | authz:620 |
| pause | N | A | A | R | R | R | R | R | R | R | authz:627 |
| resume | N | A | A | R | R | R | R | R | R | R | authz:627; setter rule below |
| caps | N | A | A | R | R | R | R | R | R | R | authz:632 |
| set | N | A | G | R | R | R | R | R | R | R | authz:639; scope ledger |
| settings | N | A | A | R | R | R | R | R | A | R | authz:644; OT authz:1120 |
| status, plain/history | N | A | A | A | A | A | R | A | A | R | authz:335 |
| status --role | N | R | M | R | R | R | R | R | R | R | authz:335 plus claimed-name; finding F3 |
| status --note | N | A | A | R | R | R | R | R | R | R | authz:330 |
| waits | N | A | A | A | A | A | R | A | A | R | authz:335 |
| stats pipeline | N | A | A | A | A | A | R | A | A | R | authz:335 |
| flake list | N | A | A | A | A | A | R | A | A | R | authz:335 |
| pipeline check --against-open | N | A | A | R | R | R | R | R | R | R | authz:318 |

Status --role is admitted broadly by the command table but its configured-role
target must also equal the caller's name (`yard/src/service/server/checks.rs:444`).
The row shows the effective on-mode result: only the named role can write its
status. Even Admin cannot claim a configured role through this form in on mode;
there is no status-specific Admin attribution exception. Off/warn changes that
result, as finding F3 explains.

### Board, files and role identity — shown admission

| Command | O | A | R | L | W | RW | RJ | HJ | OT | U | Check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| post | N | B | B | R | R | R | R | R | R | R | authz:759, authz:789; lane hard refusal |
| edit / post edit | N | B | B | R | R | R | R | R | R | R | authz:789 |
| read | N | A | B | B | R | R | R | R | B | R | authz:784 |
| wait | N | A | B | B | R | R | R | R | B | R | authz:784 |
| resolve | N | B | B | R | R | R | R | R | R | R | authz:789 |
| react | N | B | B | R | R | R | R | R | R | R | authz:789 |
| card withdraw | N | B | B | R | R | R | R | R | A! | R | authz:789; OT authz:1110 |
| work list | N | A | A | A | A | A | R | A | A | R | authz:649 |
| work open | N | W | W | R | R | R | R | R | R | R | authz:751 |
| work edit | N | W | W | R | R | R | R | R | R | R | authz:751; hard channel guard |
| work hide | N | W | W | R | R | R | R | R | R | R | authz:751 |
| work show | N | W | W | R | R | R | R | R | R | R | authz:751; this unhides, not a read |
| topic list | N | A | A | R | R | R | R | R | R | R | authz:751 |
| topic place | N | W | W | R | R | R | R | R | R | R | authz:751 |
| topic rename | N | W | W | R | R | R | R | R | R | R | authz:751 |
| topic attach | N | W | W | R | R | R | R | R | R | R | authz:751 |
| topic detach | N | W | W | R | R | R | R | R | R | R | authz:751 |
| topic pass | N | V | V | R | R | R | R | R | R | R | authz:751; activation-end alias |
| topic subscribe | N | W | W | R | R | R | R | R | R | R | authz:751 |
| topic unsubscribe | N | W | W | R | R | R | R | R | R | R | authz:751 |
| file get | N | F | F | F | R | R | R | R | F | R | authz:771; client writes output |
| file read | N | F | F | F | R | R | R | R | F | R | authz:771 |
| file rm | N | F | F | R | R | R | R | R | R | R | authz:771 |
| file purge | N | A | R | R | R | R | R | R | R | R | authz:771 |
| file begin | N | F | F | R | R | R | R | R | R | R | authz:771 |
| file chunk | N | F | F | R | R | R | R | R | R | R | authz:771 |
| file end | N | F | F | R | R | R | R | R | R | R | authz:771 |
| role mark, read | N | A | A | A | A | A | R | A | A | R | authz:703 |
| role mark, glyph/colour write | N | A | M | R | R | R | R | R | R | R | authz:703 |
| role picture | N | R | M | R | R | R | R | R | R | R | authz:725 |
| role name | N | R | M | R | R | R | R | R | R | R | authz:738 |
| role add | N | A | R | R | R | R | R | R | R | R | authz:695 |
| role remove | N | A | R | R | R | R | R | R | R | R | authz:695 |
| role host, role move | N | A | R | R | R | R | R | R | R | R | authz:717; checked again in `yard/src/store/role_placements.rs` |
| role charter apply | N | R | D | R | R | R | R | R | R | R | authz:719; ratifier guard below |

### Memory, history and activations — shown admission

| Command | O | A | R | L | W | RW | RJ | HJ | OT | U | Check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| commitment add | N | A | M | R | R | R | R | R | R | R | authz:805 |
| commitment mark | N | A | M | R | R | R | R | R | R | R | authz:805 |
| commitment list | N | A | A | A | A | A | R | A | A | R | authz:805 |
| commitment done | N | A | M | R | R | R | R | R | R | R | authz:805 |
| commitment drop | N | A | M | R | R | R | R | R | R | R | authz:805 |
| lesson add | N | A | M | R | R | R | R | R | R | R | authz:821 |
| lesson rescope | N | A | M | R | R | R | R | R | R | R | authz:821 |
| lesson retire | N | A | M | R | R | R | R | R | R | R | authz:821 |
| lesson list | N | A | A | A | A | A | R | A | A | R | authz:821 |
| miss | N | A | A | R | R | R | R | R | R | R | authz:835 |
| session record | N | A | M | R | R | R | R | R | R | R | authz:918; claimed-name |
| session list | N | J | J | J | R | R | R | R | J | R | authz:896 |
| session show | N | J | J | J | R | R | R | R | J | R | authz:896 |
| session search | N | J | J | J | R | R | R | R | J | R | authz:896 |
| session reset | N | A | M | R | R | R | R | R | R | R | authz:911; lane-session exception below |
| journal add | N | R | V | R | R | R | R | R | R | R | authz:874; chief without activation |
| journal list | N | A | M | R | R | R | R | R | A | R | authz:874 |
| journal show | N | A | M | R | R | R | R | R | A | R | authz:874 |
| entry set | N | A | E | R | R | R | R | R | R | R | authz:673 |
| entry show | N | A | A | A | A | A | R | A | R | R | authz:672 |
| entry list | N | A | A | A | A | A | R | A | R | R | authz:672 |
| entry history | N | A | A | A | A | A | R | A | R | R | authz:672 |
| entry end | N | A | E | R | R | R | R | R | R | R | authz:673 |
| shelf ls | N | A | A | A | A | A | R | A | A | R | authz:654 |
| shelf put | N | A | W | R | R | R | R | R | R | R | authz:657 |
| shelf pin | N | A | W | R | R | R | R | R | R | R | authz:657 |
| shelf unpin | N | A | W | R | R | R | R | R | R | R | authz:657 |
| shelf rm | N | A | W | R | R | R | R | R | R | R | authz:657 |
| report write | N | A | G | R | R | R | R | R | R | R | authz:664; report owner below |
| search | N | Q | Q | R | R | R | R | R | Q | R | authz:885 |
| query / query --schema | N | Q | Q | R | R | R | R | R | Q | R | authz:885 |
| find question / internal may and record | N | A | A | R | R | R | R | R | A | R | authz:885; hard authz:1313; caller attribution and local work below |
| find --uses | N | A | M | R | R | R | R | R | A | R | authz:885; own caller's records for role, owner/Admin all; `yard/src/store/finds.rs:88` |
| ledger measure | N | L | L | R | R | R | R | R | R | R | authz:849 |
| ledger outcome | N | L | L | R | R | R | R | R | R | R | authz:849 |
| ledger list | N | A | A | R | R | R | R | R | A | R | authz:849 |
| activation resume | N | A | R | R | R | R | R | R | R | R | authz:858 |
| activation brief | N | A | M | R | R | R | R | R | A | R | authz:864; journal guard below |
| activation list | N | A | A | R | R | R | R | R | A | R | authz:864 |
| activation show | N | A | A | R | R | R | R | R | A | R | authz:864 |
| activation start | N | A | A | R | R | R | R | R | R | R | authz:864 |
| activation stop | N | A | A | R | R | R | R | R | R | R | authz:864 |
| activation hand-up | N | V | V | R | R | R | R | R | R | R | authz:864 |
| activation end | N | V | V | R | R | R | R | R | R | R | authz:864 |
| activation compact-note | N | A | A | R | R | R | R | R | R | R | authz:864 |
| activation restore | N | V | V | R | R | R | R | R | R | R | authz:864 |
| activation restored | N | V | V | R | R | R | R | R | R | R | authz:864 |
| activation cost | N | A | A | R | R | R | R | R | A | R | authz:864 |
| improve inputs | N | A | A | R | R | R | R | R | R | R | authz:864 |

V means an activation-bound token, not simply an administrator supplying its id.
The Admin V cells therefore do not grant ordinary Admin an activation identity.
Likewise M on activation brief captures the journal restriction, not a claim that
all activation metadata is role-private.

### Credentials — shown admission

| Command | O | A | R | L | W | RW | RJ | HJ | OT | U | Check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| token issue | N | A | R | R | R | R | R | R | R | R | authz:923; token handler narrows kinds |
| token list | N | A | R | R | R | R | R | R | R | R | authz:923 |
| token revoke | N | A | R | R | R | R | R | R | R | R | authz:923 |
| token rotate | N | A | S | R | S | S | R | R | S | R | authz:923; requires presented rotatable token |
| owner enroll | N | A | R | R | R | R | R | R | R | R | authz:981 |
| owner list | N | A | R | R | R | R | R | R | R | R | authz:981 |
| owner revoke | N | A | R | R | R | R | R | R | R | R | authz:981 |
| push rotate | N | A | R | R | R | R | R | R | R | R | authz:989 |
| gh-token | N | G | G | G | G | G | R | R | R | R | authz:931; permission/scoping ledger below |

Token rotate's Admin A does not rotate an unspecified token: the handler needs a
valid presented Role, Worker or Owner token. Issue/list/revoke always require
Admin (`yard/src/service/tokens.rs:34`). Only Role, Worker and Owner kinds can be
issued by that command; lane/reviewer/helper credentials are minted internally.

## Downstream scope ledger

These checks supplement every corresponding matrix cell. **Shown** below means
the named restriction was read in the execution path. Restrictions labelled
**suspected** are not asserted as effective until the indicated remaining trace
or fixture settles them; admission evidence alone is insufficient.

| Scope | Restriction and evidence | Evidence still needed |
|---|---|---|
| T / H | **Shown** lane run/unpark/adopt use token ticket, worker held reads live claim, close also needs merged; authz:198, authz:230, authz:351, authz:417. `--holder` is Admin-only. | **Suspected** completion under concurrent claim changes outside on mode; a scoped service fixture should change the claim between checks. |
| lane unpark reasons | **Shown** six reasons in authz:88: job_failed, merge_conflict, ci_failed, head_moved, pass_failed, merge_refused. | Identities table lists five; see comparison below. |
| S job end | **Shown** service extracts lane/reviewer ticket and token job (`yard/src/service/server/commands.rs:994`); store requires exact job key, matching ticket, running state, valid form, and no replaced verdict (`yard/src/store/handoffs.rs:966`). Same result replay is idempotent, not a grant to replace it. | Live token issuance/lifetime evidence unavailable. |
| S slots | **Shown** caller construction and own-job/owned-key checks (`yard/src/service/slot.rs:282`, `yard/src/service/slot.rs:309`, `yard/src/service/slot.rs:331`); take-run validates running lane/helper job and host, reviewer copy-back disabled (`yard/src/service/slot.rs:105`). | Worker held permission is absent, finding F9. |
| X helpers | **Shown** activation/chief/owner caller classification and start restrictions (`yard/src/service/server/commands.rs:652`, `yard/src/service/server/commands.rs:1537`); wait/output/kill check caller role or named owner, Admin exception (`yard/src/service/server/commands.rs:832`, `yard/src/service/server/commands.rs:884`, `yard/src/service/server/commands.rs:965`). Output uses retained manifest entries. | **Suspected** full filesystem/staging confidentiality without live OS isolation evidence; artifact/subprocess boundaries are inventoried below. |
| P bundles | **Shown** only workflow_edit park's taker; Admin stands in only for owner's park or a taker without its own bound uid (`yard/src/store/workflow_edits.rs:498`). Runner snapshot must match held commit before recording (`yard/src/service/server/client.rs:19`). | Live role token uid bindings unavailable. |
| G approval | **Shown** second-review role (or Admin), current pushed head and transaction (`yard/src/cli.rs:2534`). Shared role admission is not approval by any role. | No live PR/head evidence inspected. |
| G settings | **Shown** repo ownership check (`yard/src/settings/repo.rs:71`), owner/admin/chief-set overlapping key locks (`yard/src/store/settings.rs:147`), exact decision-needed and transactional approval path (`yard/src/settings/approval.rs:8`). | **Suspected** every configured dynamic key matches policy until the remaining settings-key inventory is compared; this audit does not change any key. |
| pause/resume | **Shown** global setter protection and owner pause restriction (`yard/src/service/server/commands.rs:250`). Repo pause overwrite is explicitly allowed in `yard/docs/contracts.md:179`, not evidence of bypassing the global rule. | Owner-supplied live setter evidence only if diagnosing an actual refusal. |
| B edits/withdraw | **Shown** own sender, revision and protected-post checks (`yard/src/store/posts/edits.rs:43`); withdrawal requires own waiting root question to owner (`yard/src/store/posts/topics.rs:966`). | **Suspected** owner-token qualifying question reachability, finding F6. |
| B other board actions | **Shown** shared role/lane board admission and caller attribution (`yard/src/cli.rs:2082`, authz:784). | **Suspected** end-to-end read/resolve/react topic restrictions until each board store operation is traced; compare `yard/docs/contracts.md:309` and console-api board rules. No private-thread isolation beyond the read guards is inferred. |
| W channel/topic/shelf | **Shown** channel write denial to jobs/workers and role admission (authz:1161, authz:751, authz:657). | **Suspected** exact opener, triage-role, placement and shelf ownership enforcement; finish store-level trace with channel and topic fixtures before treating A as completion. |
| F files | **Shown** removed/unattached/expired uploads filtered at read (`yard/src/store/files.rs:843`); role removal limited to own post/upload (`yard/src/store/files.rs:896`); client file get writes locally (`yard/src/cli.rs:1073`). | **Suspected** full begin/chunk/end ownership and cleanup race behavior until `yard/src/store/files.rs:1007` onward is traced; no claim that chunk ids are public. |
| M memory | **Shown** commitments/lessons require matching role or fact lookup; failed facts refuse (authz:199, authz:805, authz:821). | No live memory rows read. |
| E entries | **Shown** scope parse and may_write_entry admission (authz:672); scoped entry handler uses configured repo role (`yard/src/cli/entry.rs:128`). | **Suspected** full version-history/write behavior until `yard/src/store/entries.rs:168` onward is traced; not claimed as a newly found gap. |
| J sessions | **Shown** role reader excludes another role's old dm; lane requires author-side scoped job, own non-outside ticket; SQL filters precede loading (`yard/src/store/session_read.rs:76`, `yard/src/store/session_read.rs:161`, `yard/src/store/session_read.rs:226`, `yard/src/store/session_read.rs:261`). Job shows strip tool results. | **Shown:** search uses the same session reader and SQL visibility filters (`yard/src/store/session_read.rs:327`). New Direct threads are not assumed to retain old-dm secrecy. |
| session reset | **Shown** role's own session, or any lane-kind session; owner/Admin any (`yard/src/store/sessions.rs:615`). | No reset performed. |
| journals | **Shown** activation token required except chief (`yard/src/store/journal.rs:134`); list/show/open enforce own role, owner/Admin any (`yard/src/store/journal.rs:237`). Another role's brief cannot bypass open_journal. | No live journals read. |
| Q query | **Shown** lookup reader refuses job identities; readonly SQLite connection, select-only authorizer, identity-table denylist and guarded views (`yard/src/store/search.rs:308`, `yard/src/store/search.rs:400`, `yard/src/store/search.rs:512`, `yard/src/store/search.rs:623`, `yard/src/store/search.rs:645`). Deadline bounds caller wait, not guaranteed thread termination. | **Suspected** runtime resource containment and every alias branch; no load experiment permitted. |
| Q search | **Shown** role/admin/owner admission and lookup reader (authz:885, `yard/src/store/search.rs:400`). | **Suspected** all FTS result redaction until search implementation is traced; compare roles section 10, especially recorder-only decisions. |
| V activations | **Shown** restore/restored/hand-up/end require caller_activation (`yard/src/cli/activation.rs:241`, `yard/src/cli/activation.rs:368`, `yard/src/cli/activation.rs:397`, `yard/src/cli/activation.rs:426`). List/show/cost are not own-role-only (`yard/src/cli/activation.rs:294`). | **Suspected** every start/stop/subject transition beyond shared admission until activation store handlers are traced. |
| L ledger | **Shown** measure/outcome call check_chair (`yard/src/store/standup.rs:1656`, `yard/src/store/standup.rs:1670`, `yard/src/store/standup.rs:1743`); exact configured chair equality, with no blanket Admin exception. | **Suspected** complete chair configuration derivation; L does not let ordinary Admin impersonate the chair through shared claimed-name checking. |
| G report | **Shown** configured report owner or Admin before checked body is stored (`yard/src/cli/report.rs:48`). | Report body is retained free text, not an authority grant; unknown-secret handling and display fixtures remain suspected (see secret inventory). |
| D charter | **Shown** configured target, authority-file exclusion, unreplaced ratified decision, separate proposer/target/ratifier and caller equals ratifier (`yard/src/cli/roles/charter.rs:36`). | **Suspected** complete fixed-section/diff/file replacement correctness until apply_locked is traced; no charter changed. |
| D decisions | **Shown** only roles admitted for owner-session records and use/end (authz:480); roles do not become passkey Owner. | **Suspected** complete keep-list state/life enforcement until decision store traces are completed; identities section 4a, not the old table alone, owns this behavior. |
| G gh-token | **Shown** role needs repo naming it (chief any configured repo), workflows grant explicitly requested; lane own repo; review worker requires receipt/job/repo fact; workers/Admin configured repo (authz:931). Role/worker/Admin conductor set versus lane/review-worker contents-read set (authz:1003). | **Suspected** full issuance/receipt lifecycle and effective live installation permissions; obtain owner evidence, not a credential dump. |

## Off/warn overlay and local authority

**Shown:** `always_applied` is an explicit list, not “all commands that write”
(authz:1219). It includes credential management, jobs, operations/deploy, config,
review, checks, settings, roles, files, journals, SQL/history reads and newer
writes. Legacy ticket changes and other unlisted operations can log a refusal
and continue (`yard/src/service/server.rs:678`). Helper identity refusals remain
hard even for such legacy operations. Reviewer and owner allowlists are hard
before that loop; finding F3 is a misclassified allowed variant, not the absence
of the owner gate. Bad-token migration behavior is not proof that bearer access
works without a token: bearer resolution has its own gate.

The commands below do not gain service data just because they parse locally.
The local/direct paths depend on OS permissions and the client delegated filter;
backup reads additionally authenticate a live role token against the copy.
**Shown dispatch**, **suspected complete OS confinement** without deployment
evidence. These are separate authority boundaries, not grants from the service
matrix.

| Local command/mode | All caller/token kinds | Check / data boundary |
|---|---|---|
| guide | A, public built-in text | `yard/src/cli.rs:994` |
| pipeline show | OS-readable config plus built-in definitions; no daemon token | `yard/src/cli.rs:1015` |
| pipeline check, file only | OS-readable supplied file; against-open uses service matrix | `yard/src/cli.rs:994` |
| card check | OS-readable local input; no daemon call | `yard/src/cli.rs:1019` |
| config check | OS-readable candidate config/against file | `yard/src/cli.rs:1025` |
| credential get | Git HTTPS request for a configured repo; uses an already-held Git token if supplied, otherwise gh-token with the caller's credential | **shown** `yard/src/cli/credentials.rs:12`, `yard/src/cli/credentials.rs:91`; client delegated filter still precedes this |
| credential store / erase | No output and no token lookup, client protocol no-op | **shown** `yard/src/cli/credentials.rs:103` |
| --direct with any supported command | OS-readable/writable live store and config; no shared authz guard | `yard/src/cli.rs:1043`, `yard/src/cli.rs:1594`, `yard/src/cli.rs:1725` |
| --backup with supported reads | OS-readable copy AND a live, uid-matching role token found in that copy; owner/job/worker tokens refused; writes and other reads refused before open | **shown** `yard/src/cli/backup.rs:42`, `yard/src/cli/backup.rs:211`, `yard/src/cli/backup.rs:249`; readonly store and caller's journal filtering |
| help / --help / version | A, public parser/build metadata | `yard/src/main.rs:39`, `yard/src/cli.rs:252` |
| doctor | Local diagnostic authority; may consult configured services | `yard/src/cli/doctor.rs:1398`; **suspected** all probes and redaction until diagnostic trace |
| check-perms | OS account/path inspection; no token-based elevation | `yard/src/cli/check_perms.rs:415`; **suspected** every reported path until full inspector trace |
| worker | Worker process configuration/credential, not a general CLI token grant | `yard/src/main.rs:51`, `yard/src/worker/mod.rs:468`; **suspected** separate worker protocol review |
| runner | Local runner process/OS boundary, not shared CLI admission | `yard/src/main.rs:60`, `yard/src/worker/runner.rs:1277`; **suspected** complete protocol/path restriction trace |
| bench run | Local Python program/process authority | `yard/src/main.rs:79`; **suspected** complete file/subprocess data-flow |
| supervise / slot-guard / migrate-copy | Internal process entry points; OS boundary, not public service commands | `yard/src/main.rs:39`; **suspected** dedicated internal-protocol review |

**Shown:** `YARD_DELEGATED` is a client read/write filter, not proof of a principal
(`yard/src/cli.rs:802`). Its checks run before direct/backup and token lookup.
A real helper token also meets server enforcement; an environment variable alone
must not be counted as isolation from OS-readable files or other processes.

## Comparison with owning documents

### Excess permissions

- **Shown, conditional:** finding F3 contradicts `identities.md:29` in off/warn.
  The public summary is limited to a role-status write misclassified as a read;
  no claim of passkey/keep-list escalation follows from it.
- **Shown, conditional:** finding F5 permits an unbound review-worker token on
  bearer transport despite the socket-only identity row. This is distinct from
  the documented network exception for activation-bound role credentials.
- **Suspected:** finding F6 admits a card write contrary to that same owner-token
  promise. The sender-qualified reachable state has not been established.
- **Shown policy drift; intended permission unresolved:** lane bare unpark
  includes `merge_refused` in addition to the five reasons in the identities
  command table (`yard/docs/design/identities.md:95`, authz:88).
  `yard/docs/design/parks.md:124` assigns merge_refused to the repo role, but
  assignment of a taker alone does not settle whether a lane may lift it.
  Smallest resolution is to compare the merge-refused pipeline contract before
  widening or removing access; a service fixture should hold lane identity,
  own ticket and reason constant. This is not labelled a live bypass.
- **Not counted as excess:** off/warn legacy behavior itself is explicitly
  documented in identities section 2. Owner-session answers by roles are
  explicitly authorized by section 4a (`yard/docs/design/identities.md:826`),
  including recording attribution and keep-list confirmation rules. They are
  not equivalent to a signed console answer.

### Missing permissions / capabilities

- **Shown:** worker held-ticket `slot run` is absent (finding F9), compared with
  `yard/docs/design/identities.md:84`. Both admission and slot caller construction
  refuse it, so this is not merely one misleading error message.
- **Shown:** broad owner-token role-read promise versus omitted entry reads,
  topic list, deploy pick/status and job show (finding F8). Read permission must
  be reconciled per leaf, not by granting mixed enums.
- **Shown:** the broad “Admin can do everything the CLI does except record an
  owner answer” wording (`yard/docs/design/identities.md:19`) has further code
  exceptions: Admin cannot run helper jobs (explicitly amended at line 31),
  write role picture/name, apply a charter, write a journal, or update a role's
  status under on-mode claimed-name enforcement. The matrix records these
  rather than treating Admin as an unrestricted token. Some are explicit
  owner-only or role-only safeguards, not recommendations to widen access.
- **Shown implementation, suspected wording gap:** helper read policy is narrower
  than the generic text in identities section 2 and roles helper discussion;
  the admission test deliberately confirms the narrow policy (finding F7).
- **Shown:** restart-role always returns an error after admission (finding F10).
- **Shown intentional distinction, not a missing command:** identities' worker
  ticket-new row says flake/host tickets, but code explains that the conductor
  files those internally because CLI new cannot establish purpose (authz:222).
  Do not repair this by granting arbitrary worker ticket creation.

### Agreements and remaining comparison limits

- **Shown agreement:** `roles.md:1521` own-role journals and chief-only
  outside-activation add match the journal checks; `roles.md:1591` lookup
  identity-table exclusion and guarded views match the SQL path.
- **Shown agreement:** contracts' author-only protected post edits match
  `yard/src/store/posts/edits.rs:43`. Revision conflict and ownership are store
  restrictions, not merely the broad shared board grant.
- **Shown agreement:** contracts' per-repo pause replacement is deliberately
  different from global setter protection (`yard/docs/contracts.md:179`).
- **Shown agreement at admission, suspected full completion:** repo-role settings,
  second-review approvals, charter ratifier separation and helper ownership have
  downstream checks, listed above. The remaining traces are not silently marked
  safe by the table's A cells.
- **Not present in the command enum:** repo-add/repo-policy draft commands are
  marked not built in identities. Their absence is not a false refusal in an
  implemented CLI. This snapshot does not evaluate future multi-user or rental rules.

## Console HTTP matrix

Console citations in this section use the inspected commit above. Abbreviations
are repo-relative: `http:N` = `yard/src/service/console.rs:N`; `pk:N`,
`wr:N`, `act:N`, `file:N`, `push:N`, `sess:N`, `set:N` respectively mean
`yard/src/service/console/{passkey,writes,actions,files,push,sessions,settings}.rs:N`.
The O/A/R/L/W/RW/RJ/HJ/OT/U columns retain the caller kinds above. O now means
an established owner console session, cookie or bearer, not possession of a
passkey without signing in. R means a **running activation's** role bearer;
ordinary bound role credentials cannot resolve over HTTP. Admin has no HTTP
peer-uid identity. Someone with Admin OS authority can obtain other credentials,
but that is not an Admin grant in this matrix. No off/warn overlay widens the
console session gates; `/v1/command` retains the command overlay.

### Shared checks and cell meanings — shown

- **G**, all routes except command: accepted Host first (`http:519`), then
  bearer precedence over cookie (`http:507`). Non-read cookie requests require
  accepted Origin; no CORS preflight is granted (`http:558`, `pk:630`). Bearer
  requests skip Origin, not authentication. On non-API-read, non-session-log
  paths an explicitly supplied bearer must be a live console session (`http:530`,
  `pk:420`), even for otherwise public assets/auth routes. Thus public A cells
  mean an anonymous request or no incompatible Authorization header.
- **B**, ordinary GET/HEAD `/api/` reads: live owner session or resolved Role
  bearer (`http:545`, `pk:438`). Other valid token kinds get 403; missing or
  invalid credentials get 401. No token in a cookie acts as a role credential.
  HEAD uses the GET authorization and construction path but emits no body
  (`http:580`). Every A is admission, not guaranteed object existence.
- **S**, session-tier writes: G plus live console session and configured passkey
  support (`http:622`, `pk:475`). Tokens cannot substitute for that session.
  **K**, one-use tier: S plus request/session-bound challenge; with signed writes
  on, a fresh verified assertion is required; off, a one-use challenge still is
  (`pk:500`). Consumption and write share the transaction (`pk:235`, `http:1158`).
  Neither a passkey alone nor a session alone satisfies K. The tier is selected
  from path/body/stored question, not a client declaration (`pk:333`).
- **J**, session-log reads: independently resolve owner session or bearer, pass
  actor and job scope into the store (`sess:104`); store reader policy applies
  (`yard/src/store/session_read.rs:157`). Owner/owner token see all; role excludes
  other roles' standing DMs; lane requires an author-side job on its own ticket,
  excludes outside/review runs and filters events/tool results (`session_read.rs`
  in that directory, lines 56, 119, 201). Worker/reviewer/helper identities refuse.
- **P**, public credential bootstrap, not general authority: G plus the proof
  specified in the row. U can attempt it but succeeds only with that proof.
  **R** always means refused for that credential alone; the row/shared citation
  covers every cell. Public assets do not confer private data access.
- Shared bounds: head/body and deadlines (`http:46`, `http:356`), separate command,
  request and heavy-read caps (`http:445`); unknown API writes get 404 before
  credentials (`http:524`), unknown reads still meet B, unsupported methods get
  405 (`http:733`). `/api/test/write` is test-only (`http:635`), not production.

### Reads, assets, bootstrap and command transport

All rows are **shown admission**. Ordinary read handlers use an unscoped store
(`http:1248`); this table does not silently claim caller filtering inside them.
Grouped GET/HEAD spelling denotes two methods of the same route, not two grants.

| Method and route | O | A | R | L | W | RW | RJ | HJ | OT | U | Shared / route-specific check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| GET/HEAD `/` | A | A | A | A | A | A | A | A | A | A | G; static moved-page, http:746 |
| GET/HEAD `/.well-known/apple-app-site-association` | A | A | A | A | A | A | A | A | A | A | G; extra rp-id Host exception, http:514,996 |
| GET/HEAD `/enrol` | A | A | A | A | A | A | A | A | A | A | G; page only, http:748 |
| GET/HEAD `/enrol.js` | A | A | A | A | A | A | A | A | A | A | G; http:749 |
| GET/HEAD `/origin.js` | A | A | A | A | A | A | A | A | A | A | G; http:750 |
| GET/HEAD `/viewer.js` | A | A | A | A | A | A | A | A | A | A | G; http:751 |
| GET/HEAD `/pause.js` | A | A | A | A | A | A | A | A | A | A | G; script only, act:100 |
| GET/HEAD `/pause` | A | R | R | R | R | R | R | R | R | R | G; live session else 401 sign-in page, act:104 |
| GET/HEAD `/files/{id}` | A | R | R | R | R | R | R | R | R | R | G; session and readable_file as owner, file:125,238 |
| GET/HEAD `/auth/origin` | A | A | A | A | A | A | A | A | A | A | G; configuration origin only, pk:664 |
| POST `/auth/enrol/options` | P | P | P | P | P | P | P | P | P | P | G; JSON, configured RP, live one-time enrolment code, pk:605,680 |
| POST `/auth/enrol` | P | P | P | P | P | P | P | P | P | P | G; code/state and registration, consume code, pk:703 |
| POST `/auth/login/options` | A | A | A | A | A | A | A | A | A | A | G; configured RP/registered passkeys, challenge only, pk:756,786 |
| POST `/auth/login` | P | P | P | P | P | P | P | P | P | P | G; fresh sign-in proof; cookie or app token, pk:790 |
| POST `/auth/logout` | A | A | A | A | A | A | A | A | A | A | G; ends only presented session, no credential is harmless, pk:846 |
| POST `/auth/challenge` | S | R | R | R | R | R | R | R | R | R | G; live session, challenge for specified request only, pk:869 |
| POST `/v1/command` | R | R | CLI | CLI | CLI | CLI | CLI | CLI | CLI | R | Command-specific matrix/overlay above (CLI means only that caller's allowed leaves); bearer only, JSON, no body token, http:481,1010; role is activation only; no Host/Origin/session gate |
| GET/HEAD `/api/system` | A | R | A | R | R | R | R | R | R | R | B; http:753,1281 |
| GET/HEAD `/api/status` | A | R | A | R | R | R | R | R | R | R | B; http:763,1270 |
| GET/HEAD `/api/settings` | A | R | A | R | R | R | R | R | R | R | B; http:764; set:73 |
| GET/HEAD `/api/activity` | A | R | A | R | R | R | R | R | R | R | B; http:770 |
| GET/HEAD `/api/tickets` | A | R | A | R | R | R | R | R | R | R | B; parsed filter, http:778 |
| GET/HEAD `/api/tickets/{id}` | A | R | A | R | R | R | R | R | R | R | B; ticket id, http:890 |
| GET/HEAD `/api/roles` | A | R | A | R | R | R | R | R | R | R | B; configured names, http:782 |
| GET/HEAD `/api/roles/{name}` | A | R | A | R | R | R | R | R | R | R | B; configured names, http:918 |
| GET/HEAD `/api/roles/{name}/activations` | A | R | A | R | R | R | R | R | R | R | B; days/name, http:898 |
| GET/HEAD `/api/rounds` | A | R | A | R | R | R | R | R | R | R | B; days, http:787 |
| GET/HEAD `/api/reports` | A | R | A | R | R | R | R | R | R | R | B; range/repo, http:797 |
| GET/HEAD `/api/reports/standing` | A | R | A | R | R | R | R | R | R | R | B; optional repo, http:808 |
| GET/HEAD `/api/needs-you` | A | R | A | R | R | R | R | R | R | R | B; http:826 |
| GET/HEAD `/api/search` | A | R | A | R | R | R | R | R | R | R | B; query parser, http:829 |
| GET/HEAD `/api/inbox` | A | R | A | R | R | R | R | R | R | R | B; owner view, http:848 |
| GET/HEAD `/api/recent` | A | R | A | R | R | R | R | R | R | R | B; parsed query, http:855 |
| GET/HEAD `/api/topics` | A | R | A | R | R | R | R | R | R | R | B; parsed query, http:865 |
| GET/HEAD `/api/topics/{id}` | A | R | A | R | R | R | R | R | R | R | B; id and optional search, http:956 |
| GET/HEAD `/api/direct/{role}` | A | R | A | R | R | R | R | R | R | R | B; role/before, http:935 |
| GET/HEAD `/api/posts/{id}/history` | A | R | A | R | R | R | R | R | R | R | B; history id, http:952 |
| GET/HEAD `/api/general/shelf` | A | R | A | R | R | R | R | R | R | R | B; http:875 |
| GET/HEAD `/api/works/{slug}/shelf` | A | R | A | R | R | R | R | R | R | R | B; one slug segment, http:910 |
| GET/HEAD `/api/direct/{role}/shelf` | A | R | A | R | R | R | R | R | R | R | B; role, http:925 |
| GET/HEAD `/api/nav` | A | R | A | R | R | R | R | R | R | R | B; http:878 |
| GET/HEAD `/api/pictures/{name}` | A | R | A | R | R | R | R | R | R | R | B; picture or close-up (`small=1`) existence/cache hash, http:1222 |
| GET/HEAD `/api/files/{id}` | A | R | A | R | R | R | R | R | R | R | B; readable_file as owner; text redirects unless framed, file:125,202 |
| GET/HEAD `/api/files/{id}/text` | A | R | A | R | R | R | R | R | R | R | B; text kinds only, file:171 |
| GET/HEAD `/api/push` | A | R | A | R | R | R | R | R | R | R | B; public key/device metadata, push:116 |
| GET/HEAD `/api/tickets/{id}/sessions` | J | R | J | J | R | R | R | R | J | R | J; sess:38,158 |
| GET/HEAD `/api/sessions/{run}/events` | J | R | J | J | R | R | R | R | J | R | J; positive run/after, sess:48,165 |
| GET/HEAD `/api/sessions/search` | J | R | J | J | R | R | R | R | J | R | J; nonblank q/limit, sess:39,185 |

### Console writes

Every row below is **shown admission**: O has the indicated tier; **each of
A/R/L/W/RW/RJ/HJ/OT/U is R** by G/S/K above, except the explicitly public blocked
report. This factored nine-column vector applies separately to every row; it
is not an inference from CLI permissions. Store completion is **suspected**
unless stated below: settle with the named handler's store checks and a fixture
for the intended object/state. This avoids marking all downstream scope safe
merely because owner admission was read. `wr:110` inventories the write paths;
`http:648–731` dispatches methods, including DELETE variants.

| Method and route | O | A/R/L/W/RW/RJ/HJ/OT/U | Route-specific check or downstream ledger |
|---|---|---|---|
| POST `/api/topics` | S | R each | wr:770; open_write, role/channel validation |
| POST `/api/app-reports` | S | R each | wr:771; app_report_write, yardd attribution, configured reports channel |
| POST `/api/works` | S | R each | Session write; legacy keeper ignored |
| POST `/api/works/{slug}` | S | R each | Session write; legacy keeper ignored |
| POST `/api/works/{slug}/hidden` | S | R each | wr:815; hidden_write as owner |
| POST `/api/topics/{id}/place` | S | R each | wr:773; place_write as owner |
| POST `/api/topics/{id}/subscribe` | S | R each | wr:834; owner subscription |
| POST `/api/topics/{id}/unsubscribe` | S | R each | wr:839; owner subscription |
| POST `/api/topics/{id}/seen` | S | R each | wr:864; owner read marker |
| POST `/api/topics/{id}/unread` | S | R each | wr:887; standing-thread restriction |
| POST `/api/seen?in={channel}` | S | R each | http:708; wr:905,918; owner markers, special inbox through/mark |
| POST `/api/topics/{id}/title` | S | R each | wr:808; title validation, rename as owner |
| POST `/api/topics/{id}/summary` | S | R each | wr:774; summary limits/owner attribution |
| POST `/api/topics/{id}/reply` | S | R each | wr:933; reply_write; off-mode yes/no keep-list answer is documented, not a signed grant |
| POST `/api/questions/{id}/answer` | S/K | R each | pk:398; K for stored keep-list question; wr:934 |
| POST `/api/questions/{id}/close` | S | R each | wr:935; close_write; no approval grant |
| POST `/api/roles/{name}/notes` | S | R each | wr:936; known role; post as owner |
| POST `/api/posts/{id}/edit` | S | R each | wr:845; store edit_post with OWNER and revision |
| POST `/api/posts/{id}/reactions` | S | R each | wr:854; owner reaction |
| DELETE `/api/posts/{id}/reactions` | S | R each | http:722; wr:859; remove owner's reaction |
| POST `/api/tickets/{id}/unpark` | K | R each | pk:394; http:1135,1158; workflow snapshot rechecked inside write |
| POST `/api/tickets/{id}/park-move` | K | R each | pk:394; wr:957; configured target/owner move |
| POST `/api/decisions/{id}/retract` | S | R each | wr:974; store retract_decision as owner |
| POST `/api/decisions/{id}/confirm` | K | R each | pk:394; wr:992; store confirm_decision as owner |
| POST `/api/decisions/{id}/end` | S | R each | wr:1010; store end_decision as owner |
| POST `/api/needs-you/dismiss` | S | R each | wr:825; owner dismiss_alerts |
| POST `/api/general/shelf` | S | R each | wr:817; shelf::put |
| POST `/api/works/{slug}/shelf` | S | R each | wr:817; shelf::put |
| POST `/api/direct/{role}/shelf` | S | R each | wr:818; shelf::put |
| POST `/api/shelf/{id}/pin` | S | R each | wr:822; shelf::pin |
| DELETE `/api/shelf/{id}` | S | R each | http:725; wr:823; shelf::remove |
| POST `/api/picture` | S | R each | shown owner fixed in handler; bytes/type/store limits, http:1175 |
| DELETE `/api/picture` | S | R each | shown owner fixed in handler, http:1207 |
| POST `/api/files` | S | R each | shown upload attributed OWNER, limits/name, file:59 |
| DELETE `/api/files/{id}` | S | R each | file:101; remove_file as OWNER |
| POST `/api/files/blocked` | A | A each | shown public exception before admit; G but no Origin/session, http:617,563; bounded parsed report only, file:288 |
| POST `/api/settings` | S | R each | set:100; supported setting/why via settings::set as OWNER |
| POST `/api/passkeys/{id}` | S | R each | shown rename/remove, not enrolment; last credential protected, set:152,195 |
| POST `/api/push/subscriptions` | S | R each | push:95; APNs kind/body and device binding |
| DELETE `/api/push/subscriptions/{id}` | S | R each | shown removal scoped OWNER, push:87 |
| POST `/api/push/settings` | S | R each | push:105; switches_body |
| POST `/api/push/test` | S | R each | push:98; JSON; queues notification test |
| POST `/api/actions/pause` | K | R each | act:212; owner global/repo pause |
| POST `/api/actions/resume` | K | R each | act:238; pause replacement/resume rules |
| POST `/api/actions/stop-lane` | K | R each | act:145,165,266; deploy fence and stop snapshot |
| POST `/api/actions/restart-role` | K | R each | shown configured role then always 409, act:316; finding F10 |
| POST `/api/actions/restart-workers` | K | R each | act:145,326; deploy fence, send after commit |

### Console policy comparison: separate excess and missing lists

- **Excess — suspected comparison, not established bypass:** activation readers
  use owner-oriented ordinary HTTP views, including Direct, inbox and files
  (`http:935`, `http:848`, `file:136`), unlike caller-aware CLI/session readers.
  `console-api.md:46` explicitly permits activation reads; the narrower private
  standing-session rule is implemented in J (`contracts.md:154`; roles' lookup
  discussion at `roles.md:1589` is also caller-scoped). Determine whether any returned field is meant to be
  private to another role before calling this an excess permission. Settle by
  tracing Direct/search/settings serializers against identities section 4a and
  roles' standing-topic policy, with two synthetic role fixtures. No outsider
  reachability or exposed secret is claimed; the secret inventory below distinguishes persistence from disclosure.
- **Excess — no new shown policy mismatch:** public assets/auth bootstrap are
  not authorization to act as owner; enrolment needs its separate code, login
  needs its proof, and the blocked-report exception changes only telemetry.
  Session-tier settings/passkey removal and off-mode approvals are documented
  (`identities.md:672`, `console-api.md:817`), not silently upgraded to signed.
- **Missing — shown:** console restart-role is admitted but never implemented
  (`act:316`), extending finding F10 against `identities.md:107` to HTTP.
- **Missing — intentional, not a recommended widening:** owner token is refused
  ordinary HTTP reads/writes but accepted as All in J; its documented role-like
  reads are CLI permissions, not console Owner equivalence (`identities.md:29`,
  `pk:438`, `sess:104`). Admin/ordinary role tokens have no HTTP identity grant;
  activation exception must be kept distinct (`identities.md:227,235`).
- **Agreement / limits:** owner answer and K require console session proof,
  unlike socket attribution (`identities.md:19,661`); protected post edits reuse
  author/revision store enforcement (`contracts.md:317`, `wr:847`). Stop/restart
  external effects retain deploy fencing (`act:145`); unpark rechecks workflow
  state (`http:1158`). These gates do not establish every downstream store rule.
  No live origin, proxy, signed-writes value, session lifetime or credential
  inventory was inspected. Ask the owner for redacted effective values and
  forwarding/isolation evidence; never infer internet exposure from a listener.


### Finder addition at the inspected commit

**Shown:** `find` checks service admission before local model work; internal record and list use the same caller identity, and ordinary callers list only their own uses (`yard/src/cli.rs:1044`, `yard/src/cli/find.rs:96`, `yard/src/store/finds.rs:88`). The question is passed on stdin, the clone source check confines file references, and the result record is not a new read credential. Actual harness tool enforcement and child environment confinement remain **suspected**, with inert fixtures specified in the flow inventory.

## External-text inventory: source to sink

This inventory covers the identified Yard ingress families, not the internal
behavior of an independently installed model harness. **Shown** here means the
named source-to-sink assembly was read, not that a model obeys a trust label.
For each row, authority still comes from the caller matrix and OS boundary.

| Input and route | Sinks, quoting and limits | Evidence and remaining proof |
|---|---|---|
| GitHub issue title/body and initial comments | Import stores original text in tickets/archive; it derives plan/rulings from comments and marks outside authors. Plan/ruling excerpts are capped at 6,000/2,000 bytes on UTF-8 boundaries, with a source URL suffix; those are not whole-issue/archive limits. | **Shown:** `yard/src/import.rs:24`, `yard/src/import.rs:263`, `yard/src/import.rs:420`, `yard/src/import.rs:889`. **Suspected:** effective live team-login configuration; obtain redacted membership policy, not private issue text. |
| Polled comments and issue edits | Outside comments become attributed triage notices (login, source URL, body); pre-triage edits mark the ticket outside; replaced text is retained. Service-authored delivery is not trusted authorship of its embedded excerpt. | **Shown:** `yard/src/sync.rs:382`, `yard/src/sync.rs:739`, `yard/src/sync.rs:777`, `yard/src/sync.rs:799`. A synthetic poll fixture should preserve outside provenance across edit/archive/notice. |
| Ticket, amendment, review and CI text in lane prompts | Title/body are concatenated into ticket text; restore/news briefs add amendments and findings. CI excerpts use a 200-line tail and Markdown framing, not instruction isolation; a line limit is not a byte limit. | **Shown:** `yard/src/conductor/drive/forms.rs:11`, `yard/src/conductor/drive/forms.rs:39`, `yard/src/conductor/drive/forms.rs:76`, `yard/src/conductor/drive/forms.rs:149`. **Suspected:** a model's response to misleading source prose; test prompt structure with inert fixtures, not a live action. |
| Posts, triage and carried context in role activations | Activation assembly reads configured authority/charter and builds source context separately. `plain` escapes special post-heading and fixed-boundary spellings; `hold` enforces a UTF-8 byte budget. This protects prompt structure, not every imperative sentence. | **Shown:** `yard/src/activations/brief.rs:18`, `yard/src/brief.rs:869`, `yard/src/brief.rs:900`. F14 applies to summaries and carried/restored context too; provenance-preservation across every summary needs a synthetic fresh/resumed/restore fixture. |
| Check output and model output reused for repair | Check logs are read from a canonical path inside state; the whole file is read, then the last 200 lines plus failed-test scan blocks are selected. Repair substitution is a sequence of textual replacements; final prompt fill is single-pass. Neither isolates instructions in the inserted text. The log can therefore contain untrusted Markdown and secrets despite a bounded line excerpt. | **Shown:** `yard/src/ports/job_runner/live/record.rs:135`, `yard/src/ports/job_runner/live/record.rs:141`, `yard/src/ports/job_runner/live/record.rs:197`, `yard/src/ports/job_runner/live/record.rs:215`, `yard/src/ports/job_runner/live/record.rs:243`, `yard/src/ports/job_runner/live/launch.rs:263`. F11's fake-output fixture must check the later prompt, not just events. |
| Web pages and tool results | No general Yard page-fetch ingress was identified. Web text reaches the model through its harness/tools and may return as events, final output, posts or files. The session event writer redacts before retaining tool input/result and applies its own caps; those caps do not bound the model provider's original context or raw harness files. | **Shown Yard boundary:** `yard/src/session_log.rs:336`. **Suspected external behavior:** inspect the pinned harness's tool-result transcript with inert web content to establish provenance labels, provider-side caps and resume retention. Do not infer isolation from a configured tool name. |
| Finder questions, clone text and returned sources | Question/context goes to a model on stdin; allowed tools include clone reads and enumerated Yard lookup commands. Answer is limited to 1,500 characters, body to 700 and quote to 160; source checking canonicalizes file paths inside the clone and checks whitespace-normalized quotes. Record pointers are not a grant to read arbitrary files. | **Shown:** `yard/src/cli/find.rs:27`, `yard/src/cli/find.rs:34`, `yard/src/cli/find.rs:410`, `yard/src/cli/find.rs:452`, `yard/src/cli/find.rs:519`. Child pipes are drained before the answer-size check; timeout is 180 seconds, not a pipe-byte budget. Runtime/provider tool enforcement remains **suspected**, requiring an inert finder fixture. |
| Text becoming subprocess/API arguments | Model prompts use stdin; Git uses separate argv, not ticket-body shell concatenation. The configured credential-helper shell fragment quotes paths. GitHub request bodies use JSON serialization and URL components are percent encoded. PR template substitution is textual and single-pass. These prevent particular structural ambiguities, not model-directed tool use or secret disclosure. | **Shown:** `yard/harness/src/process.rs:54`, `yard/src/ports/git/live/plumbing.rs:79`, `yard/src/ports/git/live/plumbing.rs:400`, `yard/src/ports/github/live/request.rs:540`, `yard/src/templates.rs:1`. Configured commands and a model's own tool commands are separate trust boundaries; no blanket shell-safety claim is made. |
| Text becoming paths or artifacts | Worktree location and branch derive from configured repo and numeric ticket, not issue title. Repair log paths are canonicalized. Helper output names must be single entries; no-follow fd-relative opens and identity checks constrain collection, with configured count/byte limits. File content is still untrusted and is not scrubbed merely because the path is confined. | **Shown:** `yard/src/ports/git/live/plumbing.rs:257`, `yard/src/ports/job_runner/live/record.rs:197`, `yard/src/ports/job_runner/live/outputs.rs:15`, `yard/src/ports/job_runner/live/outputs.rs:54`, `yard/src/ports/job_runner/live/outputs.rs:138`. CLI-local filenames remain the local caller's OS authority; upload ownership/races remain explicitly suspected in the scope ledger. |
| Ticket/post/log text displayed in the native app | Shared Markdown rendering uses HTML-as-text and image alt text; ticket prose uses that renderer. Internal links route in-app; other links delegate to the platform. This is not an HTML browser execution path, but an external link remains a user action. | **Shown:** `app/src/ui/links.rs:95`, `app/src/ui/links.rs:115`, `app/src/ui/ticket.rs:577`, `app/src/platform.rs:298`. **Suspected:** accepted URL schemes and platform behavior beneath Rune; inspect the pinned implementation and use an inert scheme/UI fixture. Do not treat a wrapper's comment as proof of scheme filtering. |
| Uploaded text/HTML in the console viewer | Viewer title/name are HTML-escaped and its source is a numeric file route; HTML is intentionally framed with `sandbox="allow-scripts"`, without same-origin permission. CSP limits resources; plain-text and attachment responses differ. Therefore HTML attachments are not universally inert, nor equivalent to app Markdown. | **Shown:** `yard/src/service/console/files.rs:196`, `yard/src/service/console/files.rs:238`, `yard/src/service/console/files.rs:270`, `yard/src/service/console/files.rs:274`, `yard/src/service/console/files.rs:318`. **Suspected:** effective allowed script/resource hosts and browser isolation in the live deployment; inspect redacted settings and an inert sandbox fixture, not a live credential-bearing page. |

## Secret inventory: source to persistence, prompts and transmission

This is an inventory of identified paths, not a claim that every stored byte is
secret-free. Arbitrary passwords may be present in any user/model text; no
source inspection can enumerate unknown live values. A protection marked
**shown** applies to that boundary only. F11–F13 and F16 identify the main gaps.

| Secret source / surface | What the code shows | Unsettled exposure and defensive proof |
|---|---|---|
| Issued Yard role/worker/owner credentials | **Shown:** issuance/rotation intentionally return the fresh plaintext value; stored lookup uses a hash and ordinary token lists omit it (`yard/src/service/tokens.rs:88`, `yard/src/service/tokens.rs:145`, `yard/src/service/tokens.rs:195`, `yard/src/store/tokens.rs:20`). | Shell capture, pasted output or operator logs can retain intended plaintext output. **Suspected actual retention:** use fake credentials in a CLI-output fixture and inspect operator logging policy, never dump live tokens. |
| CLI token source and Git credential protocol | **Shown:** credentials select environment/token-file/client-file sources; token-file failure reports path/OS error. Git helper intentionally emits a password field for the scoped HTTPS exchange (`yard/src/cli/credentials.rs:64`, `yard/src/cli/credentials.rs:81`, `yard/src/cli/credentials.rs:91`, `yard/src/cli/credentials.rs:128`). | This protocol output must not become general logs or prompts. **Suspected:** Git tracing/proxy/tool capture; inspect redacted launch settings and a fake-helper transcript. Quoting paths is not token redaction. |
| Lane/reviewer/helper job credential | **Shown:** dedicated order token and review fetch token are removed when recording inputs (`yard/src/ports/job_runner/live.rs:1221`). Builtin ending writes a private token file, passes its path rather than value in the brief, and tracks failed cleanup (`yard/src/ports/job_runner/builtin.rs:729`, `yard/src/ports/job_runner/builtin.rs:764`, `yard/src/ports/job_runner/builtin.rs:848`, `yard/src/ports/job_runner/builtin.rs:900`). | **Suspected:** live directory/uid access, crash residue, credential lifetime and remote copies. Synthetic crash/restart/cleanup fixtures and operator mode/binding summaries are needed. Dedicated-field exclusion does not cover arbitrary `env` entries. |
| Activation role token in recorded environment | **Shown:** preparation inserts `YARD_TOKEN` into `order.env`, and order serialization retains it despite clearing the dedicated token field (`yard/src/ports/job_runner/live/launch.rs:131`, `yard/src/ports/job_runner/live.rs:1221`). It is later applied to the model command (`yard/src/ports/job_runner/live/runner.rs:400`). | F16: persistence is established; access by another principal is **suspected**. Omit secrets from recorded env and prove the in-memory spawn path with a fake token. No token value is reproduced here. |
| Ambient provider keys, passwords and configured job/check environment | **Shown:** model/finder subprocess construction overlays inherited env, whereas check command construction has an explicit clear (`yard/src/ports/job_runner/live/runner.rs:333`, `yard/src/ports/job_runner/live/runner.rs:557`, `yard/harness/src/process.rs:54`, `yard/src/cli/find.rs:410`, `yard/src/worker/runner/cargo.rs:65`). | F12: actual extra credentials depend on the launch environment. **Suspected:** which variables are present and whether provider-native logs retain them. Verify only variable names/purpose and synthetic sentinel absence; check-env configuration is an intentional grant, not automatically harmless. Since t-2733 the model supervisors, harness processes and finder yard starts are limited by `yard/harness/src/env.rs`; a Fiber session still gets whatever its hub's environment holds, which yard neither limits nor tests. |
| Structured session events | **Shown:** redactor knows secret-named env values and dedicated order token, including escaped spellings; shape rules cover several key/token families. Text is redacted before truncation; default tool input/result caps are 2,000 bytes, result also 20 lines (`yard/src/ports/job_runner/builtin.rs:934`, `yard/src/session_log.rs:27`, `yard/src/session_log.rs:84`, `yard/src/session_log.rs:115`, `yard/src/session_log.rs:251`, `yard/src/session_log.rs:328`). Existing tests cover kinds and crossing cuts (`yard/src/session_log.rs:518`, `yard/src/session_log.rs:623`). | **Suspected:** secrets learned after construction, transformed/encoded/split values and arbitrary unknown passwords. Use fake-value event fixtures for each added source. Redaction of text fields does not certify every metadata field or the provider's separate logs. Tests were read, not run. |
| Raw stderr/stdout, errors, final model result and repair prompt | **Shown:** check files receive child output directly; model error/final output can enter stderr/record/text; repair reads check output into a new brief (`yard/src/ports/job_runner/supervise.rs:491`, `yard/src/ports/job_runner/builtin.rs:556`, `yard/src/ports/job_runner/builtin.rs:619`, `yard/src/ports/job_runner/live/job_runner.rs:472`, `yard/src/ports/job_runner/live/record.rs:215`). | F11: printing a secret would propagate it on these paths; actual printed secret is **suspected**, not observed. Redact before persistence and before re-prompting; a fake harness/check must prove both. Error tails and line limits are not sanitizers. |
| Posts, decoded question/card fields, handoffs, journal and entries | **Shown:** configured store redaction learns known/issued/held tokens; question fields are scrubbed after JSON decoding (`yard/src/store/posts/rows.rs:173`, `yard/src/store/posts/rows.rs:201`); post writes, handoff parsing and journal/entry writes have redaction boundaries (`yard/src/store/posts/write.rs:161`, `yard/src/store/handoffs.rs:1313`, `yard/src/store/journal.rs:158`, `yard/src/store/entries.rs:190`). | F13: arbitrary unknown/encoded credentials may survive; stores without a configured redactor are not equivalent (`yard/src/store/mod.rs:711`). **Suspected:** every producer's effective inventory. Prove synthetic password/provider-key handling at decoded fields, without assuming JSON escaping removes secrets. |
| Ticket/archive/source content, finder records, uploaded/helper files and briefs | **Shown:** import retains original external text; finder inserts question/answer/sources through SQL parameters without the post redactor (`yard/src/import.rs:420`, `yard/src/store/finds.rs:63`). Prompt and findings are recorded as inputs (`yard/src/ports/job_runner/live.rs:1191`). Output path/size validation does not inspect content. | These are identified retention/prompt paths for secrets embedded in free text or files, not evidence that live secrets are present. **Suspected confidentiality:** inspect synthetic content through import/find/file/brief APIs and account confinement; do not expand public read access to compensate for missing scrubbing. |
| GitHub App key, JWT, installation token and HTTP errors | **Shown:** App signing key is read privately; key-read diagnostics report path/OS error, not key bytes (`yard/src/ports/github/live/auth.rs:31`). Scoped installation tokens are reused for the same actor, repo and permissions until 50 minutes old, held for redaction for 70, and sent in auth headers (`yard/src/ports/github/live/request.rs:138`, `yard/src/ports/github/live/request.rs:191`). Request errors include URL/status/transport or response text (`yard/src/ports/github/live/request.rs:395`). | **Suspected:** hostile/diagnostic response echo or transport logs containing a secret, and every final error's scrubber coverage. Use a fake HTTP server with synthetic echoed credentials; no live token requests or cryptographic attacks are needed. |
| Outbound GitHub posts, issue/PR fields and copied local text | **Shown:** known-secret inventory includes configured App/client/worker key/token files and held/issued tokens; outbound free-text wrapper applies it (`yard/src/ports/github/redact.rs:94`, `yard/src/ports/github/redact.rs:141`, `yard/src/ports/github/redact.rs:421`). | F13: this is not the broader session logger policy, nor a guarantee for arbitrary passwords or attachments. Trace each new publisher through the wrapper and prove synthetic unknown-key removal at the final field; existing configured secrets alone are insufficient proof. |
| Worker/runner JSON transport and unexpected-message diagnostics | **Shown:** protocol carries register/launch/Git credentials intentionally and derives `Debug` (`yard/src/worker/protocol.rs:214`, `yard/src/worker/protocol.rs:220`). Unexpected replies/messages are formatted with Debug (`yard/src/ports/git/remote.rs:75`, `yard/src/worker/calls.rs:163`, `yard/src/worker/runner.rs:380`). | **Suspected actual disclosure:** whether a credential-bearing unexpected variant reaches those branches; source shows no universal safe Debug guarantee. Smallest fix: redact credential fields in Debug and log only variant/receipt metadata. Prove malformed-state handling with synthetic token-bearing messages; do not induce failures on live workers. |
| Passkey session, enrolment and native HTTP bearer | **Shown:** verified login stores a session hash, returns plaintext only to the authenticated app/cookie path, with Secure/HttpOnly/SameSite Strict cookie flags (`yard/src/service/console/passkey.rs:809`, `yard/src/service/console/passkey.rs:818`, `yard/src/service/console/passkey.rs:835`). Native HTTP selects its own origin's token and disables redirects (`app/src/client.rs:190`, `app/src/client.rs:214`); enrolment records hash codes (`yard/src/store/owner.rs:102`). | **Suspected:** effective TLS/proxy logs and browser storage; inspect redacted settings and an inert two-origin/redirect fixture. Native sign-in writes the origin-scoped session through its credentials abstraction before enabling HTTP, and supports memory-only sessions (`app/src/ui/signin.rs:302`, `app/src/ui/signin.rs:317`); actual OS credential protection remains deployment/library evidence. Do not infer private-key storage from a passkey's public credential record. |
| Push/APNs keys and device credentials | **Shown source intent/boundaries:** push private key is outside DB/file backup and Debug hides it (`yard/src/push.rs:81`, `yard/src/push.rs:100`); APNs key Debug hides its contents (`yard/src/push/apns.rs:177`); notification private half uses platform Keychain storage (`app/src/platform/keychain.rs:23`, `app/src/platform/keychain.rs:36`). Device push address is transmitted to the service (`app/src/client/push.rs:16`). | **Suspected:** deployed key-file/backup permissions, OS Keychain entitlements and diagnostics from platform failures. Obtain redacted mode/entitlement evidence and synthetic failure fixtures. A push address is routing-sensitive data, not the notification private half. |
| Settings, diagnostics, backups and copied prompts | **Shown:** console settings uses a deliberately limited view (`yard/src/service/console/settings.rs:1`); raw content files, orders and database records remain independent secret-retention surfaces described above. | **Suspected:** backup coverage, retention/access policy, service journaling, provider-native session files and operator debug traces. Inventory these outside the lane using names/modes only; verify fake secret absence in exported diagnostics. Request Debug redaction alone cannot settle them. |

## Saved job output protection (t-2819)

This section describes the implementation added after the audit snapshot above;
its F11 evidence remains a record of the earlier code, not a claim of a live leak.

`ports::job_runner::output::Redactor` is the boundary for newly saved check
stdout/stderr, model stderr and final records/text, and output quoted in repair
briefs. Its matching comes from `session_log::Redactor::remove_output`, using the
session logger's built-in GitHub, API-key, Bearer, private-key and AWS shapes,
plus Yard's token shape. An exact known value of at least eight bytes is removed
wherever found; shorter values are left alone. Each removal reads
`[secret removed]`, leaving surrounding diagnostics and failed-test names.
Posts and GitHub retain their existing redaction behavior in this slice.

The inventory includes secret-named values in the supervisor's environment,
the model order's environment and dedicated job token. The live runner also
loads configured credential files through its credential-config path when
available and includes its own lane token. It sends that inventory to the
supervisor over stdin, never through argv, a recorded order or a scratch file.
Only a supervisor explicitly started with `--output-secrets-stdin` reads that
inventory; the model, formatter and their children inherit no inventory-input
mode from the supervisor.
Tokens fetched or issued with a recognized token shape are caught by shape even
when they were not in that initial inventory. The inventory is a snapshot, not
an assertion that every secret held elsewhere in yardd reaches a worker.

A check's output is drained through pipes, not connected to log files. Each
stream is buffered in memory until EOF, including across arbitrary writes, then
scrubbed before its first disk write. Merged stderr shares stdout's pipe and
ordering. Each stream has a 16 MiB cap: over it, the stream is still drained but
its entire output is replaced with an explicit omission notice; no unsafe
partial secret prefix is saved. A pipe still held open after command cleanup
is also replaced with an omission notice rather than holding the job open
forever; after cleanup, draining has a one-second bound and 100 ms idle limit.
This delays check-log visibility until the command tree closes its output.
Timeout, lease-loss and cleanup notes are saved after the buffered child output,
so they remain in the tail quoted by repair briefs. JSON and JSON-lines are
decoded, their string values and keys scrubbed, and serialized again; a numeric
value that matches a secret becomes a JSON string containing the removal marker,
while other numbers keep their numeric type. Model records are scrubbed as
values, so removed quotes or newlines cannot corrupt their structure. A failing
formatter's diagnostic is scrubbed with the job's environment/token inventory
before it is saved in `format`, stderr or the final text.

Repair output is scrubbed before line/excerpt selection and its section is
scrubbed again after filling. Already saved logs are not rewritten, including
when an old log is quoted in a repair brief. No raw disk copy is created by this
boundary. It does not sanitize arbitrary output attachments, provider-native
session files, source files or logs a child independently writes. Unknown
passwords without a recognized shape, encoded/transformed secrets and values
learned after the snapshot without a known shape are not covered. This is
secret removal, not prompt-injection protection or permission enforcement.

## Snapshot reconciliation and follow-up evidence

**Shown:** the command matrix originally anchored at
`22d1b7ce3a380883d0840188412a65e05d26d345` and console matrix originally anchored at
`5ff28ec9314b7d54a4cecfd498c49b63b24a6799` were compared with the inspected commit
at the top. Existing citations were relocated using unchanged source-line
anchors, then the changed authorization branch was read. Console admission
rules retained their behavior; source-line movement is not a policy change.
The added `find` command is now inventoried: role/Admin/owner admission,
hard all-mode checking, local model work, caller-owned records and source-path
checking. Search/query retain the same admission; their branch now also names
Find (`yard/src/service/authz.rs:885`). Session search's shared reader and SQL
filters were read (`yard/src/store/session_read.rs:327`), resolving that earlier
trace question. Activation brief code now lives in its own module.

This completes the static coverage inventory, not the proof of every suspected
runtime property. Matrix cells name shared admission and downstream restrictions;
where deeper completion, concurrency or deployment evidence is missing, the
ledger deliberately retains **suspected** and specifies the remaining trace or
fixture. No suspicion was silently promoted to a fact or an effective grant.

Additional operator evidence requests, beyond those below:

- Are retained activation orders inaccessible to jobs outside that role, and
  how long do their role credentials remain useful? Supply modes/lifetime
  summaries, never an order or token dump (F16).
- Which secret-bearing variable names are supplied to model/finder/check
  children, and which raw/provider logs, backups and prompt files are retained?
  Supply names/purposes and retention/access rules, not values (F11–F13).
- What proxy/listener/TLS and viewer resource-host settings are effective?
  Confirm bearer/cookie transport and sandbox policy with redacted settings;
  no reachability or browser experiment was made here.
- What pinned harness, Rune and native sign-in implementations determine web
  result provenance, external-link schemes and persisted session storage?
  Inspect their source or inert fixtures before upgrading those suspicions.

## Questions needing unavailable evidence

These are audit evidence requests, not build-blocking design questions. No live
store/settings or GitHub access was attempted.

1. What enforce mode is live, and which migration/isolation prerequisites are
   complete? The owner can supply redacted config values and doctor/check-perms
   output; never a token, key or full sensitive configuration.
2. Do every role, lane, reviewer and helper actually run under the intended uid,
   with no read/write access to the live store, service credentials or protected
   settings? Provide account-role/mode results, not personal account names.
3. Are live role and review-worker tokens correctly uid-bound, and are completed
   job/claim tokens revoked? Provide aggregate lifetime/binding evidence from a
   trusted operator, not rows containing hashes or credentials. Is an unbound
   review-worker credential present and able to reach the bearer API?
4. What are the agents/review Apps' effective installation scopes and repository
   main rulesets? Is the review-trust fence enabled only with its receipt/isolation
   prerequisites? No live GitHub evidence is available to this lane.
5. Does a reachable stored question satisfy owner-token card withdrawal's sender
   condition? Settle with a synthetic fixture, not by examining private posts.
6. Which omitted owner-token reads are intended to follow the broad role-read
   promise? Resolve explicitly when filing fixes; the audit grants nothing.
7. Does the detailed merge-refused pipeline rule intentionally authorize lane
   unpark in addition to assigning the repo role as taker? The table discrepancy
   alone does not establish an unintended permission.

## Validation and handoff

- Static source/document inspection only; no builds, lint, tests or build slots.
  Finding-specific proving fixtures above are proposals, not executed checks.
- Only this snapshot changes. No product behavior, owning design, index or test
  was changed, and no fix ticket was filed. The yard role owns follow-up.
- No present outsider access was established. This is not proof that none
  exists. If later evidence establishes an externally actionable finding,
  publish only “one finding held back” and keep operational detail out of the
  repository and PR, in the job's private result instead.
- The PR handoff repeats the ten ranked findings with their confidence limits.
  Live-store/settings/GitHub questions remain evidence requests, not blockers.
