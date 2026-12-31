## Passkey

The design is `identities.md`, section 4.
This section says what the console does with it.

### Secure context

A browser offers WebAuthn only in a secure context: an `https` page, or `http://localhost`.
`yardd` speaks plain HTTP on a loopback address, so on the tailnet the console is reached through `tailscale serve`, which terminates HTTPS with the tailnet's certificate for the host's `ts.net` name and forwards to `[console] listen`:

```
tailscale serve --bg --https=443 http://127.0.0.1:7878
```

The console's origin is then `https://<name>.<tailnet>.ts.net`, reachable only from the owner's tailnet.

The console is served under the full `ts.net` name of the machine that runs yardd, so `origin = "https://<name>.<tailnet>.ts.net"` and `rp_id` is that host.
Passkeys are bound to `rp_id` and the apps' associated domain names the same host (`app.md`, Install), so moving yardd to another machine changes the name: `[console]` in the config changes, both apps are rebuilt and the owner enrols a passkey on each device again.
Rejected: a tailnet service name, which would stay the same across a move.
Tailscale lets only a tagged machine host a service, and tagging the machine that runs yardd changes how the tailnet's access rules treat it.
`[console] rp_id` is that name and `[console] origin` is that URL.
`yardd` refuses to start when `origin` is neither `https` nor `http://localhost`, or when `rp_id` is not its host or a parent domain of it.
`origin` is also what #115 checks `Host` and `Origin` against.
Without `rp_id` the console serves reads only to a role's token and refuses every write.
`GET /auth/origin` answers `{"origin": "<[console] origin or null>"}` with no session, behind the same `Host` check as everything else (421 otherwise).
When a page is opened on `localhost` or a loopback address and the origin names another host, the enrol page and the console say that passkeys work only at the console's own address, and link to it, at the view open when the link is shown; a draft is kept per origin, so the sign-in sheet tells the owner to copy unsent text first; there is no notice when the origin is itself localhost or unset.
For tests and work on yardd's host itself, `rp_id = "localhost"` and `origin = "http://localhost:<port>"` work with no certificate.
Rejected: TLS inside `yardd`, which would need a certificate, its renewal and a TLS dependency for what `tailscale serve` already does.

### Enrol

1. Admin runs `yard owner enroll --label phone` on yardd's host.
   It prints a one-time code, good for 10 minutes; `yardd` stores its SHA-256.
   `yard owner list` prints the live passkeys and `yard owner revoke <id>` ends one.
2. The owner opens `/enrol` on the phone and types the code.
   The page posts `{"code"}` to `POST /auth/enrol/options`, which answers with WebAuthn creation options (user verification required), and calls `navigator.credentials.create`.
3. The page posts `{"code", "credential"}` to `POST /auth/enrol`.
   `yardd` verifies the credential and, in one transaction, marks the code used and stores the credential: its id, its COSE public key, its counter and the label.

A code that is unknown, used or expired gets 401.
A credential that does not verify gets 400 and leaves the code good.

The app enrols the same way, from its "Enrol with a code" sheet (`app.md`, Sign-in): the owner types the code, the app posts the same two requests with `Origin` set to `[console] origin`, and the device makes the passkey.
The device writes `https://<rp_id>` with no port into the credential's client data, so while `[console] app_ids` is set `yardd` also takes that origin in an enrolment's client data, as it does for a sign-in that asks for a token (D-790-1).
Both requests' `Origin` header stays the console's own, as the app sends it; `POST /auth/enrol/options` carries no client data.
The one-time code still gates it; where one comes from is in "A code for another device", below.
While `app_ids` is empty, an enrolment from `https://<rp_id>` is refused (400) and the code stays good.

### Enrol by QR code

Not built; the design is `identities.md` section 4, "Scanning to enrol".
The QR code holds `<[console] origin>/enrol#<code>`.
The page reads the code from after the `#`, takes it out of the address, and sends the two requests above, with one field more in the second.

| Where | Rule |
|---|---|
| `POST /auth/enrol/options` | `{"code"}`, as above |
| `POST /auth/enrol` | `{"code", "credential", "sign_in": true}`. `sign_in` is optional and only the page sends it. With it, one transaction uses the code, stores the passkey, writes the alert and makes a session. The answer adds `"signed_in": true` and sets the session cookie, as `POST /auth/login` does. Without it, the answer is as today and no session is made |
| Refusals | 401: the code is unknown, used or expired. 400: the credential does not verify, or `sign_in` is true and the credential's client data names an origin other than `[console] origin` (`https://<rp_id>` included, where the two differ); 400 when `sign_in` is not a boolean. After a 400 the code stays good and nothing is stored |

### Approve an app

The four `POST` routes are built; `GET /approve` with its page, and the Linux app, are not.
The design, its times and the words shown are in `identities.md` section 4, "Approving an app from the browser".
None of these needs a session.
The four `POST` routes are held to the `Host` and `Origin` rules, as the sign-in routes are; the app sends `Origin` set to `[console] origin`.

| Route | Sent by | Input | Answer | Refusals |
|---|---|---|---|---|
| `GET /approve` | the browser | What follows the `#` stays in the browser: `challenge`, `port`, `state`, `app` | The page | 403, a page saying "Open this from the Yard app.", when `Sec-Fetch-Site` is present and not `none` |
| `POST /auth/approve/start` | the app, before it opens the browser | `{"challenge", "name"}`: the app's challenge, base64url of 32 bytes with no padding (43 characters), and its name, 1 to 64 bytes | `{"ok": true, "expires_at"}`: `yardd` keeps the request until then (Unix ms), 5 minutes on | 400 `challenge` or `name` malformed; 404 no `[console] rp_id`; 409 a request with this `challenge` is already waiting (its end does not move); 410 this `challenge` was already approved or has run out, and is never started again; 503 64 requests already wait |
| `POST /auth/approve/options` | the page | `{"challenge", "name"}`, as sent to start | WebAuthn request options, user verification required, over a new challenge kept 2 minutes and bound to `approve`, this `challenge` and this `name` | 400 `challenge` or `name` malformed; 404 no `[console] rp_id`; 409 no passkey registered; 410 no request with this `challenge` and `name` is waiting (never started, run out or already approved); 503 64 challenges already wait |
| `POST /auth/approve` | the page | `{"challenge", "name", "credential"}` | `{"ok": true, "code", "expires_at"}`: the one-time code for the app, good for 60 seconds or until the request's end, whichever is first, and its end (Unix ms). The request ends in the transaction that stores the code. No cookie | 400 malformed; 401 the assertion does not verify, its origin is not `[console] origin`, its passkey is revoked, or its challenge is unknown, used, expired or was issued for anything else; 410 the request has run out or was already approved |
| `POST /auth/collect` | the app | `{"code", "verifier"}`: the code from the loopback answer, and the verifier, base64url of 32 bytes with no padding | `{"ok": true, "token", "expires_at"}`, as `POST /auth/login` with `"token": true` gives. No cookie | 400 malformed; 401, in the same words for each, when the code is unknown, used or expired, the verifier's SHA-256 is not the approved challenge, or the approving passkey has been revoked. A wrong, malformed or missing verifier uses the code up; the last two answer 400 |

Every refusal is `{"ok": false, "error": "<why>"}`, the page's 403 apart.
`POST /auth/login` refuses a challenge issued to `/auth/approve/options`, and the reverse.
The page's script is served beside it, open like `/enrol.js`.

### A code for another device

Not built; the design is `identities.md` section 4, "Showing the QR code from a signed-in computer".

| Where | Rule |
|---|---|
| `POST /api/passkeys/codes` | `{"label"}`, the new device's name, 1 to 64 bytes. Always signed: it needs a live session and, in `X-Yard-Assertion`, a fresh assertion over this request, whether `signed_writes` is on or off. The answer is `{"ok": true, "code", "url", "expires_at"}`: `url` is `<[console] origin>/enrol#<code>`, which the app draws as a QR code, and `expires_at` (Unix ms) is 10 minutes on. The code is in no other answer, no post and no log. An unused code the same passkey issued before stops working |
| Refusals | 401 `sign_in` with no live session; 401 `assertion_required` with no valid assertion, a challenge id in `X-Yard-Challenge` included; 400 `label` |
| `POST /auth/challenge` for this path | Answers with WebAuthn request options even with `signed_writes` off. Refused as for any signed write: 401 `sign_in`, 409 with no passkey, 503 with 64 waiting |

### Sign in

Every read needs a reader too: the app shows the sign-in sheet when a read or a write answers 401 `sign_in`.
It posts to `POST /auth/login/options`, calls `navigator.credentials.get`, and posts the credential to `POST /auth/login`, which sets the session cookie for `[console] session_days` (default 7).
With `signed_writes` off, every write then goes out with no prompt.
With it on, a post and an answer to a question without `keep_list` do.
`POST /auth/logout` ends the session.
The web version signs in the same way and keeps the cookie, never a token (`identities.md` section 4, The web version's session; not built).

### Every read wants a reader

Every `GET` and `HEAD` under `/api/` needs a reader, checked before the route is looked at, so a read route cannot be added open (t-1187).
The console is reachable from the whole tailnet, and the build boxes on it run model-driven code, so the tailnet alone is no reader.

| Reader | Sent as | Reads |
|---|---|---|
| The owner's console session | the session cookie, or its token as `Authorization: Bearer` (the app) | everything |
| A role's token: a running activation's, identity `role:<name>` | `Authorization: Bearer` | everything, the owner's Direct threads included (D-1187-1) |
| A job's token: a lane's, a reviewer job's or a worker's | `Authorization: Bearer` | only the three session-log reads (Sessions), scoped as harness.md section 3 scopes them |

- No credential, a session that has expired or was ended, or a bearer token that is no live session or token: 401 `sign_in`.
  The app and the page offer Sign in.
- A live token whose scope does not reach the read (a job's token on any read but the session log's): 403 `{"ok": false, "error": "forbidden", "detail": "<why>"}`.
  The app shows no sign-in sheet for it: signing in would not change the answer.
- Left open, behind the same `Host` check as everything else (421 otherwise): `GET /auth/origin`; the sign-in and enrol routes under `/auth/`; the pages and static files they need, `/`, `/enrol`, `/enrol.js`, `/origin.js`, `/viewer.js`, `/pause` and `/pause.js` (which sign in first), the viewer's `/files/` page and `/.well-known/apple-app-site-association`.
  Once built, also `/approve` and its script, and the approve and collect routes, which are under `/auth/`.
- Without `[console] rp_id` no session can be made, so only a role's token reads.

Rejected: letting a job's token read what its ticket shows (Option B of D-1187-1); a job reaches what it needs through the CLI and its brief.

### Each signed write

An answer to a question whose `keep_list` is set, and each action button.
`POST /api/passkeys/codes` (not built) takes the steps below as they are with `signed_writes` on, whatever the setting.
For the rest, with `[console] signed_writes` off, step 1 answers `{"id", "assertion": false}`, step 2 is skipped, step 3 sends the id in `X-Yard-Challenge`, and step 4 checks everything but the assertion.
With it on:

1. The app posts `{"method": "POST", "path": "/api/...", "body": "<the body as text>"}` to `POST /auth/challenge`.
   `yardd` stores a challenge with the SHA-256 of `method`, `path` (the request target, query included) and `body`, for 2 minutes, and answers with WebAuthn request options.
   At most 64 challenges wait at once; over that the answer is 503.
   With no passkey registered it is 409.
2. The app calls `navigator.credentials.get` with those options: the device asks for the owner's face, finger or PIN.
3. The app sends the write with the header `X-Yard-Assertion`: the credential's `toJSON()` as JSON, in base64.
   The body is the write's own, unchanged.
4. One guard in `yardd` checks every signed write: the request carries a live session, the challenge was issued to that session, is waiting and not expired, the request hashes to the challenge's action, and the assertion verifies (signature against the stored public key, origin, relying party, user verification, and a counter that does not go backwards).
   It then, in the write's own transaction, deletes the challenge and records the use on the credential, and only if the assertion's signature counter is above the stored `sign_count` (or both are 0, for an authenticator that keeps none): the library checks the counter against the one the challenge was issued with, which two challenges issued together share.
   Only the request whose delete removed the row runs; a second submission of the same assertion gets 401.

The guard hands the write the credential that signed, so the write can record its label on the board.

The `/auth/` routes take `POST` with `Content-Type: application/json` only (415 otherwise), for the reason the write endpoints do.

`POST /auth/challenge` needs a live session (401 `sign_in` otherwise).
A write's refusal is `{"ok": false, "error": "sign_in" | "assertion_required" | "<why>", "detail": "<why>"}`; the app signs in on `sign_in` and sends the write once more.
