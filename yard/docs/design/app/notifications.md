## Notifications

`console-api.md` (Notifications) decides what is sent and when.
The app is one more kind of device under it.

The table is the unencrypted notification.
An encrypted one adds the thread's title and the start of the message (Encrypted notifications, below).

| Item | In the app |
|---|---|
| Words | The role's label (console-api.md, "Display names"), and one of two fixed lines: "Test notification" for "Send a test" (whose role is `yard`), and "needs you" for every other, a thread-less alert to all and a record naming no thread included. Unencrypted, never the thread's title, never an alert's headline. Never the post's text (D-301-1): that rule is for this unencrypted line; an encrypted notification shows the start of the message |
| Opening | A press opens the thread, at the question's card for a question inside it; a press of a record to confirm opens Needs you on its card, with no thread open over or beside it (On the Mac, "A place keeps its thread"). A notification with neither (the test, an alert to all) opens the app at home |
| Buttons | None, encrypted or not: a press opens the thread, or a record's card |
| Badge | The Needs you count, on the icon |
| On the Mac | The same, through the Mac's notification centre, once a Rune pin carries its hooks (The toolkit) |

### Turning them on

- The Notifications sheet has one press, "Turn on notifications" (D-302-1).
  It asks the system for permission.
  The system shows its prompt once, and the app never asks again.
- Once allowed, the app registers for a push address and sends it to `POST /api/push/subscriptions` with `kind` `apns`.
  It does so only after the saved session is back (at launch, and when the address changes), so the write is signed in; an address that came before the console was known is sent once it is, and again whenever the address changes.
  It sends it at each launch that reads permission as allowed, and the console keeps one subscription per address.
  The app remembers every device the console keeps for it, not only the last: when a new address or another console gives a new id, it removes the earlier ones (`DELETE` to the console that holds each), and one it cannot remove stays remembered until the console answers, or, when that console is no longer the one in use, until the app gives up on it (below).
  The sheet then says "Notifications are on for this device".
  When the id the console gave can not be saved, a later launch could not take the device back, so the app removes the device at once and the sheet says notifications could not be turned on because this device could not be remembered.
- The device's label is its name as the system gives it, cut to 40 characters, until the owner sets one: the sheet's "This device's name" field and "Save name" keep it on the device (it is sent under every later subscription, and at once when the console already keeps the device, which relabels it); an empty name goes back to the system's.
  The sheet lists every device the console keeps, and reads the list again once this device is registered or taken back.
- When the system refuses, or permission is later turned off in system settings, the app registers no address.
  The app reads the permission at launch and each time it comes back to the front, so turning notifications on or off in system settings takes effect when the owner returns to the app.
  A read of off removes every device the app registered before (`DELETE /api/push/subscriptions/<id>`).
  The sheet says "Notifications are off in system settings" and has one press, "Open settings".
  It opens the app's page in iOS Settings, or System Settings, Notifications on the Mac.
  The id is kept until the console answers the removal: one that cannot be reached, wants a sign-in or refuses leaves it for the next launch; a console that no longer has the device (`not_found`) clears it.
- A console no longer in use may be gone for good, so the app forgets its device 7 days after the first try to remove it that failed, trying at each launch until then, whether or not the system gives an address or the console in use takes a subscription (t-1504).
  For a device remembered before the app counted the days, they start at its first failed try after that.
  A device of the console in use is never given up on.
- A press on a notification opens its thread, named by the notification's `thread` field or its id `thread-<n>`, whether the app is running, in the background or closed.
  `rune-notify` keeps only string values of a notification's user info, so the push service sends `thread` and `device` as strings (`yard/src/push/apns.rs`).
  A question inside a thread also carries its post's id as `question`, a string, and a press opens the thread with that card in sight.
  A record to confirm also carries the record's name as `confirm`, and a press of it opens Needs you instead, scrolled to that card once the read draws it; a record no longer waiting has no card, so Needs you just opens.
  On the Mac a press brings the app to the front first.
- A thread's id and a record's name mean something only to the console that sent them.
  `device` is the id of the registration the notification was sent to: the press opens the thread or the card when it is an id the app keeps for the console in use, and Home when it is another.
  Each console counts its own ids, so when a remembered device of another console has that id too, the press opens Home (D-1504-1).
  `origin` plays no part: only a keyed device has it.
  A notification with no `device`, sent before `yardd` named it, opens Home while a device of another console is still remembered.
  The app draws nothing about any of this.
- The badge follows the Needs you count while the app runs.
  With the app closed, it is the notification's own count.
- Permission and the press go through `rune-notify` on both platforms, and the badge on the iPhone.
  The Mac's badge is its Dock count through Rune's taskbar (`rune::taskbar::set_app_badge`), since `rune-notify`'s badge does nothing off iOS.
  The address comes from Rune's hook on both platforms, and the pin carries the Mac's hook since t-943 (The toolkit, above).
  The one switch is `MAC_HOOKS` in `platform/notify.rs`, `true` for such a pin.
  A subscription's answer counts only while the permission is on and the console and address are the ones it was sent for; a late one takes back its own device and touches no other.

### Encrypted notifications

- They need a notification service extension, one per platform, both built in Rust from the same source (t-1123 for the iPhone, t-1152 for the Mac): `src/bin/notify.rs` is a second binary, `yard-notify`, that links none of Rune.
  Its `main` registers the principal class `YardNotificationService`, a subclass of `UNNotificationServiceExtension`, with the Objective-C runtime and hands over to Foundation's `NSExtensionMain`, so no Swift fallback is needed.
  `install.py` puts it in the bundle as `YardNotify.appex` and signs it before the app: on the iPhone at `PlugIns/YardNotify.appex`, on the Mac at `Contents/PlugIns/YardNotify.appex`, laid out as a Mac bundle (`Contents/MacOS/yard-notify`, `Contents/embedded.provisionprofile`).
- On the Mac the extension runs in the App Sandbox (`com.apple.security.app-sandbox`), which the system requires of every Mac extension; the app stays outside it.
- The app makes the key pair once, at its first subscribe, and keeps the private half in the Keychain, readable after the first unlock and on this device only, in the access group the app and the extension both list (`keychain-access-groups`, `<team>.<bundle_id>`).
  On the Mac it is the data protection Keychain, the iPhone's kind, since only there do the app and its sandboxed extension share an access group.
  Each subscribe sends the public half as `key` (`push_key.rs`), on both platforms.
  A key the Keychain cannot read or keep sends no `key`, so the console clears it and the device gets the role-only notification.
- The extension opens `ct` with the kept key and shows the role's name as the title, `subtitle` as the subtitle and `text`, the start of the message, as the body (the message, below).
  From a `yardd` that sends no `text`, and for the test, the body is `title`; with an empty `text` it leaves the line as it came, under the `subtitle`.
  With a `card_id` it adds `card_id` to the notification's user info, and with an `origin` it adds `origin`; the app reads neither today.
  With no `ct` or `enc`, no key, or a decryption that fails, it leaves the notification unchanged, so the role-only line shows (D-1152-1).
  The rule is the same on the Mac and the iPhone.
  The payload and this fallback are the same on the Mac and the iPhone.
- An app installed with no extension (no `notify_profile` for its platform) still sends its key, so `yardd` seals the title and the message, but nothing opens it: the system shows the visible alert, the role-only line.
- `yardd` encrypts the thread's title and the start of the message to a key the device registered, and the extension shows them.
  Where it cannot, the role-only line shows.
  Whether they show on a locked screen is the device's own "Show Previews" setting; yard adds none.
- A failed read or write posts one notification of the app's own, with the line the Buttons row names, and no buttons.
  Nothing in the app changes: the card shows its real state when the owner opens it.

How `yardd` encrypts (D-311-1, t-1122):

- The app makes a P-256 key pair on the device and sends its public half as `key` with its subscription (`POST /api/push/subscriptions`, Server): the raw uncompressed point in X9.63 form (65 bytes, `04` then X then Y) in standard base64 with padding.
  A `key` that does not decode to such a point is refused 400 `key`.
  The key is stored with the subscription; a subscription sent again replaces it, and one sent with no `key` clears it.
  The Mac and the iPhone both send one.
- The encryption is HPKE (RFC 9180) in base mode with DHKEM(P-256, HKDF-SHA256), HKDF-SHA256 and AES-128-GCM, the info string `yard notification v1` and no associated data, by an existing Rust implementation (the `hpke` crate), never one written here.
- The plaintext is JSON: `{"title", "card_id", "origin", "subtitle", "text"}`.
  `title` is what the console's notification shows as its body, and what an app from before `text` shows: the thread's title cut at 120 bytes (for a standing topic its role's label, for a post in a thread inside one that thread's headline, with `card_id` that thread, never the standing topic's root note, t-1257), "Needs you to confirm an answer: <the question asked>" for a record to confirm (console-api.md, Notifications), "Test notification" for the test; `card_id` is the thread's id as a string, or null with no thread; `origin` is the console's `[console] origin` as an origin (lower case, no default port), or null while that is unset.
  `text` and `subtitle` are below; the test has neither.
- The payload to a keyed device adds `"mutable-content": 1` in `aps`, so the extension runs, and `ct` (the ciphertext) and `enc` (the encapsulated key), both in standard base64, beside `thread`, `question`, `device` and `confirm`.
  Every payload, to a keyed device or not, has `device`, the subscription's id as a string, in the clear, so the app reads it with no extension (t-1504).
  No notification has a category.
  The visible alert stays the role-only line (Words), which the device shows when the extension does not run.
- A device with no key, or one whose encryption fails, gets today's role-only payload with no `mutable-content`, `ct`, `enc` or category.

The message (`text`, t-1505, D-1505-1).
`yardd` makes it (`yard/src/push/text.rs`), so the app only draws it, and it goes only in the sealed part:

- It is the post's text as plain words: no Markdown marks, link targets, code blocks or tables, and line breaks as spaces; HTML stays as written, since a post names a type such as `Vec<String>`, save a comment.
  It is cut at 400 bytes on a word, ending "…".
  `yardd` cuts it further where the payload would pass Apple's 4096 bytes; where it would pass them with no text left, as with a very long `origin`, the role-only payload goes, with no `ct` or `enc`.
- A post's page follows its words as its plain form, line breaks as spaces, inside the same 400 bytes; with no words the plain form stands alone.
- For a question it is what is asked; for a record to confirm, the question the record asks; for a card (a post `yardd` wrote by the card rule), its first line.
- With no words it names what the post holds: its files (one by its name; several "<first name> and <n> more"; an image sent without a name "Picture", and several such "<n> pictures": the upload says it had none (console-api.md, `POST /api/files`), whatever name the client made for it, so an image the owner named `image.png` shows its name), else "Code" or "Table", whichever comes first.
  A post with files and words shows the words only.
  With nothing left, such as only a rule line, it is empty.
- `subtitle` is the thread's title as plain words, cut at 120 bytes.
  It is left out when it equals the role's name or the start of the body shown (`text`, or with an empty `text` the line as it came), compared without case and outer spaces (a title cut with "…" is compared without it), so no line repeats another.
  A message in a thread inside a Direct conversation has that thread's title as its subtitle.

`yardd` sends to Apple's push service with a key the owner places in its key directory: `[console] apns_key_file`, `apns_key_id`, `apns_team_id` and `apns_topic`, kept settings with no default.
Apple's two push hosts join `[console] push_hosts`.

A device registered at development signing has an address only Apple's sandbox push host accepts, so a subscription records its `environment` and `yardd` picks the host by it.

The key is a credential.
`yardd` does not load a key file that its group or others can read, and says so on System (a root-owned credential directly in `$CREDENTIALS_DIRECTORY` with no access for others and no group write is the exception, identities.md section 5, t-1422); the key and the tokens signed with it appear in no log, read or event; a signed token is renewed between 20 and 60 minutes after it was made (40).

While any of the four is unset, or the key file is refused, nothing is sent to an app device.
The Notifications sheet reads "Push to the app is off: set <names> in [console]", naming each unset setting, in place of the app's device list, or the line System shows for a refused key file (`GET /api/push`, `app_off`).
The key's path, its contents and any token never show.

A device that holds both the installed page and the app would be sent each notification twice, and `yardd` cannot tell that two subscriptions are one device.
When notifications are turned on in the app, its sheet lists the devices and says to remove the page's entry for this one.
