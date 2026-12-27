# Caller identities and command permissions

Audit, 2026-12-27. A snapshot: it is not kept up to date.

Inspected commit: `22d1b7ce3a380883d0840188412a65e05d26d345`.

This is t-2514, the command portion of t-2508. **Console HTTP routes,
external-text data flow and secret-flow tracing are pending**, not cleared by
this document. No build, lint, test, live-store read, live-settings read or
GitHub query was performed. Product behavior and checks are unchanged.

## Provisional highest-harm findings

The order below is provisional: final ranking awaits the console and data-flow
portions. Deployment uncertainties are not confirmed vulnerabilities. “Shown”
means source or an existing test was read, not that a live installation was
exercised. Each finding distinguishes that evidence from what is suspected.

1. **A process running as the service is admin, regardless of its token.**
   **Shown boundary; suspected deployment exposure.** A job sharing the service
   uid reaches the socket; peer-uid resolution selects Admin before token
   identity; command-table restrictions for jobs no longer describe it
   (`yard/src/service/actor.rs:82`). Direct database access also bypasses the
   service table (`yard/src/cli.rs:1581`). The harm could be service-wide writes
   or disclosure, not just one ticket. `identities.md:19` explicitly recognizes
   this trust boundary. Smallest remedy: verify the documented uid/file isolation
   before relying on token enforcement, not a second token check over an
   owner-readable database. Proof: owner-supplied `yard check-perms` and
   `yard doctor` results plus launch-account evidence; inspect evidence without
   exposing credentials. Live isolation remains a question.
2. **Legacy refusals can be warnings rather than refusals.**
   **Shown mechanism; suspected live exposure.** A caller reaches a legacy
   command; authorization or claimed-name checking refuses it; off/warn mode
   logs the refusal and executes anyway (`yard/src/service/server.rs:678`).
   This can give a job wider write powers than the on-mode matrix below.
   It is documented migration behavior, not by itself a code/design mismatch
   (`identities.md:210`). Smallest remedy: finish isolation and verify on-mode
   deployment; do not turn enforcement on without its prerequisites. Proof:
   service tests covering the same request in all three modes, together with
   owner evidence of the live mode. No live mode is assumed here.
3. **The owner token's status “read” can write a role's status in off/warn.**
   **Shown excess permission, conditional on mode.** The owner allowlist accepts
   Status whenever `note` is absent (`yard/src/service/authz.rs:1107`); `--role`
   instead selects a write (`yard/src/cli.rs:2003`). Claimed-name checking rejects
   another role in on mode, but the ordinary status form is not always-applied,
   so off/warn continues (`yard/src/service/server/checks.rs:443`,
   `yard/src/service/server.rs:678`, `yard/src/service/authz.rs:1216`). The store
   validates the configured role but not the caller (`yard/src/store/roles.rs:39`).
   This contradicts “every other command is refused under every enforce value”
   (`identities.md:29`). Smallest fix: require both `role` and `note` absent for
   owner-token status reads. Proof: a service request with a valid owner token
   and a role-status write must fail without changing the row in all three modes;
   a plain status read must still succeed. No runnable abuse recipe is included.
4. **GitHub containment depends on live App and repository rules as well as code.**
   **Shown CLI limits; suspected deployment gap.** A caller requests a repo
   credential; shared authorization selects its repo and permissions; the host
   must also constrain the installed App and protect main. A misconfigured
   installation could magnify a leaked privileged token. CLI restrictions are
   present (`yard/src/service/authz.rs:929`, `yard/src/service/authz.rs:1001`);
   live installation/ruleset evidence is unavailable. Smallest remedy: verify
   installation scope and rulesets against identities section 5. Proof: owner
   evidence of effective App permissions and main protections, plus narrow
   credential tests; do not print a token to obtain that evidence.
5. **An unbound review-worker token is accepted by the bearer resolver.**
   **Shown excess transport permission; suspected live exposure.** The identity
   table confines the review worker to the socket (`identities.md:19`). Token
   issue does not require a uid binding for that worker
   (`yard/src/service/tokens.rs:49`); Kind classifies it as Worker; the bearer
   resolver accepts any live unbound Worker (`yard/src/service/actor.rs:279`,
   `yard/src/service/actor.rs:141`). Such a credential can therefore reach the
   command gate over the network rather than only the local socket. Its narrow
   review-worker command/receipt checks still apply; this is not Admin access.
   Smallest fix: explicitly refuse that identity in bearer resolution and require
   the intended binding when issuing it. Proof: a synthetic unbound review-worker
   credential is rejected on bearer transport while ordinary worker transport
   and valid socket review requests retain their distinct scopes. Whether any
   such token exists or is externally reachable is unavailable live evidence.
6. **The owner-token card allowlist includes a write variant.**
   **Shown admission; suspected reachable excess.** `Card(_)` is accepted as a
   whole (`yard/src/service/authz.rs:1108`), including withdraw. Withdrawal is a
   write, but the store requires the caller to be the sender of a waiting root
   question addressed to the owner (`yard/src/store/posts/topics.rs:966`). It is
   not established that an owner token can reach such a qualifying question.
   Smallest fix: enumerate Card Check alone in the read allowlist. Proof:
   owner-token withdrawal is refused before store mutation in every mode, while
   ordinary role withdrawal retains its sender guard. Establish reachability
   with a fixture, not a live-store experiment.
7. **A slot helper gets fewer reads than the general helper wording suggests.**
   **Shown narrow policy; suspected documentation mismatch.** A helper passes
   `reads_only`, then still meets the ordinary command table: board, files,
   journal, SQL and session reads are refused. The existing test expressly
   expects these refusals (`yard/src/service/authz/tests.rs:1681`). The phrase
   “it permits reads” (`identities.md:261`) can instead suggest all reads.
   The result is a helper unable to obtain some context, not demonstrated excess
   authority. Smallest remedy: specify the narrow read set; do not widen it
   silently. Proof: preserve the existing helper read/write admission test and
   add service coverage only for any deliberately changed boundary.
8. **The owner token lacks some reads granted to roles.**
   **Shown missing admission relative to the broad read promise.** Entry reads,
   topic list, deploy pick/status and job show have role read paths but no
   owner-token allowlist entry (`yard/src/service/authz.rs:1087`,
   `yard/src/service/authz.rs:578`, `yard/src/service/authz.rs:672`,
   `yard/src/service/authz.rs:751`). The owner cannot obtain them with that
   credential despite `identities.md:29` promising “the reads a role token has.”
   Smallest fix: reconcile each read explicitly; never allow an entire mixed
   read/write enum. Proof: request each agreed read using the owner token and
   retain refusal tests for its sibling writes.
9. **A worker cannot use the documented held-ticket slot permission.**
   **Shown missing permission.** The identities table gives workers `slot run`
   for held work (`identities.md:84`), but authorization admits only lane,
   reviewer and helper, and slot caller construction has no worker holder
   (`yard/src/service/authz.rs:555`, `yard/src/service/slot.rs:282`). A worker
   cannot exercise that CLI capability even with a live held claim. Smallest
   remedy: reconcile worker-mediated versus job-token slot ownership before
   adding any permission. Proof: a held-worker request follows the agreed
   contract and an unrelated worker never takes another job's slot.
10. **Restart-role permission does not implement a restart.**
    **Shown missing capability, not a security bypass.** Admin or a role passes
    admission; a configured role reaches a handler that always reports nothing
    running (`yard/src/service/server.rs:1084`). This falls short of the restart
    row in `identities.md:107`. Smallest fix: connect the operation to activation
    cancellation/restart, respecting that row, or explicitly retire the promise.
    Proof: restarting a running fixture changes its observable run, while an
    unknown or idle role keeps its documented refusal.

## Scope and evidence notation

All source citations below are repo-relative at the commit above. Within the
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
  refusal of the corresponding HTTP operation. Console routes are pending.
- **!**: admission exceeds what has been shown reachable; see finding 6.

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
| RW: Review worker | Worker identity `worker:review` | Socket by design; code also accepts an unbound token over bearer, finding 5 | shown: authz:120, `yard/src/service/actor.rs:141` |
| RJ: Reviewer job | `reviewer:...`, scope names a running job and current claim | Socket/bearer; only own end and slot under every mode | shown: `yard/src/service/actor.rs:176`, authz:173 |
| HJ: Slot helper | `helper:<key>`, scope names running job; activation metadata | Socket/bearer; hard read filter AND ordinary table, own slot | shown: `yard/src/service/actor.rs:176`, authz:176 |
| OT: Owner token | Unbound identity `owner`, not passkey Owner | Socket/bearer; explicit allowlist in every mode | shown: `yard/src/service/tokens.rs:34`, authz:1087 |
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
   `yard/src/service/server.rs:636`, `yard/src/service/server/checks.rs:333`).
   `--by`, `--from`, `--holder` are not interchangeable credentials.
3. **Shown:** retired credentials are refused; bad credentials and old commands
   are affected by enforcement mode (`yard/src/service/server.rs:491`,
   `yard/src/service/server.rs:545`). Reviewer/owner allowlists, helper refusals,
   lane priority/fixes-main/host/post restrictions and new-command checks are
   hard (`yard/src/service/server.rs:590`, authz:1216).
4. **Shown:** improve and stand-up subject fences apply in on mode; status-note
   activation restrictions apply independently of mode
   (`yard/src/service/server.rs:557`). Activation metadata is passed into the
   caller-aware store (`yard/src/service/server/commands.rs:62`).
5. **Shown:** file paths named for daemon-side opening are refused before
   execution; clients transfer text/bytes instead
   (`yard/src/service/server/checks.rs:65`, `yard/src/service/server.rs:690`).
   CLI-local paths remain subject to the caller's OS authority.
6. **Shown:** confirmed-deploy fencing blocks listed external-effect commands
   (`yard/src/service/server/checks.rs:485`). It is another gate, not a grant.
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

The inventory is the public command enum (`yard/src/cli.rs:251`) and its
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
| restart role | N | A | A | R | R | R | R | R | R | R | authz:620; finding 10 |
| restart workers | N | A | A | R | R | R | R | R | R | R | authz:620 |
| lane stop | N | A | A | R | R | R | R | R | R | R | authz:620 |
| pause | N | A | A | R | R | R | R | R | R | R | authz:627 |
| resume | N | A | A | R | R | R | R | R | R | R | authz:627; setter rule below |
| caps | N | A | A | R | R | R | R | R | R | R | authz:632 |
| set | N | A | G | R | R | R | R | R | R | R | authz:639; scope ledger |
| settings | N | A | A | R | R | R | R | R | A | R | authz:644; OT authz:1117 |
| status, plain/history | N | A | A | A | A | A | R | A | A | R | authz:335 |
| status --role | N | R | M | R | R | R | R | R | R | R | authz:335 plus claimed-name; finding 3 |
| status --note | N | A | A | R | R | R | R | R | R | R | authz:330 |
| waits | N | A | A | A | A | A | R | A | A | R | authz:335 |
| stats pipeline | N | A | A | A | A | A | R | A | A | R | authz:335 |
| flake list | N | A | A | A | A | A | R | A | A | R | authz:335 |
| pipeline check --against-open | N | A | A | R | R | R | R | R | R | R | authz:318 |

Status --role is admitted broadly by the command table but its configured-role
target must also equal the caller's name (`yard/src/service/server/checks.rs:443`).
The row shows the effective on-mode result: only the named role can write its
status. Even Admin cannot claim a configured role through this form in on mode;
there is no status-specific Admin attribution exception. Off/warn changes that
result, as finding 3 explains.

### Board, files and role identity — shown admission

| Command | O | A | R | L | W | RW | RJ | HJ | OT | U | Check |
|---|---|---|---|---|---|---|---|---|---|---|---|
| post | N | B | B | R | R | R | R | R | R | R | authz:759, authz:789; lane hard refusal |
| edit / post edit | N | B | B | R | R | R | R | R | R | R | authz:789 |
| read | N | A | B | B | R | R | R | R | B | R | authz:784 |
| wait | N | A | B | B | R | R | R | R | B | R | authz:784 |
| resolve | N | B | B | R | R | R | R | R | R | R | authz:789 |
| react | N | B | B | R | R | R | R | R | R | R | authz:789 |
| card withdraw | N | B | B | R | R | R | R | R | A! | R | authz:789; OT authz:1108 |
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
| session record | N | A | M | R | R | R | R | R | R | R | authz:916; claimed-name |
| session list | N | J | J | J | R | R | R | R | J | R | authz:894 |
| session show | N | J | J | J | R | R | R | R | J | R | authz:894 |
| session search | N | J | J | J | R | R | R | R | J | R | authz:894 |
| session reset | N | A | M | R | R | R | R | R | R | R | authz:909; lane-session exception below |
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
| token issue | N | A | R | R | R | R | R | R | R | R | authz:921; token handler narrows kinds |
| token list | N | A | R | R | R | R | R | R | R | R | authz:921 |
| token revoke | N | A | R | R | R | R | R | R | R | R | authz:921 |
| token rotate | N | A | S | R | S | S | R | R | S | R | authz:921; requires presented rotatable token |
| owner enroll | N | A | R | R | R | R | R | R | R | R | authz:979 |
| owner list | N | A | R | R | R | R | R | R | R | R | authz:979 |
| owner revoke | N | A | R | R | R | R | R | R | R | R | authz:979 |
| push rotate | N | A | R | R | R | R | R | R | R | R | authz:987 |
| gh-token | N | G | G | G | G | G | R | R | R | R | authz:929; permission/scoping ledger below |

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
| S job end | **Shown** service extracts lane/reviewer ticket and token job (`yard/src/service/server/commands.rs:994`); store requires exact job key, matching ticket, running state, valid form, and no replaced verdict (`yard/src/store/handoffs.rs:901`). Same result replay is idempotent, not a grant to replace it. | Live token issuance/lifetime evidence unavailable. |
| S slots | **Shown** caller construction and own-job/owned-key checks (`yard/src/service/slot.rs:282`, `yard/src/service/slot.rs:309`, `yard/src/service/slot.rs:331`); take-run validates running lane/helper job and host, reviewer copy-back disabled (`yard/src/service/slot.rs:105`). | Worker held permission is absent, finding 9. |
| X helpers | **Shown** activation/chief/owner caller classification and start restrictions (`yard/src/service/server/commands.rs:652`, `yard/src/service/server/commands.rs:1537`); wait/output/kill check caller role or named owner, Admin exception (`yard/src/service/server/commands.rs:832`, `yard/src/service/server/commands.rs:884`, `yard/src/service/server/commands.rs:965`). Output uses retained manifest entries. | **Suspected** full filesystem/staging confidentiality until data-flow slice traces artifacts and subprocesses. |
| P bundles | **Shown** only workflow_edit park's taker; Admin stands in only for owner's park or a taker without its own bound uid (`yard/src/store/workflow_edits.rs:423`). Runner snapshot must match held commit before recording (`yard/src/service/server/client.rs:19`). | Live role token uid bindings unavailable. |
| G approval | **Shown** second-review role (or Admin), current pushed head and transaction (`yard/src/cli.rs:2520`). Shared role admission is not approval by any role. | No live PR/head evidence inspected. |
| G settings | **Shown** repo ownership check (`yard/src/settings/repo.rs:71`), owner/admin/chief-set overlapping key locks (`yard/src/store/settings.rs:147`), exact decision-needed and transactional approval path (`yard/src/settings/approval.rs:8`). | **Suspected** every configured dynamic key matches policy until the remaining settings-key inventory is compared; this audit does not change any key. |
| pause/resume | **Shown** global setter protection and owner pause restriction (`yard/src/service/server/commands.rs:250`). Repo pause overwrite is explicitly allowed in `yard/docs/contracts.md:175`, not evidence of bypassing the global rule. | Owner-supplied live setter evidence only if diagnosing an actual refusal. |
| B edits/withdraw | **Shown** own sender, revision and protected-post checks (`yard/src/store/posts/edits.rs:43`); withdrawal requires own waiting root question to owner (`yard/src/store/posts/topics.rs:966`). | **Suspected** owner-token qualifying question reachability, finding 6. |
| B other board actions | **Shown** shared role/lane board admission and caller attribution (`yard/src/cli.rs:2068`, authz:784). | **Suspected** end-to-end read/resolve/react topic restrictions until each board store operation is traced; compare `yard/docs/contracts.md:305` and console-api board rules. No private-thread isolation beyond the read guards is inferred. |
| W channel/topic/shelf | **Shown** channel write denial to jobs/workers and role admission (authz:1158, authz:751, authz:657). | **Suspected** exact opener/keeper, triage-role, placement and shelf ownership enforcement; finish store-level trace with channel and topic fixtures before treating A as completion. |
| F files | **Shown** removed/unattached/expired uploads filtered at read (`yard/src/store/files.rs:843`); role removal limited to own post/upload (`yard/src/store/files.rs:896`); client file get writes locally (`yard/src/cli.rs:1060`). | **Suspected** full begin/chunk/end ownership and cleanup race behavior until `yard/src/store/files.rs:1007` onward is traced; no claim that chunk ids are public. |
| M memory | **Shown** commitments/lessons require matching role or fact lookup; failed facts refuse (authz:199, authz:805, authz:821). | No live memory rows read. |
| E entries | **Shown** scope parse and may_write_entry admission (authz:672); scoped entry handler uses configured repo role (`yard/src/cli/entry.rs:128`). | **Suspected** full version-history/write behavior until `yard/src/store/entries.rs:168` onward is traced; not claimed as a newly found gap. |
| J sessions | **Shown** role reader excludes another role's old dm; lane requires author-side scoped job, own non-outside ticket; SQL filters precede loading (`yard/src/store/session_read.rs:76`, `yard/src/store/session_read.rs:161`, `yard/src/store/session_read.rs:226`, `yard/src/store/session_read.rs:261`). Job shows strip tool results. | **Suspected** search output has exactly the same filtering until `yard/src/store/session_read.rs:327` is read end to end. New Direct threads are not assumed to retain old-dm secrecy. |
| session reset | **Shown** role's own session, or any lane-kind session; owner/Admin any (`yard/src/store/sessions.rs:615`). | No reset performed. |
| journals | **Shown** activation token required except chief (`yard/src/store/journal.rs:134`); list/show/open enforce own role, owner/Admin any (`yard/src/store/journal.rs:237`). Another role's brief cannot bypass open_journal. | No live journals read. |
| Q query | **Shown** lookup reader refuses job identities; readonly SQLite connection, select-only authorizer, identity-table denylist and guarded views (`yard/src/store/search.rs:308`, `yard/src/store/search.rs:400`, `yard/src/store/search.rs:512`, `yard/src/store/search.rs:623`, `yard/src/store/search.rs:645`). Deadline bounds caller wait, not guaranteed thread termination. | **Suspected** runtime resource containment and every alias branch; no load experiment permitted. |
| Q search | **Shown** role/admin/owner admission and lookup reader (authz:885, `yard/src/store/search.rs:400`). | **Suspected** all FTS result redaction until search implementation is traced; compare roles section 10, especially recorder-only decisions. |
| V activations | **Shown** restore/restored/hand-up/end require caller_activation (`yard/src/cli/activation.rs:241`, `yard/src/cli/activation.rs:368`, `yard/src/cli/activation.rs:397`, `yard/src/cli/activation.rs:426`). List/show/cost are not own-role-only (`yard/src/cli/activation.rs:294`). | **Suspected** every start/stop/subject transition beyond shared admission until activation store handlers are traced. |
| L ledger | **Shown** measure/outcome call check_chair (`yard/src/store/standup.rs:1656`, `yard/src/store/standup.rs:1670`, `yard/src/store/standup.rs:1743`); exact configured chair equality, with no blanket Admin exception. | **Suspected** complete chair configuration derivation; L does not let ordinary Admin impersonate the chair through shared claimed-name checking. |
| G report | **Shown** configured report owner or Admin before checked body is stored (`yard/src/cli/report.rs:48`). | Data-flow of report body/display pending. |
| D charter | **Shown** configured target, authority-file exclusion, unreplaced ratified decision, separate proposer/target/ratifier and caller equals ratifier (`yard/src/cli/roles/charter.rs:36`). | **Suspected** complete fixed-section/diff/file replacement correctness until apply_locked is traced; no charter changed. |
| D decisions | **Shown** only roles admitted for owner-session records and use/end (authz:480); roles do not become passkey Owner. | **Suspected** complete keep-list state/life enforcement until decision store traces are completed; identities section 4a, not the old table alone, owns this behavior. |
| G gh-token | **Shown** role needs repo naming it (chief any configured repo), workflows grant explicitly requested; lane own repo; review worker requires receipt/job/repo fact; workers/Admin configured repo (authz:929). Role/worker/Admin conductor set versus lane/review-worker contents-read set (authz:1001). | **Suspected** full issuance/receipt lifecycle and effective live installation permissions; obtain owner evidence, not a credential dump. |

## Off/warn overlay and local authority

**Shown:** `always_applied` is an explicit list, not “all commands that write”
(authz:1216). It includes credential management, jobs, operations/deploy, config,
review, checks, settings, roles, files, journals, SQL/history reads and newer
writes. Legacy ticket changes and other unlisted operations can log a refusal
and continue (`yard/src/service/server.rs:678`). Helper identity refusals remain
hard even for such legacy operations. Reviewer and owner allowlists are hard
before that loop; finding 3 is a misclassified allowed variant, not the absence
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
| guide | A, public built-in text | `yard/src/cli.rs:988` |
| pipeline show | OS-readable config plus built-in definitions; no daemon token | `yard/src/cli.rs:1009` |
| pipeline check, file only | OS-readable supplied file; against-open uses service matrix | `yard/src/cli.rs:988` |
| card check | OS-readable local input; no daemon call | `yard/src/cli.rs:1013` |
| config check | OS-readable candidate config/against file | `yard/src/cli.rs:1019` |
| credential get | Git HTTPS request for a configured repo; uses an already-held Git token if supplied, otherwise gh-token with the caller's credential | **shown** `yard/src/cli/credentials.rs:12`, `yard/src/cli/credentials.rs:91`; client delegated filter still precedes this |
| credential store / erase | No output and no token lookup, client protocol no-op | **shown** `yard/src/cli/credentials.rs:103` |
| --direct with any supported command | OS-readable/writable live store and config; no shared authz guard | `yard/src/cli.rs:1037`, `yard/src/cli.rs:1581`, `yard/src/cli.rs:1712` |
| --backup with supported reads | OS-readable copy AND a live, uid-matching role token found in that copy; owner/job/worker tokens refused; writes and other reads refused before open | **shown** `yard/src/cli/backup.rs:42`, `yard/src/cli/backup.rs:211`, `yard/src/cli/backup.rs:249`; readonly store and caller's journal filtering |
| help / --help / version | A, public parser/build metadata | `yard/src/main.rs:39`, `yard/src/cli.rs:251` |
| doctor | Local diagnostic authority; may consult configured services | `yard/src/cli/doctor.rs:1395`; **suspected** all probes and redaction until diagnostic trace |
| check-perms | OS account/path inspection; no token-based elevation | `yard/src/cli/check_perms.rs:415`; **suspected** every reported path until full inspector trace |
| worker | Worker process configuration/credential, not a general CLI token grant | `yard/src/main.rs:51`, `yard/src/worker/mod.rs:468`; **suspected** separate worker protocol review |
| runner | Local runner process/OS boundary, not shared CLI admission | `yard/src/main.rs:60`, `yard/src/worker/runner.rs:1259`; **suspected** complete protocol/path restriction trace |
| bench run | Local Python program/process authority | `yard/src/main.rs:87`; **suspected** complete file/subprocess data-flow |
| supervise / slot-guard / migrate-copy | Internal process entry points; OS boundary, not public service commands | `yard/src/main.rs:39`; **suspected** dedicated internal-protocol review |

**Shown:** `YARD_DELEGATED` is a client read/write filter, not proof of a principal
(`yard/src/cli.rs:797`). Its checks run before direct/backup and token lookup.
A real helper token also meets server enforcement; an environment variable alone
must not be counted as isolation from OS-readable files or other processes.

## Comparison with owning documents

### Excess permissions

- **Shown, conditional:** finding 3 contradicts `identities.md:29` in off/warn.
  The public summary is limited to a role-status write misclassified as a read;
  no claim of passkey/keep-list escalation follows from it.
- **Shown, conditional:** finding 5 permits an unbound review-worker token on
  bearer transport despite the socket-only identity row. This is distinct from
  the documented network exception for activation-bound role credentials.
- **Suspected:** finding 6 admits a card write contrary to that same owner-token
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

- **Shown:** worker held-ticket `slot run` is absent (finding 9), compared with
  `yard/docs/design/identities.md:84`. Both admission and slot caller construction
  refuse it, so this is not merely one misleading error message.
- **Shown:** broad owner-token role-read promise versus omitted entry reads,
  topic list, deploy pick/status and job show (finding 8). Read permission must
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
  the admission test deliberately confirms the narrow policy (finding 7).
- **Shown:** restart-role always returns an error after admission (finding 10).
- **Shown intentional distinction, not a missing command:** identities' worker
  ticket-new row says flake/host tickets, but code explains that the conductor
  files those internally because CLI new cannot establish purpose (authz:222).
  Do not repair this by granting arbitrary worker ticket creation.

### Agreements and remaining comparison limits

- **Shown agreement:** `roles.md:1515` own-role journals and chief-only
  outside-activation add match the journal checks; `roles.md:1587` lookup
  identity-table exclusion and guarded views match the SQL path.
- **Shown agreement:** contracts' author-only protected post edits match
  `yard/src/store/posts/edits.rs:43`. Revision conflict and ownership are store
  restrictions, not merely the broad shared board grant.
- **Shown agreement:** contracts' per-repo pause replacement is deliberately
  different from global setter protection (`yard/docs/contracts.md:175`).
- **Shown agreement at admission, suspected full completion:** repo-role settings,
  second-review approvals, charter ratifier separation and helper ownership have
  downstream checks, listed above. The remaining traces are not silently marked
  safe by the table's A cells.
- **Not present in the command enum:** repo-add/repo-policy draft commands are
  marked not built in identities. Their absence is not a false refusal in an
  implemented CLI. This slice does not evaluate future multi-user or rental rules.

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

## Pending work, validation and handoff

- **Pending console:** route inventory, session/passkey/signed tiers, bearer HTTP
  mount and host/origin/CSRF checks, and each route's reuse of scoped store readers.
  Reading CLI bearer resolution is not auditing every HTTP route.
- **Pending data flow:** external issues/comments/web/job output to prompts,
  subprocess arguments, paths and app display; all secret-to-log/error/post/brief/
  environment paths. Request Debug redaction alone is not an end-to-end guarantee.
- **Pending focused traces:** every suspected entry in the downstream/local
  ledgers, including board/channel ownership, file upload protocol, FTS search,
  decision states, activation transitions, credential issuance and internal
  worker/runner protocols. These are explicit limits on the partial audit.
- No externally actionable finding against a live outsider was established in
  this source-only slice. That is **not** a clean bill of health or proof that
  none exists. If later evidence establishes one, publish only “one finding held
  back”; keep details out of the repository and PR and in the private job result.
- Suggested future execution, **not run here**: from `yard/`, in a build slot,
  `cargo test service::authz::tests`, `cargo test store::session_read`,
  `cargo test store::journal`, `cargo test store::search`. These exercise existing
  coverage; finding-specific service fixtures described above still need to be
  written with fixes and must fail when those fixes are removed.
- Static validation of this change is document/source comparison only. No test
  or check was weakened. No fix, product change or follow-up ticket was filed.
  The yard role owns follow-up after merge; the PR should repeat the ten
  provisional findings above without upgrading suspected claims to facts.
