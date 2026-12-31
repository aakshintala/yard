## 4. The owner's passkey

The console is served by `yardd` on the tailnet over HTTPS (`tailscale serve` in front of `[console] listen`), which gives a stable origin for WebAuthn.

Enrol:
1. Admin runs `yard owner enroll --label phone`.
   It prints a one-time code valid for 10 minutes and stores its hash.
2. The owner opens the console's enrol page, types the code, and the browser runs `navigator.credentials.create` with `userVerification: "required"` and a resident key.
3. `yardd` verifies the attestation (format `none` is accepted; attestation adds nothing for one owner), then in one transaction marks the code used with `UPDATE ... WHERE used_at IS NULL AND expires_at > now` and stores the credential only if that update changed a row.

Sign in: a WebAuthn assertion against a fresh challenge, consumed the same way as a write's (step 3 below).
Success sets a session cookie (`HttpOnly`, `Secure`, `SameSite=Strict`, `[console] session_days`, default 7).
Every read under `/api/` needs a reader too: the owner's session, or a bearer token whose scope decides what it may read, since the build boxes on the tailnet run lane code (t-1187; `console-api.md`, "Every read wants a reader").

Writes come in two tiers.
The signed tier is off unless `[console] signed_writes = true` (default `false`); with it off, the writes of the signed row need no assertion and the console never asks for the passkey after sign-in.
They still take a one-use challenge bound to the action, so a press replayed or sent twice runs once.
Why it is off is at the end of this section.

| Tier | Writes | Needs |
|---|---|---|
| Session | Ticket edit, priority, milestone and labels; a reply, a note, closing a topic or a question (the latter approves nothing), and an answer to a question whose `keep_list` field is empty. With `signed_writes` off, a reply that is only yes or no can also answer a keep-list question ("A typed yes or no", below) | A live session, and the `Host`, `Origin` and content-type checks of console-api.md |
| Signed | Ticket hold and close; an answer to a question whose `keep_list` field names an item; `pause` and `resume`; each action button | A live session and a fresh assertion over that action, as below |

The merge card and the card that changes a repo's rules (repo-policy.md; **not built**) are in the signed tier.
Only a press answers them: no typed yes, no `yard answer --owner-said` and no `yard decision record --owner-said`.
In a repo with `review = "off"` `yardd` posts `yard/review` from the repo's rules, with text that says so; everywhere else it still posts it only from a review worker's record.

- A session write is recorded on the board with the session's credential label and `signed: false`; a signed one with `signed: true`.
- An owner answer counts as approval of a keep-list item when it is `signed: true`, when it is an answer in session that the owner has confirmed (section 4a), or when it is a console answer to a question with `keep_list` set, made while `signed_writes` is off.
  A role that asks for such an approval without setting `keep_list` gets an answer that does not count, so the flag cannot be left off to skip the prompt.
  `yard read --decisions` shows the field.
- `yard owner revoke <id>` ends that credential's sessions.
  Removing a passkey from another signed-in device likewise ends its sessions on their next read and prevents the removed passkey from signing in again.
  Either removal also ends its push registrations and every legacy registration whose passkey is unknown, with a `push.removed` event for each; registrations of other passkeys stay.
  A non-live passkey removes nothing (D-2602-3).
  Legacy registrations survive the migration, but a removal before another device next registers silences that device until it registers again; legacy web registrations cannot re-register.
  `POST /auth/logout` ends the current session only.
- The console's routes are `/auth/enrol`, `/auth/login` and `/auth/logout`.
  Config: `[console] rp_id`, `origin`, `session_days = 7`.
  `yard owner enroll` and `yard owner revoke` are admin only.
  The routes that approve an app and issue a code from a signed-in device are designed below and not built.
- A typed yes or no.
  With `signed_writes` off, the owner's reply, made in a live session, is recorded as the answer to an open question with `keep_list` set when the whole text is yes or no: trimmed, without case, and without one closing full stop or exclamation mark (D-1415-1, D-1415-2).
  - The question is the one the reply names.
    A reply that names no post counts only when exactly one such question is open in the thread, and only when that question is the newest post a role wrote there: a yes or no after a later post by a role is a plain reply.
    The question stays open, and the role is told so with the reply, on the line before the quote: a yes must quote the question or follow it directly.
    What the role is told goes by the thread as it stood when the owner replied, so later posts neither add nor remove it; when the question has been settled since, it says that.
    A yes or no that quotes the question answers it wherever it is.
    Posts by the owner and events by yard do not count as a role's.
    Two open questions answer neither.
  - Ordinary posts are not candidates for this answer: yard checks for a question to the owner with `keep_list` set before looking for an answer to it, so a history of ordinary messages does not cause a reply-by-reply answer scan for each one (t-2976).
  - A question that offers choices takes the word only when exactly one option is for it: its key is the word, or its label is the word or starts with it followed by a comma, a full stop, a colon or a dash ("Yes, delete it").
    An en or em dash may have spaces before it; a hyphen must have one, so "No-op for now" is not a no (D-1487-1).
    With no such option or several, the question stays open, and the role is told with the reply that no single option matched the word.
  - `yardd` writes the answer in the reply's transaction, through the console answer's code and checks, so it counts and closes the question as one does.
    The reply stays as a post, and the role is started once, on the answer.
  - It never answers a card, a recorded answer's confirm card (section 4a) included: only a button on the card does (D-1418-1).
    The text the role gets with such a reply says that the question is still open, or the record not confirmed.
  - Any other text, such as "yes, but shorten it", is only a post: it approves nothing on the keep list, the question stays open, and the role asks again with the changed action.
  - With `signed_writes` on, a typed yes or no is only a post: the signed answer is needed.
  - The note the owner closes a question with is never read as a typed yes or no, whatever it says (console-api.md, Kinds, `question`).
- A write with no session gets 401 `sign_in`; a signed write with a session and no assertion gets 401 `assertion_required`.
  An owner answer to a question with `keep_list` set is stored with `signed: true` when signed; `yard read --decisions` prints the field.
- With `signed_writes` on, the tiers keep keep-list approvals out of reach of a script injected into the console page through text a model wrote: it can post a note or an ordinary answer, which the board shows, and nothing on the keep list.
- Why the signed tier is off by default.
  A fresh assertion proves the owner's device made one approval.
  That is worth a prompt per approval only where nothing else can write an owner answer.
  While `enforce` is not `on`, the roles' sessions run as the Unix user that owns the store, so a session that meant to forge an answer would write the database and never touch the console; Until then the prompt costs the owner a touch per approval and stops no session that means to forge.
  One case it does stop, and that turning it off leaves open: a session misled by text it read, driving a browser in which the owner is signed in to the console, can press an approval.
  The permission rules see a click on a page, not a write to the store.
  So the owner signs in to the console only from a browser or profile that no agent tool drives; yard cannot check this, and it is the owner's standing step (Owner's steps).
  Turning `signed_writes` on is a step of the migration (section 6), taken with `enforce = "on"` or left off, as the owner chooses then.
- The console renders every post body as text, never as HTML, and serves `Content-Security-Policy: default-src 'self'`, so the injected-script case needs a bug in the console's own code.

Each signed write:
1. The console sends the action.
   `yardd` stores a challenge: 32 random bytes, the SHA-256 of the canonical action JSON, the session, and an expiry 2 minutes out.
2. The browser asks for an assertion on that challenge with user verification.
3. `yardd` checks the signature with the stored key, the origin and RP id, UV set, the counter not going backwards (when the authenticator keeps one), and that the action sent with the assertion hashes to the stored one.
   Then, in one transaction, it consumes the challenge with `DELETE FROM webauthn_challenges WHERE challenge = ? AND expires_at > now RETURNING action_hash`, runs the action and records it on the board with the credential's label.
   Only the request whose delete returned the row runs the action; a concurrent second submission of the same assertion finds no row and is refused.

Stored, in migration `0013_owner_auth.sql`:
- `owner_credentials`: `id`, `credential_id`, `public_key` (COSE), `sign_count`, `label`, `created_at`, `last_used_at`, `revoked_at`.
- `owner_enrolments`: `code_hash`, `label`, `expires_at`, `used_at`.
- `console_sessions`: `hash` of the cookie value, `credential_id`, `created_at`, `expires_at`.
- `webauthn_challenges`: `challenge`, `action_hash` (NULL for sign-in), `session_hash`, `expires_at`.
  Nothing in these tables is a secret: public keys, hashes and expired nonces.
  The nightly dump can carry them.

Recovery: a lost passkey is revoked with `yard owner revoke <id>` and replaced with `yard owner enroll`, both as admin over SSH.

Library: `webauthn-rs`, since the CBOR, COSE and origin checks are where hand-written WebAuthn verification hides bugs.

Passkeys: one is enough, enrolled from the phone.
A passkey kept in a synced store (a phone's cloud keychain, a password manager) is already on the owner's other devices and outlives the phone.
A second can be enrolled at any time with another code.
A lost passkey is recovered over SSH, as above.

### Signing in through the browser, and by QR code

Designed in t-1784.
The approve and collect routes are built (`console-api.md`, Approve an app); the pages, the Linux app and the QR code are not.
A device whose app cannot use a passkey (Linux) signs in by the owner approving it in their own browser; a new phone is added by scanning a QR code.
Both are one page with one set of rules.
The passkey stays the only way in: no password, no account with us.
The routes, with their inputs, answers and refusals, are in `console-api.md`, Passkey.

One page file is served at two addresses, and the address decides what it shows: `/enrol` adds this browser's passkey for a one-time code, `/approve` lets an app in.
Rules for both:
- The page works only at `[console] origin`, and only a browser on the tailnet can load it.
- What the page is given comes after the `#` in its address, which a browser never sends to a server.
  The page's first act, before any request, is to read it and take it out of the address with `history.replaceState`.
- It asks for the passkey only after a press, never on load.
  It shows text it was given as text, and it cannot be framed.
- A code is stored as its SHA-256 only, works once, and is never logged.

#### Approving an app from the browser

The known weakness of approving in a browser is a person approving a request someone else started: in the device flow (RFC 8628, section 5.4) whoever started the request collects the session, and the standard offers only warnings against it.
So the session here needs two things that meet only on the computer that asked: a secret the app keeps, and a code sent to that computer's own loopback address by the browser that approved.
A request started on another computer gets nothing, even when the owner approves it.

1. The owner presses "Sign in" in the app.
   The app makes a random 32-byte verifier, which it keeps in memory and shows to nobody, its `challenge` (base64url of the SHA-256 of those 32 bytes) and a random `state`.
   It listens on `127.0.0.1`, on a free port, for this request only.
   It posts the `challenge` and its name, such as "Yard on <computer>", to `yardd`, which keeps the request for 5 minutes from then, by its own clock.
   After that it can be neither approved nor collected, however often the link is opened.
   A challenge is started once: while its request waits, its time cannot be put back, and once it is approved or has run out, `yardd` keeps it and refuses it for good, so neither an old link nor an assertion made for it comes back to life.
2. The app opens the browser at `<origin>/approve#challenge=<challenge>&port=<port>&state=<state>&app=<name>`.
   It shows a check code of six characters, made from the SHA-256 of the challenge.
3. The page makes the same check code and shows: "<name> asks to sign in to Yard", the check code, and "Approve only if you just pressed Sign in in the Yard app on this computer and it shows this code."
   The name is the app's own claim, and the page says so.
   The buttons are "Approve" and "Refuse".
4. "Approve" asks for the passkey.
   The assertion is over a challenge issued for this approval alone (its action is `approve`, the app's challenge and the name), so an assertion made for a sign-in or a write cannot approve, and an approval's cannot sign in or write.
   Only `[console] origin` is accepted in it.
   `yardd` gives that challenge, and takes the approval, only while the request it was told of in step 1 is waiting, with that name; an approval ends the request, so a link approves once.
5. `yardd` answers the page with a one-time code bound to the app's challenge.
   The page goes to `http://127.0.0.1:<port>/answer?code=<code>&state=<state>`.
   It builds that address from the port alone (a whole number, 1024 to 65535), so a link cannot name another host.
6. The app ignores an answer whose `state` is not its own and goes on waiting.
   For its own, it posts the code and the verifier to `yardd` and gets a session token, once.
   It then answers the browser with a small page of its own and closes the port.

- Proof that the request is the app's own: the verifier.
  The code alone is worth nothing, so an answer caught on the way (another program on the port, the browser's history) gives no session.
  `state` is no secret; it only sorts out stray answers.
- Spotting someone else's request: the page is refused when the browser says a web page sent it there.
  A load of `/approve` whose `Sec-Fetch-Site` header is anything but `none` gets 403 and "Open this from the Yard app."
  A browser sends `none` when no page asked, as when an app opens an address; a request without the header passes.
  This does not catch a link pressed in a mail or chat program that is not a web page: there the check code, which no app on the screen shows, is what the owner has to go by.
  UNVERIFIED in Chrome and Firefox on Linux: the Linux app's ticket tries it first.
- Approving signs in the app and not the browser: the page gets no cookie.
- The session is an ordinary one: `session_days`, ended by `POST /auth/logout` or by revoking the passkey that approved it.
  `yardd` logs each approval with the app's name and the passkey's label; there is no alert, as with any sign-in.
- It works only when the browser and the app are on one computer.
  In a browser elsewhere the last step finds nothing listening, and no session is made.
- It is for an app that cannot use a passkey itself.
  The Mac and iPhone app keep their own sign-in (app.md, Sign-in), and the web version uses the passkey in its own page.

| What runs out | After |
|---|---|
| The request, from step 1, in `yardd`: the app's wait, the approval and the collection | 5 minutes, the one-time code included |
| The passkey prompt's challenge | 2 minutes, as every challenge |
| The one-time code | 60 seconds or the request's end, whichever is first, or one use, right or wrong |

| What happened | The page shows | The app shows |
|---|---|---|
| Approved | The app's own page: "Yard is signed in. You can close this tab." | It is signed in, and the refused write is sent once, as after any sign-in |
| "Refuse" pressed | The app's own page: "Refused. Nothing was signed in." (the page goes to `/answer?error=refused&state=<state>`) | "Sign-in was refused in the browser." with "Sign in" |
| The passkey prompt cancelled | "Not approved. Try again, or refuse." | Still waiting |
| Five minutes passed, or the request was already approved | On the press of "Approve", with no passkey prompt: "This request has run out. Press Sign in in the Yard app again." and no buttons | "Sign-in ran out. Press Sign in to try again." |
| `yardd` did not take the request at step 1 | No page is opened | "Sign-in could not start. Press Sign in to try again." |
| The code was too old or already used | The app's own page: "Not signed in. Go back to the Yard app." | "Sign-in did not finish. Press Sign in to try again." |
| The address is missing a part, or a part is malformed | "This link is not complete. Press Sign in in the Yard app again." | Still waiting |
| No passkey is registered | "No passkey is registered for Yard yet. Run yard owner enroll on the yard host." | Still waiting |
| Nothing listens on the port (the app was closed, or the browser is on another computer) | The browser's own "cannot connect" page | Nothing, or still waiting |

While it waits, the app's sheet says "Approve this in your browser", with the check code, "Open the browser again" and "Cancel".
"Cancel" closes the port.

UNVERIFIED: that Chrome and Firefox follow a move from the console's `https` page to `http://127.0.0.1` without a warning, and that `xdg-open` keeps what follows the `#`.
If either fails, this part of the design comes back before the app is built.

Rejected:
- The device flow: the app asks `yardd` until the request is approved, and is given the session.
  The request `yardd` keeps here only times it out; it yields nothing without the loopback code.
  Whoever starts the request collects the session, so one careless approval gives a stranger the owner's session.
- The owner copying a code from the page into the app.
  It needs no loopback, but a person can be talked into reading a code out.
- Typing the check code into the page.
  Whoever sends a false link sends its code with it.
- A link with a scheme of the app's own (`yard://`).
  Any program can register the same scheme, and loopback needs nothing installed.

#### Scanning to enrol

- `yard owner enroll --label <name>` prints the code, the address `<origin>/enrol#<code>` and a QR code of that address, drawn in text blocks.
  With no `[console] rp_id` it prints the code alone.
  The code is as today: 80 random bits, one use, 10 minutes.
- Out of logs and history.
  The code follows the `#`, so it is in no request line, and `yardd`, `tailscale serve` and a `Referer` never see it there.
  It travels only in the body of the two enrol requests.
  The page takes it out of the address before anything else, which clears it from that tab's history.
  A browser may still have written the full address to its own history or synced it (UNVERIFIED); what is left there is dead once used, or after 10 minutes.
- The page shows "Add this device to Yard" and one button, "Add this device", since a browser may refuse a passkey prompt nobody pressed for.
  Opened with no code, it shows the field to type one, as today.
- The browser it was scanned in is signed in, and only that (D-1784-1).
  `POST /auth/enrol` carries `"sign_in": true` from the page.
  `yardd` then makes the session in the transaction that uses the code and stores the passkey, and the answer sets the session cookie.
  The page goes to the web version, `/app/`, with no second passkey prompt.
  The code and a user-verified passkey creation are enough to start it: whoever holds both could sign in straight after.
- `"sign_in": true` is taken only when the credential's client data names `[console] origin`.
  The app's origin, `https://<rp_id>`, which an enrolment without it may use, is refused.
  With the console on port 443 the two are the same text, so there it is the flag that tells them apart: the app does not send it, and its "Enrol with a code" adds the passkey and does not sign in, as app.md has it.
- A phone that already holds a synced passkey for Yard cannot make a second one in the same store.
  The page then says "This device can already sign in to Yard."
  with "Sign in", which opens `/app/`.
  The code stays good.
- A code that is wrong, used or expired: "That code is wrong, used or expired.
  Make a new one."
  A cancelled prompt leaves the page as it was, with the code still good until its 10 minutes are up.
- The phone must be on the tailnet before it scans, or the page does not load.
  `yard owner enroll` and the sheet that shows a QR code both say so.

The installed Mac or iPhone app keeps its own session.
To use it after scanning, the person opens it and presses "Sign in".
Apple's documentation says an app may use passkeys only for a domain it is associated with, and that those passkeys are iCloud Keychain credentials; the app is associated with `rp_id`, which is what a passkey made on the page belongs to.
So the passkey should be offered there, but Apple does not say in so many words that one made in a browser is offered in an app, and nobody has tried it: UNVERIFIED.
If it is not offered, "Enrol with a code" in the app still works.

Yard added to an iPhone's home screen may not share Safari's session.
If it does not, the person signs in there once with the same passkey.
UNVERIFIED until t-1791 tries it.

Rejected: passing the session from the page to an installed app.
It puts a secret in a link that another app or a log could catch, and needs code in each app, to save one passkey prompt (D-1784-1).

#### Showing the QR code from a signed-in computer

- "Add a device" in Settings asks for a name for the new device, then for the passkey, then shows the QR code, the same address and code as text, and the minutes left.
- `yardd` issues a code only for a live session and a fresh passkey assertion over that very request, even with `signed_writes` off.
  A session alone never gets one, so a stolen session cannot become a passkey.
  This is the one write whose assertion no setting turns off.
- The code is in that one answer and is not shown again; "New code" asks for the passkey again.
  A new code ends the unused one the same passkey issued before, and revoking a passkey ends the unused codes it issued.
- Recorded: the code's row names the passkey that issued it (`issued_by`, NULL for one made on the host), and the new passkey's row carries that on (`added_by`).
- The alert: every passkey added, by either route and from the page or the app, writes one `alert` from `yardd` to the owner, in the transaction that stores it: "New device added: <label>", then "With a code made on the yard host."
  or "With a code from <label of the issuing passkey>.", then "Not you?
  Remove it in Settings, or run yard owner revoke <id> on the yard host."
  It is a thread root like any alert to the owner.
- The sheet watches the passkey list and changes to "Added: <label>" when the device is in.
- An app that cannot use a passkey cannot make the assertion.
  On Linux "Add a device" opens the web version in the browser, where the owner does it.
  For the same reason, with `signed_writes` on the Linux app cannot send signed writes; they are made in the web version.

#### The web version's session

It uses the console's session cookie.
It signs in with `POST /auth/login` without `"token"`, so the browser holds the session, a reload keeps it, and an enrolment made on the page is already signed in when `/app/` opens.
The cookie is `HttpOnly`, so the app cannot read it; it learns whether it is signed in from its first read, which answers or gives 401 `sign_in`.
`POST /auth/logout` ends it.

Rejected: a token kept in the browser's storage, as the installed app keeps one in the Keychain.
Any script that ran in the page could read it and take it away.

#### Stored

The approval's two tables are built; the two columns are not:
- `app_requests`: `challenge` (the app's), `name`, `expires_at`.
  A row is deleted by the approval, in the transaction that stores its code; one that has run out is dead, and the next start removes it.
- `app_approvals`: `code_hash`, `challenge` (the app's), `credential_id`, `name`, `expires_at`.
  A row is deleted by the attempt that collects it, in the transaction that makes the session.
- `owner_enrolments.issued_by` and `owner_credentials.added_by`: a passkey's id, or NULL.

These too are hashes and names, not secrets.

#### The tickets

The first lands before the other two, which run side by side.

| Ticket | What it does | Files |
|---|---|---|
| 1. The shared page | **Partly built.** `/enrol` and its passkey enrolment exist. A shared page, `/approve`, approve and collect routes, sign-in at enrolment and the new-passkey alert remain. Until `/app/` is served (t-1783), a finished enrolment stays on the page and says "This device is added and signed in." | New `yard/console/connect.html` and `connect.js` (in place of `enrol.html` and `enrol.js`), `yard/console/home.html`, `yard/console/check.sh`; `yard/src/service/console.rs`, `yard/src/service/console/passkey.rs`, `yard/src/service/console/tests/`; `yard/src/store/owner.rs`, a new migration in `yard/src/store/migrations/`; `yard/docs/contracts.md` (Console: the pages and the `/auth/` routes) |
| 2. The Linux app | **Not built.** First tries the UNVERIFIED points of the approval above. Then the listener, opening the browser, collecting the token, and the sheet's words. Keeping the session across a restart is a ticket of its own | `app/src/platform.rs`, a new file under `app/src/platform/`, `app/src/client/auth.rs`, `app/src/ui/signin.rs`; `yard/docs/design/app.md` |
| 3. The QR code | **Partly built.** `yard owner enroll` issues a one-time text code and the app has code enrolment. The QR code and address, route issuing a code with its always-signed tier, and "Add a device" sheet remain | `yard/Cargo.toml` (a new QR crate), `yard/src/service/owner.rs`, `yard/src/service/console/passkey.rs`, `writes.rs` and `settings.rs` in `yard/src/service/console/`, `yard/src/store/owner.rs`; `app/Cargo.toml`, `app/src/client/auth.rs`, `app/src/ui/settings.rs`, a new sheet beside `app/src/ui/enrol.rs`; `yard/docs/contracts.md` (Console: the write tiers) |

Tickets 2 and 3 both touch `app/src/client/auth.rs`, each adding calls of its own.
The web version's use of the cookie goes with the ticket that builds its sign-in.

## 4a. An answer given in a role's session

The owner often answers a role in that role's own session, not on the console.
Section 4 alone gives no way to record that answer as the owner's: the role could only record its own decision and quote the words, and the record would say a role decided what the owner decided.

| Item | Rule |
|---|---|
| The record | A decision of kind `owner_session`: `yard answer --owner-said <text>` on a question, or `yard decision record --owner-said <text>` with a subject. `text` is the owner's words, quoted, with nothing added and kept as given, spaces included. A `--said-at` that is not a real calendar date is refused |
| The owner's note on a console unpark | An `owner` decision in the owner's own words, recorded by the console unpark write (console-api.md) at its tier, in a signed-in session; no role records it, so it is not one of the answers listed for the owner to check. A role's `yard unpark --note` stays a `role` decision, and `--owner-said` stays the only way a role records the owner |
| Who may write it | A role, with its own token, for what the owner said in that role's session. The decision carries the role as `recorded_by`. A lane, a worker and admin cannot |
| What may not be written | An answer another role or session relayed. The role that heard it records it; nobody else can. Yard cannot check where words were heard, so this is a standing rule in every role's charter, and `recorded_by` says who answers for the record |
| What it counts for | Everything an owner answer counts for. For a keep-list item it counts once the owner has confirmed it, or at once and for its recorder alone when nobody else is to act on it ("A record has a life", below). It is shown everywhere as "owner, in session, recorded by <role>", never as a signed answer, and `yard read --decisions` gives the kind |
| The owner sees each one | A record that counts at once writes the owner no post, thread or push: it shows in the console's list and as the event line in the thread it is about, and never as needing the owner. A `pending` record is its confirm card in Needs you ("What the owner sees", below). The console lists the last 30 days of both with "Not what I said" (console-api.md (Settings)). A retraction sends an `alert` from `yardd` to the recording role, with the id and, except for a recorder-only record, the text, which starts it. For a recorder-only record the alert tells the recorder to read the record instead; existing alerts are not rewritten |
| Retracting | "Not what I said" is a session write. It appends `decision.retracted` with the owner as actor; the decision no longer counts from then, a ticket it unparked is parked again with reason `questions` when it has not merged, and the recording role is told. What was already done under it is not undone: the note says what that was. `decision.retracted` annotates the record like `park.moved`: a park before it stays the ticket's last record, so a parked ticket's answer is still taken |
| The latest answer holds | A console answer and one recorded in session carry the same weight. Where two disagree on a subject, the one the owner gave later holds, whichever way it came: console, in session, or the owner's note on a console unpark. "Later" is by when the owner said it, not when it was recorded: each record carries that time (`--said-at`, by default the time of recording) with the exact words. Not decided: whether, with `[console] signed_writes` on, a signed answer should hold over a later one in session. It is decided when that setting is turned on; until then the later answer holds there too. The brief, the resolution and a bare unpark's ruling carry only the answer that holds: when a console answer replaced one in session, the console answer is carried in its place. `yard read --decisions` marks every answer, console or in session, `holds` or `replaced` |
| Changing an answer | The owner says so, on the console or in any role's session; that session records it and it holds from then. An answer closes its topic, so on the console the change is a note to the role that asked, or an answer to its next question |
| Subject | What two answers must share to disagree: a ticket or a topic. A console answer's subject is its topic, and the ticket the question names where it names one. A record in session names its subject with `--ticket <id>` or `--topic <post>`, or is an answer on a question and takes that question's |
| Read before acting | A role reads `yard read --decisions --ticket <id>` or `--topic <post>` just before it acts on an owner answer, not only when it first got it. That read prints every owner answer on the subject, whoever asked the question and whichever role recorded it, so a reversal the owner gave another role stops this one acting on the older answer. Until that read exists, `yard read --for <name> --decisions` also lists the answers in session on a ticket `<name>` asked about or recorded a decision on. A standing rule in every role's charter |

### A record has a life, and reaches the role that acts

A record has a life for three reasons.
An answer given to one role must reach the role that has to act, which cannot treat a relay as approval.
A record that counted for ever would turn "lift it" for one job into a standing permission a month later.
And a record is one role's account of the owner: a role asked to act on a keep-list item cannot tell a quote from a misreading, and the owner's retraction comes after the action.

**One exact question first.**
A role acts on a keep-list item only after the owner's plain yes to a question that names the exact action and its target (t-1452; the owner approved this on 2026-12-22).

- The owner said yes to such a question: the role goes ahead and does not ask twice.
- The owner brought it up unasked, or in loose words: the role asks once, then waits for the yes.
- The owner said "yes, but": the role changes the plan and asks again.
- It asks where the owner is talking: a `keep_list` question in that thread on the board, or in the session when they are there.
  On the board `yardd` holds both the question and the reply, so no record is written and nothing waits for a confirmation.
- Recording an answer from a session is for break-glass use, when the owner works in a session and not on the board.
  `--asked` then takes the exact question.

What a record holds:

| Flag on `yard decision record --owner-said` | Rule |
|---|---|
| `--asked <text>` | Required. The question the owner was answering, or what was on the table, in the words used. With `--keep-list`, the exact question the owner said yes to, naming the action and its target. "Lift it" means nothing without it |
| `--covers <text>` | Required. The action, its target (a ticket, a pull request, a host, a setting and its new value) and any bound the owner gave ("for this project's lanes only"). The role that acts does this and nothing wider |
| `--life once\|until:<time>\|standing` | Required; there is no default, so the role chooses each time. `<time>` is as `--said-at` takes it (RFC 3339 with an offset, or Unix milliseconds) and is refused when past |
| `--ends-when <text>` | With `standing` only. An event `yardd` cannot see ("the new host is in service") |
| `--keep-list <item>` | Names the keep-list item the answer approves. A record without it approves no keep-list item. Whether the owner confirms it first follows from `--for` |
| `--for <role>` | Repeatable. Each role that must act. With `--keep-list`, any name but the recorder's makes the record `pending`; none, or only the recorder's own, makes it for the recorder only. Adding another role later takes a new record |
| `--ticket <id>`, `--topic <post>` or `--title <text>` | The subject. `--title` opens a topic for a record about no ticket |

`yard answer --owner-said`, an answer on a question, takes none of these: the question is what was asked, its ticket or topic bounds it, and its `keep_list` field is the item.
Its record is `once`.
`yardd` fills `asked` from the question (the job's question for a `question` park, the open question posts on the ticket for a `questions` park, the named post or its topic's root with `--topic`) and `covers` with "the answer to that question, for <ticket> only", so `yard read --decisions` shows both.
An answer to a question with `keep_list` set is `pending`, whether the question is a topic's root or a post inside it, when anyone but the recorder asked it: another role, a job or `yardd`, since that is who acts on it.
The ticket stays parked while it is `pending`: confirming it writes the answer and the unpark on the ticket, when the ticket is still on the park that was answered, and "Not what I said" then parks the ticket again.
When the recorder asked it, the record is for the recorder only, and the ticket stays parked.

| Item | Rule |
|---|---|
| `once` | Covers one decision on one subject, which several actions may carry out (a ruling, an edit, a merge). Each role that acted runs `yard decision use <id> --did <text>` when it has finished; the record is `used` when every `--for` role has, or, with no `--for`, at the first. A `once` record on a ticket is `expired` when the ticket closes. One on a topic is `expired` when not used within `[owner] once_days` (7; a kept setting, settings.md), and the role asks again |
| `until` | Holds to its time, then is `expired` |
| `standing` | Holds until it is ended, replaced or retracted. Written only when the owner's words state a rule ("always", "from now on", "the rule is"); a role in doubt writes `once`. A standing rule in every role's charter |
| Ending one | `yard decision end <id> --why <text>`, by any role: the `--ends-when` event happened, or the owner said so. Ending narrows what is approved, so any role may. It says the answer was right and is over. `use` needs a record that holds; `end` takes one that holds or is replaced. Both refuse a `pending` record and every other state, naming the state |
| A keep-list item waits for the owner when another acts on it | A record with `--keep-list` whose `--for` names a role other than the recorder (the recorder named too or not), and an answer in session to a question with `keep_list` set that anyone but the recorder asked, is `pending` until the owner confirms it on the console, which shows the question, the words, what it covers, its life and who recorded it. Confirming is a write of the tier section 4 gives an answer to a keep-list question. A `pending` record approves nothing; one not confirmed within `once_days` is `expired`, and so is one whose life ends first (an `until` time passes, its ticket closes): the life's end is read before the wait, so an expired record cannot be confirmed. So nobody runs a keep-list action on another role's account of the owner alone, and the owner is asked once, in one place, whichever roles act |
| For the recorder only | Any other keep-list record holds at once, for its recorder: that role has the owner's words first hand, so a confirmation adds nothing. It lets the recorder act with its own hands and gives nothing to anyone or anything else; in doubt, no approval (D-1452-1). Jobs and `yardd` are not the recorder: it is in no job's brief, approves no held workflow-file change, unparks no ticket and settles no keep-list park, and a write that cites it for a ticket (`yard unpark`, a placement, a finding's cause) is refused. For a ticket's own work the answer goes through the ticket's question, and counts once confirmed. `yard decision use` by another role is refused with "for <recorder> only; another role needs a confirmed record". It shows in Settings, "Answers recorded for you", with "Not what I said" and "End". Whether a record is for its recorder only is stored when it is written, so records from before this rule keep their meaning, `pending` ones included |
| One for the recorder only still replaces | The latest answer holds for everyone: once such a record is written, an earlier answer on its subject is no longer in force for any role, whichever way the later one goes. The other roles see no approval in force, and ask or wait for a confirmed record. "Not what I said" on the later record puts the earlier one back in force. When the later one is used, expired, or ended in any other way, the earlier one does not come back |
| Said back | The command prints the record. For a life other than `once` the role says the life to the owner in the same session when it records, so a wrong one is corrected there. A standing rule in every role's charter |
| The role that acts | `yardd` posts each `--for` role an `alert` with the id, the question, the words, what it covers and the life: when the record is written, or, for a `pending` one, when it is confirmed. An alert is a post: it starts the role's activation, and a role running as a session gets it at its next `yard wait` |
| No second ask | A role does not ask the owner to confirm an action that a record which holds plainly covers: it acts and names the record's id. A standing rule in every role's charter |
| Plainly covers | The record names the action, its target and any bound, and the role's action is inside all three. An action reached by likeness ("they approved X, and Y is the same kind") is not covered. For a keep-list item the record names that item and is confirmed, or is the acting role's own, for its recorder only. The role still asks, with one question on the record's topic that says what is open, when: its action differs from what the record covers, even by doing less; the target has changed since the answer (a head moved, a host was replaced); two records that hold disagree; or the action cannot be undone and the record does not say so |
| A relay | A statement another role relayed, with no record, is information only, as before |
| What holds | Of the owner's answers on a subject that hold, the latest holds, by when the owner said it. A record that is `pending`, `used`, `expired`, `ended` or `retracted` does not hold: it is in no brief and approves nothing. When a `once` record stops holding, an earlier `standing` one on the subject holds again, unless the `once` record was for its recorder only |
| Expiry | Decided at each read, by the time or the ticket's state; there is no timer. `once_days` counts from when the record was written, not from `--said-at`. A record that stops holding by use, expiry or ending parks nothing: only a retraction parks a ticket again |
| Nothing is edited | A record is never changed. `decision.used` (with the role and `--did`), `decision.ended` and `decision.confirmed` are events appended to it, so each keep-list action is traced to the owner's words |
| Reading | `yard read --decisions` prints, for each record, what was asked, the words, what it covers, the life and the state: `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`. Of a record for its recorder only, every other role gets one line in every form of the read, `--json` included, and in its brief: the id, who recorded it, its ticket or topic, and "for <recorder> only; another role needs a confirmed record", with none of the words. The recorder, the owner's console and admin get it whole. `yard search` leaves it out for another role, and the export of a ticket leaves it out. `yard query` by another role reads its row in `decisions` with that sentence as `text`, and every column but its id, number, kind, ticket, topic and recorder as NULL |
| What the owner sees | Records that are `pending` show as needing the owner: each is one confirm card in Needs you, with "Confirm" and "Not what I said", counted once, and its push says the role needs the owner to confirm an answer and gives the question asked (console-api.md, "Confirm what you said" and Notifications). The console's list of recorded answers (console-api.md (Settings)) shows every record that holds, whatever its age, and the last 30 days of the others. A record that holds has "Not what I said" and "End". "End" is a session write |

The standing rules this section puts in every role's charter, under `## Standing rules`, as one text:

- Read before acting: just before acting on an owner answer, read `yard read --decisions --ticket <id>` or `--topic <post>`.
- Record `--life standing` only when the owner's words state a rule ("always", "from now on", "the rule is"); in doubt, `once`.
- When the life is not `once`, say it back to the owner in the same session when you record it.
- Do not ask the owner again about an action that a record which holds plainly covers: act and name the record's id.
- A record plainly covers an action when it names the action, its target and any bound, and the action is inside all three; for a keep-list item it names that item and is confirmed, or is your own record, for you only.
  Ask instead when the action differs from what it covers, the target has changed, two records that hold disagree, or the action cannot be undone and the record does not say so.

The commands and routes:

- `yard decision record --owner-said` refuses an unknown role in `--for`, and refuses `--title` with `--ticket` or `--topic`.
- `yard decision use` is refused for a life other than `once`, for a role not named when roles are named, for any role but the recorder on a record for its recorder only, and twice by one role.
  `use` and `end` append events and change no row's words.
- Confirming is `POST /api/decisions/{id}/confirm`; confirming twice confirms once.
  "End" is `POST /api/decisions/{id}/end`, which appends `decision.ended` with the owner as actor, and is refused on a record that does not hold.
  A record that neither holds nor is `pending` shows no button.
- `contracts.md` lists `decision.used`, `decision.ended` and `decision.confirmed`.
  `[owner] once_days` is in `contracts.md`'s Config and settings.md's kept list.
- `recorded_answers[]` in `GET /api/system` carries `asked`, `covers`, `life`, `ends_when`, `keep_list`, `state` and `for`.
  The list holds every record that is `pending` or holds, whatever its age, and the last 30 days of the others.
  `recorded_answers[]` in `GET /api/needs-you` carries the same fields for every `pending` record, which Needs you draws as cards.
  A `pending` record counts in what needs the owner.

A life is required, with no default, because most answers are for one decision and the ones that matter most a week later are rules.
`yardd` never ends a `standing` record after a number of days: a rule the owner gave must not lapse silently, and the console lists what holds, with its age.
A record is not voided when its target changes, since `yardd` cannot see most targets; the role that acts checks.

A rule outside yard that tells a session never to act on an approval another session relayed stays as it is: a confirmed record is the owner's own press, not a relay.
Where such a rule names its exceptions, adding yard's records to them is the owner's step.

What this gives up.
A session's record can replace a console answer, a keep-list approval included, and can widen it as well as withdraw it.
A signed answer proves the owner's device made it.
An answer in session proves only that a role's token wrote it, so a role that misreads the owner, or a session that is taken over, can put words in the record as the owner's, for a keep-list item too.
The note for each record that counts at once, the confirm card for a keep-list one another role is to act on, and the retraction are what stand against that; the note and the retraction act after the fact.
A keep-list record for its recorder only has no card: a role that misreads the owner can act on it before the owner sees it in Settings, as it could on the owner's words in its own session.
