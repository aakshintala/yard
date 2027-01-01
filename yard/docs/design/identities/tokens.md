## 2. Tokens

### Format and storage

- A token is `yard_<kind>_<base32 of 32 random bytes>`, `kind` one of `role`, `lane`, `worker`, `owner`.
  The prefix lets leak-scan find one.
- `yardd` prints a token once, at issue.
  The store keeps only SHA-256 of it.
  A slow hash adds nothing for 256 random bits.
- Table `tokens` (migration `0012_tokens.sql`):

| Column | Meaning |
|---|---|
| `id` | Row id |
| `identity` | `role:<role>`, `lane:t-123`, `worker:mac`, `worker:review`, `owner` |
| `hash` | SHA-256 of the token, unique |
| `scope` | JSON: `{"review": true}` for the review worker; empty otherwise. Permissions come from the identity and the table above, not from per-token lists |
| `bind_uid` | Unix uid the token is accepted from over the socket; NULL accepts any uid. Set for role tokens; a role token is refused over the network. Never set for the owner token |
| `ticket_id`, `claim_gen` | Lane tokens only: the claim it was issued under |
| `created_at`, `expires_at` | Unix ms; `expires_at` NULL for lane tokens (the claim bounds them) |
| `revoked_at`, `revoked_by` | Set by revocation |
| `last_used_at`, `last_used_from` | `socket:<uid>` or `net:<address>` |

- `claims` gains `gen`: a number taken from a store-wide counter in the claim's own transaction and never reused, even after the claim is released.
  `claimed_at` cannot serve: it is the clock in milliseconds, so a claim released and taken again in the same millisecond gets the same value.
- `tokens` is mutable.
  Issue and revoke are also appended to a new append-only `audit` table (`seq`, `actor`, `action`, `subject`, `at`), since `events` is per ticket.

### Issue, scope, expiry, revocation

- Role tokens: `yard token issue --identity role:<role> --bind-uid <uid> --expires-days 90`, run as admin.
  The owner puts the printed token in the role user's token file (mode 0600).
- Worker tokens: `yard token issue --identity worker:<host> --expires-days 30`.
  For a rented host `yardd` issues it itself, under the person's yes to rent that machine, and again when the machine starts with under a day left on it (machines.md, "The worker token"; built, switched off).
  It revokes that token when the machine leaves, and issues none for a machine that is leaving or gone.
  No command reaches that path, so no role gains `token issue`; the token's scope and its `audit` line name the question the yes answered, with the actor `yardd (yes <question>)`.
  The worker calls `yard token rotate` when less than 7 days remain; rotate stores the new token with `replaces` naming the caller's token and leaves the old one live, so a lost reply loses nothing.
  The new token's first use revokes the old one in the same transaction.
  A rotate revokes any earlier unused replacement, so at most one unused replacement is live (#98).
- The owner token: `yard token issue --identity owner [--expires-days N]`, run as admin, never with `--bind-uid` (refused), lifetime `worker_token_days` by default.
  Several may be live, one per place the owner's sessions run.
  It is revoked with `yard token revoke` and rotated with `yard token rotate` like a worker token.
  Minting it and holding it (the token file, mode 0600, or `YARD_TOKEN` in the session's environment) is the owner's step; yard never issues one by itself.
- Lane tokens: issued by `yardd` only, never by a command (section 2, "A lane's token").
- Every request looks up the hash.
  Missing, expired or revoked is `unauthorized`, with no detail about which.
  There is no cache, so revocation is immediate.
- `yard token revoke <id>`, `yard token revoke --identity <name>` (every live token of that identity) or `yard token revoke --all`.
  `yard token list` shows live tokens with `last_used_at` and `last_used_from`, never a hash, and lane tokens with their ticket.
  Each of `issue`, `revoke` and `rotate` writes an `audit` row in the same transaction.
  `token issue`, `list` and `revoke` are admin only, and `rotate` acts only on the caller's own token, under every `enforce` value.
- Default lifetimes are config keys: `[identity] role_token_days = 90`, `worker_token_days = 30`.
  Config load requires `worker_token_days` of at least 14, so a new worker token is never born under the rotate threshold.
- `[identity] enforce = "off" | "warn" | "on"`, default `off`.
  Unknown values are a config error.
  Under `off` and `warn`, every request that existed before this design runs as before; `warn` logs a `--by` or `--holder` that differs from the actor.

### How the CLI sends it

- `Request` (the socket's JSON line) gains `token: Option<String>`.
  Over the network the token is the `Authorization: Bearer` header and the body is the same `Request` without it.
- The CLI reads the token from `YARD_TOKEN`, else from `[client] token_file`.
  It sends no token when it has none; the admin path needs none.
- `yardd` reads the socket peer's uid (`SO_PEERCRED` on Linux, `getpeereid` on macOS).
  Peer uid equal to its own uid is `admin`.
  Otherwise the token decides, and a token with `bind_uid` must match the peer uid.
  No token from another uid is the actor `uid:<n>`, which no rule counts.

### The network API

- `POST /v1/command` is served on `[console] listen`, which `yardd` refuses unless it is loopback.
  It takes only a bearer token, so a session cookie with no bearer is refused; it sends no CORS headers and skips the console's `Host`, `Origin` and session checks.
- It takes a `Request` without `token` and `Authorization: Bearer <token>`, and answers like the socket.
  Role tokens and requests with no token are refused here, whatever `enforce` says, except a role token bound to a running activation, which an activation's job on `yardd`'s own host reaches it with.
  A role that runs in its own account (section 3, A Unix user per role) has no such exception: its token is used over the socket only.
  The owner token is accepted here, for the commands it may send (section 1).
- Config `[client] url`; the CLI uses it when set and the socket otherwise.
- The worker keeps its TCP protocol and its `worker_token` file; the bearer check is `/v1/command`'s alone.
- A worker on another host starts each job with `YARD_URL` set to the API's address and the lane's token in `YARD_TOKEN`, and with no yard config path.
  It runs each git command the conductor sends in a worktree with the same `YARD_URL` and the lane's token, never its own; it pushes from its own repository with its own token (section 5).
- Every git process yard starts, a job's and the conductor's, on any host, runs with `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL` naming a file yard owns that sets `yard credential` as the only helper for `github.com`, so git never asks a helper from the host's own config.
  That covers git and nothing else: until migration step 5 a job runs as the host's user and can use that user's logins directly (`gh auth token`, for one).
  Only the separate user of step 5 takes them out of a job's reach, so a host other than `yardd`'s needs step 5 as well as the network API before it runs lanes.
- `yard credential` and `yard gh-token` use `YARD_URL` when it is set, the config's `[client] url` next, and the socket last.
  `YARD_URL=socket` is the config's socket, whatever `[client] url` says: a job in a role's own account runs with it (section 3).
  The rest of the CLI does the same: the environment wins over a config, so a role or lane user needs no copy of `yard.toml` to reach `yardd` (t-350, D27).
  The network API needs a token: a caller with `YARD_URL` and neither `YARD_TOKEN`, `YARD_TOKEN_FILE` nor `[client] token_file` fails naming what is missing, and never falls back to the socket.
  `yardd`'s own git removes `YARD_URL` and asks with `credential --socket`, which always uses the config's socket.
- Until the network API and migration step 5 are both in place, no ticket is placed on a host other than `yardd`'s: the conductor pushes for every ticket, and on such a host that push would use whatever login the host holds, and so could any job.
- A job `yardd` starts on its own host with a lane token, or an activation's job, reaches `yardd` the same way: `YARD_URL` set to `[client] url`, or else `http://` and `[console] listen`, and no `YARD_CONFIG`, so its `yard` is the lane, never admin by the socket.
  With neither address set such a job does not start, and `yard doctor` fails.
  `yardd`'s own git gives its helper the config `yardd` was started with and no `YARD_URL`.
- The global file is rewritten before each git process yard starts whenever it differs from what yard writes, and no git process starts when it cannot be written: a job's edit lasts until the next process at most, and keeping a job from writing it is migration step 5's.
  Its `url."https://github.com/".insteadOf` lines turn GitHub's two ssh addresses into https, so they go through the helper, and `GIT_ALLOW_PROTOCOL=file:https` refuses every other ssh remote, so the host's own key or agent signs nothing; the install guide clones over https.
  Git's `GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS` and `GIT_ASKPASS` are dropped from the environment of each process, since they would add a helper or an answer after the file.
- A lane token that cannot be issued for a launch or a git call, because the store cannot be opened or written, fails that launch or call with the store's error: nothing starts with no `YARD_TOKEN`.
  A ticket with no live claim has no token and is sent none.
- At most `MAX_WAITS` (8) `wait` commands are served at once on `/v1/command`, which leaves 56 of the 64 commands it answers at once for every other command; the console's own requests have a cap apart (`console-api.md`, Connections).
  A wait past it is answered 503 with a `retry` message at once.

### A worker's token on its link

A worker has one token, in its `token_file`, and sends it two ways: on its link, where `register` carries it, and on the network API and the socket, as a bearer resolved in the tokens table as `worker:<host>`.
Both checks see one issued token, so a revoke cuts both and the worker can rotate.

- At `register`, `yardd` resolves the token in the tokens table.
  A live token whose identity is `worker:<host>`, for the lane host that registers, is accepted.
  Any other is `refused`.
  The review worker registers with the `worker:review` token, resolved in the table, under the trust checks of section 5.
- A connection accepted on an issued token is served only while that token is live, on every line from the worker, not heartbeats alone.
  A line's token is read and its effect made while the connection's lock is held, and a revoke takes that lock of every connection, one still in its registration included, before it commits and keeps it until each connection that held a revoked token is closed.
  So a line in flight has its whole effect recorded before the revoke commits, a line that comes after is not taken, and no line's effect is made after a revoke committed.
  A `finished` is recorded in the connection's table under that lock; what `yardd` does with the record later is the same as for a `finished` that arrived before the revoke.
  The same holds for the first use of a rotated token, which revokes the token it replaces.
  The first line after a revoke or the expiry is not taken and `yardd` closes the connection.
  `yardd` does not wait for the worker to speak: a revoke closes that worker's connection as part of the revoke, and `yardd` reads the token again before each order it sends and closes instead of sending when it is no longer live.
  The check and the write of an order are one step under the connection's lock, so an order is written before the revoke commits, or not at all.
  The registration's own orders (the removal of a forgotten worktree) and the lines it reads while it waits on them are under the same lock, and a link on the file is closed at its first heartbeat after a row appears there too.
  A holder that goes quiet gets no order and no lane token.
  An expiry with no traffic either way is caught at the next order or line, and by the 45 s silence rule at the latest.
- While the store holds no token row for `worker:<host>`, live or not, `yardd` compares the token with the file `[hosts.<name>] worker_token` names, so an install that has issued nothing still connects.
  That host's entry in `yard status`, its line in `yard doctor` and the console's host row say "worker token not issued: its pushes are refused".
  A connection accepted on the file is held on the file: its heartbeats are acked.
  When a row for `worker:<host>` first appears, `yardd` closes that connection at its next heartbeat, and the worker registers again, with the issued token or to be refused.
  Once a row exists the file is not read for that host again, and a token that equals the file but is not the issued one is refused.
- `registered` and each `heartbeat_ack` carry `token_expires_at` for a connection accepted on an issued token, so the worker knows its token's end from its first registration and after any restart, without `token list`, which is admin's.
- The worker rotates as "Issue, scope, expiry, revocation" says: with less than 7 days left it calls `yard token rotate`, and never within a day of its last rotate that ended in `registered`.
  A rotate that did not get that far, a lost reply or a `.next` that could not be written, does not count and is tried again at once with the backoff, so a token near its end is not left waiting.
  It writes the new token to `<token_file>.next`, with the same owner and mode, and syncs that file and the directory.
  The worker gives `.next` to no process it starts.
  On a host where jobs run as the worker's user a job can read `.next`, as it can read `token_file` (below); if one uses it early, the old token is revoked, the link closes, and the worker's next try registers with `.next` by the rule that follows.
  The cost is one dropped link, and that job gained nothing it could not already reach.
  Such a job can also delete or overwrite either file at any moment, a power loss in the middle of a rotate included, and no order of writes guards a file against its own user: on that host a lost worker token is repaired by issuing a new one (below), and the two users of migration step 5 are what prevents it.
  The worker then closes its link and registers with the new token.
  That `register` is its first use and revokes the old one, so the link is never held on a revoked token.
  Only after `registered` does the worker rename `.next` over `token_file` and sync the directory, and the token is its own, for its pushes and every process it starts, only once both are done.
  When the rename or the sync fails the worker serves nothing on that connection and its pushes keep waiting; it hangs up, and the next register, with `.next` or with the renamed `token_file`, does it again.
  A `.next` an earlier try left, which may be read-only, is removed and written again, never reopened for writing.
  A rotate that starts while `registered.stop` is still being served hangs up on that connection as well.
  Jobs run on through the reconnect, as through any other (worker.md section 5).
  The worker's own pushes are the one thing that carries its token: it starts the rotate only when none is running, starts none until `registered`, and a push that still fails `unauthorized` just after a rotate is run once more with the new token.
  A push that arrives during the rotate waits for the token, and when the rotate hung its connection up meanwhile it runs over the link of the connection that registered with the new token, so it lands with that token.
- When both tokens are dead, revoked or expired, nothing the worker holds can register, and it keeps trying both, changing nothing on disk.
  Admin issues a new token into `token_file` (below); the worker reads the files again at each try, registers with it, and removes the dead `.next` once `registered` has come back.
- At every start, and whenever a rename or a sync failed, the worker goes by what is on disk: when `.next` exists it registers with that token first, and with `token_file`'s when that is refused.
  `refused` does not say why (contracts.md: a refusal before authentication says nothing more), and a refusal can pass, as when the host is still connected, so a refusal alone removes nothing: while both are refused the worker keeps both files and goes on trying each in turn, with its backoff.
  Whichever is accepted ends up as `token_file`.
  A `.next` is removed only after the other token has been accepted and `registered` has come back, so the worker never deletes a token while it holds no accepted one.
  Both files are whole and durable at every point, so a crash, a power loss, a lost reply or a failed rename leaves a worker that registers at its next try.
  A failed write of `.next` leaves `token_file` as it was and the rotate is tried again; the unused replacement is revoked by the next rotate, as "Issue, scope, expiry, revocation" says.
- The worker reads its token from these files and holds it in memory.
  What it starts with its own token, the pushes from its bare repositories, gets the token in that process's environment and does not read the file.
  So `token_file` lives in a directory of the worker's own, which a rename and `.next` need: INSTALL.md puts it at `/var/lib/yard-worker/worker.token`, and an install that has it in `/etc/yard` moves the file and changes the key; `yard check-perms` expects it there.
  A worker whose `token_file` sits in a directory it cannot write starts, and says so on its `yard doctor` line ("cannot rotate: <dir> is not the worker's to write"), since its token still works until it ends.
  The worker can rotate when its user, the owner of `token_file`, can write and search the directory by the directory's mode, as its owner, through its group or as anyone; `yard doctor` checks that and not who owns the directory.
- A worker token with less than 7 days left is named, with the days, in the same three places as the line above.
  The days are those of the token the worker holds: a replacement that no one has used yet does not count, so a lost reply or a `.next` that could not be written shows there, and when the held token ends the places say expired, however many days that replacement has.
  A worker that could not rotate shows there before it stops.
- A worker whose token expired cannot rotate: a host that was off past the token's end comes back refused.
  The three places then say "worker token expired: issue a new one with `yard token issue --identity worker:<host>` and write it to the worker's `token_file`".
  Issuing is admin's, as for the first one.
- An issued worker token is worth what section 5 gives a worker: GitHub tokens with the conductor's set.
  On a host where the runner is the worker's own user, every job can read `token_file`, so every job there has that reach.
  Section 3 removes it on yardd's host by the two users of migration step 5, and on the Mac and every other lane host by `yard-worker` and `yard-lane`.
  A host with a worker and a runner on one user by hand still has it.
  `yard doctor` on a lane host, which reads `/etc/yard/worker.toml` unless `--worker-config` or `YARD_WORKER_CONFIG` names another, says so when the worker and the runner share a user ("jobs on this host can read the worker's token"), and INSTALL.md puts the two users before the issue step on every host, the Mac included.
- `[hosts.<name>] worker_token` stays: its presence says the host runs through a worker (worker.md section 8), which is how a single-host install and the rollback of worker.md section 8 are told apart, and it is the fallback above.
  The file it names need not exist: `yardd` starts without it, and at start reads only the files of hosts with no `worker:<host>` row, so a stale file of a host that has one stops nothing, and with no file and no row every `register` for that host is refused and the three places say "worker token not issued".
  So a new install starts `yardd`, issues `worker:<host>`, and writes the token to the worker's `token_file` only, in that order.

Where this shows elsewhere: worker.md section 2 resolves `register`'s token in the tokens table as `worker:<host>`, the file only while no row exists, and gives `registered` and `heartbeat_ack` a `token_expires_at`; `refused` is unchanged.
contracts.md, `yard status` and `yard doctor` say "worker token not issued", or the days left under 7.
INSTALL.md issues the worker's token and writes it to the worker's `token_file`.

### A role session's token

A role activation's token travels in memory in the launch order, including over a worker connection, and is added as `YARD_TOKEN` only to that session's process environment.
The saved order omits it; an empty `tokened` marker records that the launch had one, so a restarted runner treats the lost token as it does a lane job's.
A warm-up has no role token.
Existing job files are not rewritten: any role tokens they hold die with their sessions and are not used as launch credentials.

### A lane's token: launch to close

1. At each job's launch, once the start is past the spend brake, the build cap and the stop fence, `yardd` mints a lane token for `lane:t-123`, records `ticket_id` and the `gen` of the conductor's live claim, and sends it to the worker inside the launch order.
   The token's `scope` names the job's key: `yard job end` takes that job's key and no other, so a token kept from an earlier job ends no later one (pipeline.md, section 2).
   A lane token with no job in its scope, such as the one the conductor's git calls use, ends no job.
   A review, behaviour review or verify job gets a reviewer job's token in its place, identity `reviewer:t-123`, minted the same way and bound to the same claim, its scope naming the job: it permits `yard job end` on that one job and nothing else, under every `enforce` value, and dies when the job ends (pipeline.md (Reviewers)).
   The review worker's own token never reaches the job: the runner passes the launch's token alone.
   A helper job an activation or the chief starts with `yard job run --slot` gets a helper token, identity `helper:<key>` and prefix `yard_helper_`, its scope naming the job and its row naming the activation (none for a kept helper's or the chief's): it permits `yard slot run` for that one job and the helper reads listed under "Reads by identity" below, and nothing else under every `enforce` value.
   It carries no GitHub permission and is revoked when the job ends (harness.md (A role's helper jobs), With a build slot; t-1224).
2. The worker hands it to the runner (section 3), which puts it in the job's environment as `YARD_TOKEN` and nowhere else.
   Neither writes it to disk: the order file in the job dir is written without it.
   A failed check's rerun of its failing tests on the base branch is part of that check: the worker keeps the token in memory for it, so the rerun runs with the same `YARD_TOKEN`, and a check run launched with none has none, whatever `check_env` names.
   Only a check's token is kept, and only until the check ends; a model job's is never kept.
   A runner that restarts while a check runs has lost its token, which is never on disk.
   The check's own run under way, or its rerun, keeps its own, in its environment; a base run the restart interrupted starts again.
   The runner starts no test job, rerun or base run with none: it would fail to authenticate and could pass a base failure off as the lane's.
   The check waits, keeping its slot, while the gate mints it a new token under the same live claim, its scope the same job, and sends it to the runner, which keeps it in memory only (worker.md section 6a; t-2330).
   A check that can be given none, as on a worker that predates the call, fails marked `token_lost`, and the conductor runs it again once as a new job with a fresh token; a second token loss in a row on that head parks `job_failed` saying the token was lost.
   An unpark starts a new job with a new token.
3. A lane token is valid only while `claims` holds a live claim on its ticket with the same `gen`.
   So every way a lane ends kills it with no separate step to forget: `after_merge.done` and `yard ticket close` release the claim, and an expired lease or a new claim kills it, because a new claim always has a new `gen`.
4. `yard lane stop`, and the console's Stop, park the ticket with reason `stopped` and keep the claim, and revoke the lane's tokens in the same transaction.
   A request with a revoked token is refused at once, whatever the lease says: stop is the control for a lane that misbehaves, and a cancelled job's process, or one it spawned, can still hold its token.
5. A job started after a park, an unpark of a stop included, gets a fresh lane token under the same claim.
   The parked ticket keeps its claim (contracts: Service), so the token stays valid until the lease runs out or the lane ends.

### `--by`, `--holder` and `--from` stop being trusted text

- Every record's actor field (`by` in event payloads, `ratified_by`, a decision's author, a post's sender, a claim's holder) is filled by `yardd` from the actor.
- During migration `--by` stays accepted and must equal the actor's name; a mismatch is an error under `enforce = "on"` and a logged warning under `"warn"`.
  A later release removes `--by` from `ack`, `unpark`, `answer`, `settle`, `ticket close` and `ticket tier`.
- `yard post` is built without `--from`.
  The sender is the actor.
- Until then the socket refuses `post --from owner` and `post --from admin` from every peer, admin included, and `warn` logs a `--from` that is not the actor (#114).
  It refuses `close --by owner` and `close --by admin` the same way, and `owner` as the `--by` of `ack`, `unpark`, `adopt`, `answer`, `settle`, `ticket close`, `ticket reopen` and `ticket tier` and the `--role` of `status` and `commitment add`, under every `enforce` value: a write as owner comes only from the console (#139).
  `yardd` is reserved the same way: it refuses `ticket new --by yardd`, since yardd files its own tickets in the store.
  A note to the lane (`post --to lane`) holds its `--from` to the caller under every `enforce` value, except that `admin` may name a configured role: a role whose session shares `yardd`'s uid reaches the socket as `admin`, and without this no `--from` would let it send a running job a note (#t-817).
- `yard claim --holder` and `yard run --holder` are accepted only from admin.
  A worker's holder is always `run@<host>` for its own host.
- `ticket block --by` and `unblock --by` name a ticket, not an actor, and are unchanged.
- `--direct` opens the database file, which only the `yard` uid can read.
  Records it writes carry `by: "direct:<uid>"`.
