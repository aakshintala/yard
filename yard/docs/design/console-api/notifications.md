## Notifications

The installed page's notifications are gone (t-1129): `sw.js` and the manifest are deleted, and `POST /api/push/subscriptions` takes only the app's `apns` form (app.md, Notifications); the Web Push form is refused 400 `kind`.
What is sent, and to which device, stands for the app.
The key pair and `yard push rotate` stay: an app device is stored under the key's fingerprint and the console's origin, so a new pair or origin ends app devices too, and the sender still serves a Web Push row stored before.
The Web Push lines below record what was built.

The console is installed on the owner's phone from the browser, and an installed web page can receive push notifications.
What decides what is sent, and to which device, is in `yardd` and serves a later app unchanged.

### What is sent

| Sent | Not sent |
|---|---|
| A thread enters Needs you (a question to the owner, a record to confirm), or a post tags the owner | A post that adds nothing to Needs you |
| | Anything in a thread the owner has unsubscribed from |
| A post of kind `alert` to the owner or to all | An `event` line |
| | A post the owner wrote |
| A stand-up's summary, and a post for the owner in a stand-up (Stand-ups) | A turn message, a stand-up's reports and the roles' discussion |

Each of the two kinds has a switch in the console, under Settings, "Notifications".
Both start on.
A third, "Every reply in my threads", starts off.

| Item | Rule |
|---|---|
| Words | The title is the role's label (Display names), as when it is sent. The body is the thread's title, cut at 120 bytes: a standing topic's is its role's label, and a post in a thread inside one is sent with that thread's headline and id, the owner reached through the standing topic's subscription; the standing topic's root note is never the body (t-1257). A record to confirm is sent as "Needs you to confirm an answer: <the question asked>", on one line and cut the same way (with no question asked, the words before the colon), whether or not it names a thread. In what the push service can read, the post's text, a card's fields and the owner's words are never in a notification, the question a record asks being the one exception: a lock screen is read by whoever holds the phone. The app is also sealed the start of the message, which its extension shows under the role and the thread's title; the device's "Show Previews" setting decides whether a locked screen shows it (app.md, Encrypted notifications) |
| Opening | A press opens the thread; a press of a record to confirm opens Needs you on its card (app.md, Notifications). A notification has no buttons |
| One per thread | A newer notification for a thread replaces the older one on the device. At most one is sent per thread in 60 seconds |
| Console in view | A device whose installed console has been in view in the last 15 seconds is sent nothing: the page already shows it. Only that device is skipped; a tab open on a laptop does not silence the phone |
| Count on the icon | The installed console sets its icon's badge to the Needs you count (`nav.needs_you`), and clears it at zero |
| After the fact | A notification is not taken back when the owner answers on another device |
| Quiet times | None of yard's own. The phone's focus and schedule settings do this already |
| The payload | The role, the title and the thread's id, and nothing else. The id is an identifier, not content: it is the notification's tag, so a newer one for a thread replaces the older, and its link, so a press opens the thread. An alert to all, which is in no thread, is sent with its headline and no id. So is a record to confirm that names no thread. The app is also given a record's name, and a keyed app device is sealed the thread's title and the start of the message (app.md, Server) |
| A test | "Send a test" sends one notification to every listed device and skips every rule: the switches, subscription, the 60-second rule and the in-view rule. Its role is `yard`, its title "Test notification", and it has no thread id |

### How

- The console has a service worker and a web app manifest.
  Notifications are offered only in the installed console; in a browser tab the sheet says to add Yard to the Home Screen first.
- "Turn on" is a press, since a device grants permission only to one.
  It asks the device for permission and registers a push subscription, which the console sends to `yardd` with a label for the device.
  "Turn off" removes it.
  A device is listed in the sheet with its label and when it was last sent to, and any can be removed.
  "Send a test" sends one.
- `yardd` sends by Web Push: an HTTPS request to the subscription's endpoint with the payload encrypted to that device's key, so the push service that carries it cannot read it.
  No outside notification service carries the thread titles.
  It signs requests with a key pair it creates on first use.
  The private half is a file of mode 0600 in `yardd`'s key directory, beside its other keys and not in the database, so a copy of the store for a backup or a move carries no secret of this kind.
  It is never printed, exported or sent, and appears in no read, log, event or store row.
  A store moved to another host without the file gets a new pair there, and each device subscribes again.
- `yard push rotate` (admin) makes a new pair and removes every subscription; each device turns notifications on again.
  It is the answer to a leaked key.
- Sends run on a task of their own with a 10-second limit on each request.
  A push service that is slow or never answers delays no pass, no post and no read.
- An endpoint is accepted only when it is `https` on port 443 and its host equals, exactly and not by suffix, one in `[console] push_hosts`, default `web.push.apple.com`, `fcm.googleapis.com` and `updates.push.services.mozilla.com`.
  A send follows no redirect.
  `yardd` therefore calls no address a page hands it.
- Each send sets `Urgency` `normal` and `TTL` four hours.
  A 429 is retried after the time its `Retry-After` gives.
  A 404 or 410 is "gone".
- The encryption and the request signing use an existing implementation of the two standards (RFC 8291 and RFC 8292), not one written here.
- Every push that reaches a device shows a notification.
  A browser withdraws a subscription whose pushes are handled silently, so everything that holds a notification back happens in `yardd` and the service worker never drops one.
- A subscription belongs to the console's origin and to the key pair it was made with.
  A change to the console's host name or port, or a new key pair, ends every subscription, and each device turns notifications on again.
  System shows the public key's fingerprint and when the pair was made, so a change is seen.
- The push service is told a contact for the sender.
  It is `[console] push_contact`, a kept setting with no default, holding a `mailto:` address or an `https` URL, which need not be personal.
  It goes to Apple, Google and Mozilla, so setting it is the owner's step: no role fills it in.
  Notifications cannot be turned on until it is set, and the console's own host name is never sent in its place.
- Notification progress and each device's owed delivery are kept together in the store before sending.
  A new sender resumes that progress, including posts written while it was down.
  The first start after this ships begins at the newest post, without replaying existing posts or pending confirmations.
  Retries keep their failure count and next attempt's wall-clock time across restarts; a removed device's obligations are dropped.
- Recovered deliveries are sent only while their post is under one hour old and unread.
  Older or read posts are dropped, as are confirmations no longer pending.
  This also bounds retries while the sender stays up, so an update does not cause a burst of stale alerts.
- Delivery is at least once: if a provider accepts a send but its answer or the local acknowledgement is lost, the notification may arrive twice.
  The thread id is the Web Push `Topic` and Apple's `apns-collapse-id`, so a provider that still holds the earlier notification replaces it rather than adding another.
- First key creation writes and syncs a temporary file, then renames it into place under a lock shared with rotation, never over an existing key.
  An empty key file from an interrupted older creation is replaced.
  Any other unreadable or invalid key is reported, not replaced; a valid key is kept unchanged.
- A push service's "gone" answer removes the subscription.
  Another failure is retried three times over five minutes.
  System shows a trouble line while a device's sends are failing.

### The sheet

"Notifications", in Settings.
In the console added to the Home Screen: a label field and "Turn on", or "Turn off" for the device this browser turned on; in a browser tab, how to add Yard to the Home Screen in its place.
Then where the contact goes (to Apple, Google and Mozilla, whose services carry the notifications), the three switches, each device with Remove, and "Send a test".

The service worker (`/sw.js`) shows a notification for every push: the role's name as its title, the thread's title as its body, the thread's id as its tag, and a press opens `#needs/topic/<id>`; a push it cannot read shows "Something new in Yard" and opens Recent.

### GET /api/push

The notification sheet and System's notifications card.
Fixture: `fixtures/push.json`.
It wants a reader, as every read (Passkey, Every read wants a reader); the private half of the key is never in it.

| Field | Type | Meaning | Source |
|---|---|---|---|
| `public_key` | string | The public half of the key pair, uncompressed and base64url: the console's `applicationServerKey` | the key file |
| `key_fingerprint` | string | The SHA-256 of the raw public key: its first 16 hex digits in four groups of 4, separated by spaces (`3f9a 0c41 d27e 88b5`), as `yardd` and `yard push rotate` print it. System shows it, so a new pair is seen | the key file |
| `key_made_at` | string | When the pair was made, RFC 3339 in UTC (`2026-12-11T14:20:05Z`) | the key file's time |
| `contact` | boolean | Whether `[console] push_contact` is set: the contact a Web Push send carries. No write is refused for it since the Web Push form went (t-1129) | config |
| `settings.needs_you`, `settings.alerts`, `settings.replies` | boolean | The three switches | `push_switches` |
| `app_off` | string or null | Why nothing goes to the Yard app (app.md, Notifications): "Push to the app is off: set <names> in [console]", naming each unset `apns_key_file`, `apns_key_id`, `apns_team_id` and `apns_topic`, or why the key file was refused. Null while push to the app is set up. Never the key's path or contents | config, the key file's mode |
| `app_key_refused` | boolean | `app_off` is the key file refused, which System shows too | as above |
| `devices[].id` | integer | The device; `DELETE /api/push/subscriptions/{id}` removes it, and a console it belongs to sends it in `X-Yard-Visible` | `push_subscriptions` |
| `devices[].kind` | string | `web` for an installed console, `apns` for the Yard app | `push_subscriptions` |
| `devices[].label` | string | The name the owner gave it when turning notifications on: 1 to 40 characters, filled in from the browser (`iPhone, Safari`, or `This device`) | as above |
| `devices[].added_at` | ms | When it was subscribed | as above |
| `devices[].last_sent_at` | ms or null | When a notification last reached its push service; null before the first | as above |
| `devices[].failing` | boolean | Its sends are failing and being retried | as above |

### Contract

| Where | Rule |
|---|---|
| Writes | `POST /api/push/subscriptions`, `{"kind": "apns", "token", "environment", "label", "key"}` (app.md, Server): the write binds the registration to the session's passkey, read in its transaction; re-registering the same token transfers it to that passkey (D-2602-3). Any other form or kind is 400 `kind`; the Web Push form, `{"endpoint", "keys", "label"}`, is no longer taken (t-1129). `key` is optional, the device's P-256 public key as a raw X9.63 point in standard base64, to which `yardd` encrypts the thread's title, card id, the console's origin and the start of the message (app.md, Encrypted notifications); a malformed one is 400 `key`. `DELETE /api/push/subscriptions/{id}`. `POST /api/push/test`. `POST /api/push/settings`, `{"needs_you", "alerts", "replies"}`; a `permission` field from an older client is ignored (D-1184-1) |
| Requests | A client may send `X-Yard-Visible: <subscription id>` on a poll while it is in view; the deleted page did, and no client sends it now |
| Config | `[console] push_hosts`, `[console] push_contact`: kept settings |
| Store | `push_subscriptions` and the three switches (the old `permission` column is dropped by t-1185). A nullable `credential` references the registering passkey; NULL means a legacy registration of unknown passkey. Revoking a live passkey removes its registrations and every NULL registration, each with `push.removed`, in the revocation transaction; revoking a non-live passkey removes none (D-2602-3). Other passkeys' registrations stay. The key pair is a file, not a row |
| `yard push` | `rotate` |
| Events | `push.subscribed`, `push.removed`, `push.failed` (device, status) |
| `system` | `trouble[].kind` includes `push` |
