# The Yard app: Mac and iPhone

`console-api.md` is the console's contract and stands. This page adds a second client of it: a native app for the Mac and the iPhone, in one Rust codebase. The page in the browser stays, as the place a layout is tried first and as the fallback.

This replaces two lines of `console-cards.md`: that the app waits until the screens are settled, and that its toolkit is not chosen.

## Decisions

| Decision | Rejected, and why |
|---|---|
| One codebase for both platforms, on the Rune toolkit (`anomalyco/rune`) | SwiftUI: every build and check needs a Mac, and an agent cannot drive it to check its own work. Two front ends, one per platform: each screen is built and kept twice |
| The platform code is Rust too. A Swift shell around the app is the fallback for a platform call that cannot be reached from Rust | A Swift shell from the start: a second language and an Xcode project to keep in step with a toolkit that changes daily. A prototype reached the push address, the badge and the passkey call from Rust alone |
| The whole app is ticketed now, the conversation core first. The owner starts using it at the point marked in the ticket list | Building everything before any use: weeks on screens opened rarely, with no use to steer them |
| Installed directly from the Mac, signed for development. No store, no TestFlight | TestFlight: an upload for each build, and a store-signed build cannot use a passkey for a console that only the tailnet reaches (Sign-in) |
| Signs in with the console's passkey | A pairing scheme with a key per device: more to build, and needed only if the app is ever handed to someone through a store |
| A native notification names the role and nothing else, and has no buttons | The thread's title in it: the push service reads what a native notification says. Encrypting it is a later ticket (19), and brings the title and the buttons |
| App tickets are normal priority and never queue ahead of other work | |

The Mac is the owner's main device: several threads in view, the keyboard, long replies. The iPhone is for what needs the owner, short replies and notifications. Both are built from the same parts, and each ticket covers both unless it says otherwise.

## What is fixed and what is not

The app draws what the page draws, by `console-api.md` and its amendments. A screen's layout is decided on the page and in that document; this one never restates it. Where the app cannot do what the page does, the ticket says so and the difference is recorded here.

A change to what a screen shows is made in `console-api.md` and reaches both clients. The app adds no endpoint of its own except the three under Server.

Nothing the app draws sits under the window's own controls. On the Mac every screen starts below the band at the top of the window that holds its close, minimise and zoom buttons (the larger of the safe area's top and the room Rune reports for the controls, `Cx::chrome_insets` and `Cx::titlebar_inset`); the band is empty and drags the window. The one exception is the full-size image screen, which covers the whole window with the window's controls over the image, as an image viewer does; its own controls sit clear of the controls' area (D-430-1). On the iPhone the safe area alone decides.

## The toolkit

Rune has no release. The app pins one commit of its `dev` branch, with the patch entries Rune's README lists at the same commit. A bump of the pin is its own pull request. It carries the changes the bump forces, such as a call Rune renamed, and no other change to the app.

What Rune gives: windows, drawing, layout, text entry through the system keyboard, Markdown with code highlighting, a virtualised list, a split view and sidebar, a stack of screens with the back swipe from the screen's edge on iPhone (`NavigationStack`, from the pin of ticket 26 on), menus, dialogs, notifications with their permission, presses and the icon's badge (`rune-notify`; on iPhone from the pin of ticket 26 on), the push address on iPhone (`App::on_remote_notification_token`, from the same pin), Keychain storage, incoming links, and a way to render a screen with no window and to replay input in a real one. From the pin of ticket 28 on it also gives a bottom sheet and swipe actions on a row (`Sheet`, `SwipeRow`), kit components that follow the device's text size (`Kit::with_text_scale`, fed by the system's setting on iPhone and the Mac), a picker for the photo library (`Tx::pick_photos`), and a count on the Dock icon that stays after the last window closes (`rune::taskbar::set_app_badge`). Dates and times in the device's zone were already Rune's (`rune_core::time::LocalTime`).

What it does not, and the app builds:

| Gap | Where it is built |
|---|---|
| The push address on the Mac | `platform`, ticket 9 |
| Passkeys | `platform`, ticket 3 |
| An HTTP client, and pictures loaded from the console (Rune's `ImageCache::url` fetches only on the web; the app fetches the bytes and calls `ImageCache::load`) | ticket 1, ticket 13 |
| Pull to refresh on iPhone | ticket 4 |
| A conversation view that stays at the newest post | ticket 6 |

A gap Rune should own is raised with Rune as an issue; Rune takes no pull requests. An issue is public and goes out under the owner's name, so its text is shown to the owner first. The app never waits on one. When Rune ships what an issue asked for, the app takes Rune's and removes its own: the stack of screens was the first, built in ticket 24 before Rune had one and replaced in ticket 4. Rejected: keeping the app's own stack beside Rune's, which leaves two back gestures to keep in step and a second stack no other Rune app tests.

The pin moves forward every week, and at once when a Rune issue the app raised is closed as shipped. Design files each move as a small ticket, run with ticket 18's script, that changes nothing but the pin and what the move breaks. Rune merges a few hundred commits a day, so a pin left for a month means one move across thousands of commits, where a broken screen is hard to trace to its cause. Rejected: a move every day, which costs a Mac build a day mostly to learn nothing; and moving only when a feature is needed, which is how the pin fell 1,671 commits behind by 2026-12-12 while three of its gaps had shipped.

On iPhone the app takes its push address through Rune's hook and changes nothing of Rune's. Rune has no such hook on the Mac, and the Mac delivers the address only to the application's delegate, which is Rune's: there the app adds the two methods to that class, the one place it changes Rune from outside. It breaks if Rune renames the class or implements either method. On the Mac the app checks for both at start and says so in its log and on its Notifications sheet, and the bump of a pin runs the check. The check is `yard-app --start-check`, which ticket 9 adds and which exits 0 when Rune's delegate can take both methods and 1 when it cannot; `app/bump-rune.py` runs it once any file under `app/src/` names the flag, and only after a host build of that bump passed. A bump is complete only when run on a Mac, since the two iPhone builds and this check need one; elsewhere the script exits 3. Rejected: keeping the app's own methods on iPhone beside Rune's hook, which Rune's delegate now implements itself.

## Where the code lives

- `app/` at the root of the repository, a Cargo workspace of its own, so building `yardd` never builds Rune.
- `app/src/platform/` holds every call to an Apple API. The rest of the app is plain Rust and builds on Linux and on the Mac, so an app ticket runs on any lane host.
- The app speaks JSON to `yardd` and shares no crate with it. The contract is the document.
- Nothing that names a person, a team, a device or a host is committed. The console's address is typed at first launch. Signing settings are a file outside the repository (Install).

## How it is checked

- Every screen has a test that renders it with no window from the console's fixtures and compares the result. A test that presses, types or scrolls replays that input with no window too. These run on any lane host, Mac or Linux, and in CI, and they are the whole of what a lane must pass.
- No done-when line needs a real window from a lane: a lane's shell may have no screen to open one on. A real window is looked at in an owner step, or by a role in its own session.
- The repository's check command covers `app/` as well as `yard/`, so a lane's gate compiles and tests the app. The CI job for `app/` runs on every pull request, ends early when nothing under `app/` changed, and is a required check.
- Nothing can press a control on an iPhone or in its simulator from a script. Each ticket that needs a hand on the phone names an owner step, and parks for it.

## Sign-in

The app signs in with the passkey the console already holds. Reads need no sign-in, as on the page.

- The app asks `POST /auth/login/options`, has the device produce the assertion, and posts it as the page does. A signed write uses `POST /auth/challenge` the same way.
- `yardd` answers a sign-in from the app with a session token. The app keeps it in the Keychain and sends it as `Authorization: Bearer`. A request that carries one is not held to the `Origin` rule, which exists for browsers; every other rule on a write stands.
- A device lets an app use a passkey for a site only when the site names the app. `yardd` serves `/.well-known/apple-app-site-association`, listing the identifiers in `[console] app_ids`, a kept setting with no default.
- That file is normally fetched through the platform maker's servers, which cannot reach a console on a tailnet. The app's entitlement names the console's host with `?mode=developer`, which makes the device fetch it directly. Apple's documentation: "only apps that you sign with a development profile can use developer mode, and users must opt-in on any device they use." This is why the app is installed signed for development.
- The device must be on the tailnet to fetch that file and to sign in. A notification still arrives off it, since the push service is not on the tailnet.
- Both capabilities the app needs, push and associated domains, need a paid Apple developer membership; a free team has neither.
- Every write the app sends carries `Origin` set to the console's origin (the address the app was given), and the two sign-in requests carry no token, so they are held to the `Origin` rule: without it, a write with no session is answered 403 before `yardd` can say `sign_in`, and the sheet would never open. A write that carries a live session's token is not held to the rule. The app drops the token it holds for the console before signing in, since a token that is no longer a live session is refused on every request.
- A token is bound to the origin it was given by: the app sends it only on requests to that origin, so a console's token is never sent to another, whatever order a restore and an address change come in.
- The token is kept in the Keychain, which holds one credential per service, so each console has a service of its own, `dev.yard.app.session:<origin>`, with the origin as its account. Signing in to a second console leaves the first's token where it was. At launch, and when the address changes, the app sends the token kept for that origin, and none when there is none. If the Keychain refuses the token, sign-in has not worked: the sheet stays and says so, and the app holds no token that the Keychain does not.
- A write is sent through the sheet only on 401 `sign_in`. A 401 `assertion_required` or `challenge_required` is the console's refusal of that write, and shows as "Not sent: <the console's words>"; signing in again would not answer it.

### What each device does

Written from Apple's documentation (D-296-1), then rewritten from the owner's sign-in on each device on 2026-12-11, run against `main` at 73433a72 (t-522).

- iPhone: developer mode for associated domains works for an app signed with a development profile, once switched on under Settings, Developer, Associated Domains Development. Seen on an iPhone: the app installed with `install.py iphone` signed in with its passkey, and `yardd` accepted the assertion.
- Mac: developer mode works the same way, and is switched on with `sudo swcutil developer-mode -e true`. That needs an administrator, so it is the owner's own act. Seen on a Mac: with developer mode switched on, the app installed with `install.py mac` signed in with its passkey, and `yardd` accepted the assertion.
- Port: the entry names a host and no port, so the console is served on port 443 of its host (`tailscale serve`); the install script refuses a `console_host` with a port. Seen on an iPhone and a Mac: both signed in against that entry.
- Origin in the assertion: the device writes `https://<rp_id>`, the console's origin on port 443, into the assertion's client data, which is what `yardd` checks. Seen on an iPhone and a Mac: `yardd` logged `(its origin: "https://<rp_id>")` for each, the bare `rp_id` with no port (the next bullet).
- The origin in the app's assertion is `https://<rp_id>`, with no port: Apple's platform ties the app to the domain, not to a page, so it never writes `[console] origin`'s port. Seen on a device on 2026-12-11: the app's sign-in on an iPhone was accepted, and `yardd` logged `console passkey: assertion accepted (its origin: "https://<rp_id>")`, the bare `rp_id`. (An earlier run on an iPhone was refused as not `[console] origin`; the log line did not then name the origin.) `yardd` logs the origin of every assertion it checks, accepted or refused, as `(its origin: ...)`. `yardd` allows `https://<rp_id>` only when finishing a sign-in that asks for a token (`"token": true`), and only while `[console] app_ids` is set. A cookie sign-in, registration and the step-up check stay held to `[console] origin` alone, and the sign-in's begin request stays under the `Origin` rule, so a page at `https://<rp_id>` gets no challenge to sign (D-2608, option b).

The owner signed in once on each device; on the Mac, the owner first ran `sudo swcutil developer-mode -e true`. Had the Mac not signed in, the iPhone's part would have merged alone and the Mac's sheet would read "Sign-in on this Mac is not ready yet. Use the console in a browser to write.", with one button, "Close". The Mac signed in, so its sheet is the same as the iPhone's.

### The sign-in sheet

- It opens when a write is answered 401 `sign_in`. Title "Sign in to Yard", the line "Use your passkey to continue.", and the buttons "Sign in" and "Cancel".
- "Sign in" asks `POST /auth/login/options` and then the device: the sign-in route above, which `console-api.md` (Sign in) gives. D-296-1 named `POST /auth/challenge` here; that is the signed write's route (Each signed write) and answers 401 `sign_in` to a request with no live session (`console-api.md`), so it cannot start one.
- The owner cancels the device's prompt: the sheet stays, with "Sign-in was cancelled."
- 409: "No passkey is registered for Yard. Register one in the console first.", and "Sign in" is not offered.
- 503: "Yard cannot sign you in right now. Try again in a moment."
- No answer: "Cannot reach Yard. Check that this device is on the tailnet."
- Success: the sheet closes and the write that was refused is sent once more, by itself, once. If that is also refused, nothing is sent again and "Not sent: sign in to Yard first" shows.
- "Cancel": the sheet closes, the draft is kept, and "Not sent: sign in to Yard first" shows. That line shows in no other case. A sign-in still waiting on the device's prompt when the owner cancels is ended with the sheet: its answer, when it comes, changes nothing, and a sheet opened since is not closed by it.
- Each failure line is announced to VoiceOver when it appears. The sheet's buttons are reached by the keyboard on the Mac.

Rejected: opening the console's sign-in page inside the app. A passkey prompt in an embedded page is the same check, with a web view added.

## Install

- A script builds the app, signs it and installs it: on the Mac into Applications, on the iPhone over the cable or the network. It reads one settings file outside the repository, `~/.config/yard/app/signing.toml` unless a flag or the environment names another: `team`, `bundle_id` and `console_host`, a `profile` path under `[mac]` and under `[iphone]` (read from the file's directory when not absolute), and optionally `identity` and `[iphone] device`. Before it builds it checks that each profile's identifier and team are the file's, and says which differs.
- Signing uses the owner's certificate and may stop on a Keychain prompt, so running the script is the owner's step until the owner says a role may. No lane signs.
- The script's first act is a preflight: the Rust targets for iOS and the simulator, the toolchain's version, and the settings file. It says what is missing and how to add it.
- The iPhone needs Developer Mode on and, under Developer in Settings, Associated Domains Development; the Mac needs its own developer mode for associated domains. The profile lasts a year. The app reads the profile inside its own bundle and shows the day it ends on its About sheet, and from 14 days before on Home as one line above the Needs you card that cannot be dismissed: "Profile ends in N days", then "Profile ended on" and the day. A build with no profile shows neither. About opens from "About Yard" in the Mac's menu and from the app's version at the foot of Settings (ticket 22). Rejected: the script writing the day into the build, a second source that goes stale; a warning that can be dismissed, for a day after which the app does not start.
- The first install on each device is an owner step: registering the device, the app identifier with push and associated domains, and the profile.

## Notifications

`console-api.md`, Amendment 2026-12-05 (9), decides what is sent and when. The app is one more kind of device under it.

| Item | In the app |
|---|---|
| Words | The role's name, and "needs you" or "wants to run a command". Never the thread's title, the post's text or the command |
| Opening | A press opens the thread |
| Buttons | None. Allow and Deny are pressed on the card, in the app |
| Badge | The Needs you count, on the icon |
| On the Mac | The same, through the Mac's notification centre |

`yardd` sends to Apple's push service with a key the owner places in its key directory: `[console] apns_key_file`, `apns_key_id`, `apns_team_id` and `apns_topic`, kept settings with no default. Apple's two push hosts join `[console] push_hosts`.

A device registered at development signing has an address only Apple's sandbox push host accepts, so a subscription records its `environment` and `yardd` picks the host by it.

The key is a credential. `yardd` does not load a key file that its group or others can read, and says so on System; the key and the tokens signed with it appear in no log, read or event; a signed token is renewed between 20 and 60 minutes after it was made.

A device that holds both the installed page and the app would be sent each notification twice, and `yardd` cannot tell that two subscriptions are one device. When notifications are turned on in the app, its sheet lists the devices and says to remove the page's entry for this one.

## Server

| Where | Change |
|---|---|
| `/auth/login` | A body with `"token": true` is answered with `"token"` and `"expires_at"` (Unix ms) and no cookie: a new session of the cookie's kind, ended by `session_days`, `POST /auth/logout` sent with it, and `yard owner revoke`. `Authorization: Bearer` is accepted wherever the session cookie is: a request with it is authenticated by it alone, the cookie unread; a live session's token is not held to the `Origin` rule, and any other value is 401 even with a good cookie. A role's or a worker's token is no console session, and a console session's token is unknown to `/v1/command` |
| `GET /.well-known/apple-app-site-association` | The `webcredentials` list from `[console] app_ids`, as `application/json` with no redirect; 404 while it is unset. Besides the hosts every path takes, `Host` may be the `rp_id` host bare or on port 443, so the file can be forwarded from port 443 when `origin` names another port (`console-api.md`, #115) |
| `POST /api/push/subscriptions` | Takes `{"kind": "apns", "token", "environment", "label"}` beside the Web Push form; `environment` is `sandbox` or `production` |
| Config | `[console] app_ids`, `apns_key_file`, `apns_key_id`, `apns_team_id`, `apns_topic`: kept settings |

## Tickets

A screen ticket does not wait for the console ticket that builds its reads and writes, or for the screen that leads to it. It is built against fixtures: one file per read, holding the answer `console-api.md` gives for that read, and a write is tested against the request the document gives. Fixtures are what a screen's tests feed it; the screen itself reads through the client from the console, and shows its failed state while the console does not have the read. A screen that opens another whose ticket has not merged opens a stub that names it, and its test checks the route, not the other screen. Where a ticket's line has another screen open its own, such as a ticket id in a post opening the ticket screen, the link is built by whichever of the two tickets merges second, and each ticket builds and tests the links whose other end has merged. Ticket 24 makes room for this, and ticket 25 checks the fixtures against a running `yardd`. So tickets 4, 5, 6, 7, 12, 22 and 23 can be built at once.

Rejected: each screen after the one before it and after its console ticket, as this document first had it. It put ten tickets in one line before the app could be used, for an order the code does not need.

### 1. The app starts

Depends on nothing. Done when:
- [ ] `app/` is its own workspace with Rune pinned to one commit. A CI job builds it and runs its tests on Linux with no window on every pull request, and ends early when nothing under `app/` changed.
- [ ] Install steps, named in the PR for whoever runs the yard: the repository's check command gains `app/`, and the CI job joins the required checks.
- [ ] The typed address: a bare host is read as `https://`, and only the origin is kept. A typed address the field cannot use stays in the field with one line: "Type the console's address" when empty, "The address must start with https" for `http://` or any other scheme, "That is not an address" when no host is left. It is kept once `GET <origin>/api/nav` answers 200 with the nav read within 10 seconds; otherwise the field stays with "Could not reach Yard at <origin>" or "That address did not answer as Yard". When the address passes but cannot be saved, the field stays with "Could not save the address" and the address kept before, if any, is kept. On a later launch home opens at once, and when its read fails it shows "Try again" and "Change address"; a kept address is replaced only by one that passes (tests).
- [ ] The PR reports the cold build time and the size of the build directory, on the Mac and on Linux, and lists the system packages Rune needs on a Linux host. Installing them on a lane host needs an administrator and is an install step; the CI job installs its own.
- [ ] A client reads `GET /api/nav` and one thread from a console address, with tests against the console's fixtures; times draw in the device's zone.
- [ ] The app opens a window on the Mac and in the iPhone simulator showing the address field at first launch and a placeholder Home after it (rendered tests; a note in the PR with a screenshot of each).
- [ ] Run scripts for the Mac and the simulator, and a README of the app's layout and how to check a screen.

### 2. Server: a session for the app

Depends on nothing. Done when:
- [ ] A sign-in that asks for a token gets one; `Authorization: Bearer` works wherever the cookie does, and such a request is not refused for its `Origin` (tests). A request with neither is refused as today.
- [ ] `GET /.well-known/apple-app-site-association` lists `[console] app_ids`, and is 404 while unset (tests).

### 3. Sign-in with the passkey

Depends on 1, 2, 8. Done when:
- [ ] A note in the PR states what the Mac and the iPhone do: whether the developer mode of an associated domain works on each, whether the entry may name a port, and the origin in the assertion. Built only where it matches; if the Mac differs, the ticket stops and says so.
- [ ] Owner step: the owner signs in on each device once.
- [ ] The app signs in, keeps the token in the Keychain, sends it on writes, and shows the sign-in sheet on 401 `sign_in` (tests with a fake authenticator behind `platform`).
- [ ] A signed write asks for a fresh assertion (test).

### 4. Home

Depends on 24 and 26. Done when:
- [ ] Home draws the Needs you card, Roles and Channels, with the bottom bar on iPhone and the same parts as the left column on the Mac, by Amendment (5) (rendered tests at 390 points wide and at 1200). On the Mac the window is two columns with a rail for the open thread, by Amendment 2026-12-06 (10) of `console-api.md`.
- [ ] A row opens its channel, role page or thread; the Mac keeps the list beside the thread.
- [ ] The stack of open screens is Rune's `NavigationStack`, which gives iPhone the back swipe from the edge; ticket 24's own stack is removed, its tests pass unchanged against Rune's, and the stub screen's Back button pops the same stack (tests: back returns to the opener, one step at a time from two deep; a replayed edge swipe pops one screen).
- [ ] A role's mark is drawn; pull to refresh on iPhone; the lists refresh on the page's schedule.

### 5. A channel and a role's page

Depends on 24. Done when:
- [ ] One entry per thread with its reply line, the "needs you" tag and the button for threads with new replies (rendered tests). A done thread is drawn as console ticket 38 gives it.
- [ ] The box at the foot starts a thread in that channel, or with that role on a role's page. It names roles with `@` and a channel with `#`, with no role control and no chips (console-api.md, Amendment 2026-12-07 (17); tests of each row of "Where a new thread goes").

### 6. A thread

Depends on 24. Done when:
- [ ] Posts draw in the one layout, with Markdown, day lines, grouping and ticks; a wide table and a long code line scroll inside the post (rendered tests over the fixtures).
- [ ] The view stays at the newest post while the owner is there, keeps its place while the owner reads back, and loads older posts on reaching the top (tests).
- [ ] The reply box sends; it grows to eight lines; on iPhone it sits above the keyboard; a draft survives leaving the thread.
- A reply that is sent belongs to the thread until it is known to have arrived (D-475-1). It is written to the app's saved state, beside the draft, before the request goes out, so it outlives the screen and the process: a screen of that thread opened again, or after a restart, starts with Send held and reads back, and a double post after a restart is the same fault as one after a reopen (console-api.md, Amendment 2026-12-07 (17)).
- Nothing runs while no screen of the thread is open (D-475-1). A send with no answer only leaves the saved reply in place; the next screen of that thread sees it, holds Send and reads back at once, whether or not an answer ever arrived. An answer that does arrive with no screen open settles the saved reply by thread.
- [ ] The header is one row with the title cut to one line; the whole title and the members are the first block of the thread's scroll, and a role's post is drawn in full in every thread (console-api.md, Amendment 2026-12-07 (16); rendered tests).
- [ ] On the Mac the thread opens in the rail beside the channel and keeps its place while another channel is picked; under 1100 points wide it covers the main column (rendered tests at 1200 and 1000).
- [ ] Owner step: typing, autocorrect and dictation in the reply box on the iPhone and the Mac.

### 7. Cards

Depends on 24. Done when:
- [ ] A question's card, a confirm card and a permission card draw and answer as on the page, each with its answered and expired states (rendered tests; tests of each write).
- [ ] A card of a version the app does not draw shows its text form.

How the app draws them (D-300-1):
- The form card of `console-cards.md` version 1, its six field kinds, buttons, starting values and 24 KB bound, under the options question card of console-api.md Amendment (20). A card above version 1, or with a field kind the app does not know, shows its `card_text` and "This card needs a newer Yard to draw it. Answer it in a reply." A `date` field is a text box that takes `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM` with `time`, until Rune's date picker can be drawn inside a card.
- A question has no expiry. Answered, it folds to one row: a tick, the question, the option chosen and Show. Never answered in a closed thread, it is drawn read-only with "Not answered", as a permission card is.
- The confirm card is one component, drawn on System under "Answers recorded for you"; Needs you opens it there. The thread shows the recorded answer's event as the page does, with no card. A confirm card that is not pending stays drawn, with no buttons and one line for its state: `holds` "Holds", `used` "Confirmed", `retracted` "Not what I said", `expired` "Expired <time>", `ended` "Ended", `replaced` "Replaced by a later answer".
- How the cards write: an answer to a question goes out as a session write, and when the console refuses it as needing a challenge (a `keep_list` question: `challenge_required` or `assertion_required`) the app asks `POST /auth/challenge` for that request's method, path and body, then sends the same body again with `X-Yard-Challenge`, or with `X-Yard-Assertion` when the challenge asks for one. Confirm is always signed that way; "Not what I said" and a permission answer are session writes. The assertion is the device's passkey, the call sign-in uses (3): the app has it sign the challenge and sends the credential as `X-Yard-Assertion`. A card's write answered 401 `sign_in` (a form answer, a permission answer, a Confirm or a "Not what I said") opens the sign-in sheet and, once the owner has signed in, sends the same submission once more, as an option answer and a reply do; a second 401 shows "Not sent". A permission's input is cut at 2,000 bytes with `input_more`: "Show all" reads the rest from `GET /api/permissions/{id}` and, until it has, the card says so. A number or a date is checked against its `min` and `max`, and a date against the calendar, before it is sent. An option answer carries the files attached in the reply box, as a reply does. An answer that gets no reply reads "Not sent" only once the next read shows its card still waiting, and a read that shows it taken clears the note and files it sent from the reply box, keeping what the owner wrote since; an option answer with no reply is kept with the app's settings until a read says, so leaving the thread or the app does not turn its note and files into a reply to send again; a Confirm or "Not what I said" is checked the same way against System, which reads again on Home's schedule while it is open, and a check whose read fails stays uncertain (never "Not sent") until a read lands; a card the read shows answered, expired or closed loses its pick and its error.
- A form card's read (`card`, `card_text`, `card_answer`) and its answer are console-cards.md ticket 1, which this ticket does not build; until it lands the server sends `card` as a boolean and the app draws the post's text.

The first four screens (4 to 7), the install (8), sign-in (3), the pin (26) and ticket 25 come first. The order after that: pictures (13) and files (21) first, then acting on a thread, System and hidden channels, the ticket screen (23), Settings (22), the Mac's own, search (20), the rest of the page and keeping up with Rune. Notifications (9, 10, 14) come after those: a notification only has to prompt the owner to open the app. Reading aloud and text size (16) and encrypted notifications (19) are last.

### 8. Install on the Mac and the iPhone

Depends on 1. Done when:
- [ ] One script builds, signs and installs for each platform from a settings file outside the repository; the repository holds an example of the file with no real value in it (test that the script refuses the example).
- [ ] The About sheet shows the version, the commit and the day the profile ends, read from the bundle; Home shows the line from 14 days before; a build with no profile shows neither (rendered tests). About opens as Install says.
- [ ] Owner step, from a step list in the PR: the paid membership, the device, the identifier with push and associated domains, the profile, Developer Mode and the two associated-domain switches, then the first install.

### 9. Notifications in the app

Depends on 3, 8, 10, 26. Done when:
- [ ] The app asks permission from a press, registers its push address and sends it to the console. Permission, the shown notification, the press and the badge go through `rune-notify` on both platforms; the push address comes from Rune's hook on iPhone and from the two added methods on the Mac, where at start the app checks that Rune's delegate can still take them and says so where it cannot (tests behind `platform`).
- [ ] A notification shows the role's name and one of the two fixed lines; a press opens its thread, with the app running, in the background and closed.
- [ ] The badge follows the Needs you count, with the app open and, from the notification's own count, with it closed. The sheet lists the devices and says to remove the page's entry for this one.
- [ ] Owner step: one notification of each kind on the iPhone and the Mac.

### 10. Server: sending to Apple's push service

Depends on console ticket 36. Done when:
- [ ] `yardd` sends to an `apns` subscription with the key from `[console] apns_key_file`, under every rule of Amendment (9), to the host its `environment` names. The payload holds the role's name, one of the two fixed lines, the thread's id and the Needs you count as the badge, and nothing else (tests against a fake push service).
- [ ] A key file readable by its group or others is not loaded; a token is renewed inside 20 to 60 minutes (tests).
- [ ] Nothing is sent, and the Notifications sheet says why, while a key setting is unset. The key appears in no read, log or event (tests).

### 11. Acting on a thread

Depends on 6 and 28. The swipes are Rune's `SwipeRow`, with its context menu for the long press and the right click, and the sheet is Rune's `Sheet`; the app builds neither. Done when:
- [ ] Swipe left marks a thread Done and right mutes on iPhone, with the 8-second Undo; a long press, and a right click on the Mac, offer both.
- [ ] On iPhone a post has no visible Reply control, and a long press opens Reply and Copy text. On the Mac, Reply shows on a post while the pointer is over it or it has focus, and a right click or the menu key opens Reply and Copy text. Reply quotes the post and the reply carries `reply_to` (tests on both).
- [ ] Selecting text in one post offers Quote: on iPhone just below the selection, on the Mac above it and in the right-click menu. Quote adds the text to the box as a Markdown quote after what is already there, and the reply answers the last post quoted (console-api.md, Amendment 2026-12-07 (17), "Quoting a part of a post"; tests on both).
- [ ] More holds Rename, Move, Summarise, Mute and Done, as a sheet on iPhone and a menu on the Mac (tests of each write). A done thread is drawn in its channel and reopened by a reply, by console ticket 38.

### 12. System and hidden channels

Depends on 24. Done when:
- [ ] The System page as the page draws it after console ticket 46: the sentence, the tiles, Working on, Today, Machines, the queue, and Pause in the head; Hide on a channel, the Hidden channels list and "Show in sidebar" (rendered tests).

### 13. Pictures

Depends on 4. Done when:
- [ ] A role's and the owner's picture load from the console, are kept between launches by their hash, and fall back to the mark (tests).
- [ ] The owner sets and clears their picture from the app.

### 14. Notification settings and devices

Depends on 9. Done when:
- [ ] The Notifications sheet holds the four switches, lists and removes devices, and sends a test (tests).

### 15. The Mac's own

Depends on 7 and 28. The menu bar is Rune's `native_menu`, and the Dock count is `rune::taskbar::set_app_badge`, which stays after the last window closes. Done when:
- [ ] A menu bar with the standard items and a shortcut for each of: new thread, next and previous thread, next thread that needs the owner, reply, done, find in thread. The window remembers its size and place.
- [ ] The app keeps running with its window closed and shows the Needs you count on its Dock icon.

### 16. Reading aloud and text size

Depends on 7 and 28. Text size is Rune's: the app builds its kit with `Kit::with_text_scale` from the system's setting, and the rendered tests use the headless `--text-scale` flag. Done when:
- [ ] Every control has a name and a role in the accessibility tree; a test walks the tree of each screen and fails on an unnamed control.
- [ ] Text follows the device's text size at each step up to the largest, with no clipped control (rendered tests at three sizes).
- [ ] Owner step: one pass with VoiceOver on each device.

### 17. The rest of the page

Depends on 11, 12, 13, 20, 21, 22, 23, 25, and console tickets 32, 39, 41, 43, 46, 47 and 48. Done when:
- [ ] A list in the PR names every screen and control of the page, each marked as in the app or as left out with its reason; whatever is neither is built here.
- [ ] Ticket 25's check lists no fixture as unchecked, and no stub is left but the Notifications sheet's, which ticket 14 replaces; no link between two built screens is missing; a difference or a missing link is fixed here.

### 18. Keeping up with Rune

Depends on 1. Done when:
- [ ] A script bumps the pin, builds for each platform, runs the tests and, once ticket 9 has merged, its start check. It writes what changed in the rendered screens and a summary of what changed in Rune between the two commits, for the bump's pull request; a README says when to run it.

### 19. Encrypted notifications, with the title and buttons

Depends on 9, 10. Done when:
- [ ] A note in the PR states whether a notification extension can be built for the app, in Rust or as the Swift fallback. Built only if it can; otherwise the ticket stops and says so.
- [ ] `yardd` encrypts the thread's title to a key the device registered, and the extension shows it; where it cannot, the role-only line shows.
- [ ] A permission card's notification has "Allow once" and "Deny", each needing the device unlocked, and each writes the answer (tests; an owner step on the iPhone).

### 20. Search

Depends on 6. Done when:
- [ ] Search opens from the Search tab of the bottom bar on iPhone (console-api.md, Amendment 2026-12-09 (23)), and from the left column and Command-K on the Mac, with the three chips of Amendment 2026-12-06 (11) of `console-api.md` (rendered tests at 390 points wide and at 1200).
- [ ] A thread's row and a ticket's row are drawn as ruled; opening a thread goes to the first match, marks the words and steps through matches; on the Mac it opens in the rail (tests).
- [ ] The app asks 200 ms after the last key and drops an older answer (test).

Decided for this ticket (D-317-1):
- A chip's picker is a sheet on iPhone and a menu on the Mac. In lists General, every channel including hidden ones, and every role's page; From lists every role and the owner. Each list has Any first, and choosing Any clears the chip; a chip that is set also has a × beside it that clears it in one press. Every role the nav names is listed, with or without a Direct row. The lists come from the nav the app already reads; no new read.
- A thread opened from search shows a bar pinned above the reply box on both platforms: "2 of 4", Previous, Next and Close. Close removes the bar and the marks, and so does leaving the thread. The count is announced to VoiceOver when it changes, and the three controls are reachable by keyboard on the Mac. Ticket 15's find in thread reuses this bar.
- The next page loads when the list is scrolled to its end, with no marker text. Reaching the last row with VoiceOver or the keyboard loads it too. While it loads, the app's usual loading row shows ("Loading"); nothing shows when there are no more.
- A hit on a thread's title alone stays in the results (D-317-3), since Amendment (11) searches titles. Opening it opens the thread at its default window, the newest posts, and marks the matched words in the title in the thread's header. The find bar reads "Matched the title" with Previous and Next disabled, where a thread with no match at all reads "No matches". "Matched the title" needs the title to hold every word of the search; a title that holds only some of them, with the rest in posts that no one post holds, reads "No matches". A thread whose title and posts both match opens at the first matching post, and the title is marked too. A matching post longer than the fold opens whole when it is opened or stepped to, so its words are drawn and marked.
- The app asks 200 ms after the last key, a space included: a key that leaves the trimmed words as they were still starts the quiet time again while an ask waits for it.
- With a thread open in the rail, Command-K shows the panel. From 1100 points the panel stays beside the rail and Escape, Up, Down and Return are its own while its field has the focus; Escape closes the panel and the thread stays. Under 1100 points the rail covers the main column, so Command-K closes the thread to show the panel.
- A thread opened at a match outside the posts it draws moves its window to start at the match and hold 100 posts. "Newer posts" and "Newest" at its foot read on, so a match early in a long thread never builds every post since.
- The search field takes at most 200 bytes of UTF-8, as console-api.md limits `q` (D-317-8): typing past the limit adds nothing, and a paste is cut at the last whole character within 200 bytes. No length message shows. If the console still refuses `q` for its length (400), the results area reads "Search is limited to 200 bytes", with no Try again.
- On iPhone, Search opens over the place it was opened from, so Back and the edge swipe return to that channel or role's page; from 900 points it takes the main column. A thread's row and a ticket's row are separated by a one-point rule.
- A page that fails to load after the first shows "Could not load more" and "Try again" in place of the loading row; it is not asked for again until Try again is pressed.

### 21. Files on a post

Depends on 5, 6 and 13. Done when:
- [ ] An image on a post draws within the bounds of Amendment 2026-12-06 (12) of `console-api.md`, reserves its space, and opens at full size: a screen pushed on the navigation stack, the image fitted, closed by Back and the back swipe; pinch zooms and a drag pans on iPhone, a trackpad pinch zooms on the Mac (rendered tests of opening and going back on both).
- [ ] Another kind draws as a row; a press opens the viewer's address in the system's browser (test of the address; the opening behind `platform`).
- [ ] The reply box and the new-thread box attach a photo, a file and a pasted image, on iPhone from the photo library and the Files picker and on the Mac by a picker, paste (image data and copied files) and a drop on the window. The iPhone's system paste control in the box takes an image too; a pasted image is named `pasted-<n>.png` (tests of the upload; the pickers behind `platform`).
- [ ] A drop on the Mac goes to the box under the pointer; elsewhere in the window to the open thread's reply box, else the new-thread box, when one is on screen; with neither, nothing is attached and a notice reads "Open a thread or a channel to attach files." for 4 seconds (tests).
- [ ] Attached files belong to the draft: kept on the device with its text and picks through leaving the thread and a restart, and uploaded only on Send, each chip showing progress; the post is written once every upload succeeds, and a failed upload keeps the post unsent with retry on its chip (tests, a draft restored after a day included).

### 22. Settings

Depends on 24. Done when:
- [ ] The Settings screen of console-api.md Amendment (13), reached from the gear on home and, on the Mac, from "Settings…" in the app's menu on Command-comma; each row opens its screen, and Notifications is the sheet of ticket 14, a stub until that ticket merges (rendered tests).
- [ ] An operating setting is set and cleared from the app; the stopping controls ask before they act (tests).
- [ ] The foot holds the app's version beside the server's, and "Change address", which opens the address field of ticket 1. The version opens the About sheet, and the About row leaves the foot of Home on iPhone.

### 23. The ticket screen

Depends on 24. Done when:
- [ ] The ticket screen of console-api.md Amendment (13): the head, what it is for, the journey, the decisions and the two controls, for each fixture (rendered tests).
- [ ] A ticket id in a post, a row of System and a search result each open it; "Pull request" and the issue open in the system's browser.

### 24. Room for screens built at once

Depends on 1. Done when:
- [ ] `ui` holds the list of screens and the choice between them in one file, and each screen in a file of its own; each read has its own file in the client and its own fixture file. A new screen adds one line to each shared file.
- [ ] The stack of open screens is here: a screen that opens another pushes it, and back pops to the one that opened it. Every screen ticket uses it; ticket 4 replaces it with Rune's, which adds the edge swipe (tests: back returns to the opener, one step at a time from two deep).
- [ ] A stub screen takes the name of a screen that is not built and draws that name, "Not built yet" and a Back button, with no button when nothing is under it; the README says where a new screen, read and fixture go.
- [ ] The rendered screens of ticket 1 are unchanged.

### 25. The first screens against the server

Depends on 3, 4, 5, 6, 7, and console tickets 29, 30, 31, 33, 34, 35 and 38 and cards ticket 3. Done when:
- [ ] A test starts `yardd` on a store filled to match the fixtures and compares each fixture with the server's answer to the same read: the same keys and the same values, leaving out the fields one list in the test names as changing from run to run (times and generated ids), which are compared by kind. It fails on a difference, and lists as unchecked a fixture whose read the server does not have yet.
- [ ] The same test sends each write of tickets 4 to 7 through the client and reads the result back.
- [ ] Home, a channel, a thread and a card each draw what the running `yardd` holds: a test changes the store and sees the change on each screen, and no screen reads a fixture outside its tests.
- [ ] Every difference found for Home, a channel, a thread and cards is fixed here, in the app.
- [ ] Owner step: Home, a channel, a thread and a card on the iPhone and the Mac, signed in. **The owner starts using the app here.**

### 26. The pin moves to a Rune with a stack of screens

Depends on 1. Done when:
- [ ] The pin and the patch entries move to a commit of Rune's `dev` that has `NavigationStack` (its issue 4047), the notifications backend for iPhone (4177) and the push-address hook (4046), in a pull request that changes nothing else but what the bump breaks.
- [ ] The app builds for each platform and its tests pass; the pull request says which rendered screens changed and why, and lists what changed in Rune between the two commits that the app uses.

This bump is by hand, by the steps in Rune's README. Ticket 18's script takes over from the next one.

### 27. Threads between roles

Depends on 5 and 6, and on console ticket 52 for the read. Done when:
- [ ] "Between roles" is a row at the foot of Channels and lists the threads `GET /api/topics?between=roles` gives, drawn as a channel's entries are; it shows no count and no unread mark (rendered test over the fixtures). Reaching the end of the list loads the next page with `next_before`, until it is null (test with 120 threads, each listed once).
- [ ] A thread opens from it with every post in full, and the owner's reply moves it to the owner's own lists (test).

### 28. The pin moves to Rune's current commit

Depends on 18. Done when:
- [ ] The pin and the patch entries move to the newest commit of Rune's `dev` when the ticket starts, at or after `7f79b8aab`, which holds `Sheet` and `SwipeRow` (Rune issue 4048, with the padding fix of 4468), `Kit::with_text_scale` (3626) and `Tx::pick_photos` (4178). The pull request changes nothing else but what the move breaks.
- [ ] The breaks are fixed as Rune names them: `on_press_tx` is gone from buttons, links, list rows and elements, and `on_press` takes both closure shapes; any other break the build finds is fixed the same way, with no wrapper that keeps the old name.
- [ ] Ticket 18's script runs: the app builds for each platform, its tests pass, and the pull request carries the script's list of changed screens, each with why, and what changed in Rune that the app uses.
