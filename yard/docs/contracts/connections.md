### A check or build job's log

`yard job log <job> [--out <path>]` (read-only, t-2723) prints the output of a job of kind `check` or `build`, whichever host ran it.
It is for the role that owns the ticket's repo, the chief, the owner (and the `owner` token) and admin; another role is refused, naming the owning role.

- By default it prints the failed tests (the repo's `failed_test_pattern`, else libtest's line) and the end of the log, 4000 bytes in all.
  `--out` writes the whole log: the client reads it from yardd in 1 MiB chunks and writes the file, so yardd is told no path.
- A job on yardd's host is read from its job dir; a recorded status instead of a readable log path falls back to that job's stdout.
  A job on a worker host is read from yardd's copy when that is whole, else from the worker by `fetch` (worker.md, section 2).
  If the worker is disconnected or cannot provide the log, a copy that kept only the log's end still prints, saying so.
  `--out` never writes that partial copy as the whole log.
- A running job prints what there is and says it is still running.
- Each refusal is one line: the job is not a check or build job (see `yard session show`, `yard job output`); the host is not connected, by name; the log has been cleaned up.

## Dropped connections

Every connection `yardd` drops or refuses, and every request it refuses, leaves one line in `yardd`'s log naming the peer and the reason (t-825), on the worker listener, the Unix socket and the console listener.
`src/service/drops.rs` writes it, as `yardd: dropped <peer>: <reason>`.

- The peer.
  A TCP peer is its remote address, with no port, so a peer that reconnects is one peer: `10.0.0.5`.
  Once a worker's `register` has named its host, the host follows: `10.0.0.5 (rh2)`.
  For an unconfigured host, the address and a shared unconfigured-host reason form the key; the line retains the first name sent in that window.
  Configured hosts have separate keys.
  A register with review scope uses the review worker's identity and the refusal's reason for its key, separate from unconfigured hosts.
  A Unix-socket peer is `unix`, and once its token has been read, its role or identity follows: `unix (coordinator)`.
  A console request refused by `POST /v1/command`'s bearer check is its remote address.
- The rate.
  One line per peer and reason per 60 s window.
  The first drop in a window logs at once; later ones in that window are counted.
  On a subsequent drop, expired windows are written out and removed, each ending with `(<n> more since <time>)` even when the count is zero; the time is that of the first line in UTC.
  A summary also starts the next window for that key, so a later drop for it is not logged again within 60 s.
  The table holds at most 1,024 windows and recently reported keys together.
  When full, inserting a new one discards the oldest recently reported key first, or writes out and removes the oldest open window if none remain.
  A reason is matched up to its first `: `, so a detail after it (a size, a parse error) does not split the count.
  Every path below follows the same rule.
- The answer.
  Where the protocol has a refusal and the socket is open, the peer gets it too and can log the reason; otherwise the connection closes unanswered and only the log line says why.

| Listener | Dropped or refused | The peer is told |
|---|---|---|
| Worker | A first line not whole within 5 s; a peer that closes before sending one; a read error | Nothing: closed unanswered (worker.md section 1) |
| Worker | A 17th connection open unregistered | Nothing: closed unanswered |
| Worker | A first line that is not JSON | `refused` with `malformed register: <error>` |
| Worker | A first line too long, or a `register` refused (worker.md section 1) | `refused`, with the reason once the token is proven |
| Worker | A registered worker closed for silence, a line it cannot read, a revoked or expired token, or a failed cleanup | The connection closes |
| Worker, any | A socket that cannot be cloned, or no thread for the connection | Nothing |
| Unix socket | Over 128 connections open | An error answer, `try again` |
| Unix socket | A request not whole within its timeout, over 1 MiB, not JSON, or a peer whose uid cannot be read | An error answer with the reason |
| Unix socket, network API | A command `admit` refuses (`refused <word>: <why>`), or a bearer that is no live lane or worker token | An error answer: the refusal, or `unauthorized` |
| Unix socket, console | An answer that cannot be written in time | Nothing: the peer has gone or does not read |
| Console | Over 128 connections open, whatever they ask | Nothing: closed unanswered |
| Console | A `/v1/command` request with 64 of them open | 503 with `Retry-After: 1` and an empty body, which the client reads as no answer and asks again |
| Console | A `wait` command with 8 of them open | 503 and an error answer, `retry` |
| Console | A large read (`design/console-api.md`, Memory) with 16 of them open | 503 `busy` with `Retry-After: 1` |
| Console | Any other request with 16 of them open | 503 `busy` with `Retry-After: 1` |
| Console | A head not whole before the timeout or the peer's close; a body that does not arrive | Nothing |
| Console | A head over 8 KB, malformed, or a body over its path's limit; a body cut short; a `Host` that names no console address (421); a write without the console's `Origin` (403); a bearer that is no live session | The HTTP status |

Not drops, and not logged here: a request answered as asked, the deploy helper's `{"build":true}` on the Unix socket (answered `{"build":"<12 hex>"}`, to any caller that can open the socket, with no token: `docs/design/worker.md`, section 9a), a 404 or other refusal of a route's own, and a worker that closes its own connection (logged as that).
